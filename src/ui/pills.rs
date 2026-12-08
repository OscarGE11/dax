//! Native GPU vector Powerline prompt pills painted directly with `egui::Painter`.
//!
//! Renders the 4 interlocking Powerline segments for any `TerminalRow` carrying
//! `PromptInfo`:
//!   1. User pill (lavender `#B884E6`, rounded left cap + right chevron)
//!   2. CWD pill (hot pink `#E84D8A`, folder vector icon + right chevron)
//!   3. Duration pill (slate lavender `#7C7D96`, stopwatch vector icon + right chevron)
//!   4. Status / Git pill (teal `#0E8F85` or crimson `#D9536F`, heart/cross/branch icon + rounded right cap)

use std::f32::consts::{FRAC_PI_2, PI};
use std::sync::Arc;

use eframe::egui::{Color32, CornerRadius, FontId, Galley, Painter, Pos2, Rect, Shape, Stroke, pos2};

use crate::types::{PromptInfo, RgbColor, theme};

/// Horizontal gap (in logical pixels) between the end of the Powerline pills and the first text cell.
pub const PILL_TRAILING_GAP: f32 = 8.0;

/// Number of arc segments used to approximate semicircle pill caps smoothly.
const ARC_STEPS: usize = 10;

/// Convert a shared `RgbColor` into an `egui::Color32`.
#[inline]
pub fn color32(c: RgbColor) -> Color32 {
    Color32::from_rgb(c.r, c.g, c.b)
}

/// Pure geometric layout for the 4 Powerline pills (relative to `x = 0.0`).
#[derive(Debug, Clone)]
pub struct PillLayout {
    pub pill_height: f32,
    pub cap_radius: f32,
    pub chevron_w: f32,
    pub icon_size: f32,

    // Pill 1: User
    pub user_text: String,
    pub user_text_x: f32,
    pub user_body_end: f32,

    // Pill 2: CWD
    pub cwd_text: String,
    pub cwd_icon_x: f32,
    pub cwd_text_x: f32,
    pub cwd_body_end: f32,

    // Pill 3: Duration
    pub time_text: String,
    pub time_icon_x: f32,
    pub time_text_x: f32,
    pub time_body_end: f32,

    // Pill 4: Status / Git
    pub git_text: Option<String>,
    pub status_icon_x: f32,
    pub status_text_x: f32,
    pub status_cap_cx: f32,
    pub status_ok: bool,

    /// Total width in logical pixels from the left edge of Pill 1 to the right edge of Pill 4.
    pub total_width: f32,
}

/// Compute exact Powerline pill coordinates using a caller-provided text-width measurer.
pub fn compute_pill_layout_with_measurer(
    info: &PromptInfo,
    row_height: f32,
    mut measure_text: impl FnMut(&str) -> f32,
) -> PillLayout {
    let pill_height = (row_height - 2.0).max(16.0);
    let cap_radius = pill_height * 0.5;
    let chevron_w = (pill_height * 0.42).clamp(6.0, 11.0);
    let icon_size = (pill_height * 0.52).clamp(8.5, 13.0);
    let icon_gap = 5.0;
    let pad_inner = 7.0;

    // 1. User pill
    let user_text = if info.user.is_empty() {
        "user".to_owned()
    } else {
        info.user.clone()
    };
    let user_text_w = measure_text(&user_text);
    let user_text_x = (cap_radius * 0.78).max(7.0);
    let user_body_end = user_text_x + user_text_w + pad_inner;

    // 2. CWD pill
    let cwd_text = if info.cwd.is_empty() {
        "~".to_owned()
    } else {
        info.cwd.clone()
    };
    let cwd_text_w = measure_text(&cwd_text);
    let cwd_icon_x = user_body_end + chevron_w + pad_inner;
    let cwd_text_x = cwd_icon_x + icon_size + icon_gap;
    let cwd_body_end = cwd_text_x + cwd_text_w + pad_inner;

    // 3. Time pill
    let time_text = format!("{}ms", info.duration_ms);
    let time_text_w = measure_text(&time_text);
    let time_icon_x = cwd_body_end + chevron_w + pad_inner;
    let time_text_x = time_icon_x + icon_size + icon_gap;
    let time_body_end = time_text_x + time_text_w + pad_inner;

    // 4. Status / Git pill
    let git_text = info
        .git_branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let status_icon_x = time_body_end + chevron_w + pad_inner;
    let status_text_x = status_icon_x + icon_size + icon_gap;
    let status_content_end = match &git_text {
        Some(branch) => status_text_x + measure_text(branch),
        None => status_icon_x + icon_size,
    };
    let status_cap_cx = status_content_end + 3.0;
    let total_width = status_cap_cx + cap_radius;

    PillLayout {
        pill_height,
        cap_radius,
        chevron_w,
        icon_size,
        user_text,
        user_text_x,
        user_body_end,
        cwd_text,
        cwd_icon_x,
        cwd_text_x,
        cwd_body_end,
        time_text,
        time_icon_x,
        time_text_x,
        time_body_end,
        git_text,
        status_icon_x,
        status_text_x,
        status_cap_cx,
        status_ok: info.exit_code == 0,
        total_width,
    }
}

/// Deterministic pill layout width estimation using monospace character advance (ideal for tests & fallback).
pub fn estimate_pill_width(info: &PromptInfo, char_width: f32, row_height: f32) -> f32 {
    compute_pill_layout_with_measurer(info, row_height, |s| s.chars().count() as f32 * char_width)
        .total_width
}

/// Build convex polygon points for Pill 1: rounded left cap + right chevron.
fn pill1_polygon(origin: Pos2, top: f32, bottom: f32, cap_r: f32, body_end: f32, chev: f32) -> Vec<Pos2> {
    let mid_y = (top + bottom) * 0.5;
    let cx = origin.x + cap_r;
    let mut pts = Vec::with_capacity(ARC_STEPS + 4);
    pts.push(pos2(origin.x + body_end, top));
    pts.push(pos2(origin.x + body_end + chev, mid_y));
    pts.push(pos2(origin.x + body_end, bottom));
    // Left semicircle clockwise from bottom (PI/2) through left (PI) to top (3*PI/2)
    for i in 0..=ARC_STEPS {
        let t = i as f32 / ARC_STEPS as f32;
        let angle = FRAC_PI_2 + t * PI;
        pts.push(pos2(cx + cap_r * angle.cos(), mid_y + cap_r * angle.sin()));
    }
    pts
}

/// Build convex polygon points for middle pills (Pill 2 & Pill 3): flat left edge (under previous chevron) + right chevron.
fn middle_pill_polygon(origin: Pos2, top: f32, bottom: f32, left_x: f32, body_end: f32, chev: f32) -> Vec<Pos2> {
    let mid_y = (top + bottom) * 0.5;
    vec![
        pos2(origin.x + left_x, top),
        pos2(origin.x + body_end, top),
        pos2(origin.x + body_end + chev, mid_y),
        pos2(origin.x + body_end, bottom),
        pos2(origin.x + left_x, bottom),
    ]
}

/// Build convex polygon points for Pill 4: flat left edge (under Pill 3 chevron) + rounded right cap.
fn pill4_polygon(origin: Pos2, top: f32, bottom: f32, left_x: f32, cap_cx: f32, cap_r: f32) -> Vec<Pos2> {
    let mid_y = (top + bottom) * 0.5;
    let cx = origin.x + cap_cx;
    let mut pts = Vec::with_capacity(ARC_STEPS + 3);
    pts.push(pos2(origin.x + left_x, top));
    // Right semicircle clockwise from top (-PI/2) through right (0) to bottom (+PI/2)
    for i in 0..=ARC_STEPS {
        let t = i as f32 / ARC_STEPS as f32;
        let angle = -FRAC_PI_2 + t * PI;
        pts.push(pos2(cx + cap_r * angle.cos(), mid_y + cap_r * angle.sin()));
    }
    pts.push(pos2(origin.x + left_x, bottom));
    pts
}

/// Paint a crisp vector folder icon centered vertically at `mid_y`.
fn paint_folder_icon(painter: &Painter, x: f32, mid_y: f32, size: f32, fg: Color32) {
    let tab = Rect::from_min_max(
        pos2(x, mid_y - size * 0.40),
        pos2(x + size * 0.48, mid_y - size * 0.14),
    );
    let body = Rect::from_min_max(
        pos2(x, mid_y - size * 0.22),
        pos2(x + size, mid_y + size * 0.40),
    );
    painter.rect_filled(tab, CornerRadius::same(1), fg);
    painter.rect_filled(body, CornerRadius::same(2), fg);
}

/// Paint a crisp vector stopwatch / timer icon centered vertically at `mid_y`.
fn paint_stopwatch_icon(painter: &Painter, x: f32, mid_y: f32, size: f32, fg: Color32) {
    let cx = x + size * 0.5;
    let cy = mid_y + size * 0.06;
    let r = size * 0.36;
    let stroke = Stroke::new(1.3_f32, fg);

    painter.circle_stroke(pos2(cx, cy), r, stroke);
    // Top stem + button
    painter.line_segment(
        [pos2(cx, cy - r), pos2(cx, cy - r - size * 0.14)],
        Stroke::new(1.3_f32, fg),
    );
    painter.line_segment(
        [
            pos2(cx - size * 0.16, cy - r - size * 0.14),
            pos2(cx + size * 0.16, cy - r - size * 0.14),
        ],
        Stroke::new(1.3_f32, fg),
    );
    // Clock hands (12 o'clock & ~2 o'clock)
    painter.line_segment([pos2(cx, cy), pos2(cx, cy - r * 0.58)], Stroke::new(1.2_f32, fg));
    painter.line_segment(
        [pos2(cx, cy), pos2(cx + r * 0.45, cy - r * 0.22)],
        Stroke::new(1.2_f32, fg),
    );
}

/// Paint a crisp vector heart icon (used for healthy status pill when no git branch is shown).
fn paint_heart_icon(painter: &Painter, x: f32, mid_y: f32, size: f32, fg: Color32) {
    let cx = x + size * 0.5;
    let r = size * 0.22;
    let lobe_y = mid_y - size * 0.11;
    painter.circle_filled(pos2(cx - r * 0.88, lobe_y), r, fg);
    painter.circle_filled(pos2(cx + r * 0.88, lobe_y), r, fg);
    painter.add(Shape::convex_polygon(
        vec![
            pos2(cx - r * 1.78, lobe_y + r * 0.25),
            pos2(cx + r * 1.78, lobe_y + r * 0.25),
            pos2(cx, mid_y + size * 0.40),
        ],
        fg,
        Stroke::NONE,
    ));
}

/// Paint a crisp vector error cross icon (used for non-zero exit code when no git branch is shown).
fn paint_error_cross_icon(painter: &Painter, x: f32, mid_y: f32, size: f32, fg: Color32) {
    let cx = x + size * 0.5;
    let d = size * 0.30;
    let stroke = Stroke::new(1.6_f32, fg);
    painter.line_segment([pos2(cx - d, mid_y - d), pos2(cx + d, mid_y + d)], stroke);
    painter.line_segment([pos2(cx + d, mid_y - d), pos2(cx - d, mid_y + d)], stroke);
}

/// Paint a crisp vector git branch icon.
fn paint_git_branch_icon(painter: &Painter, x: f32, mid_y: f32, size: f32, fg: Color32) {
    let left_x = x + size * 0.26;
    let right_x = x + size * 0.76;
    let top_y = mid_y - size * 0.30;
    let bot_y = mid_y + size * 0.30;
    let branch_y = mid_y - size * 0.16;
    let node_r = (size * 0.14).max(1.4);
    let stroke = Stroke::new(1.3_f32, fg);

    // Main vertical trunk
    painter.line_segment([pos2(left_x, top_y), pos2(left_x, bot_y)], stroke);
    // Branch fork angled to top-right node
    painter.line_segment(
        [pos2(left_x, mid_y + size * 0.12), pos2(right_x, branch_y)],
        stroke,
    );
    // Three commit nodes
    painter.circle_filled(pos2(left_x, top_y), node_r, fg);
    painter.circle_filled(pos2(left_x, bot_y), node_r, fg);
    painter.circle_filled(pos2(right_x, branch_y), node_r, fg);
}

/// Paint the 4 interlocking Powerline prompt pills at `origin` (top-left of the terminal row)
/// and return their total width in logical pixels (excluding `PILL_TRAILING_GAP`).
pub fn paint_prompt_pills(
    painter: &Painter,
    origin: Pos2,
    row_height: f32,
    font_id: &FontId,
    info: &PromptInfo,
) -> f32 {
    let fg = color32(theme::PILL_FG);
    // Slightly compact font inside pills so text sits comfortably centered inside the row height.
    let pill_font = FontId::new((font_id.size * 0.90).max(10.0), font_id.family.clone());

    let mut galleys: Vec<Arc<Galley>> = Vec::with_capacity(4);
    let layout = compute_pill_layout_with_measurer(info, row_height, |text| {
        let g = painter.layout_no_wrap(text.to_owned(), pill_font.clone(), fg);
        let w = g.size().x;
        galleys.push(g);
        w
    });

    let top = origin.y + (row_height - layout.pill_height) * 0.5;
    let bottom = top + layout.pill_height;
    let mid_y = (top + bottom) * 0.5;

    let status_bg = if layout.status_ok {
        color32(theme::PILL_STATUS_OK_BG)
    } else {
        color32(theme::PILL_STATUS_ERR_BG)
    };

    // Paint back-to-front (Pill 4 -> Pill 3 -> Pill 2 -> Pill 1) so every shape is strictly convex
    // and adjacent chevrons interlock cleanly with zero anti-aliasing seams.
    painter.add(Shape::convex_polygon(
        pill4_polygon(
            origin,
            top,
            bottom,
            layout.time_body_end,
            layout.status_cap_cx,
            layout.cap_radius,
        ),
        status_bg,
        Stroke::NONE,
    ));

    painter.add(Shape::convex_polygon(
        middle_pill_polygon(
            origin,
            top,
            bottom,
            layout.cwd_body_end,
            layout.time_body_end,
            layout.chevron_w,
        ),
        color32(theme::PILL_TIME_BG),
        Stroke::NONE,
    ));

    painter.add(Shape::convex_polygon(
        middle_pill_polygon(
            origin,
            top,
            bottom,
            layout.user_body_end,
            layout.cwd_body_end,
            layout.chevron_w,
        ),
        color32(theme::PILL_CWD_BG),
        Stroke::NONE,
    ));

    painter.add(Shape::convex_polygon(
        pill1_polygon(
            origin,
            top,
            bottom,
            layout.cap_radius,
            layout.user_body_end,
            layout.chevron_w,
        ),
        color32(theme::PILL_USER_BG),
        Stroke::NONE,
    ));

    // Paint vector icons
    paint_folder_icon(painter, origin.x + layout.cwd_icon_x, mid_y, layout.icon_size, fg);
    paint_stopwatch_icon(painter, origin.x + layout.time_icon_x, mid_y, layout.icon_size, fg);
    if layout.git_text.is_some() {
        paint_git_branch_icon(
            painter,
            origin.x + layout.status_icon_x,
            mid_y,
            layout.icon_size,
            fg,
        );
    } else if layout.status_ok {
        paint_heart_icon(
            painter,
            origin.x + layout.status_icon_x,
            mid_y,
            layout.icon_size,
            fg,
        );
    } else {
        paint_error_cross_icon(
            painter,
            origin.x + layout.status_icon_x,
            mid_y,
            layout.icon_size,
            fg,
        );
    }

    // Paint text galleys vertically centered in the pill
    let paint_galley = |galley: &Arc<Galley>, rel_x: f32| {
        let text_y = mid_y - galley.size().y * 0.5;
        painter.galley(pos2(origin.x + rel_x, text_y), Arc::clone(galley), fg);
    };

    if let Some(g) = galleys.first() {
        paint_galley(g, layout.user_text_x);
    }
    if let Some(g) = galleys.get(1) {
        paint_galley(g, layout.cwd_text_x);
    }
    if let Some(g) = galleys.get(2) {
        paint_galley(g, layout.time_text_x);
    }
    if let Some(g) = galleys.get(3) {
        paint_galley(g, layout.status_text_x);
    }

    layout.total_width
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_prompt(branch: Option<&str>, exit_code: i32) -> PromptInfo {
        PromptInfo {
            user: "geosc".to_owned(),
            cwd: "~/Terminal".to_owned(),
            duration_ms: 42,
            exit_code,
            git_branch: branch.map(ToOwned::to_owned),
        }
    }

    #[test]
    fn pill_segments_are_strictly_ordered_without_overlap() {
        let info = sample_prompt(Some("main"), 0);
        let layout = compute_pill_layout_with_measurer(&info, 21.0, |s| s.len() as f32 * 8.0);

        assert!(layout.user_text_x > 0.0);
        assert!(layout.user_body_end > layout.user_text_x);
        // CWD icon starts cleanly past User pill's chevron tip
        assert!(layout.cwd_icon_x > layout.user_body_end + layout.chevron_w);
        assert!(layout.cwd_text_x > layout.cwd_icon_x + layout.icon_size);
        assert!(layout.cwd_body_end > layout.cwd_text_x);
        // Time icon starts cleanly past CWD pill's chevron tip
        assert!(layout.time_icon_x > layout.cwd_body_end + layout.chevron_w);
        assert!(layout.time_text_x > layout.time_icon_x + layout.icon_size);
        assert!(layout.time_body_end > layout.time_text_x);
        // Status icon starts cleanly past Time pill's chevron tip
        assert!(layout.status_icon_x > layout.time_body_end + layout.chevron_w);
        assert!(layout.total_width > layout.status_cap_cx);
        assert!(layout.status_ok);
        assert_eq!(layout.time_text, "42ms");
        assert_eq!(layout.git_text.as_deref(), Some("main"));
    }

    #[test]
    fn git_branch_widens_pill_layout_compared_to_no_branch() {
        let without_git = sample_prompt(None, 0);
        let with_git = sample_prompt(Some("feat/native-rust-terminal"), 0);

        let w_no_git = estimate_pill_width(&without_git, 8.5, 21.0);
        let w_git = estimate_pill_width(&with_git, 8.5, 21.0);

        assert!(w_git > w_no_git + 100.0);
    }

    #[test]
    fn empty_fields_fall_back_gracefully_and_error_sets_status_flag() {
        let info = PromptInfo {
            user: String::new(),
            cwd: String::new(),
            duration_ms: 0,
            exit_code: 1,
            git_branch: Some("   ".to_owned()),
        };
        let layout = compute_pill_layout_with_measurer(&info, 20.0, |s| s.len() as f32 * 8.0);
        assert_eq!(layout.user_text, "user");
        assert_eq!(layout.cwd_text, "~");
        assert_eq!(layout.time_text, "0ms");
        assert_eq!(layout.git_text, None);
        assert!(!layout.status_ok);
        assert!(layout.total_width > 80.0);
    }

    #[test]
    fn pill_polygons_are_closed_and_non_degenerate() {
        let origin = pos2(10.0, 10.0);
        let p1 = pill1_polygon(origin, 11.0, 30.0, 9.5, 70.0, 8.0);
        let p2 = middle_pill_polygon(origin, 11.0, 30.0, 70.0, 160.0, 8.0);
        let p4 = pill4_polygon(origin, 11.0, 30.0, 220.0, 260.0, 9.5);

        assert!(p1.len() >= 12);
        assert_eq!(p2.len(), 5);
        assert!(p4.len() >= 12);
        // Verify chevron tip extends past body_end
        assert!((p1[1].x - (origin.x + 78.0)).abs() < 0.001);
        assert!((p2[2].x - (origin.x + 168.0)).abs() < 0.001);
    }
}
