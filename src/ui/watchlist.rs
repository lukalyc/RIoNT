//! Watchlist card matrix layout and scalar/array card rendering.

use super::field::{field_members_ui, render_field_card};
use super::hud::fmt_delta;
use super::sanitize::{sanitize_inline, sanitize_inline_cow};
use super::theme::{bold, dim, muted, plain, Theme};
use crate::app::{App, Focus};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

use std::fmt::Write;

const MAX_ARRAY_ELEMS: usize = 64;

/// Shorten a topic path to its last two segments, e.g.
/// `SmartDashboard/Arm/Angle` -> `Arm/Angle`, ellipsized on the left to fit.
/// For 2027 robust value/tune leaves (`/value`, `/tune`, `/selected/value`,
/// `/selected/tune`), keep three segments so sibling tunables and choosers
/// stay distinguishable (e.g. `Flywheel/kP/value`, `Auto/selected/value`).
pub(super) fn short_name(path: &str, width: usize) -> String {
    let path = path
        .strip_prefix('/')
        .filter(|s| !s.is_empty())
        .unwrap_or(path);
    let keep = if path.ends_with("/selected/value")
        || path.ends_with("/selected/tune")
        || path.ends_with("/value")
        || path.ends_with("/tune")
    {
        3
    } else {
        2
    };
    let mut start = 0usize;
    if path != "/" {
        let mut prefix = path;
        for _ in 0..keep {
            if prefix.is_empty() {
                break;
            }
            match prefix.rsplit_once('/') {
                Some((rest, seg)) => {
                    start = prefix.len() - seg.len();
                    prefix = rest;
                }
                None => {
                    start = 0;
                    break;
                }
            }
        }
    }
    let tail = &path[start..];
    let clean = sanitize_inline(tail);
    let n = clean.chars().count();
    if n > width && width > 1 {
        format!("…{}", clean.chars().skip(n - width + 1).collect::<String>())
    } else {
        clean.into_owned()
    }
}

fn array_len(v: &riont_store::store::NtValue) -> usize {
    use riont_store::store::NtValue as V;
    match v {
        V::BooleanArray(a) => a.len(),
        V::DoubleArray(a) => a.len(),
        V::IntArray(a) => a.len(),
        V::StringArray(a) => a.len(),
        _ => 0,
    }
}

fn format_array_elem(v: &riont_store::store::NtValue, idx: usize, out: &mut String) {
    use riont_store::store::NtValue as V;
    out.clear();
    match v {
        V::BooleanArray(a) => out.push_str(if a[idx] { "true" } else { "false" }),
        V::DoubleArray(a) => {
            let _ = write!(out, "{:.3}", a[idx]);
        }
        V::IntArray(a) => {
            let _ = write!(out, "{}", a[idx]);
        }
        V::StringArray(a) => out.push_str(&sanitize_inline(&a[idx])),
        _ => {}
    }
}

/// O(1) bounded check for whether an array card needs a second sub-row at
/// `width` (matching `value_lines` without allocating all elements).
pub(crate) fn array_needs_two_lines(v: &riont_store::store::NtValue, width: usize) -> bool {
    let w = width.saturating_sub(2).max(2);
    let total = array_len(v);
    let mut line1_chars = 1usize; // "["
    let mut buf = String::new();
    for i in 0..total {
        if i >= MAX_ARRAY_ELEMS {
            return line1_chars + 3 >= w;
        }
        format_array_elem(v, i, &mut buf);
        let sep = if i == 0 { 0 } else { 2 };
        let piece_chars = sep + buf.chars().count();
        if line1_chars + piece_chars < w {
            line1_chars += piece_chars;
        } else {
            return true;
        }
    }
    false
}

/// Type-aware value spans for a card's primary row. Strings get strict
/// single-line ellipsis truncation; arrays wrap onto a second sub-row.
fn value_lines(v: &riont_store::store::NtValue, width: usize, th: &Theme) -> Vec<Line<'static>> {
    use riont_store::store::NtValue as V;
    let w = width.saturating_sub(2).max(2);
    match v {
        V::Boolean(b) => {
            let s = if *b { "[ TRUE ]" } else { "[ FALSE ]" };
            let style = if *b {
                Style::default().fg(th.ok).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(th.bool_false)
            };
            vec![Line::from(Span::styled(s, style))]
        }
        V::Double(_) | V::Int(_) => vec![Line::from(Span::styled(
            ellipsize(&v.format(), w),
            Style::default().fg(th.cyan).add_modifier(Modifier::BOLD),
        ))],
        V::Str(_) => {
            let clean = sanitize_inline_cow(v.format_bounded(w));
            let s = format!("\"{clean}\"");
            vec![Line::from(Span::styled(
                ellipsize(&s, w),
                Style::default().fg(th.amber),
            ))]
        }
        V::Json(_) => {
            let clean = sanitize_inline_cow(v.format_bounded(w.saturating_add(1)));
            vec![Line::from(Span::styled(
                ellipsize(&clean, w),
                Style::default().fg(th.amber),
            ))]
        }
        // Decoded structs (Pose2d, Pose3d, Pose2dArray, ChassisSpeeds,
        // Twist2d, SwerveModuleStates): string-like single-line card, warm
        // amber like strings — each variant's `format()` carries its NAMED
        // fields (vx / dx / per-module angle+speed / z / pose count), not
        // `<N bytes>`.
        V::Pose2d { .. }
        | V::Pose3d { .. }
        | V::Pose2dArray(_)
        | V::ChassisSpeeds { .. }
        | V::Twist2d { .. }
        | V::SwerveModuleStates(_) => vec![Line::from(Span::styled(
            ellipsize(&sanitize_inline(&v.format()), w),
            Style::default().fg(th.amber),
        ))],
        arr @ (V::BooleanArray(_) | V::DoubleArray(_) | V::IntArray(_) | V::StringArray(_)) => {
            // Cyan bracket grouping, neutral values; wrap dense arrays across
            // two fixed sub-rows with an ellipsis cap.
            let total = array_len(arr);
            let mut line1 = String::from("[");
            let mut line1_chars = 1usize;
            let mut line2 = String::new();
            let mut line2_chars = 0usize;
            let mut has_rest = false;
            let line2_budget = w.saturating_sub(1);
            let mut elem_buf = String::new();
            let mut capped = false;
            for i in 0..total {
                if i >= MAX_ARRAY_ELEMS {
                    capped = true;
                    break;
                }
                format_array_elem(arr, i, &mut elem_buf);
                let elem_chars = elem_buf.chars().count();
                if !has_rest {
                    let sep = if i == 0 { 0 } else { 2 };
                    if line1_chars + sep + elem_chars < w {
                        if i > 0 {
                            line1.push_str(", ");
                        }
                        line1.push_str(&elem_buf);
                        line1_chars += sep + elem_chars;
                        continue;
                    }
                    has_rest = true;
                }
                if line2_chars <= line2_budget {
                    if !line2.is_empty() {
                        line2.push_str(", ");
                        line2_chars += 2;
                    }
                    line2.push_str(&elem_buf);
                    line2_chars += elem_chars;
                }
            }
            if capped {
                if !has_rest {
                    if line1_chars + 3 < w {
                        line1.push_str(", …");
                    } else {
                        has_rest = true;
                        line2.push('…');
                        line2_chars = 1;
                    }
                } else if line2_chars <= line2_budget {
                    if !line2.is_empty() {
                        line2.push_str(", ");
                        line2_chars += 2;
                    }
                    line2.push('…');
                    line2_chars += 1;
                }
            }
            if !has_rest {
                line1.push(']');
                vec![Line::from(array_line(&line1, th))]
            } else {
                // Second sub-row: remaining elements, ellipsized.
                if line2_chars > line2_budget {
                    line2 = ellipsize(&line2, line2_budget);
                }
                line1.push(',');
                vec![
                    Line::from(array_line(&line1, th)),
                    Line::from(array_line(&line2, th)),
                ]
            }
        }
        V::Raw(_) => vec![Line::from(Span::styled(
            ellipsize(&sanitize_inline(&v.format()), w),
            Style::default().fg(th.muted),
        ))],
    }
}

fn array_line(s: &str, th: &Theme) -> Vec<Span<'static>> {
    // "[" and "]" (and commas) cyan; the body neutral.
    let mut spans = Vec::new();
    let mut buf = String::new();
    let mut in_value = false;
    for (_, c) in s.char_indices() {
        match c {
            '[' => {
                if !buf.is_empty() {
                    spans.push(plain(std::mem::take(&mut buf)));
                }
                spans.push(Span::styled("[", Style::default().fg(th.cyan)));
                in_value = false;
            }
            ']' => {
                if !buf.is_empty() {
                    spans.push(plain(std::mem::take(&mut buf)));
                }
                spans.push(Span::styled("]", Style::default().fg(th.cyan)));
                in_value = false;
            }
            ',' => {
                buf.push(',');
                spans.push(plain(std::mem::take(&mut buf)));
                spans.push(plain(" "));
                in_value = false;
            }
            ' ' if !in_value => {}
            _ => {
                buf.push(c);
                in_value = true;
            }
        }
    }
    if !buf.is_empty() {
        spans.push(plain(buf));
    }
    spans
}

pub(super) fn ellipsize(s: &str, width: usize) -> String {
    let n = s.chars().count();
    if n <= width {
        s.to_string()
    } else if width > 1 {
        format!("{}…", s.chars().take(width - 1).collect::<String>())
    } else {
        "…".into()
    }
}

/// Inner canvas rows reserved for a field card (borders + meta add 3).
const FIELD_CARD_ROWS: usize = 14;

/// Total terminal lines a card occupies (borders + value line(s) + meta).
fn card_total_height(app: &App, topic: &str, width: usize) -> u16 {
    if app.is_field_card(topic) {
        // 2 borders + canvas rows + meta row.
        return (FIELD_CARD_ROWS + 3) as u16;
    }
    let vlines = match app.store.topics.get(topic).and_then(|t| t.current.as_ref()) {
        Some(v) => {
            use riont_store::store::NtValue as V;
            match v {
                V::BooleanArray(_) | V::DoubleArray(_) | V::IntArray(_) | V::StringArray(_)
                    if array_needs_two_lines(v, width.saturating_sub(2)) =>
                {
                    2
                }
                _ => 1,
            }
        }
        None => 1,
    };
    (3 + vlines) as u16 // 2 borders + value line(s) + meta row
}

/// One packed watchlist column: a contiguous slice of the pinned cells
/// plus, for folder-pin groups, the header identity (folder name and the
/// LIVE group size — the number of topics the glob currently expands to,
/// which grows as the robot publishes).
pub struct WatchColumn {
    pub start: usize,
    pub count: usize,
    pub group: Option<(String, usize)>,
}

/// Height-first column packing, shared with the app layer for navigation.
/// Folder-pin groups (consecutive cards from the same glob) each get
/// their OWN column topped by a header row — `Left Shooter Head` takes
/// the left column, `Right Shooter Head` the next — and a group bigger
/// than one column continues in the next column with its header repeated.
/// Explicit topic pins (no group) pack together like they always did:
/// fill the column to 100% of the available height before starting the
/// next one. Every group starts a new column. Recomputed on resize — the
/// caller passes the current inner size.
pub fn watch_columns(app: &App, avail_h: u16, avail_w: u16) -> Vec<WatchColumn> {
    app.with_watchlist_grouped(|grouped| pack_watch_columns(app, grouped, avail_h, avail_w))
}

fn pack_watch_columns(
    app: &App,
    grouped: &[(String, Option<String>)],
    avail_h: u16,
    avail_w: u16,
) -> Vec<WatchColumn> {
    let n = grouped.len();
    if n == 0 || avail_h == 0 || avail_w == 0 {
        return Vec::new();
    }
    // Card heights depend on the width they are measured at, and that
    // width depends on how many columns the packing itself produces: the
    // renderer splits the pane evenly among the (up to three) visible
    // columns and lets the last one absorb the remainder, so a non-last
    // column renders at avail_w/ncols - 1. A single pass at a guessed
    // width gets this wrong when a group overflows into MORE columns than
    // the guess assumes: cards are measured WIDER than their real column,
    // heights come out too small, and the painter clips the overflow.
    // Instead, iterate: pack, count the resulting columns, re-pack at the
    // width those columns really render at. The count only grows (narrower
    // measurement -> taller cards -> at least as many columns) and denom
    // caps at 3, so two refinement passes always converge; loose-pin
    // packing is unchanged whenever the first pass is already stable.
    let runs = {
        let mut r = 1usize;
        for w in grouped.windows(2) {
            if w[0].1 != w[1].1 {
                r += 1;
            }
        }
        r
    };
    // Narrowest width any column renders at for `d` visible columns —
    // the exact numbers draw_watchlist's col_width() uses (non-last
    // columns render one cell narrower; the last absorbs the remainder
    // and is never narrower, so measuring here is conservative).
    let measure_w = |d: usize| -> usize {
        if d <= 1 {
            avail_w as usize
        } else {
            ((avail_w as usize) / d).max(10).saturating_sub(1)
        }
    };
    let pack = |w: usize| -> Vec<WatchColumn> {
        let mut cols: Vec<WatchColumn> = Vec::new();
        let mut i = 0;
        while i < n {
            // Run extent: consecutive cells with the same group tag.
            let tag = grouped[i].1.as_deref();
            let mut run_end = i;
            while run_end < n && grouped[run_end].1.as_deref() == tag {
                run_end += 1;
            }
            let run_len = run_end - i;
            let header_rows: u16 = if tag.is_some() { 1 } else { 0 };
            let budget = avail_h.saturating_sub(header_rows).max(1);

            // Chunk the run into columns. A group chunk repeats the header;
            // ungrouped cells fill each column to the brim.
            let mut j = i;
            while j < run_end {
                let mut count = 0usize;
                let mut used = 0u16;
                while j + count < run_end {
                    let h = card_total_height(app, &grouped[j + count].0, w);
                    if used + h > budget && count > 0 {
                        break;
                    }
                    used += h;
                    count += 1;
                }
                if count == 0 {
                    count = 1; // single card taller than the column: keep progress
                }
                cols.push(WatchColumn {
                    start: j,
                    count,
                    group: tag.map(|name| (name.to_string(), run_len)),
                });
                j += count;
            }
            i = run_end;
        }
        cols
    };

    // Seed the guess with the group-run count (a lower bound on columns:
    // every group starts its own), then refine to the real column count.
    let mut denom = runs.clamp(1, 3);
    let mut cols = pack(measure_w(denom));
    for _ in 0..2 {
        let actual = cols.len().clamp(1, 3);
        if actual == denom {
            break;
        }
        denom = actual;
        cols = pack(measure_w(denom));
    }
    cols
}

pub(super) fn draw_watchlist(f: &mut Frame, app: &mut App, area: Rect, now: std::time::Instant) {
    let th = &app.theme;
    let focused = app.focus == Focus::Watchlist;
    let border = if focused {
        Style::default().fg(th.cyan).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(th.border_grey)
    };
    let title_style = if focused {
        Style::default().fg(th.cyan).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(th.muted)
    };
    app.layout.watchlist_area = area;
    app.layout.watchlist_card_rects.clear();

    // A LONE field card gets the entire canvas (the whole point of the
    // watchlist then is the field); it shrinks back to card size as soon
    // as any other topic is pinned.
    let is_lone_field = app.with_watchlist_grouped(|grouped| {
        if grouped.len() == 1 && app.is_field_card(&grouped[0].0) {
            let members = field_members_ui(app, &grouped[0].0);
            render_field_card(f, app, &grouped[0].0, &members, area, focused, true, now);
            true
        } else {
            false
        }
    });
    if is_lone_field {
        app.layout.watchlist_inner = area;
        app.layout.watchlist_card_rects.push((0, area));
        return;
    }

    let (inner, new_scroll, new_vscroll, card_rects) = app.with_watchlist_grouped(|grouped| {
        let block = Block::default()
            .borders(Borders::ALL)
            .style(th.canvas_style())
            .border_style(border)
            .title(Span::styled(
                format!(" WATCHLIST ({}) ", grouped.len()),
                title_style,
            ));
        let inner = block.inner(area);
        f.render_widget(block, area);

        if grouped.is_empty() {
            let lines = vec![
                Line::from(vec![
                    bold("watchlist empty"),
                    dim("  — highlight a topic in the tree and press ", th),
                    plain("Space"),
                    dim(" to pin it", th),
                ]),
                Line::from(dim(
                    "directories pin their whole subtree; presets load with 1-9",
                    th,
                )),
            ];
            f.render_widget(Paragraph::new(lines).style(th.canvas_style()), inner);
            return (
                inner,
                app.watchlist_scroll,
                app.watchlist_vscroll,
                Vec::new(),
            );
        }

        // Height-first packing: fill column 1 top-to-bottom before column 2.
        let cols_layout = pack_watch_columns(app, grouped, inner.height, inner.width);
        let max_vis = 3.min(cols_layout.len()).max(1);

        // Keep the cursor's column visible (renderer-owned column scroll).
        let cur_col = cols_layout
            .iter()
            .position(|c| {
                app.watchlist_cursor >= c.start && app.watchlist_cursor < c.start + c.count
            })
            .unwrap_or(0);
        let mut new_scroll = app.watchlist_scroll;
        if cur_col < new_scroll {
            new_scroll = cur_col;
        } else if cur_col >= new_scroll + max_vis {
            new_scroll = cur_col + 1 - max_vis;
        }
        new_scroll = new_scroll.min(cols_layout.len().saturating_sub(max_vis));

        let visible: Vec<&WatchColumn> = cols_layout[new_scroll..].iter().take(max_vis).collect();
        let ncols = visible.len().max(1);
        let col_w = ((inner.width as usize) / ncols).max(10);

        // Column width as the render loop uses it (last visible column absorbs
        // the remainder) — card heights depend on width, so scroll-into-view
        // must measure with the same numbers the painter will use.
        let col_width = |ci: usize| -> usize {
            if ci == ncols - 1 {
                (inner.width as usize).saturating_sub(ci * col_w)
            } else {
                col_w.saturating_sub(1)
            }
        };
        // Rows a column's header costs before its first card (0 = no header).
        let header_rows = |col: &WatchColumn| -> u16 { u16::from(col.group.is_some()) };

        // Vertical scroll-into-view for the cursor's card (renderer-owned,
        // the vertical counterpart of the column scroll above): the focused
        // column's first rendered card index adjusts so the cursor's card is
        // on screen. Other columns render from their top — their tails clip,
        // and become reachable when the cursor enters them (which resets the
        // offset; see handle_watchlist).
        let cur_vis = visible.iter().position(|col| {
            app.watchlist_cursor >= col.start && app.watchlist_cursor < col.start + col.count
        });
        let mut new_vscroll = app.watchlist_vscroll;
        let v_off = cur_vis
            .map(|ci| {
                let col = visible[ci];
                let (start, count) = (col.start, col.count);
                let hs: Vec<usize> = (start..start + count)
                    .map(|idx| card_total_height(app, &grouped[idx].0, col_width(ci)) as usize)
                    .collect();
                let pane = inner.height.saturating_sub(header_rows(col)) as usize;
                let cur_off = (app.watchlist_cursor - start).min(count.saturating_sub(1));
                let mut v = app.watchlist_vscroll.min(cur_off);
                // Pull the offset back up while the cursor's card stays visible
                // (cursor moved up, or the column shrank — pins dismissed, a
                // value losing lines), then push it down until it fits (cursor
                // moved down into the fold). A card taller than the pane ends
                // top-aligned: the painter renders it clipped to the pane.
                while v > 0 && hs[v - 1..=cur_off].iter().sum::<usize>() <= pane {
                    v -= 1;
                }
                while v < cur_off && hs[v..cur_off].iter().sum::<usize>() + hs[cur_off] > pane {
                    v += 1;
                }
                new_vscroll = v;
                v
            })
            .unwrap_or(0);

        let mut card_rects = Vec::new();
        let max_y = inner.y.saturating_add(inner.height);
        for (ci, col) in visible.iter().enumerate() {
            let (start, count) = (col.start, col.count);
            let x = inner.x + (ci * col_w) as u16;
            let w = col_width(ci) as u16;
            // Group header: one muted row `─ Name (count) ─────`, then cards.
            let mut y = inner.y;
            if let Some((name, total)) = &col.group {
                let width = w as usize;
                let mut line = String::with_capacity(width * 3);
                let _ = write!(line, "─ {} ({}) ", sanitize_inline(name), total);
                let mut chars = line.chars().count();
                if chars > width {
                    if let Some((byte_idx, _)) = line.char_indices().nth(width) {
                        line.truncate(byte_idx);
                    }
                } else {
                    while chars < width {
                        line.push('─');
                        chars += 1;
                    }
                }
                f.render_widget(
                    Paragraph::new(Line::from(muted(line, th))).style(th.canvas_style()),
                    Rect {
                        x,
                        y,
                        width: w,
                        height: 1,
                    },
                );
                y += 1;
            }
            let off = if Some(ci) == cur_vis { v_off } else { 0 };
            for j in off..count {
                let idx = start + j;
                let Some((topic, _)) = grouped.get(idx) else {
                    break;
                };
                let full = card_total_height(app, topic, w as usize);
                if y.saturating_add(full) > max_y {
                    // Column full: render the card CLIPPED to the remaining
                    // rows (a tall cursor card must never be invisible — the
                    // exact bug this scroll fixed) and stop.
                    let rect = Rect {
                        x,
                        y,
                        width: w,
                        height: max_y.saturating_sub(y).max(1),
                    };
                    render_card(f, app, topic, idx, rect, focused, now);
                    card_rects.push((idx, rect));
                    break;
                }
                let rect = Rect {
                    x,
                    y,
                    width: w,
                    height: full,
                };
                render_card(f, app, topic, idx, rect, focused, now);
                card_rects.push((idx, rect));
                y += full;
            }
        }
        (inner, new_scroll, new_vscroll, card_rects)
    });

    app.layout.watchlist_inner = inner;
    app.watchlist_scroll = new_scroll;
    app.watchlist_vscroll = new_vscroll;
    app.layout.watchlist_card_rects = card_rects;
}

fn render_card(
    f: &mut Frame,
    app: &App,
    topic: &str,
    idx: usize,
    rect: Rect,
    focused: bool,
    now: std::time::Instant,
) {
    let sel = idx == app.watchlist_cursor;
    // Pose field cards render their own block: check first to avoid drawing
    // an outer scalar block underneath.
    if app.is_field_card(topic) {
        let members = field_members_ui(app, topic);
        render_field_card(f, app, topic, &members, rect, focused, sel, now);
        return;
    }

    let th = &app.theme;
    let accent = if focused { th.cyan } else { th.amber };
    let border_style = if sel {
        Style::default().fg(accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(th.border_grey)
    };
    let title_style = if sel {
        Style::default().fg(accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(th.muted)
    };
    let title = short_name(topic, rect.width.saturating_sub(2) as usize);
    let block = Block::default()
        .borders(Borders::ALL)
        .style(th.surface_style())
        .border_style(border_style)
        .title(Span::styled(format!(" {} ", title), title_style));
    let inner = block.inner(rect);
    f.render_widget(block, rect);

    let td = app.store.topics.get(topic);
    let mut lines: Vec<Line> = match td.and_then(|t| t.current.as_ref()) {
        Some(v) => value_lines(v, inner.width as usize, th),
        None => vec![Line::from(dim("-", th))],
    };
    // Meta row: type, rate, Δ — all muted (telemetry neutrality).
    let ty = td.map(|t| t.data_type.as_str()).unwrap_or("?");
    let hz = td
        .and_then(|t| t.hz_at(now))
        .map(|h| format!("{:.1} Hz", h))
        .unwrap_or_else(|| "--".into());
    let age = td
        .and_then(|t| t.age_secs_at(now))
        .map(fmt_delta)
        .unwrap_or_else(|| "--".into());
    lines.push(Line::from(vec![
        muted(ty, th),
        muted("  ", th),
        muted(hz, th),
        muted(format!("  \u{394} {}", age), th),
    ]));

    f.render_widget(Paragraph::new(lines).style(th.surface_style()), inner);
}
