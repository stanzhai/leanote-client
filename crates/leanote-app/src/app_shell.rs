//! The main window: login form (right pane) → full-sync progress → Wake
//! three-pane shell (ADR-0003). Ticket 09: selectable nav + filtered list +
//! read-only Markdown reader, star toggle, trash actions.

use crate::browse::{self, DropTarget};
use crate::conflict_bar;
use crate::i18n::{self, Lang};
use crate::theme::{self, Material};
use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::base::motion;
use gpui_kit::base::Scrollbar;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::combobox::{Combobox, ComboboxEvent, ComboboxState};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{
    Backspace, Delete, Editor, EditorState, Enter, Escape, IndentInline, Input, InputEvent,
    InputState, MoveDown, MoveLeft, MoveRight, MoveUp, OutdentInline,
};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::resizable_panel;
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::text::TextView;
use gpui_kit::component::text::TextViewStyle;
use gpui_kit::component::IndexPath;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, IconName, InteractiveElementExt, Sizable, WindowExt as _,
};
use gpui_kit::div;
use gpui_kit::prelude::*;
use gpui_kit::{
    px, rems, AnyElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, SharedString,
    Task, UniformListScrollHandle, Window, WindowControlArea,
};
use leanote_core::nav::{notebook_nodes, NavNode};
use leanote_core::sync::{Api, NoProgress, SyncProgress, SyncStats};
use std::sync::{Arc, Mutex};

/// Default pane widths (ADR-0003). Issue 18: user-resizable, persisted;
/// these are the first-run and reset values. Left starts at its drag
/// minimum — the sidebar only needs icon + title + count.
const LEFT_W: f32 = 150.;
const MID_W: f32 = 240.;
/// Issue 18: drag ranges for the left/middle panes.
const LEFT_RANGE: (f32, f32) = (150., 400.);
const MID_RANGE: (f32, f32) = (240., 600.);
/// Issue 18: uniform note-row height — py 4 + title 19 + meta 20 + excerpt
/// 20 + 2× 1px gaps = 65px.
const NOTE_ROW_H: f32 = 65.;
/// Issue 23 #11: 1px divider under each note row (except the last) —
/// `theme::border(dark)`, auto-adapting to light/dark.
const NOTE_ROW_DIVIDER_H: f32 = 1.;
/// Recent list cap — one source of truth for the list query AND the nav
/// badge count (issue: badge must equal what Recent actually shows).
const RECENT_LIMIT: usize = 20;
/// macOS transparent titlebar height, same material as the sidebar.
const TITLEBAR_H: f32 = 44.;

/// Self-drawn caption-button metrics (ADR-0011): three 44×32 buttons
/// flush to the window's top-right corner on Windows/Linux.
const WIN_CONTROL_W: f32 = 44.;
const WIN_CONTROL_H: f32 = 32.;
/// Total overlay width; the editor title row reserves it so the toolbar
/// never slides under the caption band.
const WIN_CONTROLS_W: f32 = WIN_CONTROL_W * 3.;
/// Settings left-nav index of 关于 (last row of the section list in
/// `open_settings`) — where the update toast lands (ADR-0016).
const ABOUT_SECTION: usize = 4;

pub enum Phase {
    Login,
    SigningIn,
    /// Progress lines from full_sync, newest last. `done/total` carry the
    /// deterministic content stage (None until it starts or when total=0).
    Syncing {
        lines: Vec<SharedString>,
        done: usize,
        total: usize,
    },
    /// Full sync finished → summary card + "start" button → Shell.
    SyncDone(Box<SyncSummary>),
    /// Sync done → three-pane shell.
    Shell,
    /// Login or sync failed → back to login with an error line.
    Failed {
        error: SharedString,
    },
}

pub(crate) struct SyncSummary {
    notebooks: usize,
    notes: usize,
    contents: usize,
    tags: usize,
    content_failures: usize,
}

#[derive(Clone, Copy)]
enum Group {
    Notebooks,
    Tags,
}

/// Which conflict-bar button was pressed (ticket 14).
#[derive(Clone, Copy)]
enum ConflictChoice {
    UseLocal,
    UseServer,
    KeepBoth,
}

#[derive(Clone)]
enum NavEdit {
    /// Move this notebook: picking the target parent (New/Rename moved to
    /// a modal dialog, see `notebook_name_dialog`).
    MoveNotebook { id: leanote_core::Id },
    /// Issue 18: move this note to another notebook — the middle list
    /// swaps to a target picker.
    MoveNote { id: leanote_core::Id },
    /// Feature 3: batch move — same picker, commits to every
    /// multi-selected note at once.
    MoveNoteBatch,
    /// Rename this tag.
    RenameTag {
        old: String,
        name: gpui_kit::Entity<InputState>,
    },
}

/// What the middle list is filtered to (left-nav selection).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NavSelection {
    Recent,
    Starred,
    Trash,
    Notebook(String),
    Tag(String),
}

/// Issue 19: nav selection ↔ prefs tag ("recent"/"starred"/"trash"/
/// "notebook"/"tag", id "" for fixed ones).
fn nav_selection_key(nav: &NavSelection) -> (String, String) {
    match nav {
        NavSelection::Recent => ("recent".into(), String::new()),
        NavSelection::Starred => ("starred".into(), String::new()),
        NavSelection::Trash => ("trash".into(), String::new()),
        NavSelection::Notebook(id) => ("notebook".into(), id.clone()),
        NavSelection::Tag(tag) => ("tag".into(), tag.clone()),
    }
}

fn nav_from_key(kind: &str, id: &str) -> Option<NavSelection> {
    match kind {
        "recent" => Some(NavSelection::Recent),
        "starred" => Some(NavSelection::Starred),
        "trash" => Some(NavSelection::Trash),
        "notebook" => Some(NavSelection::Notebook(id.into())),
        "tag" => Some(NavSelection::Tag(id.into())),
        _ => None,
    }
}

/// ADR-0015: the four embedding settings inputs, created once when the
/// settings dialog opens (they must outlive the dialog's per-frame
/// rebuilds, like the theme ComboboxState entity).
#[derive(Clone)]
struct EmbedInputs {
    base: gpui_kit::Entity<InputState>,
    key: gpui_kit::Entity<InputState>,
    model: gpui_kit::Entity<InputState>,
    dim: gpui_kit::Entity<InputState>,
}

pub struct AppShell {
    phase: Phase,
    lang: Lang,
    /// Active account's UserId (rows are scoped per user db); "user1" until
    /// login re-keys it.
    user_id: String,
    /// Review item 2/3: outcome of the last incr sync (startup + SyncNow).
    sync_status: Option<Result<SharedString, SharedString>>,
    /// True while a background sync runs — drives the spinning footer
    /// icon (Button::loading) and guards re-entrancy.
    syncing: bool,
    /// Local edits not yet pushed (notes/notebooks/tags IsDirty=1) —
    /// recomputed in invalidate_lists(); drives the pending-sync icon.
    pending_sync: bool,
    data_dir: std::path::PathBuf,
    host: gpui_kit::Entity<InputState>,
    email: gpui_kit::Entity<InputState>,
    password: gpui_kit::Entity<InputState>,
    /// Login/autosave/export futures; dropped (cancelled) with the entity
    /// or on the next write to this slot.
    _task: Option<Task<()>>,
    /// Sync futures — a SEPARATE slot: every `_task` write (autosave
    /// timer, export panel, image save) drops the previous task, which
    /// used to cancel an in-flight sync's completion: the pull landed in
    /// the DB but the notify never fired, so an open reader stayed stale
    /// until the user switched notes.
    sync_task: Option<Task<()>>,
    /// ADR-0015: embedding index state — last test-connection result
    /// (Ok = vector dim), rebuild progress (done, total), and a busy
    /// flag shared by rebuild + the incremental indexer.
    embed_test: Option<Result<u32, String>>,
    embed_testing: bool,
    reindex_progress: Option<(usize, usize)>,
    index_busy: bool,
    /// Incremental indexer future — own slot so `_task` writes (autosave
    /// timers, exports) never cancel an in-flight embed pass.
    index_task: Option<Task<()>>,
    /// Self-update (updater.rs, ADR-0016): what Settings → 关于 shows.
    /// `update_task` owns the check / download / install future.
    update: crate::updater::Status,
    update_task: Option<Task<()>>,
    /// Section the next `open_settings` lands on (the update toast opens
    /// 关于); None = the first section.
    settings_section: Option<usize>,
    // --- Ticket 09 browse state ---
    nav: NavSelection,
    notebooks_open: bool,
    tags_open: bool,
    /// Note currently shown in the reader (kept across list re-filters
    /// until the selection changes).
    selected: Option<leanote_core::Id>,
    /// Feature 3 multi-select: ids beyond `selected` picked with
    /// ⇧-range/⌘-toggle. Empty = plain single-select. `selected` stays
    /// the anchor-carrying "last clicked" note for the reader pane.
    selected_ids: Vec<leanote_core::Id>,
    /// Where a ⇧ click extends from (last clicked row).
    sel_anchor: Option<leanote_core::Id>,
    /// Issue 19: focus mode — hide left + middle panes (⇧⌘F toggles).
    focus_mode: bool,
    /// Issue 21 需求10: ⌘T full-window markdown preview (reader or
    /// editor source rendered edge-to-edge; ESC/⌘T leaves).
    full_preview: bool,
    /// Focus target while the full-window preview is open: without a
    /// focused element the key dispatch path skips this shell's nodes
    /// entirely, and ESC would stop working.
    preview_focus: gpui_kit::FocusHandle,
    /// UI round 10 #7: permanent focus target on the root so ⌘K/⌘, dispatch
    /// even when no input has focus (gpui routes actions down the focus
    /// chain; an unfocused window falls off it).
    root_focus: gpui_kit::FocusHandle,
    /// Ticket 15: export outcome shown inline in the reader toolbar
    /// (e.g. PDF-fell-back-to-HTML reason). Cleared on selection change.
    export_status: Option<SharedString>,
    /// Open image right-click menu (menu entity + window position).
    /// Item 6 of the UI batch: 复制图片 / 另存为….
    image_menu: Option<(
        gpui_kit::Entity<gpui_kit::component::menu::PopupMenu>,
        gpui_kit::Point<gpui_kit::Pixels>,
    )>,
    /// Ticket 13: ⌘K search overlay (dialog-hosted palette + last rows).
    search: crate::search_overlay::SearchOverlay,
    search_rows: Vec<crate::search_overlay::ResultRow>,
    /// Latest committed query (debounce re-entry takes the newest).
    search_query: String,
    /// Debounced ⌘K search task (issue 17 Q6).
    search_task: Option<Task<()>>,
    // --- Ticket 12 rich-text state ---
    /// Set after a successful Convert to Markdown; cleared when the
    /// selection changes. Rendered as a one-line feedback next to the badge.
    converted_note: Option<leanote_core::Id>,
    // --- Ticket 11 nav management ---
    nav_edit: Option<NavEdit>,
    // --- Ticket 10 editor state ---
    /// Edit mode for `selected` (only entered for live IsMarkdown notes).
    pub(crate) editing: Option<EditState>,
    /// 斜杠面板（ADR-0011）：编辑器内 `/` 触发的 4×4 命令格；None = 关。
    pub(crate) slash_panel: Option<crate::slash_panel::SlashPanel>,
    /// List caches — invalidated by invalidate_lists() on any mutation
    /// (select/sync/save/nav edit/...). Avoids re-querying the DB every frame.
    cached_notebook_nodes: Option<Vec<NavNode>>,
    cached_tag_nodes: Option<Vec<NavNode>>,
    cached_notebook_names: Option<std::collections::HashMap<String, String>>,
    cached_visible_notes: Option<Vec<leanote_core::NoteMeta>>,
    /// Scroll handles for the virtualized lists.
    notes_scroll: UniformListScrollHandle,
    notebooks_scroll: UniformListScrollHandle,
    tags_scroll: UniformListScrollHandle,
    // --- Issue 17 vim mode (ADR-0004) ---
    /// Pure key-grammar state machine; side effects execute in the shell.
    vim: crate::vim::VimState,
    /// Vim enabled (toolbar toggle; persisted as prefs.vim_default).
    vim_enabled: bool,
    // --- Notebook sidebar drag-reorder (ticket 11 follow-up) ---
    /// Drop target under the pointer while a notebook row is dragged.
    /// None = no valid target. Lives on the shell: rows are rebuilt every
    /// frame, so nothing can live in the row closures.
    notebook_drag_target: Option<crate::browse::DropTarget>,
    // --- Issue 41 motion pass ---
    /// Nav row under the pointer (drives the hover fade). Hover lives on
    /// the shell for the same reason notebook_drag_target does: rows are
    /// rebuilt every frame, nothing can live in the row closures.
    hover_nav: Option<String>,
    /// Note-list row under the pointer, same lifecycle.
    hover_note: Option<leanote_core::Id>,
}

/// Right-pane edit mode (issues 10+17): title + source editor with syntax
/// highlighting. Buffer lives in the kit's EditorState so IME composition is
/// handled entirely by the kit; `saved_content` is the last persisted text so
/// an unchanged editor never writes to the store (issue 17 Q2/Q8).
pub(crate) struct EditState {
    note_id: leanote_core::Id,
    title: gpui_kit::Entity<InputState>,
    pub(crate) content: gpui_kit::Entity<EditorState>,
    /// Last persisted content — auto-save compares against it.
    saved_content: String,
    /// True when the buffer has changed since last persist (drives autosave).
    dirty: bool,
    /// Show rendered preview instead of source.
    pub(crate) preview: bool,
    /// Set for one frame after a save, to flash "Saved".
    saved_flash: bool,
    /// Issue 23 #6: working copy of tags (status bar chips); Some(≠ store
    /// value) marks dirty so the next autosave flushes them too.
    tags: Vec<String>,
    /// Issue 23 #6: last persisted UpdatedTime (ms epoch), status bar right.
    updated_time: i64,
    /// Issue 23 #6: tag-add input in the status bar (empty text).
    tag_input: gpui_kit::Entity<InputState>,
}

/// Progress sink that forwards full_sync lines into a channel the UI drains.
/// Ticks travel as `@done/total` — note() and tick() share one channel so
/// ordering with the text lines is preserved.
struct ChannelProgress(Arc<Mutex<smol::channel::Sender<String>>>);

impl SyncProgress for ChannelProgress {
    fn note(&self, msg: String) {
        // ponytail: try_send, dropped lines only cost progress granularity
        let _ = self.0.lock().unwrap().try_send(msg);
    }
    fn tick(&self, done: usize, total: usize) {
        let _ = self.0.lock().unwrap().try_send(format!("@{done}/{total}"));
    }
}

impl AppShell {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
        data_dir: std::path::PathBuf,
        lang: Lang,
        signed_in: bool,
        // Signed-in account's user id (None → still "user1" placeholder).
        user_id: Option<String>,
        fake_prefill: Option<(&str, &str, &str)>,
        // Last account (host, email) for login prefill after logout.
        remembered: Option<(String, String)>,
    ) -> Self {
        // Fake prefill wins (dev override); else remembered account.
        let prefill = fake_prefill
            .map(|(h, e, _)| (h.to_string(), e.to_string()))
            .or(remembered);
        let host = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("https://leanote.com");
            if let Some((h, _)) = &prefill {
                s = s.default_value(h);
            }
            s
        });
        let email = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("user@example.com");
            if let Some((_, e)) = &prefill {
                s = s.default_value(e);
            }
            s
        });
        let password = cx.new(|cx| {
            // No placeholder: host+email are prefilled, password is the
            // only thing left to type — a masked-bullets hint adds nothing.
            let mut s = InputState::new(window, cx).masked(true);
            if let Some((_, _, p)) = fake_prefill {
                s = s.default_value(p);
            }
            s
        });
        let prefs = crate::prefs::Prefs::load(&data_dir);
        // Enter in the password field submits.
        let pw = password.clone();
        cx.subscribe(&pw, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.start_login(cx);
            }
        })
        .detach();

        let mut shell = Self {
            // Returning user: straight to the shell (startup incr-sync is
            // ticket 04 territory, not this one).
            phase: if signed_in {
                Phase::Shell
            } else {
                Phase::Login
            },
            lang,
            user_id: user_id.unwrap_or_else(|| "user1".to_string()),
            sync_status: None,
            syncing: false,
            pending_sync: false,
            vim_enabled: prefs.vim_default,
            notebook_drag_target: None,
            hover_nav: None,
            hover_note: None,
            data_dir,
            host,
            email,
            password,
            _task: None,
            sync_task: None,
            embed_test: None,
            embed_testing: false,
            reindex_progress: None,
            index_busy: false,
            index_task: None,
            update: crate::updater::Status::Idle,
            update_task: None,
            settings_section: None,
            nav: prefs
                .nav
                .selection
                .as_ref()
                .and_then(|(k, id)| nav_from_key(k, id))
                .unwrap_or(NavSelection::Recent),
            notebooks_open: prefs.nav.notebooks_open,
            tags_open: prefs.nav.tags_open,
            selected: None,
            selected_ids: Vec::new(),
            sel_anchor: None,
            focus_mode: false,
            full_preview: false,
            preview_focus: cx.focus_handle(),
            root_focus: cx.focus_handle(),
            export_status: None,
            image_menu: None,
            search: crate::search_overlay::SearchOverlay::new(window, cx),
            search_rows: Vec::new(),
            search_query: String::new(),
            search_task: None,
            converted_note: None,
            nav_edit: None,
            editing: None,
            slash_panel: None,
            cached_notebook_nodes: None,
            cached_tag_nodes: None,
            cached_notebook_names: None,
            cached_visible_notes: None,
            notes_scroll: UniformListScrollHandle::new(),
            notebooks_scroll: UniformListScrollHandle::new(),
            tags_scroll: UniformListScrollHandle::new(),
            vim: crate::vim::VimState::new(),
        };
        // Issue 20 made the accordions exclusive, which let one session's
        // "I looked at Tags" persist as "Notebooks collapsed" forever.
        // Notebooks are the primary tree: open them every launch; Tags
        // keep whatever the user left (both open is fine — the header
        // scroll area fits them).
        if !shell.notebooks_open {
            shell.notebooks_open = true;
            let mut p = crate::prefs::Prefs::load(&shell.data_dir);
            p.nav.notebooks_open = true;
            p.save(&shell.data_dir);
        }
        // Issue 19 #10: restore the last selected note when it still exists.
        if let Some(id) = prefs.nav.last_note.clone().map(leanote_core::Id) {
            let exists = shell
                .store()
                .and_then(|s| s.get_note_any(&id).ok())
                .flatten()
                .is_some();
            if exists {
                shell.selected = Some(id);
                // Restore in the rendered preview, matching a plain click.
                shell.start_editing(window, cx, false);
            }
        }
        // Park focus on the root so app-scope actions (⌘K/⌘S/⌘N/⌘,)
        // dispatch before the user clicks anything: gpui routes actions
        // down the focus chain, and an unfocused window falls off it.
        // A later focus (login input, note click) replaces this cleanly.
        window.focus(&shell.root_focus, cx);
        // Prefilled login (logout → relaunch): host+email filled, jump
        // straight to the password field.
        if matches!(shell.phase, Phase::Login)
            && prefill
                .as_ref()
                .is_some_and(|(h, e)| !h.is_empty() && !e.is_empty())
        {
            shell.password.update(cx, |s, cx| s.focus(window, cx));
        }
        shell
    }

    pub fn start_login(&mut self, cx: &mut gpui_kit::Context<Self>) {
        let (host, email, password) = (
            self.host.read(cx).value().to_string(),
            self.email.read(cx).value().to_string(),
            self.password.read(cx).value().to_string(),
        );
        if host.is_empty() || email.is_empty() || password.is_empty() {
            return;
        }
        if !matches!(self.phase, Phase::Login | Phase::Failed { .. }) {
            return; // already in flight or done
        }
        self.phase = Phase::SigningIn;
        cx.notify();
        self.run_login_sync(host, email, password, cx);
    }

    /// Login → full_sync on a background thread; progress streams back.
    fn run_login_sync(
        &mut self,
        host: String,
        email: String,
        password: String,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let (tx, rx) = smol::channel::unbounded::<String>();
        let tx = Arc::new(Mutex::new(tx));
        let dir = self.data_dir.clone();
        let progress = ChannelProgress(tx);

        // Login + sync are blocking ureq calls — off the UI thread.
        let work = cx.background_spawn(async move {
            let result: Result<(String, SyncStats), String> = (|| {
                let Ok(store) = leanote_core::Store::open(dir.clone(), "user1".into()) else {
                    return Err("cannot open local store".into());
                };
                let account =
                    Api::login(&host, &email, &password, &store).map_err(|e| e.to_string())?;
                // Re-open the store keyed to the real user so synced rows land
                // under the account that owns them.
                let Ok(store) = leanote_core::Store::open(dir, account.user_id.clone()) else {
                    return Err("cannot open local store".into());
                };
                let api = Api::for_account(&account);
                let uid = account.user_id.clone();
                leanote_core::sync::full_sync(&api, &store, &progress)
                    .map(|s| (uid, s))
                    .map_err(|e| e.to_string())
            })();
            result
        });

        // Await the work on the app thread; stream progress meanwhile.
        // The channel closes when the background task drops its sender, so
        // recv() ends exactly when the work does — one drain, no extra spawn.
        self._task = Some(cx.spawn(async move |this, cx| {
            let mut lines: Vec<SharedString> = Vec::new();
            let mut done_total: Option<(usize, usize)> = None;
            let result = loop {
                // Poll the channel to completion; the sender dies with `work`.
                match rx.recv().await {
                    Ok(msg) => {
                        // `@d/t` = deterministic tick; anything else is a
                        // text line for the log view.
                        let tick = msg.strip_prefix('@').and_then(|s| {
                            let (d, t) = s.split_once('/')?;
                            Some((d.parse::<usize>().ok()?, t.parse::<usize>().ok()?))
                        });
                        match tick {
                            Some((done, total)) => done_total = Some((done, total)),
                            None => {
                                lines.push(msg.into());
                                if lines.len() > 200 {
                                    lines.remove(0); // keep the tail
                                }
                            }
                        }
                        let snapshot = lines.clone();
                        let progress = done_total;
                        let _ = this.update(cx, |shell, cx| {
                            if matches!(shell.phase, Phase::SigningIn) {
                                shell.phase = Phase::Syncing {
                                    lines: snapshot,
                                    done: progress.map_or(0, |p| p.0),
                                    total: progress.map_or(0, |p| p.1),
                                };
                                cx.notify();
                            } else if let Phase::Syncing { lines, done, total } = &mut shell.phase {
                                *lines = snapshot;
                                if let Some((d, t)) = progress {
                                    *done = d;
                                    *total = t;
                                }
                                cx.notify();
                            }
                        });
                    }
                    Err(_) => break work.await,
                }
            };
            let _ = this.update(cx, |shell, cx| {
                match result {
                    Ok((user_id, stats)) => {
                        shell.user_id = user_id;
                        shell.phase = Phase::SyncDone(Box::new(SyncSummary {
                            notebooks: stats.notebooks,
                            notes: stats.notes,
                            contents: stats.contents,
                            tags: stats.tags,
                            content_failures: stats.content_failures.len(),
                        }));
                        shell.invalidate_lists();
                        // ADR-0015: first full sync → embed everything new.
                        shell.kick_embedding_indexer(cx);
                    }
                    Err(e) => {
                        leanote_core::logging::log("sync", &e);
                        shell.phase = Phase::Failed { error: e.into() };
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Review item 2: background incr sync for the signed-in account
    /// (startup + SyncNow). Failure is non-blocking — logged + shown in the
    /// identity area.
    pub(crate) fn sync_now(&mut self, cx: &mut gpui_kit::Context<Self>) {
        if self.syncing {
            return; // one sync at a time — re-entrancy guard
        }
        let Some(acct) = self.store().and_then(|s| s.active_account().ok().flatten()) else {
            return;
        };
        self.syncing = true;
        cx.notify(); // spinner on
        let dir = self.data_dir.clone();
        let uid = acct.user_id.clone();
        let work = cx.background_spawn(async move {
            (|| {
                let store = leanote_core::Store::open(dir, uid).map_err(|e| e.to_string())?;
                let api = Api::for_account(&acct);
                let stats = leanote_core::sync::incr_sync(&api, &store, &NoProgress)
                    .map_err(|e| e.to_string())?;
                Ok::<_, String>(stats)
            })()
        });
        // `sync_task`, never `_task`: an autosave/export/image-save write
        // to `_task` must not cancel this completion — it is what repaints
        // the reader with the just-pulled content.
        self.sync_task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |shell, cx| {
                shell.syncing = false;
                match &result {
                    Ok(_) => {
                        shell.sync_status = Some(Ok("sync ok".into()));
                        // ADR-0015: fresh server rows → embed new/changed notes.
                        shell.kick_embedding_indexer(cx);
                    }
                    Err(e) => {
                        leanote_core::logging::log("sync", e);
                        shell.sync_status = Some(Err(e.clone().into()));
                    }
                }
                shell.invalidate_lists();
                cx.notify();
            });
        }));
    }

    /// 强制从服务端同步：先跑一次增量（把本地未推送的改动推上去，
    /// 避免全量覆盖丢数据），成功后 `full_sync` 从 USN −1 重拉并重下
    /// 所有正文（apply_sync_notes 在冲突时清空 Content，JS InitSync 语义）。
    pub(crate) fn force_sync_now(&mut self, cx: &mut gpui_kit::Context<Self>) {
        if self.syncing {
            return;
        }
        let Some(acct) = self.store().and_then(|s| s.active_account().ok().flatten()) else {
            return;
        };
        self.syncing = true;
        cx.notify();
        let dir = self.data_dir.clone();
        let uid = acct.user_id.clone();
        let work = cx.background_spawn(async move {
            (|| {
                let store = leanote_core::Store::open(dir, uid).map_err(|e| e.to_string())?;
                let api = Api::for_account(&acct);
                // push pending locals first; abort the force on failure so a
                // dead server never clobbers un-pushed edits
                leanote_core::sync::incr_sync(&api, &store, &NoProgress)
                    .map_err(|e| e.to_string())?;
                leanote_core::sync::full_sync(&api, &store, &NoProgress)
                    .map_err(|e| e.to_string())?;
                Ok::<_, String>(())
            })()
        });
        self.sync_task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |shell, cx| {
                shell.syncing = false;
                match &result {
                    Ok(()) => {
                        shell.sync_status = Some(Ok("sync ok".into()));
                        shell.kick_embedding_indexer(cx);
                    }
                    Err(e) => {
                        leanote_core::logging::log("sync", e);
                        shell.sync_status = Some(Err(e.clone().into()));
                    }
                }
                shell.invalidate_lists();
                cx.notify();
            });
        }));
    }

    /// ADR-0015: embedding config from prefs; None (or base/model empty)
    /// = pure FTS5 full-text search.
    fn embedding_cfg(&self) -> Option<leanote_core::embed::EmbeddingConfig> {
        crate::prefs::Prefs::load(&self.data_dir)
            .search
            .embedding
            .filter(|c| !c.base_url.trim().is_empty() && !c.model.trim().is_empty())
    }

    /// ADR-0015: background incremental embedding indexer — embeds notes
    /// whose content_hash changed / embedding is missing (batches of 16
    /// inside core). Failures are logged and retried on the next trigger
    /// (post-sync / next debounced save); never blocks the UI.
    fn kick_embedding_indexer(&mut self, cx: &mut gpui_kit::Context<Self>) {
        if self.index_busy {
            return;
        }
        let Some(cfg) = self.embedding_cfg() else {
            return;
        };
        self.index_busy = true;
        let dir = self.data_dir.clone();
        let uid = self.user_id.clone();
        let work = cx.background_spawn(async move {
            (|| {
                let mut store = leanote_core::Store::open(dir, uid).map_err(|e| e.to_string())?;
                store.embed_stale(&cfg, |_, _| {}).map_err(|e| e)
            })()
        });
        self.index_task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |shell, cx| {
                shell.index_busy = false;
                if let Err(e) = &result {
                    leanote_core::logging::log("embed", e);
                }
                cx.notify();
            });
        }));
    }

    /// ADR-0015: persist the embedding fields from the settings dialog
    /// (write-through, like every other settings row). Empty base/model
    /// clears the config → FTS-only search.
    fn set_embedding_prefs(
        &mut self,
        base: String,
        key: String,
        model: String,
        dim: Option<u32>,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let dir = self.data_dir.clone();
        let mut p = crate::prefs::Prefs::load(&dir);
        let base = base.trim().to_string();
        let model = model.trim().to_string();
        p.search.embedding = if base.is_empty() || model.is_empty() {
            None
        } else {
            Some(leanote_core::embed::EmbeddingConfig {
                base_url: base,
                api_key: key,
                model,
                dim,
            })
        };
        p.save(&dir);
        self.kick_embedding_indexer(cx);
        cx.notify();
    }

    /// Reads the four settings inputs and persists them (input change
    /// handler — every keystroke writes prefs.json, same live-apply
    /// convention as the other rows).
    fn save_embedding_inputs(&mut self, inputs: &EmbedInputs, cx: &mut gpui_kit::Context<Self>) {
        let base = inputs.base.read(cx).value().to_string();
        let key = inputs.key.read(cx).value().to_string();
        let model = inputs.model.read(cx).value().to_string();
        let dim = inputs.dim.read(cx).value().trim().parse::<u32>().ok();
        self.set_embedding_prefs(base, key, model, dim, cx);
    }

    /// ADR-0016: look for a newer release. `auto` is the background pass
    /// (every [`crate::updater::CHECK_INTERVAL`] and once the shell is
    /// up): it honours the automatic-update pref, stages an installable
    /// find right away and stays silent on failure; a manual check only
    /// reports. Nothing runs while a check, download or install is in
    /// flight.
    pub(crate) fn check_for_update(&mut self, auto: bool, cx: &mut gpui_kit::Context<Self>) {
        if !matches!(self.phase, Phase::Shell) || self.update.is_busy() {
            return;
        }
        if auto && !crate::prefs::Prefs::load(&self.data_dir).auto_update {
            return;
        }
        self.update = crate::updater::Status::Checking;
        cx.notify();
        let dir = self.data_dir.join("updates");
        let lang = self.lang;
        let work = cx.background_spawn(async move {
            // The staged build of the version now running is obsolete.
            crate::updater::discard_staged(&dir, crate::updater::VERSION);
            crate::updater::fetch_latest()
        });
        self.update_task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let found = this
                .update(cx, |shell, cx| shell.update_checked(auto, result, cx))
                .unwrap_or(false);
            if found && auto {
                update_toast(i18n::Key::UpdateFoundToast, lang, &this, cx);
            }
        }));
    }

    /// Result of a check → status. True when a release now waits for the
    /// user without anything else announcing it.
    fn update_checked(
        &mut self,
        auto: bool,
        result: Result<crate::updater::Release, String>,
        cx: &mut gpui_kit::Context<Self>,
    ) -> bool {
        let dir = self.data_dir.join("updates");
        match result {
            // Offline or rate limited: the next tick retries; only a
            // manual check needs to hear about it.
            Err(e) => {
                self.update = if auto {
                    crate::updater::Status::Idle
                } else {
                    crate::updater::Status::Failed(e)
                }
            }
            Ok(rel) if !crate::updater::is_newer(&rel.tag, crate::updater::VERSION) => {
                self.update = crate::updater::Status::UpToDate;
            }
            Ok(rel) => {
                let staged = crate::updater::is_staged(&dir, &rel.tag);
                self.update = if staged {
                    crate::updater::Status::Ready(rel)
                } else {
                    crate::updater::Status::Available(rel)
                };
                if auto && !staged && self.update.release().is_some_and(crate::updater::installable) {
                    self.download_update(true, cx);
                    return false;
                }
                cx.notify();
                return true;
            }
        }
        cx.notify();
        false
    }

    /// ADR-0016: download, verify and stage the found release;
    /// `restart_to_update` applies it. `auto` marks the background pass,
    /// whose readiness toast is its only announcement.
    pub(crate) fn download_update(&mut self, auto: bool, cx: &mut gpui_kit::Context<Self>) {
        let crate::updater::Status::Available(rel) = &self.update else {
            return;
        };
        let rel = rel.clone();
        let Some(target) = crate::updater::target().ok().cloned() else {
            return;
        };
        self.update = crate::updater::Status::Downloading { done: 0, total: 0 };
        cx.notify();
        let dir = self.data_dir.join("updates");
        let lang = self.lang;
        let (tx, rx) = smol::channel::unbounded::<(u64, u64)>();
        let staging = rel.clone();
        let work = cx.background_spawn(async move {
            crate::updater::stage(&staging, &target, &dir, &mut |done, total| {
                let _ = tx.try_send((done, total));
            })
        });
        self.update_task = Some(cx.spawn(async move |this, cx| {
            // Progress ticks until the download ends; then the unpack.
            let result = loop {
                match rx.recv().await {
                    Ok((done, total)) => {
                        let _ = this.update(cx, |shell, cx| {
                            shell.update = crate::updater::Status::Downloading { done, total };
                            cx.notify();
                        });
                    }
                    Err(_) => {
                        let _ = this.update(cx, |shell, cx| {
                            shell.update = crate::updater::Status::Preparing;
                            cx.notify();
                        });
                        break work.await;
                    }
                }
            };
            let ready = result.is_ok();
            let _ = this.update(cx, |shell, cx| {
                shell.update = match result {
                    Ok(()) => crate::updater::Status::Ready(rel),
                    Err(e) => crate::updater::Status::Failed(e),
                };
                cx.notify();
            });
            if ready && auto {
                update_toast(i18n::Key::UpdateReadyToast, lang, &this, cx);
            }
        }));
    }

    /// ADR-0016: swap the staged build into the install and relaunch. The
    /// open editor is flushed first — this process exits as soon as the
    /// helper is up, so the 800ms autosave timer would never fire.
    pub(crate) fn restart_to_update(&mut self, cx: &mut gpui_kit::Context<Self>) {
        let crate::updater::Status::Ready(rel) = &self.update else {
            return;
        };
        let tag = rel.tag.clone();
        self.autosave_flush(cx);
        self.update = crate::updater::Status::Installing;
        cx.notify();
        let dir = self.data_dir.join("updates");
        let work = cx.background_spawn(async move { crate::updater::apply(&tag, &dir) });
        self.update_task = Some(cx.spawn(async move |this, cx| {
            // The helper only starts the new build once this process is gone.
            let outcome = work.await.and_then(|relaunch| {
                relaunch
                    .spawn()
                    .map_err(|e| format!("installed, but the relaunch failed: {e}"))
            });
            let _ = this.update(cx, |shell, cx| match outcome {
                Ok(()) => cx.quit(),
                Err(e) => {
                    shell.update = crate::updater::Status::Failed(e);
                    cx.notify();
                }
            });
        }));
    }

    /// ADR-0016: the automatic-update pref (prefs.json `auto_update`).
    pub(crate) fn set_auto_update(&mut self, on: bool, cx: &mut gpui_kit::Context<Self>) {
        let dir = self.data_dir.clone();
        let mut p = crate::prefs::Prefs::load(&dir);
        p.auto_update = on;
        p.save(&dir);
        cx.notify();
    }

    /// 测试连接：background embed of one probe string; the returned
    /// vector length IS the endpoint's dimension.
    fn test_embedding_connection(
        &mut self,
        cfg: leanote_core::embed::EmbeddingConfig,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.embed_testing {
            return;
        }
        self.embed_testing = true;
        self.embed_test = None;
        cx.notify();
        let work = cx.background_spawn(async move {
            leanote_core::embed::embed_texts(&cfg, &["test"])
                .map(|v| v.first().map_or(0, |f| f.len() as u32))
                .map_err(|e| e)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |shell, cx| {
                shell.embed_testing = false;
                shell.embed_test = Some(result);
                cx.notify();
            });
        }));
    }

    /// 重建索引（force-all）: progress streams "@done/total" ticks back
    /// like the sync channel pattern; button disabled while running.
    fn rebuild_embedding_index(&mut self, cx: &mut gpui_kit::Context<Self>) {
        if self.index_busy {
            return;
        }
        let Some(cfg) = self.embedding_cfg() else {
            return;
        };
        self.index_busy = true;
        self.reindex_progress = Some((0, 0));
        cx.notify();
        let dir = self.data_dir.clone();
        let uid = self.user_id.clone();
        let (tx, rx) = smol::channel::unbounded::<String>();
        let work = cx.background_spawn(async move {
            (|| {
                let mut store = leanote_core::Store::open(dir, uid).map_err(|e| e.to_string())?;
                store
                    .reindex_embedding(&cfg, move |done, total| {
                        let _ = tx.try_send(format!("@{done}/{total}"));
                    })
                    .map(|_| ())
                    .map_err(|e| e)
            })()
        });
        self.index_task = Some(cx.spawn(async move |this, cx| {
            let result = loop {
                match rx.recv().await {
                    Ok(msg) => {
                        if let Some((d, t)) = msg.strip_prefix('@').and_then(|s| {
                            let (d, t) = s.split_once('/')?;
                            Some((d.parse::<usize>().ok()?, t.parse::<usize>().ok()?))
                        }) {
                            let _ = this.update(cx, |shell, cx| {
                                shell.reindex_progress = Some((d, t));
                                cx.notify();
                            });
                        }
                    }
                    Err(_) => break work.await,
                }
            };
            let _ = this.update(cx, |shell, cx| {
                shell.index_busy = false;
                shell.reindex_progress = None;
                if let Err(e) = &result {
                    leanote_core::logging::log("embed", e);
                }
                cx.notify();
            });
        }));
    }

    /// Review item 3: one muted line for the identity area.
    fn sync_status_label(&self) -> SharedString {
        let t = |k: i18n::Key| i18n::t(self.lang, k);
        // Syncing > Err > Pending > Ok > None: an in-flight sync leads.
        if self.syncing {
            return t(i18n::Key::Syncing).into();
        }
        // Err > Pending > Ok > None: a failure must stay visible even with
        // un-pushed edits queued behind it.
        if let Some(Err(e)) = &self.sync_status {
            return format!("{}: {}", t(i18n::Key::SyncFailed), e).into();
        }
        if self.pending_sync {
            return t(i18n::Key::PendingSync).into();
        }
        match &self.sync_status {
            Some(Ok(_)) => t(i18n::Key::SyncDone).into(),
            _ => t(i18n::Key::NotSynced).into(),
        }
    }

    /// Review item 2: logout — server-side signout (best effort), local
    /// account deactivated, back to the login screen. Bug fix: the settings
    /// dialog (and any other open dialog) must close with the account.
    fn logout(&mut self, window: &mut Window, cx: &mut gpui_kit::Context<Self>) {
        if let Some(acct) = self.store().and_then(|s| s.active_account().ok().flatten()) {
            Api::for_account(&acct).logout();
            if let Ok(store) =
                leanote_core::Store::open(self.data_dir.clone(), acct.user_id.clone())
            {
                let _ = store.deactivate_account();
            }
        }
        self.user_id = "user1".to_string();
        self.sync_status = None;
        self.syncing = false;
        self.pending_sync = false;
        self.phase = Phase::Login;
        self._task = None;
        self.sync_task = None;
        self.invalidate_lists();
        window.close_all_dialogs(cx);
        cx.notify();
    }

    /// Issue 24: read the kit Theme mode, not `window.appearance()`. The
    /// window field only updates on AppKit's *deferred* effective-appearance
    /// callback, so pane backgrounds lagged a tick behind kit controls on
    /// every Light/Dark switch (the reported "theme switch is slow").
    /// Theme.mode flips inside `Theme::update`, same frame.
    pub(crate) fn dark(&self, cx: &gpui_kit::App) -> bool {
        cx.theme().mode.is_dark()
    }

    pub(crate) fn lang(&self) -> i18n::Lang {
        self.lang
    }

    fn store(&self) -> Option<leanote_core::Store> {
        // Re-open per read: cheap (WAL) and always fresh after star/trash ops.
        leanote_core::Store::open(self.data_dir.clone(), self.user_id.clone()).ok()
    }

    /// Issue 17: invalidate list caches — call after ANY mutation that can
    /// change notes/notebooks/tags (select, sync, save, nav edit, ...).
    fn invalidate_lists(&mut self) {
        self.cached_tag_nodes = None;
        self.cached_notebook_names = None;
        self.cached_notebook_nodes = None;
        self.cached_visible_notes = None;
        // Any local mutation may have dirtied rows — refresh the
        // pending-sync icon state (3 COUNTs, no row materialization).
        self.pending_sync = self
            .store()
            .and_then(|s| s.has_dirty().ok())
            .unwrap_or(false);
    }

    /// Notes for the current nav selection, in list order (cached).
    /// Issue 19: meta projection — no content blob in the list path.
    fn visible_notes(&mut self) -> &Vec<leanote_core::NoteMeta> {
        if self.cached_visible_notes.is_none() {
            let notes = self
                .store()
                .map(|store| {
                    let res = match &self.nav {
                        NavSelection::Recent => store.list_notes_meta_recent(RECENT_LIMIT),
                        NavSelection::Starred => store.list_notes_filtered_meta(None, true),
                        NavSelection::Trash => store.list_trash_meta(),
                        NavSelection::Notebook(id) => store
                            .list_notes_filtered_meta(Some(&leanote_core::Id(id.clone())), false),
                        NavSelection::Tag(tag) => store.list_notes_by_tag_meta(tag),
                    };
                    res.unwrap_or_default()
                })
                .unwrap_or_default();
            self.cached_visible_notes = Some(notes);
        }
        self.cached_visible_notes.as_ref().unwrap()
    }

    fn notebook_names(&mut self) -> &std::collections::HashMap<String, String> {
        if self.cached_notebook_names.is_none() {
            let names = self
                .store()
                .and_then(|s| s.notebooks().ok())
                .map(|nbs| {
                    nbs.into_iter()
                        .map(|nb| (nb.notebook_id.to_string(), nb.title))
                        .collect::<std::collections::HashMap<_, _>>()
                })
                .unwrap_or_default();
            self.cached_notebook_names = Some(names);
        }
        self.cached_notebook_names.as_ref().unwrap()
    }

    /// Nav-tree rows for the Notebooks group (nesting + Seq + counts, cached).
    fn notebook_nav_nodes(&mut self) -> &Vec<NavNode> {
        if self.cached_notebook_nodes.is_none() {
            let nodes = self
                .store()
                .map(|store| {
                    let (Ok(nbs), Ok(count_rows)) =
                        (store.notebooks(), store.notebook_note_counts())
                    else {
                        return Vec::new();
                    };
                    let counts: std::collections::HashMap<String, i64> = count_rows
                        .into_iter()
                        .map(|(id, c)| (id.to_string(), c))
                        .collect();
                    notebook_nodes(
                        &nbs.iter()
                            .map(|nb| {
                                (
                                    nb.notebook_id.to_string(),
                                    nb.title.clone(),
                                    nb.parent_notebook_id.clone(),
                                    nb.seq,
                                )
                            })
                            .collect::<Vec<_>>(),
                        &counts,
                    )
                })
                .unwrap_or_default();
            self.cached_notebook_nodes = Some(nodes);
        }
        self.cached_notebook_nodes.as_ref().unwrap()
    }

    /// Nav rows for the Tags group (cached): aggregated purely from
    /// notes.Tags — the tags table can lag notes entirely after sync
    /// (issue 20: list was empty while notes carried tags).
    fn tag_nav_nodes(&mut self) -> &Vec<NavNode> {
        if self.cached_tag_nodes.is_none() {
            let nodes = self
                .store()
                .map(|store| {
                    store
                        .tag_note_counts()
                        .unwrap_or_default()
                        .into_iter()
                        .map(|(tag, count)| NavNode {
                            count,
                            id: tag.clone(),
                            title: format!("# {tag}"),
                            depth: 0,
                        })
                        .collect()
                })
                .unwrap_or_default();
            self.cached_tag_nodes = Some(nodes);
        }
        self.cached_tag_nodes.as_ref().unwrap()
    }

    fn select_nav(&mut self, nav: NavSelection, cx: &mut gpui_kit::Context<Self>) {
        self.nav = nav.clone();
        self.selected = None; // new filter → no stale reader content
        self.selected_ids.clear(); // feature 3: multi-select is per-view
        self.sel_anchor = None;
        self.close_editor();
        // Issue 19: persist nav selection.
        let dir = self.data_dir.clone();
        let mut p = crate::prefs::Prefs::load(&dir);
        p.nav.selection = Some(nav_selection_key(&self.nav));
        p.save(&dir);
        self.invalidate_lists();
        cx.notify();
    }

    fn select_note(
        &mut self,
        id: leanote_core::Id,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.apply_selection(id, gpui_kit::Modifiers::default(), window, cx);
    }

    /// Issue 41: hover-slot update shared by the nav and note rows.
    /// Enter claims the slot; leave frees it only if this row still owns
    /// it (another row may have claimed it since the leave event).
    fn hover_slot<V: PartialEq + Clone>(cur: &Option<V>, id: &V, on: bool) -> Option<V> {
        if on {
            Some(id.clone())
        } else if cur.as_ref() == Some(id) {
            None
        } else {
            cur.clone()
        }
    }

    /// Feature 3: plain click = single select; ⇧ = range from anchor
    /// (visible-list order); ⌘/⌃ = toggle. Multi-select keeps the
    /// reader on `selected` and swaps it for the batch overlay.
    fn apply_selection(
        &mut self,
        id: leanote_core::Id,
        mods: gpui_kit::Modifiers,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if mods.shift {
            // Range anchor → clicked row, inclusive, in list order.
            let notes: Vec<leanote_core::Id> = self
                .visible_notes()
                .iter()
                .map(|n| n.note_id.clone())
                .collect();
            let anchor_ix = self
                .sel_anchor
                .as_ref()
                .and_then(|a| notes.iter().position(|n| n == a))
                .unwrap_or(0);
            let hit_ix = notes.iter().position(|n| n == &id).unwrap_or(anchor_ix);
            let (lo, hi) = if anchor_ix <= hit_ix {
                (anchor_ix, hit_ix)
            } else {
                (hit_ix, anchor_ix)
            };
            self.selected_ids = notes[lo..=hi].to_vec();
            self.selected = Some(id);
            self.close_editor();
            cx.notify();
            return;
        }
        if mods.platform || mods.control {
            // Seed with the plain-click selection on the first ⌘-click:
            // the note selected before multi-select started stays in.
            if self.selected_ids.is_empty() {
                if let Some(cur) = &self.selected {
                    self.selected_ids.push(cur.clone());
                }
                if self.sel_anchor.is_none() {
                    self.sel_anchor = self.selected.clone();
                }
            }
            let had = self.selected_ids.iter().any(|n| n == &id);
            if had {
                self.selected_ids.retain(|n| n != &id);
                // `selected` drives the row highlight; keep it pointing
                // at a row that is actually in the selection.
                if self.selected.as_ref() == Some(&id) {
                    self.selected = self.selected_ids.first().cloned();
                }
            } else {
                self.selected_ids.push(id.clone());
                self.sel_anchor = Some(id.clone());
                self.selected = Some(id);
            }
            self.close_editor();
            cx.notify();
            return;
        }
        // Plain click: single select. Recents + last-note only apply here
        // (multi-select is transient, not a reading position).
        let dir = self.data_dir.clone();
        let mut p = crate::prefs::Prefs::load(&dir);
        p.push_recent(&id.to_string());
        p.nav.last_note = Some(id.to_string());
        p.save(&dir);
        self.selected_ids.clear();
        self.sel_anchor = Some(id.clone());
        self.selected = Some(id);
        self.converted_note = None;
        self.close_editor();
        self.invalidate_lists();
        // A plain click opens the note in the editor's rendered preview
        // (identical to the editor's own preview toggle); double-click on
        // the row opens the markdown source.
        self.start_editing(window, cx, false);
        cx.notify();
    }

    fn close_editor(&mut self) {
        self.editing = None;
    }

    /// Enter edit mode for the selected live markdown note. Buffer is seeded
    /// from the store; all editing (incl. IME composition) stays inside the
    /// kit's editor state — this code never mutates the buffer on key events.
    /// InputEvent::Change marks the buffer dirty and schedules the debounced
    /// auto-save (issue 17 Q8). `source: false` opens in the same rendered
    /// preview the editor's toggle shows (default for a plain click).
    fn start_editing(
        &mut self,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
        source: bool,
    ) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let Some(note) = self
            .store()
            .and_then(|s| s.get_note_any(&id).ok().flatten())
        else {
            return;
        };
        if !note.is_markdown || note.is_trash || note.is_deleted {
            return;
        }
        let title_ph: SharedString = i18n::t(self.lang, i18n::Key::TitlePlaceholder).into();
        let title = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(note.title.clone())
                .placeholder(title_ph)
        });
        let content = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("markdown")
                .line_number(false)
                .folding(false)
                .soft_wrap(true)
                .default_value(note.content.clone())
        });
        // Buffer changes → dirty + 800ms debounced write-through.
        cx.subscribe(&content, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                if let Some(ed) = &mut this.editing {
                    ed.dirty = true;
                }
                this.schedule_autosave(cx);
            }
        })
        .detach();
        // Empty title = freshly created note: focus lands on the title so
        // the first keystroke names it; existing notes keep focus in the
        // body (vim grammar + typing land in the content). Opening in
        // preview parks focus on the root (the editor isn't rendered, and
        // an unrendered focus handle breaks key dispatch).
        let focus_title = note.title.is_empty() && source;
        if !source {
            window.focus(&self.root_focus.clone(), cx);
        } else if focus_title {
            title.update(cx, |state, cx| state.focus(window, cx));
        } else {
            content.update(cx, |state, cx| state.focus(window, cx));
        }
        let tag_input = cx.new(|cx| {
            let ph: SharedString = i18n::t(self.lang, i18n::Key::AddTagPlaceholder).into();
            InputState::new(window, cx).placeholder(ph)
        });
        // Issue 23 #6: Enter in the tag field commits the chip.
        cx.subscribe(&tag_input, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.add_tag(cx);
            }
        })
        .detach();
        self.editing = Some(EditState {
            note_id: id,
            title,
            content,
            saved_content: note.content,
            dirty: false,
            preview: !source,
            saved_flash: false,
            tags: note.tags,
            updated_time: note.updated_time,
            tag_input,
        });
        // Issue 17 Q12: every session starts in normal mode.
        self.vim = crate::vim::VimState::new();
        // ADR-0005: normal mode rests on a block caret, so the very
        // first frame already shows one. Native block (vendored kit):
        // collapsed selection + blinking block, nothing selected.
        if self.vim_enabled {
            let editor = self.editing.as_ref().unwrap().content.clone();
            editor.update(cx, |state, cx| {
                state.set_block_cursor(true, cx);
                state.set_selected_range(0..0, cx);
            });
        }
        cx.notify();
    }

    /// Issue 17 Q8: 800ms after the last keystroke, flush to the store (if
    /// the text actually changed). Restarted on every buffer change.
    fn schedule_autosave(&mut self, cx: &mut gpui_kit::Context<Self>) {
        self._task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(800))
                .await;
            let _ = this.update(cx, |shell, cx| shell.autosave_flush(cx));
        }));
    }

    fn autosave_flush(&mut self, cx: &mut gpui_kit::Context<Self>) {
        let Some(ed) = &self.editing else { return };
        if !ed.dirty {
            return;
        }
        let content = ed.content.read(cx).value().to_string();
        if content == ed.saved_content {
            // Q8: no real change → never write, never dirty the sync row.
            if let Some(ed) = &mut self.editing {
                ed.dirty = false;
            }
            return;
        }
        self.save_editor(cx);
    }

    /// ⌘S / autosave: write through save_note_with_history (snapshot of the
    /// pre-change content, IsDirty=1 so sync pushes it). Unchanged text is a
    /// no-op (issue 17 Q8).
    fn save_editor(&mut self, cx: &mut gpui_kit::Context<Self>) {
        let Some(ed) = &self.editing else { return };
        let title = ed.title.read(cx).value().to_string();
        let content = ed.content.read(cx).value().to_string();
        let id = ed.note_id.clone();
        let changed = content != ed.saved_content;
        // Issue 23 #6: tags edited from the status bar dirty the note too.
        if let Some(store) = self.store() {
            let saved_tags = store
                .get_note_any(&id)
                .ok()
                .flatten()
                .map(|n| n.tags)
                .unwrap_or_default();
            let tags_changed = saved_tags != ed.tags;
            if changed || tags_changed {
                let saved = store.save_note_with_history(
                    &id,
                    leanote_core::NoteUpdate {
                        title: Some(title),
                        content: Some(content.clone()),
                        tags: Some(ed.tags.clone()),
                        ..Default::default()
                    },
                );
                // Returned row carries the new UpdatedTime (issue 23 #6).
                if let Some(note) = saved.ok().flatten() {
                    if let Some(ed) = &mut self.editing {
                        ed.updated_time = note.updated_time;
                    }
                }
            }
        }
        if let Some(ed) = &mut self.editing {
            ed.dirty = false;
            ed.saved_content = content;
            ed.saved_flash = true;
        }
        self.invalidate_lists();
        // ADR-0015: debounced save landed → re-embed this note in the
        // background (indexer early-outs when nothing is stale).
        if changed {
            self.kick_embedding_indexer(cx);
        }
        cx.notify();
    }

    /// Issue 23 #6: commit the tag-add input (Enter), then flush. Empty or
    /// duplicate tags are ignored.
    fn add_tag(&mut self, cx: &mut gpui_kit::Context<Self>) {
        let Some(ed) = &mut self.editing else { return };
        let raw = ed.tag_input.read(cx).value().to_string();
        let name = raw.trim().to_string();
        if name.is_empty() || ed.tags.iter().any(|t| t == &name) {
            return;
        }
        ed.tags.push(name);
        ed.dirty = true;
        self.save_editor(cx);
    }

    /// Issue 23 #6: drop a status-bar tag chip.
    fn remove_tag(&mut self, tag: String, cx: &mut gpui_kit::Context<Self>) {
        let Some(ed) = &mut self.editing else { return };
        let before = ed.tags.len();
        ed.tags.retain(|t| *t != tag);
        if ed.tags.len() != before {
            ed.dirty = true;
            self.save_editor(cx);
        }
    }

    /// Leave edit mode without saving.
    fn stop_editing(&mut self, cx: &mut gpui_kit::Context<Self>) {
        self.close_editor();
        cx.notify();
    }

    /// Persist vim_enabled to prefs.json (issue 17 Q12).
    fn save_vim_pref(&mut self, cx: &mut gpui_kit::Context<Self>) {
        let dir = self.data_dir.clone();
        let mut p = crate::prefs::Prefs::load(&dir);
        p.vim_default = self.vim_enabled;
        p.save(&dir);
        let _ = cx;
    }

    /// Issue 17 Q7: appearance pref → disk + live theme replay.
    fn set_appearance(&mut self, ix: usize, cx: &mut gpui_kit::Context<Self>) {
        let dir = self.data_dir.clone();
        let mut p = crate::prefs::Prefs::load(&dir);
        let target = match ix {
            0 => crate::prefs::AppearancePref::Follow,
            1 => crate::prefs::AppearancePref::Light,
            _ => crate::prefs::AppearancePref::Dark,
        };
        // Issue 23 #2: picking the already-active mode still reloaded the
        // theme tables and repainted — a no-op click stays free now.
        if p.appearance == target {
            return;
        }
        p.appearance = target;
        // Adaptive theme list: a single-mode theme that can't serve the
        // picked appearance (e.g. Matrix under Light) resets to the default
        // pair so the picker never shows an unsupported selection.
        let mode = match target {
            crate::prefs::AppearancePref::Follow => None,
            crate::prefs::AppearancePref::Light => Some(false),
            crate::prefs::AppearancePref::Dark => Some(true),
        };
        let mut theme_reset = false;
        if !theme::choices_for(mode).contains(&p.ui_theme.as_str()) {
            p.ui_theme.clear();
            theme::select("");
            theme_reset = true;
        }
        p.save(&dir);
        // Panes read window.appearance(); drive it from the theme choice so
        // Light/Dark repaint the whole app (issue 19 #26). Applied BEFORE the
        // kit update below so the window's own appearance change (which fires
        // the observer → a second wake replay) lands after ours, not racing it.
        cx.set_window_appearance(match p.appearance {
            crate::prefs::AppearancePref::Follow => None,
            crate::prefs::AppearancePref::Light => Some(gpui_kit::WindowAppearance::Light),
            crate::prefs::AppearancePref::Dark => Some(gpui_kit::WindowAppearance::Dark),
        });
        // Mode switch, then wake overlay — TWO updates. One combined
        // update cannot work: Theme::edit re-applies the mode's registered
        // config AFTER the user closure (to reload mode-scoped tables), so
        // any color edits made inside are wiped. set_accent/main.rs use the
        // same stacked shape. Cost: one frame of kit-default colors before
        // the second update repaints.
        let font = p.font;
        let editor_size = p.editor_font_size.clone();
        let zoom = p.zoom;
        let appearance = p.appearance;
        let sys_mode = gpui_kit::component::ThemeMode::from(cx.window_appearance());
        gpui_kit::component::Theme::update(cx, move |theme| {
            // Pick the target mode's selected config; Follow resolves the
            // system appearance (read before the closure — cx moves in).
            let mode = match appearance {
                crate::prefs::AppearancePref::Follow => sys_mode,
                crate::prefs::AppearancePref::Light => gpui_kit::component::ThemeMode::Light,
                crate::prefs::AppearancePref::Dark => gpui_kit::component::ThemeMode::Dark,
            };
            theme.mode = mode;
        });
        // A reset pick (unsupported under the new appearance) must also
        // refresh the registered light/dark configs — the mode switch above
        // re-applies whatever was registered by the LAST pick.
        if theme_reset {
            Self::reapply_theme_config(cx);
        }
        gpui_kit::component::Theme::update(cx, move |theme| {
            crate::apply_wake_theme(theme, &font, &editor_size, zoom);
        });
        cx.notify();
    }

    /// Install the registry's current pair and re-apply the CURRENT mode's
    /// config — the only way to restore pristine theme-file colors after
    /// apply_wake_theme's custom-accent branch overwrote them. `Theme::update`
    /// runs edit(reload_mode=false): it re-applies a config only when the mode
    /// changed, so an explicit apply_config is required (see set_ui_theme).
    fn reapply_theme_config(cx: &mut gpui_kit::App) {
        use gpui_kit::component::ThemeRegistry;
        let registry = ThemeRegistry::global(cx);
        let light_cfg = registry
            .themes()
            .get(theme::resolved_name(false))
            .cloned()
            .unwrap_or_else(|| registry.default_light_theme().clone());
        let dark_cfg = registry
            .themes()
            .get(theme::resolved_name(true))
            .cloned()
            .unwrap_or_else(|| registry.default_dark_theme().clone());
        gpui_kit::component::Theme::update(cx, |theme| {
            theme.light_theme = light_cfg.clone();
            theme.dark_theme = dark_cfg.clone();
            let config = if theme.mode.is_dark() {
                dark_cfg
            } else {
                light_cfg
            };
            theme.apply_config(&config);
        });
    }

    /// ADR-0014: theme choice → disk + live replay. One name resolves
    /// per-mode ("Gruvbox" → Gruvbox Light/Dark). Swapping configs inside
    /// `Theme::update` is NOT enough: update runs edit(reload_mode=false),
    /// which only re-applies a config when the MODE changed — so the
    /// current mode's config must be applied explicitly here (colors AND
    /// syntax highlight), then the overlay replays.
    fn set_ui_theme(&mut self, name: &str, cx: &mut gpui_kit::Context<Self>) {
        let dir = self.data_dir.clone();
        let mut p = crate::prefs::Prefs::load(&dir);
        p.ui_theme = name.to_string();
        p.save(&dir);
        theme::select(name);
        Self::reapply_theme_config(cx);
        let (font, editor_size, zoom) = (p.font, p.editor_font_size.clone(), p.zoom);
        gpui_kit::component::Theme::update(cx, move |theme| {
            crate::apply_wake_theme(theme, &font, &editor_size, zoom)
        });
        cx.notify();
    }

    /// Issue 19 / ADR-0014: accent pref → disk + live swap. "" (the
    /// rainbow circle) follows the theme's own primary; a swatch id is a
    /// manual override.
    fn set_accent(&mut self, id: &str, cx: &mut gpui_kit::Context<Self>) {
        let dir = self.data_dir.clone();
        let mut p = crate::prefs::Prefs::load(&dir);
        p.accent = id.to_string();
        p.save(&dir);
        theme::set_accent(id);
        // Live swap must reach kit-owned surfaces (context-menu hover,
        // ghost-button hover read tokens.accent), not just theme::accent()
        // call sites. The CONFIG re-apply is the load-bearing half when
        // going custom → follow: the custom branch of apply_wake_theme
        // overwrites primary/accent/ring/selection/button_primary/
        // list_active_border/drag_border, and only a fresh apply_config
        // restores the file's own values — the overlay alone left icon
        // buttons and settings pills on the old swatch.
        Self::reapply_theme_config(cx);
        let (font, editor_size, zoom) = (p.font, p.editor_font_size.clone(), p.zoom);
        gpui_kit::component::Theme::update(cx, move |theme| {
            crate::apply_wake_theme(theme, &font, &editor_size, zoom)
        });
        cx.notify();
    }

    /// Issue 17 Q7: language pref → disk + live switch.
    fn set_lang(&mut self, ix: usize, cx: &mut gpui_kit::Context<Self>) {
        let dir = self.data_dir.clone();
        let mut p = crate::prefs::Prefs::load(&dir);
        p.lang = match ix {
            1 => crate::prefs::LangPref::Zh,
            2 => crate::prefs::LangPref::En,
            _ => crate::prefs::LangPref::Follow,
        };
        p.save(&dir);
        self.lang = match p.lang {
            crate::prefs::LangPref::Follow => i18n::system_lang(),
            crate::prefs::LangPref::Zh => Lang::Zh,
            crate::prefs::LangPref::En => Lang::En,
        };
        cx.notify();
    }

    /// Issue 23 #5 / Issue 24: zoom pref → disk + live scale. The kit Root
    /// plugin re-stamps the window's rem size from `theme.font_size` every
    /// frame, so zoom is applied by scaling that font size (one Theme::update
    /// → sync_base + refresh_windows, same frame). `window.set_rem_size` was
    /// dead on arrival — overwritten before the next layout.
    fn set_zoom(&mut self, factor: f32, _window: &mut Window, cx: &mut gpui_kit::Context<Self>) {
        let dir = self.data_dir.clone();
        let mut p = crate::prefs::Prefs::load(&dir);
        p.zoom = factor;
        p.save(&dir);
        let font = p.font;
        let editor_size = p.editor_font_size.clone();
        gpui_kit::component::Theme::update(cx, move |theme| {
            crate::apply_wake_theme(theme, &font, &editor_size, factor)
        });
    }

    /// UI round 10 #6: UI font pref → disk + live swap. WenKai is
    /// registered in-process from the data-dir ttf (fonts.rs); when the
    /// boot download finishes later, the register path repaints windows.
    fn set_font_setting(&mut self, id: &str, cx: &mut gpui_kit::Context<Self>) {
        let dir = self.data_dir.clone();
        let mut p = crate::prefs::Prefs::load(&dir);
        p.font = id.to_string();
        p.save(&dir);
        let font = p.font;
        let editor_size = p.editor_font_size.clone();
        let zoom = p.zoom;
        gpui_kit::component::Theme::update(cx, move |theme| {
            crate::apply_wake_theme(theme, &font, &editor_size, zoom)
        });
        cx.notify();
    }

    /// Round 5: nav glass strength → disk + live retint. Only the nav pane
    /// reads the pref (glass_base in render_nav), so a plain notify
    /// repaints it; no Theme::update needed.
    fn set_glass(&mut self, id: &str, cx: &mut gpui_kit::Context<Self>) {
        let dir = self.data_dir.clone();
        let mut p = crate::prefs::Prefs::load(&dir);
        p.glass = id.to_string();
        p.save(&dir);
        cx.notify();
    }

    /// UI round 12: editor font size pref (regular/medium/large) → disk +
    /// live editor resize. Zoom still multiplies this on top (set_zoom).
    fn set_editor_font_size(&mut self, ix: usize, cx: &mut gpui_kit::Context<Self>) {
        let dir = self.data_dir.clone();
        let mut p = crate::prefs::Prefs::load(&dir);
        p.editor_font_size = match ix {
            1 => "medium".into(),
            2 => "large".into(),
            _ => String::new(),
        };
        p.save(&dir);
        let font = p.font;
        let editor_size = p.editor_font_size.clone();
        let zoom = p.zoom;
        gpui_kit::component::Theme::update(cx, move |theme| {
            crate::apply_wake_theme(theme, &font, &editor_size, zoom)
        });
        cx.notify();
    }

    /// Issue 23 #9: vim pref row (⌘K quick toggle stays).
    fn set_vim_setting(&mut self, on: bool, cx: &mut gpui_kit::Context<Self>) {
        self.vim_enabled = on;
        // Same-session effect: drop mode/pending when off, and sync the
        // open editor's caret shape (ADR-0005) — issue 24: without this the
        // current note kept the old caret/keys until the next note switch.
        if !self.vim_enabled {
            self.vim.reset();
        }
        if let Some(ed) = &self.editing {
            let content = ed.content.clone();
            content.update(cx, |state, cx| state.set_block_cursor(self.vim_enabled, cx));
        }
        self.save_vim_pref(cx);
        cx.notify();
    }

    /// Issue 17 Q11/Q12: one keydown captured on the editor column
    /// (capture phase — before the focused input's listeners and before
    /// AppKit turns the key into text). Returns true when vim consumed
    /// it; the caller must stop_propagation. Bare keys carry no kit
    /// bindings, so this listener is the first and only hook that sees
    /// them. Insert mode passes everything through except `escape`: the
    /// kit's Escape action consumes it while IME text is marked, so only
    /// the plain case reaches here.
    fn vim_key_down(
        &mut self,
        ks: &gpui_kit::Keystroke,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> bool {
        if !self.vim_enabled {
            return false;
        }
        let Some(ed) = self.editing.as_ref() else {
            return false;
        };
        if !ed.content.read(cx).has_selection_focus(window, cx) {
            return false;
        }
        let m = &ks.modifiers;
        if m.platform || m.control || m.alt {
            return false;
        }
        match self.vim.mode {
            crate::vim::VimMode::Insert if ks.key != "escape" => {
                return false; // insert mode: everything flows to the editor
            }
            crate::vim::VimMode::Insert => {
                return self.vim_consume("escape", None, window, cx);
            }
            _ => {}
        }
        // Normal/visual: a shifted letter keeps its lowercase key with
        // shift held (gpui_platform_macos events.rs) — restore the vim name
        // for G/V. Shifted symbols (`$`, `:`) already arrive shifted
        // with the flag cleared.
        let key = if m.shift && ks.key.len() == 1 && ks.key.chars().all(|c| c.is_ascii_lowercase())
        {
            ks.key.to_uppercase()
        } else {
            ks.key.clone()
        };
        let key_char = ks.key_char.as_deref().and_then(|s| s.chars().next());
        self.vim_consume(&key, key_char, window, cx)
    }

    /// Feed one key to the vim state machine and execute it against the
    /// focused editor (crate::vim::exec mutates EditorState directly —
    /// no kit-action round-trips, so no dispatch-reentry guard). Always
    /// consumed: unknown printables are swallowed too, so they never
    /// reach the editor as text.
    fn vim_consume(
        &mut self,
        key: &str,
        key_char: Option<char>,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> bool {
        let Some(ed) = self.editing.as_ref() else {
            return true; // no editor open: still eat the key (vim is on)
        };
        let editor = ed.content.clone();
        let cmd = editor.update(cx, |state, cx| {
            crate::vim::consume(&mut self.vim, state, key, key_char, window, cx)
        });
        match cmd {
            Some(crate::vim::Cmd::Write) => self.save_editor(cx),
            Some(crate::vim::Cmd::Quit) => self.stop_editing(cx),
            None => {}
        }
        // The editor entity notifies itself, but the mode label lives on
        // the shell — without this it repaints only on unrelated events
        // and shows a stale mode.
        cx.notify();
        true
    }

    /// Kit input action (enter/escape/backspace/delete) captured before
    /// the focused input's own handler. These keys carry kit bindings,
    /// so they dispatch as actions before any key listener —
    /// capture_action on the column is the only earlier hook. Non-insert
    /// modes only; insert falls through to the kit handler.
    fn vim_action_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> bool {
        if !self.vim_enabled {
            return false;
        }
        let Some(ed) = self.editing.as_ref() else {
            return false;
        };
        if !ed.content.read(cx).has_selection_focus(window, cx) {
            return false;
        }
        if self.vim.mode == crate::vim::VimMode::Insert {
            return false;
        }
        self.vim_consume(key, None, window, cx)
    }

    /// 斜杠面板打开时的方向键导航（用户需求 2）。方向键是 Move* 动作，
    /// capture_action 阶段到达这里；面板未开时不拦（编辑器正常移动）。
    fn slash_move(&mut self, dir: &str, cx: &mut gpui_kit::Context<Self>) {
        let Some(mut panel) = self.slash_panel.clone() else {
            return;
        };
        let keystroke = gpui_kit::Keystroke {
            key: dir.into(),
            ..Default::default()
        };
        let ev = KeyDownEvent {
            keystroke,
            is_held: false,
            prefer_character_input: false,
        };
        if crate::slash_panel::key(&mut panel, &ev, self.lang) == Some(true) {
            self.slash_panel = Some(panel);
        } else {
            self.slash_panel = None;
        }
        cx.notify();
        cx.stop_propagation();
    }

    /// New note in the current nav context's notebook (IsNew=1, dirty) and
    /// open it straight in the editor.
    fn new_note(&mut self, window: &mut Window, cx: &mut gpui_kit::Context<Self>) {
        // Notebook context: current notebook nav, else the first notebook.
        let store = match self.store() {
            Some(s) => s,
            None => return,
        };
        let notebook_title = match &self.nav {
            NavSelection::Notebook(id) => {
                store.notebook_title(id).unwrap_or_else(|_| id.to_string())
            }
            _ => store
                .notebooks()
                .unwrap_or_default()
                .into_iter()
                .next()
                .map(|nb| nb.title)
                .unwrap_or_else(|| "Inbox".into()),
        };
        let Ok(note) = store.add_note(leanote_core::NewNote {
            title: String::new(),
            content: String::new(),
            tags: vec![],
            notebook_title,
            is_markdown: true,
        }) else {
            return;
        };
        match &self.nav {
            NavSelection::Notebook(_) => {}
            _ => self.nav = NavSelection::Recent,
        }
        self.selected = Some(note.note_id.clone());
        self.close_editor();
        self.invalidate_lists();
        cx.notify();
        self.start_editing(window, cx, true);
    }
    /// History-dialog restore: local rows restore title+content via the
    /// history id; server-sourced versions carry content only (the server
    /// keeps no per-version title), so restore the body and keep the
    /// current title.
    pub(crate) fn restore_history_pick(
        &mut self,
        note_id: &leanote_core::Id,
        version: crate::history_dialog::HistoryVersion,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let Some(store) = self.store() else { return };
        let restored = match &version.local_id {
            Some(hid) => store.restore_history(note_id, hid).ok().flatten().is_some(),
            None => store
                .save_note_with_history(
                    note_id,
                    leanote_core::NoteUpdate {
                        content: Some(version.content.clone()),
                        ..Default::default()
                    },
                )
                .ok()
                .flatten()
                .is_some(),
        };
        if restored {
            self.close_editor();
            self.selected = Some(note_id.clone());
            self.invalidate_lists();
            self.start_editing(window, cx, true); // reopen seeded with restored content
        }
    }

    /// Ticket 13: ⌘K toggles the overlay from any phase (dialog layer is
    /// window-level, not pane-level).
    pub fn toggle_search(&self, window: &mut Window, cx: &mut gpui_kit::Context<Self>) {
        self.search.toggle(&cx.entity(), window, cx);
    }

    /// Overlay rows as of the last committed query (re-render source).
    pub(crate) fn overlay_rows(&self) -> &[crate::search_overlay::ResultRow] {
        &self.search_rows
    }
}

impl AppShell {
    /// Committed query → unified core search → rows, debounced 150ms
    /// (issue 17 Q6). IME-safe: the palette only calls this on
    /// `InputEvent::Change` (committed text).
    pub(crate) fn run_overlay_search(&mut self, query: &str, cx: &mut gpui_kit::Context<Self>) {
        self.search_query = query.to_string();
        self.search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(150))
                .await;
            // ADR-0015: hybrid search embeds the query over HTTP — that
            // must never run in `update` (UI thread). Snapshot the params
            // here, execute on a background thread, land rows back.
            let params = this.update(cx, |shell, _| {
                let q = shell.search_query.clone();
                if !crate::search_overlay::should_search(&q, false) {
                    shell.search_rows.clear();
                    None
                } else {
                    Some((
                        q,
                        shell.data_dir.clone(),
                        shell.user_id.clone(),
                        shell.embedding_cfg(),
                    ))
                }
            });
            let Ok(params) = params else { return };
            let (q, dir, uid, cfg) = match params {
                Some(p) => p,
                None => {
                    let _ = this.update(cx, |_, cx| cx.notify());
                    return;
                }
            };
            let rows = cx
                .background_spawn(async move {
                    let Some(store) = leanote_core::Store::open(dir, uid).ok() else {
                        return Vec::new();
                    };
                    let hits = match cfg {
                        Some(cfg) => store
                            .search_with(Some(&cfg), &q, crate::search_overlay::RESULT_LIMIT)
                            .unwrap_or_default(),
                        None => store
                            .search(&q, crate::search_overlay::RESULT_LIMIT)
                            .unwrap_or_default(),
                    };
                    crate::search_overlay::format_rows(&hits, |id| {
                        store.notebook_title(id).unwrap_or_else(|_| id.to_string())
                    })
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                shell.search_rows = rows;
                cx.notify();
            });
        }));
    }

    /// ↩ on a row: open the note in the editor (`selected` drives it), then
    /// close the overlay. The middle list keeps its filter/nav untouched.
    /// Issue 17 Q6: with an empty query, section 1 = recents (section 0 is
    /// quick actions, which carry their own actions).
    pub(crate) fn confirm_overlay(
        &mut self,
        index: gpui_kit::component::IndexPath,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.search_query.is_empty() && index.section == 1 {
            let recents = self.recent_rows();
            if let Some((id, _)) = recents.get(index.row).cloned() {
                self.select_note(leanote_core::Id(id), window, cx);
            }
        } else if !self.search_query.is_empty() {
            if let Some(row) = self.search_rows.get(index.row) {
                let id = leanote_core::Id(row.note_id.clone());
                self.select_note(id, window, cx);
            }
        }
        window.close_dialog(cx);
    }

    /// Issue 17 Q6: recent note ids (prefs) resolved to titles; dead ids
    /// (deleted notes) are skipped.
    pub(crate) fn recent_rows(&self) -> Vec<(String, String)> {
        let prefs = crate::prefs::Prefs::load(&self.data_dir);
        prefs
            .recents
            .iter()
            .filter_map(|id| {
                let note = self
                    .store()
                    .and_then(|s| s.get_note_any(&leanote_core::Id(id.clone())).ok().flatten())?;
                Some((id.clone(), note.title))
            })
            .collect()
    }
    /// Star is local-only: toggle_star never touches IsDirty (GLOSSARY).
    fn toggle_star(&mut self, id: leanote_core::Id, cx: &mut gpui_kit::Context<Self>) {
        if let Some(store) = self.store() {
            let _ = store.toggle_star(&id);
        }
        self.invalidate_lists();
        cx.notify();
    }

    /// Blog publish (IsBlog): unlike star, this IS a synced field —
    /// set_note2blog marks the note dirty for the next push.
    fn set_note2blog(
        &mut self,
        id: leanote_core::Id,
        is_blog: bool,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if let Some(store) = self.store() {
            let _ = store.set_note2blog(&id, is_blog);
        }
        self.invalidate_lists();
        cx.notify();
    }

    /// Issue 18: context-menu delete — trash a live note (soft delete,
    /// syncs back to the server like the web UI's delete).
    fn delete_note(&mut self, id: leanote_core::Id, cx: &mut gpui_kit::Context<Self>) {
        if let Some(store) = self.store() {
            let _ = store.trash_note(&id);
        }
        if self.selected.as_ref() == Some(&id) {
            self.selected = None;
        }
        self.invalidate_lists();
        cx.notify();
    }

    /// Issue 18: context-menu move — reassign the note's notebook.
    fn move_note_to(
        &mut self,
        id: leanote_core::Id,
        notebook: String,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if let Some(store) = self.store() {
            let _ = store.set_notebook(&id, &leanote_core::Id(notebook));
        }
        self.nav_edit = None;
        self.invalidate_lists();
        cx.notify();
    }

    /// Ticket 14 conflict bar actions. All three clear the conflict row; the
    /// store methods decide what happens to the note itself.
    fn resolve_conflict(
        &mut self,
        how: ConflictChoice,
        server_note_id: String,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if let Some(store) = self.store() {
            match how {
                ConflictChoice::UseLocal => {
                    let _ = store.resolve_conflict_use_local(&server_note_id);
                }
                ConflictChoice::UseServer => {
                    let _ = store.resolve_conflict_use_server(&server_note_id);
                }
                ConflictChoice::KeepBoth => {
                    let suffix = conflict_bar::keep_both_suffix(self.lang);
                    if let Ok(Some(new_id)) =
                        store.resolve_conflict_keep_both(&server_note_id, suffix)
                    {
                        self.selected = Some(new_id);
                    }
                }
            }
        }
        self.invalidate_lists();
        cx.notify();
    }

    fn restore_selected(&mut self, id: leanote_core::Id, cx: &mut gpui_kit::Context<Self>) {
        // Back to its ORIGINAL notebook (JS moveNote on a trashed note keeps
        // NotebookId; restore_note only clears trash flags + marks dirty).
        if let Some(store) = self.store() {
            if let Ok(Some(n)) = store.get_note_any(&id) {
                let _ = store.restore_note(&id, &n.notebook_id);
            }
        }
        self.selected = None;
        self.invalidate_lists();
        cx.notify();
    }

    fn hard_delete_selected(&mut self, id: leanote_core::Id, cx: &mut gpui_kit::Context<Self>) {
        if let Some(store) = self.store() {
            let _ = store.hard_delete_note(&id);
        }
        self.selected = None;
        self.invalidate_lists();
        cx.notify();
    }

    /// Feature 3: batch ops loop the single-note store calls over the
    /// multi-selection. Selection is transient — cleared after a
    /// destructive batch.
    fn batch_star(&mut self, cx: &mut gpui_kit::Context<Self>) {
        let ids = self.selected_ids.clone();
        if let Some(store) = self.store() {
            for id in &ids {
                let _ = store.toggle_star(id);
            }
        }
        self.invalidate_lists();
        cx.notify();
    }

    fn batch_delete(&mut self, cx: &mut gpui_kit::Context<Self>) {
        let ids = self.selected_ids.clone();
        if let Some(store) = self.store() {
            for id in &ids {
                let _ = store.trash_note(id);
            }
        }
        self.selected = None;
        self.selected_ids.clear();
        self.sel_anchor = None;
        self.invalidate_lists();
        cx.notify();
    }

    fn batch_move_to(&mut self, notebook: String, cx: &mut gpui_kit::Context<Self>) {
        let ids = self.selected_ids.clone();
        if let Some(store) = self.store() {
            for id in &ids {
                let _ = store.set_notebook(id, &leanote_core::Id(notebook.clone()));
            }
        }
        self.nav_edit = None;
        self.invalidate_lists();
        cx.notify();
    }

    fn batch_set_note2blog(&mut self, is_blog: bool, cx: &mut gpui_kit::Context<Self>) {
        let ids = self.selected_ids.clone();
        if let Some(store) = self.store() {
            for id in &ids {
                let _ = store.set_note2blog(id, is_blog);
            }
        }
        self.invalidate_lists();
        cx.notify();
    }

    fn empty_trash(&mut self, cx: &mut gpui_kit::Context<Self>) {
        if let Some(store) = self.store() {
            let _ = store.empty_trash();
        }
        self.selected = None;
        self.invalidate_lists();
        cx.notify();
    }

    /// Empty-trash button behind an AlertDialog: empty_trash soft-deletes
    /// every trashed note and flags them dirty — irreversible after sync.
    fn confirm_empty_trash(&mut self, window: &mut Window, cx: &mut gpui_kit::Context<Self>) {
        let shell = cx.entity();
        let lang = self.lang;
        let dark = self.dark(cx);
        window.open_alert_dialog(cx, move |alert, _window, _cx| {
            let shell_ok = shell.clone();
            alert
                .bg(theme::material(Material::Popover, dark))
                .title(i18n::t(lang, i18n::Key::EmptyTrash))
                .description(i18n::t(lang, i18n::Key::EmptyTrashConfirmBody))
                .show_cancel(true)
                .ok_text(i18n::t(lang, i18n::Key::Confirm))
                .cancel_text(i18n::t(lang, i18n::Key::Cancel))
                .on_ok(move |_ev, _window, cx| {
                    let _ = shell_ok.update(cx, |this, cx| this.empty_trash(cx));
                    true
                })
        });
    }

    /// Item 6: 另存为… for a preview image. Decode (fetch) → save panel →
    /// background write → outcome in `export_status`.
    fn save_image_as(
        &mut self,
        source: gpui_kit::ImageSource,
        url: String,
        _window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let lang = self.lang;
        let (name, ext) = image_file_name(&url);
        let suggested = format!("{name}.{ext}");
        // Extract the payload before spawning: ImageSource::Custom holds a
        // non-Sync closure, which would make the background future !Send.
        let payload = match &source {
            gpui_kit::ImageSource::Image(image) => Some((**image).clone()),
            _ => None,
        };
        let url_c = match &source {
            gpui_kit::ImageSource::Resource(gpui_kit::Resource::Uri(uri)) => Some(uri.to_string()),
            _ => None,
        };
        let rx = cx.prompt_for_new_path(&self.export_dir(), Some(&suggested));
        self._task = Some(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let shown = path.display().to_string();
            let dir = path.parent().map(|p| p.to_path_buf());
            let done = cx.background_spawn(async move {
                let image = match payload {
                    Some(image) => Ok(image),
                    None => url_c
                        .ok_or_else(|| "unsupported image".to_string())
                        .and_then(|url| {
                            let format = image_format_from_uri(&url).ok_or("unsupported image")?;
                            let bytes = ureq::get(&url)
                                .call()
                                .and_then(|response| {
                                    let mut bytes = Vec::new();
                                    let mut reader =
                                        std::io::BufReader::new(response.into_body().into_reader());
                                    std::io::Read::read_to_end(&mut reader, &mut bytes)?;
                                    Ok(bytes)
                                })
                                .map_err(|e| e.to_string())?;
                            Ok(gpui_kit::Image::from_bytes(format, bytes))
                        }),
                };
                image.and_then(|image| {
                    std::fs::write(&path, image.bytes()).map_err(|e| e.to_string())
                })
            });
            let status: SharedString = match done.await {
                Ok(()) => shown.into(),
                Err(_) => i18n::t(lang, i18n::Key::ImageSaveFailed).into(),
            };
            let _ = this.update(cx, |shell, cx| {
                if let Some(dir) = &dir {
                    shell.remember_export_dir(dir);
                }
                shell.export_status = Some(status);
                cx.notify();
            });
        }));
    }

    // --- Ticket 15: export HTML / Markdown / PDF / .leanote backup ---

    /// Native save panel → run `f` off the UI thread → outcome lands in
    /// `export_status` (label under the toolbar). Cancel = no-op.
    fn export_with_panel(
        &mut self,
        suggested: String,
        cx: &mut gpui_kit::Context<Self>,
        f: impl FnOnce(std::path::PathBuf) -> Result<(), String> + Send + 'static,
    ) {
        let rx = cx.prompt_for_new_path(&self.export_dir(), Some(&suggested));
        self._task = Some(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let dir = path.parent().map(|p| p.to_path_buf());
            let done = cx.background_spawn(async move { f(path.clone()).map(|()| path) });
            let status: SharedString = match done.await {
                Ok(path) => path.display().to_string().into(),
                Err(reason) => reason.into(),
            };
            let _ = this.update(cx, |shell, cx| {
                if let Some(dir) = &dir {
                    shell.remember_export_dir(dir);
                }
                shell.export_status = Some(status);
                cx.notify();
            });
        }));
    }

    /// Save/export panel start directory: last accepted export dir, else
    /// ~/Downloads, else home. Stale remembered dirs (unmounted volume)
    /// collapse to ~/Downloads so the panel never opens on a dead path.
    fn export_dir(&self) -> std::path::PathBuf {
        let fallback = || {
            let dl = home_dir().join("Downloads");
            dl.is_dir().then_some(dl).unwrap_or_else(home_dir)
        };
        let remembered = crate::prefs::Prefs::load(&self.data_dir).export_dir;
        let path = std::path::PathBuf::from(&remembered);
        (remembered.is_empty() || !path.is_dir())
            .then(fallback)
            .unwrap_or(path)
    }

    /// Persist `dir` as the next save/export panel start directory.
    /// Callers pass the directory containing the chosen file (already
    /// `path.parent()`), so store it verbatim.
    fn remember_export_dir(&mut self, dir: &std::path::Path) {
        let mut p = crate::prefs::Prefs::load(&self.data_dir);
        let d = dir.display().to_string();
        if d != p.export_dir {
            p.export_dir = d;
            p.save(&self.data_dir);
        }
    }

    /// One note (`id`) → HTML (`md=false`) or Markdown (`md=true`) file.
    /// Issue 21: id-parameterized so the row context menu exports its own
    /// row, not the selection.
    fn export_note_file(
        &mut self,
        id: leanote_core::Id,
        md: bool,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let Some(n) = self
            .store()
            .and_then(|s| s.get_note_any(&id).ok().flatten())
        else {
            return;
        };
        let name = format!(
            "{}.{}",
            crate::export::safe_filename(&n.title),
            if md { "md" } else { "html" }
        );
        self.export_with_panel(name, cx, move |path| {
            let body = if md {
                crate::export::note_to_markdown_file(&n)
            } else {
                crate::export::note_to_html(&n)
            };
            std::fs::write(&path, body).map_err(|e| e.to_string())
        });
    }

    /// One note (`id`) → PDF rendered locally with typst. The server's
    /// exportPdf path is gone (it needs wkhtmltopdf the user's server lacks);
    /// rich-text notes are converted to markdown first.
    fn export_note_pdf(&mut self, id: leanote_core::Id, cx: &mut gpui_kit::Context<Self>) {
        let Some(n) = self
            .store()
            .and_then(|s| s.get_note_any(&id).ok().flatten())
        else {
            return;
        };
        let name = format!("{}.pdf", crate::export::safe_filename(&n.title));
        let title = n.title.clone();
        let src = leanote_reader::reader_markdown_src(&n.title, &n.content, n.is_markdown);
        self.export_with_panel(name, cx, move |path| {
            let bytes = crate::pdf::note_to_pdf_title(&title, &src)?;
            std::fs::write(&path, bytes).map_err(|e| e.to_string())
        });
    }

    /// One note (`id`) → Word `.docx` via knit-md-docx (pulldown-cmark +
    /// docx-rs). Same HTML→Markdown bridge as PDF for rich-text notes.
    fn export_note_docx(&mut self, id: leanote_core::Id, cx: &mut gpui_kit::Context<Self>) {
        let Some(n) = self
            .store()
            .and_then(|s| s.get_note_any(&id).ok().flatten())
        else {
            return;
        };
        let name = format!("{}.docx", crate::export::safe_filename(&n.title));
        self.export_with_panel(name, cx, move |path| {
            let bytes = crate::export::note_to_docx(&n)?;
            std::fs::write(&path, bytes).map_err(|e| e.to_string())
        });
    }

    /// Whole library → one `.leanote` JSON backup (JS export-leanote plugin
    /// shape; notebooks + every live note).
    fn export_backup(&mut self, cx: &mut gpui_kit::Context<Self>) {
        let name = "leanote-backup.leanote".to_string();
        let dir = self.data_dir.clone();
        let user = self.user_id.clone();
        self.export_with_panel(name, cx, move |path| {
            let store = leanote_core::Store::open(dir, user).map_err(|e| e.to_string())?;
            std::fs::write(&path, crate::export::backup_to_leanote_json(&store))
                .map_err(|e| e.to_string())
        });
    }
}

/// Save-panel default directory (std only; Windows sets USERPROFILE, not HOME).
fn home_dir() -> std::path::PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

impl AppShell {
    /// Ticket 12: one-way HTML → Markdown conversion of the selected
    /// rich-text note. Persisted (content rewritten, IsMarkdown=1, dirty)
    /// so the next push sends Markdown to the server; the reader re-renders
    /// straight from the converted store row.
    fn convert_selected_to_markdown(
        &mut self,
        id: leanote_core::Id,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if let Some(store) = self.store() {
            if matches!(store.convert_to_markdown(&id), Ok(Some(_))) {
                self.converted_note = Some(id);
            }
        }
        self.invalidate_lists();
        cx.notify();
    }
}

impl AppShell {
    // ---- Ticket 11: nav management actions (context menus + inline input) ----

    /// Modal notebook-name dialog shared by New and Rename (ticket 11
    /// follow-up: popup instead of the old inline row). `apply` runs on
    /// OK / Enter; Esc and Cancel just close.
    fn notebook_name_dialog(
        &mut self,
        title: i18n::Key,
        initial: Option<String>,
        apply: impl Fn(&mut Self, String, &mut gpui_kit::Context<Self>) + Clone + 'static,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let shell = cx.entity();
        let lang = self.lang;
        let dark = self.dark(cx);
        let name = cx.new(|cx| {
            let mut s = InputState::new(window, cx)
                .placeholder(i18n::t(lang, i18n::Key::NotebookNamePlaceholder));
            if let Some(v) = &initial {
                s = s.default_value(v.clone());
            }
            s
        });
        let first_focus = std::cell::Cell::new(true);
        let t = move |k: i18n::Key| i18n::t(lang, k);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first_focus.replace(false) {
                name.update(cx, |s, cx| s.focus(window, cx));
            }
            let apply = apply.clone();
            let ok = {
                let shell = shell.clone();
                let name = name.clone();
                move |_ev: &gpui_kit::ClickEvent, _window: &mut Window, cx: &mut gpui_kit::App| {
                    let value = name.read(cx).value().to_string();
                    let value = value.trim().to_string();
                    if !value.is_empty() {
                        shell.update(cx, |this, cx| apply(this, value, cx));
                    }
                    true
                }
            };
            dialog
                .w(px(360.))
                .title(t(title))
                .child(Input::new(&name).appearance(true).bordered(true).h_8())
                .bg(theme::material(Material::Popover, dark))
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.label(t(i18n::Key::Cancel))))
                        .child(
                            DialogAction::new().child(
                                Button::new("notebook-name-ok")
                                    .label(t(i18n::Key::Confirm))
                                    .primary(),
                            ),
                        ),
                )
                .on_ok(ok)
        });
    }

    /// Regular confirm dialog (Cancel / Log out) for both logout entries.
    fn logout_confirm_dialog(&mut self, window: &mut Window, cx: &mut gpui_kit::Context<Self>) {
        let shell = cx.entity();
        let lang = self.lang;
        // Dialog panels default to tokens.background, which the glass hack
        // (apply_wake_theme) sets fully transparent — the card would show
        // the window's frosted blur. Paint an opaque Popover surface here.
        let dark = self.dark(cx);
        window.open_alert_dialog(cx, move |alert, _window, _cx| {
            let shell_ok = shell.clone();
            alert
                .bg(theme::material(Material::Popover, dark))
                .title(i18n::t(lang, i18n::Key::LogoutConfirmTitle))
                .description(i18n::t(lang, i18n::Key::LogoutConfirmBody))
                .show_cancel(true)
                .ok_text(i18n::t(lang, i18n::Key::Logout))
                .cancel_text(i18n::t(lang, i18n::Key::Cancel))
                .on_ok(move |_ev, window, cx| {
                    // Runs while the alert layer is topmost: logout pops
                    // every dialog itself, then returning true lets kit
                    // close its (already-empty) layer harmlessly.
                    let _ = shell_ok.update(cx, |this, cx| this.logout(window, cx));
                    true
                })
        });
    }

    fn begin_new_notebook(
        &mut self,
        parent: String,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.notebook_name_dialog(
            i18n::Key::NewNotebook,
            None,
            move |this, title, cx| {
                if let Some(store) = this.store() {
                    let _ = store.create_notebook(&title, &parent);
                }
                this.invalidate_lists();
                cx.notify();
            },
            window,
            cx,
        );
    }

    fn begin_rename_notebook(
        &mut self,
        id: leanote_core::Id,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let current = self
            .store()
            .and_then(|s| s.notebook_title(&id).ok())
            .unwrap_or_default();
        self.notebook_name_dialog(
            i18n::Key::RenameNotebook,
            Some(current),
            move |this, title, cx| {
                if let Some(store) = this.store() {
                    let _ = store.rename_notebook(&id, &title);
                }
                this.invalidate_lists();
                cx.notify();
            },
            window,
            cx,
        );
    }

    fn begin_move_notebook(&mut self, id: leanote_core::Id, cx: &mut gpui_kit::Context<Self>) {
        self.nav_edit = Some(NavEdit::MoveNotebook { id });
        cx.notify();
    }

    fn begin_rename_tag(
        &mut self,
        old: String,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let name = cx.new(|cx| InputState::new(window, cx));
        self.nav_edit = Some(NavEdit::RenameTag { old, name });
        cx.notify();
    }

    /// Apply the in-flight edit (Enter / OK button). Empty input no-ops.
    fn apply_nav_edit(&mut self, cx: &mut gpui_kit::Context<Self>) {
        let edit = self.nav_edit.take();
        match edit {
            Some(NavEdit::RenameTag { old, name }) => {
                let new = name.read(cx).value().to_string();
                let new = new.trim();
                if !new.is_empty() && new != old {
                    if let Some(store) = self.store() {
                        let _ = store.rename_tag(&old, new);
                    }
                    if self.nav == NavSelection::Tag(old.clone()) {
                        self.nav = NavSelection::Tag(new.to_string());
                    }
                }
            }
            // MoveNotebook / MoveNote(Batch) resolve in their *_to fns.
            Some(NavEdit::MoveNotebook { .. })
            | Some(NavEdit::MoveNote { .. })
            | Some(NavEdit::MoveNoteBatch)
            | None => {}
        }
        self.invalidate_lists();
        cx.notify();
    }

    /// Context-menu "Move to…" target chosen: reparent as the last child.
    /// (Full drag-reorder is the drag-drop ticket's UI; Seq rewriting and
    /// the sibling-group push semantics are identical either way.)
    fn move_notebook_to(
        &mut self,
        id: leanote_core::Id,
        parent: String,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if let Some(store) = self.store() {
            let _ = store.move_notebook(&id, &parent, usize::MAX, &[]);
        }
        self.nav_edit = None;
        self.invalidate_lists();
        // Same as drop_notebook: reparenting is server-visible, sync now.
        self.sync_now(cx);
        cx.notify();
    }

    /// Delete after an AlertDialog confirm. The body warns when the subtree
    /// holds live notes (they go to trash, per ticket 11).
    fn delete_notebook_nav(
        &mut self,
        id: leanote_core::Id,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let shell = cx.entity();
        let lang = self.lang;
        let dark = self.dark(cx);
        let store = self.store();
        // JS delete guards run in this order: sub-notebooks first, then
        // notes — only an empty notebook can be deleted.
        let has_subs = store
            .as_ref()
            .and_then(|s| s.has_sub_notebooks(&id).ok())
            .unwrap_or(false);
        let count = store
            .as_ref()
            .and_then(|s| s.notebook_subtree_note_count(&id).ok())
            .unwrap_or(0);
        let id_str = id.to_string();
        // Guard: sub-notebooks must be deleted first (JS Notebook.getSubNotebooks check).
        if has_subs {
            window.open_alert_dialog(cx, move |alert, _window, _cx| {
                alert
                    .bg(theme::material(Material::Popover, dark))
                    .title(i18n::t(lang, i18n::Key::DeleteNotebookTitle))
                    .description(i18n::t(lang, i18n::Key::DeleteNotebookHasSubNotebooks))
                    .ok_text(i18n::t(lang, i18n::Key::Confirm))
            });
            return;
        }
        // Guard: notes must be deleted first (JS NotebookService.deleteNotebook check).
        if count > 0 {
            let body = SharedString::from(
                i18n::t(lang, i18n::Key::DeleteNotebookHasNotesBody)
                    .replace("{n}", &count.to_string()),
            );
            window.open_alert_dialog(cx, move |alert, _window, _cx| {
                alert
                    .bg(theme::material(Material::Popover, dark))
                    .title(i18n::t(lang, i18n::Key::DeleteNotebookTitle))
                    .description(body.clone())
                    .ok_text(i18n::t(lang, i18n::Key::Confirm))
            });
            return;
        }
        // Empty: confirm and delete.
        let body = SharedString::from(i18n::t(lang, i18n::Key::DeleteNotebookEmptyBody));
        window.open_alert_dialog(cx, move |alert, _window, _cx| {
            let shell_ok = shell.clone();
            let id_ok = id_str.clone();
            alert
                .bg(theme::material(Material::Popover, dark))
                .title(i18n::t(lang, i18n::Key::DeleteNotebookTitle))
                .description(body.clone())
                .show_cancel(true)
                .ok_text(i18n::t(lang, i18n::Key::DeleteNotebook))
                .cancel_text(i18n::t(lang, i18n::Key::Cancel))
                .on_ok(move |_ev, _window, cx| {
                    let _ = shell_ok.update(cx, |this, cx| {
                        let id = leanote_core::Id(id_ok.clone());
                        if let Some(store) = this.store() {
                            let _ = store.delete_notebook(&id);
                        }
                        if this.nav == NavSelection::Notebook(id.to_string()) {
                            this.nav = NavSelection::Recent;
                            this.selected = None;
                        }
                        this.invalidate_lists();
                        cx.notify();
                    });
                    true
                })
        });
    }

    fn delete_tag_nav(&mut self, tag: String, cx: &mut gpui_kit::Context<Self>) {
        if let Some(store) = self.store() {
            let _ = store.delete_tag(&tag);
        }
        if self.nav == NavSelection::Tag(tag) {
            self.nav = NavSelection::Recent;
            self.selected = None;
        }
        self.invalidate_lists();
        cx.notify();
    }
}

/// One note entry for the virtualized middle list. Issue 18: fixed row
/// height so every row (and thus its selection band) is identical —
/// uniform_list is an equal-height model. Title is one truncated line;
/// meta and excerpt likewise (compact rows, see NOTE_ROW_H).
/// Horizontal inset: the row pads itself 5px (selection-band breathing
/// room); the column adds its own padding on top.
/// `shell` (weak) routes the click to select_note — uniform_list closures
/// only get `&mut App`, not the view context.
fn note_list_row(
    shell: &gpui_kit::WeakEntity<AppShell>,
    n: &leanote_core::NoteMeta,
    meta: SharedString,
    desc: SharedString,
    is_sel: bool,
    divided: bool,
    dark: bool,
    fg: gpui_kit::Hsla,
    sel_fg: gpui_kit::Hsla,
    muted: gpui_kit::Hsla,
    hovered: bool,
    hover_bg: gpui_kit::Hsla,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> impl IntoElement + use<> {
    let shell = shell.clone();
    let shell_hover = shell.clone();
    let shell_menu = shell.clone();
    let id = n.note_id.clone();
    let id_menu = n.note_id.clone();
    let row_fg = if is_sel { sel_fg } else { fg };
    let row_muted = if is_sel { sel_fg } else { muted };
    // Issue 41: one bg transition channel per row — accent when selected,
    // else the kit's list-hover tint with its alpha doing the fade (lerps
    // stay in-family instead of sliding through transparent black).
    let row_bg = motion::transition(
        (format!("note-{}", n.note_id), "bg"),
        if is_sel {
            theme::accent()
        } else {
            hover_bg.opacity(if hovered { 1. } else { 0. })
        },
        theme::motion(),
        window,
        cx,
    );
    gpui_kit::base::v_flex()
        .id(n.note_id.to_string())
        .h(theme::ui(NOTE_ROW_H))
        .w_full()
        // px(), not py_1_5()/gap_0p5(): those are rem units (0.375/0.125 rem)
        // and uniform_list's measure_item lays the item out as root without
        // the shell's rem context — the resolved padding inflates ~4x
        // (measured 25px/side) and the row grows 75 -> 125px, leaving a
        // blank block under the text. Absolute px pins the row at
        // NOTE_ROW_H.
        .justify_center()
        .gap(px(1.))
        .px(px(5.))
        .rounded(px(theme::RADIUS_SELECTION))
        .bg(row_bg)
        .on_click(move |ev: &gpui_kit::ClickEvent, window, cx| {
            let mods = ev.modifiers();
            let dbl = ev.click_count() >= 2;
            let _ = shell.update(cx, |this: &mut AppShell, cx| {
                this.apply_selection(id.clone(), mods, window, cx);
                // Single click previews; double-click opens the editor.
                if dbl {
                    this.start_editing(window, cx, true);
                }
            });
        })
        .on_hover({
            let shell = shell_hover;
            let id = n.note_id.clone();
            move |on: &bool, _window, cx| {
                let _ = shell.update(cx, |this, cx| {
                    let next = AppShell::hover_slot(&this.hover_note, &id, *on);
                    if next != this.hover_note {
                        this.hover_note = next;
                        cx.notify();
                    }
                });
            }
        })
        .context_menu({
            let shell = shell_menu;
            let id = id_menu;
            let starred = n.star;
            let is_blog = n.is_blog;
            let lang = crate::i18n::system_lang();
            move |menu, window, cx| {
                // Feature 3: batch menu when the live multi-selection
                // covers this row; otherwise the per-note menu.
                let batch = shell
                    .read_with(cx, |s, _| {
                        s.selected_ids.len() > 1 && s.selected_ids.contains(&id)
                    })
                    .unwrap_or(false);
                if batch {
                    let count = shell
                        .read_with(cx, |s, _| s.selected_ids.len())
                        .unwrap_or(0);
                    note_row_menu_batch(menu, &shell, lang, count)
                } else {
                    note_row_menu(menu, &shell, &id, lang, starred, is_blog, window, cx)
                }
            }
        })
        .child(
            // Title block: one truncated line. The star rides in the
            // corner without stealing title width.
            gpui_kit::base::h_flex()
                .gap_1()
                .child(
                    gpui_kit::div().flex_1().min_w_0().truncate().child(
                        Label::new(n.title.clone())
                            .text_size(theme::ui(14.))
                            .line_height(theme::ui(19.))
                            .text_color(row_fg),
                    ),
                )
                .when(n.is_blog, |el| {
                    el.child(
                        Icon::new(IconName::Globe)
                            .xsmall()
                            .flex_none()
                            .text_color(row_muted),
                    )
                })
                .when(n.star, |el| {
                    el.child(
                        Icon::new(IconName::StarFill)
                            .xsmall()
                            .flex_none()
                            .text_color(row_muted),
                    )
                }),
        )
        .child(
            gpui_kit::div()
                .truncate()
                .flex_shrink_0()
                .child(small_label(meta, row_muted)),
        )
        .child(
            // Issue 19: content excerpt — single truncated line.
            // truncate() alone shrinks to 0 height in a column flex
            // (overflow_hidden divs measure 0 under compression) —
            // flex_shrink_0 keeps the line's natural 20px.
            gpui_kit::div()
                .truncate()
                .flex_shrink_0()
                .child(small_label(desc, row_muted)),
        )
        .when(divided && !is_sel, |el| {
            // Issue 23 #11: 1px separator under the row — last row and the
            // selected accent band stay clean.
            el.child(
                gpui_kit::div()
                    .h(theme::ui(NOTE_ROW_DIVIDER_H))
                    .w_full()
                    .bg(theme::border(dark)),
            )
        })
}

/// Issue 18/21: right-click menu on a note row — star toggle + exports
/// (issue 21) and move/delete. Menu actions act on their OWN row: the
/// export helpers take an explicit note id, not the selection.
fn note_row_menu(
    menu: gpui_kit::component::menu::PopupMenu,
    shell: &gpui_kit::WeakEntity<AppShell>,
    id: &leanote_core::Id,
    lang: Lang,
    starred: bool,
    is_blog: bool,
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::Context<gpui_kit::component::menu::PopupMenu>,
) -> gpui_kit::component::menu::PopupMenu {
    let shell = shell.clone();
    let id = id.clone();
    let shell_mv = shell.clone();
    let shell_del = shell.clone();
    let shell_star = shell.clone();
    let shell_blog = shell.clone();
    let id_mv = id.clone();
    let id_del = id.clone();
    let id_star = id.clone();
    let id_blog = id.clone();
    menu.item(
        PopupMenuItem::new(i18n::t(lang, i18n::Key::MoveNoteTo)).on_click(
            move |_ev, _window, cx| {
                let _ = shell_mv.update(cx, |this, cx| {
                    this.nav_edit = Some(NavEdit::MoveNote { id: id_mv.clone() });
                    cx.notify();
                });
            },
        ),
    )
    .separator()
    .item(
        PopupMenuItem::new(if starred {
            i18n::t(lang, i18n::Key::UnstarNote)
        } else {
            i18n::t(lang, i18n::Key::StarNote)
        })
        .on_click(move |_ev, _window, cx| {
            let _ = shell_star.update(cx, |this, cx| this.toggle_star(id_star.clone(), cx));
        }),
    )
    .item(
        PopupMenuItem::new(if is_blog {
            i18n::t(lang, i18n::Key::UnpublishBlog)
        } else {
            i18n::t(lang, i18n::Key::PublishBlog)
        })
        .on_click(move |_ev, _window, cx| {
            let _ = shell_blog.update(cx, |this, cx| {
                this.set_note2blog(id_blog.clone(), !is_blog, cx)
            });
        }),
    )
    // Exports live one level down (Markdown / HTML / PDF / Word): four
    // flat items dominated the menu and buried delete.
    .submenu(
        i18n::t(lang, i18n::Key::ExportAs),
        window,
        cx,
        move |menu: gpui_kit::component::menu::PopupMenu, _w, _cx| {
            let shell_md = shell.clone();
            let shell_html = shell.clone();
            let shell_pdf = shell.clone();
            let shell_docx = shell.clone();
            let id_md = id.clone();
            let id_html = id.clone();
            let id_pdf = id.clone();
            let id_docx = id.clone();
            menu.item(
                PopupMenuItem::new(i18n::t(lang, i18n::Key::ExportMarkdown)).on_click(
                    move |_ev, _window, cx| {
                        let _ = shell_md.update(cx, |this, cx| {
                            this.export_note_file(id_md.clone(), true, cx)
                        });
                    },
                ),
            )
            .item(
                PopupMenuItem::new(i18n::t(lang, i18n::Key::ExportHtml)).on_click(
                    move |_ev, _window, cx| {
                        let _ = shell_html.update(cx, |this, cx| {
                            this.export_note_file(id_html.clone(), false, cx)
                        });
                    },
                ),
            )
            .item(
                PopupMenuItem::new(i18n::t(lang, i18n::Key::ExportPdf)).on_click(
                    move |_ev, _window, cx| {
                        let _ = shell_pdf
                            .update(cx, |this, cx| this.export_note_pdf(id_pdf.clone(), cx));
                    },
                ),
            )
            .item(
                PopupMenuItem::new(i18n::t(lang, i18n::Key::ExportWord)).on_click(
                    move |_ev, _window, cx| {
                        let _ = shell_docx
                            .update(cx, |this, cx| this.export_note_docx(id_docx.clone(), cx));
                    },
                ),
            )
        },
    )
    .separator()
    .item(
        PopupMenuItem::new(i18n::t(lang, i18n::Key::DeleteNote)).on_click(
            move |_ev, _window, cx| {
                let _ = shell_del.update(cx, |this, cx| this.delete_note(id_del.clone(), cx));
            },
        ),
    )
}

/// Feature 3: batch menu while the multi-selection covers the clicked
/// row. Exports/PDF stay single-note (export_note_* take one id; a zip
/// exporter is out of scope).
fn note_row_menu_batch(
    menu: gpui_kit::component::menu::PopupMenu,
    shell: &gpui_kit::WeakEntity<AppShell>,
    lang: Lang,
    count: usize,
) -> gpui_kit::component::menu::PopupMenu {
    let shell_star = shell.clone();
    let shell_blog = shell.clone();
    let shell_del = shell.clone();
    let shell_mv = shell.clone();
    menu.item(
        PopupMenuItem::new(format!(
            "{} ({})",
            i18n::t(lang, i18n::Key::MoveNoteTo),
            count
        ))
        .on_click(move |_ev, _window, cx| {
            // Reuse the single-note move picker; the commit routes to
            // batch_move_to while a multi-select is live.
            let _ = shell_mv.update(cx, |this, cx| {
                this.nav_edit = Some(NavEdit::MoveNoteBatch);
                cx.notify();
            });
        }),
    )
    .separator()
    .item(
        PopupMenuItem::new(i18n::t(lang, i18n::Key::StarNote)).on_click(move |_ev, _window, cx| {
            let _ = shell_star.update(cx, |this, cx| this.batch_star(cx));
        }),
    )
    .item(
        PopupMenuItem::new(i18n::t(lang, i18n::Key::PublishBlog)).on_click(
            move |_ev, _window, cx| {
                let _ = shell_blog.update(cx, |this, cx| this.batch_set_note2blog(true, cx));
            },
        ),
    )
    .separator()
    .item(
        PopupMenuItem::new(i18n::t(lang, i18n::Key::DeleteNote)).on_click(
            move |_ev, _window, cx| {
                let _ = shell_del.update(cx, |this, cx| this.batch_delete(cx));
            },
        ),
    )
}

impl Render for AppShell {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> impl IntoElement {
        let dark = self.dark(cx);
        let lang = self.lang;
        let t = move |k: i18n::Key| i18n::t(lang, k);
        // Round 3: root stays TRANSPARENT so the NSVisualEffectView blur
        // reaches the nav pane; every other pane paints an opaque surface
        // over it (list: double .bg below, reader/editor: Background).
        // Root painting Material::Base would glass the whole window.
        let base_bg = gpui_kit::transparent_black();

        // Root paints nothing; panes own their backgrounds.
        let root = gpui_kit::base::v_flex()
            .id("shell-root")
            .track_focus(&self.root_focus)
            .size_full()
            .bg(base_bg)
            .text_color(cx.theme().foreground)
            .on_action(cx.listener(
                |this, _: &crate::search_overlay::ToggleFocusMode, _window, cx| {
                    // Issue 19: hide left + middle panes for pure reading.
                    this.focus_mode = !this.focus_mode;
                    cx.notify();
                },
            ))
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, _window, cx| {
                // Issue 21 需求10: ESC leaves the full-window preview. A
                // capture_action can't be used: Escape's key binding lives
                // in the Input context, which isn't rendered while the
                // preview is open, so the action never dispatches.
                if this.full_preview
                    && ev.keystroke.key == "escape"
                    && !ev.keystroke.modifiers.platform
                    && !ev.keystroke.modifiers.control
                {
                    this.full_preview = false;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(
                |this, _: &crate::search_overlay::ToggleFullPreview, window, cx| {
                    // Issue 21 需求10: only meaningful with a selected note.
                    if this.selected.is_some() {
                        this.full_preview = !this.full_preview;
                        if this.full_preview {
                            window.focus(&this.preview_focus, cx);
                        } else if let Some(ed) = this.editing.as_ref() {
                            let handle = gpui_kit::Focusable::focus_handle(ed.content.read(cx), cx);
                            window.focus(&handle, cx);
                        }
                        cx.notify();
                    }
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::search_overlay::ToggleSearch, window, cx| {
                    // Any phase: the dialog layer is window-level.
                    this.toggle_search(window, cx);
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::search_overlay::OpenSettings, window, cx| {
                    // Issue 20: ⌘, / Ctrl+, (see bind_keys in main.rs).
                    window.close_dialog(cx);
                    this.open_settings(window, cx);
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::search_overlay::QuickNewNote, window, cx| {
                    window.close_dialog(cx);
                    this.new_note(window, cx);
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::search_overlay::QuickSyncNow, window, cx| {
                    window.close_dialog(cx);
                    this.sync_now(cx);
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::search_overlay::QuickForceSync, window, cx| {
                    window.close_dialog(cx);
                    this.force_sync_now(cx);
                },
            ));
        // Issue 17: no separate titlebar strip. The left nav's 44px header
        // region is the drag area (see render_nav); every pane runs flush
        // to the window top edge.

        // Issue 18: panes are user-resizable; widths persist (prefs).
        // The group wraps every phase's three children in panels so the
        // saved geometry applies from the login frame onward.
        let prefs = crate::prefs::Prefs::load(&self.data_dir);
        let widths = prefs.pane_widths;
        let mut body = gpui_kit::component::h_resizable("main-panes").on_resize({
            let dir = self.data_dir.clone();
            move |state, _window, cx| {
                let sizes = state.read(cx).sizes();
                if sizes.len() < 2 {
                    return;
                }
                let mut p = crate::prefs::Prefs::load(&dir);
                // Issue 19: outer group = [left | rest]; mid is owned by
                // the nested "mid-reader" group.
                p.pane_widths.left = Some(sizes[0].as_f32().round());
                p.save(&dir);
            }
        });

        match &self.phase {
            Phase::Login | Phase::SigningIn | Phase::Failed { .. } => {
                // Not signed in: right pane IS the login form (spec §1).
                // Side panels stay as slots but collapse to zero — keeps
                // the same 3-panel tree (and divider state) as the shell
                // so post-login layout is untouched (same trick as ⌘T
                // full preview).
                let error = match &self.phase {
                    Phase::Failed { error } => Some(error.clone()),
                    _ => None,
                };
                let busy = matches!(self.phase, Phase::SigningIn);
                // Built here: on_click needs cx.listener (Context of Self).
                let sign_in = if busy {
                    Button::new("sign-in")
                        .label(t(i18n::Key::SigningIn))
                        .primary()
                        .disabled(true)
                } else {
                    Button::new("sign-in")
                        .label(t(i18n::Key::SignIn))
                        .primary()
                        .on_click(cx.listener(|this, _ev, _window, cx| this.start_login(cx)))
                };
                body = body
                    .child(
                        resizable_panel()
                            .size(px(widths.left.unwrap_or(LEFT_W)))
                            .size_range(px(LEFT_RANGE.0)..px(LEFT_RANGE.1))
                            .fixed()
                            .visible(false),
                    )
                    .child(
                        resizable_panel()
                            .size(px(widths.mid.unwrap_or(MID_W)))
                            .size_range(px(MID_RANGE.0)..px(MID_RANGE.1))
                            .fixed()
                            .visible(false),
                    )
                    .child(resizable_panel().child(render_login(
                        dark,
                        error,
                        sign_in,
                        &t,
                        &self.host,
                        &self.email,
                        &self.password,
                    )));
            }
            Phase::Syncing { lines, done, total } => {
                // Issue 41: skeleton shell — the real three-pane layout
                // with bone rows while first-login full sync runs, so the
                // app reads as "content arriving" instead of a spinner
                // void; the right pane keeps the live progress card. This
                // is the only wait a skeleton can ever cover — list reads
                // are synchronous SQLite.
                let glass = crate::prefs::Prefs::load(&self.data_dir).glass;
                body = body
                    .child(
                        resizable_panel()
                            .size(px(widths.left.unwrap_or(LEFT_W)))
                            .size_range(px(LEFT_RANGE.0)..px(LEFT_RANGE.1))
                            .fixed()
                            .child(nav_skeleton(dark, &glass)),
                    )
                    .child(
                        resizable_panel()
                            .size(px(widths.mid.unwrap_or(MID_W)))
                            .size_range(px(MID_RANGE.0)..px(MID_RANGE.1))
                            .fixed()
                            .child(list_skeleton(dark)),
                    )
                    .child(resizable_panel().child(render_syncing(dark, lines, *done, *total, &t)));
            }
            Phase::SyncDone(summary) => {
                body = body
                    .child(
                        resizable_panel()
                            .size(px(widths.left.unwrap_or(LEFT_W)))
                            .size_range(px(LEFT_RANGE.0)..px(LEFT_RANGE.1))
                            .fixed()
                            .visible(false),
                    )
                    .child(
                        resizable_panel()
                            .size(px(widths.mid.unwrap_or(MID_W)))
                            .size_range(px(MID_RANGE.0)..px(MID_RANGE.1))
                            .fixed()
                            .visible(false),
                    )
                    .child(resizable_panel().child(render_sync_done(dark, summary, &t, cx)));
            }
            Phase::Shell { .. } if self.full_preview => {
                // Issue 21 需求10: ⌘T full-window preview — the selected
                // note's markdown (editor buffer while editing) rendered
                // edge-to-edge; ESC/⌘T/✕ leave.
                //
                // Layout bug fix: the preview must keep the SAME 3-panel
                // tree (nav | list | reader) as the normal shell. Swapping
                // in a single-panel body let `sync_panels_count` truncate
                // the group state (3 → 1) and re-expand it (1 → 3) on
                // exit, which redistributed sizes and lost the user's
                // dragged divider positions. `visible(false)` keeps the
                // panel slots (and their recorded sizes) while collapsing
                // them, so leaving the preview restores the exact layout.
                let close = self.selected.is_none();
                if close {
                    self.full_preview = false;
                }
                let src = self
                    .editing
                    .as_ref()
                    .map(|ed| ed.content.read(cx).value().to_string())
                    .or_else(|| {
                        self.selected
                            .clone()
                            .and_then(|id| {
                                self.store()
                                    .and_then(|s| s.get_note_any(&id).ok().flatten())
                            })
                            .map(|n| n.content)
                    });
                let title = self
                    .editing
                    .as_ref()
                    .map(|ed| ed.title.read(cx).value().to_string())
                    .or_else(|| {
                        self.selected
                            .clone()
                            .and_then(|id| {
                                self.store()
                                    .and_then(|s| s.get_note_any(&id).ok().flatten())
                            })
                            .map(|n| n.title)
                    });
                if let (Some(_title), Some(content)) = (title, src) {
                    let content = self
                        .store()
                        .map(|s| leanote_reader::resolve_note_images(&content, &s))
                        .unwrap_or(content);
                    let preview_px =
                        px(theme::preview_font_px(&prefs.editor_font_size, prefs.zoom));
                    // Comfortable reading frame (round 32): a capped,
                    // centered 1120px column (mx_auto leaves the rest as
                    // margin — the wider the window, the bigger the gutters)
                    // plus 48px inner padding. A lone note edge-to-edge on a
                    // fullscreen window reads as a wall of text. Top stays
                    // slim (just the close button), bottom gets extra room
                    // past the scroll end.
                    let preview = gpui_kit::base::v_flex()
                        .id("full-preview")
                        .track_focus(&self.preview_focus)
                        .debug_selector(|| "full-preview".into())
                        .size_full()
                        // Opaque surface: without it the window's blurred
                        // NSVisualEffectView shows through the preview.
                        .bg(theme::material(Material::Background, dark))
                        .pt(px(24.))
                        .pb(px(48.))
                        .px(px(48.))
                        .max_w(px(1120.))
                        .mx_auto()
                        .text_size(preview_px)
                        .child(
                            gpui_kit::base::h_flex().justify_end().child(
                                Button::new("full-preview-close")
                                    .icon(IconName::CircleX)
                                    .ghost()
                                    .small()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.full_preview = false;
                                        cx.notify();
                                    })),
                            ),
                        )
                        .child(
                            mermaid_view(
                                TextView::markdown("full-preview", content),
                                dark,
                                Some(cx.entity().downgrade()),
                            )
                            .style(markdown_view_style())
                            .scrollable(true)
                            .on_link_click(|url, _ev, _window, cx| cx.open_url(url)),
                        );
                    body = body
                        .child(
                            resizable_panel()
                                .size(px(widths.left.unwrap_or(LEFT_W)))
                                .size_range(px(LEFT_RANGE.0)..px(LEFT_RANGE.1))
                                .visible(false),
                        )
                        .child(
                            resizable_panel()
                                .size(px(widths.mid.unwrap_or(MID_W)))
                                .size_range(px(MID_RANGE.0)..px(MID_RANGE.1))
                                .visible(false),
                        )
                        // The 1120px preview column leaves gutters that
                        // fall on the panel root — paint the full pane
                        // opaque so the frosted window never shows through.
                        .child(
                            resizable_panel().child(
                                gpui_kit::base::v_flex()
                                    .size_full()
                                    .bg(theme::material(Material::Background, dark))
                                    .child(preview),
                            ),
                        );
                } else {
                    self.full_preview = false;
                }
            }
            Phase::Shell { .. } => {
                let dir = self.data_dir.clone();
                let widths2 = widths;
                let inner = gpui_kit::component::h_resizable("mid-reader")
                    .on_resize(move |state, _window, cx| {
                        let sizes = state.read(cx).sizes();
                        if sizes.len() < 2 {
                            return;
                        }
                        let mut p = crate::prefs::Prefs::load(&dir);
                        p.pane_widths.mid = Some(sizes[0].as_f32().round());
                        p.save(&dir);
                    })
                    .when(!self.focus_mode, |el| {
                        el.child(
                            resizable_panel()
                                .size(px(widths2.mid.unwrap_or(MID_W)))
                                .size_range(px(MID_RANGE.0)..px(MID_RANGE.1))
                                .fixed()
                                .child(self.render_list(dark, &t, window, cx)),
                        )
                    });
                let reader = resizable_panel().child(self.render_reader(dark, &t, window, cx));
                body = if self.focus_mode {
                    body.child(reader)
                } else {
                    body.child(
                        resizable_panel()
                            .size(px(widths.left.unwrap_or(LEFT_W)))
                            .size_range(px(LEFT_RANGE.0)..px(LEFT_RANGE.1))
                            .fixed()
                            .child(self.render_nav(dark, &t, window, cx)),
                    )
                    .child(resizable_panel().child(inner.child(reader)))
                };
            }
        }

        // Item 6: right-click image menu, drawn above everything else.
        let root = match self.image_menu.clone() {
            Some((menu, position)) => root.child(
                gpui_kit::deferred(
                    gpui_kit::anchored()
                        .position(position)
                        .snap_to_window_with_margin(gpui_kit::px(8.))
                        .child(menu),
                )
                .with_priority(gpui_kit::base::POPUP_PRIORITY),
            ),
            None => root,
        };
        root.child(body)
            // ADR-0011 amendment: caption controls overlay the top-right in
            // every phase; painted after `body` so they stack above panes.
            .when(cfg!(not(target_os = "macos")), |this| {
                this.child(win_controls())
            })
    }
}

fn small_label(text: impl Into<SharedString>, color: gpui_kit::Hsla) -> Label {
    Label::new(text).text_size(theme::ui(13.)).text_color(color)
}

// --- Notebook sidebar drag-reorder (ticket 11 follow-up) ---

/// Drag payload: id + title so the ghost renders without store access.
#[derive(Clone, Debug)]
struct NotebookDrag {
    id: String,
    title: String,
}

/// Ghost shown under the pointer while dragging (`on_drag` render view).
struct NotebookDragGhost(SharedString);

impl Render for NotebookDragGhost {
    fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
        gpui_kit::base::h_flex()
            .id("notebook-drag-ghost")
            .gap_2()
            .px_2()
            .py_1()
            .rounded(px(6.))
            .bg(theme::accent())
            .shadow_md()
            .child(
                Icon::new(AssetIcon::FolderClosed)
                    .small()
                    .text_color(theme::accent_foreground()),
            )
            .child(
                Label::new(self.0.clone())
                    .text_size(theme::ui(13.))
                    .text_color(theme::accent_foreground()),
            )
    }
}

/// State for the manual window-drag region (mirrors kit TitleBar's TODO
/// workaround for GPUI pre-0.2.3). `press` anchors the drag threshold:
/// the window only moves after the pointer travels DRAG_THRESHOLD from the
/// press, so a click on an interactive child never jiggles the window
/// (ADR-0011 amendment).
struct DragHeaderState {
    should_move: bool,
    press: Option<gpui_kit::Point<gpui_kit::Pixels>>,
}

/// Press-and-move threshold before a client-area press turns into a window
/// drag (logical px, standard 4px UI drag slop).
const DRAG_THRESHOLD: f32 = 4.;

impl Render for DragHeaderState {
    fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
        gpui_kit::div()
    }
}

fn drag_header(
    dark: bool,
    window: &mut Window,
    lang: i18n::Lang,
    cx: &mut gpui_kit::Context<AppShell>,
) -> impl IntoElement + use<> {
    let state = window.use_state(cx, |_, _| DragHeaderState {
        should_move: false,
        press: None,
    });
    let is_macos = cfg!(target_os = "macos");
    // ADR-0011 amendment (2026-10-31/11-01): caption buttons live in a
    // root-level top-right overlay (win_controls), so this header keeps the
    // search entry only on macOS (issue 20 Q7: no app-name label there).
    // Windows/Linux add the app icon + name at the drag region's left end
    // (user round 2026-11-01: the search-only header read as empty). The
    // drag region stays a SIBLING of the search button — never its parent:
    // on Windows every pixel of a WindowControlArea::Drag hitbox answers
    // NCHITTEST with HTCAPTION (the platform callback matches any
    // window-control hitbox in the mouse stack, and a child cannot punch
    // through its parent's hitbox), so an interactive element inside a drag
    // region never receives clicks. The icon + name are non-interactive, so
    // they live INSIDE the drag region: dragging by the app name is the
    // Windows titlebar convention.
    gpui_kit::div()
        .id("nav-drag-header")
        .flex()
        .flex_none()
        .items_center()
        .h(theme::ui(TITLEBAR_H))
        .w_full()
        .when(is_macos, |this| this.pl(px(80.)))
        .child(
            gpui_kit::base::h_flex()
                .id("nav-drag-region")
                .flex_1()
                .min_w_0()
                .h_full()
                .debug_selector(|| "nav-drag-region".into())
                .when(!is_macos, |this| {
                    this.child(
                        gpui_kit::base::h_flex()
                            .flex_none()
                            .items_center()
                            .gap_1()
                            .pl_1()
                            .debug_selector(|| "nav-app-name".into())
                            .child(gpui_kit::img(app_icon()).flex_none().size(theme::ui(16.)))
                            .child(
                                Label::new("Leanote")
                                    .text_size(theme::ui(13.))
                                    .text_color(theme::muted_foreground(dark)),
                            ),
                    )
                })
                .when(is_macos, |this| {
                    this.on_double_click(|_, window, _| window.titlebar_double_click())
                })
                .on_mouse_down_out(window.listener_for(&state, |s, _, _, _| {
                    s.should_move = false;
                    s.press = None;
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    window.listener_for(&state, |s, ev: &MouseDownEvent, _, _| {
                        s.should_move = true;
                        s.press = Some(ev.position);
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    window.listener_for(&state, |s, _, _, _| {
                        s.should_move = false;
                        s.press = None;
                    }),
                )
                .on_mouse_move(
                    window.listener_for(&state, |s, ev: &MouseMoveEvent, window, _| {
                        if s.should_move && drag_threshold_reached(s.press, ev.position) {
                            s.should_move = false;
                            s.press = None;
                            begin_window_drag(window);
                        }
                    }),
                )
                .window_control_area(WindowControlArea::Drag),
        )
        // Issue 19: search entry point in the header (opens the ⌘K
        // overlay). Outside the drag region so Windows clicks reach it.
        .child(
            gpui_kit::base::h_flex().flex_none().pr_2().child(
                Button::new("header-search")
                    .icon(AssetIcon::Search)
                    .ghost()
                    .small()
                    .tooltip(i18n::t(lang, i18n::Key::TooltipSearch))
                    .on_click(cx.listener(|this, _ev, window, cx| this.toggle_search(window, cx))),
            ),
        )
}

/// The rounded app-icon tile (128×128 PNG downscaled from
/// logo/icon-black-white.png at build-time asset generation; same source as
/// the Windows packaging icon). White glyph on dark tile reads on both
/// light and dark themes. Decoded once via the gpui image cache.
fn app_icon() -> gpui_kit::ImageSource {
    static ICON: std::sync::LazyLock<std::sync::Arc<gpui_kit::Image>> =
        std::sync::LazyLock::new(|| {
            std::sync::Arc::new(gpui_kit::Image::from_bytes(
                gpui_kit::ImageFormat::Png,
                include_bytes!("../assets/app-icon.png").to_vec(),
            ))
        });
    gpui_kit::ImageSource::Image(ICON.clone())
}

/// Press + `DRAG_THRESHOLD` of travel = a window drag, not a click.
fn drag_threshold_reached(
    press: Option<gpui_kit::Point<gpui_kit::Pixels>>,
    current: gpui_kit::Point<gpui_kit::Pixels>,
) -> bool {
    let Some(press) = press else {
        return false;
    };
    let d = current - press;
    let (dx, dy) = (d.x.as_f32(), d.y.as_f32());
    dx * dx + dy * dy >= DRAG_THRESHOLD * DRAG_THRESHOLD
}

/// Test hook: counts begin_window_drag invocations (wiring proof for the
/// title-row press-drag listeners; the drag itself is an OS handoff).
#[cfg(test)]
static BEGIN_DRAG_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
fn begin_drag_calls() -> usize {
    BEGIN_DRAG_CALLS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Move the window from a client-area press. Windows has no
/// `start_window_move` in its gpui backend (dragging works via HTCAPTION
/// hit-testing, which client-area rows cannot use without eating their own
/// clicks), so hand the press to the OS caption drag loop instead
/// (main.rs win_dpi_resync::start_window_drag); macOS/Linux keep gpui's
/// start_window_move.
fn begin_window_drag(window: &mut Window) {
    #[cfg(test)]
    BEGIN_DRAG_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(target_os = "windows")]
    {
        crate::win_dpi_resync::start_window_drag();
        let _ = window;
    }
    #[cfg(not(target_os = "windows"))]
    window.start_window_move();
}

/// ADR-0011: 一个自绘窗口控制按钮（Windows/Linux）。hitbox 交给平台层
/// 处理，元素本身只提供 44×32 视觉区 + hover 反馈；关闭钮 hover 红底
/// 白 icon（Windows 惯例，ADR-0011 原裁决）。
///
/// `occlude()` 是 Windows 上按钮可用的前提：平台 hit-test 回调按鼠标
/// 命中栈应答 NCHITTEST，occlude 的 BlockMouse hitbox 把下方 drag strip
/// 的 Drag hitbox 截断——没有它，压在 drag strip 上方的按钮永远被判成
/// HTCAPTION（点击只会拖动窗口）。
fn win_control_btn(
    id: &'static str,
    icon: AssetIcon,
    area: WindowControlArea,
) -> impl IntoElement + use<> {
    gpui_kit::div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(theme::ui(WIN_CONTROL_W))
        .h(theme::ui(WIN_CONTROL_H))
        .when(area == WindowControlArea::Close, |this| {
            this.hover(|s| {
                s.bg(gpui_kit::rgba(0xC42B1CFF))
                    .text_color(gpui_kit::rgba(0xFFFFFFFF))
            })
        })
        .when(area != WindowControlArea::Close, |this| {
            this.hover(|s| s.bg(gpui_kit::rgba(0x00000014)))
        })
        .child(Icon::new(icon))
        .occlude()
        .window_control_area(area)
}

/// ADR-0011 amendment (2026-10-31): the three caption buttons live in a
/// root-level overlay flush to the window's top-right corner — where
/// Windows/Linux users expect them — painted after (above) every pane so
/// they exist in ALL phases: the old spot inside the nav header vanished
/// with the hidden nav during login/syncing. macOS keeps native traffic
/// lights and renders no overlay.
fn win_controls() -> impl IntoElement {
    gpui_kit::base::h_flex()
        .absolute()
        .top_0()
        .right_0()
        .items_center()
        .debug_selector(|| "win-controls".into())
        .child(win_control_btn(
            "win-min",
            AssetIcon::Minus,
            WindowControlArea::Min,
        ))
        .child(win_control_btn(
            "win-max",
            AssetIcon::Square,
            WindowControlArea::Max,
        ))
        .child(win_control_btn(
            "win-close",
            AssetIcon::X,
            WindowControlArea::Close,
        ))
}

/// Issue 17/21: transparent drag strip at the top of the right pane — drag
/// region only, no content. Reader keeps the 28px strip; the editor uses a
/// slim 10px strip (issue 21) so the title sits closer to the top.
fn reader_drag_strip(
    height: f32,
    window: &mut Window,
    cx: &mut gpui_kit::Context<AppShell>,
) -> impl IntoElement + use<> {
    let state = window.use_state(cx, |_, _| DragHeaderState {
        should_move: false,
        press: None,
    });
    let is_macos = cfg!(target_os = "macos");
    gpui_kit::div()
        .id("reader-drag-strip")
        .flex()
        .flex_none()
        .items_center()
        .h(theme::ui(height))
        .w_full()
        .when(is_macos, |this| {
            this.on_double_click(|_, window, _| window.titlebar_double_click())
        })
        .on_mouse_down_out(window.listener_for(&state, |s, _, _, _| s.should_move = false))
        .on_mouse_down(
            MouseButton::Left,
            window.listener_for(&state, |s, _, _, _| s.should_move = true),
        )
        .on_mouse_up(
            MouseButton::Left,
            window.listener_for(&state, |s, _, _, _| s.should_move = false),
        )
        .on_mouse_move(window.listener_for(&state, |s, _, window, _| {
            if s.should_move {
                s.should_move = false;
                window.start_window_move();
            }
        }))
        .window_control_area(WindowControlArea::Drag)
}

fn render_login(
    dark: bool,
    error: Option<SharedString>,
    sign_in: gpui_kit::component::button::Button,
    t: &dyn Fn(i18n::Key) -> &'static str,
    host: &gpui_kit::Entity<InputState>,
    email: &gpui_kit::Entity<InputState>,
    password: &gpui_kit::Entity<InputState>,
) -> impl IntoElement + use<> {
    let fg = theme::foreground(dark);
    let muted = theme::muted_foreground(dark);
    let title = Label::new(t(i18n::Key::LoginTitle))
        .text_size(theme::ui(22.))
        .text_color(fg);
    let subtitle = small_label(t(i18n::Key::LoginSubtitle), muted);

    let host_field = gpui_kit::base::v_flex()
        .gap_1()
        .child(small_label(t(i18n::Key::Host), muted))
        .child(Input::new(host).appearance(true).bordered(true));
    let email_field = gpui_kit::base::v_flex()
        .gap_1()
        .child(small_label(t(i18n::Key::Email), muted))
        .child(Input::new(email).appearance(true).bordered(true));
    let password_field = gpui_kit::base::v_flex()
        .gap_1()
        .child(small_label(t(i18n::Key::Password), muted))
        .child(Input::new(password).appearance(true).bordered(true));

    let mut form = gpui_kit::base::v_flex()
        .gap_3()
        .w(theme::ui(360.))
        .child(title)
        .child(subtitle)
        .child(host_field)
        .child(email_field)
        .child(password_field)
        .child(sign_in);
    if let Some(err) = error {
        form = form.child(
            Label::new(format!(
                "{} / {}: {}",
                t(i18n::Key::LoginFailed),
                t(i18n::Key::SyncFailed),
                err
            ))
            .text_size(theme::ui(13.))
            .text_color(gpui_kit::hsla(0. / 360., 0.78, 0.46, 1.)),
        );
    }

    // Right pane: background material with a centered column.
    gpui_kit::base::v_flex()
        .flex_1()
        .h_full()
        .bg(theme::material(Material::Background, dark))
        .items_center()
        .justify_center()
        .child(form)
        .into_element()
}

fn render_syncing(
    dark: bool,
    lines: &[SharedString],
    done: usize,
    total: usize,
    t: &dyn Fn(i18n::Key) -> &'static str,
) -> impl IntoElement {
    let muted = theme::muted_foreground(dark);
    let rows = lines
        .iter()
        .rev()
        .take(8)
        .map(|l| small_label(l.clone(), muted))
        .collect::<Vec<_>>();
    // Progress bar: indeterminate while chunking indexes (no server-side
    // total), deterministic once the content stage reports done/total.
    let bar = if total > 0 {
        Progress::new("sync-progress").value(done as f32 / total as f32 * 100.)
    } else {
        Progress::new("sync-progress").loading(true)
    };
    let caption = if total > 0 {
        SharedString::from(format!(
            "{}/{} · {}",
            done,
            total,
            t(i18n::Key::SyncingContents)
        ))
    } else {
        SharedString::from(t(i18n::Key::SyncingSubtitle))
    };
    gpui_kit::base::v_flex()
        .flex_1()
        .h_full()
        .bg(theme::material(Material::Background, dark))
        .items_center()
        .justify_center()
        .child(
            gpui_kit::base::v_flex()
                .gap_3()
                .w(theme::ui(360.))
                .child(
                    gpui_kit::base::h_flex()
                        .gap_2()
                        .child(Spinner::new())
                        .child(
                            Label::new(t(i18n::Key::SyncingTitle))
                                .text_size(theme::ui(22.))
                                .text_color(theme::foreground(dark)),
                        ),
                )
                .child(bar)
                .child(small_label(caption, muted))
                .child(gpui_kit::base::v_flex().gap_1().children(rows)),
        )
        .into_element()
}

/// Issue 41: nav-shaped bones for the sync phase — three fixed pills, a
/// group-header stub, tree pills — under the traffic-light lane.
fn nav_skeleton(dark: bool, glass: &str) -> impl IntoElement {
    let pill = |w: f32| {
        Skeleton::new()
            .h(theme::ui(28.))
            .w(theme::ui(w))
            .rounded(px(theme::RADIUS_SELECTION))
    };
    gpui_kit::base::v_flex()
        .size_full()
        .bg(theme::glass_base(dark, glass))
        .debug_selector(|| "nav-skeleton".into())
        .pt(px(TITLEBAR_H))
        .px_3()
        .gap_2()
        .child(pill(170.))
        .child(pill(170.))
        .child(pill(170.))
        .child(
            Skeleton::new()
                .mt_2()
                .h(theme::ui(8.))
                .w(theme::ui(56.))
                .rounded(px(2.)),
        )
        .child(pill(140.))
        .child(pill(160.))
        .child(pill(120.))
        .child(pill(150.))
}

/// Issue 41: note-list bones — title + meta + excerpt lines at the real
/// 65px row pitch.
fn list_skeleton(dark: bool) -> impl IntoElement {
    let row = || {
        gpui_kit::base::v_flex()
            .h(theme::ui(NOTE_ROW_H))
            .w_full()
            .justify_center()
            .gap(px(3.))
            .px(px(5.))
            .child(
                gpui_kit::base::h_flex()
                    .gap_2()
                    .child(Skeleton::new().h(theme::ui(14.)).flex_1().rounded(px(4.)))
                    .child(
                        Skeleton::new()
                            .h(theme::ui(10.))
                            .w(theme::ui(12.))
                            .rounded(px(2.)),
                    ),
            )
            .child(
                Skeleton::new()
                    .h(theme::ui(11.))
                    .w(theme::ui(96.))
                    .rounded(px(3.)),
            )
            .child(
                Skeleton::new()
                    .h(theme::ui(11.))
                    .w(theme::ui(168.))
                    .rounded(px(3.)),
            )
    };
    let mut list = gpui_kit::base::v_flex()
        .size_full()
        .bg(theme::material(Material::List, dark))
        .debug_selector(|| "list-skeleton".into())
        .pt(px(10.));
    for _ in 0..8 {
        list = list.child(row());
    }
    list
}

/// Post-sync summary card: counts + optional content-failure warning +
/// "Start now" button that flips Phase::SyncDone → Shell.
fn render_sync_done(
    dark: bool,
    summary: &SyncSummary,
    t: &dyn Fn(i18n::Key) -> &'static str,
    cx: &mut gpui_kit::Context<AppShell>,
) -> impl IntoElement {
    let muted = theme::muted_foreground(dark);
    let row = |k: i18n::Key, n: usize| {
        gpui_kit::base::h_flex()
            .justify_between()
            .child(small_label(SharedString::from(t(k)), muted))
            .child(Label::new(n.to_string()).text_color(theme::foreground(dark)))
    };
    let warning = if summary.content_failures > 0 {
        Some(small_label(
            SharedString::from(format!(
                "{} {}",
                summary.content_failures,
                t(i18n::Key::SyncSummaryFailures)
            )),
            theme::accent(),
        ))
    } else {
        None
    };
    let start = Button::new("sync-start")
        .label(t(i18n::Key::SyncSummaryStart).to_owned())
        .primary()
        .w_full()
        .on_click(cx.listener(|this, _ev, _window, cx| {
            this.phase = Phase::Shell;
            // First sync done → the Settings surface exists now; the
            // launch timer (main.rs) may have fired before this point.
            this.check_for_update(true, cx);
            cx.notify();
        }));
    gpui_kit::base::v_flex()
        .flex_1()
        .h_full()
        .bg(theme::material(Material::Background, dark))
        .items_center()
        .justify_center()
        .child(
            gpui_kit::base::v_flex()
                .gap_3()
                .w(theme::ui(360.))
                .child(
                    Label::new(t(i18n::Key::SyncDone))
                        .text_size(theme::ui(22.))
                        .text_color(theme::foreground(dark)),
                )
                .child(row(i18n::Key::SyncSummaryNotebooks, summary.notebooks))
                .child(row(i18n::Key::SyncSummaryNotes, summary.notes))
                .child(row(i18n::Key::SyncSummaryContents, summary.contents))
                .child(row(i18n::Key::SyncSummaryTags, summary.tags))
                .children(warning)
                .child(start),
        )
        .into_element()
}
/// One clickable nav row; `id` doubles as the element id.
fn nav_row(
    shell: &gpui_kit::WeakEntity<AppShell>,
    dark: bool,
    node: &NavNode,
    kind: &str,
    // Issue 23 #3: AssetIcon carries the full Lucide catalog (Trash);
    // the component IconName subset lacks it.
    icon: Option<AssetIcon>,
    selected: bool,
    hovered: bool,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let fg = theme::foreground(dark);
    let sel_fg = theme::accent_foreground();
    // Issue 19: indent via padding so the pill spans the full row width and
    // the count sits flush right.
    // Issue 20: symmetric highlight margins — 8px both sides, plus 12px
    // per nesting level (user ruling Q2).
    let indent = px(8. + 12. * node.depth as f32);
    let shell = shell.clone();
    let shell_hover = shell.clone();
    let sel: NavSelection = match kind {
        "notebook" => NavSelection::Notebook(node.id.clone()),
        "tag" => NavSelection::Tag(node.id.clone()),
        "starred" => NavSelection::Starred,
        "trash" => NavSelection::Trash,
        "recent" => NavSelection::Recent,
        _ => NavSelection::Recent,
    };
    // Issue 41: one bg transition channel per row — selected accent, else
    // the kit's list-hover tint with its alpha doing the fade (see
    // note_list_row).
    let row_bg = motion::transition(
        (format!("nav-{}", node.id), "bg"),
        if selected {
            theme::accent()
        } else {
            cx.theme().list_hover.opacity(if hovered { 1. } else { 0. })
        },
        theme::motion(),
        window,
        cx,
    );
    let mut row = gpui_kit::base::h_flex()
        .id(node.id.clone())
        .w_full()
        .gap_2()
        .pl(indent)
        .pr_2()
        .h_8()
        .rounded(px(theme::RADIUS_SELECTION))
        .bg(row_bg)
        .on_click(move |_ev, _window, cx| {
            let _ = shell.update(cx, |this: &mut AppShell, cx| {
                this.select_nav(sel.clone(), cx)
            });
        })
        .on_hover({
            let shell = shell_hover;
            let id = node.id.clone();
            move |on: &bool, _window, cx| {
                let _ = shell.update(cx, |this, cx| {
                    let next = AppShell::hover_slot(&this.hover_nav, &id, *on);
                    if next != this.hover_nav {
                        this.hover_nav = next;
                        cx.notify();
                    }
                });
            }
        });
    if let Some(icon) = icon {
        row = row.child(Icon::new(icon).small().text_color(if selected {
            sel_fg
        } else {
            theme::muted_foreground(dark)
        }));
    }
    row.child(
        Label::new(node.title.clone())
            .text_size(theme::ui(14.))
            .text_color(if selected { sel_fg } else { fg }),
    )
    .child(gpui_kit::base::h_flex().flex_1())
    .child(
        small_label(
            node.count.to_string(),
            if selected {
                sel_fg
            } else {
                theme::muted_foreground(dark)
            },
        )
        .into_any_element(),
    )
}

impl AppShell {
    fn group_header(
        &self,
        dark: bool,
        label: &str,
        _open: bool,
        group: Group,
        cx: &mut gpui_kit::Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        let muted = theme::muted_foreground(dark);
        gpui_kit::base::h_flex()
            .id(label.to_string())
            .mt_3()
            .h_6()
            .gap_1()
            .on_click(cx.listener(move |this, _ev, _window, cx| {
                let dir = this.data_dir.clone();
                let mut p = crate::prefs::Prefs::load(&dir);
                // Issue 20: accordions are mutually exclusive — opening
                // one closes the other (both fields persist).
                match group {
                    Group::Notebooks => {
                        this.notebooks_open = !this.notebooks_open;
                        if this.notebooks_open {
                            this.tags_open = false;
                        }
                    }
                    Group::Tags => {
                        this.tags_open = !this.tags_open;
                        if this.tags_open {
                            this.notebooks_open = false;
                        }
                    }
                }
                p.nav.notebooks_open = this.notebooks_open;
                p.nav.tags_open = this.tags_open;
                p.save(&dir);
                cx.notify();
            }))
            .child(Icon::new(IconName::ChevronRight).xsmall().text_color(muted))
            .child(
                Label::new(label)
                    .text_size(theme::ui(11.))
                    .text_color(muted),
            )
    }

    /// Left nav: identity area + All/Starred/Trash + Notebooks/Tags groups.
    fn render_nav(
        &mut self,
        dark: bool,
        t: &dyn Fn(i18n::Key) -> &'static str,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> gpui_kit::Div {
        let (notebooks_open, tags_open) = (self.notebooks_open, self.tags_open);
        let shell = cx.weak_entity();
        let lang = self.lang;

        let all = NavNode {
            id: "all".into(),
            title: t(i18n::Key::NavRecent).into(),
            count: 0,
            depth: 0,
        };
        let mut all_count = 0i64;
        if let Some(store) = self.store() {
            // Badge mirrors the Recent LIST (UpdatedTime desc, capped) —
            // not the raw live-note total.
            all_count = store
                .list_notes_meta_recent(RECENT_LIMIT)
                .map(|n| n.len() as i64)
                .unwrap_or(0);
        }
        let all = NavNode {
            count: all_count,
            ..all
        };

        let mut starred_count = 0i64;
        if let Some(store) = self.store() {
            starred_count = store
                .list_notes_filtered(None, true)
                .map(|n| n.len() as i64)
                .unwrap_or(0);
        }
        let mut trash_count = 0i64;
        if let Some(store) = self.store() {
            trash_count = store.list_trash().map(|n| n.len() as i64).unwrap_or(0);
        }
        let starred = NavNode {
            id: "starred".into(),
            title: t(i18n::Key::NavStarred).into(),
            count: starred_count,
            depth: 0,
        };
        let trash = NavNode {
            id: "trash".into(),
            title: t(i18n::Key::NavTrash).into(),
            count: trash_count,
            depth: 0,
        };

        let all_row = nav_row(
            &shell,
            dark,
            &all,
            "fixed",
            Some(AssetIcon::BookOpen),
            self.nav == NavSelection::Recent,
            self.hover_nav.as_deref() == Some("all"),
            window,
            &mut *cx,
        );
        let starred_row = nav_row(
            &shell,
            dark,
            &starred,
            "starred",
            Some(AssetIcon::Star),
            self.nav == NavSelection::Starred,
            self.hover_nav.as_deref() == Some("starred"),
            window,
            &mut *cx,
        );
        let trash_row = nav_row(
            &shell,
            dark,
            &trash,
            "trash",
            Some(AssetIcon::Trash), // issue 23 #3: trash-can glyph
            self.nav == NavSelection::Trash,
            self.hover_nav.as_deref() == Some("trash"),
            window,
            &mut *cx,
        );

        // Glass lives ONLY here (user round 3): nav paints Material::Base
        // over the NSVisualEffectView. Root/list/reader paint opaque
        // materials so no blur shows through them. Round 5: the Base alpha
        // follows the user's transparency pref (off/weak/medium/strong).
        let glass = crate::prefs::Prefs::load(&self.data_dir).glass;
        let mut nav = gpui_kit::base::v_flex()
            .w_full()
            .h_full()
            .bg(theme::glass_base(dark, &glass))
            // Tests read this element's bounds to prove the pane layout
            // survives ⌘T full preview (no-op in release).
            .debug_selector(|| "nav-pane".into())
            .px_3()
            .gap_1()
            .child(drag_header(dark, window, lang, cx))
            // Issue 17 Q7: identity moved to the bottom trio (see the nav
            // footer below) — no duplicate under the header.
            .child(all_row)
            .child(starred_row);

        // Ticket 11: right-click menu on the Notebooks group header —
        // "New Notebook" at root level.
        nav = nav.child(
            self.group_header(
                dark,
                t(i18n::Key::NavNotebooks),
                notebooks_open,
                Group::Notebooks,
                cx,
            )
            .context_menu({
                let shell = shell.clone();
                move |menu, _window, _cx| {
                    let shell = shell.clone();
                    menu.item(
                        PopupMenuItem::new(i18n::t(lang, i18n::Key::NewNotebook)).on_click(
                            move |_ev, window, cx| {
                                let _ = shell.update(cx, |this, cx| {
                                    this.begin_new_notebook(String::new(), window, cx)
                                });
                            },
                        ),
                    )
                }
            }),
        );

        if notebooks_open {
            let notebook_nodes = self.notebook_nav_nodes().clone();
            // New/Rename go through the modal dialog now — no inline row.
            let n = notebook_nodes.len();
            let nav_sel = self.nav.clone();
            let shell_ul = shell.clone();
            let scroll = self.notebooks_scroll.clone();
            let hover_nav = self.hover_nav.clone();
            nav = nav.child(
                gpui_kit::div()
                    .id("notebooks-vlist")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .on_drag_move(cx.listener(
                        |this, ev: &gpui_kit::DragMoveEvent<NotebookDrag>, _window, cx| {
                            // on_drag_move fires for the WHOLE window during
                            // the drag (div.rs:354-356, 366-383 — capture
                            // phase, no hitbox-contains gate), so gate on the
                            // pointer actually being inside the list here.
                            // Outside (tags/trash/footer rows): no target —
                            // the tree must not accept drops from beyond its
                            // bounds, and the stale indicator must clear.
                            let b = &ev.bounds;
                            let inside = ev.event.position.y >= b.origin.y
                                && ev.event.position.y < b.origin.y + b.size.height
                                && ev.event.position.x >= b.origin.x
                                && ev.event.position.x < b.origin.x + b.size.width;
                            if !inside {
                                if this.notebook_drag_target.take().is_some() {
                                    cx.notify();
                                }
                                return;
                            }
                            // Pointer y in list CONTENT space: viewport y
                            // plus scroll_top (the helper returns
                            // scroll_top, positive when scrolled down).
                            // The vlist is taller than the rows when the
                            // tree is short — clamp to the last row's
                            // bottom edge so trailing empty space means
                            // "after the last notebook" (zTree's empty-area
                            // tolerance, -.2/1.2 percent, ztree.all-3.5.js
                            // 2902/2906).
                            // Rows are `h_8()` = rems(2.0), so their pixel
                            // height tracks the window's rem size, not a
                            // constant. The uniform list records the
                            // measured height in its scroll handle
                            // (contents = item_h * count, uniform_list.rs
                            // 359-377) — use that, else ix = y/32 drifts
                            // by a fraction of a row per row and lands
                            // rows early near the bottom.
                            let nodes_n = this.notebook_nav_nodes().len();
                            let n = nodes_n as f32;
                            let row_h = notebooks_row_height(this, nodes_n);
                            let rows_h = n * row_h;
                            let y: f32 = (ev.event.position.y - b.origin.y).into();
                            let scrolled = notebooks_scroll_offset(this);
                            let content_y = (y + scrolled).clamp(0., rows_h - 0.01);
                            this.notebook_drag_target =
                                this.notebook_drop_at(&ev.drag(cx).id, content_y, row_h);
                            cx.notify();
                        },
                    ))
                    .on_drop::<NotebookDrag>(cx.listener(
                        |this, drag: &NotebookDrag, _window, cx| {
                            if let Some(target) = this.notebook_drag_target.clone() {
                                this.drop_notebook(drag, target, cx);
                            }
                        },
                    ))
                    .child(
                        gpui_kit::uniform_list("notebooks-ul", n, move |range, window, cx| {
                            range
                                .map(|ix| {
                                    let Some(node) = notebook_nodes.get(ix) else {
                                        return gpui_kit::div().into_any_element();
                                    };
                                    let is_sel = nav_sel == NavSelection::Notebook(node.id.clone());
                                    nav_row(
                                        &shell_ul,
                                        dark,
                                        node,
                                        "notebook",
                                        Some(AssetIcon::FolderClosed),
                                        is_sel,
                                        hover_nav.as_deref() == Some(node.id.as_str()),
                                        window,
                                        cx,
                                    )
                                    .on_drag(
                                        NotebookDrag {
                                            id: node.id.clone(),
                                            title: node.title.clone(),
                                        },
                                        |drag, _pos, _window, cx| {
                                            cx.new(|_| NotebookDragGhost(drag.title.clone().into()))
                                        },
                                    )
                                    .context_menu({
                                        let shell = shell_ul.clone();
                                        let id2 = node.id.clone();
                                        move |menu, _window, _cx| {
                                            let shell_new = shell.clone();
                                            let shell_ren = shell.clone();
                                            let shell_mv = shell.clone();
                                            let shell_del = shell.clone();
                                            let id_new = id2.clone();
                                            let id_ren = leanote_core::Id(id2.clone());
                                            let id_mv = leanote_core::Id(id2.clone());
                                            let id_del = leanote_core::Id(id2.clone());
                                            menu.item(
                                                PopupMenuItem::new(i18n::t(
                                                    lang,
                                                    i18n::Key::NewNotebook,
                                                ))
                                                .on_click(move |_ev, window, cx| {
                                                    let _ = shell_new.update(cx, |this, cx| {
                                                        this.begin_new_notebook(
                                                            id_new.clone(),
                                                            window,
                                                            cx,
                                                        )
                                                    });
                                                }),
                                            )
                                            .item(
                                                PopupMenuItem::new(i18n::t(
                                                    lang,
                                                    i18n::Key::RenameNotebook,
                                                ))
                                                .on_click(move |_ev, window, cx| {
                                                    let _ = shell_ren.update(cx, |this, cx| {
                                                        this.begin_rename_notebook(
                                                            id_ren.clone(),
                                                            window,
                                                            cx,
                                                        )
                                                    });
                                                }),
                                            )
                                            .item(
                                                PopupMenuItem::new(i18n::t(
                                                    lang,
                                                    i18n::Key::MoveNotebookTo,
                                                ))
                                                .on_click(move |_ev, _window, cx| {
                                                    let _ = shell_mv.update(cx, |this, cx| {
                                                        this.begin_move_notebook(id_mv.clone(), cx)
                                                    });
                                                }),
                                            )
                                            .item(
                                                PopupMenuItem::new(i18n::t(
                                                    lang,
                                                    i18n::Key::DeleteNotebook,
                                                ))
                                                .on_click(move |_ev, window, cx| {
                                                    let _ = shell_del.update(cx, |this, cx| {
                                                        this.delete_notebook_nav(
                                                            id_del.clone(),
                                                            window,
                                                            cx,
                                                        )
                                                    });
                                                }),
                                            )
                                        }
                                    })
                                    .into_any_element()
                                })
                                .collect()
                        })
                        .h_full()
                        .w_full()
                        .track_scroll(&scroll),
                    )
                    .when_some(self.notebook_drag_target.as_ref(), |this, target| {
                        // Overlay is a sibling of the scrolling list, so
                        // it lives in VIEWPORT space: content y minus
                        // scroll_top. The `inner` band highlights the
                        // hovered row instead of drawing the line.
                        let y = target.indicator_y - notebooks_scroll_offset(self);
                        if target.inner {
                            this.child(
                                gpui_kit::div()
                                    .absolute()
                                    .top(px(y))
                                    .left_0()
                                    .right_0()
                                    .h(px(notebooks_row_height(
                                        self,
                                        self.cached_notebook_nodes.as_ref().map_or(0, Vec::len),
                                    )))
                                    .bg(theme::accent().opacity(0.15)),
                            )
                        } else {
                            // 2px line CENTERED on the boundary pixel so it
                            // visually spans "between" the two rows.
                            this.child(
                                gpui_kit::div()
                                    .absolute()
                                    .top(px(y - 1.))
                                    .left_0()
                                    .right_0()
                                    .h(theme::ui(2.))
                                    .bg(theme::accent()),
                            )
                        }
                    })
                    .child(
                        gpui_kit::div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .bottom_0()
                            .w(theme::ui(12.))
                            .child(
                                Scrollbar::vertical(&scroll)
                                    .viewport_from_layout()
                                    .max_fps(60),
                            ),
                    ),
            );
        }

        nav = nav.child(self.group_header(dark, t(i18n::Key::NavTags), tags_open, Group::Tags, cx));

        if tags_open {
            let tag_nodes = self.tag_nav_nodes().clone();
            let edit_row = self.nav_edit_row(dark, t, "tag", window, cx);
            let edit_row = std::rc::Rc::new(std::cell::RefCell::new(edit_row));
            let nav_sel = self.nav.clone();
            let shell_ul = shell.clone();
            let n = tag_nodes.len() + usize::from(edit_row.borrow().is_some());
            let scroll = self.tags_scroll.clone();
            let hover_nav = self.hover_nav.clone();
            nav = nav.child(
                gpui_kit::div()
                    .id("tags-vlist")
                    .relative()
                    // Issue 20: the open group owns the leftover height
                    // (exclusive accordion → only one of the two renders).
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        gpui_kit::uniform_list("tags-ul", n, move |range, window, cx| {
                            range
                                .map(|ix| {
                                    let Some(node) = tag_nodes.get(ix) else {
                                        return edit_row
                                            .borrow_mut()
                                            .take()
                                            .unwrap_or_else(|| gpui_kit::div().into_any_element());
                                    };
                                    let is_sel = nav_sel == NavSelection::Tag(node.id.clone());
                                    nav_row(
                                        &shell_ul,
                                        dark,
                                        node,
                                        "tag",
                                        None,
                                        is_sel,
                                        hover_nav.as_deref() == Some(node.id.as_str()),
                                        window,
                                        cx,
                                    )
                                    .context_menu({
                                        let shell = shell_ul.clone();
                                        let tag = node.id.clone();
                                        move |menu, _window, _cx| {
                                            let shell_ren = shell.clone();
                                            let shell_del = shell.clone();
                                            let tag_ren = tag.clone();
                                            let tag_del = tag.clone();
                                            menu.item(
                                                PopupMenuItem::new(i18n::t(
                                                    lang,
                                                    i18n::Key::RenameTag,
                                                ))
                                                .on_click(move |_ev, window, cx| {
                                                    let _ = shell_ren.update(cx, |this, cx| {
                                                        this.begin_rename_tag(
                                                            tag_ren.clone(),
                                                            window,
                                                            cx,
                                                        )
                                                    });
                                                }),
                                            )
                                            .item(
                                                PopupMenuItem::new(i18n::t(
                                                    lang,
                                                    i18n::Key::DeleteTag,
                                                ))
                                                .on_click(move |_ev, _window, cx| {
                                                    let _ = shell_del.update(cx, |this, cx| {
                                                        this.delete_tag_nav(tag_del.clone(), cx)
                                                    });
                                                }),
                                            )
                                        }
                                    })
                                    .into_any_element()
                                })
                                .collect()
                        })
                        .h_full()
                        .w_full()
                        .track_scroll(&scroll),
                    )
                    .child(
                        gpui_kit::div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .bottom_0()
                            .w(theme::ui(12.))
                            .child(
                                Scrollbar::vertical(&scroll)
                                    .viewport_from_layout()
                                    .max_fps(60),
                            ),
                    ),
            );
        }

        // Issue 19: trash lives after the tags group, before the footer.
        // Issue 24: spacer only when BOTH groups are collapsed — the open
        // group's vlist owns the leftover height (flex_1), and a permanent
        // spacer split it half/half, pinning trash+footer mid-pane.
        if !notebooks_open && !tags_open {
            nav = nav.child(gpui_kit::div().id("nav-spacer").flex_1().min_h_0());
        }
        nav = nav.child(trash_row);

        // "Move to…" picker replaces the notebook list while choosing
        if let Some(NavEdit::MoveNotebook { id }) = &self.nav_edit {
            let moved = id.clone();
            let mut picker = gpui_kit::base::v_flex().gap_1();
            for (pid, ptitle, pdepth) in self.notebook_move_targets(&moved) {
                let shell2 = shell.clone();
                let pid2 = pid.clone();
                let moved2 = moved.clone();
                picker = picker.child(
                    gpui_kit::base::h_flex()
                        .id(format!("mv-{pid}"))
                        .h_8()
                        .px_3()
                        .ml(px(12. * pdepth as f32))
                        .rounded(px(theme::RADIUS_SELECTION))
                        .on_click(move |_, _, cx| {
                            let _ = shell2.update(cx, |this, cx| {
                                this.move_notebook_to(moved2.clone(), pid2.clone(), cx)
                            });
                        })
                        .child(
                            Label::new(format!("{}{}", "　".repeat(pdepth), ptitle))
                                .text_size(theme::ui(14.)),
                        ),
                );
            }
            // cancel
            let shell3 = shell.clone();
            picker = picker.child(
                Button::new("mv-cancel")
                    .label(t(i18n::Key::Cancel).to_string())
                    .on_click(move |_, _, cx| {
                        let _ = shell3.update(cx, |this, cx| {
                            this.nav_edit = None;
                            cx.notify();
                        });
                    }),
            );
            nav = nav.child(picker);
        }

        // Issue 17 Q7: bottom trio — sync status, settings, account.
        let acct = self.store().and_then(|s| s.active_account().ok().flatten());
        let mut footer = gpui_kit::base::h_flex().gap_1().pt_1().pb_2();
        if let Some(acct) = acct {
            // Sync: icon carries the last outcome; click = sync now.
            // Four states, Err > Pending > Ok > None (label shares the order).
            // While `syncing`, Button::loading spins RefreshCw (the kit
            // Spinner) and blocks double-clicking a running sync.
            let icon = match (&self.sync_status, self.pending_sync) {
                (Some(Err(_)), _) => AssetIcon::TriangleAlert,
                (_, true) => AssetIcon::RefreshCw,
                (Some(Ok(_)), _) => AssetIcon::CircleCheck,
                (None, _) => AssetIcon::Cloud,
            };
            let title = self.sync_status_label();
            let menu_lang = self.lang;
            footer = footer.child(
                Button::new("nav-sync")
                    .icon(icon)
                    .loading(self.syncing)
                    .loading_icon(Icon::new(AssetIcon::RefreshCw))
                    .ghost()
                    .tooltip(title)
                    .on_click(cx.listener(|this, _ev, _window, cx| this.sync_now(cx)))
                    // 右键：强制从服务端全量同步（增量推送 → 全量重拉）
                    .context_menu({
                        let shell = shell.clone();
                        move |menu, _window, _cx| {
                            let shell = shell.clone();
                            menu.item(
                                PopupMenuItem::new(i18n::t(menu_lang, i18n::Key::SyncForceServer))
                                    .on_click({
                                        let shell = shell.clone();
                                        move |_ev, _window, cx| {
                                            let _ = shell
                                                .update(cx, |this, cx| this.force_sync_now(cx));
                                        }
                                    }),
                            )
                        }
                    }),
            );
            // Account: username + menu (logout → confirm).
            let name: SharedString = if acct.username.is_empty() {
                acct.email.clone().into()
            } else {
                acct.username.clone().into()
            };
            let lang = self.lang;
            let menu_name = name.clone();
            footer = footer.child(
                gpui_kit::base::h_flex()
                    .flex_1()
                    .justify_end()
                    .gap_1()
                    .when(acct.host.starts_with("http"), |el| {
                        el.child(
                            Button::new("nav-user")
                                .icon(AssetIcon::CircleUser)
                                .label(menu_name)
                                .ghost()
                                .context_menu({
                                    let shell = shell.clone();
                                    move |menu, _window, _cx| {
                                        let shell = shell.clone();
                                        menu.item(
                                            PopupMenuItem::new(i18n::t(lang, i18n::Key::Logout))
                                                .on_click({
                                                    let shell = shell.clone();
                                                    move |_ev, window, cx| {
                                                        let _ = shell.update(cx, |this, cx| {
                                                            this.logout_confirm_dialog(window, cx)
                                                        });
                                                    }
                                                }),
                                        )
                                    }
                                }),
                        )
                    }),
            );
        }
        // Settings: centered dialog (issue 17 Q7). ADR-0016: an accent dot
        // while a newer release waits for the user.
        footer = footer.child(
            gpui_kit::div()
                .relative()
                .child(
                    Button::new("nav-settings")
                        .icon(AssetIcon::Cog)
                        .ghost()
                        .tooltip(i18n::t(lang, i18n::Key::TooltipSettings))
                        .on_click(cx.listener(|this, _ev, window, cx| this.open_settings(window, cx))),
                )
                .when(self.update.is_pending(), |el| {
                    el.child(
                        gpui_kit::div()
                            .debug_selector(|| "nav-update-badge".into())
                            .absolute()
                            .top(px(3.))
                            .right(px(3.))
                            .size(px(6.))
                            .rounded_full()
                            .bg(theme::accent()),
                    )
                }),
        );
        nav = nav.child(footer);

        nav
    }

    /// Issue 17 Q7: three-button segmented control (label trio + active index).
    /// `on_pick` receives the picked index; the dialog rebuild re-reads prefs,
    /// so the highlight stays in sync.
    fn segmented<const N: usize>(
        id: &'static str,
        labels: [SharedString; N],
        active: usize,
        on_pick: impl Fn(usize, &mut Window, &mut gpui_kit::App) + 'static,
    ) -> AnyElement {
        let on_pick = std::rc::Rc::new(on_pick);
        let mut row = gpui_kit::base::h_flex().gap_1();
        for (ix, label) in labels.into_iter().enumerate() {
            let on_pick = on_pick.clone();
            row = row.child(
                Button::new(SharedString::from(format!("{id}-{ix}")))
                    .label(label)
                    .when(ix == active, |b| b.primary())
                    .when(ix != active, |b| b.ghost())
                    .xsmall()
                    .on_click(move |_, window, cx| on_pick(ix, window, cx)),
            );
        }
        row.into_any_element()
    }

    /// Issue 17 Q7 / UI round 10: settings dialog — left section nav
    /// (外观/编辑器/搜索/数据/关于) + right rows. The build closure reruns
    /// every frame (root.rs re-invokes the stored builder), so
    /// `shell.read(cx)` per call keeps language live without reopening
    /// the dialog.
    fn open_settings(&mut self, window: &mut Window, cx: &mut gpui_kit::Context<Self>) {
        let shell = cx.entity();
        // ADR-0014: theme picker entity must exist BEFORE the dialog
        // closure borrows cx — entity creation can't happen inside it.
        // Adaptive list: Follow lists only pairs (both modes); Light/Dark
        // add that mode's single-mode themes.
        let p0 = crate::prefs::Prefs::load(&self.data_dir);
        let mode = match p0.appearance {
            crate::prefs::AppearancePref::Follow => None,
            crate::prefs::AppearancePref::Light => Some(false),
            crate::prefs::AppearancePref::Dark => Some(true),
        };
        let items: Vec<SharedString> = theme::choices_for(mode)
            .iter()
            .map(|c| SharedString::from(*c))
            .collect();
        let sel = items.iter().position(|c| *c == p0.ui_theme).unwrap_or(0);
        let theme_state = cx.new(|cx| {
            ComboboxState::<SearchableVec<SharedString>>::new(
                SearchableVec::new(items.clone()),
                vec![IndexPath::default().row(sel)],
                window,
                cx,
            )
            .searchable(false)
        });
        // The Confirm payload IS the choice name — apply it verbatim.
        // DO NOT map it through the items captured at dialog-open time:
        // the appearance row above rebuilds the picker's list in-session
        // (Follow → Dark adds Matrix, Kibble, Catppuccin…), and a pick
        // from the rebuilt list silently no-opped against the stale
        // capture — single-mode themes never applied (paired labels
        // exist in every filtered list, which is why only singles broke).
        cx.subscribe(
            &theme_state,
            move |this: &mut AppShell,
                  _: gpui_kit::Entity<ComboboxState<SearchableVec<SharedString>>>,
                  ev: &ComboboxEvent<SearchableVec<SharedString>>,
                  cx| {
                if let ComboboxEvent::Confirm(vals) = ev {
                    if let Some(name) = vals.first() {
                        this.set_ui_theme(&name.to_string(), cx);
                    }
                }
            },
        )
        .detach();
        // Which section is selected, stable across the closure's frames.
        let section = std::rc::Rc::new(std::cell::Cell::new(
            self.settings_section.take().unwrap_or(0),
        ));
        // ADR-0015: embedding inputs (prefilled from prefs); input changes
        // write prefs through immediately, like every other settings row.
        let emb = p0.search.embedding.clone().unwrap_or_default();
        let embed_inputs = EmbedInputs {
            base: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("https://api.openai.com/v1")
                    .default_value(emb.base_url.as_str())
            }),
            key: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .default_value(emb.api_key.as_str())
            }),
            model: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("text-embedding-3-small")
                    .default_value(emb.model.as_str())
            }),
            dim: cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(emb.dim.map(|d| d.to_string()).unwrap_or_default())
            }),
        };
        for input in [
            &embed_inputs.base,
            &embed_inputs.key,
            &embed_inputs.model,
            &embed_inputs.dim,
        ] {
            let inputs = embed_inputs.clone();
            cx.subscribe(input, move |this, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.save_embedding_inputs(&inputs, cx);
                }
            })
            .detach();
        }
        window.open_dialog(cx, move |dialog, _window, cx| {
            let shell_c = shell.clone();
            let t = |k: i18n::Key| i18n::t(shell.read(cx).lang, k);
            let prefs = crate::prefs::Prefs::load(&shell.read(cx).data_dir);
            let acct = shell
                .read(cx)
                .store()
                .and_then(|s| s.active_account().ok().flatten());
            let dark = shell.read(cx).dark(cx);
            let muted = theme::muted_foreground(dark);

            // Row builder.
            let row = |label: gpui_kit::SharedString, control: gpui_kit::AnyElement| {
                gpui_kit::base::h_flex()
                    .justify_between()
                    .gap_3()
                    .py_1()
                    .child(Label::new(label).text_size(theme::ui(13.)))
                    .child(control)
            };

            // Right column for the active section.
            let mut right = gpui_kit::base::v_flex().gap_2().px_1().py_1().w_full();
            match section.get() {
                // ── 外观 / Appearance ──────────────────────────────
                0 => {
                    right = right
                        .child(row(
                            t(i18n::Key::Appearance).into(),
                            Self::segmented(
                                "set-appearance",
                                [
                                    t(i18n::Key::AppearanceFollow).into(),
                                    t(i18n::Key::AppearanceLight).into(),
                                    t(i18n::Key::AppearanceDark).into(),
                                ],
                                match prefs.appearance {
                                    crate::prefs::AppearancePref::Follow => 0,
                                    crate::prefs::AppearancePref::Light => 1,
                                    crate::prefs::AppearancePref::Dark => 2,
                                },
                                {
                                    let shell = shell_c.clone();
                                    let theme_state = theme_state.clone();
                                    move |ix, window, cx| {
                                        shell.update(cx, |this, cx| {
                                            this.set_appearance(ix, cx);
                                        });
                                        // Adaptive list: re-filter the theme
                                        // picker for the new appearance and
                                        // re-point the selection (an
                                        // unsupported pick was reset to the
                                        // default by set_appearance).
                                        let p = crate::prefs::Prefs::load(&shell.read(cx).data_dir);
                                        let mode = match p.appearance {
                                            crate::prefs::AppearancePref::Follow => None,
                                            crate::prefs::AppearancePref::Light => Some(false),
                                            crate::prefs::AppearancePref::Dark => Some(true),
                                        };
                                        let items: Vec<SharedString> = theme::choices_for(mode)
                                            .iter()
                                            .map(|c| SharedString::from(*c))
                                            .collect();
                                        let sel = items
                                            .iter()
                                            .position(|c| *c == p.ui_theme)
                                            .unwrap_or(0);
                                        theme_state.update(cx, |state, cx| {
                                            state.set_items(SearchableVec::new(items), window, cx);
                                            state.set_selected_indices(
                                                vec![IndexPath::default().row(sel)],
                                                window,
                                                cx,
                                            );
                                        });
                                    }
                                },
                            ),
                        ))
                        // ADR-0014 (Navop): ONE theme choice — pairs list
                        // as their stem and auto-match the appearance
                        // mode (light ↔ "X Light", dark ↔ "X Dark").
                        .child(row(
                            t(i18n::Key::UiTheme).into(),
                            // kit's Combobox renders `.size_full()` on its
                            // root; a fixed-width wrapper keeps the trigger
                            // right-aligned like every other row control
                            // instead of stretching across the row.
                            gpui_kit::div()
                                .w(theme::ui(128.))
                                .child(
                                    Combobox::new(&theme_state)
                                        .with_size(gpui_kit::component::Size::Small)
                                        .menu_width(gpui_kit::px(180.)),
                                )
                                .into_any_element(),
                        ))
                        .child(row(t(i18n::Key::AccentColor).into(), {
                            let mut swatches = gpui_kit::base::h_flex().gap_1();
                            // ADR-0014: the rainbow circle = follow the
                            // theme's own accent (the default). The flat
                            // swatches after it are manual overrides.
                            let follow_selected = prefs.accent.is_empty();
                            let shell_f = shell_c.clone();
                            let follow = gpui_kit::div()
                                .id("accent-follow")
                                .relative()
                                .size(px(18.))
                                .rounded_full()
                                .overflow_hidden()
                                .child(Self::rainbow_wheel().absolute().size_full())
                                .when(follow_selected, |el| {
                                    // macOS accent-pick style: a white
                                    // check glyph over the circle; a ring
                                    // reads as hover, not as the pick.
                                    el.child(
                                        gpui_kit::div()
                                            .absolute()
                                            .size_full()
                                            .flex()
                                            .justify_center()
                                            .items_center()
                                            .child(
                                                Icon::new(AssetIcon::Check)
                                                    .size(px(14.))
                                                    .text_color(gpui_kit::white()),
                                            ),
                                    )
                                });
                            let follow = follow.on_click(move |_, _window, cx| {
                                let _ = shell_f.update(cx, |this, cx| {
                                    this.set_accent("", cx);
                                });
                            });
                            swatches = swatches.child(follow);
                            for (id, hex) in theme::ACCENTS {
                                let shell = shell_c.clone();
                                let id = *id;
                                let selected = prefs.accent == id;
                                let mut sw = gpui_kit::div()
                                    .id(SharedString::from(format!("accent-{id}")))
                                    .size(px(18.))
                                    .rounded_full()
                                    .bg(gpui_kit::rgb(*hex))
                                    .when(selected, |el| {
                                        el.child(
                                            Icon::new(AssetIcon::Check)
                                                .size(px(18.))
                                                .text_color(theme::accent_foreground()),
                                        )
                                    });
                                sw = sw.on_click(move |_, _window, cx| {
                                    let _ = shell.update(cx, |this, cx| {
                                        this.set_accent(id, cx);
                                    });
                                });
                                swatches = swatches.child(sw);
                            }
                            swatches.into_any_element()
                        }))
                        // Round 5: nav transparency strength, 4 flat steps.
                        .child(row(
                            t(i18n::Key::GlassEffect).into(),
                            Self::segmented(
                                "set-glass",
                                [
                                    t(i18n::Key::GlassOff).into(),
                                    t(i18n::Key::GlassWeak).into(),
                                    t(i18n::Key::GlassMedium).into(),
                                    t(i18n::Key::GlassStrong).into(),
                                ],
                                match prefs.glass.as_str() {
                                    "off" => 0,
                                    "weak" => 1,
                                    "strong" => 3,
                                    _ => 2,
                                },
                                {
                                    let shell = shell_c.clone();
                                    move |ix, _window, cx| {
                                        let id = ["off", "weak", "medium", "strong"][ix];
                                        shell.update(cx, |this, cx| this.set_glass(id, cx));
                                    }
                                },
                            ),
                        ))
                        // Interface zoom (issue 23 #5 / UI round 10: 3 steps).
                        .child(row(t(i18n::Key::InterfaceZoom).into(), {
                            let mut zooms = gpui_kit::base::h_flex().gap_1();
                            for factor in [1.0f32, 1.1, 1.2] {
                                let shell = shell_c.clone();
                                let label = format!("{}%", (factor * 100.).round() as u32);
                                let active = (prefs.zoom - factor).abs() < 0.01;
                                zooms = zooms.child(
                                    Button::new(SharedString::from(format!("set-zoom-{factor}")))
                                        .label(label)
                                        .when(active, |b| b.primary())
                                        .when(!active, |b| b.ghost())
                                        .xsmall()
                                        .on_click(move |_, window, cx| {
                                            let _ = shell.update(cx, |this, cx| {
                                                this.set_zoom(factor, window, cx)
                                            });
                                        }),
                                );
                            }
                            zooms.into_any_element()
                        }))
                        // UI font (UI round 10 #6): default / LXGW WenKai.
                        .child(row(
                            t(i18n::Key::UIFont).into(),
                            Self::segmented(
                                "set-font",
                                [
                                    t(i18n::Key::FontDefault).into(),
                                    t(i18n::Key::FontWenKai).into(),
                                ],
                                if prefs.font == "wenkai-mono" { 1 } else { 0 },
                                {
                                    let shell = shell_c.clone();
                                    move |ix, _window, cx| {
                                        shell.update(cx, |this, cx| {
                                            this.set_font_setting(
                                                if ix == 1 { "wenkai-mono" } else { "" },
                                                cx,
                                            );
                                        });
                                    }
                                },
                            ),
                        ))
                        // Font hint shows only while it still matters:
                        // downloading (state 0) or failed (state 2).
                        // Registration is in-process and live — state 1
                        // has nothing left to hint.
                        .when(
                            {
                                let st = crate::fonts::INSTALL_STATE
                                    .load(std::sync::atomic::Ordering::Relaxed);
                                st == 2 || (st == 0 && prefs.font == "wenkai-mono")
                            },
                            |el| {
                                el.child(small_label(
                                    if crate::fonts::INSTALL_STATE
                                        .load(std::sync::atomic::Ordering::Relaxed)
                                        == 2
                                    {
                                        t(i18n::Key::FontInstallFailed)
                                    } else {
                                        t(i18n::Key::FontDownloading)
                                    },
                                    muted,
                                ))
                            },
                        )
                        // Language
                        .child(row(
                            t(i18n::Key::LanguageSetting).into(),
                            Self::segmented(
                                "set-lang",
                                [
                                    t(i18n::Key::AppearanceFollow).into(),
                                    "中文".into(),
                                    "English".into(),
                                ],
                                match prefs.lang {
                                    crate::prefs::LangPref::Follow => 0,
                                    crate::prefs::LangPref::Zh => 1,
                                    crate::prefs::LangPref::En => 2,
                                },
                                {
                                    let shell = shell_c.clone();
                                    move |ix, _window, cx| {
                                        shell.update(cx, |this, cx| {
                                            this.set_lang(ix, cx);
                                        });
                                    }
                                },
                            ),
                        ))
                }
                // ── 编辑器 / Editor ────────────────────────────────
                1 => {
                    right = right
                        // Vim toggle (issue 23 #9)
                        .child(row(
                            t(i18n::Key::VimMode).into(),
                            Switch::new("set-vim")
                                .checked(prefs.vim_default)
                                .on_click({
                                    let shell = shell_c.clone();
                                    move |checked, _window, cx| {
                                        let _ = shell.update(cx, |this, cx| {
                                            this.set_vim_setting(*checked, cx)
                                        });
                                    }
                                })
                                .into_any_element(),
                        ))
                        // Editor font size (UI round 12): regular/medium/large;
                        // the appearance zoom scales this on top.
                        .child(row(
                            t(i18n::Key::EditorFontSize).into(),
                            Self::segmented(
                                "set-editor-size",
                                [
                                    t(i18n::Key::FontSizeRegular).into(),
                                    t(i18n::Key::FontSizeMedium).into(),
                                    t(i18n::Key::FontSizeLarge).into(),
                                ],
                                match prefs.editor_font_size.as_str() {
                                    "" => 0,
                                    "medium" => 1,
                                    _ => 2,
                                },
                                {
                                    let shell = shell_c.clone();
                                    move |ix, _window, cx| {
                                        shell.update(cx, |this, cx| {
                                            this.set_editor_font_size(ix, cx);
                                        });
                                    }
                                },
                            ),
                        ))
                }
                // ── 搜索 / Search (ADR-0015) ───────────────────────
                2 => {
                    let sh = shell.read(cx);
                    let cfg_now = prefs.search.embedding.clone();
                    let stats = sh.store().map(|s| s.index_stats());
                    let stale = cfg_now.as_ref().map_or(false, |c| {
                        sh.store().map_or(false, |s| s.embedding_index_stale(c))
                    });
                    // Label + "?" hint icon (hover tooltip carries the long
                    // business copy; the row label stays short).
                    let field =
                        |id: &'static str,
                         label: i18n::Key,
                         tip: i18n::Key,
                         state: &gpui_kit::Entity<InputState>| {
                            gpui_kit::base::h_flex()
                                .justify_between()
                                .gap_3()
                                .py_1()
                                .child(
                                    gpui_kit::base::h_flex()
                                        .gap_1()
                                        .child(Label::new(t(label)).text_size(theme::ui(13.)))
                                        .child(
                                            Button::new(id)
                                                .icon(AssetIcon::CircleQuestionMark)
                                                .ghost()
                                                .small()
                                                .tooltip(t(tip)),
                                        ),
                                )
                                .child(
                                    gpui_kit::div()
                                        .w(theme::ui(220.))
                                        .child(Input::new(state).appearance(true).bordered(true)),
                                )
                        };
                    right = right
                        .child(field(
                            "set-embed-tip-base",
                            i18n::Key::EmbedBaseUrl,
                            i18n::Key::EmbedBaseUrlTip,
                            &embed_inputs.base,
                        ))
                        .child(field(
                            "set-embed-tip-key",
                            i18n::Key::EmbedApiKey,
                            i18n::Key::EmbedApiKeyTip,
                            &embed_inputs.key,
                        ))
                        .child(field(
                            "set-embed-tip-model",
                            i18n::Key::EmbedModel,
                            i18n::Key::EmbedModelTip,
                            &embed_inputs.model,
                        ))
                        .child(field(
                            "set-embed-tip-dim",
                            i18n::Key::EmbedDim,
                            i18n::Key::EmbedDimTip,
                            &embed_inputs.dim,
                        ))
                        .child(
                            gpui_kit::base::h_flex()
                                .gap_2()
                                .child(
                                    Button::new("set-embed-test")
                                        .label(t(i18n::Key::TestConnection).to_owned())
                                        .outline()
                                        .disabled(sh.embed_testing || cfg_now.is_none())
                                        .when(sh.embed_testing, |b| b.loading(true))
                                        .on_click({
                                            let shell = shell_c.clone();
                                            move |_ev, _window, cx| {
                                                let _ = shell.update(cx, |this, cx| {
                                                    if let Some(cfg) = this.embedding_cfg() {
                                                        this.test_embedding_connection(cfg, cx);
                                                    }
                                                });
                                            }
                                        }),
                                )
                                .when_some(
                                    shell.read(cx).embed_test.clone(),
                                    |el, res| match res {
                                        Ok(dim) => el.child(small_label(
                                            format!("{} · {}", t(i18n::Key::ConnOk), dim),
                                            muted,
                                        )),
                                        Err(e) => el.child(small_label(
                                            e.clone(),
                                            gpui_kit::hsla(0. / 360., 0.78, 0.46, 1.),
                                        )),
                                    },
                                ),
                        )
                        // 索引状态：已索引 n/m · 模型名 (+ stale warning).
                        .child(small_label(
                            format!(
                                "{}: {} · {}",
                                t(i18n::Key::IndexedLabel),
                                stats.map_or("-".into(), |(i, n, _)| {
                                    if n == 0 {
                                        "-".to_string()
                                    } else {
                                        format!("{i}/{n}")
                                    }
                                }),
                                cfg_now.as_ref().map(|c| c.model.as_str()).unwrap_or("-")
                            ),
                            muted,
                        ))
                        .when(stale, |el| {
                            el.child(small_label(
                                t(i18n::Key::IndexStale),
                                gpui_kit::hsla(35. / 360., 0.9, 0.45, 1.),
                            ))
                        })
                        .child(
                            Button::new("set-embed-rebuild")
                                .label(if shell.read(cx).reindex_progress.is_some() {
                                    let (d, tt) = shell.read(cx).reindex_progress.unwrap_or((0, 0));
                                    format!("{} {d}/{tt}", t(i18n::Key::RebuildingIndex))
                                } else {
                                    t(i18n::Key::RebuildIndex).to_owned()
                                })
                                .outline()
                                .tooltip(t(i18n::Key::EmbedRebuildTip))
                                .disabled(sh.index_busy || cfg_now.is_none())
                                .on_click({
                                    let shell = shell_c.clone();
                                    move |_ev, _window, cx| {
                                        let _ = shell.update(cx, |this, cx| {
                                            this.rebuild_embedding_index(cx);
                                        });
                                    }
                                }),
                        )
                        .child(small_label(t(i18n::Key::SearchPrivacyNote), muted))
                        .when(cfg_now.is_none(), |el| {
                            el.child(small_label(t(i18n::Key::SearchFtsHint), muted))
                        });
                }
                // ── 数据 / Data ────────────────────────────────────
                3 => {
                    right = right
                        .child(small_label(
                            format!(
                                "{}: {}",
                                t(i18n::Key::AccountInfo),
                                acct.as_ref().map(|a| a.email.as_str()).unwrap_or("-")
                            ),
                            muted,
                        ))
                        .child(small_label(
                            format!(
                                "{}: {}",
                                t(i18n::Key::ServerLabel),
                                acct.as_ref().map(|a| a.host.as_str()).unwrap_or("-")
                            ),
                            muted,
                        ))
                        .child(
                            Button::new("set-export")
                                .label(t(i18n::Key::ExportBackupButton).to_owned())
                                .outline()
                                .on_click({
                                    let shell = shell_c.clone();
                                    move |_ev, _window, cx| {
                                        let _ = shell.update(cx, |this, cx| this.export_backup(cx));
                                    }
                                }),
                        )
                        .when_some(acct.clone(), |el, _acct| {
                            el.child(
                                Button::new("settings-logout")
                                    .label(t(i18n::Key::Logout).to_owned())
                                    .outline()
                                    .on_click({
                                        let shell = shell_c.clone();
                                        move |_ev, window, cx| {
                                            let _ = shell.update(cx, |this, cx| {
                                                this.logout_confirm_dialog(window, cx)
                                            });
                                        }
                                    }),
                            )
                        });
                }
                // ── 关于 / About (ADR-0016) ─────────────────────────
                _ => right = right.child(crate::updater::about_section(
                    &shell_c,
                    shell.read(cx).lang,
                    dark,
                    prefs.auto_update,
                    &shell.read(cx).update,
                )),
            }

            // Left nav: macOS System Settings style — icon + left-aligned
            // label in a pill with real inner padding, selected row
            // painted with the user accent (`.primary()` baked black).
            // Same row construction as the main window's nav (nav_row).
            let nav_fg = theme::foreground(dark);
            let nav_muted = theme::muted_foreground(dark);
            let sel_fg = theme::accent_foreground();
            let mut nav = gpui_kit::base::v_flex()
                .gap_1()
                .w(theme::ui(148.))
                .flex_shrink_0();
            for (ix, (label, icon)) in [
                (i18n::Key::SectionAppearance, AssetIcon::Palette),
                (i18n::Key::SectionEditor, AssetIcon::FileText),
                (i18n::Key::SectionSearch, AssetIcon::Search),
                (i18n::Key::SectionData, AssetIcon::Database),
                (i18n::Key::SectionAbout, AssetIcon::Info),
            ]
            .into_iter()
            .enumerate()
            {
                let section = section.clone();
                let active = section.get() == ix;
                nav = nav.child(
                    gpui_kit::base::h_flex()
                        .id(SharedString::from(format!("set-section-{ix}")))
                        .debug_selector(move || format!("set-section-{ix}"))
                        .w_full()
                        .h_8()
                        .gap_2()
                        .px_3()
                        .rounded(px(theme::RADIUS_SELECTION))
                        .when(active, |el| el.bg(theme::accent()))
                        .on_click(move |_ev, _window, _cx| {
                            section.set(ix);
                        })
                        .child(Icon::new(icon).small().text_color(if active {
                            sel_fg
                        } else {
                            nav_muted
                        }))
                        .child(
                            Label::new(t(label))
                                .text_size(theme::ui(13.))
                                .text_color(if active { sel_fg } else { nav_fg }),
                        ),
                );
            }

            // Vertical divider between the two columns, like the main
            // window's pane split.
            let divider = gpui_kit::div()
                .w(theme::ui(1.))
                .self_stretch()
                .bg(theme::border(dark));

            let content = gpui_kit::base::h_flex()
                .gap_4()
                .items_start()
                .self_stretch()
                .child(nav)
                .child(divider)
                .child(right);

            // Round 3: kit paints the dialog panel from tokens.background,
            // which apply_wake_theme forces transparent for the window
            // glass. Re-opaque it here or settings floats on the blur.
            dialog
                .w(px(640.))
                .title(t(i18n::Key::SettingsTitle))
                .bg(theme::material(Material::Popover, dark))
                .child(content)
        });
    }

    /// Open Settings on a left-nav section; the update toast opens 关于.
    pub(crate) fn open_settings_at(
        &mut self,
        section: usize,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.settings_section = Some(section);
        self.open_settings(window, cx);
    }

    /// ADR-0014: the follow-theme accent swatch — a 6-color pie wheel.
    /// gpui's `overflow_hidden` clips RECTANGULARLY (see kit
    /// attachment.rs), so flex color slices can never form a circle;
    /// six PathBuilder wedges share one center and radius, making the
    /// outline a true circle by construction.
    fn rainbow_wheel() -> gpui_kit::Canvas<()> {
        gpui_kit::canvas(
            |_, _, _| {},
            |bounds, _, window, _| {
                const WHEEL: [u32; 6] =
                    [0xff453a, 0xff9f0a, 0xffd60a, 0x32d74b, 0x0a84ff, 0xbf5af2];
                let center = bounds.center();
                let r = bounds.size.width.min(bounds.size.height) * 0.5;
                let at = |a: f32| gpui_kit::point(center.x + r * a.cos(), center.y + r * a.sin());
                let step = std::f32::consts::TAU / 6.;
                for (i, hex) in WHEEL.iter().enumerate() {
                    let a0 = i as f32 * step - std::f32::consts::FRAC_PI_2;
                    let mut wedge = gpui_kit::PathBuilder::fill();
                    wedge.move_to(center);
                    wedge.line_to(at(a0));
                    wedge.arc_to(gpui_kit::point(r, r), px(0.), false, true, at(a0 + step));
                    wedge.close();
                    if let Ok(path) = wedge.build() {
                        window.paint_path(path, gpui_kit::rgb(*hex));
                    }
                }
            },
        )
    }

    /// History dialog (issue 19 → 分栏改版): server-side version list first
    /// (`note/getHistories`; stock leanote ships the handler commented out,
    /// so fall back to local `note_history` rows), rendered as a split
    /// view by [`crate::history_dialog::HistoryDialog`].
    fn open_history(&mut self, window: &mut Window, cx: &mut gpui_kit::Context<Self>) {
        let Some(ed) = self.editing.as_ref() else {
            return;
        };
        let note_id = ed.note_id.clone();
        let title: SharedString = ed.title.read(cx).value().to_string().into();
        let current = ed.content.read(cx).value().to_string();
        let server_note_id = self
            .store()
            .and_then(|s| s.note_server_id(&note_id.to_string()).ok().flatten())
            .unwrap_or_default();
        let local: Vec<crate::history_dialog::HistoryVersion> = self
            .store()
            .and_then(|s| s.list_history(&note_id).ok())
            .map(|rows| {
                rows.into_iter()
                    .map(|h| crate::history_dialog::HistoryVersion {
                        time: h.created_time,
                        content: h.content,
                        local_id: Some(h.history_id),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let Some(acct) = self.store().and_then(|s| s.active_account().ok().flatten()) else {
            return;
        };
        let lang = self.lang;
        let wh = window.window_handle();
        cx.spawn(async move |this, cx| {
            // Server first; any failure (disabled endpoint, offline) keeps
            // the local snapshots so the dialog always opens.
            let versions = if server_note_id.is_empty() {
                local
            } else {
                let sid = server_note_id.clone();
                cx.background_spawn(async move {
                    Api::for_account(&acct)
                        .get_note_histories(&sid)
                        .map(|rows| {
                            rows.into_iter()
                                .map(|(time, content)| crate::history_dialog::HistoryVersion {
                                    time,
                                    content,
                                    local_id: None,
                                })
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or(local)
                })
                .await
            };
            let _ = wh.update(cx, |_, window, cx| {
                let _ = this.update(cx, |_shell, cx| {
                    let shell_entity = cx.entity();
                    let history = cx.new(|cx| {
                        crate::history_dialog::HistoryDialog::new(
                            note_id.clone(),
                            title.clone(),
                            current.clone(),
                            versions,
                            lang,
                            shell_entity.clone(),
                            cx,
                        )
                    });
                    let shell_c = shell_entity;
                    window.open_dialog(cx, move |dialog, _window, cx| {
                        let dark = shell_c.read(cx).dark(cx);
                        dialog
                            .w(px(880.))
                            .title(i18n::t(lang, i18n::Key::History))
                            .bg(theme::material(Material::Popover, dark))
                            // 不要 p_0：kit 标题栏需要对话框默认内边距，
                            // p_0 会让「历史版本」标题贴住左上角。
                            .child(history.clone())
                    });
                });
            });
        })
        .detach();
    }

    /// 使用帮助对话框（原 Issue 19 markdown cheat-sheet）。正文为纯
    /// 文本——此前经 markdown 渲染，速查表里的语法示例本身被解析、
    /// 显示混乱（需求 2）。div + line_height 直接排版，等宽对齐两栏。
    pub(crate) fn open_md_help(&mut self, window: &mut Window, cx: &mut gpui_kit::Context<Self>) {
        let dark = self.dark(cx);
        let lang = self.lang;
        let t = move |k: i18n::Key| i18n::t(lang, k);
        let prefs = crate::prefs::Prefs::load(&self.data_dir);
        let body_px = px(theme::preview_font_px(&prefs.editor_font_size, prefs.zoom));
        window.open_dialog(cx, move |dialog, _window, _cx| {
            dialog
                .w(px(520.))
                .title(t(i18n::Key::MarkdownHelpTitle))
                .bg(theme::material(Material::Popover, dark))
                .child(
                    div()
                        .id("md-help-scroll")
                        .max_h(px(420.))
                        .overflow_y_scroll()
                        .p_3()
                        .text_size(body_px)
                        .line_height(rems(1.5))
                        .text_color(theme::foreground(dark))
                        .font_family("monospace")
                        .child(i18n::markdown_help_body(lang)),
                )
        });
    }

    /// Issue 19: attachments dialog — scan the note content for
    /// `getAttach?fileId=` refs (upload is issue 20); Download fetches via
    /// `Api::get_attach` and writes via the OS save dialog.
    fn open_attachments(&mut self, window: &mut Window, cx: &mut gpui_kit::Context<Self>) {
        let shell = cx.entity();
        let lang = self.lang;
        let content = self
            .editing
            .as_ref()
            .map(|ed| ed.content.read(cx).value().to_string())
            .unwrap_or_default();
        let mut ids: Vec<String> = Vec::new();
        let rest = content.as_str();
        while let Some(pos) = rest.find("getAttach?fileId=") {
            let after = &rest[pos + "getAttach?fileId=".len()..];
            let id: String = after
                .chars()
                .take_while(|c| c.is_ascii_hexdigit())
                .collect();
            if !id.is_empty() && !ids.contains(&id) {
                ids.push(id);
            }
        }
        let t = move |k: i18n::Key| i18n::t(lang, k);
        window.open_dialog(cx, move |dialog, _window, cx| {
            let dark = shell.read(cx).dark(cx);
            let muted = theme::muted_foreground(dark);
            let mut list = gpui_kit::base::v_flex().gap_1();
            if ids.is_empty() {
                list = list.child(small_label(t(i18n::Key::AttachmentsEmpty), muted));
            }
            for id in &ids {
                let shell = shell.clone();
                let id = id.clone();
                list = list.child(
                    gpui_kit::base::h_flex()
                        .justify_between()
                        .gap_2()
                        .child(
                            Label::new(format!("{id}.bin"))
                                .text_size(theme::ui(13.))
                                .font_family("Menlo"),
                        )
                        .child(
                            Button::new(format!("attach-dl-{id}"))
                                .label(t(i18n::Key::Download))
                                .outline()
                                .small()
                                .on_click(move |_ev, window, cx| {
                                    shell.update(cx, |this, cx| {
                                        this.download_attachment(id.clone(), window, cx)
                                    });
                                }),
                        ),
                );
            }
            dialog
                .w(px(440.))
                .title(t(i18n::Key::Attachments))
                .bg(theme::material(Material::Popover, dark))
                .child(list)
        });
    }

    /// Issue 19: fetch one attachment and write it through the OS save
    /// dialog (same path shape as `export_selected_file`).
    fn download_attachment(
        &mut self,
        file_id: String,
        _window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let Some(store) = self.store() else { return };
        let Ok(Some(acct)) = store.active_account() else {
            return;
        };
        let api = Api::for_account(&acct);
        let failed = i18n::t(self.lang, i18n::Key::DownloadFailed).to_string();
        self.export_with_panel(format!("{file_id}.bin"), cx, move |path| {
            let (_, bytes) = api.get_attach(&file_id).map_err(|_| failed.clone())?;
            std::fs::write(&path, bytes).map_err(|e| e.to_string())
        });
    }

    /// Issue 19: wrap the selection (or insert at cursor) with `prefix` /
    /// `suffix` markdown markup. Uses the public selection API: select the
    /// target range, then `replace()` swaps it (undo-able, cursor at end).
    pub(crate) fn insert_around(
        &mut self,
        prefix: &str,
        suffix: &str,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let Some(ed) = &self.editing else { return };
        if ed.preview {
            return;
        }
        let editor = ed.content.clone();
        let prefix = prefix.to_string();
        let suffix = suffix.to_string();
        editor.update(cx, |state, cx| {
            let range = state.selected_range();
            let (start, end) = (range.start.min(range.end), range.start.max(range.end));
            let selected = state.value().as_ref()[start..end].to_string();
            state.set_selected_range(start..end, cx);
            state.replace(format!("{prefix}{selected}{suffix}"), window, cx);
            // Leave the original text selected so repeated clicks toggle.
            let s = start + prefix.len();
            state.set_selected_range(s..(s + selected.len()), cx);
        });
        self.schedule_autosave(cx);
    }

    /// 斜杠面板「图片」项：打开文件选择器并附加到笔记
    /// （原 md-toolbar 图标按钮逻辑，面板取代工具栏后迁到这里）。
    pub(crate) fn pick_images(&mut self, window: &mut Window, cx: &mut gpui_kit::Context<Self>) {
        let rx = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                _ = this.update_in(cx, |this, window, cx| {
                    this.attach_images(paths, window, cx);
                });
            }
        })
        .detach();
    }
    /// Issue 21 需求9: store each image locally (24-hex id) and insert
    /// `![name](leanote://file/getImage?fileId=<id>)` at the cursor.
    fn attach_images(
        &mut self,
        paths: Vec<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let Some(ed) = self.editing.as_ref() else {
            return;
        };
        if ed.preview {
            return;
        }
        let editor = ed.content.clone();
        let mut md = String::new();
        for p in paths {
            let Ok(bytes) = std::fs::read(&p) else {
                continue;
            };
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "image".into());
            let mime = match name
                .rsplit('.')
                .next()
                .map(|e| e.to_ascii_lowercase())
                .as_deref()
            {
                Some("jpg" | "jpeg") => "image/jpeg".to_string(),
                Some(ext @ ("png" | "gif" | "webp" | "bmp" | "svg")) => {
                    format!("image/{ext}")
                }
                _ => "image/png".to_string(),
            };
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
            let id = format!("{nanos:024x}");
            let img = leanote_core::ImageAttachment {
                local_id: leanote_core::Id(id.clone()),
                server_id: String::new(),
                file_name: name.clone(),
                mime: mime.clone(),
                size: bytes.len() as i64,
                bytes,
                created_time: 0,
            };
            let stored = self.store().map(|s| s.insert_image(&img));
            if !matches!(stored, Some(Ok(()))) {
                continue;
            }
            md.push_str(&format!("![{name}](leanote://file/getImage?fileId={id})\n"));
        }
        if md.is_empty() {
            return;
        }
        editor.update(cx, |state, cx| {
            let cursor = state.selected_range().end;
            state.set_selected_range(cursor..cursor, cx);
            state.insert(md, window, cx);
        });
        self.schedule_autosave(cx);
    }

    /// Issue 21: editor content has focus and vim is off or in insert
    /// mode — the "type into the buffer" state where input assists run.
    fn editor_insert_focused(&self, window: &Window, cx: &gpui_kit::Context<Self>) -> bool {
        let Some(ed) = &self.editing else {
            return false;
        };
        if ed.preview || !ed.content.read(cx).has_selection_focus(window, cx) {
            return false;
        }
        !self.vim_enabled || self.vim.mode == crate::vim::VimMode::Insert
    }

    /// Issue 21 需求4: Enter on a list line continues the marker
    /// (insert mode / vim off — the vim capture runs first).
    fn enter_list_continue(
        &mut self,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> bool {
        let Some(ed) = &self.editing else {
            return false;
        };
        if ed.preview {
            return false;
        }
        let editor = ed.content.clone();
        let hit = editor.update(cx, |state, cx| {
            crate::markdown_input::enter_continue_list(state, window, cx)
        });
        if hit {
            self.schedule_autosave(cx);
        }
        hit
    }

    /// Issue 21 需求5: bare-key pair closing / fence completion in the
    /// editor (insert mode / vim off). Returns true when consumed.
    fn md_pair_key(
        &mut self,
        key_char: char,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> bool {
        let Some(ed) = &self.editing else {
            return false;
        };
        if ed.preview {
            return false;
        }
        let editor = ed.content.clone();
        let hit = editor.update(cx, |state, cx| {
            crate::markdown_input::close_pair_on_key(state, key_char, window, cx)
        });
        if hit {
            self.schedule_autosave(cx);
        }
        hit
    }

    /// 光标前一字符是否为 `c`（斜杠面板触发防误触用）。
    fn char_before_caret_is(&self, c: char, cx: &mut gpui_kit::App) -> bool {
        let Some(ed) = &self.editing else {
            return false;
        };
        let editor = ed.content.clone();
        editor.update(cx, |state, _| {
            let range = state.selected_range();
            let caret = range.start.min(range.end);
            caret > 0 && state.value().as_ref().chars().nth(caret - 1) == Some(c)
        })
    }
    /// Issue 21 需求5: Tab/Shift-Tab on a list line indents the line
    /// start; other lines keep the kit default. Returns true when
    /// consumed.
    fn md_indent(
        &mut self,
        outdent: bool,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> bool {
        let Some(ed) = &self.editing else {
            return false;
        };
        if ed.preview {
            return false;
        }
        let editor = ed.content.clone();
        let hit = editor.update(cx, |state, cx| {
            crate::markdown_input::indent_list_line(state, outdent, window, cx)
        });
        if hit {
            self.schedule_autosave(cx);
        }
        hit
    }

    /// Flat (id, title, depth) of every valid move target: root + all
    /// notebooks except the moved one and its descendants (no cycles).
    fn notebook_move_targets(&mut self, moved: &leanote_core::Id) -> Vec<(String, String, usize)> {
        let banned = self.notebook_banned_set(&moved.to_string());
        let mut out = vec![(
            String::new(),
            i18n::t(self.lang, i18n::Key::RootLevel).to_string(),
            0usize,
        )];
        let nodes = self.notebook_nav_nodes().clone();
        for node in nodes {
            if !banned.contains(&node.id) {
                out.push((node.id.clone(), node.title.clone(), node.depth as usize + 1));
            }
        }
        out
    }

    /// Sidebar drag: drop target for the pointer position over the notebook
    /// list (content-relative y). Bands and sibling-index derivation live in
    /// [`crate::browse::drop_target`]. None when the pointer is off the
    /// rows or the target is the dragged notebook or one of its descendants
    /// (cycle guard).
    fn notebook_drop_at(&mut self, dragged: &str, y: f32, row_h: f32) -> Option<DropTarget> {
        let nodes = self.notebook_nav_nodes().clone();
        let ix = (y / row_h).floor() as isize;
        if ix < 0 || ix as usize >= nodes.len() {
            return None;
        }
        let target =
            browse::drop_target(&nodes, ix as usize, y - row_h * ix as f32, row_h, dragged)?;
        // Cycle guard: never drop into the dragged notebook or any of its
        // descendants (banned set). For the inner band `target.parent` IS
        // the hovered row, so one check covers both.
        let banned = self.notebook_banned_set(dragged);
        if banned.contains(&target.parent) {
            return None;
        }
        Some(target)
    }

    /// The dragged notebook plus all its descendants (invalid drop-inside
    /// targets — no cycles). Same walk as [`Self::notebook_move_targets`].
    fn notebook_banned_set(&self, dragged: &str) -> std::collections::HashSet<String> {
        let mut banned = std::collections::HashSet::new();
        banned.insert(dragged.to_string());
        if let Some(store) = self.store() {
            if let Ok(nbs) = store.notebooks() {
                let by_id: std::collections::HashMap<String, String> = nbs
                    .iter()
                    .map(|nb| (nb.notebook_id.to_string(), nb.parent_notebook_id.clone()))
                    .collect();
                loop {
                    let mut grew = false;
                    for (id, parent) in &by_id {
                        if banned.contains(parent) && !banned.contains(id) {
                            banned.insert(id.clone());
                            grew = true;
                        }
                    }
                    if !grew {
                        break;
                    }
                }
            }
        }
        banned
    }

    /// Commit a sidebar drag: rewrite the whole target sibling group (and
    /// the old one), JS dragNotebooks semantics, via `move_notebook`.
    fn drop_notebook(
        &mut self,
        drag: &NotebookDrag,
        target: DropTarget,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if let Some(store) = self.store() {
            let _ = store.move_notebook(
                &leanote_core::Id(drag.id.clone()),
                &target.parent,
                target.index,
                &[],
            );
        }
        self.notebook_drag_target = None;
        self.invalidate_lists();
        // Reorder is server-visible state (Seq/ParentNotebookId push) — sync
        // right away instead of waiting for the manual cloud button.
        self.sync_now(cx);
        cx.notify();
    }

    /// Input + OK/Cancel row for the in-flight tag rename (notebook
    /// New/Rename use the modal dialog now).
    fn nav_edit_row(
        &mut self,
        _dark: bool,
        t: &dyn Fn(i18n::Key) -> &'static str,
        group: &str,
        _window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> Option<AnyElement> {
        // borrow dance: take the input entity handle out temporarily
        let edit = self.nav_edit.clone()?;
        let input = match &edit {
            NavEdit::RenameTag { name, .. } => name.clone(),
            _ => return None,
        };
        let indent = 1;
        let shell = cx.weak_entity();
        let ok = Button::new(SharedString::from(format!("nav-edit-ok-{group}")))
            .label(t(i18n::Key::Confirm).to_string())
            .small()
            .primary()
            .on_click(move |_ev, _window, cx| {
                let _ = shell.update(cx, |this: &mut AppShell, cx| this.apply_nav_edit(cx));
            });
        let shell = cx.weak_entity();
        let cancel = Button::new(SharedString::from(format!("nav-edit-cancel-{group}")))
            .label(t(i18n::Key::Cancel).to_string())
            .small()
            .on_click(move |_ev, _window, cx| {
                let _ = shell.update(cx, |this: &mut AppShell, cx| {
                    this.nav_edit = None;
                    cx.notify();
                });
            });
        Some(
            gpui_kit::base::h_flex()
                .id(SharedString::from(format!("nav-edit-{group}")))
                .gap_1()
                .h_8()
                .px_3()
                .ml(px(12. * indent as f32))
                .rounded(px(theme::RADIUS_SELECTION))
                .child(Input::new(&input).appearance(true).bordered(true).h_8())
                .child(ok)
                .child(cancel)
                .when(false, |el| el)
                .into_any_element(),
        )
    }

    /// Middle list: two-row rows (title + meta), Wake 336px.
    fn render_list(
        &mut self,
        dark: bool,
        t: &dyn Fn(i18n::Key) -> &'static str,
        _window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> gpui_kit::Div {
        let fg = theme::foreground(dark);
        let muted = theme::muted_foreground(dark);
        let sel_fg = theme::accent_foreground();
        let notebook_names = self.notebook_names().clone();
        let notes = self.visible_notes().clone();
        let title: std::borrow::Cow<str> = match &self.nav {
            NavSelection::Recent => t(i18n::Key::NavRecent).into(),
            NavSelection::Starred => t(i18n::Key::NavStarred).into(),
            NavSelection::Trash => t(i18n::Key::NavTrash).into(),
            NavSelection::Notebook(id) => notebook_names
                .get(id)
                .map(|s| s.clone())
                .unwrap_or_else(|| t(i18n::Key::NavNotebooks).to_string())
                .into(),
            NavSelection::Tag(tag) => tag.as_str().into(),
        };
        // Mirrors the left nav row: same icon + 14px label + muted icon
        // color (user round: header should read as the selected nav row).
        let icon = match &self.nav {
            NavSelection::Recent => Some(AssetIcon::BookOpen),
            NavSelection::Starred => Some(AssetIcon::Star),
            NavSelection::Trash => Some(AssetIcon::Trash),
            NavSelection::Notebook(_) => Some(AssetIcon::FolderClosed),
            NavSelection::Tag(_) => Some(AssetIcon::Tag),
        };

        // Issue: new-note only in a notebook context; Recent/Starred/Tag
        // have no add button (⌘K quick action still works anywhere, falling
        // back to the first notebook).
        let mut header = gpui_kit::base::h_flex()
            .gap_2()
            .pl(px(4.))
            .when_some(icon, |el, icon| {
                el.child(Icon::new(icon).small().text_color(muted))
            })
            .child(
                Label::new(title.clone())
                    .text_size(theme::ui(14.))
                    .text_color(fg),
            )
            .child(gpui_kit::base::h_flex().flex_1());
        match &self.nav {
            NavSelection::Notebook(_) => {
                header = header.child(
                    Button::new("new-note")
                        .icon(IconName::Plus)
                        .ghost()
                        .tooltip(t(i18n::Key::TooltipNewNote))
                        .on_click(cx.listener(|this, _ev, window, cx| this.new_note(window, cx))),
                );
            }
            // Trash gets a destructive "empty" action instead (confirmed
            // via AlertDialog — empty_trash is irreversible after sync).
            NavSelection::Trash => {
                header = header.child(
                    Button::new("empty-trash")
                        .icon(AssetIcon::Trash)
                        .tooltip(t(i18n::Key::TooltipEmptyTrash))
                        .on_click(cx.listener(|this, _ev, window, cx| {
                            this.confirm_empty_trash(window, cx)
                        })),
                );
            }
            NavSelection::Recent | NavSelection::Starred | NavSelection::Tag(_) => {}
        }

        let mut list = gpui_kit::base::v_flex()
            .w_full()
            .h_full()
            // Round 5: no glass outside the nav — the list column is a
            // solid surface. (Round 3 stacked translucent List over an
            // opaque fill; same pixels, one fill fewer now.)
            .bg(theme::material(Material::Background, dark))
            // Issue 17: list column runs flush to the window top (drag
            // region is the left nav's 44px header only).
            .px_3()
            .gap_1()
            // UI round: 10px from the window top — only the left nav yields
            // to the traffic lights; this column needs no titlebar clearance.
            .pt(px(10.))
            .child(header);

        if notes.is_empty() {
            list = list.child(
                gpui_kit::base::v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(small_label(t(i18n::Key::EmptyNotes), muted)),
            );
        } else {
            // Issue 17: virtualized — only visible rows render.
            let sel_id = self.selected.clone();
            let multi: std::collections::HashSet<leanote_core::Id> =
                self.selected_ids.iter().cloned().collect();
            let shell = cx.weak_entity();
            let notes_for_list = notes.clone();
            let scroll = self.notes_scroll.clone();
            let hover_note = self.hover_note.clone();
            let list_view = gpui_kit::div()
                .id("notes-vlist")
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    gpui_kit::uniform_list(
                        "notes-ul",
                        notes_for_list.len(),
                        move |range, window, cx| {
                            range
                                .map(|ix| {
                                    let n = &notes_for_list[ix];
                                    let meta = browse::note_meta(
                                        notebook_names
                                            .get(&n.notebook_id.to_string())
                                            .map(|s| s.as_str())
                                            .unwrap_or(""),
                                        n.updated_time,
                                    );
                                    // Issue 19: content excerpt (store-side
                                    // desc), single truncated line.
                                    let desc: SharedString = n.desc.clone().into();
                                    let is_sel = sel_id.as_ref() == Some(&n.note_id)
                                        || multi.contains(&n.note_id);
                                    let divided = ix + 1 < notes_for_list.len();
                                    note_list_row(
                                        &shell,
                                        n,
                                        meta.into(),
                                        desc,
                                        is_sel,
                                        divided,
                                        dark,
                                        fg,
                                        sel_fg,
                                        muted,
                                        hover_note.as_ref() == Some(&n.note_id),
                                        cx.theme().list_hover,
                                        window,
                                        cx,
                                    )
                                })
                                .collect::<Vec<_>>()
                        },
                    )
                    .h_full()
                    .w_full()
                    .track_scroll(&scroll),
                )
                .child(
                    gpui_kit::div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .bottom_0()
                        .w(theme::ui(12.))
                        .child(
                            Scrollbar::vertical(&scroll)
                                .viewport_from_layout()
                                .max_fps(60),
                        ),
                );
            list = list.child(list_view);
        }

        // Issue 18: "move note" picker replaces the note rows while
        // choosing (mirrors the nav's notebook-move picker). Feature 3:
        // MoveNoteBatch shares it, committing to the whole selection.
        #[derive(Clone)]
        enum MoveTarget {
            One(leanote_core::Id),
            Batch(Vec<leanote_core::Id>),
        }
        let target = match &self.nav_edit {
            Some(NavEdit::MoveNote { id }) => Some(MoveTarget::One(id.clone())),
            Some(NavEdit::MoveNoteBatch) if !self.selected_ids.is_empty() => {
                Some(MoveTarget::Batch(self.selected_ids.clone()))
            }
            _ => None,
        };
        if let Some(target) = target {
            let count = match &target {
                MoveTarget::One(_) => 1,
                MoveTarget::Batch(v) => v.len(),
            };
            let shell = cx.weak_entity();
            let mut picker = gpui_kit::base::v_flex().flex_1().min_h_0().gap_1().py_2();
            let head = if count > 1 {
                format!("{} ({})", t(i18n::Key::MoveNoteTo), count)
            } else {
                format!("{} · {}", t(i18n::Key::MoveNoteTo), title)
            };
            picker = picker.child(Label::new(head).text_size(theme::ui(16.)).text_color(fg));
            let nodes = self.notebook_nav_nodes().clone();
            for node in &nodes {
                let shell2 = shell.clone();
                let pid = node.id.clone();
                let tgt = target.clone();
                picker = picker.child(
                    gpui_kit::base::h_flex()
                        .id(format!("note-mv-{pid}"))
                        .h_8()
                        .px_3()
                        .ml(px(12. * node.depth as f32))
                        .rounded(px(theme::RADIUS_SELECTION))
                        .on_click(move |_, _, cx| {
                            let _ = shell2.update(cx, |this, cx| match &tgt {
                                MoveTarget::One(id) => {
                                    this.move_note_to(id.clone(), pid.to_string(), cx)
                                }
                                MoveTarget::Batch(_) => this.batch_move_to(pid.to_string(), cx),
                            });
                        })
                        .child(Label::new(node.title.clone()).text_size(theme::ui(14.))),
                );
            }
            let shell3 = shell.clone();
            picker = picker.child(
                Button::new("note-mv-cancel")
                    .label(t(i18n::Key::Cancel).to_string())
                    .on_click(move |_, _, cx| {
                        let _ = shell3.update(cx, |this, cx| {
                            this.nav_edit = None;
                            cx.notify();
                        });
                    }),
            );
            return gpui_kit::base::v_flex()
                .w_full()
                .h_full()
                // Opaque: no glass outside the nav (round 5).
                .bg(theme::material(Material::Background, dark))
                .px_3()
                .gap_1()
                .pt(px(10.))
                .child(picker);
        }
        list
    }

    /// Right pane: remainder width, 720px centered reading column, read-only
    /// Markdown via TextView (CommonMark + GFM incl. tables/strikethrough/
    /// fenced code highlight/links/blockquotes; remote images over http).
    /// When `editing` is set for the selected note, renders the source
    /// editor + preview toggle instead (ticket 10).
    fn render_reader(
        &mut self,
        dark: bool,
        t: &dyn Fn(i18n::Key) -> &'static str,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> gpui_kit::Div {
        let prefs = crate::prefs::Prefs::load(&self.data_dir);
        let muted = theme::muted_foreground(dark);
        let notebook_names = self.notebook_names().clone();

        let pane = gpui_kit::base::v_flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .bg(theme::material(Material::Background, dark))
            // Issue 17: top strip is the right-pane drag region.
            .child(reader_drag_strip(28., window, cx));

        // Ticket 14: adjudication bar when this note (or any note) has an
        // unresolved conflict. Built before the selection check so it also
        // shows with nothing selected.
        let conflicts = self
            .store()
            .and_then(|s| s.list_conflicts().ok())
            .unwrap_or_default();
        let bar = conflict_bar::bar_state(
            &conflicts,
            self.selected.as_ref().map(|id| id.to_string()).as_deref(),
        )
        .map(|c| {
            let (sid, sid2, sid3) = (
                c.server_note_id.clone(),
                c.server_note_id.clone(),
                c.server_note_id.clone(),
            );
            conflict_bar::render(
                dark,
                self.lang,
                c,
                cx.listener(move |this, _ev, _window, cx| {
                    this.resolve_conflict(ConflictChoice::UseLocal, sid.clone(), cx)
                }),
                cx.listener(move |this, _ev, _window, cx| {
                    this.resolve_conflict(ConflictChoice::UseServer, sid2.clone(), cx)
                }),
                cx.listener(move |this, _ev, _window, cx| {
                    this.resolve_conflict(ConflictChoice::KeepBoth, sid3.clone(), cx)
                }),
            )
        });

        let note = self
            .selected
            .as_ref()
            .and_then(|id| self.store().and_then(|s| s.get_note_any(id).ok().flatten()));
        // Feature 3: multi-select replaces the reader with a batch
        // summary — no single note to read, and it makes the modal
        // state loud.
        if self.selected_ids.len() > 1 {
            let count = self.selected_ids.len();
            let mut mask = gpui_kit::base::v_flex();
            if let Some(bar) = bar {
                mask = mask.child(bar);
            }
            return pane.child(
                mask.flex_1().child(
                    gpui_kit::base::v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .child(
                            Label::new(format!("{} {}", count, t(i18n::Key::MultiSelected)))
                                .text_size(theme::ui(16.))
                                .text_color(muted),
                        )
                        .child(small_label(t(i18n::Key::MultiSelectHint), muted)),
                ),
            );
        }

        if self
            .editing
            .as_ref()
            .is_some_and(|ed| Some(&ed.note_id) == self.selected.as_ref())
        {
            return self.render_editor(dark, t, window, cx);
        }

        let Some(n) = note else {
            let mut empty = gpui_kit::base::v_flex();
            if let Some(bar) = bar {
                empty = empty.child(bar);
            }
            // Centered icon + one-line hint; wording flips when the
            // current list itself is empty (no note to select).
            let list_empty = self.visible_notes().is_empty();
            let hint = if list_empty {
                i18n::t(self.lang, i18n::Key::EmptyReaderHint)
            } else {
                i18n::t(self.lang, i18n::Key::NoSelection)
            };
            return pane.child(
                empty.flex_1().child(
                    gpui_kit::base::v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .child(Icon::new(AssetIcon::FileText).large().text_color(muted))
                        .child(Label::new(hint).text_size(theme::ui(14.)).text_color(muted)),
                ),
            );
        };

        let is_trash_view = self.nav == NavSelection::Trash;
        let nb_name = notebook_names
            .get(&*n.notebook_id.to_string())
            .cloned()
            .unwrap_or_else(|| n.notebook_id.to_string());

        // Issue 21: star + exports moved to the row context menu; the
        // toolbar keeps convert (rich text), trash actions and the
        // export-status label.
        let mut toolbar = gpui_kit::base::h_flex().gap_2();
        // Ticket 12: rich-text notes are read-only Markdown renders; the
        // only write path is the explicit convert action. No edit entry
        // exists anywhere for them.
        if !n.is_markdown {
            let cid = n.note_id.clone();
            toolbar = toolbar
                .child(small_label(t(i18n::Key::RichTextReadonly), muted))
                .child(
                    Button::new("convert-md")
                        .label(t(i18n::Key::ConvertToMarkdown))
                        .outline()
                        .on_click(cx.listener(move |this, _ev, _window, cx| {
                            this.convert_selected_to_markdown(cid.clone(), cx)
                        })),
                );
        }
        if self.converted_note.as_ref() == Some(&n.note_id) {
            toolbar = toolbar.child(small_label(t(i18n::Key::ConvertedToMarkdown), muted));
        }
        if is_trash_view {
            let rid = n.note_id.clone();
            toolbar = toolbar.child(
                Button::new("restore")
                    .label(t(i18n::Key::Restore))
                    .outline()
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.restore_selected(rid.clone(), cx)
                    })),
            );
            let did = n.note_id.clone();
            toolbar = toolbar.child(
                Button::new("hard-delete")
                    .label(t(i18n::Key::HardDelete))
                    .outline()
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.hard_delete_selected(did.clone(), cx)
                    })),
            );
            toolbar = toolbar.child(
                Button::new("empty-trash")
                    .label(t(i18n::Key::EmptyTrash))
                    .outline()
                    .on_click(cx.listener(|this, _ev, _window, cx| this.empty_trash(cx))),
            );
        }

        if let Some(status) = self.export_status.clone() {
            toolbar = toolbar.child(
                Label::new(status)
                    .text_size(theme::ui(12.))
                    .text_color(theme::muted_foreground(dark)),
            );
        }

        let content = self
            .store()
            .map(|s| leanote_reader::resolve_note_images(&n.content, &s))
            .unwrap_or_else(|| n.content.clone());
        let src = leanote_reader::reader_markdown_src(&n.title, &content, n.is_markdown);

        let preview_px = px(theme::preview_font_px(&prefs.editor_font_size, prefs.zoom));
        let mut col = gpui_kit::base::v_flex()
            .px(px(5.))
            .gap_2()
            .min_h_0()
            .text_size(preview_px);
        col = col
            .child(
                gpui_kit::base::h_flex()
                    .gap_2()
                    .child(small_label(
                        browse::note_meta(&nb_name, n.updated_time),
                        muted,
                    ))
                    .child(gpui_kit::base::h_flex().flex_1()),
            )
            .child(toolbar)
            // GFM tables + strikethrough ship in TextView's default GFM
            // parse options; `.scrollable` keeps the whole pane from
            // scrolling away under the toolbar.
            .child(
                mermaid_view(
                    TextView::markdown("reader", src),
                    dark,
                    Some(cx.entity().downgrade()),
                )
                .style(markdown_view_style())
                .scrollable(true)
                .on_link_click(|url, _ev, _window, cx| cx.open_url(url)),
            );
        pane.child(col)
    }

    /// Right pane in edit mode (ticket 10): title input + source textarea
    /// with preview toggle, save, history. ⌘S/ctrl-S is handled by an
    /// on_key_down that only matches the exact modifier combo — every text
    /// keystroke (incl. IME composition) passes through untouched.
    fn render_editor(
        &mut self,
        dark: bool,
        t: &dyn Fn(i18n::Key) -> &'static str,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> gpui_kit::Div {
        let fg = theme::foreground(dark);
        let muted = theme::muted_foreground(dark);

        let pane = gpui_kit::base::v_flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .bg(theme::material(Material::Background, dark))
            // Issue 21: slim 10px drag strip above the title row (the
            // reader keeps its 28px strip); the caller nests this pane
            .child(reader_drag_strip(10., window, cx));

        let Some(ed) = &self.editing else {
            unreachable!("caller checked")
        };
        let title_entity = ed.title.clone();
        let content_entity = ed.content.clone();
        let preview = ed.preview;
        // issue 23 #10 工具栏已由斜杠面板（ADR-0011）取代。
        let saved_flash = ed.saved_flash;

        // Issue 19: title row = title input + ghost icon buttons; save runs
        // via autosave/⌘S with a transient "Saved" flash, so no Save button.
        let (toggle_key, toggle_icon) = if preview {
            (i18n::Key::EditorSource, AssetIcon::SquarePen)
        } else {
            (i18n::Key::EditorPreview, AssetIcon::Eye)
        };
        let drag_state = window.use_state(cx, |_, _| DragHeaderState {
            should_move: false,
            press: None,
        });
        let title_row = gpui_kit::base::h_flex()
            .gap_2()
            .debug_selector(|| "editor-title-row".into())
            // NOT a WindowControlArea::Drag region. On Windows the whole
            // area of a Drag hitbox answers NCHITTEST with HTCAPTION and
            // clicks stop reaching the app — the title input and the
            // toolbar buttons on this row were dead. The listeners below
            // implement drag for the whole row instead — including the
            // note-title input (user round 2026-11-01): a press that
            // travels DRAG_THRESHOLD moves the window (Windows via the
            // WM_NCLBUTTONDOWN handoff, macOS/Linux via start_window_move),
            // while a plain click still places the caret and works the
            // buttons. Press-and-drag text selection inside the input
            // yields to the window drag.
            .when(cfg!(not(target_os = "macos")), |el| {
                // Keep the toolbar clear of the caption-button overlay,
                // which paints above this row's right end.
                el.pr(theme::ui(WIN_CONTROLS_W))
            })
            .on_mouse_down_out(window.listener_for(&drag_state, |s, _, _, _| {
                s.should_move = false;
                s.press = None;
            }))
            .on_mouse_down(
                MouseButton::Left,
                window.listener_for(&drag_state, |s, ev: &MouseDownEvent, _, _| {
                    s.should_move = true;
                    s.press = Some(ev.position);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                window.listener_for(&drag_state, |s, _, _, _| {
                    s.should_move = false;
                    s.press = None;
                }),
            )
            .on_mouse_move(
                window.listener_for(&drag_state, |s, ev: &MouseMoveEvent, window, _| {
                    if s.should_move && drag_threshold_reached(s.press, ev.position) {
                        s.should_move = false;
                        s.press = None;
                        begin_window_drag(window);
                    }
                }),
            )
            .child(
                // Issue 21 / UI round 10: title = 1.25rem — scales with the
                // interface zoom. 32px row at 100% (28px text + descender
                // room); the fixed 20px/36px pair ignored zoom.
                Input::new(&title_entity)
                    .appearance(false)
                    .bordered(false)
                    .text_size(rems(1.25))
                    .h(theme::ui(32.))
                    .flex_1()
                    .min_w_0(),
            )
            .when(saved_flash, |el| {
                el.child(small_label(t(i18n::Key::Saved), muted))
            })
            .child(
                Button::new("toggle-preview")
                    .icon(toggle_icon)
                    .ghost()
                    .small()
                    .tooltip(t(toggle_key))
                    .on_click(cx.listener(|this, _ev, window, cx| {
                        if let Some(ed) = &mut this.editing {
                            ed.preview = !ed.preview;
                            // Follow focus: source → editor body, preview →
                            // root (the editor stops rendering).
                            if ed.preview {
                                window.focus(&this.root_focus.clone(), cx);
                            } else {
                                let handle =
                                    gpui_kit::Focusable::focus_handle(ed.content.read(cx), cx);
                                window.focus(&handle, cx);
                            }
                        }
                        cx.notify();
                    })),
            )
            // Syntax help moved off the slash panel (round 2): one always
            // reachable toolbar entry beside Preview, plain-text cheat
            // sheet covering markdown syntax AND the `/` panel itself.
            .child(
                Button::new("md-help")
                    .icon(AssetIcon::CircleQuestionMark)
                    .ghost()
                    .small()
                    .tooltip(t(i18n::Key::MarkdownHelpTitle))
                    .on_click(cx.listener(|this, _ev, window, cx| {
                        this.open_md_help(window, cx);
                    })),
            )
            // Feature: one "more" (⋯) dropdown carries the note-list
            // right-click actions plus attachments/history — the title row
            // stays three icons wide.
            .child({
                let shell = cx.entity().downgrade();
                let note_id = ed.note_id.clone();
                let (starred, is_blog) = self
                    .store()
                    .and_then(|s| s.get_note_any(&note_id).ok().flatten())
                    .map(|n| (n.star, n.is_blog))
                    .unwrap_or((false, false));
                let lang = crate::i18n::system_lang();
                Button::new("note-more")
                    .icon(AssetIcon::Ellipsis)
                    .ghost()
                    .small()
                    // Test probe: the rightmost toolbar control must stay
                    // clear of the caption-button overlay (win_controls).
                    .debug_selector(|| "note-more-btn".into())
                    .tooltip(t(i18n::Key::MoreActions))
                    .dropdown_menu_with_anchor(
                        gpui_kit::Anchor::BottomRight,
                        move |menu, _w, _cx| {
                            let mut menu = note_row_menu(
                                menu, &shell, &note_id, lang, starred, is_blog, _w, _cx,
                            );
                            // Attachments & history operate on the open
                            // note; they were title-row buttons before
                            // this menu. Both read self.editing, which is
                            // the note this menu was opened from.
                            let shell_a = shell.clone();
                            let shell_h = shell.clone();
                            menu = menu.separator().item(
                                PopupMenuItem::new(crate::i18n::t(lang, i18n::Key::Attachments))
                                    .on_click(move |_ev, window, cx| {
                                        let _ = shell_a.update(cx, |this, cx| {
                                            this.open_attachments(window, cx)
                                        });
                                    }),
                            );
                            menu = menu.item(
                                PopupMenuItem::new(crate::i18n::t(lang, i18n::Key::History))
                                    .on_click(move |_ev, window, cx| {
                                        let _ = shell_h
                                            .update(cx, |this, cx| this.open_history(window, cx));
                                    }),
                            );
                            menu
                        },
                    )
            });
        // Issue 21: no Done and no OS-fullscreen button — quitting edit is
        // selecting another note; fullscreen is the ⌘T in-app preview.

        // Body: preview via TextView, source via kit Editor. Title input
        // lives in the title row; only the content scrolls.
        let body = if preview {
            let src = content_entity.read(cx).value().to_string();
            let title_txt = title_entity.read(cx).value().to_string();
            let prefs = crate::prefs::Prefs::load(&self.data_dir);
            gpui_kit::base::v_flex()
                .min_h_0()
                .flex_1()
                // Issue 23 #7: 10px side margins (editor-internal preview;
                // the ⌘T full-window preview keeps its 32px frame).
                .px(px(10.))
                .text_size(px(theme::preview_font_px(
                    &prefs.editor_font_size,
                    prefs.zoom,
                )))
                .child(
                    mermaid_view(
                        TextView::markdown(
                            "editor-preview",
                            leanote_reader::reader_markdown_src(
                                &title_txt,
                                &self
                                    .store()
                                    .map(|s| leanote_reader::resolve_note_images(&src, &s))
                                    .unwrap_or_else(|| src.clone()),
                                true,
                            ),
                        ),
                        dark,
                        Some(cx.entity().downgrade()),
                    )
                    .style(markdown_view_style())
                    .scrollable(true)
                    .on_link_click(|url, _ev, _window, cx| cx.open_url(url)),
                )
                .into_any_element()
        } else {
            gpui_kit::base::v_flex()
                .min_h_0()
                .flex_1()
                .child(Editor::new(&content_entity).flex_1().min_h_0().h_full())
                .into_any_element()
        };

        // Status bar (tags left w/ icon, updated time right w/ icon) sits
        // directly under the title row — issue: move out of the bottom.
        // Edit mode only; preview keeps the clean look.
        let status_bar = if !preview {
            let ed = self.editing.as_ref().unwrap();
            Some(
                gpui_kit::base::h_flex()
                    .w_full()
                    .h_7()
                    .gap_2()
                    .px_2()
                    .mb_0()
                    // UI round 10 #2: no bottom rule — the tag chips and
                    // clock already read as a row; the border made the
                    // editor look boxed-in.
                    .child(
                        gpui_kit::base::h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(Icon::new(AssetIcon::Tag).xsmall().text_color(muted))
                            .children(ed.tags.iter().cloned().map(|tag| {
                                let shell_t = cx.entity().downgrade();
                                let tag_id: SharedString = format!("tag-x-{tag}").into();
                                gpui_kit::base::h_flex()
                                    .gap_1()
                                    .px_2()
                                    .rounded(px(theme::RADIUS_SELECTION))
                                    .bg(theme::material(Material::List, dark))
                                    .child(small_label(SharedString::from(tag.clone()), muted))
                                    .child(
                                        Button::new(tag_id.clone())
                                            .icon(AssetIcon::X)
                                            .ghost()
                                            .xsmall()
                                            .on_click(move |_, _window, cx| {
                                                let _ = shell_t.update(cx, |this, cx| {
                                                    this.remove_tag(tag.clone(), cx)
                                                });
                                            }),
                                    )
                            }))
                            .child(
                                Input::new(&ed.tag_input)
                                    .xsmall()
                                    .w(theme::ui(120.))
                                    .cleanable(false),
                            ),
                    )
                    .child(
                        gpui_kit::base::h_flex()
                            .gap_1()
                            .flex_none()
                            .child(Icon::new(AssetIcon::Clock).xsmall().text_color(muted))
                            .child(
                                small_label(SharedString::from(fmt_time(ed.updated_time)), muted)
                                    .text_size(theme::ui(12.)),
                            ),
                    ),
            )
        } else {
            None
        };

        let col = gpui_kit::base::v_flex()
            .flex_1()
            .min_w_0()
            .px(px(5.))
            .gap_2()
            .min_h_0()
            // UI round 10 #4: 1rem base for the editor/preview column so
            // its intrinsic text scales with the interface zoom.
            .text_size(rems(1.0))
            // Editor column ends 5px above the window bottom (issue #2).
            .pb(px(5.))
            .h_full()
            .child(title_row)
            .when_some(self.slash_panel.as_ref(), |el, p| {
                // Issue 37: 格子点击执行、hover 同步选中 —— 处理闭包在
                // slash_panel::render 内经 shell 实体回写。
                el.children(crate::slash_panel::render(
                    &content_entity,
                    p,
                    self.dark(cx),
                    self.lang,
                    cx.entity(),
                ))
            })
            .when_some(status_bar, |el, bar| el.child(bar))
            .child(body)
            .on_drop::<gpui_kit::ExternalPaths>(cx.listener(
                |this, paths: &gpui_kit::ExternalPaths, window, cx| {
                    // Issue 21 需求9: dropped image files attach to the note.
                    let imgs: Vec<std::path::PathBuf> = paths
                        .paths()
                        .iter()
                        .filter(|p| {
                            p.extension()
                                .and_then(|e| e.to_str())
                                .map(|e| {
                                    matches!(
                                        e.to_ascii_lowercase().as_str(),
                                        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg"
                                    )
                                })
                                .unwrap_or(false)
                        })
                        .cloned()
                        .collect();
                    if !imgs.is_empty() {
                        this.attach_images(imgs, window, cx);
                    }
                },
            ))
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                // 斜杠面板打开时优先消费按键（ADR-0011）。必须在
                // ⌘S/vim/配对处理之前。Enter/Tab/方向键在 kit 层是
                // 动作（Enter/IndentInline/Move*），不走 key_down ——
                // 由各自 capture_action 的面板分支执行。
                if this.slash_panel.is_some() {
                    let lang = this.lang;
                    let mut panel = this.slash_panel.clone().unwrap();
                    // Esc 关闭时把触发串 `/`+query 写回编辑器（用户
                    // 需求 3）：触发时本键已被吃掉，不回填则 `/` 无法
                    // 正常输入。backspace 到头/过滤空关闭不回填。
                    let restore = ev.keystroke.key == "escape";
                    match crate::slash_panel::key(&mut panel, ev, lang) {
                        None => {
                            this.slash_panel = None;
                            if restore {
                                let text = format!("/{}", panel.query);
                                if let Some(ed) = &this.editing {
                                    if !ed.preview {
                                        let editor = ed.content.clone();
                                        editor.update(cx, |state, cx| {
                                            let range = state.selected_range();
                                            let caret = range.start.min(range.end);
                                            state.set_selected_range(caret..caret, cx);
                                            state.replace(&text, window, cx);
                                            let end = caret + text.chars().count();
                                            state.set_selected_range(end..end, cx);
                                        });
                                    }
                                }
                            }
                        }
                        Some(false) => {}
                        Some(true) => {
                            this.slash_panel = Some(panel);
                        }
                    }
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                // ⌘S / Ctrl+S save + push (IME-safe: key_char is None for
                // cmd combos, so composition is never touched). Save marks
                // the row IsDirty=1; sync_now pushes it.
                let m = &ev.keystroke.modifiers;
                if (m.platform || m.control)
                    && !m.alt
                    && !m.shift
                    && ev.keystroke.key.eq_ignore_ascii_case("s")
                {
                    this.save_editor(cx);
                    this.sync_now(cx);
                    cx.stop_propagation();
                    return;
                }
                // Tab in the title input → focus the markdown body (issue
                // #3). Intercepted before the input's own IndentInline.
                if ev.keystroke.key == "tab" && !m.platform && !m.control && !m.alt {
                    let in_title = this
                        .editing
                        .as_ref()
                        .is_some_and(|ed| ed.title.read(cx).has_selection_focus(window, cx));
                    if in_title && !this.editing.as_ref().is_some_and(|ed| ed.preview) {
                        if let Some(ed) = &this.editing {
                            ed.content.update(cx, |state, cx| state.focus(window, cx));
                        }
                        cx.stop_propagation();
                        return;
                    }
                }
                // Vim grammar: bare keys carry no kit bindings, so this
                // capture listener is the first hook that sees them —
                // ahead of the input's own handlers and of AppKit
                // turning the key into text. Kit-bound keys (enter/
                // escape/backspace/delete) dispatch as actions and are
                // intercepted by the capture_action hooks below instead.
                if this.vim_key_down(&ev.keystroke, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                // Issue 21 需求5: markdown pair closing / fence — insert
                // mode only (vim normal/visual consumed above), IME-safe
                // (key_char present, no modifiers), kit defaults for the
                // pairs are disabled at startup.
                // 斜杠面板触发（ADR-0011）：插入态键入 `/` 且前一字符
                // 不是 `/`（避免路径/URL）→ 打开面板，吃掉本键。
                let is_slash = ev
                    .keystroke
                    .key_char
                    .as_deref()
                    .and_then(|s| s.chars().next())
                    == Some('/');
                if is_slash
                    && this.slash_panel.is_none()
                    && this.editor_insert_focused(window, cx)
                    && !this.char_before_caret_is('/', cx)
                {
                    this.slash_panel = Some(crate::slash_panel::SlashPanel::default());
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                let m2 = &ev.keystroke.modifiers;
                if !m2.platform && !m2.control && !m2.alt && !m2.shift {
                    if let Some(ch) = ev
                        .keystroke
                        .key_char
                        .as_deref()
                        .and_then(|s| s.chars().next())
                    {
                        if matches!(ch, '*' | '~' | '`' | '[' | '(')
                            && this.editor_insert_focused(window, cx)
                            && this.md_pair_key(ch, window, cx)
                        {
                            cx.stop_propagation();
                        }
                    }
                }
            }))
            // 方向键在 kit 层是 Move* 动作（key_down 看不到）——斜杠
            // 面板打开时截下来做网格导航，否则落到编辑器移动光标
            // （用户需求 2）。
            .capture_action::<MoveUp>(cx.listener(move |this, _: &MoveUp, _, cx| {
                this.slash_move("up", cx);
            }))
            .capture_action::<MoveDown>(cx.listener(move |this, _: &MoveDown, _, cx| {
                this.slash_move("down", cx);
            }))
            .capture_action::<MoveLeft>(cx.listener(move |this, _: &MoveLeft, _, cx| {
                this.slash_move("left", cx);
            }))
            .capture_action::<MoveRight>(cx.listener(move |this, _: &MoveRight, _, cx| {
                this.slash_move("right", cx);
            }))
            .capture_action::<Enter>(cx.listener(move |this, _: &Enter, window, cx| {
                // Slash panel first: Enter is an action (never reaches
                // capture_key_down), so without this branch the selected
                // command never runs (user report 1).
                if this.slash_panel.is_some() {
                    let selected = this.slash_panel.as_ref().unwrap().selected;
                    crate::slash_panel::execute(this, selected, window, cx);
                    this.slash_panel = None;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                // Normal-mode enter / cmdline execute first; insert mode
                // (or vim off) falls to the list continuation, then to
                // the kit's plain enter.
                if this.vim_action_key("enter", window, cx) {
                    cx.stop_propagation();
                    return;
                }
                if this.enter_list_continue(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action::<Escape>(cx.listener(move |this, _: &Escape, window, cx| {
                // Normal/visual escape (leave visual). Insert esc is
                // handled in vim_key_down via the fallback path.
                if this.vim_action_key("escape", window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action::<Backspace>(cx.listener(move |this, _: &Backspace, window, cx| {
                // Normal backspace moves left; cmdline backspace edits.
                if this.vim_action_key("backspace", window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action::<Delete>(cx.listener(move |this, _: &Delete, window, cx| {
                // Normal delete = x (delete char under cursor).
                if this.vim_action_key("delete", window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action::<IndentInline>(cx.listener(
                move |this, _: &IndentInline, window, cx| {
                    // Slash panel first — Tab is an action like Enter
                    // (user report 1).
                    if this.slash_panel.is_some() {
                        let selected = this.slash_panel.as_ref().unwrap().selected;
                        crate::slash_panel::execute(this, selected, window, cx);
                        this.slash_panel = None;
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                    // Issue 21 需求5: list lines indent at line start; other
                    // lines keep the kit default (2-space at cursor).
                    if this.editor_insert_focused(window, cx) && this.md_indent(false, window, cx) {
                        cx.stop_propagation();
                    }
                },
            ))
            .capture_action::<OutdentInline>(cx.listener(
                move |this, _: &OutdentInline, window, cx| {
                    if this.editor_insert_focused(window, cx) && this.md_indent(true, window, cx) {
                        cx.stop_propagation();
                    }
                },
            ));
        // Issue 21: vim status line removed — the block caret is the
        // mode indicator (ADR-0005); :w/:q still work.

        // Clear the one-frame saved flash after this render.
        if saved_flash {
            if let Some(ed) = &mut self.editing {
                ed.saved_flash = false;
            }
        }
        let _ = fg;
        pane.child(col)
    }
}

/// Measured pixel height of one notebook row: the uniform list records
/// `contents = item_h * count` in its scroll handle at layout time
/// (uniform_list.rs 359-377). Rows are `h_8()` = rems(2.0), so this is
/// 32px only when the rem size is exactly 16 — trust the measurement, not
/// the constant.
fn notebooks_row_height(shell: &AppShell, node_count: usize) -> f32 {
    let state = shell.notebooks_scroll.0.borrow();
    match &state.last_item_size {
        Some(s) => {
            let n = node_count as f32;
            let h: f32 = s.contents.height.into();
            let measured = h / n;
            // Layout may lag a frame behind a list change; fall back
            // rather than divide garbage into the drop math.
            if n > 0. && (1.0..1000.0).contains(&measured) {
                return measured;
            }
            32.
        }
        None => 32.,
    }
}

/// Notebooks list scroll offset in px, positive when scrolled down. Rows
/// live in content space, so pointer y must lose this.
fn notebooks_scroll_offset(shell: &AppShell) -> f32 {
    let state = shell.notebooks_scroll.0.borrow();
    let off: f32 = state.base_handle.offset().y.into();
    -off
}

/// epoch ms → "YYYY-MM-DD" (display only; store keeps epoch ms).
pub(crate) fn fmt_time(ms: i64) -> String {
    let (y, m, d) = crate::export::civil_from_days(ms.div_euclid(86_400_000));
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fmt_time_known_dates() {
        assert_eq!(fmt_time(0), "1970-01-01");
        assert_eq!(fmt_time(1_765_235_200_000), "2025-12-08");
        assert_eq!(fmt_time(86_399_999), "1970-01-01");
        assert_eq!(fmt_time(86_400_000), "1970-01-02");
    }

    /// ADR-0014: the follow-theme rainbow wheel must lay out at the full
    /// 18×18 box (an unsized canvas measures 0×0 and paints nothing) and
    /// paint its PathBuilder wedges without erroring.
    #[gpui_kit::test]
    fn rainbow_wheel_paints(cx: &mut gpui_kit::TestAppContext) {
        struct Wheel;
        impl Render for Wheel {
            fn render(
                &mut self,
                _: &mut Window,
                _: &mut gpui_kit::Context<Self>,
            ) -> impl IntoElement {
                gpui_kit::div()
                    .id("wheel")
                    .debug_selector(|| "wheel".into())
                    .relative()
                    .size(px(18.))
                    .child(AppShell::rainbow_wheel().absolute().size_full())
            }
        }
        let window = cx.add_window(|_, _| Wheel);
        cx.run_until_parked();
        let mut cx = gpui_kit::VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = cx
            .debug_bounds("wheel")
            .expect("wheel swatch must be laid out");
        assert_eq!(
            (bounds.size.width, bounds.size.height),
            (px(18.), px(18.)),
            "wheel must fill the 18×18 swatch box"
        );
    }

    #[test]
    fn nav_selection_compares_by_identity() {
        assert_eq!(
            NavSelection::Notebook("nb1".into()),
            NavSelection::Notebook("nb1".into())
        );
        assert_ne!(
            NavSelection::Notebook("nb1".into()),
            NavSelection::Tag("nb1".into())
        );
        assert_eq!(
            NavSelection::Tag("rust".into()),
            NavSelection::Tag("rust".into())
        );
    }

    /// Accent custom → follow must restore the theme file's own colors on
    /// kit-owned surfaces (icon buttons read tokens.accent, settings pills
    /// read button_primary). The custom branch of apply_wake_theme
    /// overwrites those fields; replaying the overlay alone — as set_accent
    /// did — left them stale on the old swatch. The fix re-applies the
    /// current mode's config first (reapply_theme_config).
    #[gpui_kit::test]
    fn accent_follow_restores_kit_surfaces(cx: &mut gpui_kit::TestAppContext) {
        let _state = crate::theme::STATE_LOCK.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("leanote-accentfollow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        cx.update(gpui_kit::init);
        let window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                true,
                Some("user1".into()),
                None,
                None,
            )
        });
        cx.run_until_parked();
        cx.background_executor.allow_parking();

        cx.update(|cx| {
            crate::theme::register(cx);
            crate::theme::select("Default");
            use gpui_kit::component::{Theme, ThemeRegistry};
            let registry = ThemeRegistry::global(cx);
            let light = registry
                .themes()
                .get(crate::theme::resolved_name(false))
                .cloned()
                .unwrap();
            let dark = registry
                .themes()
                .get(crate::theme::resolved_name(true))
                .cloned()
                .unwrap();
            Theme::update(cx, |theme| {
                theme.light_theme = light;
                theme.dark_theme = dark;
            });
            Theme::change(gpui_kit::component::ThemeMode::Light, None, cx);
        });

        let read = |cx: &mut gpui_kit::App| {
            let t = gpui_kit::component::Theme::global(cx);
            (t.colors.primary, t.colors.accent, t.colors.button_primary)
        };
        // Custom swatch: everything follows the pick.
        window
            .update(cx, |shell, _window, cx| shell.set_accent("purple", cx))
            .unwrap();
        let (p_purple, a_purple, b_purple) = cx.update(read);
        let expected = crate::theme::accent();
        assert_eq!(a_purple, expected, "custom: tokens.accent follows the pick");
        assert_eq!(
            b_purple, expected,
            "custom: button_primary follows the pick"
        );

        // Back to follow: kit surfaces must return to the theme file's
        // colors (primary from the registry; NOT the stale purple).
        window
            .update(cx, |shell, _window, cx| shell.set_accent("", cx))
            .unwrap();
        let (p_after, a_after, b_after) = cx.update(read);
        let file_primary = crate::theme_registry::theme_primary();
        assert_eq!(
            p_after, file_primary,
            "follow: primary restored from the theme file"
        );
        assert_eq!(
            a_after, file_primary,
            "follow: ghost-hover accent must be the theme primary, not the file's tint key"
        );
        assert_ne!(b_after, b_purple, "follow: pills no longer the old swatch");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ADR-0014 regression: switching themes in the SAME appearance mode
    /// must restyle immediately. `Theme::update` runs with
    /// reload_mode=false, which re-applies a config only when the MODE
    /// changed — a plain config swap left the old colors live until the
    /// user flipped light/dark. set_ui_theme must apply the current
    /// mode's config explicitly.
    #[gpui_kit::test]
    fn set_ui_theme_restyles_without_mode_flip(cx: &mut gpui_kit::TestAppContext) {
        let _state = crate::theme::STATE_LOCK.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("leanote-themeswitch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        cx.update(gpui_kit::init);
        let window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                true,
                Some("user1".into()),
                None,
                None,
            )
        });
        cx.run_until_parked();
        cx.background_executor.allow_parking();

        // Boot sequence (main.rs): register bundled themes, pick Navop,
        // install the pair. Without registration every registry lookup
        // in set_ui_theme misses and falls to kit defaults.
        cx.update(|cx| {
            crate::theme::register(cx);
            crate::theme::select("Default");
            use gpui_kit::component::{Theme, ThemeRegistry};
            let registry = ThemeRegistry::global(cx);
            let light = registry
                .themes()
                .get(crate::theme::resolved_name(false))
                .cloned()
                .unwrap();
            let dark = registry
                .themes()
                .get(crate::theme::resolved_name(true))
                .cloned()
                .unwrap();
            Theme::update(cx, |theme| {
                theme.light_theme = light;
                theme.dark_theme = dark;
            });
            Theme::change(gpui_kit::component::ThemeMode::Light, None, cx);
        });
        // Light mode (test default); Navop Light vs Gruvbox Light sidebars
        // differ, and apply_wake_theme never overwrites colors.sidebar.
        let sidebar =
            |cx: &mut gpui_kit::App| gpui_kit::component::Theme::global(cx).colors.sidebar;
        let before = cx.update(sidebar);
        window
            .update(cx, |shell, _window, cx| shell.set_ui_theme("Gruvbox", cx))
            .unwrap();
        let after = cx.update(sidebar);
        assert_ne!(
            before, after,
            "same-mode theme switch must restyle without an appearance flip"
        );
        assert_eq!(
            cx.update(|cx| gpui_kit::component::Theme::global(cx)
                .highlight_theme
                .name
                .clone()),
            "Gruvbox Light",
            "syntax highlight must follow the switched theme"
        );
        // Mode flip after the switch: dark must resolve to Gruvbox Dark
        // (the newly installed pair), not a stale default.
        window
            .update(cx, |shell, _window, cx| shell.set_appearance(2, cx))
            .unwrap();
        assert_eq!(
            cx.update(|cx| gpui_kit::component::Theme::global(cx)
                .highlight_theme
                .name
                .clone()),
            "Gruvbox Dark"
        );
        // Radii follow the theme: Matrix squares them off (0), Gruvbox
        // (no radius keys) gets the app panel radius. Switch back and
        // forth to prove BOTH directions restyle.
        window
            .update(cx, |shell, _window, cx| shell.set_ui_theme("Matrix", cx))
            .unwrap();
        assert_eq!(
            cx.update(|cx| gpui_kit::component::Theme::global(cx).radius_lg),
            px(0.),
            "Matrix (radius.lg = 0) must square off large radii"
        );
        window
            .update(cx, |shell, _window, cx| shell.set_ui_theme("Gruvbox", cx))
            .unwrap();
        assert_eq!(
            cx.update(|cx| gpui_kit::component::Theme::global(cx).radius_lg),
            px(crate::theme::RADIUS_PANEL),
            "leaving Matrix must restore rounded radii"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// ADR-0014 regression: a single-mode theme persisted across restart
    /// (boot resolution) and a single → single switch both restyle. The
    /// settings-dialog subscriber once mapped Confirm payloads through the
    /// items captured at dialog-open time, so a pick from the appearance-
    /// filtered rebuilt list (Matrix, Kibble, Catppuccin…) silently
    /// no-opped — paired labels exist in every filtered list, singles do
    /// not. The payload is applied verbatim now; this pins the underlying
    /// apply path for both directions.
    #[gpui_kit::test]
    fn boot_and_switch_single_mode_theme(cx: &mut gpui_kit::TestAppContext) {
        let _state = crate::theme::STATE_LOCK.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("leanote-bootsingle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("prefs.json"),
            r#"{"appearance":"Dark","ui_theme":"Matrix","accent":"","lang":"Follow","vim_default":true,"recents":[]}"#,
        )
        .unwrap();
        cx.update(gpui_kit::init);
        let window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                true,
                Some("user1".into()),
                None,
                None,
            )
        });
        cx.run_until_parked();
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            let prefs = crate::prefs::Prefs::load(&dir);
            crate::theme::register(cx);
            crate::theme::select(&prefs.ui_theme);
            use gpui_kit::component::{Theme, ThemeRegistry};
            let registry = ThemeRegistry::global(cx);
            let light = registry
                .themes()
                .get(crate::theme::resolved_name(false))
                .cloned()
                .unwrap();
            let dark = registry
                .themes()
                .get(crate::theme::resolved_name(true))
                .cloned()
                .unwrap();
            Theme::update(cx, |theme| {
                theme.light_theme = light;
                theme.dark_theme = dark;
            });
            cx.set_window_appearance(Some(gpui_kit::WindowAppearance::Dark));
            Theme::change(gpui_kit::component::ThemeMode::Dark, None, cx);
            crate::theme::set_accent(&prefs.accent);
            let zoom = prefs.zoom;
            let font = prefs.font.clone();
            let es = prefs.editor_font_size.clone();
            Theme::update(cx, move |theme| {
                crate::apply_wake_theme(theme, &font, &es, zoom)
            });
        });
        // Boot with Matrix persisted must land on Matrix.
        let hl = cx.update(|cx| {
            gpui_kit::component::Theme::global(cx)
                .highlight_theme
                .name
                .clone()
        });
        assert_eq!(hl, "Matrix", "boot with ui_theme=Matrix must apply Matrix");

        // Single → single switch (Kibble after Matrix boot) must restyle
        // both the kit surfaces and the app-pane material.
        let sidebar_before = cx.update(|cx| gpui_kit::component::Theme::global(cx).colors.sidebar);
        window
            .update(cx, |s, _w, cx| s.set_ui_theme("Kibble", cx))
            .unwrap();
        let (hl2, bg2) = cx.update(|cx| {
            let t = gpui_kit::component::Theme::global(cx);
            (t.highlight_theme.name.clone(), t.colors.sidebar)
        });
        assert_eq!(hl2, "Kibble");
        assert_ne!(bg2, sidebar_before, "Kibble must repaint the sidebar");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Sync UX regression: (1) an in-flight sync's completion must survive
    /// unrelated `_task` writes — autosave/export/image-save used to drop
    /// the task, so the pull landed in the DB but the notify never fired
    /// and the open reader showed stale text until the user switched
    /// notes; (2) the spinner lifecycle (`syncing` true → false) that
    /// drives the footer's spinning sync icon.
    #[gpui_kit::test]
    fn sync_completion_survives_task_overwrite_and_refreshes_note(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use leanote_fakeserver::FakeServer;
        use serde_json::json;

        // Fake server on its own thread + runtime (same shape as main.rs
        // boot_fake_server); the handle is Arc-shared so the test can
        // mutate the "server side" afterwards.
        let (tx, rx) = std::sync::mpsc::channel::<FakeServer>();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().expect("tokio rt");
            rt.block_on(async {
                let srv = leanote_fakeserver::start().await;
                srv.set_sync_usn(1);
                srv.set_notebooks(vec![json!({
                    "NotebookId":"nb1","Title":"Inbox","Seq":1,"ParentNotebookId":"",
                    "IsDeleted":false,"Usn":1,
                    "CreatedTime":"2026-01-01T00:00:00Z","UpdatedTime":"2026-01-01T00:00:00Z"
                })]);
                srv.set_notes(vec![json!({
                    "NoteId":"n1","Title":"Note","NotebookId":"nb1","Usn":1,
                    "IsDeleted":false,"IsTrash":false,"IsMarkdown":true,"Tags":"[]",
                    "CreatedTime":"2026-01-01T00:00:00Z","UpdatedTime":"2026-01-01T00:00:00Z"
                })]);
                srv.set_contents(
                    [("n1".to_string(), json!("old body"))]
                        .into_iter()
                        .collect(),
                );
                srv.set_tags(vec![]);
                tx.send(srv.clone()).unwrap();
                std::future::pending::<()>().await
            });
        });
        let srv = rx.recv().unwrap();

        let dir = std::env::temp_dir().join(format!("leanote-syncrefresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Signed-in state, seeded by a first full sync (outside the UI).
        let store = leanote_core::Store::open(dir.clone(), "user1".into()).unwrap();
        let acct = Api::login(
            &srv.url(),
            leanote_fakeserver::EMAIL,
            leanote_fakeserver::PWD,
            &store,
        )
        .unwrap();
        leanote_core::sync::full_sync(&Api::for_account(&acct), &store, &NoProgress).unwrap();

        cx.update(gpui_kit::init);
        let note_id = leanote_core::Id("n1".into());
        let window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                true,
                Some("user1".into()),
                None,
                None,
            )
        });
        // The note is open in the reader.
        window
            .update(cx, |shell, window, cx| {
                shell.select_note(note_id.clone(), window, cx);
                // Single click opens the editor's rendered preview.
                assert!(shell
                    .editing
                    .as_ref()
                    .is_some_and(|ed| ed.preview && ed.note_id == note_id));
                let n = shell
                    .store()
                    .unwrap()
                    .get_note_any(&note_id)
                    .unwrap()
                    .unwrap();
                assert_eq!(n.content, "old body");
            })
            .unwrap();

        // Server-side edit arrives (another client changed the note).
        srv.set_contents(
            [("n1".to_string(), json!("new body from server"))]
                .into_iter()
                .collect(),
        );
        srv.set_notes(vec![json!({
            "NoteId":"n1","Title":"Note","NotebookId":"nb1","Usn":2,
            "IsDeleted":false,"IsTrash":false,"IsMarkdown":true,"Tags":"[]",
            "CreatedTime":"2026-01-01T00:00:00Z","UpdatedTime":"2026-01-02T00:00:00Z"
        })]);
        srv.set_sync_usn(2);

        // Sync, then immediately clobber `_task` the way an autosave
        // timer / export panel does — the old single-slot bug.
        window
            .update(cx, |shell, _window, cx| {
                shell.sync_now(cx);
                assert!(shell.syncing, "spinner state must be on while syncing");
                shell._task = None; // what schedule_autosave/export used to do
            })
            .unwrap();
        cx.run_until_parked();

        window
            .update(cx, |shell, _window, _cx| {
                assert!(!shell.syncing, "spinner must stop after completion");
                assert!(
                    matches!(shell.sync_status, Some(Ok(_))),
                    "completion must run despite the _task overwrite — it is \
                     the notify that repaints the open reader"
                );
                // The reader re-reads this exact row every frame.
                let n = shell
                    .store()
                    .unwrap()
                    .get_note_any(&note_id)
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    n.content, "new body from server",
                    "pulled content must be what the reader renders"
                );
            })
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }
    /// End-to-end vim pipeline check: real AppShell view rendered in a test
    /// window, keystrokes dispatched through the full gpui pipeline (bindings
    /// → actions → key listeners), asserting against the real editor buffer.

    #[gpui_kit::test]
    fn vim_pipeline_moves_cursor_and_inserts(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("leanote-vimtest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = leanote_core::Store::open(dir.clone(), "user1".to_string()).unwrap();
        let note = store
            .add_note(leanote_core::NewNote {
                title: "t".into(),
                content: "hello world".into(),
                tags: vec![],
                notebook_title: "nb".into(),
                is_markdown: true,
            })
            .unwrap();

        cx.update(gpui_kit::init);
        let window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                true,
                Some("user1".into()),
                None,
                None,
            )
        });
        let shell_entity = window.entity(cx).unwrap();
        let note_id = note.note_id.clone();

        // Select + open the editor (as a double-click on the row does).
        window
            .update(cx, |shell, window, cx| {
                shell.select_note(note_id, window, cx);
                shell.start_editing(window, cx, true);
            })
            .unwrap();
        cx.run_until_parked();
        // The focused editor's blink cursor is an endless timer loop;
        // without this, run_until_parked spins forever on fake clocks.
        cx.background_executor.allow_parking();

        let mut cx = gpui_kit::VisualTestContext::from_window(window.into(), cx);
        // Lay out the real root so the column's capture hooks exist in the
        // rendered dispatch tree.
        cx.update(|window, cx| window.draw(cx).clear(cx));

        let content = shell_entity.read_with(&cx, |shell, _| {
            shell.editing.as_ref().unwrap().content.clone()
        });
        cx.update(|window, cx| {
            assert!(
                content.read(cx).has_selection_focus(window, cx),
                "editor must hold focus after select_note"
            );
            assert_eq!(content.read(cx).value(), "hello world");
        });
        // ADR-0005: a fresh editor session starts in normal mode with the
        // native block caret — collapsed selection + block flag set.
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).selected_range(),
                0..0,
                "normal mode must not select anything (native block caret)"
            );
            assert!(
                content.read(cx).block_cursor(),
                "normal mode must paint the block caret"
            );
        });
        // Normal-mode "l" moves right without typing — driven through
        // the REAL dispatch path (dispatch_keystroke → dispatch_event →
        // capture listeners), so the capture wiring itself is under
        // test. Without the capture listener, "l" would type into the
        // buffer.
        cx.simulate_keystrokes("l");
        cx.update(|_, cx| {
            let range = content.read(cx).selected_range();
            assert_eq!(range, 1..1, "vim l moves the collapsed caret");
        });
        // "^" jumps to the first non-blank char ("hello world": col 0),
        // driven through the real dispatch chain (shifted symbol).
        cx.simulate_keystrokes("^");
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).selected_range(),
                0..0,
                "^ must land on the first non-blank char"
            );
        });
        cx.simulate_keystrokes("l"); // restore caret at col 1
        cx.update(|_, cx| {
            assert_eq!(content.read(cx).selected_range(), 1..1);
        });
        // "i" + typing inserts at cursor; escape returns to normal.
        cx.simulate_keystrokes("i");
        cx.update(|_, cx| {
            assert!(
                !content.read(cx).block_cursor(),
                "insert mode must use the thin caret"
            );
        });
        cx.simulate_input("X");
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).selected_range(),
                2..2,
                "esc from insert must return the collapsed normal caret"
            );
            assert!(content.read(cx).block_cursor());
        });
        cx.simulate_keystrokes("x");
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "hXllo world",
                "i→type→esc→x pipeline"
            );
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Slash panel end-to-end: `/` opens the panel (key never lands in the
    /// buffer), filter narrows, Enter executes at the caret — no phantom
    /// deletion before it (user report 3).
    #[gpui_kit::test]
    fn slash_panel_inserts_at_caret(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("leanote-slashtest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = leanote_core::Store::open(dir.clone(), "user1".to_string()).unwrap();
        let note = store
            .add_note(leanote_core::NewNote {
                title: "t".into(),
                content: "line one\nline two".into(),
                tags: vec![],
                notebook_title: "nb".into(),
                is_markdown: true,
            })
            .unwrap();

        cx.update(gpui_kit::init);
        let window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                true,
                Some("user1".into()),
                None,
                None,
            )
        });
        let shell_entity = window.entity(cx).unwrap();
        let note_id = note.note_id.clone();
        window
            .update(cx, |shell, window, cx| {
                shell.select_note(note_id, window, cx);
                shell.start_editing(window, cx, true);
                if shell.vim_enabled {
                    shell.vim_enabled = false;
                    shell.vim.reset();
                }
            })
            .unwrap();
        cx.run_until_parked();
        cx.background_executor.allow_parking();
        let mut cx = gpui_kit::VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let content = shell_entity.read_with(&cx, |shell, _| {
            shell.editing.as_ref().unwrap().content.clone()
        });

        // Caret on line 2, mid-line; the `/` + filter never enter the buffer.
        cx.update(|_, cx| {
            content.update(cx, |s, cx| s.set_selected_range(14..14, cx));
        });
        cx.simulate_keystrokes("/");
        cx.update(|_, cx| {
            assert!(
                shell_entity.read(cx).slash_panel.is_some(),
                "`/` opens the panel"
            );
            assert_eq!(content.read(cx).value(), "line one\nline two");
        });
        // Filter to the heading command, then run it.
        cx.simulate_keystrokes("h e a d enter");
        cx.update(|_, cx| {
            let shell = shell_entity.read(cx);
            assert!(shell.slash_panel.is_none(), "panel closes on execute");
            drop(shell);
            assert_eq!(
                content.read(cx).value(),
                "line one\nline # two",
                "command inserts at the caret without deleting before it"
            );
            let r = content.read(cx).selected_range();
            assert_eq!(r, 16..16, "caret after the inserted prefix");
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Execution-level coverage for the bugs the direct-execution rewrite
    /// fixed: dd leaves no blank line, yy+p pastes a line below, $ lands
    /// on the last char of the current line (not the next), visual
    /// motions extend the selection.
    #[gpui_kit::test]
    fn vim_exec_line_ops_dollar_visual(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("leanote-vimexec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = leanote_core::Store::open(dir.clone(), "user1".to_string()).unwrap();
        let note = store
            .add_note(leanote_core::NewNote {
                title: "t".into(),
                content: "one\ntwo\nthree".into(),
                tags: vec![],
                notebook_title: "nb".into(),
                is_markdown: true,
            })
            .unwrap();

        cx.update(gpui_kit::init);
        let window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                true,
                Some("user1".into()),
                None,
                None,
            )
        });
        let shell_entity = window.entity(cx).unwrap();
        let note_id = note.note_id.clone();
        window
            .update(cx, |shell, window, cx| {
                shell.select_note(note_id, window, cx);
                shell.start_editing(window, cx, true);
            })
            .unwrap();
        cx.run_until_parked();
        cx.background_executor.allow_parking();
        let mut cx = gpui_kit::VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let content = shell_entity.read_with(&cx, |shell, _| {
            shell.editing.as_ref().unwrap().content.clone()
        });

        // dd on the middle line eats its newline (no blank line left).
        let key = |s: &'static str| gpui_kit::Keystroke::parse(s).unwrap();
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.vim_key_down(&key("j"), window, cx); // to line 2
                shell.vim_key_down(&key("d"), window, cx);
                shell.vim_key_down(&key("d"), window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "one\nthree",
                "dd must remove the whole line and its newline"
            );
        });

        // yy on line 1 then p pastes it below line 1.
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                // After dd the caret sits on "three"; move to line 1 so
                // yy grabs "one".
                shell.vim_key_down(&key("k"), window, cx);
                shell.vim_key_down(&key("y"), window, cx);
                shell.vim_key_down(&key("y"), window, cx);
                shell.vim_key_down(&key("p"), window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "one\none\nthree",
                "yy then p must insert the line below"
            );
        });

        // $ stays on the current line's last char ("one" line: caret at
        // the 'e', offset 2 — not at the line-end boundary 3).
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.vim_key_down(&key("k"), window, cx); // up to line 1
                shell.vim_key_down(&key("$"), window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).selected_range(),
                2..2,
                "$ must rest collapsed on the line's last char"
            );
        });

        // v + ll from the caret on "e" extends over the newline; yank
        // captures "e\no" (vim selects across the line break).
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.vim_key_down(&key("v"), window, cx);
                shell.vim_key_down(&key("l"), window, cx);
                shell.vim_key_down(&key("l"), window, cx);
                shell.vim_key_down(&key("y"), window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "one\none\nthree",
                "visual yank must not change the text"
            );
            let shell = shell_entity.read(cx);
            assert_eq!(
                shell.vim.register.as_deref(),
                Some("e\no"),
                "visual yank captures the extended selection"
            );
        });

        // Empty-line block caret (ADR-0005): the selection covers the
        // `\n` itself — the kit paints a selected newline as a
        // one-space cell, which is the block caret there. Replacing the
        // buffer with a leading indented line + empty line.
        cx.update(|window, cx| {
            content.update(cx, |state, cx| state.replace_all("  ab\n\ncd", window, cx))
        });
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                // 0 → line start ("0"), then ^: col 2.
                shell.vim_key_down(&key("0"), window, cx);
                shell.vim_key_down(&key("^"), window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).selected_range(),
                2..2,
                "^ must land on the first non-blank char of an indented line"
            );
            assert!(content.read(cx).block_cursor());
        });
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.vim_key_down(&key("j"), window, cx); // to the empty line
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).selected_range(),
                5..5,
                "empty-line caret is collapsed; the block is painted by the kit"
            );
            assert!(content.read(cx).block_cursor());
        });
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.vim_key_down(&key("x"), window, cx); // no-op on an empty line
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "  ab\n\ncd",
                "x on an empty line must not join lines"
            );
            assert_eq!(
                content.read(cx).selected_range(),
                5..5,
                "x on an empty line keeps the collapsed caret"
            );
            assert!(content.read(cx).block_cursor());
        });

        // D: delete to line end (caret col 2 → rest "").
        cx.update(|window, cx| {
            content.update(cx, |state, cx| {
                state.replace_all("para1\n\npara2 line\n", window, cx)
            })
        });
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.vim_key_down(&key("l"), window, cx); // caret on 'a' (offset 1)
                shell.vim_key_down(&key("l"), window, cx); // caret on 'r' (offset 2)
                shell.vim_key_down(&key("D"), window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "pa\n\npara2 line\n",
                "D deletes from the caret to the line end"
            );
            assert_eq!(content.read(cx).selected_range(), 2..2);
        });

        // r{char}: replace the char under the caret, stay in normal with
        // the block caret on the new char; no-op at the line end.
        cx.update(|window, cx| {
            content.update(cx, |state, cx| {
                state.replace_all("hello\n", window, cx)
            })
        });
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.vim_key_down(&key("l"), window, cx); // caret on 'e' (offset 1)
                shell.vim_key_down(&key("r"), window, cx);
                shell.vim_key_down(&key("Z"), window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "hZllo\n",
                "r replaces the char under the caret"
            );
            assert_eq!(content.read(cx).selected_range(), 1..1);
            assert!(content.read(cx).block_cursor());
        });
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.vim_key_down(&key("$"), window, cx); // block on 'o'
                shell.vim_key_down(&key("r"), window, cx);
                shell.vim_key_down(&key("X"), window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "hZllX\n",
                "r at the line end replaces the last char ($ rests the block on it)"
            );
        });

        // I / A: insert at the first non-blank char / after the line's
        // last char. Indented line 1 exercises the non-blank skip; the
        // caret checks the entry offsets before anything is typed.
        cx.update(|window, cx| {
            content.update(cx, |state, cx| {
                state.replace_all("  foo\n  bar", window, cx)
            })
        });
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.vim_key_down(&key("I"), window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).selected_range(),
                2..2,
                "I enters insert at the first non-blank char"
            );
            assert!(!content.read(cx).block_cursor(), "I switches to insert");
        });
        cx.simulate_input("X");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "  Xfoo\n  bar",
                "I types at the first non-blank char"
            );
        });
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.vim_key_down(&key("A"), window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).selected_range(),
                6..6,
                "A enters insert after the line's last char"
            );
        });
        cx.simulate_input("!");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "  Xfoo!\n  bar",
                "A types at the line end"
            );
        });

        // { / }: paragraph jumps between blank-line boundaries.
        cx.update(|window, cx| {
            content.update(cx, |state, cx| {
                state.replace_all("aa\nbb\n\ncc\ndd\n\nee", window, cx)
            });
        });
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.vim_key_down(&key("g"), window, cx); // g then g: doc start
                shell.vim_key_down(&key("g"), window, cx);
                shell.vim_key_down(&key("}"), window, cx); // → blank line (row 2)
                shell.vim_key_down(&key("}"), window, cx); // → blank line (row 5)
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            // "aa\nbb\n\ncc\ndd\n\nee": blank rows are 2 and 5.
            assert_eq!(
                content.read(cx).selected_range(),
                13..13,
                "}} lands on the second blank line's start"
            );
        });
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.vim_key_down(&key("{"), window, cx); // → blank row 2
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).selected_range(),
                6..6,
                "{{ returns to the previous blank line's start"
            );
        });

        // d}: operator + paragraph motion deletes to the boundary.
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.vim_key_down(&key("d"), window, cx);
                shell.vim_key_down(&key("}"), window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "aa\nbb\n\nee",
                "d}} deletes caret..next blank line start"
            );
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Round 34: `V` linewise visual — select whole lines, j/k extend by
    /// line, `d` eats lines (no blank residue), `y`+`p` pastes lines.
    #[gpui_kit::test]
    fn vim_visual_line_selects_edits(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("leanote-vline-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = leanote_core::Store::open(dir.clone(), "user1".to_string()).unwrap();
        let note = store
            .add_note(leanote_core::NewNote {
                title: "t".into(),
                content: "one\ntwo\nthree\nfour".into(),
                tags: vec![],
                notebook_title: "nb".into(),
                is_markdown: true,
            })
            .unwrap();

        cx.update(gpui_kit::init);
        let window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                true,
                Some("user1".into()),
                None,
                None,
            )
        });
        let shell_entity = window.entity(cx).unwrap();
        let note_id = note.note_id.clone();
        window
            .update(cx, |shell, window, cx| {
                shell.select_note(note_id, window, cx);
                shell.start_editing(window, cx, true);
            })
            .unwrap();
        cx.run_until_parked();
        cx.background_executor.allow_parking();
        let mut cx = gpui_kit::VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let content = shell_entity.read_with(&cx, |shell, _| {
            shell.editing.as_ref().unwrap().content.clone()
        });
        let key = |s: &'static str| gpui_kit::Keystroke::parse(s).unwrap();

        // V on line 1 selects the whole line (0..4 incl. `\n`).
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.vim_key_down(&key("V"), window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).selected_range(),
                0..4,
                "V must select the whole current line"
            );
        });

        // j extends by whole lines: rows 0..=1 → "one\ntwo\n" = 0..8.
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.vim_key_down(&key("j"), window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).selected_range(),
                0..8,
                "V+j must extend by whole lines"
            );
        });

        // y yanks the two lines linewise; p pastes them below row 1.
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.vim_key_down(&key("y"), window, cx);
                shell.vim_key_down(&key("p"), window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "one\ntwo\none\ntwo\nthree\nfour",
                "V yank+p must paste whole lines"
            );
        });

        // From row 2, jj lands on row 4 ("three"); V selects it, j extends
        // to row 5, d removes rows 4..=5 — no blank residue.
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.vim_key_down(&key("j"), window, cx);
                shell.vim_key_down(&key("j"), window, cx);
                shell.vim_key_down(&key("V"), window, cx);
                shell.vim_key_down(&key("j"), window, cx);
                shell.vim_key_down(&key("d"), window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "one\ntwo\none\ntwo",
                "V d must remove whole lines cleanly"
            );
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Counted normal/visual commands (`2dd`, `d2d`, `2yy`, `2cc`, `dj`, `d2j`,
    /// `dk`, `dG`, `dgg`, `2dw`/`d2w`/`2de`/`2db`/`2dh`/`2dl`, `2D`, `3x`,
    /// `3rX`, `2p`, `3j`/`10j`/`2k`/`5G`/`1G`/`2gg`/`2$`, `V` + `2k` + `d` + `p`).
    #[gpui_kit::test]
    fn vim_counts_and_linewise_ops(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("leanote-vimcnt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = leanote_core::Store::open(dir.clone(), "user1".to_string()).unwrap();
        let note = store
            .add_note(leanote_core::NewNote {
                title: "t".into(),
                content: "l1\nl2\nl3\nl4\nl5\n".into(),
                tags: vec![],
                notebook_title: "nb".into(),
                is_markdown: true,
            })
            .unwrap();

        cx.update(gpui_kit::init);
        let window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                true,
                Some("user1".into()),
                None,
                None,
            )
        });
        let shell_entity = window.entity(cx).unwrap();
        let note_id = note.note_id.clone();
        window
            .update(cx, |shell, window, cx| {
                shell.select_note(note_id, window, cx);
                shell.start_editing(window, cx, true);
            })
            .unwrap();
        cx.run_until_parked();
        cx.background_executor.allow_parking();
        let mut cx = gpui_kit::VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let content = shell_entity.read_with(&cx, |shell, _| {
            shell.editing.as_ref().unwrap().content.clone()
        });
        let key = |s: &'static str| gpui_kit::Keystroke::parse(s).unwrap();
        let send = |cx: &mut gpui_kit::VisualTestContext, keys: &[&'static str]| {
            cx.update(|window, cx| {
                shell_entity.update(cx, |shell, cx| {
                    for k in keys {
                        shell.vim_key_down(&key(k), window, cx);
                    }
                });
            });
            cx.run_until_parked();
        };
        let reset = |cx: &mut gpui_kit::VisualTestContext, text: &str| {
            cx.update(|window, cx| {
                content.update(cx, |state, cx| state.replace_all(text, window, cx));
                shell_entity.update(cx, |shell, cx| {
                    shell.vim.reset();
                    content.update(cx, |state, cx| {
                        state.set_block_cursor(true, cx);
                        state.set_selected_range(0..0, cx);
                    });
                });
            });
            cx.run_until_parked();
        };

        // 2dd on buffer with trailing newline deletes 2 full lines cleanly.
        send(&mut cx, &["2", "d", "d"]);
        cx.update(|_, cx| {
            assert_eq!(content.read(cx).value(), "l3\nl4\nl5\n");
            assert_eq!(shell_entity.read(cx).vim.register.as_deref(), Some("l1\nl2"));
            assert_eq!(content.read(cx).selected_range(), 0..0);
        });

        // d2d deletes next 2 lines (`l3\nl4\n`).
        send(&mut cx, &["d", "2", "d"]);
        cx.update(|_, cx| {
            assert_eq!(content.read(cx).value(), "l5\n");
            assert_eq!(shell_entity.read(cx).vim.register.as_deref(), Some("l3\nl4"));
        });

        // 2dd on last 2 lines (no trailing newline) eats preceding `\n` and rests on row 0.
        reset(&mut cx, "one\ntwo\nthree");
        send(&mut cx, &["j", "2", "d", "d"]);
        cx.update(|_, cx| {
            assert_eq!(content.read(cx).value(), "one");
            assert_eq!(content.read(cx).selected_range(), 0..0);
        });

        // 2yy + 2p pastes 2 lines twice below line 1.
        reset(&mut cx, "a\nb\nc");
        send(&mut cx, &["2", "y", "y", "2", "p"]);
        cx.update(|_, cx| {
            assert_eq!(content.read(cx).value(), "a\na\nb\na\nb\nb\nc");
        });

        // 2cc clears 2 lines into 1 empty line, enters insert with thin caret.
        reset(&mut cx, "a\nb\nc");
        send(&mut cx, &["2", "c", "c"]);
        cx.update(|_, cx| {
            assert_eq!(content.read(cx).value(), "\nc");
            assert_eq!(shell_entity.read(cx).vim.mode, crate::vim::VimMode::Insert);
            assert!(!content.read(cx).block_cursor());
            assert_eq!(content.read(cx).selected_range(), 0..0);
        });

        // dj / d2j / dk / dG / dgg linewise operator+motion.
        reset(&mut cx, "1\n2\n3\n4\n5");
        send(&mut cx, &["d", "2", "j"]); // deletes lines 1..=3
        cx.update(|_, cx| assert_eq!(content.read(cx).value(), "4\n5"));
        reset(&mut cx, "1\n2\n3\n4");
        send(&mut cx, &["G", "d", "k"]); // from line 4, deletes 3 & 4
        cx.update(|_, cx| assert_eq!(content.read(cx).value(), "1\n2"));
        reset(&mut cx, "1\n2\n3\n4");
        send(&mut cx, &["2", "G", "d", "G"]); // from line 2 to end
        cx.update(|_, cx| assert_eq!(content.read(cx).value(), "1"));
        reset(&mut cx, "1\n2\n3\n4");
        send(&mut cx, &["3", "g", "g", "d", "g", "g"]); // from line 3 to start
        cx.update(|_, cx| assert_eq!(content.read(cx).value(), "4"));

        // 2dw / d2w / 2de / 2db / 2dh / 2dl / 2D / 3x / 3rX
        reset(&mut cx, "one two three\nfour");
        send(&mut cx, &["2", "d", "w"]);
        cx.update(|_, cx| assert_eq!(content.read(cx).value(), "three\nfour"));

        reset(&mut cx, "one two\nthree");
        send(&mut cx, &["d", "2", "w"]); // must not eat `\n`
        cx.update(|_, cx| assert_eq!(content.read(cx).value(), "\nthree"));

        reset(&mut cx, "one two three");
        send(&mut cx, &["2", "w", "2", "d", "b"]);
        cx.update(|_, cx| assert_eq!(content.read(cx).value(), "three"));

        reset(&mut cx, "abcdef");
        send(&mut cx, &["3", "l", "2", "d", "h"]);
        cx.update(|_, cx| assert_eq!(content.read(cx).value(), "adef"));

        reset(&mut cx, "abcdef\nghi");
        send(&mut cx, &["3", "x"]);
        cx.update(|_, cx| assert_eq!(content.read(cx).value(), "def\nghi"));

        reset(&mut cx, "abc\ndef\nghi");
        send(&mut cx, &["l", "2", "D"]);
        cx.update(|_, cx| assert_eq!(content.read(cx).value(), "a\nghi"));

        reset(&mut cx, "hello\nworld");
        send(&mut cx, &["l", "3", "r", "X"]);
        cx.update(|_, cx| {
            assert_eq!(content.read(cx).value(), "hXXXo\nworld");
            assert_eq!(content.read(cx).selected_range(), 3..3);
        });

        // V + 2k upward linewise extension + d + p (clean register, no extra blank line).
        reset(&mut cx, "l1\nl2\nl3\nl4");
        send(&mut cx, &["G", "V", "2", "k", "d"]);
        cx.update(|_, cx| {
            assert_eq!(content.read(cx).value(), "l1");
            assert_eq!(
                shell_entity.read(cx).vim.register.as_deref(),
                Some("l2\nl3\nl4")
            );
        });
        send(&mut cx, &["p"]);
        cx.update(|_, cx| assert_eq!(content.read(cx).value(), "l1\nl2\nl3\nl4"));

        // 2V selects 2 lines immediately.
        reset(&mut cx, "l1\nl2\nl3");
        send(&mut cx, &["2", "V", "d"]);
        cx.update(|_, cx| assert_eq!(content.read(cx).value(), "l3"));

        // 1G jumps to line 1, 2$ jumps to end of line 2.
        reset(&mut cx, "aa\nbbb\ncc");
        send(&mut cx, &["G", "1", "G", "2", "$"]);
        cx.update(|_, cx| assert_eq!(content.read(cx).selected_range(), 5..5));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Issue 21 需求4/5: Enter list continuation and pair closing,
    /// driven through the real dispatch chain (capture hooks in the
    /// rendered editor column).
    #[gpui_kit::test]
    fn markdown_input_enter_pairs(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("leanote-mdtest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = leanote_core::Store::open(dir.clone(), "user1".to_string()).unwrap();
        let note = store
            .add_note(leanote_core::NewNote {
                title: "t".into(),
                content: "1. one\n- [ ] task".into(),
                tags: vec![],
                notebook_title: "nb".into(),
                is_markdown: true,
            })
            .unwrap();

        cx.update(gpui_kit::init);
        let window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                true, // signed in: render the shell, not auth
                Some("user1".into()),
                None,
                None,
            )
        });
        let shell_entity = window.entity(cx).unwrap();
        let note_id = note.note_id.clone();
        window
            .update(cx, |shell, window, cx| {
                shell.select_note(note_id, window, cx);
                shell.start_editing(window, cx, true);
                // prefs default has vim on; turn it off for this test so
                // insert assists are active from the first keystroke.
                if shell.vim_enabled {
                    shell.vim_enabled = false;
                    shell.vim.reset();
                }
            })
            .unwrap();
        cx.run_until_parked();
        cx.background_executor.allow_parking();
        let mut cx = gpui_kit::VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let content = shell_entity.read_with(&cx, |shell, _| {
            shell.editing.as_ref().unwrap().content.clone()
        });

        // End of line 1 ("1. one") → Enter continues to "2. ".
        cx.update(|_, cx| {
            content.update(cx, |s, cx| s.set_selected_range(6..6, cx));
        });
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "1. one\n2. \n- [ ] task",
                "ordered list continues with the next number"
            );
        });
        // Empty item Enter drops the marker (ends the list).
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "1. one\n\n- [ ] task",
                "empty item enter clears the prefix"
            );
        });
        // Move to the end of the task line; Enter continues "- [ ]".
        cx.update(|_, cx| {
            content.update(cx, |s, cx| s.set_selected_range(18..18, cx));
        });
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "1. one\n\n- [ ] task\n- [ ] ",
                "task checkbox continues unchecked"
            );
        });
        // Pair closing: `[` inserts `[]` with the caret between.
        cx.simulate_keystrokes("[");
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "1. one\n\n- [ ] task\n- [ ] []",
                "open bracket closes itself"
            );
            let r = content.read(cx).selected_range();
            assert_eq!(r, r.start..r.start, "collapsed caret between the pair");
        });

        // Tab on a list line indents the line start by two spaces.
        cx.update(|_, cx| {
            content.update(cx, |s, cx| s.set_selected_range(0..0, cx));
        });
        cx.simulate_keystrokes("tab");
        cx.update(|_, cx| {
            assert_eq!(
                content.read(cx).value(),
                "  1. one\n\n- [ ] task\n- [ ] []",
                "tab indents the list line start"
            );
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Issue 21 需求10: ⌘T toggles the full-window preview state.
    #[gpui_kit::test]
    fn full_preview_toggles(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("leanote-fptest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A distinctive non-default left width so a redistributed layout is
        // detectable: the bug reset the pane split after a full preview.
        {
            let mut p = crate::prefs::Prefs::load(&dir);
            p.pane_widths.left = Some(333.);
            p.pane_widths.mid = Some(444.);
            p.save(&dir);
        }
        let store = leanote_core::Store::open(dir.clone(), "user1".to_string()).unwrap();
        let note = store
            .add_note(leanote_core::NewNote {
                title: "t".into(),
                content: "# hi".into(),
                tags: vec![],
                notebook_title: "nb".into(),
                is_markdown: true,
            })
            .unwrap();

        cx.update(gpui_kit::init);
        // Same binding the real app registers in main.rs.
        cx.update(|cx| {
            cx.bind_keys([crate::search_overlay::secondary_binding(
                "secondary-t",
                crate::search_overlay::ToggleFullPreview,
                cx,
            )]);
        });
        let window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                true,
                Some("user1".into()),
                None,
                None,
            )
        });
        let shell_entity = window.entity(cx).unwrap();
        let note_id = note.note_id.clone();
        window
            .update(cx, |shell, window, cx| {
                shell.select_note(note_id, window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.background_executor.allow_parking();
        let mut cx = gpui_kit::VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        // The nav pane's width must survive a full-preview round trip: the
        // bug was the group collapsing to one panel and redistributing.
        let nav_before = cx
            .debug_bounds("nav-pane")
            .expect("nav pane rendered")
            .size
            .width;

        cx.simulate_keystrokes("secondary-t");
        cx.update(|_, cx| {
            assert!(
                shell_entity.read(cx).full_preview,
                "⌘T must open the full-window preview"
            );
        });

        // No manual redraw: dispatch_key_event redraws on notify-dirty, and
        // a manual draw+clear here would wipe the dispatch tree's listeners.
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| {
            assert!(
                !shell_entity.read(cx).full_preview,
                "ESC must leave the full-window preview"
            );
        });
        // The kit state kept all three panel slots through the preview, so
        // the divider returns to its dragged position, not a redistributed
        // equal split.
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let nav_after = cx
            .debug_bounds("nav-pane")
            .expect("nav pane re-rendered")
            .size
            .width;
        assert_eq!(nav_before, nav_after, "nav pane width must survive ⌘T");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Round 32: the ⌘T preview keeps generous side margins and a capped,
    /// centered column even on a very wide window — the text must not run
    /// edge-to-edge.
    #[gpui_kit::test]
    fn full_preview_keeps_reading_margins(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("leanote-fpmargins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        {
            let store = leanote_core::Store::open(dir.clone(), "user1".to_string()).unwrap();
            store
                .add_note(leanote_core::NewNote {
                    title: "t".into(),
                    content: "# hi".into(),
                    tags: vec![],
                    notebook_title: "nb".into(),
                    is_markdown: true,
                })
                .unwrap();
        }
        cx.update(gpui_kit::init);
        cx.update(|cx| {
            cx.bind_keys([crate::search_overlay::secondary_binding(
                "secondary-t",
                crate::search_overlay::ToggleFullPreview,
                cx,
            )]);
        });
        let window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                true,
                Some("user1".into()),
                None,
                None,
            )
        });
        window
            .update(cx, |shell, window, cx| {
                let id = shell.visible_notes()[0].note_id.clone();
                shell.select_note(id, window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.background_executor.allow_parking();
        let mut cx = gpui_kit::VisualTestContext::from_window(window.into(), cx);
        // A wide "fullscreen" window: 1920 logical px.
        cx.simulate_resize(gpui_kit::size(gpui_kit::px(1920.), gpui_kit::px(1080.)));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_keystrokes("secondary-t");
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let frame = cx.debug_bounds("full-preview").expect("preview rendered");
        let w = frame.size.width;
        assert!(
            w <= gpui_kit::px(1120.),
            "preview column must be capped, got {w:?}"
        );
        let window_w = gpui_kit::px(1920.);
        let left = frame.origin.x;
        let right = window_w - (frame.origin.x + w);
        assert!(
            left >= gpui_kit::px(48.) && right >= gpui_kit::px(48.),
            "side margins must stay generous, left={left:?} right={right:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Issue 41: the hover slot — enter claims it, a stale leave from
    /// another row must not clear the current owner.
    #[test]
    fn hover_slot_enter_claims_and_leave_frees_only_owner() {
        let a = leanote_core::Id("a".into());
        let b = leanote_core::Id("b".into());
        assert_eq!(AppShell::hover_slot(&None, &a, true), Some(a.clone()));
        assert_eq!(
            AppShell::hover_slot(&Some(a.clone()), &b, false),
            Some(a.clone())
        );
        assert_eq!(AppShell::hover_slot(&Some(a.clone()), &a, false), None);
    }

    /// Issue 41: first-login full sync renders the real three-pane shell
    /// with skeleton nav/list panes, not the collapsed spinner-only body.
    #[gpui_kit::test]
    fn syncing_phase_renders_skeleton_panes(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("leanote-skel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        cx.update(gpui_kit::init);
        let window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                true,
                Some("user1".into()),
                None,
                None,
            )
        });
        let shell_entity = Some(window.entity(cx).unwrap());
        let shell = shell_entity.unwrap();
        shell.update(cx, |s, _| {
            s.phase = Phase::Syncing {
                lines: vec![],
                done: 0,
                total: 0,
            };
        });
        let mut cx = gpui_kit::VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(800.)));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let nav = cx.debug_bounds("nav-skeleton").expect("nav skeleton pane");
        let list = cx
            .debug_bounds("list-skeleton")
            .expect("list skeleton pane");
        assert!(
            nav.size.width > gpui_kit::px(100.) && list.size.width > gpui_kit::px(100.),
            "sync panes must be visible, nav={:?} list={:?}",
            nav.size,
            list.size
        );
        assert!(
            nav.origin.x < list.origin.x,
            "panes must sit side by side, nav={:?} list={:?}",
            nav.origin,
            list.origin
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ADR-0011 amendment: the caption buttons (Windows/Linux) sit flush to
    /// the window's top-right corner in EVERY phase — the old nav-header
    /// spot was (a) mid-window, (b) shadowed by the header's own Drag
    /// hitbox on Windows, and (c) gone entirely during login/syncing when
    /// the nav is hidden. Also proves the editor title row reserves the
    /// caption band: the toolbar must stay clear of it, or the overlay
    /// (occluded hitboxes painted last) swallows toolbar clicks.
    #[gpui_kit::test]
    fn win_controls_overlay_top_right_in_all_phases(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("leanote-winctrl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = leanote_core::Store::open(dir.clone(), "user1".to_string()).unwrap();
        let note = store
            .add_note(leanote_core::NewNote {
                title: "t".into(),
                content: "# hi".into(),
                tags: vec![],
                notebook_title: "nb".into(),
                is_markdown: true,
            })
            .unwrap();

        cx.update(gpui_kit::init);

        // --- Login phase: controls must render even with the nav hidden.
        let login_window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                false,
                None,
                None,
                None,
            )
        });
        let mut login_cx = gpui_kit::VisualTestContext::from_window(login_window.into(), cx);
        login_cx.update(|window, cx| window.draw(cx).clear(cx));
        let overlay = login_cx.debug_bounds("win-controls");
        if cfg!(target_os = "macos") {
            assert!(
                overlay.is_none(),
                "macOS renders no self-drawn caption overlay"
            );
        } else {
            let overlay = overlay.expect("caption overlay renders during login");
            let window_w = login_cx.update(|window, _| window.bounds().size.width);
            assert_eq!(
                overlay.origin.y,
                gpui_kit::px(0.),
                "caption band touches the window top edge"
            );
            assert_eq!(
                overlay.origin.x + overlay.size.width,
                window_w,
                "caption band is flush to the window's right edge, got {overlay:?} in {window_w:?}"
            );
        }

        // --- Shell phase, editor open: same top-right corner, and the
        // title-row toolbar must end left of the caption band.
        let shell_window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                true,
                Some("user1".into()),
                None,
                None,
            )
        });
        let note_id = note.note_id.clone();
        shell_window
            .update(cx, |shell, window, cx| {
                shell.select_note(note_id, window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.background_executor.allow_parking();
        let mut shell_cx = gpui_kit::VisualTestContext::from_window(shell_window.into(), cx);
        shell_cx.update(|window, cx| window.draw(cx).clear(cx));
        if !cfg!(target_os = "macos") {
            let overlay = shell_cx
                .debug_bounds("win-controls")
                .expect("caption overlay renders in the editor shell");
            let toolbar = shell_cx
                .debug_bounds("note-more-btn")
                .expect("editor title-row toolbar rendered");
            let window_w = shell_cx.update(|window, _| window.bounds().size.width);
            // Windows/Linux identity row: app icon + name at the nav
            // header's left end (user round 2026-11-01).
            let name_row = shell_cx
                .debug_bounds("nav-app-name")
                .expect("nav header renders icon + name");
            let nav = shell_cx
                .debug_bounds("nav-pane")
                .expect("nav pane rendered");
            assert!(
                name_row.origin.x < nav.origin.x + nav.size.width / 2.,
                "icon + name sit at the header's left end: name_row={name_row:?} nav={nav:?}"
            );
            assert!(
                name_row.size.height <= px(TITLEBAR_H),
                "icon + name fit the {TITLEBAR_H:?} header: {name_row:?}"
            );
            assert!(
                toolbar.origin.x + toolbar.size.width <= overlay.origin.x,
                "rightmost toolbar button must stay clear of the caption band: toolbar={toolbar:?} overlay={overlay:?}"
            );
            assert_eq!(
                overlay.origin.x + overlay.size.width,
                window_w,
                "caption band stays flush right in the editor shell"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// User round 2026-11-01: pressing the note-title input and moving past
    /// DRAG_THRESHOLD hands the press to the OS window drag; a sub-threshold
    /// wiggle stays a plain click (caret placement) and never drags. Runs
    /// through the kit's native pointer dispatch, so it also proves the
    /// input does not swallow the row's press listeners.
    #[gpui_kit::test]
    fn title_input_press_drag_triggers_window_drag(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("leanote-titledrag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = leanote_core::Store::open(dir.clone(), "user1".to_string()).unwrap();
        let note = store
            .add_note(leanote_core::NewNote {
                title: "t".into(),
                content: "# hi".into(),
                tags: vec![],
                notebook_title: "nb".into(),
                is_markdown: true,
            })
            .unwrap();

        cx.update(gpui_kit::init);
        let window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                true,
                Some("user1".into()),
                None,
                None,
            )
        });
        let note_id = note.note_id.clone();
        window
            .update(cx, |shell, window, cx| {
                shell.select_note(note_id, window, cx);
                shell.start_editing(window, cx, true);
            })
            .unwrap();
        cx.run_until_parked();
        cx.background_executor.allow_parking();
        let mut vcx = gpui_kit::VisualTestContext::from_window(window.into(), cx);
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let row = vcx
            .debug_bounds("editor-title-row")
            .expect("editor title row rendered");
        // Press inside the title input (the row's dominant child).
        let press = gpui_kit::point(
            row.origin.x + row.size.width * 0.3,
            row.origin.y + row.size.height / 2.,
        );

        // Press + move through the platform input pipeline. This also
        // proves the input does not swallow the row's press listeners.
        fn press_drag_to(
            vcx: &mut gpui_kit::VisualTestContext,
            from: gpui_kit::Point<gpui_kit::Pixels>,
            to: gpui_kit::Point<gpui_kit::Pixels>,
        ) {
            vcx.simulate_event(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: from,
                ..Default::default()
            });
            for step in 1..=8 {
                let f = step as f32 / 8.;
                vcx.simulate_event(gpui_kit::MouseMoveEvent {
                    position: gpui_kit::point(
                        from.x + (to.x - from.x) * f,
                        from.y + (to.y - from.y) * f,
                    ),
                    pressed_button: Some(gpui_kit::MouseButton::Left),
                    ..Default::default()
                });
            }
            vcx.simulate_event(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: to,
                ..Default::default()
            });
        }

        // Sub-threshold wiggle: still a click, never a window drag.
        let before = begin_drag_calls();
        press_drag_to(&mut vcx, press, gpui_kit::point(press.x + px(2.), press.y));
        assert_eq!(
            begin_drag_calls(),
            before,
            "a 2px wiggle on the title input must stay a click, not a window drag"
        );

        // Real drag: the row hands the press to the OS window drag exactly
        // once (should_move resets on handoff).
        let before = begin_drag_calls();
        press_drag_to(
            &mut vcx,
            press,
            gpui_kit::point(press.x + px(40.), press.y + px(6.)),
        );
        assert_eq!(
            begin_drag_calls(),
            before + 1,
            "press + move on the title input must hand off to the window drag exactly once"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ticket 11 follow-up: New Notebook opens a modal dialog; Enter
    /// confirms; the new notebook lands FIRST in its sibling group.
    /// Regression (2026-11-01): booting with a restored last-note opens the
    /// editor straight away. On the 1 MB Windows main stack that render
    /// path overflowed (0xC0000409) once the ADR-0011 round deepened the
    /// title row; main() now runs the app on a 64 MB stack, and this test
    /// pins the restore semantics headless.
    #[gpui_kit::test]
    fn startup_restores_notebook_selection_and_last_note(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("leanote-boot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = leanote_core::Store::open(dir.clone(), "user1".to_string()).unwrap();
        store.create_notebook("nb", "").unwrap();
        let nb2 = store.create_notebook("Work", "").unwrap();
        let n3 = store
            .add_note(leanote_core::NewNote {
                title: "GPUI notes".into(),
                content: "# GPUI notes
Element tree, entities, contexts."
                    .into(),
                tags: vec!["rust".into(), "gpui".into()],
                notebook_title: "Work".into(),
                is_markdown: true,
            })
            .unwrap();
        {
            let mut p = crate::prefs::Prefs::load(&dir);
            p.nav.selection = Some(("notebook".into(), nb2.notebook_id.to_string()));
            p.nav.last_note = Some(n3.note_id.to_string());
            p.save(&dir);
        }
        cx.update(gpui_kit::init);
        let window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                true,
                Some("user1".into()),
                None,
                None,
            )
        });
        let shell_entity = Some(window.entity(cx).unwrap());
        cx.run_until_parked();
        cx.background_executor.allow_parking();
        let mut vcx = gpui_kit::VisualTestContext::from_window(window.into(), cx);
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        vcx.update(|_, cx| {
            let shell = shell_entity.as_ref().unwrap().read(cx);
            assert_eq!(
                shell.nav,
                NavSelection::Notebook(nb2.notebook_id.to_string()),
                "nav selection restored"
            );
            assert_eq!(shell.selected, Some(n3.note_id.clone()), "note restored");
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui_kit::test]
    fn notebook_dialog_creates_prepended(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("leanote-nbdialog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        {
            let store = leanote_core::Store::open(dir.clone(), "user1".to_string()).unwrap();
            let _ = store.create_notebook("Existing", "").unwrap();
        }
        cx.update(gpui_kit::init);
        let dir_win = dir.clone();
        let open_task = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| {
                    AppShell::new(
                        window,
                        cx,
                        dir_win.clone(),
                        crate::i18n::Lang::En,
                        true,
                        Some("user1".into()),
                        None,
                        None,
                    )
                })
            })
        });
        cx.run_until_parked();
        let (window, shell_entity) = futures::FutureExt::now_or_never(open_task)
            .expect("open_window should complete after run_until_parked")
            .unwrap();
        cx.run_until_parked();
        cx.background_executor.allow_parking();
        let mut cx = gpui_kit::VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, cx| window.draw(cx).clear(cx));

        // open the dialog (root-level "New Notebook" action)
        cx.update(|window, cx| {
            shell_entity.update(cx, |shell, cx| {
                shell.begin_new_notebook(String::new(), window, cx)
            })
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));

        // type a name and confirm with Enter
        cx.simulate_input("Fresh");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        let first = shell_entity
            .update(&mut cx, |shell, _cx| {
                shell
                    .store()
                    .and_then(|s| s.notebooks().ok())
                    .and_then(|nbs| nbs.first().cloned())
            })
            .unwrap();
        assert_eq!(first.title, "Fresh", "dialog Enter creates the notebook");
        assert_eq!(first.seq, -1, "new notebook prepends (min sibling Seq - 1)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Fix 2: a local edit flips `pending_sync`; invalidate_lists recomputes
    /// it from IsDirty rows; logout resets it.
    #[gpui_kit::test]
    fn pending_sync_tracks_dirty_rows(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("leanote-pending-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        {
            let store = leanote_core::Store::open(dir.clone(), "user1".to_string()).unwrap();
            let _ = store
                .add_note(leanote_core::NewNote {
                    title: "dirty".into(),
                    content: "x".into(),
                    tags: vec![],
                    notebook_title: "nb".into(),
                    is_markdown: true,
                })
                .unwrap();
            // add_note writes IsDirty=1 (local-only row, never pushed).
        }
        cx.update(gpui_kit::init);
        let dir_win = dir.clone();
        let open_task = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| {
                    AppShell::new(
                        window,
                        cx,
                        dir_win.clone(),
                        crate::i18n::Lang::En,
                        true,
                        Some("user1".into()),
                        None,
                        None,
                    )
                })
            })
        });
        cx.run_until_parked();
        let (window, shell_entity) = futures::FutureExt::now_or_never(open_task)
            .expect("open_window should complete after run_until_parked")
            .unwrap();
        cx.run_until_parked();
        let _ = window;

        shell_entity.update(cx, |shell, _cx| {
            shell.invalidate_lists();
            assert!(shell.pending_sync, "IsDirty=1 rows must set pending_sync");
            // Label follows: pending wins over the unset sync_status.
            assert!(
                shell
                    .sync_status_label()
                    .to_string()
                    .contains("waiting to sync"),
                "label must show the pending hint, got {}",
                shell.sync_status_label()
            );
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Fix 1: ⌘S / ⌘N dispatch app-scope actions on the root (same
    /// bindings main.rs registers). ⌘N must reach new_note.
    #[gpui_kit::test]
    fn cmd_n_creates_note(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("leanote-cmdn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        {
            let store = leanote_core::Store::open(dir.clone(), "user1".to_string()).unwrap();
            let _ = store.create_notebook("nb", "").unwrap();
        }
        cx.update(gpui_kit::init);
        // Same bindings the real app registers in main.rs.
        cx.update(|cx| {
            cx.bind_keys([
                crate::search_overlay::secondary_binding(
                    "secondary-n",
                    crate::search_overlay::QuickNewNote,
                    cx,
                ),
                crate::search_overlay::secondary_binding(
                    "secondary-s",
                    crate::search_overlay::QuickSyncNow,
                    cx,
                ),
                // The old "cmd-" spelling parsed to key="" and never fired.
                crate::search_overlay::secondary_binding(
                    "secondary-,",
                    crate::search_overlay::OpenSettings,
                    cx,
                ),
            ]);
        });
        let dir_win = dir.clone();
        let open_task = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| {
                    AppShell::new(
                        window,
                        cx,
                        dir_win.clone(),
                        crate::i18n::Lang::En,
                        true,
                        Some("user1".into()),
                        None,
                        None,
                    )
                })
            })
        });
        cx.run_until_parked();
        let (window, shell_entity) = futures::FutureExt::now_or_never(open_task)
            .expect("open_window should complete after run_until_parked")
            .unwrap();
        cx.run_until_parked();
        cx.background_executor.allow_parking();
        let mut cx = gpui_kit::VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, cx| window.draw(cx).clear(cx));

        let before = shell_entity
            .update(&mut cx, |shell, _cx| shell.visible_notes().clone())
            .len();
        // "secondary" is the portable spelling: cmd on macOS, ctrl on Linux.
        cx.simulate_keystrokes("secondary-n");
        cx.run_until_parked();
        let after = shell_entity
            .update(&mut cx, |shell, _cx| shell.visible_notes().clone())
            .len();
        assert_eq!(before + 1, after, "⌘N must create a note");

        // ⌘, opens settings — a dialog on the window.
        cx.simulate_keystrokes("secondary-,");
        cx.run_until_parked();
        assert!(
            cx.update(|window, cx| window.has_active_dialog(cx)),
            "⌘, must open the settings dialog"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn found_release(tag: &str) -> crate::updater::Release {
        crate::updater::Release {
            tag: tag.into(),
            url: format!("https://github.com/stanzhai/leanote-client/releases/tag/{tag}"),
            asset: Some(crate::updater::Asset {
                name: "artifact".into(),
                url: String::new(),
                size: 0,
                digest: None,
            }),
        }
    }

    /// ADR-0016: what a check reports. A background pass keeps quiet on
    /// failure and announces a find it cannot stage (this dev build);
    /// a manual check only shows the result. The pref gates the pass.
    #[gpui_kit::test]
    fn update_check_sets_the_status(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("leanote-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        cx.update(gpui_kit::init);
        let window = cx.add_window(|window, cx| {
            AppShell::new(
                window,
                cx,
                dir.clone(),
                crate::i18n::Lang::En,
                true,
                Some("user1".into()),
                None,
                None,
            )
        });
        let shell = window.entity(cx).unwrap();
        cx.run_until_parked();
        cx.background_executor.allow_parking();

        shell.update(cx, |shell, cx| {
            let same = found_release(crate::updater::VERSION);
            assert!(!shell.update_checked(false, Ok(same), cx), "nothing new to announce");
            assert_eq!(shell.update, crate::updater::Status::UpToDate);

            for auto in [false, true] {
                assert!(shell.update_checked(auto, Ok(found_release("v9.9.9")), cx));
                assert_eq!(shell.update, crate::updater::Status::Available(found_release("v9.9.9")));
            }

            assert!(!shell.update_checked(false, Err("http 403".into()), cx));
            assert_eq!(shell.update, crate::updater::Status::Failed("http 403".into()));
            assert!(!shell.update_checked(true, Err("offline".into()), cx));
            assert_eq!(shell.update, crate::updater::Status::Idle, "a background failure stays silent");
        });

        crate::prefs::Prefs {
            auto_update: false,
            ..Default::default()
        }
        .save(&dir);
        shell.update(cx, |shell, cx| shell.check_for_update(true, cx));
        cx.update(|cx| {
            assert_eq!(
                shell.read(cx).update,
                crate::updater::Status::Idle,
                "pref off → no background check"
            );
        });
        shell.update(cx, |shell, cx| shell.set_auto_update(true, cx));
        assert!(crate::prefs::Prefs::load(&dir).auto_update, "the switch persists");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ADR-0016: Settings → 关于 carries the baked version and the check
    /// button, and swaps in the release's action as the state moves.
    #[gpui_kit::test]
    fn settings_about_section_shows_version_and_actions(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("leanote-about-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        cx.update(gpui_kit::init);
        let dir_win = dir.clone();
        let open_task = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| {
                    AppShell::new(
                        window,
                        cx,
                        dir_win.clone(),
                        crate::i18n::Lang::En,
                        true,
                        Some("user1".into()),
                        None,
                        None,
                    )
                })
            })
        });
        cx.run_until_parked();
        let (window, shell) = futures::FutureExt::now_or_never(open_task)
            .expect("open_window should complete after run_until_parked")
            .unwrap();
        cx.run_until_parked();
        cx.background_executor.allow_parking();
        let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
        let draw = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear(cx))
        };

        cx.update(|window, cx| shell.update(cx, |this, cx| this.open_settings(window, cx)));
        cx.run_until_parked();
        draw(&mut cx);
        let about = cx.debug_bounds("set-section-4").expect("About in the settings nav");
        cx.simulate_click(about.center(), gpui_kit::Modifiers::none());
        draw(&mut cx);
        cx.debug_bounds("about-version").expect("version row");
        cx.debug_bounds("about-check").expect("check button");

        shell.update(&mut cx, |shell, cx| {
            shell.update = crate::updater::Status::Available(found_release("v9.9.9"));
            cx.notify();
        });
        draw(&mut cx);
        cx.debug_bounds("about-install").expect("download action for a found release");

        shell.update(&mut cx, |shell, cx| {
            shell.update = crate::updater::Status::Ready(found_release("v9.9.9"));
            cx.notify();
        });
        draw(&mut cx);
        cx.debug_bounds("about-restart").expect("restart action once staged");

        // The toast's entry point lands on 关于 without a nav click.
        cx.update(|window, cx| {
            shell.update(cx, |this, cx| this.open_settings_at(ABOUT_SECTION, window, cx))
        });
        cx.run_until_parked();
        draw(&mut cx);
        cx.debug_bounds("about-version").expect("the toast opens Settings on 关于");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// ADR-0016: a background pass found something — say so once. Clicking
/// the toast opens Settings.
fn update_toast(
    message: i18n::Key,
    lang: Lang,
    shell: &gpui_kit::WeakEntity<AppShell>,
    cx: &mut gpui_kit::AsyncApp,
) {
    let _ = shell.update_in(cx, |_, window, cx| {
        window.push_notification(
            Notification::info(i18n::t(lang, message))
                .title(i18n::t(lang, i18n::Key::UpdateAvailable))
                .on_click({
                    let shell = shell.clone();
                    move |_, window, cx| {
                        let _ = shell.update(cx, |this, cx| {
                            this.open_settings_at(ABOUT_SECTION, window, cx)
                        });
                    }
                }),
            cx,
        );
    });
}

/// Markdown `code` spans render with `theme.tokens.colors.accent` as a
/// solid background (vendor `TextViewStyle::from_colors`) — the accent is
/// too heavy for a text wash, making the span unreadable. Keep the accent
/// hue but fade it to 10% alpha so body text stays legible on top.
fn markdown_view_style() -> TextViewStyle {
    leanote_reader::markdown_view_style(crate::theme::accent())
}

/// Mermaid + LaTeX 公式 + 图片右键菜单（桌面版把 AppShell 菜单接进共享渲染管线）。
fn mermaid_view(
    view: gpui_kit::component::text::TextView,
    dark: bool,
    shell: Option<gpui_kit::WeakEntity<AppShell>>,
) -> gpui_kit::component::text::TextView {
    let menu = shell.map(|shell| {
        std::sync::Arc::new(
            move |url: &gpui_kit::SharedUri,
                  source: &gpui_kit::ImageSource,
                  event: &gpui_kit::ClickEvent,
                  window: &mut Window,
                  cx: &mut gpui_kit::App| {
                on_image_menu(shell.clone(), url, source, event, window, cx)
            },
        ) as leanote_reader::mermaid::ImageMenuHandler
    });
    leanote_reader::math::install(
        leanote_reader::mermaid::install_full(view, dark, menu),
        dark,
    )
}

/// Suggested `(stem, extension)` for saving `url`'s image.
fn image_file_name(url: &str) -> (String, &'static str) {
    let path = url.split('?').next().unwrap_or(url);
    let stem = path
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.rsplit_once('.')
                .map(|(stem, _)| stem.to_string())
                .unwrap_or_else(|| s.to_string())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "image".into());
    let ext = image_format_from_uri(url)
        .map(|f| match f {
            gpui_kit::ImageFormat::Png => "png",
            gpui_kit::ImageFormat::Jpeg => "jpg",
            gpui_kit::ImageFormat::Gif => "gif",
            gpui_kit::ImageFormat::Svg => "svg",
            gpui_kit::ImageFormat::Webp => "webp",
            gpui_kit::ImageFormat::Bmp => "bmp",
            _ => "png",
        })
        .unwrap_or("png");
    (stem, ext)
}

// --- Item 6: image right-click menu (复制图片 / 另存为…) ---

/// Decode an `ImageSource` to in-memory bytes. Note images arrive as
/// `data:` URLs resolved to `ImageSource::Image` before rendering, so the
/// in-memory path is the norm; remote `https` images are fetched here.
fn image_bytes(source: &gpui_kit::ImageSource) -> Result<gpui_kit::Image, String> {
    use gpui_kit::ImageSource;
    match source {
        ImageSource::Image(image) => Ok((**image).clone()),
        ImageSource::Resource(gpui_kit::Resource::Uri(uri)) => {
            let url = uri.to_string();
            let format = image_format_from_uri(&url).ok_or("unsupported image")?;
            let bytes = ureq::get(&url)
                .call()
                .and_then(|response| {
                    let mut bytes = Vec::new();
                    let mut reader = std::io::BufReader::new(response.into_body().into_reader());
                    std::io::Read::read_to_end(&mut reader, &mut bytes)?;
                    Ok(bytes)
                })
                .map_err(|e| e.to_string())?;
            Ok(gpui_kit::Image::from_bytes(format, bytes))
        }
        _ => Err("unsupported image".into()),
    }
}

/// Infer the image format from a URL's file extension.
fn image_format_from_uri(uri: &str) -> Option<gpui_kit::ImageFormat> {
    let path = uri.split('?').next().unwrap_or(uri);
    let ext = path.rsplit('.').next()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => gpui_kit::ImageFormat::Png,
        "jpg" | "jpeg" => gpui_kit::ImageFormat::Jpeg,
        "gif" => gpui_kit::ImageFormat::Gif,
        "svg" => gpui_kit::ImageFormat::Svg,
        "webp" => gpui_kit::ImageFormat::Webp,
        "bmp" => gpui_kit::ImageFormat::Bmp,
        _ => return None,
    })
}

/// Open the image context menu at the click position. The shell owns the
/// surface so the menu closes on click-outside and on dismissal events.
pub(crate) fn on_image_menu(
    shell: gpui_kit::WeakEntity<AppShell>,
    url: &gpui_kit::SharedUri,
    source: &gpui_kit::ImageSource,
    event: &gpui_kit::ClickEvent,
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
) {
    if !event.is_secondary() {
        return;
    }
    let Some(shell_entity) = shell.upgrade() else {
        return;
    };
    let position = event.position();
    let url = url.to_string();
    let source = source.clone();
    let lang = shell_entity.read(cx).lang;
    let menu = gpui_kit::component::menu::PopupMenu::build(window, cx, move |menu, _w, _cx| {
        menu.item(
            PopupMenuItem::new(i18n::t(lang, i18n::Key::CopyImage)).on_click({
                let source = source.clone();
                move |_, _, cx| match image_bytes(&source) {
                    Ok(image) => cx.write_to_clipboard(gpui_kit::ClipboardItem::new_image(&image)),
                    Err(_) => cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                        "copy failed".to_string(),
                    )),
                }
            }),
        )
        .item(
            PopupMenuItem::new(i18n::t(lang, i18n::Key::SaveImageAs)).on_click({
                let source = source.clone();
                let url = url.clone();
                move |_, window, cx| {
                    let _ = shell.update(cx, |this, cx| {
                        this.save_image_as(source.clone(), url.clone(), window, cx)
                    });
                }
            }),
        )
    });
    // Draw the menu in the shell's tree; it clears itself on DismissEvent.
    let _ = shell_entity.update(cx, |this, cx| {
        let _subscription = cx.subscribe(&menu, |this, _, _: &gpui_kit::DismissEvent, cx| {
            this.image_menu = None;
            cx.notify();
        });
        this.image_menu = Some((menu, position));
        cx.notify();
    });
}
