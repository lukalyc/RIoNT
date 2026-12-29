//! Application state + vim-style input handling. Pure logic, no rendering.

use riont_nt4::ClientCommand;
use riont_store::store::{ChooserKind, NtType, NtValue, Store, WpilibGeneration};
use std::collections::HashSet;

mod helpers;
mod input;
mod palette;
mod presets;
mod search;
mod settings;
pub mod text_input;
mod watchlist;

pub use settings::{SettingsRow, SETTINGS_ROWS};

#[cfg(test)]
pub(crate) use helpers::parse_value;
pub(crate) use helpers::{infer_generation_from_target, is_loopback_host, lookup_store_topic};
pub use helpers::{parse_editor_command, resolve_editor_from, resolve_target, EditorSource};
use text_input::TextInput;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Search,
    Edit,
    /// Connection Picker: select a saved target or type one, connect.
    /// Zero management options (SRP: management lives in Settings).
    Connect,
    Palette,
    /// Generic single-input prompt (Add Robot Target / Save / Rename Preset).
    Prompt,
    /// List picker: remove a saved robot target.
    PickTarget,
    /// List picker: load a workspace preset.
    PickPreset,
    /// Confirmation dialog before clearing a preset slot.
    ConfirmClearPreset,
    /// Confirmation dialog before launching the resolved external editor.
    ConfirmOpenEditor,
    /// Read-only configuration summary.
    SettingsView,
    /// Interactive settings table modal (`,` key).
    SettingsTable,
    /// Enlarged field view: near-fullscreen field popup for the hovered
    /// watchlist card. `f` opens (from Watchlist focus on a pose card)
    /// and `f`/Esc closes.
    FieldView,
    /// Option picker popup for NT4 `String Chooser` (SendableChooser) topics.
    PickOption,
    /// Full-value scrollable inspection modal (`i` key).
    ValueView,
    /// Monkeytype-style fuzzy theme picker with live preview.
    ThemePicker,
}

/// Keyboard focus: topic tree, watchlist canvas, or top-right HUD preset bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Tree,
    Watchlist,
    Presets,
}

/// One entry of the watchlist. `Glob` adopts every topic under a prefix
/// (live: new keys appear automatically as the robot publishes them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatrixSource {
    Topic(String),
    Glob(String),
}

/// Severity of a toast message (drives the toast border/tag color).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warn,
    Error,
}

/// A transient, non-blocking notification rendered bottom-right.
#[derive(Debug, Clone)]
pub struct Toast {
    pub kind: ToastKind,
    pub msg: String,
    pub born: std::time::Instant,
}

const TOAST_TTL_MS: u128 = 3500;

/// Command palette entries (VS Code-style fuzzy finder, `:` / Ctrl+P).
/// Each entry names its owning subsystem so the palette doubles as a
/// feature map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    SettingsOpen,
    SettingsView,
    SettingsAddTarget,
    SettingsRemoveTarget,
    WatchlistSavePreset,
    WatchlistLoadPreset,
    WatchlistClear,
    WatchlistRestorePrevious,
    FieldAllianceBlue,
    FieldAllianceRed,
    FieldTogglePoseView,
    FieldToggleTrail,
    FieldCycleMap,
    ReconnectNt,
    RestartRobotCode,
    CopyTopicPath,
    CopyTopicValue,
    TreeCollapseAll,
    TreeExpandAll,
    TreeToggleInternal,
    SettingsSetEditor,
    ThemeMenu,
    SettingsTable,
}

pub const COMMANDS: [(Command, &str); 23] = [
    (Command::SettingsOpen, "Settings: Open Configuration"),
    (Command::SettingsView, "Settings: View Settings"),
    (Command::SettingsAddTarget, "Settings: Add Robot Target"),
    (
        Command::SettingsRemoveTarget,
        "Settings: Remove Robot Target",
    ),
    (
        Command::WatchlistSavePreset,
        "Watchlist: Save Active as Preset",
    ),
    (Command::WatchlistLoadPreset, "Watchlist: Load Preset"),
    (Command::WatchlistClear, "Watchlist: Clear All"),
    (
        Command::WatchlistRestorePrevious,
        "Watchlist: Restore Previous",
    ),
    (Command::FieldAllianceBlue, "Field: Set Alliance Blue"),
    (Command::FieldAllianceRed, "Field: Set Alliance Red"),
    (
        Command::FieldTogglePoseView,
        "Field: Toggle Pose View on Active Card",
    ),
    (Command::FieldToggleTrail, "Field: Toggle Trail"),
    (Command::FieldCycleMap, "Field: Cycle Map"),
    (Command::ReconnectNt, "NetworkTables: Reconnect Socket"),
    (Command::RestartRobotCode, "System: Restart Robot Code"),
    (Command::CopyTopicPath, "Copy Active Topic Path"),
    (Command::CopyTopicValue, "Copy Active Topic Value"),
    (Command::TreeCollapseAll, "Tree: Collapse All"),
    (Command::TreeExpandAll, "Tree: Expand All"),
    (Command::TreeToggleInternal, "Tree: Toggle Internal Topics"),
    (Command::SettingsSetEditor, "Settings: Set External Editor"),
    (Command::ThemeMenu, "Theme: Select Theme"),
    (Command::SettingsTable, "Settings: Open Settings Table"),
];

/// The focused single-input prompts opened from the palette or preset bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    AddTarget,
    SavePreset { slot: usize },
    RenamePreset { slot: usize },
    SetEditor,
}

/// Outcome of a key press: what the caller (main loop) must do about it.
#[derive(Debug, PartialEq)]
pub enum UiAction {
    Quit,
    None,
    Client(ClientCommand),
    /// Dispatch a background SSH restart of the robot code (product-side
    /// operation; runs in the binary, not the nt4 engine crate).
    RestartRobotCode {
        host: String,
        user: String,
        cmd: String,
    },
    /// Suspend the TUI, open the file in the resolved editor, then resume.
    OpenEditor {
        path: std::path::PathBuf,
        editor: String,
    },
    /// Force a full terminal clear/repaint (Ctrl+L).
    ClearTerminal,
    /// Update terminal mouse capture immediately after toggling `ui.mouse`.
    SyncMouse(bool),
}

/// Cached pane/widget rects populated by the renderer each frame so mouse
/// hit-testing and watchlist column math never call `terminal::size()`.
#[derive(Debug, Clone, Default)]
pub struct LayoutCache {
    pub hud_area: ratatui::layout::Rect,
    pub tree_area: ratatui::layout::Rect,
    pub tree_inner: ratatui::layout::Rect,
    pub inspector_area: ratatui::layout::Rect,
    pub inspector_inner: ratatui::layout::Rect,
    pub watchlist_area: ratatui::layout::Rect,
    pub watchlist_inner: ratatui::layout::Rect,
    pub tree_scroll_start: usize,
    pub preset_pills: [Option<ratatui::layout::Rect>; 9],
    pub watchlist_card_rects: Vec<(usize, ratatui::layout::Rect)>,
    pub settings_table_row_rects: Vec<(usize, ratatui::layout::Rect)>,
    pub overlay_rect: Option<ratatui::layout::Rect>,
}

const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

#[inline]
pub(super) fn fnv_byte(h: &mut u64, b: u8) {
    *h ^= b as u64;
    *h = h.wrapping_mul(FNV_PRIME);
}

#[inline]
pub(super) fn fnv_u64(h: &mut u64, v: u64) {
    for b in v.to_le_bytes() {
        fnv_byte(h, b);
    }
}

#[inline]
pub(super) fn fnv_usize(h: &mut u64, v: usize) {
    fnv_u64(h, v as u64);
}

#[inline]
pub(super) fn fnv_str(h: &mut u64, s: &str) {
    fnv_usize(h, s.len());
    for b in s.bytes() {
        fnv_byte(h, b);
    }
}

#[inline]
pub(super) fn fnv_str_hash(s: &str) -> u64 {
    let mut h = FNV_OFFSET;
    fnv_str(&mut h, s);
    h
}

pub struct App {
    pub store: Store,
    pub target: String,

    // connection
    pub connected: bool,
    pub server_info: String,
    /// Local Instant the current connection was established: RUNTIME is
    /// elapsed-since-here. Set on every successful connect, so a reconnect
    /// (including after a robot-code restart drops the link) restarts the
    /// counter from zero.
    pub connected_since: Option<std::time::Instant>,
    /// RUNTIME frozen at the moment the link dropped: while disconnected
    /// the HUD keeps showing the runtime the session reached, instead of
    /// silently ticking on or blanking.
    pub runtime_at_disconnect: Option<std::time::Duration>,
    /// Latest actionable disconnect diagnostic (shown in Settings view, never HUD).
    pub last_link_diagnostic: Option<(String, String, std::time::Instant)>,
    /// Topics announced/updated in the current session (for post-reconnect cleanup).
    session_announced: HashSet<String>,
    /// Deadline after reconnect at which topics absent from the new session are dropped.
    reconcile_deadline: Option<std::time::Instant>,
    /// Hard upper bound for reconnect reconciliation when announcements keep arriving.
    reconcile_max_deadline: Option<std::time::Instant>,
    /// Timestamp of the last new/announced topic observed during reconciliation.
    last_announce_at: Option<std::time::Instant>,

    /// Persistent configuration (~/.config/riont/config.json).
    pub config: crate::config::Config,
    /// Optional background config writer (attached in runtime mode, None in tests).
    config_saver: Option<crate::ops::ConfigSaver>,

    // navigation
    pub expanded: HashSet<String>,
    pub tree_cursor: usize,
    pub tree_scroll: usize,
    pub focus: Focus,
    /// Pane focused before entering `Focus::Presets` (restored on Esc/Tab/`p`).
    pub prev_focus: Focus,
    /// Highlighted slot `0..9` when `focus == Focus::Presets`.
    pub preset_cursor: usize,
    /// Currently loaded preset slot `0..9`, if any.
    pub active_preset: Option<usize>,
    /// True once the watchlist has diverged from `active_preset`.
    pub preset_dirty: bool,

    // watchlist
    pub watchlist: Vec<MatrixSource>,
    /// Watchlist stashed by the last destructive transition (preset load /
    /// Clear All): one-level undo for `u` and `Watchlist: Restore Previous`.
    pub last_watchlist: Option<Vec<MatrixSource>>,
    /// Active preset stashed alongside `last_watchlist` for `u` restore.
    pub last_active_preset: Option<usize>,
    pub watchlist_cursor: usize,
    /// Scroll offset (card rows) adjusted by the renderer to keep the cursor
    /// visible; clamped defensively here too.
    pub watchlist_scroll: usize,
    /// VERTICAL scroll into the cursor's column: index of the first
    /// rendered card within that column (renderer-owned, mirrors
    /// `watchlist_scroll` — the column scroll is horizontal, this is the
    /// per-column vertical follow). Reset on column change; re-derived
    /// every frame by scroll-into-view.
    pub watchlist_vscroll: usize,

    // modes
    pub mode: Mode,
    pub query: TextInput,
    /// Matched topic NAMES (score-ordered). Names, never indices into a
    /// sorted_names() snapshot: topics announce/unannounce mid-search, and a
    /// stale index would pin or jump to the WRONG topic.
    pub search_matches: Vec<String>,
    pub search_cursor: usize,
    pub edit_topic: Option<String>,
    pub(crate) edit_source_topic: Option<String>,
    pub(crate) edit_type_hint: Option<NtType>,
    pub(crate) edit_retained: bool,
    pub edit_input: TextInput,
    pub edit_error: Option<String>,
    pub connect_input: TextInput,
    /// Connection Picker: highlighted row in the saved-target list.
    pub connect_cursor: usize,
    /// Generic prompt state (mode == Prompt).
    pub prompt_kind: PromptKind,
    pub prompt_input: TextInput,
    pub prompt_error: Option<String>,
    /// Slot pending confirmation in `Mode::ConfirmClearPreset`.
    pub clear_preset_slot: Option<usize>,
    /// Resolved editor command + source pending confirmation in `Mode::ConfirmOpenEditor`.
    pub pending_editor: Option<(String, EditorSource)>,
    /// Test-only override for `($VISUAL, $EDITOR)` so tests never mutate process env.
    #[cfg(test)]
    pub env_editor_override: Option<(Option<String>, Option<String>)>,
    /// Shared cursor for the list pickers (PickTarget / PickPreset).
    pub picker_cursor: usize,
    pub palette_query: TextInput,
    pub palette_matches: Vec<usize>, // indices into COMMANDS
    pub palette_cursor: usize,
    pub theme_query: TextInput,
    pub theme_matches: Vec<usize>,
    pub theme_cursor: usize,
    pub theme_preview_saved: Option<(crate::ui::theme::Theme, u64)>,
    /// Chooser picker state (`Mode::PickOption`: `String Chooser` / `Selectable`).
    pub chooser_dir: Option<String>,
    pub(crate) chooser_kind: Option<ChooserKind>,
    pub chooser_options: Vec<String>,
    pub chooser_active: Option<String>,
    pub(crate) chooser_pending: Option<String>,
    pub chooser_cursor: usize,
    /// Full-value inspection modal state (`Mode::ValueView`).
    pub value_view_topic: Option<String>,
    pub value_view_scroll: usize,
    pub value_view_max_scroll: Option<usize>,
    /// When true, topics with any segment starting with `.` or `$` are hidden
    /// from the tree, search results, and watchlist glob expansion.
    pub hide_internal_topics: bool,

    /// Last rendered HUD dimensions (used to size preset name limits dynamically).
    pub hud_width: u16,
    pub hud_left_width: u16,

    // toasts
    pub toasts: Vec<Toast>,

    /// Pose-trail dots on field cards (palette `Field: Toggle Trail`).
    pub show_pose_trail: bool,

    /// Alliance color source: `DriverStation/AllianceStationID`,
    /// `DriverStation/IsRedAlliance`, or `FMSInfo/IsRedAlliance` (in priority
    /// order). None while absent or unknown (station ID 0) — field cards
    /// then use a neutral color.
    pub fms_red: Option<bool>,

    /// Topic shown in the enlarged field view (Mode::FieldView).
    pub field_view: Option<String>,

    /// Active field map (built-in or external JSON). Resolved from config
    /// at startup, on `Field: Cycle Map`, and after a config-editor reload;
    /// cached so the 120 Hz render loop never touches the filesystem.
    pub field_map: crate::field::FieldMap,
    pub field_map_gen: u64,

    /// Active color theme resolved from `config.ui`.
    pub theme: crate::ui::theme::Theme,
    pub theme_gen: u64,

    /// Vertical scroll offset for `Mode::SettingsView`.
    pub settings_scroll: usize,
    /// Max vertical scroll offset computed by the last `SettingsView` render.
    pub settings_max_scroll: Option<usize>,
    /// Interactive settings table state (`Mode::SettingsTable`).
    pub settings_table_cursor: usize,
    pub settings_table_scroll: usize,
    pub settings_table_editing: bool,
    pub settings_table_input: TextInput,
    pub settings_table_error: Option<String>,
    /// When true, closing `Mode::ThemePicker` returns to `Mode::SettingsTable`.
    pub theme_return_to_settings: bool,

    /// Last rendered pane/widget rects for mouse hit-testing and column math.
    pub layout: LayoutCache,

    pub(crate) matcher: fuzzy_matcher::skim::SkimMatcherV2,
    topology_gen: u64,
    watchlist_gen: u64,
    tree_cache: std::cell::RefCell<Option<(u64, Vec<crate::ui::tree::TreeRow>)>>,
    watchlist_grouped_cache: std::cell::RefCell<Option<WatchlistGroupedCache>>,
    preset_slots_cache: std::cell::RefCell<Option<(u64, [Option<crate::config::PresetSlot>; 9])>>,
    legacy_presets_cache: std::cell::RefCell<LegacyPresetsCache>,
}

type WatchlistGroupedCache = (u64, Vec<(String, Option<String>)>);
type LegacyPresetsCache = (
    Option<std::time::Instant>,
    Option<std::time::SystemTime>,
    Vec<(String, Vec<String>)>,
);

pub(crate) const TREE_INDENT_MAX: usize = 32;

impl App {
    #[cfg(test)]
    pub fn new(target: String) -> Self {
        let (config, config_err) = crate::config::Config::load();
        Self::from_loaded_config(target, config, config_err)
    }

    /// Construct an `App` from an already-loaded config and optional parse error.
    pub fn from_loaded_config(
        target: String,
        config: crate::config::Config,
        config_err: Option<String>,
    ) -> Self {
        let mut app = Self::with_config(target, config);
        if let Some(e) = config_err {
            app.toast(
                ToastKind::Warn,
                format!("config invalid, using defaults ({})", e),
            );
        }
        app
    }

    /// Constructor body shared by `new` (host config) and `new_test`
    /// (in-memory defaults). Keep both behavior-identical apart from the
    /// config source.
    fn with_config(target: String, config: crate::config::Config) -> Self {
        // Resolve the field map from the (possibly just-loaded) config; a
        // broken walls_file falls back to the built-in map with a warning.
        let (field_map, field_warn) = crate::field::resolve(&config);
        let mut app = App {
            store: Store::new(),
            target,
            connected: false,
            server_info: String::new(),
            connected_since: None,
            runtime_at_disconnect: None,
            last_link_diagnostic: None,
            session_announced: HashSet::new(),
            reconcile_deadline: None,
            reconcile_max_deadline: None,
            last_announce_at: None,
            config,
            config_saver: None,
            expanded: HashSet::new(),
            tree_cursor: 0,
            tree_scroll: 0,
            focus: Focus::Tree,
            prev_focus: Focus::Tree,
            preset_cursor: 0,
            active_preset: None,
            preset_dirty: false,
            watchlist: Vec::new(),
            last_watchlist: None,
            last_active_preset: None,
            watchlist_cursor: 0,
            watchlist_scroll: 0,
            watchlist_vscroll: 0,
            mode: Mode::Normal,
            query: TextInput::new(),
            search_matches: Vec::new(),
            search_cursor: 0,
            edit_topic: None,
            edit_source_topic: None,
            edit_type_hint: None,
            edit_retained: false,
            edit_input: TextInput::new(),
            edit_error: None,
            connect_input: TextInput::new(),
            connect_cursor: 0,
            prompt_kind: PromptKind::AddTarget,
            prompt_input: TextInput::new(),
            prompt_error: None,
            clear_preset_slot: None,
            pending_editor: None,
            #[cfg(test)]
            env_editor_override: None,
            picker_cursor: 0,
            palette_query: TextInput::new(),
            palette_matches: Vec::new(),
            palette_cursor: 0,
            theme_query: TextInput::new(),
            theme_matches: Vec::new(),
            theme_cursor: 0,
            theme_preview_saved: None,
            chooser_dir: None,
            chooser_kind: None,
            chooser_options: Vec::new(),
            chooser_active: None,
            chooser_pending: None,
            chooser_cursor: 0,
            value_view_topic: None,
            value_view_scroll: 0,
            value_view_max_scroll: None,
            hide_internal_topics: false,
            hud_width: 120,
            hud_left_width: 72,
            toasts: Vec::new(),
            show_pose_trail: true,
            fms_red: None,
            field_view: None,
            field_map,
            field_map_gen: next_field_map_gen(),
            theme: crate::ui::theme::Theme::default_palette(),
            theme_gen: 0,
            settings_scroll: 0,
            settings_max_scroll: None,
            settings_table_cursor: 0,
            settings_table_scroll: 0,
            settings_table_editing: false,
            settings_table_input: TextInput::new(),
            settings_table_error: None,
            theme_return_to_settings: false,
            layout: LayoutCache::default(),
            matcher: fuzzy_matcher::skim::SkimMatcherV2::default(),
            topology_gen: 0,
            watchlist_gen: 0,
            tree_cache: std::cell::RefCell::new(None),
            watchlist_grouped_cache: std::cell::RefCell::new(None),
            preset_slots_cache: std::cell::RefCell::new(None),
            legacy_presets_cache: std::cell::RefCell::new((None, None, Vec::new())),
        };
        if let Some(w) = field_warn {
            app.toast(ToastKind::Warn, format!("{} — using built-in map", w));
        }
        app.reload_ui_settings();
        // Restore the persisted watchlist (same `prefix/*` glob format the
        // presets use) so a restart never loses the operator's view. Globs
        // re-expand live, so cards for topics the robot publishes later are
        // adopted automatically.
        app.watchlist = app
            .config
            .last_view
            .iter()
            .map(|t| match t.strip_suffix("/*") {
                Some(p) => MatrixSource::Glob(p.to_string()),
                None => MatrixSource::Topic(t.clone()),
            })
            .collect();
        if !app.config.last_view.is_empty() {
            let matched = app.with_preset_slots(|slots| {
                slots.iter().enumerate().find_map(|(idx, ps)| {
                    ps.as_ref()
                        .filter(|p| p.topics == app.config.last_view)
                        .map(|_| idx)
                })
            });
            app.active_preset = matched;
        }
        app
    }

    pub fn attach_config_saver(&mut self, saver: crate::ops::ConfigSaver) {
        self.config_saver = Some(saver);
    }

    pub fn flush_config_saver(&self) {
        if let Some(saver) = &self.config_saver {
            saver.flush();
        }
    }

    pub fn save_config_async(&mut self) {
        if let Some(saver) = &self.config_saver {
            saver.enqueue(self.config.clone(), ToastKind::Warn);
        } else if let Err(e) = self.config.save() {
            self.toast(ToastKind::Warn, format!("save config: {}", e));
        }
    }

    pub fn save_config_sync_warn(&mut self) {
        if let Some(saver) = &self.config_saver {
            saver.save_and_flush(self.config.clone(), ToastKind::Warn);
        } else if let Err(e) = self.config.save() {
            self.toast(ToastKind::Warn, format!("save config: {}", e));
        }
    }

    pub fn save_config_sync_err(&mut self) {
        if let Some(saver) = &self.config_saver {
            saver.save_and_flush(self.config.clone(), ToastKind::Error);
        } else if let Err(e) = self.config.save() {
            self.toast(ToastKind::Error, format!("save config: {}", e));
        }
    }

    pub fn bump_topology_gen(&mut self) {
        self.topology_gen = self.topology_gen.wrapping_add(1);
    }

    pub fn bump_watchlist_gen(&mut self) {
        self.watchlist_gen = self.watchlist_gen.wrapping_add(1);
    }

    pub(super) fn bump_theme_gen(&mut self) {
        self.theme_gen = next_theme_gen();
    }

    pub fn clamped_tree_splits(&self) -> (u16, u16) {
        (
            self.config.ui.tree_width_pct.clamp(20, 60),
            self.config.ui.tree_height_pct.clamp(30, 85),
        )
    }

    /// Re-resolve the active `Theme` and validate split bounds from `config.ui`.
    /// Any warnings are emitted in a single aggregated toast so the stack never overflows.
    /// Returns `true` if any warnings were emitted.
    pub fn reload_ui_settings(&mut self) -> bool {
        let (theme, mut warnings) = crate::ui::theme::Theme::from_settings(&self.config.ui);
        self.theme = theme;
        self.theme_gen = next_theme_gen();
        if !(20..=60).contains(&self.config.ui.tree_width_pct) {
            let raw = self.config.ui.tree_width_pct;
            let clamped = raw.clamp(20, 60);
            warnings.push(format!("tree_width_pct {}→{}", raw, clamped));
        }
        if !(30..=85).contains(&self.config.ui.tree_height_pct) {
            let raw = self.config.ui.tree_height_pct;
            let clamped = raw.clamp(30, 85);
            warnings.push(format!("tree_height_pct {}→{}", raw, clamped));
        }
        if !warnings.is_empty() {
            self.toast(
                ToastKind::Warn,
                format!("ui config: {}", warnings.join("; ")),
            );
            return true;
        }
        false
    }

    /// Test-only constructor: in-memory default config, never reads or
    /// writes the host's config.json until a test exercises a save path
    /// (and `RIONT_CONFIG` then redirects that to a scratch file — see
    /// `tests_tui.rs`).
    #[cfg(test)]
    pub fn new_test(target: String) -> Self {
        Self::with_config(target, crate::config::Config::with_defaults())
    }

    pub fn resolve_configured_editor(&self) -> Option<(String, EditorSource)> {
        #[cfg(test)]
        if let Some((ref visual, ref editor)) = self.env_editor_override {
            return resolve_editor_from(
                self.config.system.editor.as_deref(),
                visual.as_deref(),
                editor.as_deref(),
            );
        }
        let visual = std::env::var("VISUAL").ok();
        let editor = std::env::var("EDITOR").ok();
        resolve_editor_from(
            self.config.system.editor.as_deref(),
            visual.as_deref(),
            editor.as_deref(),
        )
    }

    // ------------------------------------------------------------------
    // Update intake (from client task)
    // ------------------------------------------------------------------

    pub(crate) fn effective_generation(&self) -> WpilibGeneration {
        let store_gen = self.store.wpilib_generation();
        if store_gen != WpilibGeneration::Unknown {
            store_gen
        } else {
            helpers::infer_generation_from_target(&self.target)
        }
    }

    pub(crate) fn effective_ssh_restart(&self) -> (String, bool, String, bool) {
        let is_2027 = self.effective_generation() == WpilibGeneration::Wpilib2027;
        let raw_user = self.config.system.ssh_user.trim();
        let (user, user_adapted) = if is_2027
            && (raw_user.is_empty()
                || raw_user.eq_ignore_ascii_case("auto")
                || raw_user == crate::config::ROBORIO_SSH_USER)
        {
            (crate::config::SYSTEMCORE_SSH_USER.to_string(), true)
        } else if !is_2027 && (raw_user.is_empty() || raw_user.eq_ignore_ascii_case("auto")) {
            (crate::config::ROBORIO_SSH_USER.to_string(), false)
        } else {
            (raw_user.to_string(), false)
        };

        let raw_cmd = self.config.system.restart_cmd.trim();
        let (cmd, cmd_adapted) = if is_2027
            && (raw_cmd.is_empty()
                || raw_cmd.eq_ignore_ascii_case("auto")
                || raw_cmd == crate::config::ROBORIO_RESTART_CMD)
        {
            (crate::config::SYSTEMCORE_RESTART_CMD.to_string(), true)
        } else if !is_2027 && (raw_cmd.is_empty() || raw_cmd.eq_ignore_ascii_case("auto")) {
            (crate::config::ROBORIO_RESTART_CMD.to_string(), false)
        } else {
            (raw_cmd.to_string(), false)
        };

        (user, user_adapted, cmd, cmd_adapted)
    }

    fn refresh_fms_red(&mut self) {
        if let Some((_, td)) = lookup_store_topic(&self.store, "DriverStation/AllianceStationID") {
            if let Some(NtValue::Int(id)) = td.current.as_ref() {
                self.fms_red = match *id {
                    1..=3 => Some(true),
                    4..=6 => Some(false),
                    _ => None,
                };
                return;
            }
        }
        if let Some((_, td)) = lookup_store_topic(&self.store, "DriverStation/IsRedAlliance") {
            if let Some(NtValue::Boolean(b)) = td.current.as_ref() {
                self.fms_red = Some(*b);
                return;
            }
        }
        if let Some((_, td)) = lookup_store_topic(&self.store, "FMSInfo/IsRedAlliance") {
            if let Some(NtValue::Boolean(b)) = td.current.as_ref() {
                self.fms_red = Some(*b);
                return;
            }
        }
        self.fms_red = None;
    }

    pub fn apply_values(&mut self, batch: Vec<(String, NtValue, u64)>, now: std::time::Instant) {
        let mut fms_dirty = false;
        for (name, v, ts) in batch {
            // Alliance color for field cards: exact DS/FMS topics, never
            // inferred from pose topic names. None = neutral (bench).
            if is_fms_alliance_topic(&name) {
                fms_dirty = true;
            }
            if self.reconcile_deadline.is_some() {
                self.session_announced.insert(name.clone());
            }
            let (is_new, _became_pose) = self.store.apply_value(&name, v, ts, now);
            if is_new && self.reconcile_deadline.is_some() {
                self.last_announce_at = Some(now);
            }
        }
        if fms_dirty {
            self.refresh_fms_red();
        }
    }

    pub fn mark_topic_announced(&mut self, name: &str) {
        if self.reconcile_deadline.is_some() && !self.session_announced.contains(name) {
            self.session_announced.insert(name.to_string());
            self.last_announce_at = Some(std::time::Instant::now());
        }
    }

    pub fn clear_fms_if_removed(&mut self, name: &str) {
        if is_fms_alliance_topic(name) {
            self.refresh_fms_red();
        }
    }

    pub fn set_link_diagnostic(&mut self, category: String, detail: String) {
        self.last_link_diagnostic = Some((category, detail, std::time::Instant::now()));
    }

    /// Drop stale "ghost" topics carried over from before a reconnect once the
    /// new session's initial announce window has elapsed.
    pub fn maybe_reconcile_stale_topics(&mut self, now: std::time::Instant) -> bool {
        if !self.connected {
            return false;
        }
        let Some(min_deadline) = self.reconcile_deadline else {
            return false;
        };
        if now < min_deadline {
            return false;
        }
        let quiet_elapsed = self
            .last_announce_at
            .is_none_or(|t| now.saturating_duration_since(t) >= std::time::Duration::from_secs(1));
        let max_reached = self.reconcile_max_deadline.is_some_and(|m| now >= m);
        if !quiet_elapsed && !max_reached {
            return false;
        }
        self.reconcile_deadline = None;
        self.reconcile_max_deadline = None;
        self.last_announce_at = None;
        let announced = std::mem::take(&mut self.session_announced);
        if announced.is_empty() {
            // Guard against clearing the tree if the server hasn't announced anything yet.
            return false;
        }
        let before = self.store.topics.len();
        let stale: Vec<String> = self
            .store
            .topics
            .keys()
            .filter(|k| !announced.contains(*k))
            .cloned()
            .collect();
        let mut fms_dirty = false;
        for name in stale {
            self.store.remove_topic(&name);
            if is_fms_alliance_topic(&name) {
                fms_dirty = true;
            }
        }
        if fms_dirty {
            self.refresh_fms_red();
        }
        if self.store.topics.len() != before {
            self.bump_topology_gen();
            self.clamp_watchlist_cursor();
            let tree_len = self.with_tree_rows(|r| r.len());
            self.tree_cursor = self.tree_cursor.min(tree_len.saturating_sub(1));
            return true;
        }
        false
    }

    /// Post-publish verification result (see `NtUpdate::PublishVerified`):
    /// the engine read the topic back over a second connection. A matching
    /// value confirms the edit silently — the success toast from the edit
    /// itself is the last word. A different value (the robot overrode the
    /// write, or the server never accepted it) or no read-back at all gets
    /// an honest warning, because the user may act on a value that did not
    /// actually stick.
    pub fn on_publish_verified(
        &mut self,
        topic: &str,
        written: &NtValue,
        actual: &Option<NtValue>,
    ) {
        match actual {
            Some(v) if written.approx_eq(v) => {
                // Authoritative confirmation: reflect the read-back in the
                // store when it is not already present (the live-edit path
                // already applied a local echo; applying again would
                // double-count the edit in Hz and reset Δ, whereas the
                // offline-queued path had no local echo yet).
                let already_current = self
                    .store
                    .topics
                    .get(topic)
                    .and_then(|t| t.current.as_ref())
                    .is_some_and(|cur| cur.approx_eq(v));
                if !already_current {
                    let server_ts = self
                        .store
                        .topics
                        .get(topic)
                        .and_then(|t| t.last_server_ts)
                        .unwrap_or(0);
                    self.store
                        .apply_value(topic, v.clone(), server_ts, std::time::Instant::now());
                }
            }
            Some(v) => {
                // The read-back is authoritative: the robot holds a value
                // different from what we wrote (it overrode the edit, or
                // the write never landed). Reflect it in the store so the
                // tree/inspector stop showing a value the robot does not
                // hold, and warn.
                let server_ts = self
                    .store
                    .topics
                    .get(topic)
                    .and_then(|t| t.last_server_ts)
                    .unwrap_or(0);
                self.store
                    .apply_value(topic, v.clone(), server_ts, std::time::Instant::now());
                self.toast(
                    ToastKind::Warn,
                    format!(
                        "{} = {} — edit not confirmed, robot reads {}",
                        topic,
                        written.format(),
                        v.format()
                    ),
                )
            }
            None => self.toast(
                ToastKind::Warn,
                format!(
                    "{} = {} — edit not confirmed (no read-back)",
                    topic,
                    written.format()
                ),
            ),
        }
    }

    pub fn set_connected(&mut self, info: String) {
        self.connected = true;
        self.server_info = info;
        // RUNTIME restarts from zero on EVERY connect: a robot-code
        // restart drops the link, so a fresh session is a fresh counter.
        let now = std::time::Instant::now();
        self.connected_since = Some(now);
        self.runtime_at_disconnect = None;
        self.session_announced.clear();
        if self.store.topics.is_empty() {
            self.reconcile_deadline = None;
            self.reconcile_max_deadline = None;
            self.last_announce_at = None;
        } else {
            self.reconcile_deadline = Some(now + std::time::Duration::from_secs(2));
            self.reconcile_max_deadline = Some(now + std::time::Duration::from_secs(5));
            self.last_announce_at = Some(now);
        }
    }

    /// The link is down: a session died, or the client is already trying
    /// again. Deliberately silent — RIONT auto-reconnects forever, so a drop
    /// is routine operation, not an error the operator must act on; the
    /// HUD's animated `DISCONNECTED` is the whole signal.
    ///
    /// RUNTIME freezes at the value the session reached (and restarts from
    /// zero on reconnect). The freeze is IDEMPOTENT: a retry loop reports
    /// this state every attempt, and recomputing the freeze each time would
    /// walk RUNTIME forward while the link is down.
    pub fn set_disconnected(&mut self) {
        self.connected = false;
        self.reconcile_deadline = None;
        self.reconcile_max_deadline = None;
        self.last_announce_at = None;
        if self.runtime_at_disconnect.is_none() {
            if let Some(since) = self.connected_since {
                self.runtime_at_disconnect = Some(since.elapsed());
            }
        }
    }

    /// Drop toasts past their severity-scaled TTL.
    pub fn prune_toasts(&mut self) {
        self.toasts
            .retain(|t| t.born.elapsed().as_millis() < Self::toast_ttl_ms(t.kind));
    }

    /// Severity-scaled toast lifetimes, anchored on TOAST_TTL_MS: transient
    /// confirmations flash for the base 3.5s, while diagnostics linger —
    /// an error's reason string is the only record of why something failed,
    /// and 3.5s is not long enough to read it (let alone notice it after
    /// glancing back at the robot).
    pub(super) fn toast_ttl_ms(kind: ToastKind) -> u128 {
        match kind {
            ToastKind::Info | ToastKind::Success => TOAST_TTL_MS,
            ToastKind::Warn => 6_000,
            ToastKind::Error => 10_000,
        }
    }

    pub fn toast(&mut self, kind: ToastKind, msg: impl Into<String>) {
        self.toasts.push(Toast {
            kind,
            msg: msg.into(),
            born: std::time::Instant::now(),
        });
        if self.toasts.len() > 4 {
            let excess = self.toasts.len() - 4;
            self.toasts.drain(..excess);
        }
    }

    // ------------------------------------------------------------------
    // Tree model
    // ------------------------------------------------------------------

    fn tree_cache_key(&self) -> u64 {
        let mut h = FNV_OFFSET;
        fnv_u64(&mut h, self.store.topology_gen);
        fnv_usize(&mut h, self.store.topics.len());
        fnv_u64(&mut h, self.topology_gen);
        fnv_byte(&mut h, u8::from(self.hide_internal_topics));
        fnv_usize(&mut h, self.expanded.len());
        let mut expanded_sum = 0u64;
        for k in &self.expanded {
            expanded_sum = expanded_sum.wrapping_add(fnv_str_hash(k));
        }
        fnv_u64(&mut h, expanded_sum);
        h
    }

    /// Borrow-free clone avoidance for cached topic tree rows.
    pub fn with_tree_rows<R>(&self, f: impl FnOnce(&[crate::ui::tree::TreeRow]) -> R) -> R {
        let key = self.tree_cache_key();
        let needs_rebuild = {
            let cache = self.tree_cache.borrow();
            !matches!(&*cache, Some((k, _)) if *k == key)
        };
        if needs_rebuild {
            let rows =
                crate::ui::tree::build_tree(&self.store, &self.expanded, self.hide_internal_topics);
            *self.tree_cache.borrow_mut() = Some((key, rows));
        }
        let cache = self.tree_cache.borrow();
        let slice = cache.as_ref().map(|(_, v)| v.as_slice()).unwrap_or(&[]);
        f(slice)
    }

    /// The path under the current tree cursor: Some(topic name) if the row
    /// is a topic, Some(dir path) for directories, None if out of range.
    pub fn cursor_path(&self) -> Option<(String, bool)> {
        self.with_tree_rows(|rows| {
            rows.get(self.tree_cursor)
                .map(|r| (r.path.clone(), r.is_topic))
        })
    }

    pub(super) fn expand_ancestors(&mut self, topic: &str) {
        let mut path = String::new();
        let mut parts = topic
            .strip_prefix('/')
            .unwrap_or(topic)
            .split('/')
            .peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                break;
            }
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(part);
            if self.expanded.insert(path.clone()) {
                self.bump_topology_gen();
            }
        }
    }
}

/// True if any `/`-separated segment of `topic` (ignoring a leading `/`) starts
/// with `.` or `$` (NT4 metadata/schema/internal entries).
pub(crate) fn is_internal_topic(topic: &str) -> bool {
    topic
        .strip_prefix('/')
        .unwrap_or(topic)
        .split('/')
        .any(|seg| seg.starts_with('.') || seg.starts_with('$'))
}

fn is_fms_alliance_topic(name: &str) -> bool {
    let norm = name.strip_prefix('/').unwrap_or(name);
    matches!(
        norm,
        "DriverStation/AllianceStationID" | "DriverStation/IsRedAlliance" | "FMSInfo/IsRedAlliance"
    )
}

pub(super) fn next_field_map_gen() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub(super) fn next_theme_gen() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
