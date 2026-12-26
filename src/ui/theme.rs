//! Color palette and styled `Span` helpers.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use std::borrow::Cow;

pub(super) const MUTED: Color = Color::Rgb(0x7C, 0x6F, 0x64); // rates, deltas, chrome text
pub(super) const BORDER_GREY: Color = Color::Rgb(0x3C, 0x38, 0x36); // inactive borders
pub(super) const MARK_GREY: Color = Color::Rgb(0x2E, 0x2B, 0x28); // field tape/game-line marks
/// Field-card palette: the perimeter must be visible on a near-black
/// background; obstacles are tinted by alliance half; the robot picks its
/// color from `FMSInfo/IsRedAlliance` (neutral cyan when absent).
pub(super) const FIELD_PERIMETER: Color = Color::Rgb(0xB0, 0xA8, 0x9C);
pub(super) const FIELD_BLUE: Color = Color::Rgb(0x45, 0x6C, 0x9E);
pub(super) const FIELD_RED: Color = Color::Rgb(0x9E, 0x56, 0x45);
pub(super) const ROBOT_BLUE: Color = Color::Rgb(0x5D, 0xA9, 0xFF);
pub(super) const ROBOT_RED: Color = Color::Rgb(0xFF, 0x5A, 0x4D);
/// Per-member colors for OVERLAY composites (marker + trail pair). With
/// multiple robots on one field, per-topic identity beats alliance color.
pub(super) const OVERLAY_MEMBERS: [(Color, Color); 4] = [
    (Color::Rgb(0x5D, 0xA9, 0xFF), Color::Rgb(0x2C, 0x4E, 0x54)), // cyan
    (Color::Rgb(0xFA, 0xBD, 0x2F), Color::Rgb(0x54, 0x45, 0x1E)), // amber
    (Color::Rgb(0x7C, 0xC4, 0x7C), Color::Rgb(0x2E, 0x4E, 0x2E)), // green
    (Color::Rgb(0xC0, 0x6C, 0xEA), Color::Rgb(0x4A, 0x2E, 0x54)), // magenta
];
pub(super) const AMBER: Color = Color::Rgb(0xFA, 0xBD, 0x2F); // tree focus / strings
pub(super) const CYAN: Color = Color::Cyan; // numbers / watchlist focus / array brackets

pub(super) fn bold<'a>(s: impl Into<Cow<'a, str>>) -> Span<'a> {
    Span::styled(s.into(), Style::default().add_modifier(Modifier::BOLD))
}

pub(super) fn dim<'a>(s: impl Into<Cow<'a, str>>) -> Span<'a> {
    Span::styled(s.into(), Style::default().fg(MUTED))
}

pub(super) fn muted<'a>(s: impl Into<Cow<'a, str>>) -> Span<'a> {
    dim(s)
}

pub(super) fn rev<'a>(s: impl Into<Cow<'a, str>>) -> Span<'a> {
    Span::styled(s.into(), Style::default().add_modifier(Modifier::REVERSED))
}

pub(super) fn plain<'a>(s: impl Into<Cow<'a, str>>) -> Span<'a> {
    Span::raw(s.into())
}

pub(super) fn ok<'a>(s: impl Into<Cow<'a, str>>) -> Span<'a> {
    Span::styled(s.into(), Style::default().fg(Color::Green))
}

pub(super) fn err<'a>(s: impl Into<Cow<'a, str>>) -> Span<'a> {
    Span::styled(s.into(), Style::default().fg(Color::Red))
}
