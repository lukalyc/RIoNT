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
        description: "Classic RIONT on native terminal bg",
    },
    ThemePreset {
        id: "colorblind",
        label: "Colorblind",
        description: "Okabe-Ito colorblind-safe palette",
    },
    ThemePreset {
        id: "gruvbox",
        label: "Gruvbox",
        description: "Warm charcoal, gold, and terracotta",
    },
    ThemePreset {
        id: "nord",
        label: "Nord",
        description: "Arctic polar slate and frost blue",
    },
    ThemePreset {
        id: "dracula",
        label: "Dracula",
        description: "Midnight plum, neon pink, and mint",
    },
    ThemePreset {
        id: "catppuccin",
        label: "Catppuccin Mocha",
        description: "Espresso indigo and warm pastels",
    },
    ThemePreset {
        id: "catppuccin-latte",
        label: "Catppuccin Latte",
        description: "Crisp light cream for bright pits",
    },
    ThemePreset {
        id: "tokyo-night",
        label: "Tokyo Night",
        description: "Deep navy skyline and electric blue",
    },
    ThemePreset {
        id: "monokai",
        label: "Monokai",
        description: "Olive charcoal, lime, and magenta",
    },
    ThemePreset {
        id: "solarized",
        label: "Solarized Dark",
        description: "Deep ocean teal and amber accents",
    },
    ThemePreset {
        id: "solarized-light",
        label: "Solarized Light",
        description: "Warm parchment sand and crisp ink",
    },
    ThemePreset {
        id: "rose-pine",
        label: "Rose Pine",
        description: "Velvet aubergine, rose gold, pine",
    },
    ThemePreset {
        id: "cyberpunk",
        label: "Cyberpunk",
        description: "Electric magenta on deep violet",
    },
    ThemePreset {
        id: "matrix",
        label: "Matrix",
        description: "Phosphor green CRT terminal glow",
    },
    ThemePreset {
        id: "amber-crt",
        label: "Amber CRT",
        description: "Retro warm amber phosphor glow",
    },
    ThemePreset {
        id: "high-contrast",
        label: "High Contrast",
        description: "Pure ink black, ultra-bright pit",
    },
];

/// Active UI color palette resolved from `config.ui.theme` and `config.ui.colors`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub name: &'static str,
    pub overrides_applied: usize,
    pub bg: Color,
    pub surface: Color,
    pub hud_bg: Color,
    pub fg: Color,
    pub selection_bg: Color,
    pub selection_fg: Color,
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
    /// Base style for the full-screen canvas background and primary text.
    pub fn canvas_style(&self) -> Style {
        Style::default().fg(self.fg).bg(self.bg)
    }

    /// Base style for elevated surfaces (cards, field canvases, modals, toasts).
    pub fn surface_style(&self) -> Style {
        Style::default().fg(self.fg).bg(self.surface)
    }

    /// Base style for the top HUD and bottom status ribbon.
    pub fn hud_style(&self) -> Style {
        Style::default().fg(self.fg).bg(self.hud_bg)
    }

    /// Returns `true` when the theme defines explicit selection colors rather than `REVERSED`.
    pub fn has_custom_selection(&self) -> bool {
        self.selection_bg != Color::Reset && self.selection_fg != Color::Reset
    }

    /// Style for a selected row or highlighted token.
    pub fn selection_style(&self) -> Style {
        if self.has_custom_selection() {
            Style::default().fg(self.selection_fg).bg(self.selection_bg)
        } else {
            Style::default().add_modifier(Modifier::REVERSED)
        }
    }

    /// Bold variant of [`Theme::selection_style`].
    pub fn selection_bold_style(&self) -> Style {
        self.selection_style().add_modifier(Modifier::BOLD)
    }

    /// Bold accent-colored text on top of the active selection highlight.
    pub fn selected_accent_style(&self, accent: Color) -> Style {
        if self.has_custom_selection() {
            Style::default()
                .fg(accent)
                .bg(self.selection_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(accent)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED)
        }
    }

    /// Default RIONT dark-terminal palette (exact original colors).
    pub fn default_palette() -> Self {
        Theme {
            name: "default",
            overrides_applied: 0,
            bg: Color::Reset,
            surface: Color::Reset,
            hud_bg: Color::Reset,
            fg: Color::Reset,
            selection_bg: Color::Reset,
            selection_fg: Color::Reset,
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
            bg: Color::Reset,
            surface: Color::Reset,
            hud_bg: Color::Reset,
            fg: Color::Reset,
            selection_bg: Color::Reset,
            selection_fg: Color::Reset,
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

    /// Gruvbox warm charcoal full-surface palette.
    pub fn gruvbox_palette() -> Self {
        Theme {
            name: "gruvbox",
            overrides_applied: 0,
            bg: Color::Rgb(0x1D, 0x20, 0x21),
            surface: Color::Rgb(0x28, 0x28, 0x28),
            hud_bg: Color::Rgb(0x32, 0x30, 0x2F),
            fg: Color::Rgb(0xEB, 0xDB, 0xB2),
            selection_bg: Color::Rgb(0x50, 0x49, 0x45),
            selection_fg: Color::Rgb(0xFB, 0xF1, 0xC7),
            muted: Color::Rgb(0xA8, 0x99, 0x84),
            border_grey: Color::Rgb(0x66, 0x5E, 0x58),
            mark_grey: Color::Rgb(0x44, 0x3E, 0x3B),
            field_perimeter: Color::Rgb(0xD5, 0xC4, 0xA1),
            field_blue: Color::Rgb(0x45, 0x85, 0x88),
            field_red: Color::Rgb(0xCC, 0x24, 0x1D),
            robot_blue: Color::Rgb(0x83, 0xA5, 0x98),
            robot_red: Color::Rgb(0xFE, 0x6F, 0x59),
            overlay_members: [
                (Color::Rgb(0x83, 0xA5, 0x98), Color::Rgb(0x3D, 0x5B, 0x5C)), // aqua
                (Color::Rgb(0xFA, 0xBD, 0x2F), Color::Rgb(0x66, 0x52, 0x24)), // yellow
                (Color::Rgb(0xB8, 0xBB, 0x26), Color::Rgb(0x4E, 0x55, 0x22)), // green
                (Color::Rgb(0xD3, 0x86, 0x9B), Color::Rgb(0x6F, 0x45, 0x53)), // purple
            ],
            amber: Color::Rgb(0xFA, 0xBD, 0x2F),
            cyan: Color::Rgb(0x83, 0xA5, 0x98),
            ok: Color::Rgb(0xB8, 0xBB, 0x26),
            err: Color::Rgb(0xFE, 0x6F, 0x59),
            warn: Color::Rgb(0xFE, 0x80, 0x19),
            bool_false: Color::Rgb(0xF1, 0x77, 0x27),
        }
    }

    /// Nord arctic full-surface palette.
    pub fn nord_palette() -> Self {
        Theme {
            name: "nord",
            overrides_applied: 0,
            bg: Color::Rgb(0x2E, 0x34, 0x40),
            surface: Color::Rgb(0x3B, 0x42, 0x52),
            hud_bg: Color::Rgb(0x24, 0x29, 0x33),
            fg: Color::Rgb(0xEC, 0xEF, 0xF4),
            selection_bg: Color::Rgb(0x4C, 0x56, 0x6A),
            selection_fg: Color::Rgb(0xEC, 0xEF, 0xF4),
            muted: Color::Rgb(0xA5, 0xB0, 0xC5),
            border_grey: Color::Rgb(0x61, 0x6E, 0x88),
            mark_grey: Color::Rgb(0x54, 0x60, 0x78),
            field_perimeter: Color::Rgb(0xD8, 0xDE, 0xE9),
            field_blue: Color::Rgb(0x5E, 0x81, 0xAC),
            field_red: Color::Rgb(0xBF, 0x61, 0x6A),
            robot_blue: Color::Rgb(0x88, 0xC0, 0xD0),
            robot_red: Color::Rgb(0xE5, 0x9C, 0xA2),
            overlay_members: [
                (Color::Rgb(0x88, 0xC0, 0xD0), Color::Rgb(0x51, 0x75, 0x82)), // frost cyan
                (Color::Rgb(0xEB, 0xCB, 0x8B), Color::Rgb(0x7D, 0x6D, 0x4C)), // aurora yellow
                (Color::Rgb(0xA3, 0xBE, 0x8C), Color::Rgb(0x5D, 0x70, 0x51)), // aurora green
                (Color::Rgb(0xBC, 0x9B, 0xB6), Color::Rgb(0x7E, 0x61, 0x7B)), // aurora purple
            ],
            amber: Color::Rgb(0xEB, 0xCB, 0x8B),
            cyan: Color::Rgb(0x88, 0xC0, 0xD0),
            ok: Color::Rgb(0xA3, 0xBE, 0x8C),
            err: Color::Rgb(0xE5, 0x9C, 0xA2),
            warn: Color::Rgb(0xE4, 0xA0, 0x82),
            bool_false: Color::Rgb(0xE5, 0x9C, 0xA2),
        }
    }

    /// Dracula midnight plum full-surface palette.
    pub fn dracula_palette() -> Self {
        Theme {
            name: "dracula",
            overrides_applied: 0,
            bg: Color::Rgb(0x28, 0x2A, 0x36),
            surface: Color::Rgb(0x32, 0x35, 0x46),
            hud_bg: Color::Rgb(0x1E, 0x1F, 0x29),
            fg: Color::Rgb(0xF8, 0xF8, 0xF2),
            selection_bg: Color::Rgb(0x4B, 0x4F, 0x6B),
            selection_fg: Color::Rgb(0xFF, 0xFF, 0xFF),
            muted: Color::Rgb(0x92, 0xA0, 0xD0),
            border_grey: Color::Rgb(0x54, 0x59, 0x73),
            mark_grey: Color::Rgb(0x4C, 0x50, 0x6B),
            field_perimeter: Color::Rgb(0xF8, 0xF8, 0xF2),
            field_blue: Color::Rgb(0x62, 0x95, 0xD1),
            field_red: Color::Rgb(0xD9, 0x59, 0x7A),
            robot_blue: Color::Rgb(0x8B, 0xE9, 0xFD),
            robot_red: Color::Rgb(0xFF, 0x77, 0x77),
            overlay_members: [
                (Color::Rgb(0x8B, 0xE9, 0xFD), Color::Rgb(0x3F, 0x72, 0x80)), // cyan
                (Color::Rgb(0xF1, 0xFA, 0x8C), Color::Rgb(0x78, 0x7D, 0x42)), // yellow
                (Color::Rgb(0x50, 0xFA, 0x7B), Color::Rgb(0x2D, 0x78, 0x44)), // green
                (Color::Rgb(0xBD, 0x93, 0xF9), Color::Rgb(0x6A, 0x52, 0x91)), // purple
            ],
            amber: Color::Rgb(0xFF, 0xB8, 0x6C),
            cyan: Color::Rgb(0x8B, 0xE9, 0xFD),
            ok: Color::Rgb(0x50, 0xFA, 0x7B),
            err: Color::Rgb(0xFF, 0x77, 0x77),
            warn: Color::Rgb(0xF1, 0xFA, 0x8C),
            bool_false: Color::Rgb(0xFF, 0x79, 0xC6),
        }
    }

    /// Catppuccin Mocha espresso indigo full-surface palette.
    pub fn catppuccin_palette() -> Self {
        Theme {
            name: "catppuccin",
            overrides_applied: 0,
            bg: Color::Rgb(0x1E, 0x1E, 0x2E),
            surface: Color::Rgb(0x27, 0x27, 0x3A),
            hud_bg: Color::Rgb(0x18, 0x18, 0x25),
            fg: Color::Rgb(0xCD, 0xD6, 0xF4),
            selection_bg: Color::Rgb(0x45, 0x47, 0x5A),
            selection_fg: Color::Rgb(0xF5, 0xE0, 0xDC),
            muted: Color::Rgb(0x93, 0x99, 0xB2),
            border_grey: Color::Rgb(0x58, 0x5B, 0x70),
            mark_grey: Color::Rgb(0x45, 0x47, 0x5A),
            field_perimeter: Color::Rgb(0xCD, 0xD6, 0xF4),
            field_blue: Color::Rgb(0x5B, 0x7F, 0xC7),
            field_red: Color::Rgb(0xC7, 0x62, 0x7E),
            robot_blue: Color::Rgb(0x89, 0xB4, 0xFA),
            robot_red: Color::Rgb(0xF3, 0x8B, 0xA8),
            overlay_members: [
                (Color::Rgb(0x89, 0xDC, 0xEB), Color::Rgb(0x3C, 0x6C, 0x78)), // sky
                (Color::Rgb(0xF9, 0xE2, 0xAF), Color::Rgb(0x73, 0x65, 0x4B)), // yellow
                (Color::Rgb(0xA6, 0xE3, 0xA1), Color::Rgb(0x49, 0x6E, 0x47)), // green
                (Color::Rgb(0xCB, 0xA6, 0xF7), Color::Rgb(0x5D, 0x4A, 0x75)), // mauve
            ],
            amber: Color::Rgb(0xF9, 0xE2, 0xAF),
            cyan: Color::Rgb(0x89, 0xDC, 0xEB),
            ok: Color::Rgb(0xA6, 0xE3, 0xA1),
            err: Color::Rgb(0xF3, 0x8B, 0xA8),
            warn: Color::Rgb(0xFA, 0xB3, 0x87),
            bool_false: Color::Rgb(0xEB, 0xA0, 0xAC),
        }
    }

    /// Catppuccin Latte crisp light full-surface palette for bright pits.
    pub fn catppuccin_latte_palette() -> Self {
        Theme {
            name: "catppuccin-latte",
            overrides_applied: 0,
            bg: Color::Rgb(0xEF, 0xF1, 0xF5),
            surface: Color::Rgb(0xE6, 0xE9, 0xEF),
            hud_bg: Color::Rgb(0xDC, 0xE0, 0xE8),
            fg: Color::Rgb(0x4C, 0x4F, 0x69),
            selection_bg: Color::Rgb(0xBC, 0xC0, 0xCC),
            selection_fg: Color::Rgb(0x1E, 0x1E, 0x2E),
            muted: Color::Rgb(0x5F, 0x61, 0x74),
            border_grey: Color::Rgb(0x98, 0x9C, 0xAE),
            mark_grey: Color::Rgb(0xBC, 0xC0, 0xCC),
            field_perimeter: Color::Rgb(0x4C, 0x4F, 0x69),
            field_blue: Color::Rgb(0x1E, 0x66, 0xF5),
            field_red: Color::Rgb(0xD2, 0x0F, 0x39),
            robot_blue: Color::Rgb(0x03, 0x69, 0x92),
            robot_red: Color::Rgb(0xC1, 0x1A, 0x29),
            overlay_members: [
                (Color::Rgb(0x1D, 0x65, 0xF5), Color::Rgb(0x8A, 0xAD, 0xF1)), // blue
                (Color::Rgb(0x9F, 0x49, 0x08), Color::Rgb(0xDA, 0xA2, 0x5F)), // amber
                (Color::Rgb(0x13, 0x71, 0x36), Color::Rgb(0x6F, 0xBD, 0x8A)), // green
                (Color::Rgb(0x88, 0x39, 0xEF), Color::Rgb(0xC4, 0x9B, 0xF0)), // mauve
            ],
            amber: Color::Rgb(0x9F, 0x49, 0x08),
            cyan: Color::Rgb(0x0D, 0x6A, 0x84),
            ok: Color::Rgb(0x13, 0x71, 0x36),
            err: Color::Rgb(0xC3, 0x0E, 0x35),
            warn: Color::Rgb(0xAF, 0x3A, 0x0B),
            bool_false: Color::Rgb(0xBE, 0x12, 0x3C),
        }
    }

    /// Tokyo Night deep navy full-surface palette.
    pub fn tokyo_night_palette() -> Self {
        Theme {
            name: "tokyo-night",
            overrides_applied: 0,
            bg: Color::Rgb(0x1A, 0x1B, 0x26),
            surface: Color::Rgb(0x24, 0x28, 0x3B),
            hud_bg: Color::Rgb(0x16, 0x16, 0x1E),
            fg: Color::Rgb(0xC0, 0xCA, 0xF5),
            selection_bg: Color::Rgb(0x36, 0x4A, 0x82),
            selection_fg: Color::Rgb(0xFF, 0xFF, 0xFF),
            muted: Color::Rgb(0x93, 0x9B, 0xBF),
            border_grey: Color::Rgb(0x42, 0x4A, 0x6A),
            mark_grey: Color::Rgb(0x3B, 0x42, 0x61),
            field_perimeter: Color::Rgb(0xC0, 0xCA, 0xF5),
            field_blue: Color::Rgb(0x5A, 0x7F, 0xD6),
            field_red: Color::Rgb(0xBD, 0x59, 0x72),
            robot_blue: Color::Rgb(0x7A, 0xA2, 0xF7),
            robot_red: Color::Rgb(0xF7, 0x76, 0x8E),
            overlay_members: [
                (Color::Rgb(0x7D, 0xCF, 0xFF), Color::Rgb(0x35, 0x66, 0x80)), // cyan
                (Color::Rgb(0xE0, 0xAF, 0x68), Color::Rgb(0x6B, 0x53, 0x2F)), // amber
                (Color::Rgb(0x9E, 0xCE, 0x6A), Color::Rgb(0x4A, 0x66, 0x30)), // green
                (Color::Rgb(0xBB, 0x9A, 0xF7), Color::Rgb(0x5B, 0x48, 0x7D)), // violet
            ],
            amber: Color::Rgb(0xE0, 0xAF, 0x68),
            cyan: Color::Rgb(0x7D, 0xCF, 0xFF),
            ok: Color::Rgb(0x9E, 0xCE, 0x6A),
            err: Color::Rgb(0xF7, 0x76, 0x8E),
            warn: Color::Rgb(0xFF, 0x9E, 0x64),
            bool_false: Color::Rgb(0xE5, 0x7F, 0x7F),
        }
    }

    /// Monokai olive charcoal full-surface palette.
    pub fn monokai_palette() -> Self {
        Theme {
            name: "monokai",
            overrides_applied: 0,
            bg: Color::Rgb(0x27, 0x28, 0x22),
            surface: Color::Rgb(0x32, 0x33, 0x2B),
            hud_bg: Color::Rgb(0x1E, 0x1F, 0x1A),
            fg: Color::Rgb(0xF8, 0xF8, 0xF2),
            selection_bg: Color::Rgb(0x49, 0x48, 0x3E),
            selection_fg: Color::Rgb(0xFF, 0xFF, 0xFF),
            muted: Color::Rgb(0x9E, 0x9C, 0x89),
            border_grey: Color::Rgb(0x57, 0x56, 0x4B),
            mark_grey: Color::Rgb(0x4E, 0x4D, 0x42),
            field_perimeter: Color::Rgb(0xF8, 0xF8, 0xF2),
            field_blue: Color::Rgb(0x54, 0xA2, 0xB8),
            field_red: Color::Rgb(0xC9, 0x55, 0x77),
            robot_blue: Color::Rgb(0x66, 0xD9, 0xEF),
            robot_red: Color::Rgb(0xFF, 0x64, 0x9B),
            overlay_members: [
                (Color::Rgb(0x66, 0xD9, 0xEF), Color::Rgb(0x32, 0x6C, 0x78)), // cyan
                (Color::Rgb(0xE6, 0xDB, 0x74), Color::Rgb(0x6E, 0x69, 0x37)), // yellow
                (Color::Rgb(0xA6, 0xE2, 0x2E), Color::Rgb(0x50, 0x6E, 0x18)), // lime
                (Color::Rgb(0xAE, 0x81, 0xFF), Color::Rgb(0x67, 0x4B, 0x99)), // purple
            ],
            amber: Color::Rgb(0xE6, 0xDB, 0x74),
            cyan: Color::Rgb(0x66, 0xD9, 0xEF),
            ok: Color::Rgb(0xA6, 0xE2, 0x2E),
            err: Color::Rgb(0xFF, 0x64, 0x9B),
            warn: Color::Rgb(0xFD, 0x97, 0x1F),
            bool_false: Color::Rgb(0xE9, 0x79, 0x8A),
        }
    }

    /// Solarized Dark deep ocean teal full-surface palette.
    pub fn solarized_palette() -> Self {
        Theme {
            name: "solarized",
            overrides_applied: 0,
            bg: Color::Rgb(0x00, 0x2B, 0x36),
            surface: Color::Rgb(0x07, 0x36, 0x42),
            hud_bg: Color::Rgb(0x00, 0x21, 0x2B),
            fg: Color::Rgb(0x93, 0xA1, 0xA1),
            selection_bg: Color::Rgb(0x0E, 0x4D, 0x5C),
            selection_fg: Color::Rgb(0xFD, 0xF6, 0xE3),
            muted: Color::Rgb(0x8D, 0x9D, 0x9E),
            border_grey: Color::Rgb(0x33, 0x59, 0x66),
            mark_grey: Color::Rgb(0x25, 0x4D, 0x5C),
            field_perimeter: Color::Rgb(0x93, 0xA1, 0xA1),
            field_blue: Color::Rgb(0x26, 0x8B, 0xD2),
            field_red: Color::Rgb(0xCB, 0x4B, 0x16),
            robot_blue: Color::Rgb(0x58, 0xA6, 0xE0),
            robot_red: Color::Rgb(0xF2, 0x73, 0x68),
            overlay_members: [
                (Color::Rgb(0x2C, 0xAB, 0xA1), Color::Rgb(0x1A, 0x69, 0x64)), // cyan
                (Color::Rgb(0xC2, 0x93, 0x00), Color::Rgb(0x70, 0x55, 0x13)), // yellow
                (Color::Rgb(0x8E, 0xA4, 0x00), Color::Rgb(0x50, 0x5F, 0x16)), // green
                (Color::Rgb(0xDE, 0x67, 0xA0), Color::Rgb(0x94, 0x37, 0x64)), // magenta
            ],
            amber: Color::Rgb(0xC2, 0x93, 0x00),
            cyan: Color::Rgb(0x2C, 0xAB, 0xA1),
            ok: Color::Rgb(0x8E, 0xA4, 0x00),
            err: Color::Rgb(0xF2, 0x73, 0x68),
            warn: Color::Rgb(0xE4, 0x7F, 0x50),
            bool_false: Color::Rgb(0xE4, 0x75, 0xAB),
        }
    }

    /// Solarized Light warm parchment full-surface palette.
    pub fn solarized_light_palette() -> Self {
        Theme {
            name: "solarized-light",
            overrides_applied: 0,
            bg: Color::Rgb(0xFD, 0xF6, 0xE3),
            surface: Color::Rgb(0xEE, 0xE8, 0xD5),
            hud_bg: Color::Rgb(0xE4, 0xDE, 0xC9),
            fg: Color::Rgb(0x07, 0x36, 0x42),
            selection_bg: Color::Rgb(0xD5, 0xCE, 0xB8),
            selection_fg: Color::Rgb(0x00, 0x2B, 0x36),
            muted: Color::Rgb(0x50, 0x64, 0x6B),
            border_grey: Color::Rgb(0x90, 0x9E, 0x9E),
            mark_grey: Color::Rgb(0xC6, 0xBE, 0xAA),
            field_perimeter: Color::Rgb(0x07, 0x36, 0x42),
            field_blue: Color::Rgb(0x1D, 0x6F, 0xA5),
            field_red: Color::Rgb(0xB9, 0x38, 0x22),
            robot_blue: Color::Rgb(0x00, 0x66, 0x9D),
            robot_red: Color::Rgb(0xBA, 0x25, 0x26),
            overlay_members: [
                (Color::Rgb(0x0C, 0x6B, 0x6F), Color::Rgb(0x79, 0xB6, 0xB6)), // cyan
                (Color::Rgb(0x84, 0x58, 0x00), Color::Rgb(0xCA, 0xA8, 0x53)), // amber
                (Color::Rgb(0x4C, 0x6A, 0x00), Color::Rgb(0x9E, 0xB5, 0x65)), // green
                (Color::Rgb(0x9E, 0x1C, 0x5B), Color::Rgb(0xD6, 0x8F, 0xB0)), // magenta
            ],
            amber: Color::Rgb(0x84, 0x58, 0x00),
            cyan: Color::Rgb(0x0C, 0x6B, 0x6F),
            ok: Color::Rgb(0x4C, 0x6A, 0x00),
            err: Color::Rgb(0xBA, 0x25, 0x26),
            warn: Color::Rgb(0xA6, 0x3C, 0x00),
            bool_false: Color::Rgb(0x9E, 0x1C, 0x5B),
        }
    }

    /// Rose Pine velvet aubergine full-surface palette.
    pub fn rose_pine_palette() -> Self {
        Theme {
            name: "rose-pine",
            overrides_applied: 0,
            bg: Color::Rgb(0x19, 0x17, 0x24),
            surface: Color::Rgb(0x23, 0x20, 0x33),
            hud_bg: Color::Rgb(0x12, 0x10, 0x1B),
            fg: Color::Rgb(0xE0, 0xDE, 0xF4),
            selection_bg: Color::Rgb(0x40, 0x3D, 0x52),
            selection_fg: Color::Rgb(0xFA, 0xF4, 0xED),
            muted: Color::Rgb(0x90, 0x8C, 0xAA),
            border_grey: Color::Rgb(0x4A, 0x46, 0x61),
            mark_grey: Color::Rgb(0x3E, 0x3A, 0x54),
            field_perimeter: Color::Rgb(0xE0, 0xDE, 0xF4),
            field_blue: Color::Rgb(0x3E, 0x8F, 0xB0),
            field_red: Color::Rgb(0xEB, 0x6F, 0x92),
            robot_blue: Color::Rgb(0x9C, 0xCF, 0xD8),
            robot_red: Color::Rgb(0xEB, 0x6F, 0x92),
            overlay_members: [
                (Color::Rgb(0x9C, 0xCF, 0xD8), Color::Rgb(0x4D, 0x6B, 0x73)), // foam
                (Color::Rgb(0xF6, 0xC1, 0x77), Color::Rgb(0x7A, 0x5F, 0x3B)), // gold
                (Color::Rgb(0x9A, 0xD5, 0xA6), Color::Rgb(0x4B, 0x6E, 0x4D)), // mint
                (Color::Rgb(0xC4, 0xA7, 0xE7), Color::Rgb(0x5E, 0x4E, 0x73)), // iris
            ],
            amber: Color::Rgb(0xF6, 0xC1, 0x77),
            cyan: Color::Rgb(0x9C, 0xCF, 0xD8),
            ok: Color::Rgb(0x9A, 0xD5, 0xA6),
            err: Color::Rgb(0xEB, 0x6F, 0x92),
            warn: Color::Rgb(0xEA, 0x9A, 0x6E),
            bool_false: Color::Rgb(0xD4, 0x6A, 0x8E),
        }
    }

    /// Cyberpunk electric magenta and deep violet full-surface palette.
    pub fn cyberpunk_palette() -> Self {
        Theme {
            name: "cyberpunk",
            overrides_applied: 0,
            bg: Color::Rgb(0x15, 0x08, 0x2A),
            surface: Color::Rgb(0x26, 0x10, 0x47),
            hud_bg: Color::Rgb(0x0B, 0x04, 0x17),
            fg: Color::Rgb(0xF5, 0xE6, 0xFF),
            selection_bg: Color::Rgb(0x46, 0x1E, 0x7A),
            selection_fg: Color::Rgb(0xFF, 0xF2, 0x00),
            muted: Color::Rgb(0xA7, 0x8B, 0xFA),
            border_grey: Color::Rgb(0x57, 0x2A, 0x91),
            mark_grey: Color::Rgb(0x44, 0x1F, 0x73),
            field_perimeter: Color::Rgb(0xF5, 0xE6, 0xFF),
            field_blue: Color::Rgb(0x00, 0xD4, 0xFF),
            field_red: Color::Rgb(0xFF, 0x2E, 0x88),
            robot_blue: Color::Rgb(0x00, 0xF0, 0xFF),
            robot_red: Color::Rgb(0xFF, 0x2A, 0x6D),
            overlay_members: [
                (Color::Rgb(0x00, 0xF0, 0xFF), Color::Rgb(0x0A, 0x6E, 0x7A)), // neon cyan
                (Color::Rgb(0xFF, 0xE6, 0x00), Color::Rgb(0x7A, 0x6E, 0x08)), // neon yellow
                (Color::Rgb(0x05, 0xFF, 0xA1), Color::Rgb(0x0C, 0x75, 0x4F)), // neon mint
                (Color::Rgb(0xFF, 0x2E, 0x97), Color::Rgb(0x87, 0x1B, 0x52)), // hot pink
            ],
            amber: Color::Rgb(0xFF, 0xE6, 0x00),
            cyan: Color::Rgb(0x00, 0xF0, 0xFF),
            ok: Color::Rgb(0x05, 0xFF, 0xA1),
            err: Color::Rgb(0xFF, 0x2A, 0x6D),
            warn: Color::Rgb(0xFF, 0x9E, 0x00),
            bool_false: Color::Rgb(0xFF, 0x2E, 0x97),
        }
    }

    /// Matrix phosphor green CRT full-surface palette.
    pub fn matrix_palette() -> Self {
        Theme {
            name: "matrix",
            overrides_applied: 0,
            bg: Color::Rgb(0x05, 0x12, 0x0A),
            surface: Color::Rgb(0x0D, 0x2B, 0x17),
            hud_bg: Color::Rgb(0x02, 0x09, 0x04),
            fg: Color::Rgb(0xB8, 0xFF, 0xC8),
            selection_bg: Color::Rgb(0x18, 0x54, 0x2B),
            selection_fg: Color::Rgb(0xFF, 0xFF, 0xFF),
            muted: Color::Rgb(0x4F, 0xAA, 0x69),
            border_grey: Color::Rgb(0x1D, 0x59, 0x31),
            mark_grey: Color::Rgb(0x16, 0x43, 0x25),
            field_perimeter: Color::Rgb(0x8C, 0xFF, 0xAA),
            field_blue: Color::Rgb(0x2E, 0xB8, 0x86),
            field_red: Color::Rgb(0xB8, 0x4D, 0x4D),
            robot_blue: Color::Rgb(0x00, 0xFF, 0xA8),
            robot_red: Color::Rgb(0xFF, 0x65, 0x65),
            overlay_members: [
                (Color::Rgb(0x00, 0xFF, 0x66), Color::Rgb(0x0A, 0x6E, 0x30)), // phosphor
                (Color::Rgb(0xC8, 0xFF, 0x3D), Color::Rgb(0x58, 0x70, 0x1C)), // lime
                (Color::Rgb(0x00, 0xE5, 0xB0), Color::Rgb(0x0A, 0x63, 0x4E)), // seafoam
                (Color::Rgb(0x88, 0xFF, 0x88), Color::Rgb(0x3A, 0x6E, 0x3A)), // pale green
            ],
            amber: Color::Rgb(0xA8, 0xFF, 0x3E),
            cyan: Color::Rgb(0x00, 0xE5, 0xB0),
            ok: Color::Rgb(0x00, 0xFF, 0x66),
            err: Color::Rgb(0xFF, 0x65, 0x65),
            warn: Color::Rgb(0xE0, 0xE0, 0x40),
            bool_false: Color::Rgb(0xDE, 0x7C, 0x7C),
        }
    }

    /// Retro warm amber phosphor CRT full-surface palette.
    pub fn amber_crt_palette() -> Self {
        Theme {
            name: "amber-crt",
            overrides_applied: 0,
            bg: Color::Rgb(0x15, 0x0E, 0x04),
            surface: Color::Rgb(0x2B, 0x1C, 0x09),
            hud_bg: Color::Rgb(0x0B, 0x07, 0x02),
            fg: Color::Rgb(0xFF, 0xD6, 0x8A),
            selection_bg: Color::Rgb(0x57, 0x39, 0x0C),
            selection_fg: Color::Rgb(0xFF, 0xF2, 0xCC),
            muted: Color::Rgb(0xB0, 0x84, 0x41),
            border_grey: Color::Rgb(0x5C, 0x3E, 0x12),
            mark_grey: Color::Rgb(0x49, 0x31, 0x0D),
            field_perimeter: Color::Rgb(0xFF, 0xD6, 0x8A),
            field_blue: Color::Rgb(0xD9, 0xA0, 0x43),
            field_red: Color::Rgb(0xC9, 0x5B, 0x2B),
            robot_blue: Color::Rgb(0xFF, 0xE4, 0xA0),
            robot_red: Color::Rgb(0xFF, 0x6B, 0x35),
            overlay_members: [
                (Color::Rgb(0xFF, 0xB0, 0x00), Color::Rgb(0x75, 0x50, 0x08)), // amber
                (Color::Rgb(0xFF, 0xE0, 0x66), Color::Rgb(0x75, 0x66, 0x2F)), // warm gold
                (Color::Rgb(0xC8, 0xB8, 0x4B), Color::Rgb(0x5C, 0x54, 0x22)), // brass
                (Color::Rgb(0xFF, 0x7A, 0x33), Color::Rgb(0x76, 0x39, 0x18)), // orange
            ],
            amber: Color::Rgb(0xFF, 0xB0, 0x00),
            cyan: Color::Rgb(0xFF, 0xD9, 0x7D),
            ok: Color::Rgb(0xC8, 0xD6, 0x4D),
            err: Color::Rgb(0xFF, 0x5E, 0x3A),
            warn: Color::Rgb(0xFF, 0x99, 0x00),
            bool_false: Color::Rgb(0xDA, 0x6B, 0x4F),
        }
    }

    /// High-contrast dark full-surface palette with ultra-bright pit accents.
    pub fn high_contrast_palette() -> Self {
        Theme {
            name: "high-contrast",
            overrides_applied: 0,
            bg: Color::Rgb(0x00, 0x00, 0x00),
            surface: Color::Rgb(0x12, 0x12, 0x12),
            hud_bg: Color::Rgb(0x0A, 0x0A, 0x0A),
            fg: Color::Rgb(0xFF, 0xFF, 0xFF),
            selection_bg: Color::Rgb(0x00, 0x4A, 0x73),
            selection_fg: Color::Rgb(0xFF, 0xFF, 0xFF),
            muted: Color::Rgb(0xA8, 0xA8, 0xA8),
            border_grey: Color::Rgb(0x66, 0x66, 0x66),
            mark_grey: Color::Rgb(0x40, 0x40, 0x40),
            field_perimeter: Color::Rgb(0xFF, 0xFF, 0xFF),
            field_blue: Color::Rgb(0x33, 0x99, 0xFF),
            field_red: Color::Rgb(0xFF, 0x44, 0x44),
            robot_blue: Color::Rgb(0x00, 0xE5, 0xFF),
            robot_red: Color::Rgb(0xFF, 0x60, 0x88),
            overlay_members: [
                (Color::Rgb(0x00, 0xFF, 0xFF), Color::Rgb(0x00, 0x4D, 0x4D)), // cyan
                (Color::Rgb(0xFF, 0xEE, 0x00), Color::Rgb(0x4D, 0x46, 0x00)), // yellow
                (Color::Rgb(0x00, 0xFF, 0x66), Color::Rgb(0x00, 0x4D, 0x1F)), // green
                (Color::Rgb(0xFF, 0x55, 0xFF), Color::Rgb(0x6B, 0x24, 0x6B)), // magenta
            ],
            amber: Color::Rgb(0xFF, 0xEE, 0x00),
            cyan: Color::Rgb(0x00, 0xFF, 0xFF),
            ok: Color::Rgb(0x00, 0xFF, 0x66),
            err: Color::Rgb(0xFF, 0x61, 0x61),
            warn: Color::Rgb(0xFF, 0xAA, 0x00),
            bool_false: Color::Rgb(0xFF, 0x66, 0x66),
        }
    }

    /// Resolve a built-in `Theme` preset by ID (case-insensitive, trimmed).
    pub fn by_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "default" | "" => Some(Self::default_palette()),
            "colorblind" => Some(Self::colorblind_palette()),
            "gruvbox" => Some(Self::gruvbox_palette()),
            "nord" => Some(Self::nord_palette()),
            "dracula" => Some(Self::dracula_palette()),
            "catppuccin" => Some(Self::catppuccin_palette()),
            "catppuccin-latte" => Some(Self::catppuccin_latte_palette()),
            "tokyo-night" => Some(Self::tokyo_night_palette()),
            "monokai" => Some(Self::monokai_palette()),
            "solarized" => Some(Self::solarized_palette()),
            "solarized-light" => Some(Self::solarized_light_palette()),
            "rose-pine" => Some(Self::rose_pine_palette()),
            "cyberpunk" => Some(Self::cyberpunk_palette()),
            "matrix" => Some(Self::matrix_palette()),
            "amber-crt" => Some(Self::amber_crt_palette()),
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
                "bg" => &mut theme.bg,
                "surface" => &mut theme.surface,
                "hud_bg" => &mut theme.hud_bg,
                "fg" => &mut theme.fg,
                "selection_bg" => &mut theme.selection_bg,
                "selection_fg" => &mut theme.selection_fg,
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

pub(super) fn rev_themed<'a>(s: impl Into<Cow<'a, str>>, theme: &Theme) -> Span<'a> {
    Span::styled(s.into(), theme.selection_style())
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

    fn relative_luminance(color: Color) -> f64 {
        let (r, g, b) = match color {
            Color::Rgb(r, g, b) => (r, g, b),
            other => panic!("expected RGB color, got {:?}", other),
        };
        let channel = |c: u8| {
            let s = f64::from(c) / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
    }

    fn contrast_ratio(a: Color, b: Color) -> f64 {
        let la = relative_luminance(a);
        let lb = relative_luminance(b);
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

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
            assert!(
                preset.description.chars().count() <= 36,
                "preset '{}' description too long ({} chars): {:?}",
                preset.id,
                preset.description.chars().count(),
                preset.description
            );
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
        assert_eq!(resolved.len(), 16);
    }

    #[test]
    fn styled_presets_have_full_surfaces_and_wcag_contrast() {
        for preset in THEME_PRESETS {
            let theme = Theme::by_id(preset.id).expect("preset must resolve");
            if matches!(preset.id, "default" | "colorblind") {
                assert_eq!(theme.bg, Color::Reset, "{}", preset.id);
                assert_eq!(theme.surface, Color::Reset, "{}", preset.id);
                assert_eq!(theme.hud_bg, Color::Reset, "{}", preset.id);
                assert_eq!(theme.fg, Color::Reset, "{}", preset.id);
                assert_eq!(theme.selection_bg, Color::Reset, "{}", preset.id);
                assert_eq!(theme.selection_fg, Color::Reset, "{}", preset.id);
                assert!(!theme.has_custom_selection(), "{}", preset.id);
                continue;
            }
            assert_ne!(theme.bg, Color::Reset, "{}", preset.id);
            assert_ne!(theme.surface, Color::Reset, "{}", preset.id);
            assert_ne!(theme.hud_bg, Color::Reset, "{}", preset.id);
            assert_ne!(theme.fg, Color::Reset, "{}", preset.id);
            assert_ne!(theme.selection_bg, Color::Reset, "{}", preset.id);
            assert_ne!(theme.selection_fg, Color::Reset, "{}", preset.id);
            assert!(theme.has_custom_selection(), "{}", preset.id);

            let fg_bg = contrast_ratio(theme.fg, theme.bg);
            let fg_surface = contrast_ratio(theme.fg, theme.surface);
            let fg_hud = contrast_ratio(theme.fg, theme.hud_bg);
            let sel = contrast_ratio(theme.selection_fg, theme.selection_bg);
            assert!(
                fg_bg >= 4.5,
                "preset '{}' fg/bg contrast {:.2} < 4.5",
                preset.id,
                fg_bg
            );
            assert!(
                fg_surface >= 4.5,
                "preset '{}' fg/surface contrast {:.2} < 4.5",
                preset.id,
                fg_surface
            );
            assert!(
                fg_hud >= 4.5,
                "preset '{}' fg/hud_bg contrast {:.2} < 4.5",
                preset.id,
                fg_hud
            );
            assert!(
                sel >= 4.5,
                "preset '{}' selection contrast {:.2} < 4.5",
                preset.id,
                sel
            );
            let semantic_slots = [
                ("muted", theme.muted),
                ("amber", theme.amber),
                ("cyan", theme.cyan),
                ("ok", theme.ok),
                ("err", theme.err),
                ("warn", theme.warn),
                ("bool_false", theme.bool_false),
                ("robot_blue", theme.robot_blue),
                ("robot_red", theme.robot_red),
            ];
            let base_surfaces = [
                ("bg", theme.bg, 4.5),
                ("surface", theme.surface, 4.5),
                ("hud_bg", theme.hud_bg, 4.5),
                ("selection_bg", theme.selection_bg, 3.0),
            ];
            for (slot_name, color) in semantic_slots {
                for (surf_name, surf_color, min_ratio) in base_surfaces {
                    let ratio = contrast_ratio(color, surf_color);
                    assert!(
                        ratio >= min_ratio,
                        "preset '{}' {}/{} contrast {:.2} < {:.1}",
                        preset.id,
                        slot_name,
                        surf_name,
                        ratio,
                        min_ratio
                    );
                }
            }
            let border_hud = contrast_ratio(theme.border_grey, theme.hud_bg);
            assert!(
                border_hud >= 2.0,
                "preset '{}' border_grey/hud_bg contrast {:.2} < 2.0",
                preset.id,
                border_hud
            );
            for (i, (ov_fg, ov_trail)) in theme.overlay_members.iter().enumerate() {
                let fg_ratio = contrast_ratio(*ov_fg, theme.surface);
                let trail_ratio = contrast_ratio(*ov_trail, theme.surface);
                assert!(
                    fg_ratio >= 4.0,
                    "preset '{}' overlay_members[{}].fg/surface contrast {:.2} < 4.0",
                    preset.id,
                    i,
                    fg_ratio
                );
                assert!(
                    trail_ratio >= 1.8,
                    "preset '{}' overlay_members[{}].trail/surface contrast {:.2} < 1.8",
                    preset.id,
                    i,
                    trail_ratio
                );
            }
            if matches!(preset.id, "catppuccin-latte" | "solarized-light") {
                assert!(
                    relative_luminance(theme.bg) > relative_luminance(theme.fg),
                    "light preset '{}' should have bg brighter than fg",
                    preset.id
                );
            }
        }
    }

    #[test]
    fn single_sided_selection_override_falls_back_to_reversed() {
        let mut fg_only = std::collections::BTreeMap::new();
        fg_only.insert("selection_fg".into(), "#ffffff".into());
        let (t_fg, w_fg) = Theme::from_preset_with_overrides("default", &fg_only);
        assert!(w_fg.is_empty(), "unexpected warnings: {:?}", w_fg);
        assert_eq!(t_fg.selection_fg, Color::Rgb(0xFF, 0xFF, 0xFF));
        assert_eq!(t_fg.selection_bg, Color::Reset);
        assert!(!t_fg.has_custom_selection());
        assert_eq!(
            t_fg.selection_style(),
            Style::default().add_modifier(Modifier::REVERSED)
        );
        assert_eq!(
            t_fg.selection_bold_style(),
            Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        );
        assert_eq!(
            t_fg.selected_accent_style(t_fg.amber),
            Style::default()
                .fg(t_fg.amber)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED)
        );

        let mut bg_only = std::collections::BTreeMap::new();
        bg_only.insert("selection_bg".into(), "#123456".into());
        let (t_bg, w_bg) = Theme::from_preset_with_overrides("default", &bg_only);
        assert!(w_bg.is_empty(), "unexpected warnings: {:?}", w_bg);
        assert_eq!(t_bg.selection_bg, Color::Rgb(0x12, 0x34, 0x56));
        assert_eq!(t_bg.selection_fg, Color::Reset);
        assert!(!t_bg.has_custom_selection());
        assert_eq!(
            t_bg.selection_style(),
            Style::default().add_modifier(Modifier::REVERSED)
        );
        assert_eq!(
            t_bg.selection_bold_style(),
            Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        );
        assert_eq!(
            t_bg.selected_accent_style(t_bg.amber),
            Style::default()
                .fg(t_bg.amber)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED)
        );
    }

    #[test]
    fn surface_override_slots_apply_cleanly() {
        let mut colors = std::collections::BTreeMap::new();
        colors.insert("bg".into(), "#010203".into());
        colors.insert("surface".into(), "#111213".into());
        colors.insert("hud_bg".into(), "#212223".into());
        colors.insert("fg".into(), "#e1e2e3".into());
        colors.insert("selection_bg".into(), "#313233".into());
        colors.insert("selection_fg".into(), "#f1f2f3".into());

        let (theme, warnings) = Theme::from_preset_with_overrides("default", &colors);
        assert!(warnings.is_empty(), "unexpected warnings: {:?}", warnings);
        assert_eq!(theme.overrides_applied, 6);
        assert_eq!(theme.bg, Color::Rgb(0x01, 0x02, 0x03));
        assert_eq!(theme.surface, Color::Rgb(0x11, 0x12, 0x13));
        assert_eq!(theme.hud_bg, Color::Rgb(0x21, 0x22, 0x23));
        assert_eq!(theme.fg, Color::Rgb(0xE1, 0xE2, 0xE3));
        assert_eq!(theme.selection_bg, Color::Rgb(0x31, 0x32, 0x33));
        assert_eq!(theme.selection_fg, Color::Rgb(0xF1, 0xF2, 0xF3));
        assert!(theme.has_custom_selection());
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
