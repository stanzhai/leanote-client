//! Vim mode for the kit editor, following rgpui's `editor/vim` architecture
//! (ADR-0004: keybinding layer, not an engine fork; ADR-0005: cursor shape
//! is the mode indicator — no status line).
//!
//! Three layers:
//!
//! - **Grammar** (`VimState::handle_key`): pure state machine, key →
//!   [`VimAction`]; unit-tested headless.
//! - **Buffer math**: rgpui-ported rope helpers (UTF-8 byte offsets,
//!   char-count columns so CJK aligns, preferred-column memory).
//! - **Execution** ([`exec`]/[`consume`]): mutates `EditorState` directly
//!   (`set_selected_range`/`replace`/`insert`) — no kit-action round-trips,
//!   so no dispatch-reentry guard. The one exception is Undo:
//!   `InputBaseState::undo` is `pub(super)` in gpui-base, so it stays a
//!   dispatched kit action (deferred by gpui, harmless).
//!
//! Caret model (ADR-0005): normal mode rests on a collapsed caret and the
//! kit's native block cursor (vendored `set_block_cursor`); nothing is
//! selected — not even a trailing `\n`. Insert mode clears the flag and
//! uses the thin caret. Visual selection is `anchor..caret+1` (rgpui's
//! `extend_to` plus one char, because the block covers a char).
//! `consume` tracks the visual caret itself — the kit reports the
//! selection end as its cursor, which is not the moving end.
//!
//! Deliberate subset (ADR-0004): no `"` registers, no macros, no plugins;
//! `:w`/`:q` only. Incompatibilities with full vi are intentional — do not
//! "fix" them into completeness.

use gpui_kit::component::input::{EditorState, Rope, RopeExt as _};
use gpui_kit::{Context, Window};

// ---------------------------------------------------------------------------
// Grammar (pure)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VimMode {
    #[default]
    Normal,
    Insert,
    Visual,
}

/// `:` command parsed from the cmdline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    Write,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Down,
    Up,
    /// `0`
    LineStart,
    /// `$`
    LineEnd,
    /// `^`
    FirstNonBlank,
    /// `gg` — first line, preferred column
    DocStart,
    /// `G` — last line, preferred column
    DocEnd,
    /// `w`
    NextWord,
    /// `b`
    PrevWord,
    /// `e` — end of the current/next word
    WordEnd,
    /// `ge` — start of the previous word end
    PrevWordEnd,
    /// `{` — previous blank line (paragraph boundary)
    ParaBackward,
    /// `}` — next blank line (paragraph boundary)
    ParaForward,
}

/// A deletion, from `x` or charwise operator+motion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteOp {
    /// `x`/`delete` — char(s) under the caret (leftward when past line end)
    Char,
    /// `dl`/`yl`/`cl` — char(s) right of the caret on the current line
    Right,
    /// `dh`/`yh`/`ch` — char(s) left of the caret on the current line
    Left,
    /// `de`
    ToWordEnd,
    /// `dw`
    ToNextWord,
    /// `db`
    ToPrevWord,
    /// `dge`
    ToPrevWordEnd,
    /// `d0`
    ToLineStart,
    /// `d$`/`D`
    ToLineEnd,
    /// `d^`
    ToFirstNonBlank,
    /// `d}`/`y}`/`c}` — to the next paragraph boundary
    ToParaForward,
    /// `d{`/`y{`/`c{` — to the previous paragraph boundary
    ToParaBackward,
}

/// `dd`/`yy`/`cc` — the current line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Delete,
    Yank,
    Change,
}
/// Where `EnterInsert` starts typing (`i`/`a`/`o`/`O`/`I`/`A`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertAt {
    /// `i` — at the caret.
    Caret,
    /// `a` — after the caret's char (line-end boundary stays put).
    Append,
    /// `o` — new line below.
    OpenBelow,
    /// `O` — new line above.
    OpenAbove,
    /// `I` — first non-blank char of the line (line start when blank).
    FirstNonBlank,
    /// `A` — after the line's last char.
    LineEnd,
}

#[derive(Debug, Clone, PartialEq)]
pub enum VimAction {
    /// Key eaten, nothing to execute (unknown keys must never type).
    Consumed,
    /// Motion with optional explicit count (`None` = default: 1 for relative
    /// motions, line 1 for `gg`, last line for `G`).
    Move(Motion, Option<usize>),
    /// `x`/`D`/`d{motion}` with repeat count (`>= 1`).
    Delete(DeleteOp, usize),
    /// `dd`/`yy`/`cc` with line count (`>= 1`).
    LineOp(Op, usize),
    /// Linewise operator+motion: `dj`/`dk`/`dG`/`dgg` (and `y`/`c`).
    LineMotionOp(Op, Motion, Option<usize>),
    /// `i`/`a`/`o`/`O`/`I`/`A` — where insert mode starts. `FirstNonBlank`
    /// is `I` (first non-blank of the line, line start if all blank) and
    /// `LineEnd` is `A`.
    EnterInsert(InsertAt),
    /// Esc from insert: block-select the char at the insert caret.
    EnterNormal,
    /// `v`.
    EnterVisual,
    /// `V` — linewise visual (round 34): anchor + cursor snap to whole
    /// lines, motions extend by line, `d`/`y` act line-wise. Count `>= 1`.
    EnterVisualLine(usize),
    /// `V`/`v` toggle while already visual: back to normal.
    LeaveVisual,
    YankSelection,
    /// `x`/`d`/`delete` in visual.
    DeleteSelection,
    /// `y{motion}` — yank without deleting.
    YankMotion(DeleteOp, usize),
    /// `c{motion}` — delete then insert.
    ChangeThenInsert(DeleteOp, usize),
    /// `[count]p`.
    Paste(usize),
    /// `[count]r{char}` — replace `count` chars under the caret (stays in normal).
    Replace(char, usize),
    /// `[count]u`.
    Undo(usize),
    Command(Cmd),
}

/// Cap numeric counts so huge typed numbers (e.g. `999999999j`) cannot stall
/// the UI thread.
const MAX_COUNT: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    /// `d`/`y`/`c` awaiting a motion or doubled key.
    Op(char),
    /// `g` awaiting `g` or `e`.
    G,
    /// `d`/`y`/`c` followed by `g`, awaiting `g` or `e` (`dgg`, `dge`).
    OpG(char),
    /// `r` awaiting the replacement character.
    Replace,
}

#[derive(Debug, Clone, Default)]
pub struct VimState {
    pub mode: VimMode,
    pending: Option<Pending>,
    /// Numeric prefix before command/operator (`2dd`, `10j`, `5G`, `2d3w`).
    count: Option<usize>,
    /// Numeric prefix after operator (`d2w`, `d2d`, `2d3w`).
    op_count: Option<usize>,
    /// Visual anchor (byte offset).
    pub visual_anchor: Option<usize>,
    /// Moving end of the visual selection (tracked here; the kit reports
    /// the selection end as its cursor, which is not always this).
    pub visual_cursor: usize,
    /// `V`: visual selects whole lines (round 34). Cleared by
    /// leave_visual/reset.
    pub visual_linewise: bool,
    cmdline: String,
    /// Last yank.
    pub register: Option<String>,
    /// Register holds whole lines (`yy`) vs characters.
    pub register_linewise: bool,
    /// Preferred column (char count) remembered across j/k.
    pub preferred_col: usize,
}

impl VimState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reset for a new session or a vim toggle-off (starts in normal).
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    /// Issue 21: status line removed; cmdline stays test-visible.
    #[cfg(test)]
    pub fn cmdline(&self) -> &str {
        &self.cmdline
    }

    /// Enter visual at `anchor` (the executor knows the caret offset).
    pub fn begin_visual(&mut self, anchor: usize) {
        self.mode = VimMode::Visual;
        self.visual_anchor = Some(anchor);
        self.visual_cursor = anchor;
    }

    /// Test/shell helper.
    #[cfg(test)]
    pub fn set_mode(&mut self, mode: VimMode) {
        if mode != VimMode::Visual {
            self.visual_anchor = None;
            self.visual_linewise = false;
        }
        self.mode = mode;
    }

    fn clear_prefix(&mut self) {
        self.pending = None;
        self.count = None;
        self.op_count = None;
    }

    fn leave_visual(&mut self) {
        self.visual_anchor = None;
        self.visual_linewise = false;
        self.clear_prefix();
        self.mode = VimMode::Normal;
    }

    /// Feed one key: `key` is the binding name ("h", "G", "enter",
    /// "escape", …); `key_char` the printable it produced, if any.
    pub fn handle_key(&mut self, key: &str, key_char: Option<char>) -> VimAction {
        if !self.cmdline.is_empty() {
            return self.cmdline_key(key, key_char);
        }
        match self.mode {
            VimMode::Insert => {
                if key == "escape" {
                    self.clear_prefix();
                    self.mode = VimMode::Normal;
                    VimAction::EnterNormal
                } else {
                    VimAction::Consumed // the shell never routes insert keys here
                }
            }
            VimMode::Normal => self.normal_key(key, key_char),
            VimMode::Visual => self.visual_key(key),
        }
    }

    fn cmdline_key(&mut self, key: &str, key_char: Option<char>) -> VimAction {
        match key {
            "escape" => {
                self.cmdline.clear();
                VimAction::Consumed
            }
            "enter" => {
                let cmd = match self.cmdline.trim() {
                    ":w" | ":wq" | ":x" => Some(Cmd::Write),
                    ":q" => Some(Cmd::Quit),
                    _ => None,
                };
                self.cmdline.clear();
                match cmd {
                    Some(c) => VimAction::Command(c),
                    None => VimAction::Consumed,
                }
            }
            "backspace" => {
                self.cmdline.pop();
                VimAction::Consumed
            }
            _ => {
                // ADR-0004: only :w/:q exist; a few chars of headroom, then
                // the line stops growing (still enter/esc-able).
                if self.cmdline.len() < 8 {
                    if let Some(c) = key_char.filter(|c| c.is_ascii_graphic()) {
                        self.cmdline.push(c);
                    }
                }
                VimAction::Consumed
            }
        }
    }

    fn normal_key(&mut self, key: &str, key_char: Option<char>) -> VimAction {
        // Pending prefix: r{char}, gg/ge, operator+count+motion, or dd/yy/cc.
        // A key that completes nothing voids the prefix (and count) and is
        // swallowed so it cannot also run as a fresh command.
        if let Some(pending) = self.pending {
            if key == "escape" {
                self.clear_prefix();
                return VimAction::Consumed;
            }
            match pending {
                // `r{char}`: the second key IS the replacement (digits like
                // `r2` are replacement chars, not counts; non-printables cancel).
                Pending::Replace => {
                    let count = self.count.take().unwrap_or(1);
                    self.clear_prefix();
                    let c = match key_char {
                        Some(c) => Some(c),
                        None if key.len() == 1 => key.chars().next(),
                        None => None,
                    };
                    return c
                        .filter(|c| !c.is_control())
                        .map_or(VimAction::Consumed, |c| VimAction::Replace(c, count));
                }
                Pending::G => {
                    let count = self.count.take();
                    self.clear_prefix();
                    return match key {
                        "g" => VimAction::Move(Motion::DocStart, count),
                        "e" => VimAction::Move(Motion::PrevWordEnd, count),
                        _ => VimAction::Consumed,
                    };
                }
                Pending::OpG(op) => {
                    let count = combine_counts(self.count.take(), self.op_count.take());
                    self.clear_prefix();
                    return match key {
                        "g" => operator_motion(op, Motion::DocStart, count),
                        "e" => operator_motion(op, Motion::PrevWordEnd, count),
                        _ => VimAction::Consumed,
                    };
                }
                Pending::Op(op) => {
                    if push_digit(&mut self.op_count, key) {
                        return VimAction::Consumed;
                    }
                    if key == "g" {
                        self.pending = Some(Pending::OpG(op));
                        return VimAction::Consumed;
                    }
                    let count = combine_counts(self.count.take(), self.op_count.take());
                    self.clear_prefix();
                    if let Some(line_op) = match (op, key) {
                        ('d', "d") => Some(Op::Delete),
                        ('y', "y") => Some(Op::Yank),
                        ('c', "c") => Some(Op::Change),
                        _ => None,
                    } {
                        return VimAction::LineOp(line_op, count.unwrap_or(1));
                    }
                    if let Some(m) = motion_of(key) {
                        return operator_motion(op, m, count);
                    }
                    return VimAction::Consumed;
                }
            }
        }

        if push_digit(&mut self.count, key) {
            return VimAction::Consumed;
        }
        match key {
            "g" => {
                self.pending = Some(Pending::G);
                return VimAction::Consumed;
            }
            "d" | "y" | "c" => {
                self.pending = Some(Pending::Op(key.chars().next().unwrap()));
                return VimAction::Consumed;
            }
            "r" => {
                self.pending = Some(Pending::Replace);
                return VimAction::Consumed;
            }
            _ => {}
        }

        let count = self.count.take();
        let n = count.unwrap_or(1);
        match key {
            "h" | "backspace" => VimAction::Move(Motion::Left, count),
            "l" => VimAction::Move(Motion::Right, count),
            "j" | "enter" => VimAction::Move(Motion::Down, count),
            "k" => VimAction::Move(Motion::Up, count),
            "0" => VimAction::Move(Motion::LineStart, None),
            "$" => VimAction::Move(Motion::LineEnd, count),
            "{" => VimAction::Move(Motion::ParaBackward, count),
            "}" => VimAction::Move(Motion::ParaForward, count),
            "^" => VimAction::Move(Motion::FirstNonBlank, count),
            "G" => VimAction::Move(Motion::DocEnd, count),
            "w" => VimAction::Move(Motion::NextWord, count),
            "e" => VimAction::Move(Motion::WordEnd, count),
            "b" => VimAction::Move(Motion::PrevWord, count),
            "x" | "delete" => VimAction::Delete(DeleteOp::Char, n),
            "D" => VimAction::Delete(DeleteOp::ToLineEnd, n),
            "i" => VimAction::EnterInsert(InsertAt::Caret),
            "a" => VimAction::EnterInsert(InsertAt::Append),
            "I" => VimAction::EnterInsert(InsertAt::FirstNonBlank),
            "A" => VimAction::EnterInsert(InsertAt::LineEnd),
            "o" => VimAction::EnterInsert(InsertAt::OpenBelow),
            "O" => VimAction::EnterInsert(InsertAt::OpenAbove),
            "v" => {
                self.mode = VimMode::Visual; // anchor set by exec
                self.visual_linewise = false;
                VimAction::EnterVisual
            }
            "V" => {
                self.mode = VimMode::Visual;
                self.visual_linewise = true;
                VimAction::EnterVisualLine(n)
            }
            "p" => VimAction::Paste(n),
            "u" => VimAction::Undo(n),
            "escape" => VimAction::Consumed, // no pending (handled above)
            ":" => {
                self.cmdline.clear();
                self.cmdline.push(':');
                VimAction::Consumed
            }
            _ => {
                let _ = key_char;
                VimAction::Consumed // subset: swallow, never type
            }
        }
    }

    fn visual_key(&mut self, key: &str) -> VimAction {
        if matches!(self.pending, Some(Pending::G)) {
            let count = self.count.take();
            self.clear_prefix();
            return match key {
                "g" => VimAction::Move(Motion::DocStart, count),
                "e" => VimAction::Move(Motion::PrevWordEnd, count),
                _ => VimAction::Consumed,
            };
        }
        if push_digit(&mut self.count, key) {
            return VimAction::Consumed;
        }
        if key == "g" {
            self.pending = Some(Pending::G);
            return VimAction::Consumed;
        }
        let count = self.count.take();
        match key {
            "h" | "backspace" => VimAction::Move(Motion::Left, count),
            "l" => VimAction::Move(Motion::Right, count),
            "j" | "enter" => VimAction::Move(Motion::Down, count),
            "k" => VimAction::Move(Motion::Up, count),
            "0" => VimAction::Move(Motion::LineStart, None),
            "$" => VimAction::Move(Motion::LineEnd, count),
            "{" => VimAction::Move(Motion::ParaBackward, count),
            "}" => VimAction::Move(Motion::ParaForward, count),
            "^" => VimAction::Move(Motion::FirstNonBlank, count),
            "G" => VimAction::Move(Motion::DocEnd, count),
            "w" => VimAction::Move(Motion::NextWord, count),
            "e" => VimAction::Move(Motion::WordEnd, count),
            "b" => VimAction::Move(Motion::PrevWord, count),
            "x" | "d" | "delete" => VimAction::DeleteSelection,
            "y" => VimAction::YankSelection,
            "p" => VimAction::Paste(count.unwrap_or(1)),
            "escape" => {
                self.leave_visual();
                VimAction::LeaveVisual
            }
            // v/V toggle out; V inside charwise upgrades to linewise.
            "V" => {
                if self.visual_linewise {
                    self.leave_visual();
                    VimAction::LeaveVisual
                } else {
                    self.visual_linewise = true;
                    VimAction::EnterVisualLine(1)
                }
            }
            "v" => {
                if self.visual_linewise {
                    self.visual_linewise = false;
                    VimAction::EnterVisual
                } else {
                    self.leave_visual();
                    VimAction::LeaveVisual
                }
            }
            _ => VimAction::Consumed,
        }
    }
}

/// Accumulate an ASCII digit into a count slot; bare `0` returns `false` so
/// it stays `Motion::LineStart`, while `0` after a non-zero digit appends.
fn push_digit(slot: &mut Option<usize>, key: &str) -> bool {
    let Some(&b) = key.as_bytes().first().filter(|_| key.len() == 1) else {
        return false;
    };
    if !b.is_ascii_digit() {
        return false;
    }
    let d = (b - b'0') as usize;
    match *slot {
        None if d == 0 => false,
        None => {
            *slot = Some(d);
            true
        }
        Some(n) => {
            *slot = Some(n.saturating_mul(10).saturating_add(d).min(MAX_COUNT));
            true
        }
    }
}

fn combine_counts(a: Option<usize>, b: Option<usize>) -> Option<usize> {
    match (a, b) {
        (None, None) => None,
        (Some(n), None) | (None, Some(n)) => Some(n),
        (Some(a), Some(b)) => Some(a.saturating_mul(b).min(MAX_COUNT)),
    }
}

fn motion_of(key: &str) -> Option<Motion> {
    Some(match key {
        "h" => Motion::Left,
        "l" => Motion::Right,
        "j" | "enter" => Motion::Down,
        "k" => Motion::Up,
        "0" => Motion::LineStart,
        "$" => Motion::LineEnd,
        "^" => Motion::FirstNonBlank,
        "G" => Motion::DocEnd,
        "{" => Motion::ParaBackward,
        "}" => Motion::ParaForward,
        "w" => Motion::NextWord,
        "e" => Motion::WordEnd,
        "b" => Motion::PrevWord,
        _ => return None,
    })
}

fn operator_motion(op: char, m: Motion, count: Option<usize>) -> VimAction {
    let line_op = match op {
        'y' => Op::Yank,
        'c' => Op::Change,
        _ => Op::Delete,
    };
    if matches!(
        m,
        Motion::Down | Motion::Up | Motion::DocStart | Motion::DocEnd
    ) {
        return VimAction::LineMotionOp(line_op, m, count);
    }
    let n = count.unwrap_or(1);
    let del = match m {
        Motion::NextWord => DeleteOp::ToNextWord,
        Motion::WordEnd => DeleteOp::ToWordEnd,
        Motion::PrevWord => DeleteOp::ToPrevWord,
        Motion::PrevWordEnd => DeleteOp::ToPrevWordEnd,
        Motion::LineStart => DeleteOp::ToLineStart,
        Motion::LineEnd => DeleteOp::ToLineEnd,
        Motion::FirstNonBlank => DeleteOp::ToFirstNonBlank,
        Motion::ParaForward => DeleteOp::ToParaForward,
        Motion::ParaBackward => DeleteOp::ToParaBackward,
        Motion::Left => DeleteOp::Left,
        Motion::Right => DeleteOp::Right,
        _ => return VimAction::Consumed,
    };
    match op {
        'y' => VimAction::YankMotion(del, n),
        'c' => VimAction::ChangeThenInsert(del, n),
        _ => VimAction::Delete(del, n),
    }
}

// ---------------------------------------------------------------------------
// Buffer math (rgpui ports) — byte offsets, char-count columns
// ---------------------------------------------------------------------------

/// Vim's three character classes for word motions (`:h word`): keyword,
/// punctuation, whitespace. Punctuation runs are themselves stops
/// (`foo.bar` → `foo`/`.`/`bar`); the old binary classifier collapsed
/// them. CJK follows vim's default `iskeyword`: a CJK run is ONE word —
/// deliberate strict-vim choice (Zed splits per char; we do not).
#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Keyword,
    Punct,
    Blank,
}

fn class_of(c: char) -> CharClass {
    if c.is_alphanumeric() || c == '_' {
        CharClass::Keyword
    } else if c.is_whitespace() {
        CharClass::Blank
    } else {
        CharClass::Punct
    }
}

/// Line span excluding its `\n`: `(start, end)`.
fn line_range(text: &Rope, row: usize) -> (usize, usize) {
    (text.line_start_offset(row), text.line_end_offset(row))
}

fn row_of(text: &Rope, offset: usize) -> usize {
    text.offset_to_point(offset).row
}

/// Whether `row` is empty or all whitespace — a paragraph boundary.
fn is_blank_row(text: &Rope, row: usize) -> bool {
    let (start, end) = line_range(text, row);
    text.slice(start..end).chars().all(|c| c.is_whitespace())
}

/// `}`: jump to the next blank line (paragraph boundary) strictly below
/// `row`; the buffer end when there is none (the kit's trailing virtual
/// row after a final `\n` is itself blank and matches vim's end stop).
/// `d}` deletes `caret..boundary` (exclusive).
fn para_forward(text: &Rope, row: usize) -> usize {
    for r in (row + 1)..text.lines_len() {
        if is_blank_row(text, r) {
            return text.line_start_offset(r);
        }
    }
    text.len()
}

/// `{`: start of the previous blank line strictly above `row`; row 0
/// start when there is none. `d{` deletes `boundary..caret`.
fn para_backward(text: &Rope, row: usize) -> usize {
    for r in (0..row).rev() {
        if is_blank_row(text, r) {
            return text.line_start_offset(r);
        }
    }
    text.line_start_offset(0)
}

/// Byte offset of the first non-blank char of `caret`'s line; the line
/// start when the line is empty or blank-only (`^` and `I`).
fn first_non_blank(text: &Rope, caret: usize) -> usize {
    let (start, end) = line_range(text, row_of(text, caret));
    let mut target = start;
    for ch in text.slice(start..end).chars() {
        if !ch.is_whitespace() {
            break;
        }
        target += ch.len_utf8();
    }
    target
}

/// Byte offset of the `col`-th char of `row`, clamped to the line end.
fn char_offset_in_line(text: &Rope, row: usize, col: usize) -> usize {
    let (start, end) = line_range(text, row);
    let mut offset = start;
    for (n, ch) in text.slice(start..end).chars().enumerate() {
        if n >= col {
            break;
        }
        offset += ch.len_utf8();
    }
    offset
}

/// Chars from the line start to `offset` — the preferred-column metric.
fn char_col(text: &Rope, offset: usize) -> usize {
    let (start, _) = line_range(text, row_of(text, offset));
    text.slice(start..offset).chars().count()
}

/// End of the char starting at `offset` (start of the next char).
fn next_char(text: &Rope, offset: usize) -> usize {
    let len = text.len();
    if offset >= len {
        return len;
    }
    text.ceil_char_boundary(offset + 1).min(len)
}

/// Start of the char before `offset`.
fn prev_char(text: &Rope, offset: usize) -> usize {
    text.floor_char_boundary(offset.saturating_sub(1))
}

/// Byte length of the same-class run (keyword / punct / blank) starting at
/// `offset`; 0 at the buffer end. Every char counts its own width — a run
/// like `iPhone手机` mixes 1- and 3-byte chars.
fn run_len(text: &Rope, offset: usize) -> usize {
    let mut chars = text.chars_at(offset).peekable();
    match chars.peek() {
        None => 0,
        Some(&first) => {
            let class = class_of(first);
            chars
                .take_while(|c| class_of(*c) == class)
                .map(char::len_utf8)
                .sum()
        }
    }
}

/// `w`: next word start. Three-class vim semantics: finish the current
/// class run, then skip blanks (across newlines) to the next keyword or
/// punct run. An empty line is a stop in itself.
fn word_forward(text: &Rope, cursor: usize) -> usize {
    let len = text.len();
    let mut offset = cursor.min(len);
    offset += run_len(text, offset);
    let mut chars = text.chars_at(offset).peekable();
    while let Some(&c) = chars.peek() {
        if c == '\n' && is_blank_row(text, row_of(text, offset)) {
            return offset;
        }
        if class_of(c) != CharClass::Blank {
            break;
        }
        offset += c.len_utf8();
        chars.next();
    }
    offset.min(len)
}

/// `b`: previous word start. From inside a run: that run's start; from a
/// run start: the previous keyword/punct run's start (vim treats a punct
/// run as its own word). Empty lines are stops — but only when arriving
/// from elsewhere, so `b` on an empty line itself moves on.
fn word_backward(text: &Rope, cursor: usize) -> usize {
    let mut offset = cursor.min(text.len());
    let mut chars = text.chars_at(offset).reversed();
    // The char under the block caret (at `offset`) is NOT part of the
    // backward scan; step past it, then handle whatever precedes.
    let Some(first) = chars.next() else {
        return offset;
    };
    offset -= first.len_utf8();
    if class_of(first) != CharClass::Blank {
        // Caret inside a keyword/punct run: back to that run's start.
        let class = class_of(first);
        while let Some(c) = chars.next() {
            if class_of(c) != class {
                return offset;
            }
            offset -= c.len_utf8();
        }
        return offset;
    }
    // Blank run: skip blanks back, stop on an empty line, then walk the
    // previous run back to its start.
    while let Some(c) = chars.next() {
        if c == '\n' && offset != cursor && is_blank_row(text, row_of(text, offset)) {
            return offset;
        }
        if class_of(c) != CharClass::Blank {
            offset -= c.len_utf8();
            let class = class_of(c);
            while let Some(c) = chars.next() {
                if class_of(c) != class {
                    return offset;
                }
                offset -= c.len_utf8();
            }
            return offset;
        }
        offset -= c.len_utf8();
    }
    offset
}

/// End of the keyword/punct run starting at `offset`, expressed as the
/// offset of the run's LAST char (where a block caret rests after `e`).
fn run_end(text: &Rope, offset: usize) -> usize {
    prev_char(text, offset + run_len(text, offset))
}

/// `e`: end of the current word when the caret sits before its last
/// char; on a run's last char (or blanks) it moves to the END of the
/// NEXT keyword/punct run. Empty lines are stops.
fn word_end(text: &Rope, cursor: usize) -> usize {
    let len = text.len();
    let mut offset = cursor.min(len);
    // The block caret covers the char AT `offset`.
    if offset < len && class_of(text.chars_at(offset).next().unwrap()) != CharClass::Blank {
        let end = offset + run_len(text, offset);
        // Strictly inside the run (a same-class char follows the caret's
        // char): rest on the run's last char.
        if end > next_char(text, offset) {
            return prev_char(text, end);
        }
        // On the run's last char: skip past it, find the next run.
        offset = end;
    }
    // Skip blanks to the next non-blank run; an empty line is a stop.
    let mut chars = text.chars_at(offset).peekable();
    while let Some(&c) = chars.peek() {
        if c == '\n' && is_blank_row(text, row_of(text, offset)) {
            return offset;
        }
        if class_of(c) != CharClass::Blank {
            return run_end(text, offset);
        }
        offset += c.len_utf8();
        chars.next();
    }
    offset
}

/// `ge`: end (last char) of the word BEFORE the caret's word. Empty
/// lines are stops.
fn word_end_backward(text: &Rope, cursor: usize) -> usize {
    let mut offset = cursor.min(text.len());
    // Start of the run containing the caret's own char (blank caret →
    // stay; the blank-skip below handles it).
    if let Some(&cur) = text.chars_at(offset).peekable().peek() {
        let class = class_of(cur);
        if class != CharClass::Blank {
            let mut chars = text.chars_at(offset).reversed();
            while let Some(c) = chars.next() {
                if class_of(c) != class {
                    break;
                }
                offset -= c.len_utf8();
            }
        }
    }
    // Back over blanks (empty line = stop at its start) to the previous
    // run's last char.
    let mut chars = text.chars_at(offset).reversed();
    while let Some(c) = chars.next() {
        if c == '\n' {
            let row = row_of(text, offset);
            if is_blank_row(text, row) {
                return text.line_start_offset(row);
            }
        }
        if class_of(c) != CharClass::Blank {
            return offset - c.len_utf8();
        }
        offset -= c.len_utf8();
    }
    offset
}

// ---------------------------------------------------------------------------
// Execution — direct EditorState mutation
// ---------------------------------------------------------------------------

fn goto(state: &mut EditorState, offset: usize, cx: &mut Context<EditorState>) {
    let offset = offset.min(state.text().len());
    state.set_selected_range(offset..offset, cx);
}

/// Normal-mode rest position (ADR-0005): the kit's native block caret at
/// `offset` (vendored `set_block_cursor`); the selection stays collapsed.
/// Insert mode keeps the thin caret, so callers routing mode-dependent
/// rests go through this instead of `goto`.
fn rest(state: &mut EditorState, mode: VimMode, offset: usize, cx: &mut Context<EditorState>) {
    state.set_block_cursor(mode != VimMode::Insert, cx);
    goto(state, offset, cx);
}

/// ADR-0005 block caret, now native to the vendored kit: paint collapses
/// the selection (nothing selected — not even a trailing `\n`) and the
/// editor draws a blinking block over the char at the offset.
fn block_caret(state: &mut EditorState, offset: usize, cx: &mut Context<EditorState>) {
    state.set_block_cursor(true, cx);
    goto(state, offset, cx);
}

fn delete_range(
    state: &mut EditorState,
    range: std::ops::Range<usize>,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) {
    state.set_selected_range(range, cx);
    state.replace("", window, cx);
}
/// Repeat a buffer-offset step up to `count` times, stopping once it clamps.
fn repeat_offset(mut pos: usize, count: usize, mut step: impl FnMut(usize) -> usize) -> usize {
    for _ in 0..count {
        let next = step(pos);
        if next == pos {
            break;
        }
        pos = next;
    }
    pos
}

/// Execute a linewise operator (`dd`/`yy`/`cc`, `dj`/`dk`/`dG`/`dgg`, `V d`)
/// over inclusive rows `first_row..=last_row`.
fn exec_line_op(
    op: Op,
    first_row: usize,
    last_row: usize,
    vim: &mut VimState,
    state: &mut EditorState,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) {
    let text = state.text().clone();
    let lines_len = text.lines_len();
    let first = first_row.min(lines_len.saturating_sub(1));
    let last = last_row.min(lines_len.saturating_sub(1));
    let start = text.line_start_offset(first);
    let end = text.line_end_offset(last);
    vim.register = Some(text.slice(start..end).to_string());
    vim.register_linewise = true;
    match op {
        Op::Yank => {}
        Op::Delete => {
            // Eat the trailing newline of `last` so no blank line remains;
            // deleting through the last line eats the preceding newline;
            // deleting every line empties the buffer.
            let (del_start, del_end) = if first == 0 && last + 1 >= lines_len {
                (0, text.len())
            } else if last + 1 < lines_len {
                (start, text.line_start_offset(last + 1))
            } else {
                (start.saturating_sub(1), text.len())
            };
            if del_end > del_start {
                delete_range(state, del_start..del_end, window, cx);
            }
            let new_text = state.text();
            let new_row = first.min(new_text.lines_len().saturating_sub(1));
            let target = new_text.line_start_offset(new_row);
            rest(state, VimMode::Normal, target, cx);
            vim.preferred_col = 0;
        }
        Op::Change => {
            // Keep one empty line (and its trailing newline), clear content.
            if end > start {
                delete_range(state, start..end, window, cx);
            }
            goto(state, start, cx);
            state.set_block_cursor(false, cx);
            vim.mode = VimMode::Insert;
        }
    }
}

/// The caret this action should act from: the visual moving end in visual
/// mode, else the start of the (possibly block) selection.
fn caret_of(vim: &VimState, state: &EditorState) -> usize {
    if vim.mode == VimMode::Visual {
        vim.visual_cursor
    } else {
        state.selected_range().start
    }
}

/// Execute one action directly against the editor. `dispatch_undo` sends
/// the kit's `Undo` action (the engine's undo is not public API).
pub fn exec(
    action: &VimAction,
    vim: &mut VimState,
    state: &mut EditorState,
    window: &mut Window,
    cx: &mut Context<EditorState>,
    dispatch_undo: &mut dyn FnMut(&mut Window, &mut Context<EditorState>),
) {
    let text = state.text().clone();
    let caret = caret_of(vim, state).min(text.len());
    match action {
        VimAction::Consumed => {}

        VimAction::Move(m, count) => {
            let n = count.unwrap_or(1);
            let cur_row = row_of(&text, caret);
            let (line_start, line_end) = line_range(&text, cur_row);
            let target = match m {
                Motion::Left => repeat_offset(caret, n, |p| prev_char(&text, p).max(line_start)),
                // Visual extends across the line break; normal stops at it.
                Motion::Right => {
                    let limit = if vim.mode == VimMode::Visual {
                        text.len()
                    } else {
                        line_end
                    };
                    repeat_offset(caret, n, |p| next_char(&text, p).min(limit))
                }
                Motion::Down | Motion::Up => {
                    let last = text.lines_len() - 1;
                    let row = if *m == Motion::Up {
                        cur_row.saturating_sub(n)
                    } else {
                        cur_row.saturating_add(n).min(last)
                    };
                    char_offset_in_line(&text, row, vim.preferred_col)
                }
                Motion::LineStart => line_start,
                // `^`: first non-blank char; blank-only line falls back to
                // the line start.
                Motion::FirstNonBlank => first_non_blank(&text, caret),
                Motion::LineEnd => {
                    let row = cur_row
                        .saturating_add(n - 1)
                        .min(text.lines_len() - 1);
                    let (ls, le) = line_range(&text, row);
                    prev_char(&text, le).max(ls)
                }
                Motion::DocStart | Motion::DocEnd => {
                    let last = text.lines_len() - 1;
                    let row = match count {
                        Some(line) => line.saturating_sub(1).min(last),
                        None if *m == Motion::DocStart => 0,
                        None => last,
                    };
                    char_offset_in_line(&text, row, vim.preferred_col)
                }
                Motion::NextWord => repeat_offset(caret, n, |p| word_forward(&text, p)),
                Motion::PrevWord => repeat_offset(caret, n, |p| word_backward(&text, p)),
                Motion::WordEnd => repeat_offset(caret, n, |p| word_end(&text, p)),
                Motion::PrevWordEnd => repeat_offset(caret, n, |p| word_end_backward(&text, p)),
                Motion::ParaForward => repeat_offset(caret, n, |p| {
                    if p >= text.len() {
                        p
                    } else {
                        para_forward(&text, row_of(&text, p))
                    }
                }),
                Motion::ParaBackward => repeat_offset(caret, n, |p| {
                    if p == 0 {
                        0
                    } else {
                        para_backward(&text, row_of(&text, p))
                    }
                }),
            };
            if vim.mode == VimMode::Visual {
                if vim.visual_linewise {
                    // V: every motion snaps to whole lines — only the
                    // target row matters; column movements within a line
                    // don't change the selection.
                    extend_linewise_row(vim, state, row_of(&text, target), cx);
                } else {
                    extend_selection(vim, state, target, cx);
                }
            } else {
                rest(state, vim.mode, target, cx);
            }
            // rgpui: horizontal moves refresh the preferred column;
            // vertical moves keep the remembered one.
            if matches!(
                m,
                Motion::Left
                    | Motion::Right
                    | Motion::LineStart
                    | Motion::FirstNonBlank
                    | Motion::NextWord
                    | Motion::PrevWord
                    | Motion::WordEnd
                    | Motion::PrevWordEnd
                    | Motion::ParaForward
                    | Motion::ParaBackward
            ) {
                vim.preferred_col = char_col(&text, target);
            }
            cx.notify();
        }

        VimAction::Delete(op, count) => {
            if let Some(range) = delete_range_for(*op, *count, &text, caret) {
                vim.register = Some(text.slice(range.start..range.end).to_string());
                vim.register_linewise = false;
                let start = range.start;
                delete_range(state, range, window, cx);
                rest(state, vim.mode, start, cx);
            }
            cx.notify();
        }

        VimAction::DeleteSelection => {
            // V-selection deletes whole lines via the shared linewise helper
            // so register formatting (no stray `\n`) and caret rest match dd.
            if vim.visual_linewise {
                let range = state.selected_range();
                if range.is_empty() {
                    rest(state, VimMode::Normal, range.start.min(text.len()), cx);
                } else {
                    let first_row = row_of(&text, range.start);
                    let last_row = row_of(&text, range.end.saturating_sub(1));
                    exec_line_op(Op::Delete, first_row, last_row, vim, state, window, cx);
                }
            } else {
                let range = state.selected_range();
                if !range.is_empty() {
                    vim.register = Some(text.slice(range.start..range.end).to_string());
                    vim.register_linewise = false;
                    let start = range.start;
                    delete_range(state, range, window, cx);
                    rest(state, vim.mode, start, cx);
                }
            }
            vim.leave_visual();
            cx.notify();
        }

        VimAction::YankSelection => {
            let range = state.selected_range();
            let start = if vim.visual_linewise {
                // V: register gets whole lines (no trailing `\n` —
                // put_register adds it when pasting, same convention as
                // yy) and p pastes them as lines. The selection may be
                // shorter than the snapped lines, so re-derive the span.
                let (first_row, last_row) = (
                    row_of(&text, range.start),
                    row_of(&text, range.end.saturating_sub(1)),
                );
                let start = line_range(&text, first_row).0;
                let end = line_range(&text, last_row).1;
                vim.register = Some(text.slice(start..end).to_string());
                vim.register_linewise = true;
                // Rest on the last yanked line: p pastes below the
                // cursor's line, so the copy lands right after the
                // selection (vim's `Vy p` behavior).
                line_range(&text, last_row).0
            } else {
                vim.register = Some(text.slice(range.start..range.end).to_string());
                vim.register_linewise = false;
                range.start
            };
            vim.leave_visual();
            rest(state, VimMode::Normal, start, cx);
            cx.notify();
        }

        VimAction::YankMotion(op, count) => {
            if let Some(range) = delete_range_for(*op, *count, &text, caret) {
                vim.register = Some(text.slice(range.start..range.end).to_string());
                vim.register_linewise = false;
            }
            cx.notify();
        }

        VimAction::ChangeThenInsert(op, count) => {
            if let Some(range) = delete_range_for(*op, *count, &text, caret) {
                vim.register = Some(text.slice(range.start..range.end).to_string());
                vim.register_linewise = false;
                let start = range.start;
                delete_range(state, range, window, cx);
                goto(state, start, cx);
            }
            state.set_block_cursor(false, cx);
            vim.mode = VimMode::Insert;
            cx.notify();
        }

        VimAction::LineOp(op, count) => {
            let cur_row = row_of(&text, caret);
            let last_row = cur_row
                .saturating_add(count.saturating_sub(1))
                .min(text.lines_len() - 1);
            exec_line_op(*op, cur_row, last_row, vim, state, window, cx);
            cx.notify();
        }

        VimAction::LineMotionOp(op, m, count) => {
            let cur_row = row_of(&text, caret);
            let last_row = text.lines_len() - 1;
            let target_row = match m {
                Motion::Down => cur_row.saturating_add(count.unwrap_or(1)).min(last_row),
                Motion::Up => cur_row.saturating_sub(count.unwrap_or(1)),
                Motion::DocStart => count
                    .map(|n| n.saturating_sub(1).min(last_row))
                    .unwrap_or(0),
                Motion::DocEnd => count
                    .map(|n| n.saturating_sub(1).min(last_row))
                    .unwrap_or(last_row),
                _ => cur_row,
            };
            let (first, last) = (cur_row.min(target_row), cur_row.max(target_row));
            exec_line_op(*op, first, last, vim, state, window, cx);
            cx.notify();
        }

        VimAction::EnterInsert(at) => {
            let at = *at;
            let mut caret = caret;
            match at {
                InsertAt::Append => {
                    let (_, line_end) = line_range(&text, row_of(&text, caret));
                    caret = next_char(&text, caret).min(line_end).max(caret);
                }
                // `I`: first non-blank char; a blank-only line falls back
                // to the line start.
                InsertAt::FirstNonBlank => caret = first_non_blank(&text, caret),
                InsertAt::LineEnd => caret = line_range(&text, row_of(&text, caret)).1,
                _ => {}
            }
            if matches!(at, InsertAt::OpenBelow | InsertAt::OpenAbove) {
                let row = row_of(&text, caret);
                let offset = if at == InsertAt::OpenBelow {
                    line_range(&text, row).1 // before the `\n`
                } else {
                    line_range(&text, row).0
                };
                goto(state, offset, cx);
                state.insert("\n", window, cx);
                if at == InsertAt::OpenAbove {
                    goto(state, offset, cx); // caret on the new upper line
                }
            } else {
                goto(state, caret, cx);
            }
            state.set_block_cursor(false, cx); // insert mode: thin caret only
            vim.mode = VimMode::Insert;
            cx.notify();
        }

        VimAction::EnterNormal => {
            // Esc from insert: block-select the char at the insert caret
            // (no left shift — pinned by the pipeline test).
            block_caret(state, caret, cx);
            vim.preferred_col = char_col(&text, caret);
            cx.notify();
        }

        VimAction::EnterVisual => {
            // Grammar already set mode=Visual; anchor at the real caret
            // (caret_of would return the stale visual_cursor).
            let caret = state.selected_range().start;
            vim.begin_visual(caret);
            extend_selection(vim, state, caret, cx);
            cx.notify();
        }

        VimAction::EnterVisualLine(count) => {
            // Entering linewise (or upgrading from charwise): re-anchor at
            // the caret and select `count` whole lines. Re-entering linewise
            // from charwise keeps the current selection's end as the new
            // moving cursor.
            let caret = if vim.visual_linewise
                && vim.mode == VimMode::Visual
                && state.selected_range().len() > 0
            {
                caret_of(vim, state)
            } else {
                state.selected_range().start
            };
            let anchor_row = row_of(&text, caret);
            let target_row = anchor_row
                .saturating_add(count.saturating_sub(1))
                .min(text.lines_len() - 1);
            vim.begin_visual(caret);
            extend_linewise_row(vim, state, target_row, cx);
            cx.notify();
        }

        VimAction::LeaveVisual => {
            let start = state.selected_range().start;
            rest(state, vim.mode, start, cx);
            cx.notify();
        }

        // `[count]r{char}`: swap `count` chars under the caret, keep the block
        // caret on the last replaced char. No-op when fewer than `count` chars
        // remain on the line (vim semantics).
        VimAction::Replace(c, count) => {
            let (_, line_end) = line_range(&text, row_of(&text, caret));
            if caret < line_end {
                let mut end = caret;
                let mut matched = 0;
                for ch in text.slice(caret..line_end).chars() {
                    end += ch.len_utf8();
                    matched += 1;
                    if matched == *count {
                        break;
                    }
                }
                if matched == *count {
                    let replacement: String = std::iter::repeat(*c).take(*count).collect();
                    delete_range(state, caret..end, window, cx);
                    state.insert(&replacement, window, cx);
                    let last_char = caret + (*count - 1) * c.len_utf8();
                    rest(state, vim.mode, last_char, cx);
                }
            }
            cx.notify();
        }

        VimAction::Paste(count) => {
            put_register(vim, state, *count, window, cx);
            cx.notify();
        }

        VimAction::Undo(count) => {
            for _ in 0..*count {
                dispatch_undo(window, cx);
            }
        }

        VimAction::Command(_) => {} // the shell maps Write/Quit itself
    }
}

/// Byte range a delete op covers at `caret` with repeat `count` (`>= 1`);
/// `None` when empty (e.g. `x` on an empty line or `dh` at col 0).
fn delete_range_for(
    op: DeleteOp,
    count: usize,
    text: &Rope,
    caret: usize,
) -> Option<std::ops::Range<usize>> {
    let count = count.max(1);
    let row = row_of(text, caret);
    let (line_start, line_end) = line_range(text, row);
    let range = match op {
        DeleteOp::Char => {
            // `x` at the line end (block caret sits past the last char)
            // deletes leftward, as in vim; an empty line deletes nothing.
            if caret >= line_end {
                if line_end > line_start {
                    let start = repeat_offset(line_end, count, |p| {
                        prev_char(text, p).max(line_start)
                    });
                    start..line_end
                } else {
                    return None;
                }
            } else {
                let end = repeat_offset(caret, count, |p| next_char(text, p).min(line_end));
                caret..end
            }
        }
        DeleteOp::Right => {
            let end = repeat_offset(caret, count, |p| next_char(text, p).min(line_end));
            caret..end
        }
        DeleteOp::Left => {
            let start = repeat_offset(caret, count, |p| prev_char(text, p).max(line_start));
            start..caret
        }
        // `[count]dw`: vim's exclusive-motion rule — intermediate steps cross
        // lines normally, while the final step stops at the previous word's
        // line end so deleting the last word of a line never eats its `\n`.
        DeleteOp::ToNextWord => {
            let mut prev = caret;
            let mut end = caret;
            for _ in 0..count {
                prev = end;
                let next = word_forward(text, end);
                if next == end {
                    break;
                }
                end = next;
            }
            let prev_row = row_of(text, prev);
            if row_of(text, end) > prev_row {
                end = line_range(text, prev_row).1;
            }
            caret..end
        }
        DeleteOp::ToWordEnd => {
            if caret >= text.len() {
                return None;
            }
            let end = repeat_offset(caret, count, |p| word_end(text, p));
            caret..next_char(text, end)
        }
        DeleteOp::ToPrevWord => {
            let start = repeat_offset(caret, count, |p| word_backward(text, p));
            start..caret
        }
        DeleteOp::ToPrevWordEnd => {
            let start = repeat_offset(caret, count, |p| word_end_backward(text, p));
            if start >= caret {
                return None;
            }
            start..next_char(text, caret).min(line_end)
        }
        DeleteOp::ToLineStart => line_start..caret,
        DeleteOp::ToFirstNonBlank => {
            let mut first = line_start;
            for ch in text.slice(line_start..caret).chars() {
                if !ch.is_whitespace() {
                    break;
                }
                first += ch.len_utf8();
            }
            first..caret
        }
        DeleteOp::ToLineEnd => {
            let target_row = row
                .saturating_add(count - 1)
                .min(text.lines_len() - 1);
            caret..line_range(text, target_row).1
        }
        DeleteOp::ToParaForward => {
            let end = repeat_offset(caret, count, |p| {
                if p >= text.len() {
                    p
                } else {
                    para_forward(text, row_of(text, p))
                }
            });
            caret..end
        }
        DeleteOp::ToParaBackward => {
            let start = repeat_offset(caret, count, |p| {
                if p == 0 {
                    0
                } else {
                    para_backward(text, row_of(text, p))
                }
            });
            start..caret
        }
    };
    (range.end > range.start).then_some(range)
}

/// rgpui `extend_to` + block caret: selection spans `anchor..target+1`
/// (whichever end is greater gets the +1); the moving caret is `target`.
fn extend_selection(
    vim: &mut VimState,
    state: &mut EditorState,
    target: usize,
    cx: &mut Context<EditorState>,
) {
    let anchor = vim.visual_anchor.unwrap_or(target);
    vim.visual_cursor = target;
    let (start, end) = if anchor <= target {
        (anchor, next_char(state.text(), target))
    } else {
        (target, next_char(state.text(), anchor))
    };
    state.set_selected_range(start..end, cx);
}

/// `V` selection snap: rows `anchor_row..=target_row` as one byte range
/// (line starts to the boundary after the last selected line — i.e. its
/// trailing `\n`, or the buffer end).
fn linewise_range(text: &Rope, anchor_row: usize, target_row: usize) -> std::ops::Range<usize> {
    let (lo, hi) = (anchor_row.min(target_row), anchor_row.max(target_row));
    let start = text.line_start_offset(lo);
    let end = if hi + 1 < text.lines_len() {
        text.line_start_offset(hi + 1)
    } else {
        text.len()
    };
    start..end
}

/// Linewise visual motion: keep the anchor row, move the cursor to
/// `target_row`, select `anchor_row..=target_row`.
fn extend_linewise_row(
    vim: &mut VimState,
    state: &mut EditorState,
    target_row: usize,
    cx: &mut Context<EditorState>,
) {
    let text = state.text();
    let anchor_row = vim
        .visual_anchor
        .map(|a| row_of(text, a))
        .unwrap_or(target_row);
    let range = linewise_range(text, anchor_row, target_row);
    // Track the moving end on `target_row` (not `range.end - 1`, which always
    // snapped to the bottom row and broke upward `V` extension via `k`/`2k`).
    vim.visual_cursor = text.line_start_offset(target_row);
    state.set_selected_range(range, cx);
}

/// rgpui `put_register`: linewise pastes `count` copies as new lines below;
/// charwise inserts `count` copies at the caret.
fn put_register(
    vim: &VimState,
    state: &mut EditorState,
    count: usize,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) {
    let Some(reg) = vim.register.as_ref() else {
        return;
    };
    let count = count.max(1);
    let text = state.text().clone();
    if vim.register_linewise {
        if text.len() == 0 {
            let repeated = std::iter::repeat(reg.as_str())
                .take(count)
                .collect::<Vec<_>>()
                .join("\n");
            state.insert(repeated, window, cx);
            rest(state, vim.mode, 0, cx);
            return;
        }
        let row = row_of(&text, state.cursor());
        let at = line_range(&text, row).1; // before the `\n`
        goto(state, at, cx);
        let chunk = format!("\n{reg}").repeat(count);
        state.insert(chunk, window, cx);
        rest(state, vim.mode, at + 1, cx); // first char of the first pasted line
    } else {
        if reg.is_empty() {
            return;
        }
        let at = state.cursor().min(text.len());
        goto(state, at, cx);
        state.insert(reg.repeat(count), window, cx);
        // p leaves the caret on the last pasted char.
        rest(state, vim.mode, prev_char(state.text(), state.cursor()), cx);
    }
}

/// Feed one key and execute it. Returns the completed `:` command, if any
/// (the shell owns save/quit). Always "consumed" — the caller stops
/// propagation; unknown keys must never reach the editor as text.
pub fn consume(
    vim: &mut VimState,
    state: &mut EditorState,
    key: &str,
    key_char: Option<char>,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) -> Option<Cmd> {
    let action = vim.handle_key(key, key_char);
    let cmd = if let VimAction::Command(c) = action {
        Some(c)
    } else {
        None
    };
    if !matches!(action, VimAction::Consumed) {
        exec(&action, vim, state, window, cx, &mut |window, cx| {
            // Undo is engine-internal; dispatch the kit action instead.
            // Deferred by gpui, so it cannot re-enter this call.
            window.dispatch_action(Box::new(gpui_kit::component::input::Undo), cx);
        });
    }
    cmd
}

// ---------------------------------------------------------------------------
// Tests — grammar is pure; execution is covered end-to-end in
// app_shell.rs (kit `EditorState` needs a windowed context).
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn run(state: &mut VimState, key: &str) -> VimAction {
        state.handle_key(key, key.chars().next())
    }

    #[test]
    fn motions_in_normal() {
        let mut v = VimState::new();
        assert_eq!(run(&mut v, "h"), VimAction::Move(Motion::Left, None));
        assert_eq!(run(&mut v, "l"), VimAction::Move(Motion::Right, None));
        assert_eq!(run(&mut v, "0"), VimAction::Move(Motion::LineStart, None));
        assert_eq!(run(&mut v, "$"), VimAction::Move(Motion::LineEnd, None));
        assert_eq!(run(&mut v, "G"), VimAction::Move(Motion::DocEnd, None));
        assert_eq!(run(&mut v, "enter"), VimAction::Move(Motion::Down, None));
    }

    #[test]
    fn gg_is_two_keys() {
        let mut v = VimState::new();
        assert_eq!(run(&mut v, "g"), VimAction::Consumed);
        assert_eq!(run(&mut v, "g"), VimAction::Move(Motion::DocStart, None));
        // ge: previous word end
        run(&mut v, "g");
        assert_eq!(run(&mut v, "e"), VimAction::Move(Motion::PrevWordEnd, None));
        // g followed by something else voids the pending g (x is swallowed)
        assert_eq!(run(&mut v, "g"), VimAction::Consumed);
        assert_eq!(run(&mut v, "x"), VimAction::Consumed);
        // next x works normally
        assert_eq!(run(&mut v, "x"), VimAction::Delete(DeleteOp::Char, 1));
    }

    #[test]
    fn dd_yy_operator_doubling() {
        let mut v = VimState::new();
        assert_eq!(run(&mut v, "d"), VimAction::Consumed);
        assert_eq!(run(&mut v, "d"), VimAction::LineOp(Op::Delete, 1));
        let mut v = VimState::new();
        assert_eq!(run(&mut v, "y"), VimAction::Consumed);
        assert_eq!(run(&mut v, "y"), VimAction::LineOp(Op::Yank, 1));
        // dw deletes to word end
        let mut v = VimState::new();
        assert_eq!(run(&mut v, "d"), VimAction::Consumed);
        assert_eq!(run(&mut v, "w"), VimAction::Delete(DeleteOp::ToNextWord, 1));
        // d0 / d$ / y$ / cw
        let mut v = VimState::new();
        run(&mut v, "d");
        assert_eq!(run(&mut v, "0"), VimAction::Delete(DeleteOp::ToLineStart, 1));
        run(&mut v, "d");
        assert_eq!(run(&mut v, "$"), VimAction::Delete(DeleteOp::ToLineEnd, 1));
        run(&mut v, "y");
        assert_eq!(
            run(&mut v, "$"),
            VimAction::YankMotion(DeleteOp::ToLineEnd, 1)
        );
        run(&mut v, "c");
        assert_eq!(
            run(&mut v, "w"),
            VimAction::ChangeThenInsert(DeleteOp::ToNextWord, 1)
        );
        // de deletes to word end (inclusive)
        run(&mut v, "d");
        assert_eq!(run(&mut v, "e"), VimAction::Delete(DeleteOp::ToWordEnd, 1));
    }

    #[test]
    fn insert_entry_and_exit() {
        let mut v = VimState::new();
        for (key, at) in [
            ("i", InsertAt::Caret),
            ("a", InsertAt::Append),
            ("I", InsertAt::FirstNonBlank),
            ("A", InsertAt::LineEnd),
            ("o", InsertAt::OpenBelow),
            ("O", InsertAt::OpenAbove),
        ] {
            assert_eq!(run(&mut v, key), VimAction::EnterInsert(at));
            v.set_mode(VimMode::Insert);
            v.set_mode(VimMode::Normal);
        }
    }

    #[test]
    fn r_replaces_char() {
        let mut v = VimState::new();
        assert_eq!(run(&mut v, "r"), VimAction::Consumed);
        assert_eq!(run(&mut v, "X"), VimAction::Replace('X', 1));
        // r followed by a digit replaces with that digit (not a count!)
        assert_eq!(run(&mut v, "r"), VimAction::Consumed);
        assert_eq!(run(&mut v, "2"), VimAction::Replace('2', 1));
        // 3r2 replaces 3 chars with '2'
        assert_eq!(run(&mut v, "3"), VimAction::Consumed);
        assert_eq!(run(&mut v, "r"), VimAction::Consumed);
        assert_eq!(run(&mut v, "2"), VimAction::Replace('2', 3));
        // escape cancels the pending r (next key is a fresh command)
        run(&mut v, "r");
        assert_eq!(v.handle_key("escape", None), VimAction::Consumed);
        assert_eq!(run(&mut v, "x"), VimAction::Delete(DeleteOp::Char, 1));
        // enter also cancels (non-printable)
        run(&mut v, "r");
        assert_eq!(v.handle_key("enter", None), VimAction::Consumed);
        // CJK replacement char round-trips
        run(&mut v, "r");
        assert_eq!(run(&mut v, "你"), VimAction::Replace('你', 1));
    }

    #[test]
    fn insert_escape_returns_to_normal() {
        let mut v = VimState::new();
        v.set_mode(VimMode::Insert);
        assert_eq!(run(&mut v, "escape"), VimAction::EnterNormal);
        assert_eq!(v.mode, VimMode::Normal);
    }

    #[test]
    fn normal_mode_enter_delete_backspace() {
        let mut v = VimState::new();
        // Enter in normal moves down a line (rgpui semantics).
        assert_eq!(run(&mut v, "enter"), VimAction::Move(Motion::Down, None));
        assert_eq!(run(&mut v, "delete"), VimAction::Delete(DeleteOp::Char, 1));
        assert_eq!(
            run(&mut v, "backspace"),
            VimAction::Move(Motion::Left, None)
        );
    }

    #[test]
    fn visual_motions_and_exit() {
        let mut v = VimState::new();
        assert_eq!(run(&mut v, "v"), VimAction::EnterVisual);
        assert_eq!(v.mode, VimMode::Visual);
        assert_eq!(run(&mut v, "l"), VimAction::Move(Motion::Right, None));
        assert_eq!(run(&mut v, "y"), VimAction::YankSelection);
        // Grammar only: mode/anchor flips happen in exec.
        assert_eq!(run(&mut v, "escape"), VimAction::LeaveVisual);
        assert_eq!(v.mode, VimMode::Normal);
        assert_eq!(run(&mut v, "v"), VimAction::EnterVisual);
        assert_eq!(run(&mut v, "d"), VimAction::DeleteSelection);
        assert_eq!(run(&mut v, "escape"), VimAction::LeaveVisual);
    }

    #[test]
    fn visual_line_toggle() {
        let mut v = VimState::new();
        assert_eq!(run(&mut v, "V"), VimAction::EnterVisualLine(1));
        assert_eq!(v.mode, VimMode::Visual);
        assert!(v.visual_linewise);
        // V inside linewise leaves; v drops to charwise.
        assert_eq!(run(&mut v, "V"), VimAction::LeaveVisual);
        assert_eq!(v.mode, VimMode::Normal);
        run(&mut v, "V");
        assert_eq!(run(&mut v, "v"), VimAction::EnterVisual);
        assert!(!v.visual_linewise);
        // v inside charwise upgrades nothing — V does.
        assert_eq!(run(&mut v, "V"), VimAction::EnterVisualLine(1));
        assert!(v.visual_linewise);
        assert_eq!(run(&mut v, "escape"), VimAction::LeaveVisual);
        assert!(!v.visual_linewise);
    }

    #[test]
    fn count_prefixes_grammar() {
        let mut v = VimState::new();
        // 2dd, d2d, 2d3d, 3yy, 2cc
        assert_eq!(run(&mut v, "2"), VimAction::Consumed);
        assert_eq!(run(&mut v, "d"), VimAction::Consumed);
        assert_eq!(run(&mut v, "d"), VimAction::LineOp(Op::Delete, 2));

        assert_eq!(run(&mut v, "d"), VimAction::Consumed);
        assert_eq!(run(&mut v, "2"), VimAction::Consumed);
        assert_eq!(run(&mut v, "d"), VimAction::LineOp(Op::Delete, 2));

        for k in ["2", "d", "3"] {
            assert_eq!(run(&mut v, k), VimAction::Consumed);
        }
        assert_eq!(run(&mut v, "d"), VimAction::LineOp(Op::Delete, 6));

        for k in ["3", "y"] {
            assert_eq!(run(&mut v, k), VimAction::Consumed);
        }
        assert_eq!(run(&mut v, "y"), VimAction::LineOp(Op::Yank, 3));

        for k in ["2", "c"] {
            assert_eq!(run(&mut v, k), VimAction::Consumed);
        }
        assert_eq!(run(&mut v, "c"), VimAction::LineOp(Op::Change, 2));

        // Multi-digit with 0 (`10j`, `d10j`) vs bare `0` (`LineStart`)
        assert_eq!(run(&mut v, "0"), VimAction::Move(Motion::LineStart, None));
        assert_eq!(run(&mut v, "1"), VimAction::Consumed);
        assert_eq!(run(&mut v, "0"), VimAction::Consumed);
        assert_eq!(run(&mut v, "j"), VimAction::Move(Motion::Down, Some(10)));

        for k in ["d", "1", "0"] {
            assert_eq!(run(&mut v, k), VimAction::Consumed);
        }
        assert_eq!(
            run(&mut v, "j"),
            VimAction::LineMotionOp(Op::Delete, Motion::Down, Some(10))
        );

        // d2w / 2dw / 2d3w / db / dh / dl / dG / dgg / dge
        for k in ["2", "d", "3"] {
            assert_eq!(run(&mut v, k), VimAction::Consumed);
        }
        assert_eq!(run(&mut v, "w"), VimAction::Delete(DeleteOp::ToNextWord, 6));
        run(&mut v, "d");
        assert_eq!(run(&mut v, "b"), VimAction::Delete(DeleteOp::ToPrevWord, 1));
        run(&mut v, "d");
        assert_eq!(run(&mut v, "h"), VimAction::Delete(DeleteOp::Left, 1));
        run(&mut v, "d");
        assert_eq!(run(&mut v, "l"), VimAction::Delete(DeleteOp::Right, 1));
        run(&mut v, "d");
        assert_eq!(
            run(&mut v, "G"),
            VimAction::LineMotionOp(Op::Delete, Motion::DocEnd, None)
        );
        for k in ["d", "g"] {
            assert_eq!(run(&mut v, k), VimAction::Consumed);
        }
        assert_eq!(
            run(&mut v, "g"),
            VimAction::LineMotionOp(Op::Delete, Motion::DocStart, None)
        );
        for k in ["d", "2", "g"] {
            assert_eq!(run(&mut v, k), VimAction::Consumed);
        }
        assert_eq!(
            run(&mut v, "e"),
            VimAction::Delete(DeleteOp::ToPrevWordEnd, 2)
        );

        // G vs 1G vs 5gg, 3x, 2D, 3p, 2u, 2V
        assert_eq!(run(&mut v, "G"), VimAction::Move(Motion::DocEnd, None));
        run(&mut v, "1");
        assert_eq!(run(&mut v, "G"), VimAction::Move(Motion::DocEnd, Some(1)));
        run(&mut v, "5");
        run(&mut v, "g");
        assert_eq!(run(&mut v, "g"), VimAction::Move(Motion::DocStart, Some(5)));
        run(&mut v, "3");
        assert_eq!(run(&mut v, "x"), VimAction::Delete(DeleteOp::Char, 3));
        run(&mut v, "2");
        assert_eq!(run(&mut v, "D"), VimAction::Delete(DeleteOp::ToLineEnd, 2));
        run(&mut v, "3");
        assert_eq!(run(&mut v, "p"), VimAction::Paste(3));
        run(&mut v, "2");
        assert_eq!(run(&mut v, "u"), VimAction::Undo(2));
        run(&mut v, "2");
        assert_eq!(run(&mut v, "V"), VimAction::EnterVisualLine(2));
        // Visual mode counts (`2j`, `3gg`)
        run(&mut v, "2");
        assert_eq!(run(&mut v, "j"), VimAction::Move(Motion::Down, Some(2)));
        run(&mut v, "3");
        assert_eq!(run(&mut v, "g"), VimAction::Consumed);
        assert_eq!(run(&mut v, "g"), VimAction::Move(Motion::DocStart, Some(3)));
        assert_eq!(run(&mut v, "escape"), VimAction::LeaveVisual);

        // Escape or unknown key clears buffered count/op (never leaks).
        run(&mut v, "5");
        assert_eq!(run(&mut v, "escape"), VimAction::Consumed);
        run(&mut v, "d");
        assert_eq!(run(&mut v, "d"), VimAction::LineOp(Op::Delete, 1));

        run(&mut v, "5");
        assert_eq!(run(&mut v, "z"), VimAction::Consumed);
        assert_eq!(run(&mut v, "j"), VimAction::Move(Motion::Down, None));
    }

    #[test]
    fn cmdline_w_and_q() {
        let mut v = VimState::new();
        run(&mut v, ":");
        assert_eq!(v.cmdline(), ":");
        assert_eq!(run(&mut v, "w"), VimAction::Consumed);
        assert_eq!(v.cmdline(), ":w");
        assert_eq!(run(&mut v, "enter"), VimAction::Command(Cmd::Write));
        assert_eq!(v.cmdline(), "");

        run(&mut v, ":");
        run(&mut v, "q");
        assert_eq!(run(&mut v, "enter"), VimAction::Command(Cmd::Quit));
        // escape cancels
        run(&mut v, ":");
        run(&mut v, "w");
        assert_eq!(run(&mut v, "escape"), VimAction::Consumed);
        assert_eq!(v.cmdline(), "");
    }

    #[test]
    fn word_helpers_cjk_and_lines() {
        let text: Rope = "foo bar\nbaz".into();
        assert_eq!(word_forward(&text, 0), 4);
        assert_eq!(word_forward(&text, 4), 8);
        assert_eq!(word_backward(&text, 8), 4);
        assert_eq!(word_backward(&text, 4), 0);
        assert_eq!(line_range(&text, 0), (0, 7));
        assert_eq!(line_range(&text, 1), (8, 11));
        // CJK: char columns, not bytes
        let cjk: Rope = "你好\n世界".into();
        assert_eq!(next_char(&cjk, 0), 3);
        assert_eq!(prev_char(&cjk, 3), 0);
        assert_eq!(char_offset_in_line(&cjk, 1, 1), 10);
        assert_eq!(char_col(&cjk, 3), 1);
    }

    #[test]
    fn word_motions_punct_stops() {
        // `abc = ef`: w stops at =, then ef (the reported bug).
        let text: Rope = "abc = ef".into();
        assert_eq!(word_forward(&text, 0), 4); // -> `=`
        assert_eq!(word_forward(&text, 4), 6); // -> `ef`
        assert_eq!(word_backward(&text, 6), 4);
        assert_eq!(word_backward(&text, 4), 0);
        // `foo.bar`: punct run is its own word.
        let dots: Rope = "foo.bar".into();
        assert_eq!(word_forward(&dots, 0), 3); // -> `.`
        assert_eq!(word_forward(&dots, 3), 4); // -> `bar`
        assert_eq!(word_backward(&dots, 4), 3);
        // Punct run of several chars is one stop.
        let many: Rope = "a == b".into();
        assert_eq!(word_forward(&many, 0), 2); // -> `==`
        assert_eq!(word_forward(&many, 2), 5); // -> `b`
    }

    #[test]
    fn word_motions_markdown_syntax() {
        // `**bold**` from the start lands at `bold`, not at the second `*`.
        let md: Rope = "**bold** text".into();
        assert_eq!(word_forward(&md, 0), 2); // -> `bold`
        assert_eq!(word_forward(&md, 2), 6); // -> closing `**`
        assert_eq!(word_forward(&md, 6), 9); // -> `text`
                                             // Inline code: backtick run is one stop.
        let code: Rope = "`code` x".into();
        assert_eq!(word_forward(&code, 0), 1); // -> `code`
        assert_eq!(word_forward(&code, 1), 5); // -> closing backtick
    }

    #[test]
    fn word_motions_empty_line_is_a_stop() {
        let text: Rope = "a\n\nb".into();
        // w from `a` stops on the empty line (offset 2), then on `b`.
        assert_eq!(word_forward(&text, 0), 2);
        assert_eq!(word_forward(&text, 2), 3);
        // b mirrors: from `b` back to the empty line, then to `a`.
        assert_eq!(word_backward(&text, 3), 2);
        assert_eq!(word_backward(&text, 2), 0);
        // e stops on the empty line too.
        assert_eq!(word_end(&text, 0), 2);
        // ge from `b` stops on the empty line first (vim: empty lines are
        // word stops for ge too, not skipped).
        assert_eq!(word_end_backward(&text, 3), 2);
    }

    #[test]
    fn word_motions_cjk_one_word() {
        // Strict vim default: a CJK run is ONE word (`你好世界` jumps whole).
        let cjk: Rope = "你好世界 abc".into();
        assert_eq!(word_forward(&cjk, 0), 13); // -> `abc`
        assert_eq!(word_backward(&cjk, 13), 0);
        // e from the CJK start rests on the last CJK char.
        assert_eq!(word_end(&cjk, 0), 9);
        // Mixed run boundary: CJK followed directly by punct.
        let mixed: Rope = "你好,x".into();
        assert_eq!(word_forward(&mixed, 0), 6); // -> `,`
    }

    #[test]
    fn word_motions_mixed_width_runs() {
        // Regression: the run loops advanced by the FIRST char's byte length,
        // so `w` on an ASCII-led CJK run landed mid-char (char_col's slice
        // panicked — the hold-`w` crash) and `e` on a CJK-led ASCII tail
        // overshot the buffer end (prev_char panicked).
        let text: Rope = "iPhone手机 rest".into();
        assert_eq!(word_forward(&text, 0), 13);
        assert_eq!(word_backward(&text, 13), 0);
        assert_eq!(word_end(&text, 0), 9); // 机
        assert_eq!(word_end(&text, 9), 16); // t
        assert_eq!(word_end_backward(&text, 13), 9);
        let crash: Rope = "a你好啊 x".into();
        assert_eq!(char_col(&crash, word_forward(&crash, 0)), 5);
        let led: Rope = "x 你好ab c".into();
        assert_eq!(word_forward(&led, 0), 2);
        assert_eq!(word_forward(&led, 2), 11);
        assert_eq!(word_end(&led, 0), 9); // b
        assert_eq!(run_end(&led, 2), 9);
    }

    #[test]
    fn word_end_motions() {
        let text: Rope = "abc = ef".into();
        // e from `a` rests on `c`; again rests on `=`; again on `f`.
        assert_eq!(word_end(&text, 0), 2);
        assert_eq!(word_end(&text, 2), 4);
        assert_eq!(word_end(&text, 4), 7);
        // Mid-word: e goes to this word's end.
        assert_eq!(word_end(&text, 1), 2);
        // ge from `e` (of ef) rests on `=`.
        assert_eq!(word_end_backward(&text, 6), 4);
    }

    #[test]
    fn dw_de_ranges() {
        // dw on `abc` of `abc = ef` deletes only `abc` (to the `=`).
        let text: Rope = "abc = ef".into();
        assert_eq!(
            delete_range_for(DeleteOp::ToNextWord, 1, &text, 0),
            Some(0..4)
        );
        // 2dw spans two words (`abc = `).
        assert_eq!(
            delete_range_for(DeleteOp::ToNextWord, 2, &text, 0),
            Some(0..6)
        );
        // dw on the last word of a line stops at the line end (never eats `\n`).
        let last: Rope = "ef\nghi".into();
        assert_eq!(
            delete_range_for(DeleteOp::ToNextWord, 1, &last, 0),
            Some(0..2)
        );
        // 2dw across line end: step 1 lands on `def` (row 0), step 2 clamps to row 0 end.
        let two_on_line: Rope = "abc def\nghi".into();
        assert_eq!(
            delete_range_for(DeleteOp::ToNextWord, 2, &two_on_line, 0),
            Some(0..7)
        );
        // 2dw starting on single-word line crosses into next line and stops at its word.
        let cross: Rope = "abc\ndef ghi".into();
        assert_eq!(
            delete_range_for(DeleteOp::ToNextWord, 2, &cross, 0),
            Some(0..8)
        );
        // de deletes through the end of the word (inclusive); 2de through 2nd word end.
        assert_eq!(
            delete_range_for(DeleteOp::ToWordEnd, 1, &text, 0),
            Some(0..3)
        );
        assert_eq!(
            delete_range_for(DeleteOp::ToWordEnd, 2, &text, 0),
            Some(0..5)
        );
        // db / 2db delete backward; dh / dl delete left / right clamped to line.
        assert_eq!(
            delete_range_for(DeleteOp::ToPrevWord, 1, &text, 6),
            Some(4..6)
        );
        assert_eq!(
            delete_range_for(DeleteOp::ToPrevWord, 2, &text, 6),
            Some(0..6)
        );
        assert_eq!(delete_range_for(DeleteOp::Left, 2, &text, 3), Some(1..3));
        assert_eq!(delete_range_for(DeleteOp::Left, 1, &text, 0), None);
        assert_eq!(delete_range_for(DeleteOp::Right, 2, &text, 0), Some(0..2));
    }

    #[test]
    fn x_at_line_end_deletes_leftward() {
        // `x` with the caret past the last char deletes that char.
        let text: Rope = "abc".into();
        assert_eq!(delete_range_for(DeleteOp::Char, 1, &text, 3), Some(2..3));
        assert_eq!(delete_range_for(DeleteOp::Char, 2, &text, 3), Some(1..3));
        // On an empty line there is nothing to delete.
        let empty: Rope = "".into();
        assert_eq!(delete_range_for(DeleteOp::Char, 1, &empty, 0), None);
        // Mid-line deletes forward; count clamps to line end (never eats `\n`).
        assert_eq!(delete_range_for(DeleteOp::Char, 1, &text, 1), Some(1..2));
        let multi: Rope = "abc\ndef".into();
        assert_eq!(delete_range_for(DeleteOp::Char, 5, &multi, 1), Some(1..3));
    }
}
