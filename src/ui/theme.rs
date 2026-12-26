//! Color palette and styled `Span` helpers.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use std::borrow::Cow;

/// Metadata for a built-in color theme preset shown in the theme picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePreset {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
}

pub const THEME_PRESETS: &[ThemePreset] = &[
    ThemePreset {
        id: "default",
        label: "Default",
        description: "Gruvbox-inspired RIONT dark palette",
    },
    ThemePreset {
        id: "colorblind",
        label: "Colorblind",
        description: "Okabe-Ito colorblind-safe palette",
    },
    ThemePreset {
        id: "nord",
        label: "Nord",
        description: "Arctic frost blues and muted snow",
    },
    ThemePreset {
        id: "dracula",
        label: "Dracula",
        description: "Vibrant purple, cyan, and pink accents",
    },
    ThemePreset {
        id: "catppuccin",
        label: "Catppuccin",
        description: "Catppuccin Mocha warm pastels",
    },
    ThemePreset {
        id: "tokyo-night",
        label: "Tokyo Night",
        description: "Cool neon blues, violet, and amber",
    },
    ThemePreset {
        id: "monokai",
        label: "Monokai",
        description: "Classic high-energy lime, cyan, and gold",
    },
    ThemePreset {
        id: "solarized",
        label: "Solarized",
        description: "Solarized Dark balanced accents",
    },
    ThemePreset {
        id: "high-contrast",
        label: "High Contrast",
        description: "Crisp bright accents for sunlit pits",
    },
];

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

    /// Nord arctic dark-terminal palette.
    pub fn nord_palette() -> Self {
        Theme {
            name: "nord",
            overrides_applied: 0,
            muted: Color::Rgb(0x7B, 0x88, 0xA1),
            border_grey: Color::Rgb(0x43, 0x4C, 0x5E),
            mark_grey: Color::Rgb(0x2E, 0x34, 0x40),
            field_perimeter: Color::Rgb(0xD8, 0xDE, 0xE9),
            field_blue: Color::Rgb(0x5E, 0x81, 0xAC),
            field_red: Color::Rgb(0xBF, 0x61, 0x6A),
            robot_blue: Color::Rgb(0x88, 0xC0, 0xD0),
            robot_red: Color::Rgb(0xD0, 0x67, 0x70),
            overlay_members: [
                (Color::Rgb(0x88, 0xC0, 0xD0), Color::Rgb(0x2F, 0x45, 0x4E)), // frost cyan
                (Color::Rgb(0xEB, 0xCB, 0x8B), Color::Rgb(0x4E, 0x43, 0x2C)), // aurora yellow
                (Color::Rgb(0xA3, 0xBE, 0x8C), Color::Rgb(0x34, 0x40, 0x2C)), // aurora green
                (Color::Rgb(0xB4, 0x8E, 0xAD), Color::Rgb(0x40, 0x31, 0x3D)), // aurora purple
            ],
            amber: Color::Rgb(0xEB, 0xCB, 0x8B),
            cyan: Color::Rgb(0x88, 0xC0, 0xD0),
            ok: Color::Rgb(0xA3, 0xBE, 0x8C),
            err: Color::Rgb(0xBF, 0x61, 0x6A),
            warn: Color::Rgb(0xD0, 0x87, 0x70),
            bool_false: Color::Rgb(0xBF, 0x61, 0x6A),
        }
    }

    /// Dracula dark-terminal palette.
    pub fn dracula_palette() -> Self {
        Theme {
            name: "dracula",
            overrides_applied: 0,
            muted: Color::Rgb(0x62, 0x72, 0xA4),
            border_grey: Color::Rgb(0x44, 0x47, 0x5A),
            mark_grey: Color::Rgb(0x34, 0x37, 0x46),
            field_perimeter: Color::Rgb(0xF8, 0xF8, 0xF2),
            field_blue: Color::Rgb(0x62, 0x72, 0xA4),
            field_red: Color::Rgb(0xC9, 0x4A, 0x6D),
            robot_blue: Color::Rgb(0x8B, 0xE9, 0xFD),
            robot_red: Color::Rgb(0xFF, 0x55, 0x55),
            overlay_members: [
                (Color::Rgb(0x8B, 0xE9, 0xFD), Color::Rgb(0x27, 0x46, 0x4E)), // cyan
                (Color::Rgb(0xF1, 0xFA, 0x8C), Color::Rgb(0x4A, 0x4D, 0x28)), // yellow
                (Color::Rgb(0x50, 0xFA, 0x7B), Color::Rgb(0x1E, 0x4A, 0x29)), // green
                (Color::Rgb(0xBD, 0x93, 0xF9), Color::Rgb(0x3C, 0x2D, 0x52)), // purple
            ],
            amber: Color::Rgb(0xFF, 0xB8, 0x6C),
            cyan: Color::Rgb(0x8B, 0xE9, 0xFD),
            ok: Color::Rgb(0x50, 0xFA, 0x7B),
            err: Color::Rgb(0xFF, 0x55, 0x55),
            warn: Color::Rgb(0xF1, 0xFA, 0x8C),
            bool_false: Color::Rgb(0xFF, 0x79, 0xC6),
        }
    }

    /// Catppuccin Mocha warm pastel palette tuned for dark terminals.
    pub fn catppuccin_palette() -> Self {
        Theme {
            name: "catppuccin",
            overrides_applied: 0,
            muted: Color::Rgb(0x7F, 0x84, 0x9C),
            border_grey: Color::Rgb(0x45, 0x47, 0x5A),
            mark_grey: Color::Rgb(0x31, 0x32, 0x44),
            field_perimeter: Color::Rgb(0xCD, 0xD6, 0xF4),
            field_blue: Color::Rgb(0x5B, 0x7F, 0xC7),
            field_red: Color::Rgb(0xB8, 0x5A, 0x73),
            robot_blue: Color::Rgb(0x89, 0xB4, 0xFA),
            robot_red: Color::Rgb(0xF3, 0x8B, 0xA8),
            overlay_members: [
                (Color::Rgb(0x89, 0xDC, 0xEB), Color::Rgb(0x28, 0x44, 0x4A)), // sky
                (Color::Rgb(0xF9, 0xE2, 0xAF), Color::Rgb(0x4D, 0x44, 0x33)), // yellow
                (Color::Rgb(0xA6, 0xE3, 0xA1), Color::Rgb(0x31, 0x47, 0x30)), // green
                (Color::Rgb(0xCB, 0xA6, 0xF7), Color::Rgb(0x3E, 0x31, 0x4D)), // mauve
            ],
            amber: Color::Rgb(0xF9, 0xE2, 0xAF),
            cyan: Color::Rgb(0x89, 0xDC, 0xEB),
            ok: Color::Rgb(0xA6, 0xE3, 0xA1),
            err: Color::Rgb(0xF3, 0x8B, 0xA8),
            warn: Color::Rgb(0xFA, 0xB3, 0x87),
            bool_false: Color::Rgb(0xEB, 0xA0, 0xAC),
        }
    }

    /// Tokyo Night dark-terminal palette.
    pub fn tokyo_night_palette() -> Self {
        Theme {
            name: "tokyo-night",
            overrides_applied: 0,
            muted: Color::Rgb(0x78, 0x7C, 0x99),
            border_grey: Color::Rgb(0x3B, 0x42, 0x61),
            mark_grey: Color::Rgb(0x29, 0x2E, 0x42),
            field_perimeter: Color::Rgb(0xC0, 0xCA, 0xF5),
            field_blue: Color::Rgb(0x4B, 0x6C, 0xB7),
            field_red: Color::Rgb(0xA8, 0x4B, 0x62),
            robot_blue: Color::Rgb(0x7A, 0xA2, 0xF7),
            robot_red: Color::Rgb(0xF7, 0x76, 0x8E),
            overlay_members: [
                (Color::Rgb(0x7D, 0xCF, 0xFF), Color::Rgb(0x22, 0x42, 0x52)), // cyan
                (Color::Rgb(0xE0, 0xAF, 0x68), Color::Rgb(0x47, 0x37, 0x1F)), // amber
                (Color::Rgb(0x9E, 0xCE, 0x6A), Color::Rgb(0x30, 0x40, 0x1F)), // green
                (Color::Rgb(0xBB, 0x9A, 0xF7), Color::Rgb(0x3B, 0x2E, 0x50)), // violet
            ],
            amber: Color::Rgb(0xE0, 0xAF, 0x68),
            cyan: Color::Rgb(0x7D, 0xCF, 0xFF),
            ok: Color::Rgb(0x9E, 0xCE, 0x6A),
            err: Color::Rgb(0xF7, 0x76, 0x8E),
            warn: Color::Rgb(0xFF, 0x9E, 0x64),
            bool_false: Color::Rgb(0xDB, 0x4B, 0x4B),
        }
    }

    /// Monokai high-energy dark-terminal palette.
    pub fn monokai_palette() -> Self {
        Theme {
            name: "monokai",
            overrides_applied: 0,
            muted: Color::Rgb(0x8C, 0x8A, 0x78),
            border_grey: Color::Rgb(0x49, 0x48, 0x3E),
            mark_grey: Color::Rgb(0x34, 0x34, 0x2C),
            field_perimeter: Color::Rgb(0xF8, 0xF8, 0xF2),
            field_blue: Color::Rgb(0x4B, 0x8F, 0xA3),
            field_red: Color::Rgb(0xB3, 0x4B, 0x69),
            robot_blue: Color::Rgb(0x66, 0xD9, 0xEF),
            robot_red: Color::Rgb(0xF9, 0x26, 0x72),
            overlay_members: [
                (Color::Rgb(0x66, 0xD9, 0xEF), Color::Rgb(0x1F, 0x44, 0x4D)), // cyan
                (Color::Rgb(0xE6, 0xDB, 0x74), Color::Rgb(0x47, 0x43, 0x22)), // yellow
                (Color::Rgb(0xA6, 0xE2, 0x2E), Color::Rgb(0x32, 0x45, 0x0E)), // lime
                (Color::Rgb(0xAE, 0x81, 0xFF), Color::Rgb(0x36, 0x27, 0x52)), // purple
            ],
            amber: Color::Rgb(0xE6, 0xDB, 0x74),
            cyan: Color::Rgb(0x66, 0xD9, 0xEF),
            ok: Color::Rgb(0xA6, 0xE2, 0x2E),
            err: Color::Rgb(0xF9, 0x26, 0x72),
            warn: Color::Rgb(0xFD, 0x97, 0x1F),
            bool_false: Color::Rgb(0xE3, 0x52, 0x67),
        }
    }

    /// Solarized Dark balanced palette tuned for dark terminals.
    pub fn solarized_palette() -> Self {
        Theme {
            name: "solarized",
            overrides_applied: 0,
            muted: Color::Rgb(0x83, 0x94, 0x96),
            border_grey: Color::Rgb(0x33, 0x59, 0x66),
            mark_grey: Color::Rgb(0x1E, 0x3E, 0x4A),
            field_perimeter: Color::Rgb(0x93, 0xA1, 0xA1),
            field_blue: Color::Rgb(0x26, 0x8B, 0xD2),
            field_red: Color::Rgb(0xCB, 0x4B, 0x16),
            robot_blue: Color::Rgb(0x58, 0xA6, 0xE0),
            robot_red: Color::Rgb(0xE8, 0x5A, 0x4F),
            overlay_members: [
                (Color::Rgb(0x2A, 0xA1, 0x98), Color::Rgb(0x11, 0x3A, 0x38)), // cyan
                (Color::Rgb(0xB5, 0x89, 0x00), Color::Rgb(0x3E, 0x2F, 0x00)), // yellow
                (Color::Rgb(0x85, 0x99, 0x00), Color::Rgb(0x2C, 0x35, 0x00)), // green
                (Color::Rgb(0xD3, 0x36, 0x82), Color::Rgb(0x45, 0x14, 0x2D)), // magenta
            ],
            amber: Color::Rgb(0xB5, 0x89, 0x00),
            cyan: Color::Rgb(0x2A, 0xA1, 0x98),
            ok: Color::Rgb(0x85, 0x99, 0x00),
            err: Color::Rgb(0xDC, 0x32, 0x2F),
            warn: Color::Rgb(0xCB, 0x4B, 0x16),
            bool_false: Color::Rgb(0xD3, 0x36, 0x82),
        }
    }

    /// High-contrast dark-terminal palette with crisp accents for sunlit pits.
    pub fn high_contrast_palette() -> Self {
        Theme {
            name: "high-contrast",
            overrides_applied: 0,
            muted: Color::Rgb(0xA8, 0xA8, 0xA8),
            border_grey: Color::Rgb(0x66, 0x66, 0x66),
            mark_grey: Color::Rgb(0x40, 0x40, 0x40),
            field_perimeter: Color::Rgb(0xFF, 0xFF, 0xFF),
            field_blue: Color::Rgb(0x33, 0x99, 0xFF),
            field_red: Color::Rgb(0xFF, 0x44, 0x44),
            robot_blue: Color::Rgb(0x00, 0xE5, 0xFF),
            robot_red: Color::Rgb(0xFF, 0x33, 0x66),
            overlay_members: [
                (Color::Rgb(0x00, 0xFF, 0xFF), Color::Rgb(0x00, 0x4D, 0x4D)), // cyan
                (Color::Rgb(0xFF, 0xEE, 0x00), Color::Rgb(0x4D, 0x46, 0x00)), // yellow
                (Color::Rgb(0x00, 0xFF, 0x66), Color::Rgb(0x00, 0x4D, 0x1F)), // green
                (Color::Rgb(0xFF, 0x55, 0xFF), Color::Rgb(0x4D, 0x1A, 0x4D)), // magenta
            ],
            amber: Color::Rgb(0xFF, 0xEE, 0x00),
            cyan: Color::Rgb(0x00, 0xFF, 0xFF),
            ok: Color::Rgb(0x00, 0xFF, 0x66),
            err: Color::Rgb(0xFF, 0x33, 0x33),
            warn: Color::Rgb(0xFF, 0xAA, 0x00),
            bool_false: Color::Rgb(0xFF, 0x66, 0x66),
        }
    }

    /// Resolve a built-in `Theme` preset by ID (case-insensitive, trimmed).
    pub fn by_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "default" | "" => Some(Self::default_palette()),
            "colorblind" => Some(Self::colorblind_palette()),
            "nord" => Some(Self::nord_palette()),
            "dracula" => Some(Self::dracula_palette()),
            "catppuccin" => Some(Self::catppuccin_palette()),
            "tokyo-night" => Some(Self::tokyo_night_palette()),
            "monokai" => Some(Self::monokai_palette()),
            "solarized" => Some(Self::solarized_palette()),
            "high-contrast" => Some(Self::high_contrast_palette()),
            _ => None,
        }
    }

    /// Representative four-color swatch preview `[amber, cyan, ok, err]`.
    pub fn swatches(&self) -> [Color; 4] {
        [self.amber, self.cyan, self.ok, self.err]
    }

    /// Resolve a preset ID and apply per-slot `#RRGGBB` overrides, returning
    /// any warnings for unknown theme names, unknown override keys, or malformed hex values.
    pub fn from_preset_with_overrides(
        preset_id: &str,
        colors: &std::collections::BTreeMap<String, String>,
    ) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let trimmed = preset_id.trim();
        let mut theme = match Self::by_id(trimmed) {
            Some(t) => t,
            None => {
                warnings.push(format!("theme '{}'→default", trimmed));
                Self::default_palette()
            }
        };
        for (key, raw) in colors {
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

    /// Resolve a `Theme` from persistent `UiSettings`, returning any warnings
    /// for unknown theme names, unknown override keys, or malformed hex values.
    pub fn from_settings(ui: &crate::config::UiSettings) -> (Self, Vec<String>) {
        Self::from_preset_with_overrides(&ui.theme, &ui.colors)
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

    #[test]
    fn all_theme_presets_resolve_distinctly_without_warnings() {
        let empty = std::collections::BTreeMap::new();
        let default_theme = Theme::default_palette();
        let mut resolved = Vec::new();
        for preset in THEME_PRESETS {
            let by_id = Theme::by_id(preset.id).expect("preset must resolve via by_id");
            assert_eq!(by_id.name, preset.id);
            let (theme, warnings) = Theme::from_preset_with_overrides(preset.id, &empty);
            assert!(warnings.is_empty(), "unexpected warnings: {:?}", warnings);
            assert_eq!(theme, by_id);
            if preset.id != "default" {
                assert_ne!(
                    theme, default_theme,
                    "preset '{}' should differ from default",
                    preset.id
                );
            }
            for prev in &resolved {
                assert_ne!(
                    &theme, prev,
                    "preset '{}' should be distinct from previous presets",
                    preset.id
                );
            }
            assert_eq!(
                theme.swatches(),
                [theme.amber, theme.cyan, theme.ok, theme.err]
            );
            resolved.push(theme);
        }
        assert_eq!(resolved.len(), 9);
    }

    #[test]
    fn unknown_preset_ids_return_none_and_warn_on_fallback() {
        let empty = std::collections::BTreeMap::new();
        assert_eq!(Theme::by_id("retro"), None);
        assert_eq!(Theme::by_id("nonexistent"), None);
        let (fallback, warnings) = Theme::from_preset_with_overrides("retro", &empty);
        assert_eq!(fallback, Theme::default_palette());
        assert_eq!(warnings, vec!["theme 'retro'→default"]);
        let (fallback2, warnings2) = Theme::from_preset_with_overrides("nonexistent", &empty);
        assert_eq!(fallback2, Theme::default_palette());
        assert_eq!(warnings2, vec!["theme 'nonexistent'→default"]);
    }
}
