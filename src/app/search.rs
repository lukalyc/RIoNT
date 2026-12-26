//! Fuzzy topic search and command palette matching/input.

use super::*;
use crossterm::event::{KeyCode, KeyEvent};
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
        scored.sort_unstable_by_key(|(score, _)| std::cmp::Reverse(*score));
        self.palette_matches = scored.into_iter().map(|(_, i)| i).collect();
        self.palette_cursor = 0;
    }
}
