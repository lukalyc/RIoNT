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
                    self.expand_ancestors(&topic);
                    self.mode = Mode::Normal;
                    self.focus = Focus::Tree;
                    if let Some(pos) = self.with_tree_rows(|rows| {
                        rows.iter().position(|r| r.is_topic && r.path == topic)
                    }) {
                        self.tree_cursor = pos;
                    }
                }
            }
            KeyCode::Down => {
                self.search_cursor =
                    (self.search_cursor + 1).min(self.search_matches.len().saturating_sub(1));
            }
            KeyCode::Up => {
                self.search_cursor = self.search_cursor.saturating_sub(1);
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.recompute_matches();
            }
            KeyCode::Char(c) => {
                self.query.push(c);
                self.recompute_matches();
            }
            _ => {}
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
            KeyCode::Backspace => {
                self.palette_query.pop();
                self.recompute_palette();
            }
            KeyCode::Char(c) => {
                self.palette_query.push(c);
                self.recompute_palette();
            }
            _ => {}
        }
        UiAction::None
    }

    pub(super) fn recompute_matches(&mut self) {
        if self.query.is_empty() {
            self.search_matches = self.store.sorted_names();
            return;
        }
        let mut scored: Vec<(i64, &str)> = self
            .store
            .topics
            .keys()
            .filter_map(|n| {
                self.matcher
                    .fuzzy_match(n.as_str(), &self.query)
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
        let mut scored: Vec<(i64, usize)> = COMMANDS
            .iter()
            .enumerate()
            .filter_map(|(i, (_, name))| {
                self.matcher
                    .fuzzy_match(name, &self.palette_query)
                    .map(|s| (s, i))
            })
            .collect();
        scored.sort_unstable_by_key(|(score, _)| std::cmp::Reverse(*score));
        self.palette_matches = scored.into_iter().map(|(_, i)| i).collect();
        self.palette_cursor = 0;
    }
}
