//! Interactive settings table modal (`Mode::SettingsTable`, `,` key).

use super::*;
use crate::ui::theme::{Theme, THEME_PRESETS};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

const TREE_WIDTH_MIN: u16 = 20;
const TREE_WIDTH_MAX: u16 = 60;

const TREE_HEIGHT_MIN: u16 = 30;
const TREE_HEIGHT_MAX: u16 = 85;

const SPLIT_STEP: u16 = 5;

const ROBOT_DIM_MIN: f64 = 0.10;
const ROBOT_DIM_MAX: f64 = 3.00;
const ROBOT_DIM_DEFAULT: f64 = 0.9;
const ROBOT_DIM_STEP: f64 = 0.05;

/// Logical grouping headers displayed in the interactive settings table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Appearance,
    Field,
    Navigation,
    System,
}

impl SettingsSection {
    pub fn label(self) -> &'static str {
        match self {
            SettingsSection::Appearance => "APPEARANCE",
            SettingsSection::Field => "FIELD",
            SettingsSection::Navigation => "NAVIGATION",
            SettingsSection::System => "SYSTEM",
        }
    }
}

/// Ordered rows rendered and manipulated inside the interactive settings table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsRow {
    Theme,
    TreeWidthPct,
    TreeHeightPct,
    MouseSupport,
    FieldAlliance,
    FieldMap,
    RobotLengthM,
    RobotWidthM,
    PoseTrail,
    HideInternalTopics,
    ExternalEditor,
    SshUser,
    RestartCmd,
    OpenConfigFile,
}

pub const SETTINGS_ROWS: &[SettingsRow] = &[
    SettingsRow::Theme,
    SettingsRow::TreeWidthPct,
    SettingsRow::TreeHeightPct,
    SettingsRow::MouseSupport,
    SettingsRow::FieldAlliance,
    SettingsRow::FieldMap,
    SettingsRow::RobotLengthM,
    SettingsRow::RobotWidthM,
    SettingsRow::PoseTrail,
    SettingsRow::HideInternalTopics,
    SettingsRow::ExternalEditor,
    SettingsRow::SshUser,
    SettingsRow::RestartCmd,
    SettingsRow::OpenConfigFile,
];

impl SettingsRow {
    pub fn section(self) -> SettingsSection {
        match self {
            SettingsRow::Theme
            | SettingsRow::TreeWidthPct
            | SettingsRow::TreeHeightPct
            | SettingsRow::MouseSupport => SettingsSection::Appearance,
            SettingsRow::FieldAlliance
            | SettingsRow::FieldMap
            | SettingsRow::RobotLengthM
            | SettingsRow::RobotWidthM
            | SettingsRow::PoseTrail => SettingsSection::Field,
            SettingsRow::HideInternalTopics => SettingsSection::Navigation,
            SettingsRow::ExternalEditor
            | SettingsRow::SshUser
            | SettingsRow::RestartCmd
            | SettingsRow::OpenConfigFile => SettingsSection::System,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SettingsRow::Theme => "Theme",
            SettingsRow::TreeWidthPct => "Tree Width (%)",
            SettingsRow::TreeHeightPct => "Tree Height (%)",
            SettingsRow::MouseSupport => "Mouse Support",
            SettingsRow::FieldAlliance => "Alliance",
            SettingsRow::FieldMap => "Field Map",
            SettingsRow::RobotLengthM => "Robot Length (m)",
            SettingsRow::RobotWidthM => "Robot Width (m)",
            SettingsRow::PoseTrail => "Pose Trail (session)",
            SettingsRow::HideInternalTopics => "Hide Internal (session)",
            SettingsRow::ExternalEditor => "External Editor",
            SettingsRow::SshUser => "SSH User",
            SettingsRow::RestartCmd => "Restart Command",
            SettingsRow::OpenConfigFile => "Open config.json",
        }
    }

    pub fn control_hint(self) -> &'static str {
        match self {
            SettingsRow::Theme => "h/l cycle · Enter picker",
            SettingsRow::TreeWidthPct | SettingsRow::TreeHeightPct => "h/l ±5 · Enter edit",
            SettingsRow::MouseSupport
            | SettingsRow::FieldAlliance
            | SettingsRow::PoseTrail
            | SettingsRow::HideInternalTopics => "Enter/Spc toggle",
            SettingsRow::FieldMap => "h/l cycle · Enter next",
            SettingsRow::RobotLengthM | SettingsRow::RobotWidthM => "h/l ±0.05 · Enter edit",
            SettingsRow::ExternalEditor => "Enter edit · blank=default",
            SettingsRow::SshUser | SettingsRow::RestartCmd => "Enter edit",
            SettingsRow::OpenConfigFile => "Enter open",
        }
    }
}

fn step_u16(val: u16, min: u16, max: u16, step: u16, forward: bool) -> u16 {
    let clamped = val.clamp(min, max);
    if forward {
        clamped.saturating_add(step).min(max)
    } else {
        clamped.saturating_sub(step).max(min)
    }
}

fn parse_split_pct(raw: &str, min: u16, max: u16) -> Result<u16, String> {
    let trimmed = raw.trim();
    let num = trimmed.strip_suffix('%').map(str::trim).unwrap_or(trimmed);
    match num.parse::<u16>() {
        Ok(v) if (min..=max).contains(&v) => Ok(v),
        _ => Err(format!("enter an integer between {} and {}", min, max)),
    }
}

fn step_robot_dim(val: f64, forward: bool) -> f64 {
    let base = if val.is_finite() {
        val.clamp(ROBOT_DIM_MIN, ROBOT_DIM_MAX)
    } else {
        ROBOT_DIM_DEFAULT
    };
    let delta = if forward {
        ROBOT_DIM_STEP
    } else {
        -ROBOT_DIM_STEP
    };
    let stepped = ((base + delta) * 100.0).round() / 100.0;
    stepped.clamp(ROBOT_DIM_MIN, ROBOT_DIM_MAX)
}

fn parse_robot_dim(raw: &str) -> Result<f64, String> {
    let trimmed = raw.trim();
    let num = trimmed
        .strip_suffix(['m', 'M'])
        .map(str::trim)
        .unwrap_or(trimmed);
    match num.parse::<f64>() {
        Ok(v) if v.is_finite() && (ROBOT_DIM_MIN..=ROBOT_DIM_MAX).contains(&v) => Ok(v),
        _ => Err("enter a number between 0.10 and 3.00".into()),
    }
}

fn parse_non_empty(raw: &str, err_msg: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        Err(err_msg.to_string())
    } else {
        Ok(trimmed.to_string())
    }
}

fn parse_ssh_user(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.chars().any(char::is_whitespace) {
        Err("ssh user cannot contain spaces or start with '-'".into())
    } else {
        Ok(trimmed.to_string())
    }
}

impl App {
    pub(super) fn open_settings_table(&mut self) {
        self.mode = Mode::SettingsTable;
        self.cancel_settings_table_edit();
        self.settings_table_cursor = self
            .settings_table_cursor
            .min(SETTINGS_ROWS.len().saturating_sub(1));
    }

    pub(super) fn cancel_settings_table_edit(&mut self) {
        self.settings_table_editing = false;
        self.settings_table_input.clear();
        self.settings_table_error = None;
    }

    fn current_settings_row(&self) -> SettingsRow {
        SETTINGS_ROWS[self.settings_table_cursor.min(SETTINGS_ROWS.len() - 1)]
    }

    fn begin_settings_inline_edit(&mut self, initial: Option<String>) {
        self.settings_table_editing = true;
        self.settings_table_error = None;
        match initial {
            Some(s) => self.settings_table_input.set_selected(s),
            None => self.settings_table_input.clear(),
        }
    }

    fn toggle_hide_internal_topics(&mut self) {
        self.hide_internal_topics = !self.hide_internal_topics;
        self.bump_topology_gen();
        self.bump_watchlist_gen();
        let tree_len = self.with_tree_rows(|r| r.len());
        self.tree_cursor = self.tree_cursor.min(tree_len.saturating_sub(1));
        self.clamp_watchlist_cursor();
    }

    pub(super) fn handle_settings_table(&mut self, key: KeyEvent) -> UiAction {
        if self.settings_table_editing {
            match key.code {
                KeyCode::Esc => self.cancel_settings_table_edit(),
                KeyCode::Enter => match self.commit_settings_table_edit() {
                    Ok(()) => self.cancel_settings_table_edit(),
                    Err(msg) => self.settings_table_error = Some(msg),
                },
                _ => {
                    let before = self.settings_table_input.as_str().to_string();
                    if self.settings_table_input.handle_key(key)
                        && self.settings_table_input.as_str() != before
                    {
                        self.settings_table_error = None;
                    }
                }
            }
            return UiAction::None;
        }

        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return UiAction::None;
        }

        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                self.settings_table_error = None;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.settings_table_cursor =
                    (self.settings_table_cursor + 1).min(SETTINGS_ROWS.len() - 1);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.settings_table_cursor = self.settings_table_cursor.saturating_sub(1);
            }
            KeyCode::Char('g') => {
                self.settings_table_cursor = 0;
            }
            KeyCode::Char('G') => {
                self.settings_table_cursor = SETTINGS_ROWS.len() - 1;
            }
            KeyCode::Char('h') | KeyCode::Left => {
                return self.step_settings_row(self.current_settings_row(), false);
            }
            KeyCode::Char('l') | KeyCode::Right => {
                return self.step_settings_row(self.current_settings_row(), true);
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                return self.activate_settings_row(self.current_settings_row());
            }
            KeyCode::Char('r') => {
                return self.reset_settings_row(self.current_settings_row());
            }
            _ => {}
        }
        UiAction::None
    }

    fn step_settings_row(&mut self, row: SettingsRow, forward: bool) -> UiAction {
        match row {
            SettingsRow::Theme => {
                let len = THEME_PRESETS.len();
                let cur = self.active_theme_preset_index();
                let next = if forward {
                    (cur + 1) % len
                } else {
                    (cur + len - 1) % len
                };
                let preset = &THEME_PRESETS[next];
                self.config.ui.theme = preset.id.to_string();
                self.theme = Theme::from_preset_with_overrides(preset.id, &self.config.ui.colors).0;
                self.bump_theme_gen();
                self.save_config_sync_err();
                UiAction::None
            }
            SettingsRow::TreeWidthPct => {
                self.config.ui.tree_width_pct = step_u16(
                    self.config.ui.tree_width_pct,
                    TREE_WIDTH_MIN,
                    TREE_WIDTH_MAX,
                    SPLIT_STEP,
                    forward,
                );
                self.save_config_sync_err();
                UiAction::None
            }
            SettingsRow::TreeHeightPct => {
                self.config.ui.tree_height_pct = step_u16(
                    self.config.ui.tree_height_pct,
                    TREE_HEIGHT_MIN,
                    TREE_HEIGHT_MAX,
                    SPLIT_STEP,
                    forward,
                );
                self.save_config_sync_err();
                UiAction::None
            }
            SettingsRow::MouseSupport => {
                self.config.ui.mouse = !self.config.ui.mouse;
                self.save_config_sync_err();
                UiAction::SyncMouse(self.config.ui.mouse)
            }
            SettingsRow::FieldAlliance => {
                self.config.field.alliance =
                    if self.config.field.alliance.eq_ignore_ascii_case("red") {
                        "blue".into()
                    } else {
                        "red".into()
                    };
                self.save_config_sync_err();
                UiAction::None
            }
            SettingsRow::FieldMap => {
                let maps = crate::field::BUILTIN_MAPS;
                let len = maps.len();
                let next_idx = match maps.iter().position(|n| *n == self.field_map.name) {
                    Some(pos) => {
                        if forward {
                            (pos + 1) % len
                        } else {
                            (pos + len - 1) % len
                        }
                    }
                    None => 0,
                };
                self.config.field.map = maps[next_idx].to_string();
                self.config.field.walls_file = None;
                self.reload_field_map();
                self.save_config_sync_err();
                UiAction::None
            }
            SettingsRow::RobotLengthM => {
                self.config.field.robot_length_m =
                    step_robot_dim(self.config.field.robot_length_m, forward);
                self.save_config_sync_err();
                UiAction::None
            }
            SettingsRow::RobotWidthM => {
                self.config.field.robot_width_m =
                    step_robot_dim(self.config.field.robot_width_m, forward);
                self.save_config_sync_err();
                UiAction::None
            }
            SettingsRow::PoseTrail => {
                self.show_pose_trail = !self.show_pose_trail;
                UiAction::None
            }
            SettingsRow::HideInternalTopics => {
                self.toggle_hide_internal_topics();
                UiAction::None
            }
            SettingsRow::ExternalEditor
            | SettingsRow::SshUser
            | SettingsRow::RestartCmd
            | SettingsRow::OpenConfigFile => UiAction::None,
        }
    }

    pub(super) fn activate_settings_row(&mut self, row: SettingsRow) -> UiAction {
        match row {
            SettingsRow::Theme => {
                self.theme_return_to_settings = true;
                self.open_theme_picker();
                UiAction::None
            }
            SettingsRow::TreeWidthPct => {
                let val = self
                    .config
                    .ui
                    .tree_width_pct
                    .clamp(TREE_WIDTH_MIN, TREE_WIDTH_MAX);
                self.begin_settings_inline_edit(Some(val.to_string()));
                UiAction::None
            }
            SettingsRow::TreeHeightPct => {
                let val = self
                    .config
                    .ui
                    .tree_height_pct
                    .clamp(TREE_HEIGHT_MIN, TREE_HEIGHT_MAX);
                self.begin_settings_inline_edit(Some(val.to_string()));
                UiAction::None
            }
            SettingsRow::MouseSupport
            | SettingsRow::FieldAlliance
            | SettingsRow::FieldMap
            | SettingsRow::PoseTrail
            | SettingsRow::HideInternalTopics => self.step_settings_row(row, true),
            SettingsRow::RobotLengthM => {
                let val = self.config.field.robot_length_m;
                self.begin_settings_inline_edit(Some(format!("{:.2}", val)));
                UiAction::None
            }
            SettingsRow::RobotWidthM => {
                let val = self.config.field.robot_width_m;
                self.begin_settings_inline_edit(Some(format!("{:.2}", val)));
                UiAction::None
            }
            SettingsRow::ExternalEditor => {
                let existing = self.config.system.editor.clone();
                self.begin_settings_inline_edit(existing);
                UiAction::None
            }
            SettingsRow::SshUser => {
                let existing = self.config.system.ssh_user.clone();
                self.begin_settings_inline_edit(Some(existing));
                UiAction::None
            }
            SettingsRow::RestartCmd => {
                let existing = self.config.system.restart_cmd.clone();
                self.begin_settings_inline_edit(Some(existing));
                UiAction::None
            }
            SettingsRow::OpenConfigFile => {
                self.mode = Mode::Normal;
                self.settings_table_error = None;
                self.exec_command(Command::SettingsOpen)
            }
        }
    }

    fn commit_settings_table_edit(&mut self) -> Result<(), String> {
        let row = self.current_settings_row();
        let raw = self.settings_table_input.as_str().to_string();
        match row {
            SettingsRow::TreeWidthPct => {
                let v = parse_split_pct(&raw, TREE_WIDTH_MIN, TREE_WIDTH_MAX)?;
                self.config.ui.tree_width_pct = v;
                self.save_config_sync_err();
                Ok(())
            }
            SettingsRow::TreeHeightPct => {
                let v = parse_split_pct(&raw, TREE_HEIGHT_MIN, TREE_HEIGHT_MAX)?;
                self.config.ui.tree_height_pct = v;
                self.save_config_sync_err();
                Ok(())
            }
            SettingsRow::RobotLengthM => {
                let v = parse_robot_dim(&raw)?;
                self.config.field.robot_length_m = v;
                self.save_config_sync_err();
                Ok(())
            }
            SettingsRow::RobotWidthM => {
                let v = parse_robot_dim(&raw)?;
                self.config.field.robot_width_m = v;
                self.save_config_sync_err();
                Ok(())
            }
            SettingsRow::ExternalEditor => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    self.config.system.editor = None;
                } else {
                    helpers::parse_editor_command_detailed(trimmed).map_err(str::to_string)?;
                    self.config.system.editor = Some(trimmed.to_string());
                }
                self.save_config_sync_err();
                Ok(())
            }
            SettingsRow::SshUser => {
                let v = parse_ssh_user(&raw)?;
                self.config.system.ssh_user = v;
                self.save_config_sync_err();
                Ok(())
            }
            SettingsRow::RestartCmd => {
                let v = parse_non_empty(&raw, "restart command cannot be empty")?;
                self.config.system.restart_cmd = v;
                self.save_config_sync_err();
                Ok(())
            }
            SettingsRow::Theme
            | SettingsRow::MouseSupport
            | SettingsRow::FieldAlliance
            | SettingsRow::FieldMap
            | SettingsRow::PoseTrail
            | SettingsRow::HideInternalTopics
            | SettingsRow::OpenConfigFile => Ok(()),
        }
    }

    fn reset_settings_row(&mut self, row: SettingsRow) -> UiAction {
        match row {
            SettingsRow::Theme => {
                let default_theme = crate::config::UiSettings::default().theme;
                self.config.ui.theme = default_theme.clone();
                self.theme =
                    Theme::from_preset_with_overrides(&default_theme, &self.config.ui.colors).0;
                self.bump_theme_gen();
                self.save_config_sync_err();
                UiAction::None
            }
            SettingsRow::TreeWidthPct => {
                self.config.ui.tree_width_pct = crate::config::UiSettings::default().tree_width_pct;
                self.save_config_sync_err();
                UiAction::None
            }
            SettingsRow::TreeHeightPct => {
                self.config.ui.tree_height_pct =
                    crate::config::UiSettings::default().tree_height_pct;
                self.save_config_sync_err();
                UiAction::None
            }
            SettingsRow::MouseSupport => {
                let default_mouse = crate::config::UiSettings::default().mouse;
                self.config.ui.mouse = default_mouse;
                self.save_config_sync_err();
                UiAction::SyncMouse(default_mouse)
            }
            SettingsRow::FieldAlliance => {
                self.config.field.alliance = crate::config::FieldSettings::default().alliance;
                self.save_config_sync_err();
                UiAction::None
            }
            SettingsRow::FieldMap => {
                let defaults = crate::config::FieldSettings::default();
                self.config.field.map = defaults.map;
                self.config.field.walls_file = defaults.walls_file;
                self.reload_field_map();
                self.save_config_sync_err();
                UiAction::None
            }
            SettingsRow::RobotLengthM => {
                self.config.field.robot_length_m =
                    crate::config::FieldSettings::default().robot_length_m;
                self.save_config_sync_err();
                UiAction::None
            }
            SettingsRow::RobotWidthM => {
                self.config.field.robot_width_m =
                    crate::config::FieldSettings::default().robot_width_m;
                self.save_config_sync_err();
                UiAction::None
            }
            SettingsRow::PoseTrail => {
                self.show_pose_trail = true;
                UiAction::None
            }
            SettingsRow::HideInternalTopics => {
                if self.hide_internal_topics {
                    self.toggle_hide_internal_topics();
                }
                UiAction::None
            }
            SettingsRow::ExternalEditor => {
                self.config.system.editor = crate::config::SystemSettings::default().editor;
                self.save_config_sync_err();
                UiAction::None
            }
            SettingsRow::SshUser => {
                self.config.system.ssh_user = crate::config::SystemSettings::default().ssh_user;
                self.save_config_sync_err();
                UiAction::None
            }
            SettingsRow::RestartCmd => {
                self.config.system.restart_cmd =
                    crate::config::SystemSettings::default().restart_cmd;
                self.save_config_sync_err();
                UiAction::None
            }
            SettingsRow::OpenConfigFile => UiAction::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempConfig {
        dir: std::path::PathBuf,
        path: std::path::PathBuf,
    }

    impl TempConfig {
        fn new(label: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "riont-settings-test-{}-{}-{}",
                label,
                std::process::id(),
                seq
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp config dir");
            let path = dir.join("config.json");
            crate::config::set_test_path(path.clone());
            TempConfig { dir, path }
        }
    }

    impl Drop for TempConfig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::empty())
    }

    #[test]
    fn split_pct_validation_and_stepping() {
        assert_eq!(step_u16(35, 20, 60, 5, true), 40);
        assert_eq!(step_u16(58, 20, 60, 5, true), 60);
        assert_eq!(step_u16(22, 20, 60, 5, false), 20);
        assert_eq!(step_u16(5, 20, 60, 5, true), 25);
        assert_eq!(step_u16(99, 30, 85, 5, false), 80);

        assert_eq!(parse_split_pct("45", 20, 60), Ok(45));
        assert_eq!(parse_split_pct(" 60% ", 20, 60), Ok(60));
        assert_eq!(
            parse_split_pct("19", 20, 60),
            Err("enter an integer between 20 and 60".into())
        );
        assert_eq!(
            parse_split_pct("86%", 30, 85),
            Err("enter an integer between 30 and 85".into())
        );
        assert_eq!(
            parse_split_pct("abc", 30, 85),
            Err("enter an integer between 30 and 85".into())
        );
    }

    #[test]
    fn robot_dim_validation_and_stepping() {
        assert_eq!(step_robot_dim(0.9, true), 0.95);
        assert_eq!(step_robot_dim(0.95, true), 1.0);
        assert_eq!(step_robot_dim(0.10, false), 0.10);
        assert_eq!(step_robot_dim(2.98, true), 3.00);
        assert_eq!(step_robot_dim(f64::NAN, true), 0.95);

        assert_eq!(parse_robot_dim("0.78"), Ok(0.78));
        assert_eq!(parse_robot_dim(" 1.25 m "), Ok(1.25));
        assert_eq!(parse_robot_dim("0.9M"), Ok(0.9));
        for bad in ["", "0.09", "3.01", "NaN", "inf", "-inf", "-0.5", "0.9mm"] {
            assert_eq!(
                parse_robot_dim(bad),
                Err("enter a number between 0.10 and 3.00".into()),
                "input={bad:?}"
            );
        }
    }

    #[test]
    fn non_empty_text_validation() {
        assert_eq!(parse_non_empty("  lvuser  ", "empty"), Ok("lvuser".into()));
        assert_eq!(
            parse_non_empty("   ", "ssh user cannot be empty"),
            Err("ssh user cannot be empty".into())
        );
    }

    #[test]
    fn inline_edit_esc_cancels_edit_only_and_invalid_stays_open() {
        let _cfg = TempConfig::new("inline");
        let mut app = App::new_test("127.0.0.1:5810".into());
        app.open_settings_table();
        app.settings_table_cursor = SETTINGS_ROWS
            .iter()
            .position(|r| *r == SettingsRow::TreeWidthPct)
            .unwrap();

        app.handle_settings_table(key(KeyCode::Enter));
        assert!(app.settings_table_editing);
        assert_eq!(app.settings_table_input.as_str(), "35");

        // Invalid input keeps editing open with an error.
        app.settings_table_input.set("12".into());
        app.handle_settings_table(key(KeyCode::Enter));
        assert!(app.settings_table_editing);
        assert_eq!(
            app.settings_table_error.as_deref(),
            Some("enter an integer between 20 and 60")
        );
        assert_eq!(app.config.ui.tree_width_pct, 35);

        // Esc cancels inline edit ONLY and stays in Mode::SettingsTable.
        app.handle_settings_table(key(KeyCode::Esc));
        assert!(!app.settings_table_editing);
        assert_eq!(app.settings_table_error, None);
        assert_eq!(app.mode, Mode::SettingsTable);

        // Second Esc closes the settings table.
        app.handle_settings_table(key(KeyCode::Esc));
        assert_eq!(app.mode, Mode::Normal);
    }

    #[test]
    fn mouse_sync_and_session_toggles_do_not_persist_unexpectedly() {
        let cfg = TempConfig::new("mouse-session");
        let mut app = App::new_test("127.0.0.1:5810".into());
        app.open_settings_table();

        // Toggle MouseSupport -> emits SyncMouse(false) and saves.
        app.settings_table_cursor = SETTINGS_ROWS
            .iter()
            .position(|r| *r == SettingsRow::MouseSupport)
            .unwrap();
        assert_eq!(
            app.handle_settings_table(key(KeyCode::Char(' '))),
            UiAction::SyncMouse(false)
        );
        assert!(!app.config.ui.mouse);
        assert!(cfg.path.exists());

        // Reset MouseSupport -> emits SyncMouse(true).
        assert_eq!(
            app.handle_settings_table(key(KeyCode::Char('r'))),
            UiAction::SyncMouse(true)
        );
        assert!(app.config.ui.mouse);

        // Remove saved file to assert session-only toggles do not write to disk.
        std::fs::remove_file(&cfg.path).expect("remove temp config");
        app.settings_table_cursor = SETTINGS_ROWS
            .iter()
            .position(|r| *r == SettingsRow::PoseTrail)
            .unwrap();
        app.handle_settings_table(key(KeyCode::Enter));
        assert!(!app.show_pose_trail);
        assert!(!cfg.path.exists());

        app.settings_table_cursor = SETTINGS_ROWS
            .iter()
            .position(|r| *r == SettingsRow::HideInternalTopics)
            .unwrap();
        app.handle_settings_table(key(KeyCode::Char(' ')));
        assert!(app.hide_internal_topics);
        assert!(!cfg.path.exists());
    }

    #[test]
    fn hide_internal_topics_bumps_gens_and_clamps_cursors() {
        let mut app = App::new_test("127.0.0.1:5810".into());
        app.apply_values(
            vec![
                (".meta/a".into(), NtValue::Boolean(true), 1),
                ("Drive/a".into(), NtValue::Double(1.0), 2),
            ],
            std::time::Instant::now(),
        );
        app.watchlist = vec![
            MatrixSource::Glob(".meta".into()),
            MatrixSource::Topic("Drive/a".into()),
        ];
        app.tree_cursor = 1;
        app.watchlist_cursor = 1;
        let topo_before = app.topology_gen;
        let watch_before = app.watchlist_gen;

        app.open_settings_table();
        app.settings_table_cursor = SETTINGS_ROWS
            .iter()
            .position(|r| *r == SettingsRow::HideInternalTopics)
            .unwrap();
        app.handle_settings_table(key(KeyCode::Char(' ')));

        assert!(app.hide_internal_topics);
        assert_ne!(app.topology_gen, topo_before);
        assert_ne!(app.watchlist_gen, watch_before);
        assert_eq!(app.tree_cursor, 0);
        assert_eq!(app.watchlist_cursor, 0);
    }

    #[test]
    fn ctrl_c_cancels_inline_edit_before_closing_and_ctrl_keys_ignored() {
        let _cfg = TempConfig::new("ctrl-c");
        let mut app = App::new_test("127.0.0.1:5810".into());
        app.config.ui.tree_width_pct = 45;
        app.open_settings_table();
        app.settings_table_cursor = SETTINGS_ROWS
            .iter()
            .position(|r| *r == SettingsRow::TreeWidthPct)
            .unwrap();

        // Ctrl+R / Ctrl+L / Ctrl+Q must not reset, step, or close while browsing.
        for c in ['r', 'l', 'q'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
            assert_eq!(app.mode, Mode::SettingsTable);
            assert_eq!(app.config.ui.tree_width_pct, 45);
        }

        app.handle_key(key(KeyCode::Enter));
        assert!(app.settings_table_editing);

        // First Ctrl+C cancels inline edit only.
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(!app.settings_table_editing);
        assert_eq!(app.mode, Mode::SettingsTable);

        // Second Ctrl+C closes the settings table.
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert_eq!(app.mode, Mode::Normal);
    }

    #[test]
    fn ssh_user_validation_rejects_options_and_whitespace() {
        assert_eq!(parse_ssh_user("  lvuser  "), Ok("lvuser".into()));
        for bad in ["", "   ", "-oProxyCommand=x", "a b"] {
            assert_eq!(
                parse_ssh_user(bad),
                Err("ssh user cannot contain spaces or start with '-'".into()),
                "input={bad:?}"
            );
        }

        let _cfg = TempConfig::new("ssh-user");
        let mut app = App::new_test("127.0.0.1:5810".into());
        app.open_settings_table();
        app.settings_table_cursor = SETTINGS_ROWS
            .iter()
            .position(|r| *r == SettingsRow::SshUser)
            .unwrap();
        for bad in ["-oProxyCommand=x", "a b"] {
            app.handle_settings_table(key(KeyCode::Enter));
            app.settings_table_input.set(bad.into());
            app.handle_settings_table(key(KeyCode::Enter));
            assert!(app.settings_table_editing);
            assert_eq!(
                app.settings_table_error.as_deref(),
                Some("ssh user cannot contain spaces or start with '-'")
            );
            assert_eq!(app.config.system.ssh_user, "admin");
            app.handle_settings_table(key(KeyCode::Esc));
        }
    }

    #[test]
    fn untouched_select_all_enter_commits_numeric_row_without_theme_reload() {
        let cfg = TempConfig::new("select-all-commit");
        let mut app = App::new_test("127.0.0.1:5810".into());
        app.open_settings_table();
        app.settings_table_cursor = SETTINGS_ROWS
            .iter()
            .position(|r| *r == SettingsRow::TreeWidthPct)
            .unwrap();
        let theme_gen_before = app.theme_gen;
        let toasts_before = app.toasts.len();

        app.handle_settings_table(key(KeyCode::Enter));
        assert!(app.settings_table_editing);
        assert!(app.settings_table_input.select_all);
        assert_eq!(app.settings_table_input.as_str(), "35");

        app.handle_settings_table(key(KeyCode::Enter));
        assert!(!app.settings_table_editing);
        assert_eq!(app.settings_table_error, None);
        assert_eq!(app.config.ui.tree_width_pct, 35);
        assert_eq!(app.theme_gen, theme_gen_before);
        assert_eq!(app.toasts.len(), toasts_before);
        assert!(cfg.path.exists());
    }
}
