//! Keyboard input routing for normal mode, panes, and overlays.

use super::helpers::{lookup_store_topic, parse_value};
use super::*;
use crate::config::SavedTarget;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

pub(crate) type ChooserInspectInfo = (ChooserKind, Option<String>, Option<String>, Option<String>);

fn rect_contains(r: ratatui::layout::Rect, col: u16, row: u16) -> bool {
    col >= r.x
        && col < r.x.saturating_add(r.width)
        && row >= r.y
        && row < r.y.saturating_add(r.height)
}

impl App {
    pub fn handle_key(&mut self, key: KeyEvent) -> UiAction {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            // Ctrl-C carries shell "cancel" muscle memory: in overlays and
            // modals it cancels exactly like Esc (a stray Ctrl-C must not
            // quit and lose unpinned work); only in Normal mode does it quit.
            return match self.mode {
                Mode::Search
                | Mode::Edit
                | Mode::Connect
                | Mode::Palette
                | Mode::Prompt
                | Mode::ConfirmClearPreset
                | Mode::ConfirmOpenEditor
                | Mode::PickTarget
                | Mode::PickPreset
                | Mode::SettingsView
                | Mode::SettingsTable
                | Mode::FieldView
                | Mode::PickOption
                | Mode::ValueView
                | Mode::ThemePicker => {
                    self.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::empty()))
                }
                Mode::Normal => UiAction::Quit,
            };
        }

        match self.mode {
            Mode::Normal => self.handle_normal(key),
            Mode::Search => self.handle_search(key),
            Mode::Edit => self.handle_edit(key),
            Mode::Connect => self.handle_connect(key),
            Mode::Palette => self.handle_palette(key),
            Mode::Prompt => self.handle_prompt(key),
            Mode::PickTarget => self.handle_pick_target(key),
            Mode::PickPreset => self.handle_pick_preset(key),
            Mode::ConfirmClearPreset => self.handle_confirm_clear_preset(key),
            Mode::ConfirmOpenEditor => self.handle_confirm_open_editor(key),
            Mode::SettingsView => self.handle_settings_view(key),
            Mode::SettingsTable => self.handle_settings_table(key),
            Mode::FieldView => self.handle_field_view(key),
            Mode::PickOption => self.handle_pick_option(key),
            Mode::ValueView => self.handle_value_view(key),
            Mode::ThemePicker => self.handle_theme_picker(key),
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> UiAction {
        if !self.config.ui.mouse {
            return UiAction::None;
        }
        let is_left_down = matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left));
        let is_scroll_up = matches!(mouse.kind, MouseEventKind::ScrollUp);
        let is_scroll_down = matches!(mouse.kind, MouseEventKind::ScrollDown);
        if !is_left_down && !is_scroll_up && !is_scroll_down {
            return UiAction::None;
        }
        let col = mouse.column;
        let row = mouse.row;

        if self.mode != Mode::Normal {
            if is_left_down {
                if self.mode == Mode::SettingsTable {
                    if let Some(rect) = self.layout.overlay_rect {
                        if !rect_contains(rect, col, row) {
                            self.cancel_settings_table_edit();
                            self.mode = Mode::Normal;
                            return UiAction::None;
                        }
                    }
                    if let Some((idx, _)) = self
                        .layout
                        .settings_table_row_rects
                        .iter()
                        .find(|(_, r)| rect_contains(*r, col, row))
                        .copied()
                    {
                        let idx = idx.min(SETTINGS_ROWS.len().saturating_sub(1));
                        if idx == self.settings_table_cursor {
                            if !self.settings_table_editing {
                                return self.activate_settings_row(SETTINGS_ROWS[idx]);
                            }
                        } else {
                            if self.settings_table_editing {
                                self.cancel_settings_table_edit();
                            }
                            self.settings_table_cursor = idx;
                        }
                    }
                    return UiAction::None;
                }
                if let Some(rect) = self.layout.overlay_rect {
                    if !rect_contains(rect, col, row) {
                        return self.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::empty()));
                    }
                }
                return UiAction::None;
            }
            match self.mode {
                Mode::SettingsView => {
                    if is_scroll_down {
                        let next = self.settings_scroll.saturating_add(1);
                        self.settings_scroll = match self.settings_max_scroll {
                            Some(max) => next.min(max),
                            None => next,
                        };
                    } else {
                        self.settings_scroll = self.settings_scroll.saturating_sub(1);
                    }
                }
                Mode::SettingsTable => {
                    if !self.settings_table_editing {
                        let len = SETTINGS_ROWS.len();
                        if is_scroll_down {
                            self.settings_table_cursor =
                                (self.settings_table_cursor + 1).min(len.saturating_sub(1));
                        } else {
                            self.settings_table_cursor =
                                self.settings_table_cursor.saturating_sub(1);
                        }
                    }
                }
                Mode::Search => {
                    let len = self.search_matches.len();
                    if is_scroll_down {
                        self.search_cursor = (self.search_cursor + 1).min(len.saturating_sub(1));
                    } else {
                        self.search_cursor = self.search_cursor.saturating_sub(1);
                    }
                }
                Mode::Palette => {
                    let len = self.palette_matches.len();
                    if is_scroll_down {
                        self.palette_cursor = (self.palette_cursor + 1).min(len.saturating_sub(1));
                    } else {
                        self.palette_cursor = self.palette_cursor.saturating_sub(1);
                    }
                }
                Mode::ThemePicker => {
                    let len = self.theme_matches.len();
                    if len > 0 {
                        let old_cursor = self.theme_cursor;
                        if is_scroll_down {
                            self.theme_cursor = (self.theme_cursor + 1).min(len - 1);
                        } else {
                            self.theme_cursor = self.theme_cursor.saturating_sub(1);
                        }
                        if self.theme_cursor != old_cursor {
                            self.apply_theme_preview();
                        }
                    }
                }
                Mode::PickTarget => {
                    let len = self.config.saved_targets.len();
                    if is_scroll_down {
                        self.picker_cursor = (self.picker_cursor + 1).min(len.saturating_sub(1));
                    } else {
                        self.picker_cursor = self.picker_cursor.saturating_sub(1);
                    }
                }
                Mode::PickPreset => {
                    let len = self.occupied_preset_slots().len();
                    if is_scroll_down {
                        self.picker_cursor = (self.picker_cursor + 1).min(len.saturating_sub(1));
                    } else {
                        self.picker_cursor = self.picker_cursor.saturating_sub(1);
                    }
                }
                Mode::Connect => {
                    let len = self.config.picker_targets().len();
                    if is_scroll_down {
                        self.connect_cursor = (self.connect_cursor + 1).min(len.saturating_sub(1));
                    } else {
                        self.connect_cursor = self.connect_cursor.saturating_sub(1);
                    }
                }
                Mode::PickOption => {
                    let len = self.chooser_options.len();
                    if is_scroll_down {
                        self.chooser_cursor = (self.chooser_cursor + 1).min(len.saturating_sub(1));
                    } else {
                        self.chooser_cursor = self.chooser_cursor.saturating_sub(1);
                    }
                }
                Mode::ValueView => {
                    if is_scroll_down {
                        let next = self.value_view_scroll.saturating_add(1);
                        self.value_view_scroll = match self.value_view_max_scroll {
                            Some(max) => next.min(max),
                            None => next,
                        };
                    } else {
                        self.value_view_scroll = self.value_view_scroll.saturating_sub(1);
                    }
                }
                _ => {}
            }
            return UiAction::None;
        }

        if is_left_down {
            if let Some(i) = self
                .layout
                .preset_pills
                .iter()
                .position(|opt| opt.is_some_and(|r| rect_contains(r, col, row)))
            {
                self.refresh_legacy_presets_now();
                if self.with_preset_slots(|s| s.get(i).and_then(|o| o.as_ref()).is_some()) {
                    self.apply_preset(i);
                } else {
                    self.toast(
                        ToastKind::Warn,
                        format!("preset slot {} is empty — press p to save", i + 1),
                    );
                }
            } else if rect_contains(self.layout.tree_area, col, row) {
                let was_tree = self.focus == Focus::Tree;
                self.focus = Focus::Tree;
                if rect_contains(self.layout.tree_inner, col, row) {
                    let row_idx = self
                        .layout
                        .tree_scroll_start
                        .saturating_add((row - self.layout.tree_inner.y) as usize);
                    let hit = self
                        .with_tree_rows(|rows| rows.get(row_idx).map(|r| (r.is_topic, r.depth)));
                    if let Some((is_topic, depth)) = hit {
                        let indent = u16::try_from(depth.saturating_mul(2).min(TREE_INDENT_MAX))
                            .unwrap_or(u16::MAX);
                        let glyph_x = self.layout.tree_inner.x.saturating_add(indent);
                        let on_glyph =
                            !is_topic && col >= glyph_x && col < glyph_x.saturating_add(3);
                        let reclick_dir = was_tree && row_idx == self.tree_cursor && !is_topic;
                        self.tree_cursor = row_idx;
                        if on_glyph || reclick_dir {
                            self.toggle_fold();
                        }
                    }
                }
            } else if rect_contains(self.layout.watchlist_area, col, row) {
                self.focus = Focus::Watchlist;
                if let Some((idx, _)) = self
                    .layout
                    .watchlist_card_rects
                    .iter()
                    .find(|(_, r)| rect_contains(*r, col, row))
                    .copied()
                {
                    let n = self.with_watchlist_grouped(|g| g.len());
                    if n > 0 {
                        let old_cursor = self.watchlist_cursor;
                        let next = idx.min(n - 1);
                        self.watchlist_cursor = next;
                        if next != old_cursor {
                            let cols = self.watch_cols_layout();
                            let old_col = cols
                                .iter()
                                .position(|(s, cnt)| old_cursor >= *s && old_cursor < s + cnt);
                            let new_col = cols
                                .iter()
                                .position(|(s, cnt)| next >= *s && next < s + cnt);
                            if old_col != new_col {
                                self.watchlist_vscroll = 0;
                            }
                        }
                    }
                }
            }
            // inspector_area is passive: clicks change neither focus nor state.
            return UiAction::None;
        }

        if rect_contains(self.layout.tree_area, col, row) {
            let n = self.with_tree_rows(|r| r.len());
            if n > 0 {
                self.tree_cursor = if is_scroll_down {
                    self.tree_cursor.saturating_add(3).min(n - 1)
                } else {
                    self.tree_cursor.saturating_sub(3)
                };
            }
        } else if rect_contains(self.layout.watchlist_area, col, row) {
            let n = self.with_watchlist_grouped(|g| g.len());
            if n > 0 {
                let old_cursor = self.watchlist_cursor;
                let next = if is_scroll_down {
                    old_cursor.saturating_add(1).min(n - 1)
                } else {
                    old_cursor.saturating_sub(1)
                };
                self.watchlist_cursor = next;
                if next != old_cursor {
                    let cols = self.watch_cols_layout();
                    let old_col = cols
                        .iter()
                        .position(|(s, cnt)| old_cursor >= *s && old_cursor < s + cnt);
                    let new_col = cols
                        .iter()
                        .position(|(s, cnt)| next >= *s && next < s + cnt);
                    if old_col != new_col {
                        self.watchlist_vscroll = 0;
                    }
                }
            }
        }
        UiAction::None
    }

    fn handle_normal(&mut self, key: KeyEvent) -> UiAction {
        match key.code {
            KeyCode::Char('q') => return UiAction::Quit,
            // Global commands available from either focus.
            KeyCode::Char(':') => {
                self.open_palette();
                return UiAction::None;
            }
            KeyCode::Char(',') => {
                self.open_settings_table();
                return UiAction::None;
            }
            KeyCode::Char('l') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return UiAction::ClearTerminal;
            }
            KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.open_palette();
                return UiAction::None;
            }
            KeyCode::Char('p') => {
                if self.focus == Focus::Presets {
                    self.focus = self.prev_focus;
                } else {
                    self.refresh_legacy_presets_now();
                    self.prev_focus = self.focus;
                    self.focus = Focus::Presets;
                    if let Some(a) = self.active_preset {
                        self.preset_cursor = a.min(8);
                    }
                }
                return UiAction::None;
            }
            KeyCode::Char('/') => {
                self.mode = Mode::Search;
                self.query.clear();
                self.search_matches.clear();
                self.search_cursor = 0;
                // Seed with every topic path.
                self.recompute_matches();
                return UiAction::None;
            }
            KeyCode::Char('c') => {
                // Connection Picker: select and connect only.
                self.mode = Mode::Connect;
                self.connect_input.clear();
                self.connect_cursor = 0;
                return UiAction::None;
            }
            KeyCode::Char(c) if c.is_ascii_digit() && c != '0' => {
                // Workspace presets: 1-9 load numbered preset slots.
                self.apply_preset(c.to_digit(10).unwrap() as usize - 1);
                return UiAction::None;
            }
            KeyCode::Char('u') => {
                // One-level undo for the last destructive watchlist
                // transition (preset load / Clear All). Global, like the
                // preset digits, so it works from either pane.
                self.restore_previous_watchlist();
                return UiAction::None;
            }
            _ => {}
        }
        match self.focus {
            Focus::Tree => self.handle_tree_key(key),
            Focus::Watchlist => self.handle_watchlist_key(key),
            Focus::Presets => self.handle_presets_key(key),
        }
    }

    fn handle_presets_key(&mut self, key: KeyEvent) -> UiAction {
        match key.code {
            KeyCode::Esc | KeyCode::Tab | KeyCode::BackTab => {
                self.focus = self.prev_focus;
            }
            KeyCode::Char('k') | KeyCode::Right | KeyCode::Char('l') => {
                self.preset_cursor = (self.preset_cursor + 1).min(8);
            }
            KeyCode::Char('j') | KeyCode::Left | KeyCode::Char('h') => {
                self.preset_cursor = self.preset_cursor.saturating_sub(1);
            }
            KeyCode::Char('g') => {
                self.preset_cursor = 0;
            }
            KeyCode::Char('G') => {
                self.preset_cursor = 8;
            }
            KeyCode::Char(' ') => {
                self.open_save_preset(self.preset_cursor);
            }
            KeyCode::Enter => {
                if self.with_preset_slots(|s| s[self.preset_cursor].is_some()) {
                    self.apply_preset(self.preset_cursor);
                } else {
                    self.open_save_preset(self.preset_cursor);
                }
            }
            KeyCode::Char('r') => {
                self.open_rename_preset(self.preset_cursor);
            }
            KeyCode::Char('x') | KeyCode::Delete => {
                if self.with_preset_slots(|s| s[self.preset_cursor].is_some()) {
                    self.clear_preset_slot = Some(self.preset_cursor);
                    self.mode = Mode::ConfirmClearPreset;
                } else {
                    self.toast(
                        ToastKind::Info,
                        format!("preset slot {} is empty", self.preset_cursor + 1),
                    );
                }
            }
            _ => {}
        }
        UiAction::None
    }

    fn handle_tree_key(&mut self, key: KeyEvent) -> UiAction {
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                let n = self.with_tree_rows(|r| r.len());
                if self.tree_cursor + 1 < n {
                    self.tree_cursor += 1;
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.tree_cursor = self.tree_cursor.saturating_sub(1);
            }
            KeyCode::Char('g') => self.tree_cursor = 0,
            KeyCode::Char('G') => {
                let n = self.with_tree_rows(|r| r.len());
                self.tree_cursor = n.saturating_sub(1);
            }

            // h toggles: collapsed dir unfolds, expanded dir folds. l and
            // Left/Right are aliases so the fold direction never has to be
            // memorized.
            KeyCode::Char('h') | KeyCode::Char('l') | KeyCode::Left | KeyCode::Right => {
                self.toggle_fold();
            }

            // Enter edits the cursor topic, as the README keymap documents
            // and the watchlist pane already does; on a directory it folds
            // like h/l.
            KeyCode::Enter => {
                if let Some((path, is_topic)) = self.cursor_path() {
                    if is_topic {
                        self.open_topic_action(path);
                    } else {
                        self.toggle_fold();
                    }
                }
            }

            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = Focus::Watchlist;
            }

            KeyCode::Char(' ') => {
                // Pin/unpin the cursor item to the watchlist.
                self.toggle_pin_cursor();
            }

            KeyCode::Char('W') => {
                // Alias of Space on a directory: pin the whole subtree.
                if let Some((path, is_topic)) = self.cursor_path() {
                    let src = if is_topic {
                        MatrixSource::Topic(path.clone())
                    } else {
                        MatrixSource::Glob(path.clone())
                    };
                    if !self.watchlist.contains(&src) {
                        self.watchlist.push(src);
                        self.bump_watchlist_gen();
                        self.toast(ToastKind::Success, format!("pinned {} to watchlist", path));
                    }
                    self.persist_watchlist();
                    self.clamp_watchlist_cursor();
                }
            }

            KeyCode::Char('e') => {
                if let Some((path, is_topic)) = self.cursor_path() {
                    if is_topic {
                        self.open_topic_action(path);
                    } else if let Some((dir, kind, options, active, pending, default)) =
                        self.chooser_for_dir_or_selected(&path)
                    {
                        self.begin_pick_option(dir, kind, options, active, pending, default);
                    } else if let Some((value_topic, tune_topic, editable)) =
                        self.robust_tunable_info(&path)
                    {
                        if !editable {
                            self.toast(ToastKind::Warn, "topic is read-only");
                        } else {
                            self.begin_edit_robust_tunable(value_topic, tune_topic);
                        }
                    }
                }
            }

            KeyCode::Char('i') => {
                if let Some((topic, true)) = self.cursor_path() {
                    self.begin_value_view(topic);
                }
            }

            _ => {}
        }
        UiAction::None
    }

    fn handle_watchlist_key(&mut self, key: KeyEvent) -> UiAction {
        let n = self.with_watchlist_grouped(|g| g.len());
        if n == 0 {
            // Card keys are all dead on an empty canvas, but the global
            // keys (q / / : c 1-9) still work — handle_normal intercepts
            // them before focus dispatch. Tab/Esc return focus to the tree.
            if matches!(key.code, KeyCode::Tab | KeyCode::BackTab | KeyCode::Esc) {
                self.focus = Focus::Tree;
            }
            return UiAction::None;
        }
        let c = self.watchlist_cursor;
        match key.code {
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Esc => {
                self.focus = Focus::Tree;
            }
            KeyCode::Char('j')
            | KeyCode::Down
            | KeyCode::Char('k')
            | KeyCode::Up
            | KeyCode::Char('h')
            | KeyCode::Left
            | KeyCode::Char('l')
            | KeyCode::Right
            | KeyCode::Char('g')
            | KeyCode::Char('G') => {
                // Column-major reading order: j/k step through cards down a column
                // (and into the next column at the bottom); h/l jump between columns.
                let cols = self.watch_cols_layout();
                let cur_col = cols
                    .iter()
                    .position(|(s, cnt)| c >= *s && c < s + cnt)
                    .unwrap_or(0);
                let mut next = c;
                match key.code {
                    KeyCode::Char('j') | KeyCode::Down => {
                        next = (c + 1).min(n.saturating_sub(1));
                    }
                    KeyCode::Char('k') | KeyCode::Up => {
                        next = c.saturating_sub(1);
                    }
                    KeyCode::Char('h') | KeyCode::Left => {
                        if cur_col > 0 {
                            let offset = c - cols[cur_col].0;
                            let (ps, pc) = cols[cur_col - 1];
                            next = ps + offset.min(pc.saturating_sub(1));
                        }
                    }
                    KeyCode::Char('l') | KeyCode::Right => {
                        if cur_col + 1 < cols.len() {
                            let offset = c - cols[cur_col].0;
                            let (ps, pc) = cols[cur_col + 1];
                            next = ps + offset.min(pc.saturating_sub(1));
                        }
                    }
                    KeyCode::Char('g') => next = 0,
                    KeyCode::Char('G') => next = n.saturating_sub(1),
                    _ => unreachable!(),
                }
                self.watchlist_cursor = next;
                let new_col = cols
                    .iter()
                    .position(|(s, cnt)| next >= *s && next < s + cnt)
                    .unwrap_or(0);
                if new_col != cur_col {
                    // Column change: the vertical follow restarts from the top of
                    // the newly entered column.
                    self.watchlist_vscroll = 0;
                }
            }
            KeyCode::Char('x') | KeyCode::Char(' ') => {
                // Dismiss the active card. On an overlay COMPOSITE that
                // means every member — destructive, so stash the previous
                // watchlist into the `u` undo slot and say so honestly.
                if let Some(topic) =
                    self.with_watchlist_grouped(|g| g.get(c).map(|(t, _)| t.clone()))
                {
                    let members = self.field_members(&topic);
                    if members.len() > 1 {
                        self.last_watchlist = Some(self.watchlist.clone());
                        for m in &members {
                            self.unpin_topic_inner(m, false);
                        }
                        self.persist_watchlist();
                        self.toast(
                            ToastKind::Warn,
                            format!("removed overlay: {} topics — u restores", members.len()),
                        );
                    } else {
                        self.unpin_topic(&topic);
                    }
                }
                // NOTE: the clamp can move the cursor into another column
                // without the h/l reset above running — the renderer's
                // scroll-into-view clamp self-corrects the v offset.
                self.clamp_watchlist_cursor();
            }
            KeyCode::Char('e') | KeyCode::Enter => {
                if let Some(topic) =
                    self.with_watchlist_grouped(|g| g.get(c).map(|(t, _)| t.clone()))
                {
                    self.open_topic_action(topic);
                }
            }
            KeyCode::Char('i') => {
                if let Some(topic) =
                    self.with_watchlist_grouped(|g| g.get(c).map(|(t, _)| t.clone()))
                {
                    self.begin_value_view(topic);
                }
            }
            KeyCode::Char('r') => {
                if let Some(topic) =
                    self.with_watchlist_grouped(|g| g.get(c).map(|(t, _)| t.clone()))
                {
                    self.reveal_in_tree(&topic);
                }
            }
            KeyCode::Char('J') => {
                self.move_watchlist_source(true);
            }
            KeyCode::Char('K') => {
                self.move_watchlist_source(false);
            }
            KeyCode::Char('o') => {
                // Overlay membership: merges field cards into ONE composite
                // field. Individual cards stay the default — o is opt-in
                // per topic, reversible with o, persisted in config.
                if let Some(topic) =
                    self.with_watchlist_grouped(|g| g.get(c).map(|(t, _)| t.clone()))
                {
                    if !self.is_field_card(&topic) {
                        self.toast(ToastKind::Info, "not a field topic");
                    } else {
                        let overlaid = &mut self.config.field.overlay_topics;
                        let msg = match overlaid.iter().position(|t| t == &topic) {
                            Some(pos) => {
                                overlaid.remove(pos);
                                "removed from overlay".to_string()
                            }
                            None => {
                                overlaid.push(topic.clone());
                                "added to overlay".to_string()
                            }
                        };
                        self.bump_watchlist_gen();
                        self.save_config_sync_err();
                        self.toast(ToastKind::Success, msg);
                    }
                }
            }
            KeyCode::Char('f') => {
                // Enlarged field view: only meaningful over a field card.
                if let Some(topic) =
                    self.with_watchlist_grouped(|g| g.get(c).map(|(t, _)| t.clone()))
                {
                    if self.is_field_card(&topic) {
                        self.field_view = Some(topic);
                        self.mode = Mode::FieldView;
                    } else {
                        self.toast(ToastKind::Info, "not a field topic");
                    }
                }
            }
            KeyCode::Char('v') => {
                // Toggle pose card between the braille field map and a
                // compact numeric card.
                if let Some(topic) =
                    self.with_watchlist_grouped(|g| g.get(c).map(|(t, _)| t.clone()))
                {
                    if self.can_toggle_field_card(&topic) {
                        self.toggle_pose_view_on(&topic);
                    } else {
                        self.toast(ToastKind::Info, "not a pose topic");
                    }
                }
            }
            _ => {}
        }
        UiAction::None
    }

    /// Enlarged field view: `f` closes (same key that opened it); Esc is
    /// the standard overlay escape; `v` collapses back to a compact numeric
    /// card. Everything else is ignored — the popup is a passive readout.
    fn handle_field_view(&mut self, key: KeyEvent) -> UiAction {
        match key.code {
            KeyCode::Char('f') | KeyCode::Esc => {
                self.mode = Mode::Normal;
                self.field_view = None;
                self.focus = Focus::Watchlist;
            }
            KeyCode::Char('v') => {
                let topic = self.field_view.take();
                self.mode = Mode::Normal;
                self.focus = Focus::Watchlist;
                if let Some(t) = topic {
                    self.toggle_pose_view_on(&t);
                }
            }
            _ => {}
        }
        UiAction::None
    }

    fn open_topic_action(&mut self, path: String) {
        if let Some((dir, kind, options, active, pending, default)) = self.chooser_for_path(&path) {
            self.begin_pick_option(dir, kind, options, active, pending, default);
        } else if let Some((value_topic, tune_topic, editable)) = self.robust_tunable_info(&path) {
            if !editable {
                self.toast(ToastKind::Warn, "topic is read-only");
            } else {
                self.begin_edit_robust_tunable(value_topic, tune_topic);
            }
        } else if self.is_writable(&path) {
            self.begin_edit_topic(path);
        } else if lookup_store_topic(&self.store, &path)
            .is_some_and(|(_, td)| td.data_type.is_writable())
        {
            self.toast(ToastKind::Warn, "topic is read-only");
        } else {
            self.toast(ToastKind::Error, "topic type not editable");
        }
    }

    fn clear_edit_state(&mut self) {
        self.edit_topic = None;
        self.edit_source_topic = None;
        self.edit_type_hint = None;
        self.edit_retained = false;
        self.edit_input.clear();
        self.edit_error = None;
    }

    fn begin_edit_topic(&mut self, topic: String) {
        let (resolved_topic, current_editable) = match lookup_store_topic(&self.store, &topic) {
            Some((k, t)) => (k.clone(), t.current.as_ref().map(|v| v.format_editable())),
            None => (topic, None),
        };
        self.mode = Mode::Edit;
        self.edit_topic = Some(resolved_topic);
        self.edit_source_topic = None;
        self.edit_type_hint = None;
        self.edit_retained = false;
        match current_editable {
            Some(s) => self.edit_input.set_selected(s),
            None => self.edit_input.clear(),
        }
        self.edit_error = None;
    }

    fn begin_edit_robust_tunable(&mut self, value_topic: String, tune_topic: String) {
        let (resolved_value_topic, value_editable, value_type_hint) =
            match lookup_store_topic(&self.store, &value_topic) {
                Some((k, t)) => (
                    k.clone(),
                    t.current.as_ref().map(|v| v.format_editable()),
                    Some(t.data_type),
                ),
                None => (value_topic, None, None),
            };
        let (resolved_tune_topic, tune_editable) =
            match lookup_store_topic(&self.store, &tune_topic) {
                Some((k, t)) => (k.clone(), t.current.as_ref().map(|v| v.format_editable())),
                None => (tune_topic, None),
            };
        let prefill = tune_editable.or(value_editable);
        self.mode = Mode::Edit;
        self.edit_topic = Some(resolved_tune_topic);
        self.edit_source_topic = Some(resolved_value_topic);
        self.edit_type_hint = value_type_hint;
        self.edit_retained = true;
        match prefill {
            Some(s) => self.edit_input.set_selected(s),
            None => self.edit_input.clear(),
        }
        self.edit_error = None;
    }

    fn publish_value_with_retained(
        &mut self,
        topic: String,
        value: NtValue,
        retained: bool,
    ) -> UiAction {
        // Honesty: the client re-queues offline publishes for the next
        // successful session, so claiming "published" while disconnected would
        // be a lie the pit crew acts on. Warn that it is queued instead.
        if self.connected {
            // Local echo: the NT4 server never sends a client's own publish
            // back to it (verified against ntcore), so without this the tree
            // and inspector would keep showing the pre-edit value forever even
            // though the write landed on the robot. Apply optimistically; the
            // engine then verifies the write with a read-back
            // (NtUpdate::PublishVerified).
            let server_ts = self
                .store
                .topics
                .get(&topic)
                .and_then(|t| t.last_server_ts)
                .unwrap_or(0);
            self.store
                .apply_value(&topic, value.clone(), server_ts, std::time::Instant::now());
            self.toast(
                ToastKind::Success,
                format!("published {} = {}", topic, value.format()),
            );
        } else {
            self.toast(
                ToastKind::Warn,
                format!(
                    "queued {} = {} — offline, will send on reconnect",
                    topic,
                    value.format()
                ),
            );
        }
        UiAction::Client(ClientCommand::Publish {
            topic,
            value,
            retained,
        })
    }

    fn handle_edit(&mut self, key: KeyEvent) -> UiAction {
        match key.code {
            KeyCode::Esc => {
                self.mode = Mode::Normal;
                self.clear_edit_state();
            }
            KeyCode::Enter => {
                let Some(topic) = self.edit_topic.clone() else {
                    self.mode = Mode::Normal;
                    self.clear_edit_state();
                    return UiAction::None;
                };
                if self.edit_input.select_all {
                    self.mode = Mode::Normal;
                    self.clear_edit_state();
                    return UiAction::None;
                }
                let hint = self
                    .edit_type_hint
                    .or_else(|| lookup_store_topic(&self.store, &topic).map(|(_, t)| t.data_type));
                match parse_value(self.edit_input.as_str(), hint) {
                    Ok(v) => {
                        let retained = self.edit_retained;
                        self.mode = Mode::Normal;
                        self.clear_edit_state();
                        return self.publish_value_with_retained(topic, v, retained);
                    }
                    Err(e) => {
                        self.edit_error = Some(e);
                    }
                }
            }
            _ => {
                let before = self.edit_input.as_str().to_string();
                if self.edit_input.handle_key(key) && self.edit_input.as_str() != before {
                    self.edit_error = None;
                }
            }
        }
        UiAction::None
    }

    #[allow(clippy::type_complexity)]
    fn chooser_for_dir(
        &self,
        dir: &str,
    ) -> Option<(
        String,
        ChooserKind,
        Vec<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> {
        let dir_norm = dir.strip_prefix('/').unwrap_or(dir);
        if dir_norm.is_empty() {
            return None;
        }
        let (type_key, type_td) = lookup_store_topic(&self.store, &format!("{dir_norm}/.type"))?;
        let kind = match type_td.current.as_ref() {
            Some(NtValue::Str(s)) if s == "String Chooser" => ChooserKind::StringChooser,
            Some(NtValue::Str(s)) if s == "Selectable" => ChooserKind::Selectable,
            _ => return None,
        };
        let (opts_key, opts_td) = lookup_store_topic(&self.store, &format!("{dir_norm}/options"))?;
        let options = match opts_td.current.as_ref() {
            Some(NtValue::StringArray(opts)) if !opts.is_empty() => opts.clone(),
            _ => return None,
        };
        let lookup_str = |leaf: &str| {
            let (_, td) = lookup_store_topic(&self.store, &format!("{dir_norm}/{leaf}"))?;
            match td.current.as_ref() {
                Some(NtValue::Str(s)) => Some(s.clone()),
                _ => None,
            }
        };
        let default = lookup_str("default");
        let (active, pending) = match kind {
            ChooserKind::StringChooser => {
                let active = ["selected", "active", "default"]
                    .into_iter()
                    .find_map(lookup_str);
                (active, None)
            }
            ChooserKind::Selectable => {
                let active = lookup_str("selected/value").or_else(|| default.clone());
                let pending = lookup_str("selected/tune").filter(|s| !s.is_empty());
                (active, pending)
            }
        };
        let has_leading_slash = type_key.starts_with('/')
            || opts_key.starts_with('/')
            || lookup_store_topic(&self.store, &format!("{dir_norm}/selected"))
                .is_some_and(|(k, _)| k.starts_with('/'))
            || lookup_store_topic(&self.store, &format!("{dir_norm}/selected/value"))
                .is_some_and(|(k, _)| k.starts_with('/'))
            || lookup_store_topic(&self.store, &format!("{dir_norm}/selected/tune"))
                .is_some_and(|(k, _)| k.starts_with('/'));
        let canonical_dir = if has_leading_slash {
            format!("/{dir_norm}")
        } else {
            dir_norm.to_string()
        };
        Some((canonical_dir, kind, options, active, pending, default))
    }

    #[allow(clippy::type_complexity)]
    fn chooser_for_dir_or_selected(
        &self,
        dir: &str,
    ) -> Option<(
        String,
        ChooserKind,
        Vec<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> {
        if let Some(found) = self.chooser_for_dir(dir) {
            return Some(found);
        }
        let norm = dir.strip_prefix('/').unwrap_or(dir);
        let parent = norm.strip_suffix("/selected")?;
        self.chooser_for_dir(parent)
            .filter(|found| found.1 == ChooserKind::Selectable)
    }

    #[allow(clippy::type_complexity)]
    fn chooser_for_member_topic(
        &self,
        path: &str,
    ) -> Option<(
        String,
        ChooserKind,
        Vec<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> {
        let norm = path.strip_prefix('/').unwrap_or(path);
        if let Some(parent) = norm
            .strip_suffix("/selected/value")
            .or_else(|| norm.strip_suffix("/selected/tune"))
        {
            if let Some(found) = self
                .chooser_for_dir(parent)
                .filter(|found| found.1 == ChooserKind::Selectable)
            {
                return Some(found);
            }
        }
        let (parent, leaf) = norm.rsplit_once('/')?;
        let found = self.chooser_for_dir(parent)?;
        let matches_leaf = match found.1 {
            ChooserKind::StringChooser => {
                matches!(leaf, "selected" | "active" | "default" | "options")
            }
            ChooserKind::Selectable => matches!(leaf, "options" | "default"),
        };
        matches_leaf.then_some(found)
    }

    pub(crate) fn is_chooser_dir(&self, dir: &str) -> bool {
        self.chooser_for_dir(dir).is_some()
    }

    pub(crate) fn is_chooser_selected_dir(&self, dir: &str) -> bool {
        let norm = dir.strip_prefix('/').unwrap_or(dir);
        let Some(parent) = norm.strip_suffix("/selected") else {
            return false;
        };
        matches!(
            self.chooser_for_dir(parent),
            Some((_, ChooserKind::Selectable, _, _, _, _))
        )
    }

    #[allow(clippy::type_complexity)]
    fn chooser_for_path(
        &self,
        path: &str,
    ) -> Option<(
        String,
        ChooserKind,
        Vec<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> {
        self.chooser_for_member_topic(path)
            .or_else(|| self.chooser_for_dir_or_selected(path))
    }

    pub(crate) fn chooser_info_for_inspect(&self, path_or_dir: &str) -> Option<ChooserInspectInfo> {
        let (_, kind, _, active, pending, default) = self.chooser_for_path(path_or_dir)?;
        let pending = pending.filter(|p| !p.is_empty() && active.as_deref() != Some(p.as_str()));
        Some((kind, active, pending, default))
    }

    fn is_selectable_type_dir(&self, dir_norm: &str) -> bool {
        if dir_norm.is_empty() {
            return false;
        }
        lookup_store_topic(&self.store, &format!("{dir_norm}/.type")).is_some_and(
            |(_, td)| matches!(td.current.as_ref(), Some(NtValue::Str(s)) if s == "Selectable"),
        )
    }

    pub(crate) fn robust_tunable_info(&self, path_or_dir: &str) -> Option<(String, String, bool)> {
        if self.chooser_for_path(path_or_dir).is_some()
            || self.is_chooser_dir(path_or_dir)
            || self.is_chooser_selected_dir(path_or_dir)
        {
            return None;
        }
        let norm = path_or_dir.strip_prefix('/').unwrap_or(path_or_dir);
        if norm.is_empty() {
            return None;
        }
        if let Some((parent, _)) = norm.rsplit_once('/') {
            if self.is_selectable_type_dir(parent) {
                return None;
            }
            if let Some((grandparent, _)) = parent.rsplit_once('/') {
                if self.is_selectable_type_dir(grandparent) {
                    return None;
                }
            }
        }
        let base = norm
            .strip_suffix("/value")
            .or_else(|| norm.strip_suffix("/tune"))
            .unwrap_or(norm);
        if base.is_empty() {
            return None;
        }
        let (value_key, value_td) = lookup_store_topic(&self.store, &format!("{base}/value"))?;
        if !value_td.robust {
            return None;
        }
        let canonical_base = value_key.strip_suffix("/value").unwrap_or(base);
        let (tune_topic, tune_editable) =
            match lookup_store_topic(&self.store, &format!("{base}/tune")) {
                Some((k, td)) => (k.clone(), td.mutable != Some(false)),
                None => (format!("{canonical_base}/tune"), true),
            };
        Some((
            value_key.clone(),
            tune_topic,
            value_td.is_editable() && tune_editable,
        ))
    }

    pub(crate) fn is_topic_effectively_editable(&self, path: &str) -> bool {
        if let Some((_, _, editable)) = self.robust_tunable_info(path) {
            return editable;
        }
        lookup_store_topic(&self.store, path).is_some_and(|(_, td)| td.is_editable())
    }

    fn begin_pick_option(
        &mut self,
        dir: String,
        kind: ChooserKind,
        options: Vec<String>,
        active: Option<String>,
        pending: Option<String>,
        default: Option<String>,
    ) {
        let pending = pending.filter(|p| !p.is_empty() && active.as_deref() != Some(p.as_str()));
        let cursor = pending
            .as_deref()
            .and_then(|p| options.iter().position(|o| o == p))
            .or_else(|| {
                active
                    .as_deref()
                    .and_then(|a| options.iter().position(|o| o == a))
            })
            .or_else(|| {
                default
                    .as_deref()
                    .and_then(|d| options.iter().position(|o| o == d))
            })
            .unwrap_or(0);
        self.mode = Mode::PickOption;
        self.chooser_dir = Some(dir);
        self.chooser_kind = Some(kind);
        self.chooser_options = options;
        self.chooser_active = active;
        self.chooser_pending = pending;
        self.chooser_cursor = cursor;
    }

    fn clear_pick_option(&mut self) {
        self.chooser_dir = None;
        self.chooser_kind = None;
        self.chooser_options.clear();
        self.chooser_active = None;
        self.chooser_pending = None;
        self.chooser_cursor = 0;
    }

    fn handle_pick_option(&mut self, key: KeyEvent) -> UiAction {
        let len = self.chooser_options.len();
        match key.code {
            KeyCode::Esc => {
                self.mode = Mode::Normal;
                self.clear_pick_option();
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.chooser_cursor = (self.chooser_cursor + 1).min(len.saturating_sub(1));
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.chooser_cursor = self.chooser_cursor.saturating_sub(1);
            }
            KeyCode::Char('g') => {
                self.chooser_cursor = 0;
            }
            KeyCode::Char('G') => {
                self.chooser_cursor = len.saturating_sub(1);
            }
            KeyCode::Enter => {
                let dir = self.chooser_dir.clone();
                let kind = self.chooser_kind.unwrap_or(ChooserKind::StringChooser);
                let opt = self.chooser_options.get(self.chooser_cursor).cloned();
                self.mode = Mode::Normal;
                self.clear_pick_option();
                if let (Some(dir), Some(opt)) = (dir, opt) {
                    let (leaf, retained) = match kind {
                        ChooserKind::StringChooser => ("selected", false),
                        ChooserKind::Selectable => ("selected/tune", true),
                    };
                    let topic = lookup_store_topic(&self.store, &format!("{dir}/{leaf}"))
                        .map(|(k, _)| k.clone())
                        .unwrap_or_else(|| format!("{dir}/{leaf}"));
                    return self.publish_value_with_retained(topic, NtValue::Str(opt), retained);
                }
            }
            _ => {}
        }
        UiAction::None
    }

    fn begin_value_view(&mut self, topic: String) {
        self.mode = Mode::ValueView;
        self.value_view_topic = Some(topic);
        self.value_view_scroll = 0;
        self.value_view_max_scroll = None;
    }

    fn handle_value_view(&mut self, key: KeyEvent) -> UiAction {
        match key.code {
            KeyCode::Char('i') | KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                self.value_view_topic = None;
                self.value_view_scroll = 0;
                self.value_view_max_scroll = None;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                let next = self.value_view_scroll.saturating_add(1);
                self.value_view_scroll = match self.value_view_max_scroll {
                    Some(max) => next.min(max),
                    None => next,
                };
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.value_view_scroll = self.value_view_scroll.saturating_sub(1);
            }
            KeyCode::PageDown => {
                let next = self.value_view_scroll.saturating_add(10);
                self.value_view_scroll = match self.value_view_max_scroll {
                    Some(max) => next.min(max),
                    None => next,
                };
            }
            KeyCode::PageUp => {
                self.value_view_scroll = self.value_view_scroll.saturating_sub(10);
            }
            KeyCode::Char('g') => {
                self.value_view_scroll = 0;
            }
            KeyCode::Char('G') => {
                self.value_view_scroll = self.value_view_max_scroll.unwrap_or(usize::MAX);
            }
            KeyCode::Char('y') => {
                if let Some(topic) = self.value_view_topic.clone() {
                    self.copy_topic_value(&topic);
                }
            }
            _ => {}
        }
        UiAction::None
    }

    /// Connection Picker: select a saved target or type a fresh one.
    /// Single purpose — connect. Enter confirms, Esc cancels. No
    /// add/edit/delete here (Settings owns management). Digits are
    /// ORDINARY input: addresses and team numbers start with digits, so
    /// any bare-digit quick-jump would hijack the first keystroke of
    /// exactly the text it must never touch. Selection moves with
    /// arrows; Enter connects.
    fn handle_connect(&mut self, key: KeyEvent) -> UiAction {
        let targets = self.config.picker_targets();
        match key.code {
            KeyCode::Esc => {
                self.mode = Mode::Normal;
                self.connect_input.clear();
            }
            // Arrows only: j/k are typed into the address, not movement
            // (hostnames contain those letters).
            KeyCode::Down => {
                self.connect_cursor =
                    (self.connect_cursor + 1).min(targets.len().saturating_sub(1));
            }
            KeyCode::Up => {
                self.connect_cursor = self.connect_cursor.saturating_sub(1);
            }
            KeyCode::Enter => {
                // Typed input wins; otherwise connect to the highlighted
                // (most recently used first) saved target.
                let input = self.connect_input.as_str().trim().to_string();
                self.mode = Mode::Normal;
                self.connect_input.clear();
                if !input.is_empty() {
                    return self.connect_to(resolve_target(&input));
                }
                if let Some(t) = targets.get(self.connect_cursor) {
                    return self.connect_to(t.ip.clone());
                }
            }
            _ => {
                self.connect_input.handle_key(key);
            }
        }
        UiAction::None
    }

    fn connect_to(&mut self, target: String) -> UiAction {
        self.target = target.clone();
        // The new target is (almost always) a different robot: keeping the
        // old store would render the previous robot's ghost topics, frozen
        // values and wrong topic count. Start clean; the watchlist
        // survives, globs re-expand as the new robot publishes, and stale
        // explicit pins simply show "-" until re-announced (or forever for
        // topics this robot never has — acceptable, visible as a dead card).
        self.store.clear();
        self.clear_pick_option();
        self.clear_edit_state();
        self.fms_red = None;
        self.reconcile_deadline = None;
        self.reconcile_max_deadline = None;
        self.last_announce_at = None;
        self.session_announced.clear();
        self.last_link_diagnostic = None;
        self.connected_since = None;
        self.runtime_at_disconnect = None;
        self.tree_cursor = 0;
        self.tree_scroll = 0;
        self.bump_topology_gen();
        self.bump_watchlist_gen();
        self.clamp_watchlist_cursor();
        self.toast(ToastKind::Info, format!("connecting to {}...", target));
        UiAction::Client(ClientCommand::Retarget(target))
    }

    pub(super) fn open_set_editor_prompt(&mut self) {
        self.mode = Mode::Prompt;
        self.prompt_kind = PromptKind::SetEditor;
        self.prompt_error = None;
        match self.config.system.editor.clone() {
            Some(existing) => self.prompt_input.set_selected(existing),
            None => self.prompt_input.clear(),
        }
    }

    fn handle_prompt(&mut self, key: KeyEvent) -> UiAction {
        match key.code {
            KeyCode::Esc => {
                self.mode = Mode::Normal;
                self.prompt_input.clear();
                self.prompt_error = None;
            }
            KeyCode::Enter => {
                let input = self.prompt_input.as_str().trim().to_string();
                match self.prompt_kind {
                    PromptKind::AddTarget => {
                        if input.is_empty() {
                            self.prompt_error = Some("empty".into());
                            return UiAction::None;
                        }
                        // "Practice 10.99.86.2" -> name + address; a bare
                        // team number or IP names itself.
                        let (name, addr) = match input.split_once(' ') {
                            Some((nm, rest)) if !rest.trim().is_empty() => {
                                let _ = nm;
                                (
                                    input[..input.len() - rest.len()].trim().to_string(),
                                    rest.trim().to_string(),
                                )
                            }
                            _ => {
                                let addr = resolve_target(&input);
                                let team_num = if !input.is_empty()
                                    && input.bytes().all(|b| b.is_ascii_digit())
                                {
                                    input
                                        .parse::<u32>()
                                        .ok()
                                        .filter(|&t| (1..25600).contains(&t))
                                } else if let Some((lhs, rhs)) = input.split_once(':') {
                                    if !rhs.contains(':')
                                        && !lhs.is_empty()
                                        && lhs.bytes().all(|b| b.is_ascii_digit())
                                        && !rhs.is_empty()
                                        && rhs.bytes().all(|b| b.is_ascii_digit())
                                    {
                                        match (lhs.parse::<u32>(), rhs.parse::<u16>()) {
                                            (Ok(team), Ok(port))
                                                if (1..25600).contains(&team) && port != 0 =>
                                            {
                                                Some(team)
                                            }
                                            _ => None,
                                        }
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                };
                                let name = match team_num {
                                    Some(team) => format!("Team {}", team),
                                    None => {
                                        let host = riont_nt4::split_target_host_port(&addr).0;
                                        format!("Host {}", host)
                                    }
                                };
                                (name, addr)
                            }
                        };
                        let addr = resolve_target(&addr);
                        // Replace an existing entry for the same normalized address.
                        let norm_addr = riont_nt4::normalize_target_port(&addr);
                        self.config
                            .saved_targets
                            .retain(|t| riont_nt4::normalize_target_port(&t.ip) != norm_addr);
                        self.config.saved_targets.push(SavedTarget {
                            name: name.clone(),
                            ip: addr,
                        });
                        self.save_config_sync_err();
                        self.toast(ToastKind::Success, format!("Added {}", name));
                        self.mode = Mode::Normal;
                        self.prompt_input.clear();
                        self.prompt_error = None;
                    }
                    PromptKind::SavePreset { slot } => {
                        let name = input;
                        let max_len = self.preset_name_max_len();
                        let len = name.chars().count();
                        if len > max_len {
                            self.prompt_error = Some(format!("too long ({}/{})", len, max_len));
                            return UiAction::None;
                        }
                        self.save_preset_slot(slot, name);
                        self.mode = Mode::Normal;
                        self.prompt_input.clear();
                        self.prompt_error = None;
                    }
                    PromptKind::RenamePreset { slot } => {
                        let name = input;
                        let max_len = self.preset_name_max_len();
                        let len = name.chars().count();
                        if len > max_len {
                            self.prompt_error = Some(format!("too long ({}/{})", len, max_len));
                            return UiAction::None;
                        }
                        self.rename_preset_slot(slot, name);
                        self.mode = Mode::Normal;
                        self.prompt_input.clear();
                        self.prompt_error = None;
                    }
                    PromptKind::SetEditor => {
                        if input.is_empty() {
                            self.config.system.editor = None;
                            self.save_config_sync_err();
                            self.toast(
                                ToastKind::Info,
                                "editor reset to system default ($VISUAL / $EDITOR)",
                            );
                            self.mode = Mode::Normal;
                            self.prompt_input.clear();
                            self.prompt_error = None;
                        } else if let Err(msg) = helpers::parse_editor_command_detailed(&input) {
                            self.prompt_error = Some(msg.into());
                            return UiAction::None;
                        } else {
                            self.config.system.editor = Some(input.clone());
                            self.save_config_sync_err();
                            self.toast(ToastKind::Success, format!("editor set to {}", input));
                            self.mode = Mode::Normal;
                            self.prompt_input.clear();
                            self.prompt_error = None;
                        }
                    }
                }
            }
            _ => {
                let before = self.prompt_input.as_str().to_string();
                if self.prompt_input.handle_key(key) && self.prompt_input.as_str() != before {
                    self.prompt_error = None;
                }
            }
        }
        UiAction::None
    }

    fn handle_confirm_clear_preset(&mut self, key: KeyEvent) -> UiAction {
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                if let Some(slot) = self.clear_preset_slot.take() {
                    self.clear_preset_slot_at(slot);
                }
                self.mode = Mode::Normal;
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                self.clear_preset_slot = None;
                self.mode = Mode::Normal;
            }
            _ => {}
        }
        UiAction::None
    }

    fn handle_confirm_open_editor(&mut self, key: KeyEvent) -> UiAction {
        let no_ctrl_alt = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter if no_ctrl_alt => {
                self.mode = Mode::Normal;
                if let Some((editor, _)) = self.pending_editor.take() {
                    return UiAction::OpenEditor {
                        path: crate::config::Config::path(),
                        editor,
                    };
                }
            }
            KeyCode::Char('e') | KeyCode::Char('E') if no_ctrl_alt => {
                self.pending_editor = None;
                self.open_set_editor_prompt();
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc if no_ctrl_alt => {
                self.pending_editor = None;
                self.mode = Mode::Normal;
            }
            _ => {}
        }
        UiAction::None
    }

    fn handle_pick_target(&mut self, key: KeyEvent) -> UiAction {
        let targets = self.config.saved_targets.clone();
        match key.code {
            KeyCode::Esc => self.mode = Mode::Normal,
            KeyCode::Down | KeyCode::Char('j') => {
                self.picker_cursor = (self.picker_cursor + 1).min(targets.len().saturating_sub(1));
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.picker_cursor = self.picker_cursor.saturating_sub(1);
            }
            KeyCode::Char('g') => {
                self.picker_cursor = 0;
            }
            KeyCode::Char('G') => {
                self.picker_cursor = targets.len().saturating_sub(1);
            }
            KeyCode::Enter => {
                if let Some(t) = targets.get(self.picker_cursor).cloned() {
                    self.config.saved_targets.retain(|x| x.ip != t.ip);
                    self.save_config_sync_err();
                    self.toast(ToastKind::Success, format!("Removed {}", t.name));
                }
                self.mode = Mode::Normal;
            }
            _ => {}
        }
        UiAction::None
    }

    fn handle_pick_preset(&mut self, key: KeyEvent) -> UiAction {
        let presets = self.occupied_preset_slots();
        match key.code {
            KeyCode::Esc => self.mode = Mode::Normal,
            KeyCode::Down | KeyCode::Char('j') => {
                self.picker_cursor = (self.picker_cursor + 1).min(presets.len().saturating_sub(1));
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.picker_cursor = self.picker_cursor.saturating_sub(1);
            }
            KeyCode::Char(c) if c.is_ascii_digit() && c != '0' => {
                let idx = c.to_digit(10).unwrap() as usize - 1;
                self.mode = Mode::Normal;
                self.apply_preset(idx);
            }
            KeyCode::Enter => {
                if let Some((idx, ps)) = presets.get(self.picker_cursor).cloned() {
                    self.mode = Mode::Normal;
                    self.load_preset_slot(idx, &ps);
                }
            }
            _ => {}
        }
        UiAction::None
    }

    fn handle_settings_view(&mut self, key: KeyEvent) -> UiAction {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => {
                self.mode = Mode::Normal;
                self.settings_scroll = 0;
                self.settings_max_scroll = None;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                let next = self.settings_scroll.saturating_add(1);
                self.settings_scroll = match self.settings_max_scroll {
                    Some(max) => next.min(max),
                    None => next,
                };
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.settings_scroll = self.settings_scroll.saturating_sub(1);
            }
            KeyCode::Char('g') => {
                self.settings_scroll = 0;
            }
            KeyCode::Char('G') => {
                self.settings_scroll = self.settings_max_scroll.unwrap_or(usize::MAX);
            }
            KeyCode::Char('e') => {
                self.settings_scroll = 0;
                self.settings_max_scroll = None;
                self.open_settings_table();
            }
            _ => {}
        }
        UiAction::None
    }

    /// h toggles the directory under the cursor: collapsed unfolds, expanded
    /// folds. On a topic row, toggles the topic's parent directory. Silent:
    /// folding is visually self-evident, so no toast fires.
    fn toggle_fold(&mut self) {
        let Some((path, is_topic)) = self.cursor_path() else {
            return;
        };
        let dir = if is_topic {
            match path.rsplit_once('/') {
                Some((parent, _)) => parent.to_string(),
                None => return, // top-level topic: nothing to fold
            }
        } else {
            path
        };
        if !self.expanded.remove(&dir) {
            self.expanded.insert(dir);
        }
        self.bump_topology_gen();
    }

    fn is_writable(&self, topic: &str) -> bool {
        lookup_store_topic(&self.store, topic).is_some_and(|(_, td)| td.is_editable())
    }
}
