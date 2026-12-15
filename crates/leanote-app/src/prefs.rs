//! App preferences: JSON in the data dir. Covers the issue-17 surfaces:
//! appearance override, language override, editor palette, vim default,
//! recent notes (top 6, most recent first).

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AppearancePref {
    #[default]
    Follow,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LangPref {
    #[default]
    Follow,
    Zh,
    En,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Prefs {
    pub appearance: AppearancePref,
    pub lang: LangPref,
    /// ADR-0014: theme choice — one name drives both appearances (the
    /// Light variant serves light mode, the Dark variant dark mode;
    /// paired themes are stored by stem, e.g. "Gruvbox"). "" = Navop.
    /// Legacy files (`ui_theme`/`editor_palette` family ids, or the
    /// interim `light_theme`) migrate in `load`.
    #[serde(default, alias = "editor_palette")]
    pub ui_theme: String,
    // Issue 19: vim keys on by default; old prefs files default to true too
    // (field is `default = ...` so pre-existing files load without it).
    #[serde(default = "default_vim_true")]
    pub vim_default: bool,
    pub recents: Vec<String>,
    /// Issue 18: last user-set left/middle pane widths (px). None = default.
    #[serde(default)]
    pub pane_widths: PaneWidths,
    /// Issue 19 Q13: accent color id, e.g. "blue" (default) … "pink".
    #[serde(default)]
    pub accent: String,
    /// Issue 23 #5: UI zoom factor (1.0/1.1/1.2 → rem size). Older files
    /// stored 1.25/1.5/1.6 — `load` clamps anything above 1.2 down to it.
    #[serde(default)]
    pub zoom: f32,
    /// Round 5: nav glass strength — "off" | "weak" | "medium" | "strong".
    /// Old files default to "medium". Maps to alpha in theme_family.
    #[serde(default = "default_glass")]
    pub glass: String,
    /// UI font id: "" = system default, "wenkai-mono" = LXGW WenKai Mono
    /// (ttf cached in the data dir, registered in-process — fonts.rs).
    #[serde(default)]
    pub font: String,
    /// Editor font size id (UI round 12): "" = regular (14px),
    /// "medium" = 16px, "large" = 18px. Scaled by the UI zoom at apply time.
    #[serde(default)]
    pub editor_font_size: String,
    /// Issue 19 Q14: left-nav selection + fold states, restored on launch.
    #[serde(default)]
    pub nav: NavStatePref,
    /// Last directory accepted in an export/save panel (absolute path).
    /// "" (fresh install) resolves to ~/Downloads at use time; a stale
    /// path (unmounted/removable) falls back to ~/Downloads too.
    #[serde(default)]
    pub export_dir: String,
    /// ADR-0015 hybrid search: embedding endpoint config. None = pure
    /// local FTS5 full-text search.
    #[serde(default)]
    pub search: SearchPrefs,
    /// Self-update (ADR-0016): look for new releases in the background and
    /// stage them; the restart stays a user click. Default on.
    #[serde(default = "default_true")]
    pub auto_update: bool,
 }

/// Hybrid-search prefs (ADR-0015): `embedding` None = FTS-only search.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SearchPrefs {
    #[serde(default)]
    pub embedding: Option<leanote_core::embed::EmbeddingConfig>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            appearance: AppearancePref::default(),
            ui_theme: String::new(),
            lang: LangPref::default(),
            vim_default: true,
            recents: Vec::new(),
            pane_widths: PaneWidths::default(),
            accent: String::new(),
            zoom: 1.0,
            glass: default_glass(),
            font: String::new(),
            editor_font_size: String::new(),
            nav: NavStatePref::default(),
            export_dir: String::new(),
            search: SearchPrefs::default(),
            auto_update: true,
        }
    }
}

/// Issue 19 Q14: persisted nav state. `selection` is a tagged
/// (kind, id) pair — a deleted/renamed notebook or tag simply fails the
/// restore lookup and falls back to Recent.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NavStatePref {
    #[serde(default)]
    pub selection: Option<(String, String)>,
    #[serde(default = "default_true")]
    pub notebooks_open: bool,
    #[serde(default = "default_true")]
    pub tags_open: bool,
    /// Note the reader last showed (any nav context).
    #[serde(default)]
    pub last_note: Option<String>,
}

fn default_vim_true() -> bool {
    true
}
fn default_glass() -> String {
    "medium".into()
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PaneWidths {
    pub left: Option<f32>,
    pub mid: Option<f32>,
}

const FILE: &str = "prefs.json";

impl Prefs {
    pub fn load(dir: &std::path::Path) -> Self {
        let raw = std::fs::read_to_string(dir.join(FILE)).ok();
        let mut p: Prefs = raw
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();
        // 1.25/1.5/1.6 collapse to the new top step.
        if p.zoom > 1.21 {
            p.zoom = 1.2;
        }
        // ADR-0014: one theme name drives both appearances. The interim
        // two-field format carries over by stripping the light side's
        // " Light" suffix; old family ids map onto Navop stems or reset
        // (only solarized has a same-named Navop theme).
        if p.ui_theme.is_empty() {
            if let Some(light) = raw
                .as_deref()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
                .and_then(|v| v.get("light_theme")?.as_str().map(str::to_string))
            {
                p.ui_theme = light.strip_suffix(" Light").unwrap_or(&light).into();
            }
        }
        match p.ui_theme.as_str() {
            "solarized" => p.ui_theme = "Solarized".into(),
            // The default pair's picker label.
            "Navop" => p.ui_theme = "Default".into(),
            "moss" | "warm" | "nord" | "ink" => p.ui_theme.clear(),
            _ => {}
        }
        p
    }

    pub fn save(&self, dir: &std::path::Path) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(dir.join(FILE), json);
        }
    }

    /// Push a note id to the front, dedup, cap at 6.
    pub fn push_recent(&mut self, id: &str) {
        self.recents.retain(|r| r != id);
        self.recents.insert(0, id.to_string());
        self.recents.truncate(6);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recents_dedup_and_cap() {
        let mut p = Prefs::default();
        for i in 0..8 {
            p.push_recent(&format!("n{i}"));
        }
        assert_eq!(p.recents.len(), 6);
        assert_eq!(p.recents[0], "n7");
        p.push_recent("n3"); // existing moves to front, no dup
        assert_eq!(p.recents[0], "n3");
        assert_eq!(p.recents.iter().filter(|r| *r == "n3").count(), 1);
    }

    #[test]
    fn round_trip() {
        let p = Prefs {
            appearance: AppearancePref::Dark,
            lang: LangPref::Zh,
            ui_theme: "Gruvbox".into(),
            vim_default: true,
            recents: vec!["a".into()],
            pane_widths: PaneWidths {
                left: Some(260.),
                mid: Some(380.),
            },
            accent: "purple".into(),
            zoom: 1.2,
            glass: "weak".into(),
            font: "wenkai-mono".into(),
            editor_font_size: "medium".into(),
            nav: NavStatePref {
                selection: Some(("notebook".into(), "n1".into())),
                notebooks_open: false,
                tags_open: true,
                last_note: Some("note9".into()),
            },
            export_dir: "/tmp".into(),
            search: SearchPrefs {
                embedding: Some(leanote_core::embed::EmbeddingConfig {
                    base_url: "https://api.openai.com/v1".into(),
                    api_key: "sk-test".into(),
                    model: "text-embedding-3-small".into(),
                    dim: Some(1536),
                }),
            },
            auto_update: false,
        };
        let dir = std::env::temp_dir().join(format!("lnprefs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        p.save(&dir);
        assert_eq!(Prefs::load(&dir), p);
        // Old prefs files (pre-issue-18/19) lack pane_widths/accent/nav:
        // defaults survive, vim flips to the new default (true).
        std::fs::write(
            dir.join(FILE),
            r#"{"appearance":"Follow","lang":"Follow","editor_palette":"","vim_default":false,"recents":[]}"#,
        )
        .unwrap();
        let old = Prefs::load(&dir);
        assert_eq!(old.pane_widths, PaneWidths::default());
        assert_eq!(old.accent, "");
        assert_eq!(old.export_dir, "");
        assert_eq!(old.nav, NavStatePref::default());
        assert!(old.auto_update, "files predating the pref keep automatic updates on");
        // Round 5: files predating the glass pref get "medium".
        assert_eq!(old.glass, "medium");
        // UI round 10: legacy zoom steps (1.25/1.5/1.6) collapse to 1.2.
        // The JSON carries every non-defaulted field (editor_palette,
        // recents) — without them deserialization fails and falls to
        // Default, which would mask the clamp.
        std::fs::write(
            dir.join(FILE),
            r#"{"appearance":"Follow","lang":"Follow","editor_palette":"","recents":[],"zoom":1.6}"#,
        )
        .unwrap();
        assert_eq!(Prefs::load(&dir).zoom, 1.2);
        assert_eq!(Prefs::load(&dir).font, "");
        // In-range values survive untouched.
        std::fs::write(
            dir.join(FILE),
            r#"{"appearance":"Follow","lang":"Follow","editor_palette":"","recents":[],"zoom":1.1}"#,
        )
        .unwrap();
        assert_eq!(Prefs::load(&dir).zoom, 1.1);
        assert!(!old.vim_default); // explicit false in file wins over default
        std::fs::remove_dir_all(&dir).ok();
    }

    /// ADR-0014: the interim two-field format collapses to one stem; old
    /// family ids map to the Solarized stem or reset to the default.
    #[test]
    fn legacy_theme_pref_migrates() {
        let dir = std::env::temp_dir().join(format!("lnprefs-mig-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (key, json, expect) in [
            (
                "interim light/dark pair",
                r#"{"appearance":"Follow","lang":"Follow","light_theme":"Solarized Light","dark_theme":"Solarized Dark","vim_default":true,"recents":[]}"#,
                "Solarized",
            ),
            (
                "interim dark-only pick",
                r#"{"appearance":"Follow","lang":"Follow","light_theme":"Navop Light","dark_theme":"Matrix","vim_default":true,"recents":[]}"#,
                "Default",
            ),
            (
                "old family id ui_theme",
                r#"{"appearance":"Follow","lang":"Follow","ui_theme":"solarized","vim_default":true,"recents":[]}"#,
                "Solarized",
            ),
            (
                "editor_palette alias",
                r#"{"appearance":"Follow","lang":"Follow","editor_palette":"solarized","vim_default":true,"recents":[]}"#,
                "Solarized",
            ),
            (
                "family id without a Navop match",
                r#"{"appearance":"Follow","lang":"Follow","ui_theme":"moss","vim_default":true,"recents":[]}"#,
                "",
            ),
        ] {
            std::fs::write(dir.join(FILE), json).unwrap();
            assert_eq!(Prefs::load(&dir).ui_theme, expect, "{key}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Export dir memory: an old file (no export_dir) defaults to "", a
    /// saved value round-trips verbatim — the save panel's start dir.
    #[test]
    fn export_dir_round_trip() {
        let dir = std::env::temp_dir().join(format!("lnprefs-exp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(FILE),
            r#"{"appearance":"Follow","lang":"Follow","recents":[]}"#,
        )
        .unwrap();
        assert_eq!(Prefs::load(&dir).export_dir, "");
        let mut p = Prefs::load(&dir);
        p.export_dir = "/Users/x/Downloads".into();
        p.save(&dir);
        assert_eq!(Prefs::load(&dir).export_dir, "/Users/x/Downloads");
        std::fs::remove_dir_all(&dir).ok();
    }
}
