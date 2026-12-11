//! Native dark-themed Settings modal overlay (cross-platform for Windows, macOS, and Linux).

use std::path::Path;

use eframe::egui::{
    self, pos2, vec2, Align2, Area, Color32, CornerRadius, FontFamily, FontId, Id, Margin, Order,
    Pos2, Rect, Sense, Stroke, StrokeKind,
};

use crate::types::{theme, ShellKind, ShellProfile};
use crate::ui::pills::color32;
use crate::ui::titlebar::{paint_gear_icon, paint_shell_icon};

/// Inline save/feedback status displayed inside the Settings modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsStatus {
    Saved(String),
    Error(String),
}

/// Actions emitted by the Settings modal in a single frame.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SettingsActions {
    /// User chose a specific shell as default (`Some(Some(kind))`) or reset to OS auto (`Some(None)`).
    pub set_default_shell: Option<Option<ShellKind>>,
    /// User requested closing the Settings modal.
    pub close: bool,
    /// User clicked "Open New Tab" to immediately launch the chosen default shell.
    pub open_new_tab: bool,
}

/// Render the centered Settings modal dialog with dimmed backdrop.
#[allow(clippy::too_many_arguments)]
pub fn show_settings_modal(
    ctx: &egui::Context,
    profiles: &[ShellProfile],
    configured_shell: Option<ShellKind>,
    effective_default_kind: ShellKind,
    config_path: &Path,
    status: Option<&SettingsStatus>,
    corner_radius: u8,
) -> SettingsActions {
    let mut actions = SettingsActions::default();
    let screen = ctx.screen_rect();

    // 1. Translucent backdrop dimmer over the entire window
    let backdrop_resp = Area::new(Id::new("dax_settings_backdrop"))
        .order(Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(corner_radius),
                Color32::from_rgba_unmultiplied(6, 8, 13, 168),
            );
            resp
        });

    // 2. Centered dark modal card
    let card_width = (screen.width() - 48.0).clamp(320.0, 468.0);
    let card_resp = Area::new(Id::new("dax_settings_modal"))
        .order(Order::Foreground)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 8.0))
        .show(ctx, |ui| {
            let frame = egui::Frame::NONE
                .fill(color32(theme::BG_TITLEBAR))
                .stroke(Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)))
                .corner_radius(CornerRadius::same(12))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 10],
                    blur: 28,
                    spread: 0,
                    color: Color32::from_rgba_unmultiplied(0, 0, 0, 150),
                })
                .inner_margin(Margin::ZERO);

            frame.show(ui, |ui| {
                ui.set_width(card_width);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

                // --- Modal header ---
                let (hdr_rect, _) = ui.allocate_exact_size(vec2(card_width, 46.0), Sense::hover());
                let hp = ui.painter_at(hdr_rect);
                hp.rect_filled(
                    hdr_rect,
                    CornerRadius {
                        nw: 12,
                        ne: 12,
                        sw: 0,
                        se: 0,
                    },
                    color32(theme::BG_MAIN),
                );
                paint_gear_icon(
                    &hp,
                    pos2(hdr_rect.left() + 24.0, hdr_rect.center().y),
                    7.0,
                    color32(theme::DAX_ACCENT_BLUE),
                );
                hp.text(
                    pos2(hdr_rect.left() + 40.0, hdr_rect.center().y),
                    Align2::LEFT_CENTER,
                    "Settings",
                    FontId::new(15.0, FontFamily::Proportional),
                    color32(theme::FG_DEFAULT),
                );

                // Subtle close `×` button on header right
                let close_rect = Rect::from_center_size(
                    pos2(hdr_rect.right() - 22.0, hdr_rect.center().y),
                    vec2(26.0, 26.0),
                );
                let close_resp =
                    ui.interact(close_rect, Id::new("dax_settings_close_x"), Sense::click());
                if close_resp.hovered() {
                    hp.rect_filled(
                        close_rect,
                        CornerRadius::same(6),
                        color32(theme::BG_TAB_HOVER),
                    );
                }
                let xc = close_rect.center();
                let xd = 4.2;
                let x_fg = if close_resp.hovered() {
                    Color32::WHITE
                } else {
                    color32(theme::FG_MUTED)
                };
                let x_stroke = Stroke::new(1.3_f32, x_fg);
                hp.line_segment(
                    [pos2(xc.x - xd, xc.y - xd), pos2(xc.x + xd, xc.y + xd)],
                    x_stroke,
                );
                hp.line_segment(
                    [pos2(xc.x + xd, xc.y - xd), pos2(xc.x - xd, xc.y + xd)],
                    x_stroke,
                );
                if close_resp.clicked() {
                    actions.close = true;
                }

                // Header bottom divider
                hp.line_segment(
                    [
                        pos2(hdr_rect.left(), hdr_rect.bottom() - 0.5),
                        pos2(hdr_rect.right(), hdr_rect.bottom() - 0.5),
                    ],
                    Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
                );

                // --- Modal body ---
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(18, 14))
                    .show(ui, |ui| {
                        let inner_w = (card_width - 36.0).max(200.0);
                        ui.set_width(inner_w);

                        // Section header row: "Default Shell" + optional "Reset to auto"
                        let (sec_rect, _) =
                            ui.allocate_exact_size(vec2(inner_w, 22.0), Sense::hover());
                        let sp = ui.painter_at(sec_rect);
                        sp.text(
                            pos2(sec_rect.left(), sec_rect.center().y),
                            Align2::LEFT_CENTER,
                            "Default Shell",
                            FontId::new(13.5, FontFamily::Proportional),
                            color32(theme::FG_DEFAULT),
                        );

                        if configured_shell.is_some() {
                            let reset_rect = Rect::from_min_max(
                                pos2(sec_rect.right() - 104.0, sec_rect.top()),
                                pos2(sec_rect.right(), sec_rect.bottom()),
                            );
                            let reset_resp = ui.interact(
                                reset_rect,
                                Id::new("dax_settings_reset_auto"),
                                Sense::click(),
                            );
                            let reset_fg = if reset_resp.hovered() {
                                Color32::WHITE
                            } else {
                                color32(theme::DAX_ACCENT_BLUE)
                            };
                            sp.text(
                                pos2(reset_rect.right(), reset_rect.center().y),
                                Align2::RIGHT_CENTER,
                                "Reset to auto",
                                FontId::new(11.5, FontFamily::Proportional),
                                reset_fg,
                            );
                            if reset_resp.clicked() {
                                actions.set_default_shell = Some(None);
                            }
                        }

                        // Subtitle
                        let (sub_rect, _) =
                            ui.allocate_exact_size(vec2(inner_w, 20.0), Sense::hover());
                        ui.painter_at(sub_rect).text(
                            pos2(sub_rect.left(), sub_rect.top() + 2.0),
                            Align2::LEFT_TOP,
                            "Shell launched on startup and when creating a new tab.",
                            FontId::new(12.0, FontFamily::Proportional),
                            color32(theme::FG_MUTED),
                        );

                        ui.add_space(10.0);

                        // Shell profile option cards
                        for (idx, profile) in profiles.iter().enumerate() {
                            if idx > 0 {
                                ui.add_space(7.0);
                            }
                            let selected = profile.kind == effective_default_kind;
                            let sense = if profile.available {
                                Sense::click()
                            } else {
                                Sense::hover()
                            };
                            let (row_rect, row_resp) =
                                ui.allocate_exact_size(vec2(inner_w, 50.0), sense);
                            let p = ui.painter_at(row_rect);

                            let fill = if selected {
                                color32(theme::BG_TAB_ACTIVE)
                            } else if profile.available && row_resp.hovered() {
                                color32(theme::BG_TAB_HOVER)
                            } else {
                                color32(theme::BG_MAIN)
                            };
                            let border = if selected {
                                Stroke::new(1.5_f32, color32(theme::DAX_ACCENT_BLUE))
                            } else {
                                Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE))
                            };
                            p.rect_filled(row_rect, CornerRadius::same(8), fill);
                            p.rect_stroke(
                                row_rect,
                                CornerRadius::same(8),
                                border,
                                StrokeKind::Inside,
                            );

                            // Icon badge
                            let icon_center = pos2(row_rect.left() + 25.0, row_rect.center().y);
                            let icon_box = Rect::from_center_size(icon_center, vec2(28.0, 28.0));
                            p.rect_filled(
                                icon_box,
                                CornerRadius::same(6),
                                color32(theme::BG_TITLEBAR),
                            );
                            paint_shell_icon(&p, icon_center, profile.kind);

                            // Profile name & executable path
                            let text_left = row_rect.left() + 48.0;
                            let right_reserve = if selected {
                                102.0
                            } else if !profile.available {
                                94.0
                            } else {
                                36.0
                            };
                            let text_clip = Rect::from_min_max(
                                pos2(text_left, row_rect.top() + 4.0),
                                pos2(
                                    (row_rect.right() - right_reserve).max(text_left + 40.0),
                                    row_rect.bottom() - 4.0,
                                ),
                            );
                            let tp = ui.painter_at(text_clip);
                            let name_color = if profile.available {
                                color32(theme::FG_DEFAULT)
                            } else {
                                Color32::from_rgba_unmultiplied(
                                    theme::FG_MUTED.r,
                                    theme::FG_MUTED.g,
                                    theme::FG_MUTED.b,
                                    160,
                                )
                            };
                            let label = if profile.name.is_empty() {
                                profile.kind.display_name()
                            } else {
                                profile.name.as_str()
                            };
                            tp.text(
                                pos2(text_left, row_rect.top() + 16.0),
                                Align2::LEFT_CENTER,
                                label,
                                FontId::new(13.5, FontFamily::Proportional),
                                name_color,
                            );

                            let subtitle_text = if profile.available {
                                compact_path(&profile.executable, 46)
                            } else {
                                "Not found on this system".to_owned()
                            };
                            tp.text(
                                pos2(text_left, row_rect.bottom() - 15.0),
                                Align2::LEFT_CENTER,
                                subtitle_text,
                                FontId::new(11.0, FontFamily::Monospace),
                                color32(theme::FG_MUTED),
                            );

                            // Right indicator: badge + radio circle or "Not installed"
                            let radio_center = pos2(row_rect.right() - 20.0, row_rect.center().y);
                            if profile.available {
                                if selected {
                                    let badge_label = if configured_shell.is_some() {
                                        "Default"
                                    } else {
                                        "Auto"
                                    };
                                    let badge_rect = Rect::from_center_size(
                                        pos2(radio_center.x - 42.0, row_rect.center().y),
                                        vec2(52.0, 20.0),
                                    );
                                    p.rect_filled(
                                        badge_rect,
                                        CornerRadius::same(10),
                                        Color32::from_rgba_unmultiplied(0xFF, 0x78, 0x49, 38),
                                    );
                                    p.text(
                                        badge_rect.center(),
                                        Align2::CENTER_CENTER,
                                        badge_label,
                                        FontId::new(10.5, FontFamily::Proportional),
                                        color32(theme::DAX_ACCENT_BLUE),
                                    );
                                    paint_radio(&p, radio_center, true);
                                } else {
                                    paint_radio(&p, radio_center, false);
                                }

                                if row_resp.clicked() {
                                    actions.set_default_shell = Some(Some(profile.kind));
                                }
                            } else {
                                let badge_rect = Rect::from_center_size(
                                    pos2(row_rect.right() - 48.0, row_rect.center().y),
                                    vec2(76.0, 20.0),
                                );
                                p.rect_filled(
                                    badge_rect,
                                    CornerRadius::same(10),
                                    color32(theme::BG_TITLEBAR),
                                );
                                p.text(
                                    badge_rect.center(),
                                    Align2::CENTER_CENTER,
                                    "Not installed",
                                    FontId::new(10.0, FontFamily::Proportional),
                                    color32(theme::FG_MUTED),
                                );
                            }
                        }

                        ui.add_space(12.0);

                        // Status / config file path line
                        let (status_rect, _) =
                            ui.allocate_exact_size(vec2(inner_w, 18.0), Sense::hover());
                        let stp = ui.painter_at(status_rect);
                        let (status_text, status_color) = match status {
                            Some(SettingsStatus::Saved(msg)) => {
                                (msg.clone(), color32(theme::ANSI_16[2]))
                            }
                            Some(SettingsStatus::Error(err)) => {
                                (err.clone(), color32(theme::PILL_CHEVRON_ERR))
                            }
                            None => (
                                format!(
                                    "Config: {}",
                                    compact_path(&config_path.to_string_lossy(), 54)
                                ),
                                color32(theme::FG_MUTED),
                            ),
                        };
                        stp.text(
                            pos2(status_rect.left(), status_rect.center().y),
                            Align2::LEFT_CENTER,
                            status_text,
                            FontId::new(11.0, FontFamily::Proportional),
                            status_color,
                        );
                    });

                // --- Modal footer ---
                let (ftr_rect, _) = ui.allocate_exact_size(vec2(card_width, 50.0), Sense::hover());
                let fp = ui.painter_at(ftr_rect);
                fp.rect_filled(
                    ftr_rect,
                    CornerRadius {
                        nw: 0,
                        ne: 0,
                        sw: 12,
                        se: 12,
                    },
                    color32(theme::BG_MAIN),
                );
                fp.line_segment(
                    [
                        pos2(ftr_rect.left(), ftr_rect.top() + 0.5),
                        pos2(ftr_rect.right(), ftr_rect.top() + 0.5),
                    ],
                    Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
                );

                // Shortcut hint on bottom-left
                let hint = if cfg!(target_os = "macos") {
                    "Cmd+, toggle  •  Esc close"
                } else {
                    "Ctrl+, toggle  •  Esc close"
                };
                fp.text(
                    pos2(ftr_rect.left() + 18.0, ftr_rect.center().y),
                    Align2::LEFT_CENTER,
                    hint,
                    FontId::new(11.0, FontFamily::Proportional),
                    color32(theme::FG_MUTED),
                );

                // Right buttons: "New Tab" + "Done"
                let done_rect = Rect::from_min_size(
                    pos2(ftr_rect.right() - 18.0 - 74.0, ftr_rect.center().y - 14.0),
                    vec2(74.0, 28.0),
                );
                let new_tab_rect = Rect::from_min_size(
                    pos2(done_rect.left() - 8.0 - 94.0, ftr_rect.center().y - 14.0),
                    vec2(94.0, 28.0),
                );

                let new_tab_resp = ui.interact(
                    new_tab_rect,
                    Id::new("dax_settings_open_new_tab"),
                    Sense::click(),
                );
                let done_resp =
                    ui.interact(done_rect, Id::new("dax_settings_done_btn"), Sense::click());

                fp.rect_filled(
                    new_tab_rect,
                    CornerRadius::same(6),
                    if new_tab_resp.hovered() {
                        color32(theme::BG_TAB_HOVER)
                    } else {
                        color32(theme::BG_TAB_ACTIVE)
                    },
                );
                fp.rect_stroke(
                    new_tab_rect,
                    CornerRadius::same(6),
                    Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
                    StrokeKind::Inside,
                );
                fp.text(
                    new_tab_rect.center(),
                    Align2::CENTER_CENTER,
                    "New Tab",
                    FontId::new(12.5, FontFamily::Proportional),
                    color32(theme::FG_DEFAULT),
                );

                let done_bg = if done_resp.hovered() {
                    Color32::from_rgb(0xFF, 0x8E, 0x66)
                } else {
                    color32(theme::DAX_ACCENT_BLUE)
                };
                fp.rect_filled(done_rect, CornerRadius::same(6), done_bg);
                fp.text(
                    done_rect.center(),
                    Align2::CENTER_CENTER,
                    "Done",
                    FontId::new(12.5, FontFamily::Proportional),
                    color32(theme::TEXT_ON_ACCENT),
                );

                if new_tab_resp.clicked() {
                    actions.open_new_tab = true;
                    actions.close = true;
                }
                if done_resp.clicked() {
                    actions.close = true;
                }
            });
        });

    // Clicking backdrop outside the card closes Settings
    if backdrop_resp.inner.clicked() {
        let clicked_inside_card = ctx.input(|i| {
            i.pointer
                .interact_pos()
                .is_some_and(|pos| card_resp.response.rect.contains(pos))
        });
        if !clicked_inside_card {
            actions.close = true;
        }
    }

    actions
}

fn paint_radio(painter: &egui::Painter, center: Pos2, selected: bool) {
    if selected {
        painter.circle_stroke(
            center,
            7.0,
            Stroke::new(1.6_f32, color32(theme::DAX_ACCENT_BLUE)),
        );
        painter.circle_filled(center, 3.6, color32(theme::DAX_ACCENT_BLUE));
    } else {
        painter.circle_stroke(
            center,
            7.0,
            Stroke::new(1.3_f32, color32(theme::BORDER_SUBTLE)),
        );
    }
}

/// Shorten long file paths from the middle so executable/config paths fit cleanly in one line.
fn compact_path(path: &str, max_chars: usize) -> String {
    let chars: Vec<char> = path.chars().collect();
    if chars.len() <= max_chars || max_chars < 10 {
        return path.to_owned();
    }
    let head = (max_chars - 3) / 3;
    let tail = max_chars - 3 - head;
    let start: String = chars[..head].iter().collect();
    let end: String = chars[chars.len() - tail..].iter().collect();
    format!("{start}...{end}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_path_truncates_long_paths_cleanly() {
        assert_eq!(compact_path("/bin/bash", 40), "/bin/bash");
        let long = "/Users/developer/Library/Application Support/daX/settings.toml";
        let shortened = compact_path(long, 36);
        assert!(shortened.chars().count() <= 36);
        assert!(shortened.contains("..."));
        assert!(shortened.ends_with("settings.toml"));
    }
}
