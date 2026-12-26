//! Layout + rendering for the dashboard.
//!
//! Geometry: a 35% left control column (Topic Tree 70% H + passive
//! `INSPECT` Dock 30% H) and a 65% full-height Watchlist Canvas, under a
//! one-line Driver-Station HUD with a top-right `[1]`–`[9]` preset bar.
//!
//! Color rules (semantic neutrality):
//! - borders/chrome: dark grey, so data values carry the screen
//! - active pane border: cyan (watchlist) / amber (tree); inactive grey
//! - preset pills: cyan (active slot) / amber (hovered slot); amber brackets when hovering active
//! - numbers: bright cyan; booleans: green TRUE / muted red FALSE;
//!   strings: warm amber; array brackets cyan with neutral values
//! - rates and Δ timers: muted grey — telemetry, never an alarm

pub mod tree;

use crate::app::{App, Mode};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    Frame,
};

mod field;
mod hud;
mod inspector;
mod overlays;
pub(crate) mod sanitize;
pub(crate) mod theme;
mod toasts;
mod tree_view;
mod watchlist;

#[cfg(test)]
pub(crate) use field::{draw_robot_style, robot_style_for};
#[cfg(test)]
pub(crate) use watchlist::array_needs_two_lines;
pub use watchlist::watch_columns;

use field::draw_field_view;
use hud::draw_hud;
use inspector::draw_inspector;
use overlays::{
    draw_confirm_clear_preset, draw_connect, draw_edit, draw_palette, draw_pick_option,
    draw_pick_preset, draw_pick_target, draw_prompt, draw_search, draw_settings_view, draw_status,
    draw_value_view,
};
use toasts::draw_toasts;
use tree_view::draw_tree;
use watchlist::draw_watchlist;

// ---------------------------------------------------------------------------
// root layout
// ---------------------------------------------------------------------------

pub fn draw(f: &mut Frame, app: &mut App) {
    let now = std::time::Instant::now();
    let root = f.area();
    app.layout.overlay_rect = None;
    app.layout.settings_table_row_rects.clear();

    let canvas = app.theme.canvas_style();
    if canvas != ratatui::style::Style::default() {
        f.buffer_mut().set_style(root, canvas);
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // HUD
            Constraint::Min(1),    // main
            Constraint::Length(1), // status bar
        ])
        .split(root);

    draw_hud(f, app, rows[0], now);

    if app.mode != Mode::FieldView {
        let (tree_w, tree_h) = app.clamped_tree_splits();
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(tree_w),
                Constraint::Percentage(100 - tree_w),
            ])
            .split(rows[1]);

        let left = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Percentage(tree_h),
                Constraint::Percentage(100 - tree_h),
            ])
            .split(cols[0]);

        draw_tree(f, app, left[0], now);
        draw_inspector(f, app, left[1], now);
        draw_watchlist(f, app, cols[1], now);
    }
    draw_status(f, app, rows[2]);

    // overlays
    match app.mode {
        Mode::Search => draw_search(f, app),
        Mode::Edit => draw_edit(f, app),
        Mode::Connect => draw_connect(f, app),
        Mode::Palette => draw_palette(f, app),
        Mode::Prompt => draw_prompt(f, app),
        Mode::PickTarget => draw_pick_target(f, app),
        Mode::PickPreset => draw_pick_preset(f, app),
        Mode::PickOption => draw_pick_option(f, app),
        Mode::ConfirmClearPreset => draw_confirm_clear_preset(f, app),
        Mode::ConfirmOpenEditor => overlays::draw_confirm_open_editor(f, app),
        Mode::SettingsView => draw_settings_view(f, app),
        Mode::SettingsTable => overlays::draw_settings_table(f, app),
        Mode::ValueView => draw_value_view(f, app),
        Mode::FieldView => draw_field_view(f, app),
        Mode::ThemePicker => overlays::draw_theme_picker(f, app),
        Mode::Normal => {}
    }
    draw_toasts(f, app);
}

pub(super) fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}
