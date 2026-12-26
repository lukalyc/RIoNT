//! Reusable single-line text input with cursor navigation, kill/word-delete
//! shortcuts, and optional replace-on-type pre-selection.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::fmt;

/// Single-line UTF-8 text buffer with a char-boundary cursor and `select_all`
/// state (used for pre-filled edit fields where typing replaces the whole value).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextInput {
    buf: String,
    cursor: usize,
    pub select_all: bool,
}

impl fmt::Display for TextInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.buf)
    }
}

impl TextInput {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn as_str(&self) -> &str {
        &self.buf
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn clear(&mut self) {
        self.buf.clear();
        self.cursor = 0;
        self.select_all = false;
    }

    pub fn set(&mut self, s: String) {
        self.cursor = s.len();
        self.buf = s;
        self.select_all = false;
    }

    pub fn set_selected(&mut self, s: String) {
        let selected = !s.is_empty();
        self.cursor = s.len();
        self.buf = s;
        self.select_all = selected;
    }

    /// Split the buffer into `(before_cursor, char_under_cursor, after_cursor)`.
    pub fn split_at_cursor(&self) -> (&str, Option<char>, &str) {
        let before = &self.buf[..self.cursor];
        let rest = &self.buf[self.cursor..];
        let mut chars = rest.chars();
        match chars.next() {
            Some(ch) => (before, Some(ch), chars.as_str()),
            None => (before, None, ""),
        }
    }

    /// Handle a key event, returning `true` when the key belongs to text editing.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Left => {
                if self.select_all {
                    self.select_all = false;
                    self.cursor = 0;
                } else {
                    self.cursor = self.prev_char_boundary(self.cursor);
                }
                true
            }
            KeyCode::Right => {
                if self.select_all {
                    self.select_all = false;
                    self.cursor = self.buf.len();
                } else {
                    self.cursor = self.next_char_boundary(self.cursor);
                }
                true
            }
            KeyCode::Home => {
                self.select_all = false;
                self.cursor = 0;
                true
            }
            KeyCode::End => {
                self.select_all = false;
                self.cursor = self.buf.len();
                true
            }
            KeyCode::Char('a' | 'A') if ctrl => {
                self.select_all = false;
                self.cursor = 0;
                true
            }
            KeyCode::Char('e' | 'E') if ctrl => {
                self.select_all = false;
                self.cursor = self.buf.len();
                true
            }
            KeyCode::Char('u' | 'U') if ctrl => {
                if self.select_all {
                    self.clear();
                } else {
                    self.buf.drain(..self.cursor);
                    self.cursor = 0;
                }
                true
            }
            KeyCode::Char('k' | 'K') if ctrl => {
                if self.select_all {
                    self.clear();
                } else {
                    self.buf.truncate(self.cursor);
                }
                true
            }
            KeyCode::Char('w' | 'W') if ctrl => {
                if self.select_all {
                    self.clear();
                } else {
                    let before = &self.buf[..self.cursor];
                    let trimmed = before.trim_end_matches(char::is_whitespace);
                    let start = trimmed
                        .rfind(char::is_whitespace)
                        .map(|i| {
                            let ch = trimmed[i..].chars().next().expect("valid char boundary");
                            i + ch.len_utf8()
                        })
                        .unwrap_or(0);
                    self.buf.drain(start..self.cursor);
                    self.cursor = start;
                }
                true
            }
            KeyCode::Backspace => {
                if self.select_all {
                    self.clear();
                } else if self.cursor > 0 {
                    let prev = self.prev_char_boundary(self.cursor);
                    self.buf.drain(prev..self.cursor);
                    self.cursor = prev;
                }
                true
            }
            KeyCode::Delete => {
                if self.select_all {
                    self.clear();
                } else if self.cursor < self.buf.len() {
                    let next = self.next_char_boundary(self.cursor);
                    self.buf.drain(self.cursor..next);
                }
                true
            }
            KeyCode::Char(c) if key.modifiers.difference(KeyModifiers::SHIFT).is_empty() => {
                if self.select_all {
                    self.buf.clear();
                    self.cursor = 0;
                    self.select_all = false;
                }
                self.buf.insert(self.cursor, c);
                self.cursor += c.len_utf8();
                true
            }
            _ => false,
        }
    }

    fn prev_char_boundary(&self, idx: usize) -> usize {
        self.buf[..idx]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0)
    }

    fn next_char_boundary(&self, idx: usize) -> usize {
        self.buf[idx..]
            .chars()
            .next()
            .map(|c| idx + c.len_utf8())
            .unwrap_or(self.buf.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    #[test]
    fn select_all_replace_clear_and_move() {
        let mut ti = TextInput::new();
        ti.set_selected("12.34".into());
        assert!(ti.select_all);
        assert_eq!(ti.as_str(), "12.34");

        // Typing replaces the whole selection.
        assert!(ti.handle_key(key(KeyCode::Char('5'))));
        assert!(!ti.select_all);
        assert_eq!(ti.as_str(), "5");
        assert_eq!(ti.split_at_cursor(), ("5", None, ""));

        // Backspace/Delete clear selection when selected.
        ti.set_selected("abc".into());
        assert!(ti.handle_key(key(KeyCode::Backspace)));
        assert!(ti.is_empty());
        assert!(!ti.select_all);

        ti.set_selected("xyz".into());
        assert!(ti.handle_key(key(KeyCode::Delete)));
        assert!(ti.is_empty());

        // Left/Home/Ctrl+A clear selection and jump to start.
        for ev in [key(KeyCode::Left), key(KeyCode::Home), ctrl('a')] {
            ti.set_selected("hi".into());
            assert!(ti.handle_key(ev));
            assert!(!ti.select_all);
            assert_eq!(ti.split_at_cursor(), ("", Some('h'), "i"));
        }

        // Right/End/Ctrl+E clear selection and jump to end.
        for ev in [key(KeyCode::Right), key(KeyCode::End), ctrl('e')] {
            ti.set_selected("hi".into());
            assert!(ti.handle_key(ev));
            assert!(!ti.select_all);
            assert_eq!(ti.split_at_cursor(), ("hi", None, ""));
        }

        // Ctrl+U/K/W clear selection.
        for ev in [ctrl('u'), ctrl('k'), ctrl('w')] {
            ti.set_selected("one two".into());
            assert!(ti.handle_key(ev));
            assert!(ti.is_empty());
            assert!(!ti.select_all);
        }

        // Empty set_selected stays unselected.
        ti.set_selected(String::new());
        assert!(!ti.select_all);
    }

    #[test]
    fn utf8_cursor_and_kill_shortcuts() {
        let mut ti = TextInput::new();
        ti.set("αβ γδ  ".into());
        assert!(ti.handle_key(ctrl('w')));
        assert_eq!(ti.as_str(), "αβ ");

        assert!(ti.handle_key(key(KeyCode::Left)));
        assert_eq!(ti.split_at_cursor(), ("αβ", Some(' '), ""));

        assert!(ti.handle_key(key(KeyCode::Left)));
        assert_eq!(ti.split_at_cursor(), ("α", Some('β'), " "));

        assert!(ti.handle_key(key(KeyCode::Delete)));
        assert_eq!(ti.split_at_cursor(), ("α", Some(' '), ""));

        assert!(ti.handle_key(ctrl('k')));
        assert_eq!(ti.as_str(), "α");

        ti.set("foo bar".into());
        assert!(ti.handle_key(ctrl('a')));
        assert!(ti.handle_key(key(KeyCode::Right)));
        assert!(ti.handle_key(key(KeyCode::Right)));
        assert!(ti.handle_key(ctrl('u')));
        assert_eq!(ti.as_str(), "o bar");

        // Alt and unhandled Control combos are ignored.
        assert!(!ti.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT)));
        assert!(!ti.handle_key(ctrl('x')));
        // Shift chars are accepted.
        assert!(ti.handle_key(KeyEvent::new(KeyCode::Char('Z'), KeyModifiers::SHIFT)));
        assert_eq!(ti.as_str(), "Zo bar");

        // Uppercase Ctrl shortcut letters work too.
        ti.set("hello world".into());
        assert!(ti.handle_key(ctrl('A')));
        assert_eq!(ti.split_at_cursor(), ("", Some('h'), "ello world"));
        assert!(ti.handle_key(ctrl('E')));
        assert_eq!(ti.split_at_cursor(), ("hello world", None, ""));
        assert!(ti.handle_key(ctrl('W')));
        assert_eq!(ti.as_str(), "hello ");
        assert!(ti.handle_key(ctrl('U')));
        assert!(ti.is_empty());
        ti.set("abc".into());
        assert!(ti.handle_key(ctrl('A')));
        assert!(ti.handle_key(ctrl('K')));
        assert!(ti.is_empty());
    }
}
