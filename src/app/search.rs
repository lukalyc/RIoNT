//! Fuzzy topic search and command palette matching/input.

use super::*;
use crate::ui::theme::{Theme, THEME_PRESETS};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use fuzzy_matcher::FuzzyMatcher;

impl App {
    pub(super) fn open_palette(&mut self) {
        self.mode = Mode::Palette;
        self.palette_query.clear();
        self.palette_cursor = 0;
        self.recompute_palette();
    }

    pub(super) fn handle_search(&mut self, key: KeyEvent) -> UiAction {
        match key.code {
            KeyCode::Esc => self.mode = Mode::Normal,
            KeyCode::Char(' ') | KeyCode::Tab => {
                if let Some(topic) = self.search_matches.get(self.search_cursor).cloned() {
                    if self.is_pinned(&topic) {
                        self.unpin_topic(&topic);
                    } else {
                        self.watchlist.push(MatrixSource::Topic(topic.clone()));
                        self.bump_watchlist_gen();
                        self.toast(ToastKind::Success, format!("pinned {}", topic));
                        self.persist_watchlist();
                    }
                }
                if self.search_cursor + 1 < self.search_matches.len() {
                    self.search_cursor += 1;
                }
            }
            KeyCode::Enter => {
                if let Some(topic) = self.search_matches.get(self.search_cursor).cloned() {
                    self.reveal_in_tree(&topic);
                }
            }
            KeyCode::Down => {
                self.search_cursor =
                    (self.search_cursor + 1).min(self.search_matches.len().saturating_sub(1));
            }
            KeyCode::Up => {
                self.search_cursor = self.search_cursor.saturating_sub(1);
            }
            _ => {
                let before = self.query.as_str().to_string();
                if self.query.handle_key(key) && self.query.as_str() != before {
                    self.recompute_matches();
                }
            }
        }
        UiAction::None
    }

    pub(super) fn handle_palette(&mut self, key: KeyEvent) -> UiAction {
        match key.code {
            KeyCode::Esc => {
                self.mode = Mode::Normal;
                self.palette_query.clear();
            }
            KeyCode::Down => {
                self.palette_cursor =
                    (self.palette_cursor + 1).min(self.palette_matches.len().saturating_sub(1));
            }
            KeyCode::Up => {
                self.palette_cursor = self.palette_cursor.saturating_sub(1);
            }
            KeyCode::Enter => {
                let cmd = self
                    .palette_matches
                    .get(self.palette_cursor)
                    .or_else(|| self.palette_matches.first())
                    .and_then(|&i| COMMANDS.get(i))
                    .map(|(c, _)| *c);
                self.mode = Mode::Normal;
                self.palette_query.clear();
                if let Some(cmd) = cmd {
                    return self.exec_command(cmd);
                }
            }
            _ => {
                let before = self.palette_query.as_str().to_string();
                if self.palette_query.handle_key(key) && self.palette_query.as_str() != before {
                    self.recompute_palette();
                }
            }
        }
        UiAction::None
    }

    pub(super) fn recompute_matches(&mut self) {
        if self.query.is_empty() {
            self.search_matches = self
                .store
                .topics
                .keys()
                .filter(|n| !self.hide_internal_topics || !is_internal_topic(n))
                .cloned()
                .collect();
            self.search_cursor = 0;
            return;
        }
        let q = self.query.as_str();
        let mut scored: Vec<(i64, &str)> = self
            .store
            .topics
            .keys()
            .filter(|n| !self.hide_internal_topics || !is_internal_topic(n))
            .filter_map(|n| {
                self.matcher
                    .fuzzy_match(n.as_str(), q)
                    .map(|s| (s, n.as_str()))
            })
            .collect();
        scored.sort_unstable_by_key(|(score, _)| std::cmp::Reverse(*score));
        self.search_matches = scored.into_iter().map(|(_, n)| n.to_string()).collect();
        self.search_cursor = 0;
    }

    pub(super) fn recompute_palette(&mut self) {
        if self.palette_query.is_empty() {
            self.palette_matches = (0..COMMANDS.len()).collect();
            return;
        }
        let q = self.palette_query.as_str();
        let mut scored: Vec<(i64, usize)> = COMMANDS
            .iter()
            .enumerate()
            .filter_map(|(i, (_, name))| self.matcher.fuzzy_match(name, q).map(|s| (s, i)))
            .collect();
        scored.sort_by_key(|&(score, i)| (std::cmp::Reverse(score), i));
        self.palette_matches = scored.into_iter().map(|(_, i)| i).collect();
        self.palette_cursor = 0;
    }

    pub(super) fn active_theme_preset_index(&self) -> usize {
        let cfg_id = self.config.ui.theme.trim();
        let target = if cfg_id.is_empty() { "default" } else { cfg_id };
        THEME_PRESETS
            .iter()
            .position(|p| p.id.eq_ignore_ascii_case(target))
            .or_else(|| {
                THEME_PRESETS
                    .iter()
                    .position(|p| p.id.eq_ignore_ascii_case(self.theme.name))
            })
            .unwrap_or(0)
    }

    pub(super) fn open_theme_picker(&mut self) {
        self.theme_preview_saved = Some((self.theme.clone(), self.theme_gen));
        self.mode = Mode::ThemePicker;
        self.theme_query.clear();
        self.theme_matches = (0..THEME_PRESETS.len()).collect();
        let active_idx = self.active_theme_preset_index();
        self.theme_cursor = active_idx;
        if self.theme.name != THEME_PRESETS[active_idx].id {
            self.apply_theme_preview();
        }
    }

    pub(super) fn recompute_theme_matches(&mut self) {
        if self.theme_query.is_empty() {
            self.theme_matches = (0..THEME_PRESETS.len()).collect();
            self.theme_cursor = self.active_theme_preset_index();
            self.apply_theme_preview();
            return;
        }
        let q = self.theme_query.as_str();
        let mut scored: Vec<(i64, usize)> = THEME_PRESETS
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let best = [p.label, p.id, p.description]
                    .into_iter()
                    .filter_map(|field| self.matcher.fuzzy_match(field, q))
                    .max()?;
                Some((best, i))
            })
            .collect();
        scored.sort_by_key(|&(score, i)| (std::cmp::Reverse(score), i));
        self.theme_matches = scored.into_iter().map(|(_, i)| i).collect();
        self.theme_cursor = 0;
        self.apply_theme_preview();
    }

    pub(super) fn apply_theme_preview(&mut self) {
        if let Some(p) = self
            .theme_matches
            .get(self.theme_cursor)
            .and_then(|&idx| THEME_PRESETS.get(idx))
        {
            self.theme = Theme::from_preset_with_overrides(p.id, &self.config.ui.colors).0;
            self.bump_theme_gen();
        } else if let Some((saved, saved_gen)) = &self.theme_preview_saved {
            self.theme = saved.clone();
            self.theme_gen = *saved_gen;
        }
    }

    pub(super) fn handle_theme_picker(&mut self, key: KeyEvent) -> UiAction {
        match key.code {
            KeyCode::Esc => {
                if let Some((saved, saved_gen)) = self.theme_preview_saved.take() {
                    self.theme = saved;
                    self.theme_gen = saved_gen;
                }
                self.theme_query.clear();
                self.mode = if std::mem::take(&mut self.theme_return_to_settings) {
                    Mode::SettingsTable
                } else {
                    Mode::Normal
                };
            }
            KeyCode::Down | KeyCode::Char('n')
                if key.code == KeyCode::Down || key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                if !self.theme_matches.is_empty() {
                    let old_cursor = self.theme_cursor;
                    self.theme_cursor = (self.theme_cursor + 1).min(self.theme_matches.len() - 1);
                    if self.theme_cursor != old_cursor {
                        self.apply_theme_preview();
                    }
                }
            }
            KeyCode::Up | KeyCode::Char('p')
                if key.code == KeyCode::Up || key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                if !self.theme_matches.is_empty() {
                    let old_cursor = self.theme_cursor;
                    self.theme_cursor = self.theme_cursor.saturating_sub(1);
                    if self.theme_cursor != old_cursor {
                        self.apply_theme_preview();
                    }
                }
            }
            KeyCode::Tab => {
                if !self.theme_matches.is_empty() {
                    let old_cursor = self.theme_cursor;
                    self.theme_cursor = (self.theme_cursor + 1) % self.theme_matches.len();
                    if self.theme_cursor != old_cursor {
                        self.apply_theme_preview();
                    }
                }
            }
            KeyCode::BackTab => {
                if !self.theme_matches.is_empty() {
                    let old_cursor = self.theme_cursor;
                    self.theme_cursor = if self.theme_cursor == 0 {
                        self.theme_matches.len() - 1
                    } else {
                        self.theme_cursor - 1
                    };
                    if self.theme_cursor != old_cursor {
                        self.apply_theme_preview();
                    }
                }
            }
            KeyCode::Enter => {
                if let Some(p) = self
                    .theme_matches
                    .get(self.theme_cursor)
                    .and_then(|&idx| THEME_PRESETS.get(idx))
                {
                    self.config.ui.theme = p.id.to_string();
                    self.theme_preview_saved = None;
                    self.theme_query.clear();
                    self.mode = if std::mem::take(&mut self.theme_return_to_settings) {
                        Mode::SettingsTable
                    } else {
                        Mode::Normal
                    };
                    self.theme = Theme::from_preset_with_overrides(p.id, &self.config.ui.colors).0;
                    self.bump_theme_gen();
                    self.save_config_sync_err();
                    self.toast(ToastKind::Success, format!("theme set to {}", p.label));
                }
            }
            _ => {
                let before = self.theme_query.as_str().to_string();
                if self.theme_query.handle_key(key) && self.theme_query.as_str() != before {
                    self.recompute_theme_matches();
                }
            }
        }
        UiAction::None
    }
}
