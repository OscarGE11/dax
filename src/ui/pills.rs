//! Native GPU vector prompt pills painted directly with `egui::Painter`.
//!
//! Renders the clean 2-capsule prompt for any `TerminalRow` carrying `PromptInfo`:
//!   1. CWD pill (coral `#FF7849` capsule, dark ink `#101113` outline folder icon + path)
//!   2. Chevron `>` separator (`#737780` when exit_code == 0, `#E06C75` on error)
//!   3. Optional Git branch pill (emerald-teal `#237A63` capsule, branch icon + branch name)

use std::sync::Arc;

use eframe::egui::{
    pos2, Color32, CornerRadius, FontId, Galley, Painter, Pos2, Rect, Shape, Stroke,
};

use crate::types::{theme, PromptInfo, RgbColor};

/// Horizontal gap (in logical pixels) between the end of the prompt pills and the first text cell.
pub const PILL_TRAILING_GAP: f32 = 10.0;

const CHEVRON_GAP: f32 = 7.0;

/// Convert a shared `RgbColor` into an `egui::Color32`.
#[inline]
pub fn color32(c: RgbColor) -> Color32 {
    Color32::from_rgb(c.r, c.g, c.b)
}

/// Horizontal geometry for a single rounded capsule pill (relative to `x = 0.0`).
#[derive(Debug, Clone, PartialEq)]
pub struct PillSegment {
    pub left: f32,
    pub right: f32,
    pub icon_x: f32,
    pub text_x: f32,
    pub text: String,
}

/// Pure geometric layout for the CWD pill, `>` chevron, and optional Git branch pill
/// (relative to `x = 0.0`).
#[derive(Debug, Clone)]
pub struct PillLayout {
    pub pill_height: f32,
    pub icon_size: f32,

    /// Always-present CWD capsule.
    pub cwd_segment: PillSegment,

    /// Separator `>` position and size.
    pub chevron_x: f32,
    pub chevron_w: f32,
    pub chevron_h: f32,

    /// Optional Git branch capsule (only present inside a Git repository).
    pub git_segment: Option<PillSegment>,

    /// True when `exit_code == 0` (drives chevron color).
    pub status_ok: bool,

    /// Total width in logical pixels from the left edge of the CWD pill to the right edge of the prompt.
    pub total_width: f32,
}

/// Compute exact capsule & chevron coordinates using a caller-provided text-width measurer.
pub fn compute_pill_layout_with_measurer(
    info: &PromptInfo,
    row_height: f32,
    mut measure_text: impl FnMut(&str) -> f32,
) -> PillLayout {
    let pill_height = (row_height - 2.0).max(16.0);
    let icon_size = (pill_height * 0.52).clamp(8.5, 13.0);
    let pad_x = (pill_height * 0.45).clamp(7.0, 10.0);
    let icon_gap = 5.5;

    // 1. CWD pill (always shown)
    let cwd_text = if info.cwd.trim().is_empty() {
        "~".to_owned()
    } else {
        info.cwd.clone()
    };
    let cwd_text_w = measure_text(&cwd_text);
    let cwd_left = 0.0;
    let cwd_icon_x = cwd_left + pad_x;
    let cwd_text_x = cwd_icon_x + icon_size + icon_gap;
    let cwd_right = cwd_text_x + cwd_text_w + pad_x;

    let cwd_segment = PillSegment {
        left: cwd_left,
        right: cwd_right,
        icon_x: cwd_icon_x,
        text_x: cwd_text_x,
        text: cwd_text,
    };

    // 2. Chevron `>` separator
    let chevron_w = (pill_height * 0.25).clamp(4.5, 6.5);
    let chevron_h = (pill_height * 0.36).clamp(5.5, 8.5);
    let chevron_x = cwd_right + CHEVRON_GAP;

    // 3. Optional Git branch pill
    let git_branch = info
        .git_branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let (git_segment, total_width) = match git_branch {
        Some(branch) => {
            let git_text_w = measure_text(&branch);
            let git_left = chevron_x + chevron_w + CHEVRON_GAP;
            let git_icon_x = git_left + pad_x;
            let git_text_x = git_icon_x + icon_size + icon_gap;
            let git_right = git_text_x + git_text_w + pad_x;
            (
                Some(PillSegment {
                    left: git_left,
                    right: git_right,
                    icon_x: git_icon_x,
                    text_x: git_text_x,
                    text: branch,
                }),
                git_right,
            )
        }
        None => (None, chevron_x + chevron_w),
    };

    PillLayout {
        pill_height,
        icon_size,
        cwd_segment,
        chevron_x,
        chevron_w,
        chevron_h,
        git_segment,
        status_ok: info.exit_code == 0,
        total_width,
    }
}

/// Deterministic pill layout width estimation using monospace character advance (ideal for tests & fallback).
pub fn estimate_pill_width(info: &PromptInfo, char_width: f32, row_height: f32) -> f32 {
    compute_pill_layout_with_measurer(info, row_height, |s| s.chars().count() as f32 * char_width)
        .total_width
}

/// Paint a crisp vector outline folder icon centered vertically at `mid_y`.
fn paint_folder_icon(painter: &Painter, x: f32, mid_y: f32, size: f32, fg: Color32) {
    let x0 = x;
    let x1 = x + size;
    let y0 = mid_y - size * 0.36;
    let yt = mid_y - size * 0.16;
    let y1 = mid_y + size * 0.36;
    let xt = x + size * 0.42;

    let pts = vec![
        pos2(x0, y0),
        pos2(xt, y0),
        pos2(xt + size * 0.12, yt),
        pos2(x1, yt),
        pos2(x1, y1),
        pos2(x0, y1),
    ];
    painter.add(Shape::closed_line(pts, Stroke::new(1.25_f32, fg)));
}

/// Paint a crisp vector git branch icon centered vertically at `mid_y`.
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

/// Paint the CWD capsule, `>` chevron, and optional Git branch capsule at `origin`,
/// returning total width in logical pixels (excluding `PILL_TRAILING_GAP`).
pub fn paint_prompt_pills(
    painter: &Painter,
    origin: Pos2,
    row_height: f32,
    font_id: &FontId,
    info: &PromptInfo,
) -> f32 {
    let cwd_fg = color32(theme::PILL_CWD_FG);
    let fg = color32(theme::PILL_FG);
    let pill_font = FontId::new((font_id.size * 0.88).max(10.0), font_id.family.clone());

    let mut galleys: Vec<Arc<Galley>> = Vec::with_capacity(2);
    let layout = compute_pill_layout_with_measurer(info, row_height, |text| {
        let color = if galleys.is_empty() { cwd_fg } else { fg };
        let g = painter.layout_no_wrap(text.to_owned(), pill_font.clone(), color);
        let w = g.size().x;
        galleys.push(g);
        w
    });

    let top = origin.y + (row_height - layout.pill_height) * 0.5;
    let bottom = top + layout.pill_height;
    let mid_y = (top + bottom) * 0.5;
    let pill_rounding =
        CornerRadius::same((layout.pill_height * 0.5).round().clamp(4.0, 255.0) as u8);

    // 1. CWD capsule
    let cwd_rect = Rect::from_min_max(
        pos2(origin.x + layout.cwd_segment.left, top),
        pos2(origin.x + layout.cwd_segment.right, bottom),
    );
    painter.rect_filled(cwd_rect, pill_rounding, color32(theme::PILL_CWD_BG));
    paint_folder_icon(
        painter,
        origin.x + layout.cwd_segment.icon_x,
        mid_y,
        layout.icon_size,
        cwd_fg,
    );
    if let Some(g) = galleys.first() {
        let text_y = mid_y - g.size().y * 0.5;
        painter.galley(
            pos2(origin.x + layout.cwd_segment.text_x, text_y),
            Arc::clone(g),
            cwd_fg,
        );
    }

    // 2. Chevron `>` separator
    let chev_color = if layout.status_ok {
        color32(theme::PILL_CHEVRON_OK)
    } else {
        color32(theme::PILL_CHEVRON_ERR)
    };
    let cx0 = origin.x + layout.chevron_x;
    let cx1 = cx0 + layout.chevron_w;
    let half_h = layout.chevron_h * 0.5;
    let chev_stroke = Stroke::new(1.5_f32, chev_color);
    painter.line_segment([pos2(cx0, mid_y - half_h), pos2(cx1, mid_y)], chev_stroke);
    painter.line_segment([pos2(cx0, mid_y + half_h), pos2(cx1, mid_y)], chev_stroke);

    // 3. Optional Git branch capsule
    if let Some(git_seg) = &layout.git_segment {
        let git_rect = Rect::from_min_max(
            pos2(origin.x + git_seg.left, top),
            pos2(origin.x + git_seg.right, bottom),
        );
        painter.rect_filled(git_rect, pill_rounding, color32(theme::PILL_GIT_BG));
        paint_git_branch_icon(
            painter,
            origin.x + git_seg.icon_x,
            mid_y,
            layout.icon_size,
            fg,
        );
        if let Some(g) = galleys.get(1) {
            let text_y = mid_y - g.size().y * 0.5;
            painter.galley(pos2(origin.x + git_seg.text_x, text_y), Arc::clone(g), fg);
        }
    }

    layout.total_width
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_prompt(branch: Option<&str>, exit_code: i32) -> PromptInfo {
        PromptInfo {
            user: "alice".to_owned(),
            cwd: "~/projects/daX".to_owned(),
            duration_ms: 42,
            exit_code,
            git_branch: branch.map(ToOwned::to_owned),
        }
    }

    #[test]
    fn cwd_only_layout_omits_git_and_orders_chevron() {
        let info = sample_prompt(None, 0);
        let layout = compute_pill_layout_with_measurer(&info, 21.0, |s| s.len() as f32 * 8.0);

        assert!(layout.git_segment.is_none());
        assert!(layout.cwd_segment.icon_x > layout.cwd_segment.left);
        assert!(layout.cwd_segment.text_x > layout.cwd_segment.icon_x + layout.icon_size);
        assert!(layout.cwd_segment.right > layout.cwd_segment.text_x);
        assert!(layout.chevron_x > layout.cwd_segment.right);
        assert!((layout.total_width - (layout.chevron_x + layout.chevron_w)).abs() < 0.001);
        assert!(layout.status_ok);
    }

    #[test]
    fn cwd_plus_git_layout_is_strictly_ordered_and_wider() {
        let without_git = sample_prompt(None, 0);
        let with_git = sample_prompt(Some("main"), 0);

        let layout = compute_pill_layout_with_measurer(&with_git, 21.0, |s| s.len() as f32 * 8.0);
        let git_seg = layout.git_segment.as_ref().expect("git segment expected");

        assert!(layout.cwd_segment.right < layout.chevron_x);
        assert!(layout.chevron_x + layout.chevron_w < git_seg.left);
        assert!(git_seg.icon_x > git_seg.left);
        assert!(git_seg.text_x > git_seg.icon_x + layout.icon_size);
        assert!(git_seg.right > git_seg.text_x);
        assert!((layout.total_width - git_seg.right).abs() < 0.001);
        assert_eq!(git_seg.text, "main");

        let w_no_git = estimate_pill_width(&without_git, 8.5, 21.0);
        let w_git = estimate_pill_width(&with_git, 8.5, 21.0);
        assert!(w_git > w_no_git + 40.0);
    }

    #[test]
    fn empty_fields_fall_back_gracefully_and_error_sets_status_flag() {
        let info = PromptInfo {
            user: String::new(),
            cwd: "   ".to_owned(),
            duration_ms: 0,
            exit_code: 1,
            git_branch: Some("   ".to_owned()),
        };
        let layout = compute_pill_layout_with_measurer(&info, 20.0, |s| s.len() as f32 * 8.0);
        assert_eq!(layout.cwd_segment.text, "~");
        assert!(layout.git_segment.is_none());
        assert!(!layout.status_ok);
        assert!(layout.total_width > 20.0);
    }
}
