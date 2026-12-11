//! Custom borderless dark titlebar, tabs with vector shell badges, profile dropdown,
//! window controls, and borderless edge-resize support for Windows, macOS, and Linux.

use eframe::egui::{
    self, pos2, vec2, Align2, Area, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Id,
    Order, Painter, PointerButton, Pos2, Rect, ResizeDirection, Sense, Shape, Stroke, StrokeKind,
    Vec2, ViewportCommand,
};

use crate::types::{theme, ShellKind, ShellProfile};
use crate::ui::pills::color32;

/// Fixed logical height of the integrated title/tab bar.
pub const TITLEBAR_HEIGHT: f32 = 38.0;

const WINDOW_CTRL_W: f32 = 46.0;
const SETTINGS_BTN_W: f32 = 36.0;
const MACOS_TRAFFIC_CLUSTER_W: f32 = 72.0;
const MACOS_TRAFFIC_RADIUS: f32 = 6.0;
const MACOS_TRAFFIC_FIRST_X: f32 = 18.0;
const MACOS_TRAFFIC_STEP_X: f32 = 20.0;
const RESIZE_EDGE_PX: f32 = 5.0;
const RESIZE_CORNER_PX: f32 = 9.0;

/// Icon badge rendered on the left of each tab header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabIcon {
    Shell(ShellKind),
    Markdown,
}

/// Lightweight descriptor passed to the titlebar for each open tab.
pub struct TabHeader<'a> {
    pub id: u64,
    pub icon: TabIcon,
    pub title: &'a str,
    pub active: bool,
}

/// Actions emitted by the titlebar in a single frame.
#[derive(Debug, Default)]
pub struct TitlebarActions {
    pub activate_tab: Option<usize>,
    pub close_tab: Option<usize>,
    pub new_tab_default: bool,
    pub new_tab_profile: Option<ShellProfile>,
    pub open_markdown: bool,
    pub open_settings: bool,
}

/// Detect pointer hover/press along the outer edges of the borderless window and
/// initiate native OS window resizing via `ViewportCommand::BeginResize`.
///
/// Returns `true` if a resize drag was started on this frame.
pub fn handle_window_edge_resize(ctx: &egui::Context, is_maximized: bool) -> bool {
    if is_maximized {
        return false;
    }

    let screen = ctx.screen_rect();
    let (pointer_pos, primary_pressed, any_down) = ctx.input(|i| {
        (
            i.pointer.hover_pos(),
            i.pointer.primary_pressed(),
            i.pointer.any_down(),
        )
    });

    let Some(pos) = pointer_pos else {
        return false;
    };

    // Do not hijack cursor while user is already dragging something inside the window.
    if any_down && !primary_pressed {
        return false;
    }

    let near_left = (pos.x - screen.left()).abs() <= RESIZE_EDGE_PX;
    let near_right = (screen.right() - pos.x).abs() <= RESIZE_EDGE_PX;
    let near_top = (pos.y - screen.top()).abs() <= RESIZE_EDGE_PX;
    let near_bottom = (screen.bottom() - pos.y).abs() <= RESIZE_EDGE_PX;

    let corner_left = (pos.x - screen.left()).abs() <= RESIZE_CORNER_PX;
    let corner_right = (screen.right() - pos.x).abs() <= RESIZE_CORNER_PX;
    let corner_top = (pos.y - screen.top()).abs() <= RESIZE_CORNER_PX;
    let corner_bottom = (screen.bottom() - pos.y).abs() <= RESIZE_CORNER_PX;

    let dir_and_cursor = if (near_left && corner_top) || (near_top && corner_left) {
        Some((ResizeDirection::NorthWest, CursorIcon::ResizeNwSe))
    } else if (near_right && corner_top) || (near_top && corner_right) {
        Some((ResizeDirection::NorthEast, CursorIcon::ResizeNeSw))
    } else if (near_left && corner_bottom) || (near_bottom && corner_left) {
        Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw))
    } else if (near_right && corner_bottom) || (near_bottom && corner_right) {
        Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe))
    } else if near_left {
        Some((ResizeDirection::West, CursorIcon::ResizeHorizontal))
    } else if near_right {
        Some((ResizeDirection::East, CursorIcon::ResizeHorizontal))
    } else if near_top {
        Some((ResizeDirection::North, CursorIcon::ResizeVertical))
    } else if near_bottom {
        Some((ResizeDirection::South, CursorIcon::ResizeVertical))
    } else {
        None
    };

    if let Some((dir, icon)) = dir_and_cursor {
        ctx.set_cursor_icon(icon);
        if primary_pressed {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
            return true;
        }
    }

    false
}

/// Paint a crisp 14x14 vector Markdown document badge (`M↓`) centered at `center`.
pub fn paint_markdown_icon(painter: &Painter, center: Pos2) {
    let rect = Rect::from_center_size(center, vec2(14.0, 12.0));
    painter.rect_filled(
        rect,
        CornerRadius::same(2),
        Color32::from_rgb(0x4F, 0x46, 0xE5),
    );
    let s = Stroke::new(1.25_f32, Color32::WHITE);
    // Crisp `M` on the left half
    let ml = center.x - 4.4;
    let mr = center.x + 0.2;
    let top = center.y - 2.6;
    let bot = center.y + 2.6;
    let mid_x = (ml + mr) * 0.5;
    painter.line_segment([pos2(ml, bot), pos2(ml, top)], s);
    painter.line_segment([pos2(ml, top), pos2(mid_x, center.y + 0.4)], s);
    painter.line_segment([pos2(mid_x, center.y + 0.4), pos2(mr, top)], s);
    painter.line_segment([pos2(mr, top), pos2(mr, bot)], s);
    // Crisp down-arrow on the right half
    let ax = center.x + 3.4;
    painter.line_segment([pos2(ax, top), pos2(ax, bot)], s);
    painter.line_segment([pos2(ax - 1.7, center.y + 0.8), pos2(ax, bot)], s);
    painter.line_segment([pos2(ax + 1.7, center.y + 0.8), pos2(ax, bot)], s);
}

/// Paint a crisp 14x14 vector shell icon centered at `center`.
pub fn paint_shell_icon(painter: &Painter, center: Pos2, kind: ShellKind) {
    match kind {
        ShellKind::GitBash => {
            // Git orange diamond (#F05032) with white branch glyph inside
            let r = 6.5;
            let orange = Color32::from_rgb(0xF0, 0x50, 0x32);
            painter.add(Shape::convex_polygon(
                vec![
                    pos2(center.x, center.y - r),
                    pos2(center.x + r, center.y),
                    pos2(center.x, center.y + r),
                    pos2(center.x - r, center.y),
                ],
                orange,
                Stroke::NONE,
            ));
            let white = Color32::WHITE;
            let s = Stroke::new(1.2_f32, white);
            painter.line_segment(
                [
                    pos2(center.x - 1.2, center.y - 2.6),
                    pos2(center.x - 1.2, center.y + 2.6),
                ],
                s,
            );
            painter.line_segment(
                [
                    pos2(center.x - 1.2, center.y - 0.6),
                    pos2(center.x + 1.8, center.y + 1.4),
                ],
                s,
            );
            painter.circle_filled(pos2(center.x - 1.2, center.y - 2.4), 1.15, white);
            painter.circle_filled(pos2(center.x - 1.2, center.y + 2.4), 1.15, white);
            painter.circle_filled(pos2(center.x + 1.8, center.y + 1.4), 1.15, white);
        }
        ShellKind::PowerShell => {
            // PowerShell blue rounded square (#2B7DE9) with crisp white `>_`
            let rect = Rect::from_center_size(center, vec2(13.0, 12.0));
            painter.rect_filled(
                rect,
                CornerRadius::same(2),
                Color32::from_rgb(0x2B, 0x7D, 0xE9),
            );
            let s = Stroke::new(1.3_f32, Color32::WHITE);
            // `>` chevron
            painter.line_segment(
                [
                    pos2(center.x - 3.6, center.y - 2.6),
                    pos2(center.x - 0.8, center.y),
                ],
                s,
            );
            painter.line_segment(
                [
                    pos2(center.x - 3.6, center.y + 2.6),
                    pos2(center.x - 0.8, center.y),
                ],
                s,
            );
            // `_` underscore
            painter.line_segment(
                [
                    pos2(center.x + 0.6, center.y + 2.6),
                    pos2(center.x + 4.0, center.y + 2.6),
                ],
                s,
            );
        }
        ShellKind::Cmd => {
            // Neutral slate rounded square with crisp `C:` prompt look
            let rect = Rect::from_center_size(center, vec2(13.0, 12.0));
            painter.rect_filled(
                rect,
                CornerRadius::same(2),
                Color32::from_rgb(0x52, 0x58, 0x66),
            );
            painter.text(
                center,
                Align2::CENTER_CENTER,
                "C:",
                FontId::monospace(8.0),
                Color32::WHITE,
            );
        }
        ShellKind::Zsh => {
            // Indigo-violet rounded square with crisp `%` prompt glyph
            let rect = Rect::from_center_size(center, vec2(13.0, 12.0));
            painter.rect_filled(
                rect,
                CornerRadius::same(2),
                Color32::from_rgb(0x6D, 0x5A, 0xCD),
            );
            painter.text(
                center,
                Align2::CENTER_CENTER,
                "%",
                FontId::monospace(9.5),
                Color32::WHITE,
            );
        }
        ShellKind::Bash => {
            // Forest-emerald rounded square with crisp `$` prompt glyph
            let rect = Rect::from_center_size(center, vec2(13.0, 12.0));
            painter.rect_filled(
                rect,
                CornerRadius::same(2),
                Color32::from_rgb(0x2E, 0x7D, 0x5B),
            );
            painter.text(
                center,
                Align2::CENTER_CENTER,
                "$",
                FontId::monospace(9.5),
                Color32::WHITE,
            );
        }
        ShellKind::Fish => {
            // Teal-blue rounded square with crisp `>` glyph
            let rect = Rect::from_center_size(center, vec2(13.0, 12.0));
            painter.rect_filled(
                rect,
                CornerRadius::same(2),
                Color32::from_rgb(0x1E, 0x88, 0xA8),
            );
            painter.text(
                center,
                Align2::CENTER_CENTER,
                "><",
                FontId::monospace(7.5),
                Color32::WHITE,
            );
        }
    }
}

/// Paint a crisp vector gear icon centered at `center` with outer radius `radius`.
pub fn paint_gear_icon(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    let ring_r = radius * 0.58;
    let inner_r = radius * 0.25;
    let tooth_start = radius * 0.68;
    let tooth_end = radius;
    let tooth_stroke = Stroke::new((radius * 0.26).clamp(1.3, 2.2), color);

    for i in 0..8 {
        let angle = (i as f32) * std::f32::consts::FRAC_PI_4;
        let (sin_a, cos_a) = angle.sin_cos();
        painter.line_segment(
            [
                pos2(
                    center.x + cos_a * tooth_start,
                    center.y + sin_a * tooth_start,
                ),
                pos2(center.x + cos_a * tooth_end, center.y + sin_a * tooth_end),
            ],
            tooth_stroke,
        );
    }

    painter.circle_stroke(
        center,
        ring_r,
        Stroke::new((radius * 0.22).clamp(1.2, 2.0), color),
    );
    painter.circle_stroke(
        center,
        inner_r,
        Stroke::new((radius * 0.16).clamp(1.0, 1.5), color),
    );
}

/// Paint the mini daX brand mark (`18x18` rounded dark badge with coral offset shadow & `>_` + `daX`)
/// starting at `left_x`.
fn paint_brand_badge(painter: &Painter, bar_rect: Rect, left_x: f32) {
    let accent = color32(theme::DAX_ACCENT_BLUE);
    let badge_dark = color32(theme::BG_MAIN);
    let icon_center = pos2(left_x + 21.0, bar_rect.center().y);

    // Offset coral shadow layer (1.5px bottom-right)
    let shadow_rect = Rect::from_center_size(
        pos2(icon_center.x + 1.5, icon_center.y + 1.5),
        vec2(18.0, 18.0),
    );
    painter.rect_filled(shadow_rect, CornerRadius::same(4), accent);

    // Dark graphite foreground rounded square
    let badge_rect = Rect::from_center_size(icon_center, vec2(18.0, 18.0));
    painter.rect_filled(badge_rect, CornerRadius::same(4), badge_dark);

    // Crisp `>_` glyph inside the 18x18 icon
    let s = Stroke::new(1.5_f32, accent);
    painter.line_segment(
        [
            pos2(icon_center.x - 4.6, icon_center.y - 3.2),
            pos2(icon_center.x - 1.0, icon_center.y),
        ],
        s,
    );
    painter.line_segment(
        [
            pos2(icon_center.x - 4.6, icon_center.y + 3.2),
            pos2(icon_center.x - 1.0, icon_center.y),
        ],
        s,
    );
    painter.line_segment(
        [
            pos2(icon_center.x + 0.6, icon_center.y + 3.2),
            pos2(icon_center.x + 4.8, icon_center.y + 3.2),
        ],
        Stroke::new(1.6_f32, accent),
    );

    // `da` (zinc white) + `X` (coral accent) wordmark
    let word_font = FontId::new(14.5, FontFamily::Proportional);
    let da_galley = painter.layout_no_wrap(
        "da".to_owned(),
        word_font.clone(),
        color32(theme::FG_DEFAULT),
    );
    let x_galley = painter.layout_no_wrap("X".to_owned(), word_font, accent);
    let word_x = badge_rect.right() + 7.5;
    let da_y = bar_rect.center().y - da_galley.size().y * 0.5;
    let x_y = bar_rect.center().y - x_galley.size().y * 0.5;
    let da_w = da_galley.size().x;
    painter.galley(pos2(word_x, da_y), da_galley, Color32::WHITE);
    painter.galley(pos2(word_x + da_w, x_y), x_galley, accent);

    // Subtle vertical divider separating brand mark from tabs
    let div_x = left_x + 74.0;
    painter.line_segment(
        [
            pos2(div_x, bar_rect.top() + 9.0),
            pos2(div_x, bar_rect.bottom() - 9.0),
        ],
        Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
    );
}

/// Platform-aware horizontal layout metrics for the custom titlebar.
#[derive(Debug, Clone, Copy, PartialEq)]
struct TitlebarLayout {
    brand_left: f32,
    tabs_left: f32,
    settings_left: f32,
    controls_left: f32,
}

fn compute_titlebar_layout(bar_rect: Rect, is_macos: bool) -> TitlebarLayout {
    if is_macos {
        let brand_left = bar_rect.left() + MACOS_TRAFFIC_CLUSTER_W;
        let tabs_left = brand_left + 82.0;
        let controls_left = bar_rect.right();
        let settings_left = (bar_rect.right() - SETTINGS_BTN_W - 4.0).max(bar_rect.left());
        TitlebarLayout {
            brand_left,
            tabs_left,
            settings_left,
            controls_left,
        }
    } else {
        let controls_total_w = WINDOW_CTRL_W * 3.0;
        let controls_left = (bar_rect.right() - controls_total_w).max(bar_rect.left());
        let settings_left = (controls_left - SETTINGS_BTN_W).max(bar_rect.left());
        let brand_left = bar_rect.left();
        let tabs_left = brand_left + 82.0;
        TitlebarLayout {
            brand_left,
            tabs_left,
            settings_left,
            controls_left,
        }
    }
}

/// Paint macOS-native top-left traffic-light window controls (Close, Minimize, Fullscreen/Zoom).
fn paint_macos_traffic_lights(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    painter: &Painter,
    bar_rect: Rect,
    is_maximized: bool,
    is_fullscreen: bool,
) {
    let cy = bar_rect.center().y;
    let close_center = pos2(bar_rect.left() + MACOS_TRAFFIC_FIRST_X, cy);
    let min_center = pos2(close_center.x + MACOS_TRAFFIC_STEP_X, cy);
    let max_center = pos2(min_center.x + MACOS_TRAFFIC_STEP_X, cy);

    let hit_size = vec2(15.0, 15.0);
    let cls_rect = Rect::from_center_size(close_center, hit_size);
    let min_rect = Rect::from_center_size(min_center, hit_size);
    let max_rect = Rect::from_center_size(max_center, hit_size);

    let cls_resp = ui.interact(cls_rect, Id::new("dax_win_close"), Sense::click());
    let min_resp = ui.interact(min_rect, Id::new("dax_win_min"), Sense::click());
    let max_resp = ui.interact(max_rect, Id::new("dax_win_max"), Sense::click());

    // macOS shows all three symbols simultaneously whenever the pointer hovers any button in the cluster
    let cluster_rect = Rect::from_min_max(
        pos2(cls_rect.left() - 2.0, cls_rect.top() - 2.0),
        pos2(max_rect.right() + 2.0, max_rect.bottom() + 2.0),
    );
    let group_hovered = cls_resp.hovered()
        || min_resp.hovered()
        || max_resp.hovered()
        || ctx.input(|i| {
            i.pointer
                .hover_pos()
                .is_some_and(|p| cluster_rect.contains(p))
        });

    let alt_held = ctx.input(|i| i.modifiers.alt);

    // 1. Close (Red #FF5F57)
    let red_fill = if cls_resp.is_pointer_button_down_on() {
        Color32::from_rgb(0xE0, 0x48, 0x40)
    } else {
        Color32::from_rgb(0xFF, 0x5F, 0x57)
    };
    painter.circle_filled(close_center, MACOS_TRAFFIC_RADIUS, red_fill);
    painter.circle_stroke(
        close_center,
        MACOS_TRAFFIC_RADIUS,
        Stroke::new(0.75_f32, Color32::from_rgb(0xE0, 0x44, 0x3E)),
    );
    if group_hovered {
        let d = 2.7;
        let glyph = Stroke::new(1.25_f32, Color32::from_rgb(0x4D, 0x00, 0x00));
        painter.line_segment(
            [
                pos2(close_center.x - d, close_center.y - d),
                pos2(close_center.x + d, close_center.y + d),
            ],
            glyph,
        );
        painter.line_segment(
            [
                pos2(close_center.x + d, close_center.y - d),
                pos2(close_center.x - d, close_center.y + d),
            ],
            glyph,
        );
    }

    // 2. Minimize (Yellow #FEBC2E)
    let yellow_fill = if min_resp.is_pointer_button_down_on() {
        Color32::from_rgb(0xDF, 0xA0, 0x20)
    } else {
        Color32::from_rgb(0xFE, 0xBC, 0x2E)
    };
    painter.circle_filled(min_center, MACOS_TRAFFIC_RADIUS, yellow_fill);
    painter.circle_stroke(
        min_center,
        MACOS_TRAFFIC_RADIUS,
        Stroke::new(0.75_f32, Color32::from_rgb(0xD8, 0x9E, 0x24)),
    );
    if group_hovered {
        let glyph = Stroke::new(1.3_f32, Color32::from_rgb(0x7A, 0x46, 0x00));
        painter.line_segment(
            [
                pos2(min_center.x - 3.1, min_center.y),
                pos2(min_center.x + 3.1, min_center.y),
            ],
            glyph,
        );
    }

    // 3. Fullscreen / Zoom (Green #28C840)
    let green_fill = if max_resp.is_pointer_button_down_on() {
        Color32::from_rgb(0x1E, 0xA8, 0x34)
    } else {
        Color32::from_rgb(0x28, 0xC8, 0x40)
    };
    painter.circle_filled(max_center, MACOS_TRAFFIC_RADIUS, green_fill);
    painter.circle_stroke(
        max_center,
        MACOS_TRAFFIC_RADIUS,
        Stroke::new(0.75_f32, Color32::from_rgb(0x1A, 0xAB, 0x29)),
    );
    if group_hovered {
        let ink = Color32::from_rgb(0x00, 0x65, 0x00);
        if alt_held {
            // Option+hover shows `+` (Zoom) just like native macOS
            let glyph = Stroke::new(1.25_f32, ink);
            painter.line_segment(
                [
                    pos2(max_center.x - 3.0, max_center.y),
                    pos2(max_center.x + 3.0, max_center.y),
                ],
                glyph,
            );
            painter.line_segment(
                [
                    pos2(max_center.x, max_center.y - 3.0),
                    pos2(max_center.x, max_center.y + 3.0),
                ],
                glyph,
            );
        } else {
            // Diagonal arrows (Fullscreen)
            let d = 2.6;
            let top_left = pos2(max_center.x - d, max_center.y - d);
            let bot_right = pos2(max_center.x + d, max_center.y + d);
            painter.add(Shape::convex_polygon(
                vec![
                    top_left,
                    pos2(top_left.x + 2.8, top_left.y),
                    pos2(top_left.x, top_left.y + 2.8),
                ],
                ink,
                Stroke::NONE,
            ));
            painter.add(Shape::convex_polygon(
                vec![
                    bot_right,
                    pos2(bot_right.x - 2.8, bot_right.y),
                    pos2(bot_right.x, bot_right.y - 2.8),
                ],
                ink,
                Stroke::NONE,
            ));
        }
    }

    if cls_resp.clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
    if min_resp.clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
    }
    if max_resp.clicked() {
        if alt_held {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_maximized));
        } else {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!is_fullscreen));
        }
    }
}

/// Render the custom integrated dark title/tab bar and optional profile selector popup.
#[allow(clippy::too_many_arguments)]
pub fn show_titlebar(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    tabs: &[TabHeader<'_>],
    profiles: &[ShellProfile],
    default_kind: ShellKind,
    profile_menu_open: &mut bool,
    settings_open: bool,
    is_maximized: bool,
    corner_radius: u8,
) -> TitlebarActions {
    let mut actions = TitlebarActions::default();

    let (bar_rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), TITLEBAR_HEIGHT),
        Sense::hover(),
    );
    let painter = ui.painter_at(bar_rect);

    // Titlebar background with rounded top corners when unmaximized
    let top_rounding = CornerRadius {
        nw: corner_radius,
        ne: corner_radius,
        sw: 0,
        se: 0,
    };
    painter.rect_filled(bar_rect, top_rounding, color32(theme::BG_TITLEBAR));

    let is_macos = cfg!(target_os = "macos");
    let is_fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
    let layout = compute_titlebar_layout(bar_rect, is_macos);

    // On macOS, render native top-left traffic lights (Close, Minimize, Fullscreen/Zoom)
    if is_macos {
        paint_macos_traffic_lights(ctx, ui, &painter, bar_rect, is_maximized, is_fullscreen);
    }

    // daX brand badge (also draggable to move window)
    paint_brand_badge(&painter, bar_rect, layout.brand_left);
    let brand_rect = Rect::from_min_max(
        pos2(layout.brand_left, bar_rect.top()),
        pos2(
            (layout.brand_left + 78.0).min(bar_rect.right()),
            bar_rect.bottom(),
        ),
    );
    let brand_resp = ui.interact(
        brand_rect,
        Id::new("dax_brand_drag"),
        Sense::click_and_drag(),
    );
    if brand_resp.double_clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_maximized));
    } else if brand_resp.drag_started_by(PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }

    // Bottom subtle separator line (drawn before active tab so active tab sits seamlessly on top)
    painter.line_segment(
        [
            pos2(bar_rect.left(), bar_rect.bottom() - 0.5),
            pos2(bar_rect.right(), bar_rect.bottom() - 0.5),
        ],
        Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
    );

    let controls_left = layout.controls_left;
    let settings_left = layout.settings_left;

    // Reserve space for `+` and `v` buttons plus minimum draggable gap
    let new_btn_group_w = 56.0;
    let min_drag_gap = 48.0;
    let tabs_left = layout.tabs_left;
    let tab_gap = 2.0;
    let max_tabs_area_w = (settings_left - tabs_left - new_btn_group_w - min_drag_gap).max(48.0);
    let tab_count = tabs.len().max(1);
    let total_gaps = tab_gap * tab_count.saturating_sub(1) as f32;
    let raw_tab_w = (max_tabs_area_w - total_gaps) / tab_count as f32;
    let tab_w = raw_tab_w.clamp(44.0, 210.0);
    let tab_top = bar_rect.top() + 5.0;
    let tab_bottom = bar_rect.bottom();

    let mut cursor_x = tabs_left;
    let tab_rounding = CornerRadius {
        nw: 6,
        ne: 6,
        sw: 0,
        se: 0,
    };

    for (idx, tab) in tabs.iter().enumerate() {
        let tab_rect =
            Rect::from_min_max(pos2(cursor_x, tab_top), pos2(cursor_x + tab_w, tab_bottom));
        let close_rect = Rect::from_center_size(
            pos2(tab_rect.right() - 16.0, tab_rect.center().y),
            vec2(20.0, 20.0),
        );

        // Register tab_resp BEFORE close_resp so close_resp sits on top in egui hit-testing.
        let tab_resp = ui.interact(tab_rect, Id::new(("dax_tab", tab.id)), Sense::click());
        let close_resp = ui.interact(
            close_rect,
            Id::new(("dax_tab_close", tab.id)),
            Sense::click(),
        );

        let bg = if tab.active {
            color32(theme::BG_TAB_ACTIVE)
        } else if tab_resp.hovered() || close_resp.hovered() {
            color32(theme::BG_TAB_HOVER)
        } else {
            Color32::TRANSPARENT
        };

        if bg != Color32::TRANSPARENT {
            painter.rect_filled(tab_rect, tab_rounding, bg);
        }

        if tab.active {
            // Subtle top/side accent border on active tab for depth
            painter.rect_stroke(
                Rect::from_min_max(
                    tab_rect.min,
                    pos2(tab_rect.right(), tab_rect.bottom() + 2.0),
                ),
                tab_rounding,
                Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
                StrokeKind::Inside,
            );
            // Cover the bottom separator line directly under the active tab
            painter.line_segment(
                [
                    pos2(tab_rect.left() + 1.0, bar_rect.bottom() - 0.5),
                    pos2(tab_rect.right() - 1.0, bar_rect.bottom() - 0.5),
                ],
                Stroke::new(1.5_f32, color32(theme::BG_TAB_ACTIVE)),
            );
        } else {
            // Subtle divider between adjacent inactive tabs
            let next_is_active = tabs.get(idx + 1).is_some_and(|t| t.active);
            if !next_is_active && idx + 1 < tabs.len() {
                painter.line_segment(
                    [
                        pos2(tab_rect.right() - 0.5, tab_top + 8.0),
                        pos2(tab_rect.right() - 0.5, tab_bottom - 8.0),
                    ],
                    Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
                );
            }
        }

        // Tab badge icon (shell or Markdown document)
        let icon_center = pos2(tab_rect.left() + 16.0, tab_rect.center().y);
        match tab.icon {
            TabIcon::Shell(kind) => paint_shell_icon(&painter, icon_center, kind),
            TabIcon::Markdown => paint_markdown_icon(&painter, icon_center),
        }

        // Tab title (clipped inside the space between icon and close button)
        let text_rect = Rect::from_min_max(
            pos2(tab_rect.left() + 29.0, tab_rect.top()),
            pos2(close_rect.left() - 4.0, tab_rect.bottom()),
        );
        let text_color = if tab.active {
            color32(theme::FG_DEFAULT)
        } else {
            color32(theme::FG_MUTED)
        };
        let title_painter = ui.painter_at(text_rect);
        title_painter.text(
            pos2(text_rect.left(), text_rect.center().y),
            Align2::LEFT_CENTER,
            tab.title,
            FontId::proportional(12.5),
            text_color,
        );

        // Close `×` button
        if close_resp.hovered() {
            painter.rect_filled(
                close_rect,
                CornerRadius::same(4),
                Color32::from_rgba_unmultiplied(255, 255, 255, 22),
            );
        }
        let x_color = if close_resp.hovered() {
            Color32::WHITE
        } else {
            color32(theme::FG_MUTED)
        };
        let xc = close_rect.center();
        let xd = 3.6;
        let x_stroke = Stroke::new(1.25_f32, x_color);
        painter.line_segment(
            [pos2(xc.x - xd, xc.y - xd), pos2(xc.x + xd, xc.y + xd)],
            x_stroke,
        );
        painter.line_segment(
            [pos2(xc.x + xd, xc.y - xd), pos2(xc.x - xd, xc.y + xd)],
            x_stroke,
        );

        if close_resp.clicked() || tab_resp.middle_clicked() {
            actions.close_tab = Some(idx);
        } else if tab_resp.clicked() {
            actions.activate_tab = Some(idx);
        }

        cursor_x += tab_w + 2.0;
    }

    // `+` (new default tab) and `v` (profile menu dropdown) buttons
    let btn_y_center = bar_rect.center().y + 1.0;
    let plus_rect =
        Rect::from_min_size(pos2(cursor_x + 4.0, btn_y_center - 13.0), vec2(27.0, 26.0));
    let drop_rect = Rect::from_min_size(
        pos2(plus_rect.right() + 1.0, btn_y_center - 13.0),
        vec2(23.0, 26.0),
    );

    let plus_resp = ui.interact(plus_rect, Id::new("dax_new_tab_btn"), Sense::click());
    let drop_resp = ui.interact(drop_rect, Id::new("dax_profile_drop_btn"), Sense::click());

    if plus_resp.hovered() {
        painter.rect_filled(
            plus_rect,
            CornerRadius {
                nw: 4,
                ne: 0,
                sw: 4,
                se: 0,
            },
            color32(theme::BG_TAB_HOVER),
        );
    }
    let plus_c = plus_rect.center();
    let plus_fg = if plus_resp.hovered() {
        Color32::WHITE
    } else {
        color32(theme::FG_DEFAULT)
    };
    painter.line_segment(
        [
            pos2(plus_c.x - 4.5, plus_c.y),
            pos2(plus_c.x + 4.5, plus_c.y),
        ],
        Stroke::new(1.4_f32, plus_fg),
    );
    painter.line_segment(
        [
            pos2(plus_c.x, plus_c.y - 4.5),
            pos2(plus_c.x, plus_c.y + 4.5),
        ],
        Stroke::new(1.4_f32, plus_fg),
    );

    // Subtle divider between `+` and `v`
    painter.line_segment(
        [
            pos2(plus_rect.right() + 0.5, plus_rect.top() + 5.0),
            pos2(plus_rect.right() + 0.5, plus_rect.bottom() - 5.0),
        ],
        Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
    );

    if drop_resp.hovered() || *profile_menu_open {
        painter.rect_filled(
            drop_rect,
            CornerRadius {
                nw: 0,
                ne: 4,
                sw: 0,
                se: 4,
            },
            color32(theme::BG_TAB_HOVER),
        );
    }
    let dc = drop_rect.center();
    let drop_fg = if drop_resp.hovered() || *profile_menu_open {
        Color32::WHITE
    } else {
        color32(theme::FG_MUTED)
    };
    painter.line_segment(
        [pos2(dc.x - 3.6, dc.y - 1.5), pos2(dc.x, dc.y + 2.3)],
        Stroke::new(1.35_f32, drop_fg),
    );
    painter.line_segment(
        [pos2(dc.x + 3.6, dc.y - 1.5), pos2(dc.x, dc.y + 2.3)],
        Stroke::new(1.35_f32, drop_fg),
    );

    if plus_resp.clicked() {
        actions.new_tab_default = true;
        *profile_menu_open = false;
    }
    if drop_resp.clicked() {
        *profile_menu_open = !*profile_menu_open;
    }

    // Draggable empty titlebar strip
    let drag_left = (drop_rect.right() + 4.0).min(settings_left);
    if settings_left > drag_left {
        let drag_rect = Rect::from_min_max(
            pos2(drag_left, bar_rect.top()),
            pos2(settings_left, bar_rect.bottom()),
        );
        let drag_resp = ui.interact(
            drag_rect,
            Id::new("dax_titlebar_drag"),
            Sense::click_and_drag(),
        );
        if drag_resp.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_maximized));
        } else if drag_resp.drag_started_by(PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
    }

    // Settings gear button right before window controls
    let settings_btn_rect = Rect::from_center_size(
        pos2(settings_left + SETTINGS_BTN_W * 0.5, bar_rect.center().y),
        vec2(28.0, 26.0),
    );
    let settings_resp = ui.interact(
        settings_btn_rect,
        Id::new("dax_titlebar_settings_btn"),
        Sense::click(),
    );
    if settings_resp.hovered() || settings_open {
        painter.rect_filled(
            settings_btn_rect,
            CornerRadius::same(5),
            if settings_open {
                color32(theme::BG_TAB_ACTIVE)
            } else {
                color32(theme::BG_TAB_HOVER)
            },
        );
    }
    let gear_fg = if settings_open {
        color32(theme::DAX_ACCENT_BLUE)
    } else if settings_resp.hovered() {
        Color32::WHITE
    } else {
        color32(theme::FG_MUTED)
    };
    paint_gear_icon(&painter, settings_btn_rect.center(), 6.2, gear_fg);
    if settings_resp.clicked() {
        actions.open_settings = true;
        *profile_menu_open = false;
    }

    // On Windows/Linux, render right-side divider + Minimize, Maximize/Restore, Close buttons
    if !is_macos {
        // Subtle divider between Settings gear and window controls
        painter.line_segment(
            [
                pos2(controls_left - 0.5, bar_rect.top() + 10.0),
                pos2(controls_left - 0.5, bar_rect.bottom() - 10.0),
            ],
            Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
        );

        // Window control buttons on the far right: Minimize, Maximize/Restore, Close
        let min_rect = Rect::from_min_size(
            pos2(controls_left, bar_rect.top()),
            vec2(WINDOW_CTRL_W, TITLEBAR_HEIGHT),
        );
        let max_rect = Rect::from_min_size(
            pos2(min_rect.right(), bar_rect.top()),
            vec2(WINDOW_CTRL_W, TITLEBAR_HEIGHT),
        );
        let cls_rect = Rect::from_min_size(
            pos2(max_rect.right(), bar_rect.top()),
            vec2(WINDOW_CTRL_W, TITLEBAR_HEIGHT),
        );

        let min_resp = ui.interact(min_rect, Id::new("dax_win_min"), Sense::click());
        let max_resp = ui.interact(max_rect, Id::new("dax_win_max"), Sense::click());
        let cls_resp = ui.interact(cls_rect, Id::new("dax_win_close"), Sense::click());

        // Minimize (`─`)
        if min_resp.hovered() {
            painter.rect_filled(min_rect, CornerRadius::ZERO, color32(theme::BG_TAB_HOVER));
        }
        let mc = min_rect.center();
        painter.line_segment(
            [pos2(mc.x - 5.0, mc.y), pos2(mc.x + 5.0, mc.y)],
            Stroke::new(1.2_f32, color32(theme::FG_DEFAULT)),
        );
        if min_resp.clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }

        // Maximize / Restore (`□`)
        if max_resp.hovered() {
            painter.rect_filled(max_rect, CornerRadius::ZERO, color32(theme::BG_TAB_HOVER));
        }
        let xc = max_rect.center();
        let max_stroke = Stroke::new(1.15_f32, color32(theme::FG_DEFAULT));
        if is_maximized {
            // Overlapping restore squares
            let front = Rect::from_center_size(pos2(xc.x - 1.2, xc.y + 1.2), vec2(8.0, 8.0));
            painter.rect_stroke(front, CornerRadius::ZERO, max_stroke, StrokeKind::Middle);
            painter.line_segment(
                [pos2(xc.x - 2.2, xc.y - 4.8), pos2(xc.x + 4.8, xc.y - 4.8)],
                max_stroke,
            );
            painter.line_segment(
                [pos2(xc.x + 4.8, xc.y - 4.8), pos2(xc.x + 4.8, xc.y + 2.2)],
                max_stroke,
            );
        } else {
            let sq = Rect::from_center_size(xc, vec2(9.2, 9.2));
            painter.rect_stroke(sq, CornerRadius::ZERO, max_stroke, StrokeKind::Middle);
        }
        if max_resp.clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_maximized));
        }

        // Close (`×` with red hover clipped to the top-right window corner on Windows/Linux)
        if cls_resp.hovered() {
            painter.rect_filled(
                cls_rect,
                CornerRadius {
                    nw: 0,
                    ne: corner_radius,
                    sw: 0,
                    se: 0,
                },
                Color32::from_rgb(0xC4, 0x2B, 0x1C),
            );
        }
        let cc = cls_rect.center();
        let cd = 4.6;
        let close_fg = if cls_resp.hovered() {
            Color32::WHITE
        } else {
            color32(theme::FG_DEFAULT)
        };
        let close_stroke = Stroke::new(1.25_f32, close_fg);
        painter.line_segment(
            [pos2(cc.x - cd, cc.y - cd), pos2(cc.x + cd, cc.y + cd)],
            close_stroke,
        );
        painter.line_segment(
            [pos2(cc.x + cd, cc.y - cd), pos2(cc.x - cd, cc.y + cd)],
            close_stroke,
        );
        if cls_resp.clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    // Profile selector dropdown popup menu
    if *profile_menu_open {
        let menu_width = 216.0;
        let clamped_x = plus_rect
            .left()
            .min((bar_rect.right() - menu_width - 14.0).max(bar_rect.left() + 4.0));
        let menu_pos = pos2(clamped_x, bar_rect.bottom() + 4.0);
        let visible_profiles: Vec<&ShellProfile> = {
            let avail: Vec<&ShellProfile> = profiles.iter().filter(|p| p.available).collect();
            if avail.is_empty() {
                profiles.iter().collect()
            } else {
                avail
            }
        };

        let area_resp = Area::new(Id::new("dax_profile_popup"))
            .order(Order::Foreground)
            .fixed_pos(menu_pos)
            .show(ctx, |ui| {
                let frame = egui::Frame::NONE
                    .fill(color32(theme::BG_TITLEBAR))
                    .stroke(Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(5));

                frame.show(ui, |ui| {
                    ui.set_min_width(menu_width);
                    for profile in &visible_profiles {
                        let (row_rect, row_resp) =
                            ui.allocate_exact_size(vec2(menu_width, 30.0), Sense::click());
                        let p = ui.painter_at(row_rect);
                        if row_resp.hovered() {
                            p.rect_filled(
                                row_rect,
                                CornerRadius::same(4),
                                color32(theme::BG_TAB_HOVER),
                            );
                        }
                        paint_shell_icon(
                            &p,
                            pos2(row_rect.left() + 14.0, row_rect.center().y),
                            profile.kind,
                        );
                        let label = if profile.name.is_empty() {
                            profile.kind.display_name()
                        } else {
                            profile.name.as_str()
                        };
                        p.text(
                            pos2(row_rect.left() + 30.0, row_rect.center().y),
                            Align2::LEFT_CENTER,
                            label,
                            FontId::proportional(13.0),
                            color32(theme::FG_DEFAULT),
                        );

                        if profile.kind == default_kind {
                            p.text(
                                pos2(row_rect.right() - 8.0, row_rect.center().y),
                                Align2::RIGHT_CENTER,
                                "Default",
                                FontId::proportional(10.5),
                                color32(theme::DAX_ACCENT_BLUE),
                            );
                        }

                        if row_resp.clicked() {
                            actions.new_tab_profile = Some((*profile).clone());
                            *profile_menu_open = false;
                        }
                    }

                    // Divider before Markdown & Settings items
                    let (div_rect, _) =
                        ui.allocate_exact_size(vec2(menu_width, 9.0), Sense::hover());
                    ui.painter().line_segment(
                        [
                            pos2(div_rect.left() + 6.0, div_rect.center().y),
                            pos2(div_rect.right() - 6.0, div_rect.center().y),
                        ],
                        Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
                    );

                    // Open Markdown file row
                    let (md_rect, md_resp) =
                        ui.allocate_exact_size(vec2(menu_width, 30.0), Sense::click());
                    let mp = ui.painter_at(md_rect);
                    if md_resp.hovered() {
                        mp.rect_filled(
                            md_rect,
                            CornerRadius::same(4),
                            color32(theme::BG_TAB_HOVER),
                        );
                    }
                    paint_markdown_icon(&mp, pos2(md_rect.left() + 14.0, md_rect.center().y));
                    mp.text(
                        pos2(md_rect.left() + 30.0, md_rect.center().y),
                        Align2::LEFT_CENTER,
                        "Open Markdown…",
                        FontId::proportional(13.0),
                        color32(theme::FG_DEFAULT),
                    );
                    let open_hint = if cfg!(target_os = "macos") {
                        "Cmd+O"
                    } else {
                        "Ctrl+O"
                    };
                    mp.text(
                        pos2(md_rect.right() - 8.0, md_rect.center().y),
                        Align2::RIGHT_CENTER,
                        open_hint,
                        FontId::proportional(11.0),
                        color32(theme::FG_MUTED),
                    );
                    if md_resp.clicked() {
                        actions.open_markdown = true;
                        *profile_menu_open = false;
                    }

                    // Settings row
                    let (set_rect, set_resp) =
                        ui.allocate_exact_size(vec2(menu_width, 30.0), Sense::click());
                    let sp = ui.painter_at(set_rect);
                    if set_resp.hovered() {
                        sp.rect_filled(
                            set_rect,
                            CornerRadius::same(4),
                            color32(theme::BG_TAB_HOVER),
                        );
                    }
                    paint_gear_icon(
                        &sp,
                        pos2(set_rect.left() + 14.0, set_rect.center().y),
                        5.6,
                        if set_resp.hovered() {
                            Color32::WHITE
                        } else {
                            color32(theme::FG_MUTED)
                        },
                    );
                    sp.text(
                        pos2(set_rect.left() + 30.0, set_rect.center().y),
                        Align2::LEFT_CENTER,
                        "Settings",
                        FontId::proportional(13.0),
                        color32(theme::FG_DEFAULT),
                    );
                    let shortcut_hint = if cfg!(target_os = "macos") {
                        "Cmd+,"
                    } else {
                        "Ctrl+,"
                    };
                    sp.text(
                        pos2(set_rect.right() - 8.0, set_rect.center().y),
                        Align2::RIGHT_CENTER,
                        shortcut_hint,
                        FontId::proportional(11.0),
                        color32(theme::FG_MUTED),
                    );
                    if set_resp.clicked() {
                        actions.open_settings = true;
                        *profile_menu_open = false;
                    }
                });
            });

        // Close popup if Escape pressed or user clicked outside both popup and toggle button
        let clicked_outside = ctx.input(|i| {
            i.key_pressed(egui::Key::Escape)
                || (i.pointer.primary_clicked()
                    && i.pointer.interact_pos().is_some_and(|pos| {
                        !area_resp.response.rect.contains(pos) && !drop_rect.contains(pos)
                    }))
        });
        if clicked_outside {
            *profile_menu_open = false;
        }
    }

    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titlebar_layout_places_controls_left_on_macos_and_right_on_windows() {
        let bar = Rect::from_min_size(pos2(0.0, 0.0), vec2(1120.0, TITLEBAR_HEIGHT));

        let mac = compute_titlebar_layout(bar, true);
        assert_eq!(mac.brand_left, MACOS_TRAFFIC_CLUSTER_W);
        assert!(mac.tabs_left > mac.brand_left);
        assert_eq!(mac.controls_left, bar.right());
        assert!(mac.settings_left > bar.right() - 50.0);

        let win = compute_titlebar_layout(bar, false);
        assert_eq!(win.brand_left, 0.0);
        assert_eq!(win.controls_left, bar.right() - WINDOW_CTRL_W * 3.0);
        assert_eq!(win.settings_left, win.controls_left - SETTINGS_BTN_W);
    }
}
