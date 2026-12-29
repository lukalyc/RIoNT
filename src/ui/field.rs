//! Braille field-card canvas, robot glyphs, swerve vectors, and enlarged view.

use super::centered_rect;
use super::hud::fmt_delta;
use super::sanitize::sanitize_inline;
use super::theme::{bold, dim, muted, plain, Theme};
use super::watchlist::short_name;
use crate::app::App;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::canvas::{Canvas, Line as CanvasLine};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Widget};
use ratatui::Frame;

#[derive(Clone, Copy, PartialEq, Eq)]
struct FieldBgKey {
    field_map_gen: u64,
    red: bool,
    w: u16,
    h: u16,
    theme_gen: u64,
}

struct FieldBgCache {
    entries: Vec<(FieldBgKey, ratatui::buffer::Buffer)>,
    scratch: ratatui::buffer::Buffer,
}

impl FieldBgCache {
    fn new() -> Self {
        Self {
            entries: Vec::with_capacity(4),
            scratch: ratatui::buffer::Buffer::empty(Rect::default()),
        }
    }
}

thread_local! {
    static FIELD_BG_CACHE: std::cell::RefCell<FieldBgCache> =
        std::cell::RefCell::new(FieldBgCache::new());
}

struct TrailShape<'a> {
    trail: &'a std::collections::VecDeque<(f64, f64, u64)>,
    length: f64,
    width: f64,
    red: bool,
    center_origin: bool,
    color: Color,
}

impl ratatui::widgets::canvas::Shape for TrailShape<'_> {
    fn draw(&self, painter: &mut ratatui::widgets::canvas::Painter) {
        for &(x, y, _) in self.trail {
            let (bx, by, _) = if self.center_origin {
                crate::field::wpilib2027_to_blue(x, y, 0.0, self.length, self.width)
            } else {
                (x, y, 0.0)
            };
            let px = if self.red { self.length - bx } else { bx };
            if let Some((gx, gy)) = painter.get_point(px, by) {
                painter.paint(gx, gy, self.color);
            }
        }
    }
}

struct PosePointsShape<'a> {
    poses: &'a [(f64, f64, f64)],
    length: f64,
    width: f64,
    red: bool,
    center_origin: bool,
    color: Color,
}

impl ratatui::widgets::canvas::Shape for PosePointsShape<'_> {
    fn draw(&self, painter: &mut ratatui::widgets::canvas::Painter) {
        for &(x, y, _) in self.poses {
            let (bx, by, _) = if self.center_origin {
                crate::field::wpilib2027_to_blue(x, y, 0.0, self.length, self.width)
            } else {
                (x, y, 0.0)
            };
            let px = if self.red { self.length - bx } else { bx };
            if let Some((gx, gy)) = painter.get_point(px, by) {
                painter.paint(gx, gy, self.color);
            }
        }
    }
}

/// A topic drawn on a field card: identity color, live reading.
pub(super) struct FieldMember {
    topic: String,
    reading: Option<riont_store::pose::PoseReading>,
    is_pose_array: bool,
    is_field2d: bool,
    color: Color,
    trail: Color,
}

/// Resolve the member list for the field card at `head`: itself alone, or
/// every overlay-group member (in watchlist order) when merged.
pub(super) fn field_members_ui(app: &App, head: &str) -> Vec<FieldMember> {
    let th = &app.theme;
    let topics = app.field_members(head);
    let multi = topics.len() > 1;
    topics
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let (color, trail) = if multi {
                th.overlay_members[i % th.overlay_members.len()]
            } else {
                let c = match app.fms_red {
                    Some(true) => th.robot_red,
                    Some(false) => th.robot_blue,
                    None => th.cyan,
                };
                (c, th.muted)
            };
            let is_pose_array = matches!(
                app.store.topics.get(t).and_then(|td| td.current.as_ref()),
                Some(riont_store::store::NtValue::Pose2dArray(_))
            );
            let is_field2d = app.store.field2d_pose(t).is_some();
            FieldMember {
                topic: t.clone(),
                reading: app.field_reading(t),
                is_pose_array,
                is_field2d,
                color,
                trail,
            }
        })
        .collect()
}

fn leaf_name(topic: &str) -> &str {
    topic.rsplit('/').next().unwrap_or(topic)
}

fn is_limelight_topic(topic: &str) -> bool {
    matches!(
        leaf_name(topic),
        "botpose"
            | "botpose_wpiblue"
            | "botpose_wpired"
            | "botpose_orb_wpiblue"
            | "botpose_orb_wpired"
    )
}

#[allow(clippy::too_many_arguments)] // private render helper passing frame, app, card layout, state, and shared timestamp
pub(super) fn render_field_card(
    f: &mut Frame,
    app: &App,
    head: &str,
    members: &[FieldMember],
    rect: Rect,
    focused: bool,
    sel: bool,
    now: std::time::Instant,
) {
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
    let multi = members.len() > 1;
    let mut title = short_name(head, rect.width.saturating_sub(2) as usize);
    if multi {
        title = format!("{} +{}", title, members.len() - 1);
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .style(th.surface_style())
        .border_style(border_style)
        .title(Span::styled(format!(" {} ", title), title_style));
    let inner = block.inner(rect);
    f.render_widget(block, rect);

    // Bottom row: composite cards show a COLOR LEGEND (colored dot + leaf
    // name per member); single cards keep the muted type/rate/delta meta.
    let (canvas_area, meta_area) = {
        let meta_h = 1u16.min(inner.height);
        let canvas_h = inner.height.saturating_sub(meta_h);
        (
            Rect {
                height: canvas_h,
                ..inner
            },
            Rect {
                y: inner.y + canvas_h,
                height: meta_h,
                ..inner
            },
        )
    };
    paint_field_canvas(f, canvas_area, app, members);

    let meta = if multi {
        let max_w = meta_area.width as usize;
        let mut used = 0usize;
        let mut spans: Vec<Span> = Vec::new();
        if max_w > 0 {
            spans.push(plain(" "));
            used = 1;
        }
        for (i, m) in members.iter().enumerate() {
            let sep = if i > 0 { " " } else { "" };
            let dot = "\u{25cf} ";
            let name = sanitize_inline(leaf_name(&m.topic));
            let piece_w = sep.chars().count() + dot.chars().count() + name.chars().count();
            if used + piece_w <= max_w {
                if !sep.is_empty() {
                    spans.push(muted(sep, th));
                }
                spans.push(Span::styled(dot, Style::default().fg(m.color)));
                spans.push(plain(name.into_owned()));
                used += piece_w;
            } else {
                let rem = max_w.saturating_sub(used);
                let min_need = sep.chars().count() + dot.chars().count() + 1;
                if rem >= min_need {
                    if !sep.is_empty() {
                        spans.push(muted(sep, th));
                    }
                    spans.push(Span::styled(dot, Style::default().fg(m.color)));
                    let name_budget = rem - sep.chars().count() - dot.chars().count();
                    spans.push(plain(super::watchlist::ellipsize(&name, name_budget)));
                } else if rem >= 1 {
                    spans.push(dim("…", th));
                }
                break;
            }
        }
        Line::from(spans)
    } else {
        let topic = members.first().map(|m| m.topic.as_str()).unwrap_or(head);
        let td = app.store.topics.get(topic);
        let ty = td.map(|t| t.data_type.as_str()).unwrap_or("?");
        let hz = td
            .and_then(|t| t.hz_at(now))
            .map(|h| format!("{:.1} Hz", h))
            .unwrap_or_else(|| "--".into());
        let age = td
            .and_then(|t| t.age_secs_at(now))
            .map(fmt_delta)
            .unwrap_or_else(|| "--".into());
        Line::from(vec![
            muted(ty, th),
            muted("  ", th),
            muted(hz, th),
            muted(format!("  \u{394} {}", age), th),
        ])
    };
    f.render_widget(Paragraph::new(meta).style(th.surface_style()), meta_area);
}

/// The bare field drawing (marks, walls, per-member trails and robots)
/// into `area` - shared by the watchlist card and the enlarged view.
fn paint_field_canvas(f: &mut Frame, area: Rect, app: &App, members: &[FieldMember]) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let length = app.field_map.length_m;
    let width = app.field_map.width_m;
    let is_2027 = app.effective_generation() == riont_store::store::WpilibGeneration::Wpilib2027;
    let red = app.config.field.alliance == "red";
    let fx = |x: f64| if red { length - x } else { x };
    let member_center_origin = |m: &FieldMember| -> bool {
        if !is_2027 {
            return false;
        }
        match &m.reading {
            Some(r) => !matches!(r.source, riont_store::pose::PoseSource::Limelight),
            None => !is_limelight_topic(&m.topic),
        }
    };

    // Precomputed padded union bbox of walls + marks so Canvas never drops a
    // segment whose endpoint overshoots the nominal field.
    let (ux0, uy0, ux1, uy1) = app.field_map.union_bounds;
    let (ucx, ucy) = ((ux0 + ux1) / 2.0, (uy0 + uy1) / 2.0);
    let ((mut bx0, mut bx1), (mut by0, mut by1)) = crate::field::fit_bounds(
        area.width as usize,
        area.height as usize,
        ux1 - ux0,
        uy1 - uy0,
    );
    let sx = ucx - (bx0 + bx1) / 2.0;
    let sy = ucy - (by0 + by1) / 2.0;
    bx0 += sx;
    bx1 += sx;
    by0 += sy;
    by1 += sy;
    // Exactly-one-topic rule (documented in CHANGELOG): a single decoded
    // struct:SwerveModuleStates topic feeds ALL field cards; zero or
    // multiple candidates draw no vectors rather than an ambiguous one.
    let swerve = app.store.single_swerve_states();
    let th = &app.theme;
    let key = FieldBgKey {
        field_map_gen: app.field_map_gen,
        red,
        w: area.width,
        h: area.height,
        theme_gen: app.theme_gen,
    };
    let local_area = Rect::new(0, 0, area.width, area.height);
    let dst = f.buffer_mut();

    FIELD_BG_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let pos = if let Some(p) = cache.entries.iter().position(|(k, _)| *k == key) {
            let last = cache.entries.len() - 1;
            if p != last {
                let entry = cache.entries.remove(p);
                cache.entries.push(entry);
            }
            last
        } else {
            let mut bg_buf = ratatui::buffer::Buffer::empty(local_area);
            let bg_canvas = Canvas::default()
                .background_color(th.surface)
                .x_bounds([bx0, bx1])
                .y_bounds([by0, by1])
                .marker(Marker::Braille)
                .paint(|ctx| {
                    // Game-line marks sit behind the walls, dimmer still.
                    for mark in &app.field_map.marks {
                        for seg in mark.windows(2) {
                            ctx.draw(&CanvasLine {
                                x1: fx(seg[0].0),
                                y1: seg[0].1,
                                x2: fx(seg[1].0),
                                y2: seg[1].1,
                                color: th.mark_grey,
                            });
                        }
                    }
                    // Walls: perimeter bright, obstacles tinted by alliance half.
                    for (wall, kind) in app.field_map.walls.iter().zip(&app.field_map.wall_kinds) {
                        let color = match kind {
                            crate::field::WallKind::Perimeter => th.field_perimeter,
                            crate::field::WallKind::BlueHalf => th.field_blue,
                            crate::field::WallKind::RedHalf => th.field_red,
                        };
                        for seg in wall.windows(2) {
                            ctx.draw(&CanvasLine {
                                x1: fx(seg[0].0),
                                y1: seg[0].1,
                                x2: fx(seg[1].0),
                                y2: seg[1].1,
                                color,
                            });
                        }
                    }
                });
            bg_canvas.render(local_area, &mut bg_buf);
            if cache.entries.len() >= 4 {
                cache.entries.remove(0);
            }
            cache.entries.push((key, bg_buf));
            cache.entries.len() - 1
        };

        {
            let bg_buf = &cache.entries[pos].1;
            for dy in 0..area.height {
                for dx in 0..area.width {
                    dst[(area.x + dx, area.y + dy)] = bg_buf[(dx, dy)].clone();
                }
            }
        }

        let scratch = &mut cache.scratch;
        if scratch.area != local_area {
            scratch.resize(local_area);
        }
        scratch.reset();
        let dyn_canvas = Canvas::default()
            .background_color(th.surface)
            .x_bounds([bx0, bx1])
            .y_bounds([by0, by1])
            .marker(Marker::Braille)
            .paint(|ctx| {
                // Braille dots per meter (a cell is 2 dots wide, 4 tall); the
                // robot glyph's detail level keys off this.
                let dpm = {
                    let span_x = (bx1 - bx0).max(1e-6);
                    let span_y = (by1 - by0).max(1e-6);
                    (2.0 * area.width.max(1) as f64 / span_x)
                        .min(4.0 * area.height.max(1) as f64 / span_y)
                };
                for m in members {
                    if !app.show_pose_trail {
                        break;
                    }
                    let single_pose_array = match app
                        .store
                        .topics
                        .get(&m.topic)
                        .and_then(|td| td.current.as_ref())
                    {
                        Some(riont_store::store::NtValue::Pose2dArray(poses)) => poses.len() == 1,
                        _ => false,
                    };
                    if m.is_pose_array && !single_pose_array {
                        continue;
                    }
                    if let Some(trail) = app.store.pose_trail(&m.topic) {
                        if !trail.is_empty() {
                            ctx.draw(&TrailShape {
                                trail,
                                length,
                                width,
                                red,
                                center_origin: member_center_origin(m),
                                color: m.trail,
                            });
                        }
                    }
                }
                for m in members {
                    let center_origin = member_center_origin(m);
                    if m.is_pose_array {
                        if let Some(riont_store::store::NtValue::Pose2dArray(poses)) = app
                            .store
                            .topics
                            .get(&m.topic)
                            .and_then(|td| td.current.as_ref())
                        {
                            if poses.len() > 8 {
                                ctx.draw(&PosePointsShape {
                                    poses,
                                    length,
                                    width,
                                    red,
                                    center_origin,
                                    color: m.color,
                                });
                            } else {
                                for &(px, py, pr) in poses {
                                    let (bx, by, brad) = if center_origin {
                                        crate::field::wpilib2027_to_blue(px, py, pr, length, width)
                                    } else {
                                        (px, py, pr)
                                    };
                                    let rad = if red {
                                        std::f64::consts::PI - brad
                                    } else {
                                        brad
                                    };
                                    draw_robot(
                                        ctx,
                                        (fx(bx), by),
                                        rad,
                                        m.color,
                                        app.config.field.robot_length_m,
                                        app.config.field.robot_width_m,
                                        dpm,
                                    );
                                    // Draw swerve vectors on a 1-element Pose2d[] when it
                                    // lives under a Field2d topic (2027 Field2d/Robot).
                                    if poses.len() == 1 && m.is_field2d {
                                        if let Some(states) = swerve {
                                            draw_swerve_vectors(
                                                ctx,
                                                (fx(bx), by),
                                                rad,
                                                states,
                                                m.color,
                                                &GlyphFrame {
                                                    len: app.config.field.robot_length_m,
                                                    wid: app.config.field.robot_width_m,
                                                    dpm,
                                                    mirror: red,
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                        }
                        continue;
                    }
                    if let Some(r) = &m.reading {
                        let (bx, by, brad) = if center_origin {
                            crate::field::wpilib2027_to_blue(r.x, r.y, r.radians, length, width)
                        } else {
                            (r.x, r.y, r.radians)
                        };
                        // Mirror the heading with the position. In WPILib field
                        // coordinates the heading unit vector is (cos θ, sin θ)
                        // (0° = East/+x, 90° = North/+y CCW, 180° = West/-x), so
                        // mirroring x → length − x negates cos θ while preserving
                        // sin θ: the mirrored heading is π − θ, and red view at
                        // stored heading θ renders identically to blue view at
                        // π − θ (with the position mirrored).
                        let rad = if red {
                            std::f64::consts::PI - brad
                        } else {
                            brad
                        };
                        draw_robot(
                            ctx,
                            (fx(bx), by),
                            rad,
                            m.color,
                            app.config.field.robot_length_m,
                            app.config.field.robot_width_m,
                            dpm,
                        );
                        // Swerve module vectors ride on every single-pose field
                        // card when exactly one decoded SwerveModuleStates topic
                        // exists (see `Store::single_swerve_states`). They are
                        // drawn in the SAME mirrored frame as the robot glyph.
                        if !matches!(r.source, riont_store::pose::PoseSource::Pose2dArray) {
                            if let Some(states) = swerve {
                                draw_swerve_vectors(
                                    ctx,
                                    (fx(bx), by),
                                    rad,
                                    states,
                                    m.color,
                                    &GlyphFrame {
                                        len: app.config.field.robot_length_m,
                                        wid: app.config.field.robot_width_m,
                                        dpm,
                                        mirror: red,
                                    },
                                );
                            }
                        }
                    }
                }
            });
        dyn_canvas.render(local_area, scratch);

        for dy in 0..area.height {
            for dx in 0..area.width {
                let src = &scratch[(dx, dy)];
                let sym = src.symbol();
                if sym != " " && sym != "\u{2800}" && !sym.is_empty() {
                    dst[(area.x + dx, area.y + dy)] = src.clone();
                }
            }
        }
    });
}

/// Draw one robot on the braille canvas: a rectangle footprint (size from
/// config, rotated to the heading) with a center orientation arrow,
/// glyph style chosen from the canvas resolution (see `robot_style_for`).
fn draw_robot(
    ctx: &mut ratatui::widgets::canvas::Context,
    c: (f64, f64),
    rad: f64,
    color: Color,
    len: f64,
    wid: f64,
    dpm: f64,
) {
    draw_robot_style(ctx, c, rad, color, len, wid, robot_style_for(len * dpm));
}

/// The glyph ladder, chosen by how many braille dots the configured
/// footprint spans on the canvas (dots = robot_length_m × dots-per-meter):
/// full rect+arrow while it reads, rect+tick one step down, and the
/// chevron below 3.5 dots — where an outlined rectangle would collapse
/// to an uninterpretable blob (operator's pick, see the style catalog in
/// tests_tui).
pub(crate) fn robot_style_for(dots: f64) -> &'static str {
    if dots >= 8.0 {
        "A"
    } else if dots >= 3.5 {
        "B"
    } else {
        "E"
    }
}

/// Draw one robot glyph in the named style: A rect+arrow, B rect+tick,
/// E chevron (the styles that survived the design review). Styles are
/// normally chosen by [`robot_style_for`]; the explicit form exists for
/// the visual-catalog test.
pub(crate) fn draw_robot_style(
    ctx: &mut ratatui::widgets::canvas::Context,
    c: (f64, f64),
    rad: f64,
    color: Color,
    len: f64,
    wid: f64,
    style: &str,
) {
    let (hdx, hdy) = (rad.cos(), rad.sin()); // WPILib heading: 0° = +x (East), 90° = +y (North)
    let (pdx, pdy) = (-hdy, hdx); // left-perpendicular (+90° CCW) across the robot
                                  // Point at (forward fl, across fw) meters from the center.
    let at = |fl: f64, fw: f64| (c.0 + hdx * fl + pdx * fw, c.1 + hdy * fl + pdy * fw);
    let seg = |ctx: &mut ratatui::widgets::canvas::Context, a: (f64, f64), b: (f64, f64)| {
        ctx.draw(&CanvasLine {
            x1: a.0,
            y1: a.1,
            x2: b.0,
            y2: b.1,
            color,
        });
    };

    // Corner-ordered footprint (fl: ±len/2, fw: ±wid/2).
    let rect = [
        at(len / 2.0, -wid / 2.0),
        at(len / 2.0, wid / 2.0),
        at(-len / 2.0, wid / 2.0),
        at(-len / 2.0, -wid / 2.0),
    ];

    match style {
        // A: rectangle outline + center arrow, all WITHIN the footprint:
        // the arrow runs from the center to the front-edge midpoint, with
        // a small arrowhead folding back from the tip (operator request:
        // the arrow must not poke outside the robot frame).
        "A" => {
            for w in rect.windows(2) {
                seg(ctx, w[0], w[1]);
            }
            seg(ctx, rect[3], rect[0]);
            let tip = at(len / 2.0, 0.0);
            seg(ctx, c, tip);
            let w1 = at(len / 2.0 - 0.15 * len, 0.25 * wid);
            let w2 = at(len / 2.0 - 0.15 * len, -0.25 * wid);
            seg(ctx, w1, tip);
            seg(ctx, w2, tip);
        }
        // B: rectangle outline + forward tick from center to the front
        // edge midpoint (no room for an arrowhead).
        "B" => {
            for w in rect.windows(2) {
                seg(ctx, w[0], w[1]);
            }
            seg(ctx, rect[3], rect[0]);
            seg(ctx, c, at(len / 2.0, 0.0));
        }
        // C/D (cross, dot+ray) lost the design review and are gone.
        // E: chevron — arrowhead wings only, sized to the robot width.
        "E" => {
            let tip = at(len / 2.0, 0.0);
            seg(ctx, at(-len / 2.0, 0.4 * wid), tip);
            seg(ctx, at(-len / 2.0, -0.4 * wid), tip);
        }
        // Unknown style: fall back to the rect+tick glyph (never silent).
        _ => {
            for w in rect.windows(2) {
                seg(ctx, w[0], w[1]);
            }
            seg(ctx, rect[3], rect[0]);
            seg(ctx, c, at(len / 2.0, 0.0));
        }
    }
}

/// Swerve vector tuning: drawn length = |speed| × SCALE meters, clamped
/// to MAX; below FLOOR m/s the vector is too short to read and is
/// skipped. 0.15 m per m/s keeps full-speed drives within the footprint
/// scale on a normal card.
const SWERVE_VEC_SCALE: f64 = 0.15;
const SWERVE_VEC_MAX: f64 = 0.5;
const SWERVE_VEC_FLOOR_MPS: f64 = 0.02;

/// Footprint + canvas context for one field-card robot render, shared by
/// the glyph and its module vectors (everything is drawn in the same
/// mirrored frame).
struct GlyphFrame {
    len: f64,
    wid: f64,
    dpm: f64,
    mirror: bool,
}

/// Draw one robot's swerve module vectors: a line from each footprint
/// corner along the module's steer direction, length proportional to
/// speed (see the SWERVE_VEC_* tuning consts). Everything is drawn in
/// the same MIRRORED frame the robot glyph uses (`rad` is already the
/// mirrored heading, `c` the mirrored position). Skipped entirely when
/// the footprint renders as the compact chevron (see `robot_style_for`:
/// too small to read).
fn draw_swerve_vectors(
    ctx: &mut ratatui::widgets::canvas::Context,
    c: (f64, f64),
    rad: f64,
    states: &[riont_store::pose::SwerveModuleState],
    color: Color,
    frame: &GlyphFrame,
) {
    if robot_style_for(frame.len * frame.dpm) == "E" {
        return;
    }
    for (a, b) in swerve_vector_segments(c, rad, states, frame.len, frame.wid, frame.mirror)
        .into_iter()
        .flatten()
    {
        ctx.draw(&CanvasLine {
            x1: a.0,
            y1: a.1,
            x2: b.0,
            y2: b.1,
            color,
        });
    }
}

/// Footprint-corner module-vector segments in the (possibly mirrored)
/// render frame: one ((x1, y1), (x2, y2)) per drawable module. Module
/// states come in WPILib order (FL, FR, RL, RR); module angles are
/// ROBOT-RELATIVE, so the world direction is heading ± angle — and that
/// sign FLIPS under the x-mirror (mirroring reverses relative angles,
/// θ + a → π − θ − a), as does the left/right corner axis. Negative wheel
/// speeds reverse the drawn vector by 180°. Extra modules (up to the
/// 8-module decode cap) have no corner and are not drawn. Pure geometry,
/// unit-tested against the mirror identity.
type VectorSegs = [Option<((f64, f64), (f64, f64))>; 4];

fn swerve_vector_segments(
    c: (f64, f64),
    rad: f64,
    states: &[riont_store::pose::SwerveModuleState],
    len: f64,
    wid: f64,
    mirror: bool,
) -> VectorSegs {
    let (hdx, hdy) = (rad.cos(), rad.sin()); // (already mirrored) heading unit vector
                                             // Perpendicular across the robot; under the x-mirror the left/right
                                             // sides swap, so the axis flips sign.
    let (pdx, pdy) = if mirror { (hdy, -hdx) } else { (-hdy, hdx) };
    let at = |fl: f64, fw: f64| (c.0 + hdx * fl + pdx * fw, c.1 + hdy * fl + pdy * fw);
    // WPILib module order FL, FR, RL, RR mapped onto the footprint
    // corners (fl: ±len/2 forward, fw: ±wid/2 left+).
    let corners = [
        at(len / 2.0, wid / 2.0),   // front left
        at(len / 2.0, -wid / 2.0),  // front right
        at(-len / 2.0, wid / 2.0),  // rear left
        at(-len / 2.0, -wid / 2.0), // rear right
    ];
    let mut out = [None; 4];
    for (i, (corner, state)) in corners.iter().zip(states).enumerate() {
        if state.speed_mps.abs() >= SWERVE_VEC_FLOOR_MPS {
            let vlen = (state.speed_mps.abs() * SWERVE_VEC_SCALE)
                .clamp(SWERVE_VEC_FLOOR_MPS, SWERVE_VEC_MAX);
            let dir = if mirror {
                rad - state.angle_rad
            } else {
                rad + state.angle_rad
            };
            let sign = state.speed_mps.signum();
            let (ddx, ddy) = (dir.cos(), dir.sin());
            out[i] = Some((
                *corner,
                (corner.0 + ddx * sign * vlen, corner.1 + ddy * sign * vlen),
            ));
        }
    }
    out
}

/// Enlarged field view: a near-fullscreen popup with just the field and
/// the live pose readout. Opened with `f` from a hovered field card;
/// the same key (or Esc) closes it.
/// Enlarged field view: a near-fullscreen popup with the field and a
/// per-member legend (live x/y/theta). Opened with `f` from a hovered
/// field card; the same key (or Esc) closes it.
pub(super) fn draw_field_view(f: &mut Frame, app: &mut App) {
    let Some(head) = app.field_view.clone() else {
        return;
    };
    if !app.is_field_card(&head) {
        return;
    }
    let members = field_members_ui(app, &head);
    let root = f.area();
    let area = centered_rect(
        root,
        (root.width.saturating_mul(96) / 100).max(40),
        (root.height.saturating_mul(94) / 100).max(12),
    );
    app.layout.overlay_rect = Some(area);
    let th = &app.theme;
    f.render_widget(Clear, area);
    f.buffer_mut().set_style(area, th.surface_style());
    let title = if members.len() > 1 {
        format!(" FIELD VIEW - overlay ({} topics) ", members.len())
    } else {
        format!(" FIELD VIEW - {} ", sanitize_inline(&head))
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .style(th.surface_style())
        .border_style(Style::default().fg(th.cyan).add_modifier(Modifier::BOLD))
        .title(Span::styled(
            title,
            Style::default().fg(th.cyan).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    f.render_widget(block, area);

    // Bottom rows: one legend/readout line per member + a pinned close hint.
    let legend_h = (members.len() as u16 + 1).clamp(2, 6).min(inner.height);
    let canvas_h = inner.height.saturating_sub(legend_h);
    let canvas_area = Rect {
        height: canvas_h,
        ..inner
    };
    let value_area = Rect {
        y: inner.y + canvas_h,
        height: legend_h,
        ..inner
    };
    paint_field_canvas(f, canvas_area, app, &members);

    let footer_h = 1u16.min(value_area.height);
    let legend_area = Rect {
        height: value_area.height.saturating_sub(footer_h),
        ..value_area
    };
    let footer_area = Rect {
        y: value_area.y + legend_area.height,
        height: footer_h,
        ..value_area
    };

    if legend_area.height > 0 {
        let max_rows = legend_area.height as usize;
        let (shown, overflow) = if members.len() > max_rows {
            let show = max_rows - 1;
            (show, members.len() - show)
        } else {
            (members.len(), 0)
        };
        let max_w = legend_area.width as usize;
        let length = app.field_map.length_m;
        let is_2027 =
            app.effective_generation() == riont_store::store::WpilibGeneration::Wpilib2027;
        let mut lines: Vec<Line> = Vec::with_capacity(shown + usize::from(overflow > 0));
        for m in members.iter().take(shown) {
            let native_2027 = is_2027
                && match &m.reading {
                    Some(r) => !matches!(r.source, riont_store::pose::PoseSource::Limelight),
                    None => !is_limelight_topic(&m.topic),
                };
            let (readout, readout_is_dim) = if m.is_pose_array {
                match app
                    .store
                    .topics
                    .get(&m.topic)
                    .and_then(|td| td.current.as_ref())
                {
                    Some(riont_store::store::NtValue::Pose2dArray(poses)) if poses.len() == 1 => {
                        let (x, y, rad) = poses[0];
                        let dx = if !native_2027 && app.config.field.alliance == "red" {
                            length - x
                        } else {
                            x
                        };
                        (
                            format!(
                                "x: {:.2} m  y: {:.2} m  theta: {:.1}\u{00b0}",
                                dx,
                                y,
                                rad.to_degrees()
                            ),
                            false,
                        )
                    }
                    Some(riont_store::store::NtValue::Pose2dArray(poses)) => {
                        if poses.is_empty() {
                            ("0 poses".to_string(), true)
                        } else {
                            (format!("{} poses", poses.len()), false)
                        }
                    }
                    _ => ("0 poses".to_string(), true),
                }
            } else {
                match &m.reading {
                    Some(r) => {
                        let dx = if !native_2027 && app.config.field.alliance == "red" {
                            length - r.x
                        } else {
                            r.x
                        };
                        let text = match app
                            .store
                            .topics
                            .get(&m.topic)
                            .and_then(|td| td.current.as_ref())
                        {
                            Some(riont_store::store::NtValue::Pose3d { z, .. }) => format!(
                                "x: {:.2} m  y: {:.2} m  z: {:.2} m  theta: {:.1}\u{00b0}",
                                dx,
                                r.y,
                                z,
                                r.radians.to_degrees()
                            ),
                            _ => format!(
                                "x: {:.2} m  y: {:.2} m  theta: {:.1}\u{00b0}",
                                dx,
                                r.y,
                                r.radians.to_degrees()
                            ),
                        };
                        (text, false)
                    }
                    None => ("no pose estimate".to_string(), true),
                }
            };
            lines.push(format_field_view_legend_line(
                &m.topic,
                m.color,
                readout,
                readout_is_dim,
                max_w,
                th,
            ));
        }
        if overflow > 0 {
            let more = format!("… +{} more", overflow);
            let more_disp = if max_w == 0 {
                String::new()
            } else if more.chars().count() > max_w {
                super::watchlist::ellipsize(&more, max_w)
            } else {
                more
            };
            lines.push(Line::from(dim(more_disp, th)));
        }
        f.render_widget(Paragraph::new(lines).style(th.surface_style()), legend_area);
    }
    if footer_area.height > 0 {
        // Left-aligned so bottom-right toasts cannot cover the close hint.
        f.render_widget(
            Paragraph::new(Line::from(dim("v card  f/Esc close", th)))
                .style(th.surface_style())
                .alignment(ratatui::layout::Alignment::Left),
            footer_area,
        );
    }
}

/// Format one `FieldView` legend row to fit within `max_w` columns, keeping
/// the live readout visible by left-ellipsizing long topic paths (or
/// right-ellipsizing the readout only when it alone exceeds `max_w`).
fn format_field_view_legend_line(
    topic: &str,
    color: Color,
    readout: String,
    readout_is_dim: bool,
    max_w: usize,
    th: &Theme,
) -> Line<'static> {
    if max_w == 0 {
        return Line::default();
    }
    let readout_span = |s: String| {
        if readout_is_dim {
            dim(s, th)
        } else {
            bold(s)
        }
    };
    let topic = sanitize_inline(topic);
    let dot_w = 2usize; // "\u{25cf} "
    let sep = "  ";
    let sep_w = 2usize;
    let topic_w = topic.chars().count();
    let readout_w = readout.chars().count();

    if dot_w + topic_w + sep_w + readout_w <= max_w {
        return Line::from(vec![
            Span::styled("\u{25cf} ", Style::default().fg(color)),
            plain(format!("{topic}{sep}")),
            readout_span(readout),
        ]);
    }
    if max_w > dot_w + sep_w + readout_w {
        let topic_budget = max_w - dot_w - sep_w - readout_w;
        let topic_disp = if topic_budget >= 2 {
            format!(
                "…{}",
                topic
                    .chars()
                    .skip(topic_w - topic_budget + 1)
                    .collect::<String>()
            )
        } else {
            "…".to_string()
        };
        return Line::from(vec![
            Span::styled("\u{25cf} ", Style::default().fg(color)),
            plain(format!("{topic_disp}{sep}")),
            readout_span(readout),
        ]);
    }
    if max_w >= dot_w + readout_w {
        return Line::from(vec![
            Span::styled("\u{25cf} ", Style::default().fg(color)),
            readout_span(readout),
        ]);
    }
    if max_w >= readout_w {
        return Line::from(readout_span(readout));
    }
    Line::from(readout_span(super::watchlist::ellipsize(&readout, max_w)))
}

#[cfg(test)]
mod tests {
    /// The swerve-vector mirror identity: rendering the SAME robot (same
    /// module states, same order) in red view — mirrored position,
    /// mirrored heading π − θ (the WPILib heading unit vector is
    /// (cos θ, sin θ), whose x-mirror is (-cos θ, sin θ) = (cos(π − θ), sin(π − θ))),
    /// `mirror = true` — must place each vector segment at the
    /// x-mirror of the blue-view segment at (x, y, θ). Exact
    /// real-coordinate check; the Canvas rasterizer's ±1-dot floor
    /// asymmetry is a display artifact, not geometry.
    #[test]
    fn swerve_vector_mirror_geometry_matches_mirrored_blue() {
        use super::swerve_vector_segments;
        use riont_store::pose::SwerveModuleState;
        use std::f64::consts::PI;
        let length = 16.541;
        let (x, y, theta) = (5.0f64, 4.0f64, 0.75f64 * PI);
        let modules = [
            SwerveModuleState {
                angle_rad: 0.3,
                speed_mps: 4.0,
            },
            SwerveModuleState {
                angle_rad: -0.5,
                speed_mps: 4.0,
            },
            SwerveModuleState {
                angle_rad: 1.2,
                speed_mps: 4.0,
            },
            SwerveModuleState {
                angle_rad: 0.0,
                speed_mps: 0.0,
            },
        ];

        let blue: Vec<_> = swerve_vector_segments((x, y), theta, &modules, 0.9, 0.9, false)
            .into_iter()
            .flatten()
            .collect();
        // Zero-speed module is skipped; the rest draw.
        assert_eq!(blue.len(), 3);

        // Red view of the SAME robot: the renderer passes the mirrored
        // position and the mirrored heading π − θ with mirror = true.
        let red: Vec<_> =
            swerve_vector_segments((length - x, y), PI - theta, &modules, 0.9, 0.9, true)
                .into_iter()
                .flatten()
                .collect();
        assert_eq!(red.len(), blue.len());
        for ((b1, b2), (r1, r2)) in blue.iter().zip(&red) {
            assert!((length - r1.0 - b1.0).abs() < 1e-9, "{b1:?} vs {r1:?}");
            assert!((r1.1 - b1.1).abs() < 1e-9, "{b1:?} vs {r1:?}");
            assert!((length - r2.0 - b2.0).abs() < 1e-9, "{b2:?} vs {r2:?}");
            assert!((r2.1 - b2.1).abs() < 1e-9, "{b2:?} vs {r2:?}");
        }
    }

    #[test]
    fn swerve_vector_cardinal_directions_match_wpilib() {
        use super::swerve_vector_segments;
        use riont_store::pose::SwerveModuleState;
        use std::f64::consts::FRAC_PI_2;
        use std::f64::consts::PI;
        let vec_dir = |heading_rad: f64, mod_rad: f64| -> (f64, f64) {
            let state = SwerveModuleState {
                angle_rad: mod_rad,
                speed_mps: 2.0,
            };
            let segs: Vec<_> =
                swerve_vector_segments((5.0, 4.0), heading_rad, &[state], 0.9, 0.9, false)
                    .into_iter()
                    .flatten()
                    .collect();
            assert_eq!(segs.len(), 1);
            let (a, b) = segs[0];
            (b.0 - a.0, b.1 - a.1)
        };
        // 0° robot facing East (+x), straight module -> +x.
        let (dx, dy) = vec_dir(0.0, 0.0);
        assert!(dx > 0.0 && dy.abs() < 1e-9, "0°: ({dx}, {dy})");
        // 90° robot facing North (+y), straight module -> +y.
        let (dx, dy) = vec_dir(FRAC_PI_2, 0.0);
        assert!(dx.abs() < 1e-9 && dy > 0.0, "90°: ({dx}, {dy})");
        // 180° robot facing West (-x), straight module -> -x.
        let (dx, dy) = vec_dir(PI, 0.0);
        assert!(dx < 0.0 && dy.abs() < 1e-9, "180°: ({dx}, {dy})");
        // 0° robot with +90° (CCW left) module steer -> +y.
        let (dx, dy) = vec_dir(0.0, FRAC_PI_2);
        assert!(dx.abs() < 1e-9 && dy > 0.0, "0° + 90° mod: ({dx}, {dy})");
    }

    #[test]
    fn swerve_vector_negative_speed_reverses_direction_in_both_frames() {
        use super::swerve_vector_segments;
        use riont_store::pose::SwerveModuleState;
        use std::f64::consts::PI;

        let length = 16.541;
        let (x, y, theta) = (5.0f64, 4.0f64, 0.4f64);
        let pos = [SwerveModuleState {
            angle_rad: 0.35,
            speed_mps: 2.5,
        }];
        let neg = [SwerveModuleState {
            angle_rad: 0.35,
            speed_mps: -2.5,
        }];

        for (mirror, cx, rad) in [(false, x, theta), (true, length - x, PI - theta)] {
            let (pa, pb) = swerve_vector_segments((cx, y), rad, &pos, 0.9, 0.9, mirror)[0]
                .expect("positive segment");
            let (na, nb) = swerve_vector_segments((cx, y), rad, &neg, 0.9, 0.9, mirror)[0]
                .expect("negative segment");
            assert_eq!(pa, na);
            let (pdx, pdy) = (pb.0 - pa.0, pb.1 - pa.1);
            let (ndx, ndy) = (nb.0 - na.0, nb.1 - na.1);
            assert!((pdx + ndx).abs() < 1e-9, "mirror={mirror}: {pdx} vs {ndx}");
            assert!((pdy + ndy).abs() < 1e-9, "mirror={mirror}: {pdy} vs {ndy}");
        }

        // And the negative segment obeys the blue/red mirror identity.
        let (b1, b2) = swerve_vector_segments((x, y), theta, &neg, 0.9, 0.9, false)[0]
            .expect("blue negative segment");
        let (r1, r2) = swerve_vector_segments((length - x, y), PI - theta, &neg, 0.9, 0.9, true)[0]
            .expect("red negative segment");
        assert!((length - r1.0 - b1.0).abs() < 1e-9);
        assert!((r1.1 - b1.1).abs() < 1e-9);
        assert!((length - r2.0 - b2.0).abs() < 1e-9);
        assert!((r2.1 - b2.1).abs() < 1e-9);
    }

    /// The offline animation must be a repeating 0→3-dot loop — not a
    /// static keyword, and not a one-shot that sticks at three dots.
    #[test]
    fn offline_label_animates_three_dots_and_repeats() {
        use crate::ui::hud::{offline_label, DOT_STEP_MS, MAX_DOTS, OFFLINE_KEYWORD};
        let at_step = |step: u128| offline_label(step * DOT_STEP_MS);
        // Trailing padding is excluded: only the keyword and the dots read.
        let frame = |step: u128| at_step(step).trim_end().to_string();
        assert_eq!(frame(0), "DISCONNECTED");
        assert_eq!(frame(1), "DISCONNECTED.");
        assert_eq!(frame(2), "DISCONNECTED..");
        assert_eq!(frame(3), "DISCONNECTED...");
        // The 4th step wraps back to the bare keyword.
        assert_eq!(frame(4), "DISCONNECTED");
        assert_eq!(frame(5), "DISCONNECTED.");
        // Phase is derived from the clock's milliseconds, not the step
        // count: a ragged tick (render at 120 Hz) lands mid-step, never
        // between dots.
        assert_eq!(offline_label(DOT_STEP_MS * 3 + 1).trim_end(), frame(3));
        // Every frame has the SAME width, so the address and RUNTIME after
        // it never move while the dots march.
        let width = at_step(0).chars().count();
        assert_eq!(width, OFFLINE_KEYWORD.len() + MAX_DOTS);
        for step in 0..8 {
            assert_eq!(at_step(step).chars().count(), width, "step {step}");
        }
    }
}
