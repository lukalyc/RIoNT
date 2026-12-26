//! Color palette and styled `Span` helpers.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use std::borrow::Cow;

/// Active UI color palette resolved from `config.ui.theme` and `config.ui.colors`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub name: &'static str,
    pub overrides_applied: usize,
    pub muted: Color,
    pub border_grey: Color,
    pub mark_grey: Color,
    pub field_perimeter: Color,
    pub field_blue: Color,
    pub field_red: Color,
    pub robot_blue: Color,
    pub robot_red: Color,
    pub overlay_members: [(Color, Color); 4],
    pub amber: Color,
    pub cyan: Color,
    pub ok: Color,
    pub err: Color,
    pub warn: Color,
    pub bool_false: Color,
}

impl Theme {
    /// Default RIONT dark-terminal palette (exact original colors).
    pub fn default_palette() -> Self {
        Theme {
            name: "default",
            overrides_applied: 0,
            muted: Color::Rgb(0x7C, 0x6F, 0x64), // rates, deltas, chrome text
            border_grey: Color::Rgb(0x3C, 0x38, 0x36), // inactive borders
            mark_grey: Color::Rgb(0x2E, 0x2B, 0x28), // field tape/game-line marks
            field_perimeter: Color::Rgb(0xB0, 0xA8, 0x9C),
            field_blue: Color::Rgb(0x45, 0x6C, 0x9E),
            field_red: Color::Rgb(0x9E, 0x56, 0x45),
            robot_blue: Color::Rgb(0x5D, 0xA9, 0xFF),
            robot_red: Color::Rgb(0xFF, 0x5A, 0x4D),
            overlay_members: [
                (Color::Rgb(0x5D, 0xA9, 0xFF), Color::Rgb(0x2C, 0x4E, 0x54)), // cyan
                (Color::Rgb(0xFA, 0xBD, 0x2F), Color::Rgb(0x54, 0x45, 0x1E)), // amber
                (Color::Rgb(0x7C, 0xC4, 0x7C), Color::Rgb(0x2E, 0x4E, 0x2E)), // green
                (Color::Rgb(0xC0, 0x6C, 0xEA), Color::Rgb(0x4A, 0x2E, 0x54)), // magenta
            ],
            amber: Color::Rgb(0xFA, 0xBD, 0x2F), // tree focus / strings
            cyan: Color::Cyan,                   // numbers / watchlist focus / array brackets
            ok: Color::Green,
            err: Color::Red,
            warn: Color::Yellow,
            bool_false: Color::Rgb(0xB8, 0x4A, 0x3A),
        }
    }

    /// Okabe-Ito colorblind-safe palette tuned for dark terminals.
    pub fn colorblind_palette() -> Self {
        Theme {
            name: "colorblind",
            overrides_applied: 0,
            muted: Color::Rgb(0x7C, 0x6F, 0x64),
            border_grey: Color::Rgb(0x3C, 0x38, 0x36),
            mark_grey: Color::Rgb(0x2E, 0x2B, 0x28),
            field_perimeter: Color::Rgb(0xB0, 0xA8, 0x9C),
            field_blue: Color::Rgb(0x3B, 0x7E, 0xB5),
            field_red: Color::Rgb(0xC2, 0x5E, 0x24),
            robot_blue: Color::Rgb(0x56, 0xB4, 0xE9),
            robot_red: Color::Rgb(0xD5, 0x5E, 0x00),
            overlay_members: [
                (Color::Rgb(0x56, 0xB4, 0xE9), Color::Rgb(0x24, 0x47, 0x59)), // sky blue
                (Color::Rgb(0xE6, 0x9F, 0x00), Color::Rgb(0x59, 0x3E, 0x00)), // orange
                (Color::Rgb(0xCC, 0x79, 0xA7), Color::Rgb(0x4D, 0x2C, 0x3F)), // reddish purple
                (Color::Rgb(0xF0, 0xE4, 0x42), Color::Rgb(0x59, 0x54, 0x17)), // yellow
            ],
            amber: Color::Rgb(0xE6, 0x9F, 0x00),      // orange
            cyan: Color::Rgb(0x56, 0xB4, 0xE9),       // sky blue
            ok: Color::Rgb(0x00, 0x9E, 0x73),         // bluish green
            err: Color::Rgb(0xD5, 0x5E, 0x00),        // vermilion
            warn: Color::Rgb(0xE6, 0x9F, 0x00),       // orange
            bool_false: Color::Rgb(0xD5, 0x5E, 0x00), // vermilion
        }
    }

    /// Resolve a `Theme` from persistent `UiSettings`, returning any warnings
    /// for unknown theme names, unknown override keys, or malformed hex values.
    pub fn from_settings(ui: &crate::config::UiSettings) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let trimmed = ui.theme.trim();
        let mut theme = match trimmed.to_ascii_lowercase().as_str() {
            "default" | "" => Theme::default_palette(),
            "colorblind" => Theme::colorblind_palette(),
            _ => {
                warnings.push(format!("theme '{}'→default", trimmed));
                Theme::default_palette()
            }
        };
        for (key, raw) in &ui.colors {
            let slot = match key.as_str() {
                "muted" => &mut theme.muted,
                "border_grey" => &mut theme.border_grey,
                "mark_grey" => &mut theme.mark_grey,
                "field_perimeter" => &mut theme.field_perimeter,
                "field_blue" => &mut theme.field_blue,
                "field_red" => &mut theme.field_red,
                "robot_blue" => &mut theme.robot_blue,
                "robot_red" => &mut theme.robot_red,
                "amber" => &mut theme.amber,
                "cyan" => &mut theme.cyan,
                "ok" => &mut theme.ok,
                "err" => &mut theme.err,
                "warn" => &mut theme.warn,
                "bool_false" => &mut theme.bool_false,
                other => {
                    warnings.push(format!("slot '{}'", other));
                    continue;
                }
            };
            match parse_hex_color(raw) {
                Some(c) => {
                    *slot = c;
                    theme.overrides_applied += 1;
                }
                None => warnings.push(format!("{}='{}'", key, raw)),
            }
        }
        (theme, warnings)
    }
}

/// Parse an exact 7-character `"#RRGGBB"` hex color (case-insensitive).
pub fn parse_hex_color(s: &str) -> Option<Color> {
    let bytes = s.as_bytes();
    if bytes.len() != 7 || bytes[0] != b'#' || !bytes[1..].iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let hex = &s[1..];
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(Color::Rgb(r, g, b))
}

pub(super) fn bold<'a>(s: impl Into<Cow<'a, str>>) -> Span<'a> {
    Span::styled(s.into(), Style::default().add_modifier(Modifier::BOLD))
}

pub(super) fn dim<'a>(s: impl Into<Cow<'a, str>>, theme: &Theme) -> Span<'a> {
    Span::styled(s.into(), Style::default().fg(theme.muted))
}

pub(super) fn muted<'a>(s: impl Into<Cow<'a, str>>, theme: &Theme) -> Span<'a> {
    dim(s, theme)
}

pub(super) fn rev<'a>(s: impl Into<Cow<'a, str>>) -> Span<'a> {
    Span::styled(s.into(), Style::default().add_modifier(Modifier::REVERSED))
}

pub(super) fn plain<'a>(s: impl Into<Cow<'a, str>>) -> Span<'a> {
    Span::raw(s.into())
}

pub(super) fn ok<'a>(s: impl Into<Cow<'a, str>>, theme: &Theme) -> Span<'a> {
    Span::styled(s.into(), Style::default().fg(theme.ok))
}

pub(super) fn err<'a>(s: impl Into<Cow<'a, str>>, theme: &Theme) -> Span<'a> {
    Span::styled(s.into(), Style::default().fg(theme.err))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::UiSettings;

    #[test]
    fn parse_hex_color_accepts_exact_rrggbb_only() {
        assert_eq!(
            parse_hex_color("#a1B2c3"),
            Some(Color::Rgb(0xA1, 0xB2, 0xC3))
        );
        assert_eq!(parse_hex_color("#000000"), Some(Color::Rgb(0, 0, 0)));
        assert_eq!(parse_hex_color("a1b2c3"), None);
        assert_eq!(parse_hex_color("#fff"), None);
        assert_eq!(parse_hex_color("#1234567"), None);
        assert_eq!(parse_hex_color("#+12233"), None);
        assert_eq!(parse_hex_color("#ééé"), None);
    }

    #[test]
    fn from_settings_resolves_palettes_overrides_and_warnings() {
        let mut ui = UiSettings {
            theme: " COLORBLIND ".into(),
            ..UiSettings::default()
        };
        ui.colors.insert("ok".into(), "#123456".into());
        ui.colors.insert("err".into(), "bad".into());
        ui.colors.insert("nope".into(), "#abcdef".into());
        let (theme, warnings) = Theme::from_settings(&ui);
        assert_eq!(theme.name, "colorblind");
        assert_eq!(theme.overrides_applied, 1);
        assert_eq!(theme.ok, Color::Rgb(0x12, 0x34, 0x56));
        assert_eq!(theme.err, Theme::colorblind_palette().err);
        assert_eq!(warnings, vec!["err='bad'", "slot 'nope'"]);

        let unknown = UiSettings {
            theme: "retro".into(),
            ..UiSettings::default()
        };
        let (fallback, w2) = Theme::from_settings(&unknown);
        assert_eq!(fallback, Theme::default_palette());
        assert_eq!(w2, vec!["theme 'retro'→default"]);
    }
}
