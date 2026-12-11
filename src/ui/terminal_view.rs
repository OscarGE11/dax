//! GPU-accelerated terminal grid renderer, blinking cursor, subtle scrollbar,
//! smooth mouse-wheel scrollback, and pill-aware click-drag text selection.

use std::time::Duration;

use eframe::egui::{
    self, pos2, text::LayoutJob, vec2, Align2, Color32, CornerRadius, CursorIcon, FontId, Id,
    PointerButton, Pos2, Rect, Sense, Stroke, TextFormat, Vec2,
};

use crate::term::TerminalState;
use crate::types::{theme, BufferPos, RgbColor};
use crate::ui::input::copy_to_clipboard;
use crate::ui::pills::{color32, paint_prompt_pills, PILL_TRAILING_GAP};

/// Comfortable inner padding around the terminal grid.
pub const VIEWPORT_PAD: f32 = 10.0;
const SCROLLBAR_RESERVE: f32 = 12.0;
const CURSOR_BLINK_INTERVAL_SECS: f64 = 0.53;
const CURSOR_SOLID_AFTER_INPUT_SECS: f64 = 0.55;

/// Persistent UI interaction state for the terminal viewport (selection drag, smooth scroll).
#[derive(Debug, Default)]
pub struct ViewportInteractionState {
    pub selection_anchor: Option<BufferPos>,
    pub dragging_selection: bool,
    pub dragging_scrollbar: bool,
    pub scroll_accum: f32,
}

/// Output actions from rendering the terminal viewport for the active tab.
#[derive(Debug, Default)]
pub struct TerminalViewOutput {
    /// Set when the terminal grid dimensions changed and the PTY must be resized.
    pub resized_to: Option<(usize, usize)>,
    /// Set when right-click without an active selection requested pasting clipboard text.
    pub paste_requested: bool,
}

#[inline]
fn dim_color(c: RgbColor) -> Color32 {
    Color32::from_rgb(
        ((c.r as f32) * 0.65) as u8,
        ((c.g as f32) * 0.65) as u8,
        ((c.b as f32) * 0.65) as u8,
    )
}

#[inline]
fn brighten_for_bold(c: RgbColor) -> RgbColor {
    RgbColor::new(
        c.r.saturating_add(16),
        c.g.saturating_add(16),
        c.b.saturating_add(16),
    )
}

/// Layout metrics for mapping between screen pixels and terminal buffer coordinates.
#[derive(Debug, Clone, Copy)]
pub struct GridMetrics {
    pub origin: Pos2,
    pub char_width: f32,
    pub row_height: f32,
    pub start_line: usize,
    pub total_lines: usize,
    pub cols: usize,
}

/// Convert a screen position inside the terminal grid into a combined-buffer `BufferPos`,
/// accounting for any Powerline pill x-offset on the targeted row.
pub fn screen_pos_to_buffer_pos(
    pos: Pos2,
    metrics: &GridMetrics,
    row_x_offsets: &[f32],
) -> BufferPos {
    let vis_count = row_x_offsets.len().max(1);
    let vis_row = ((pos.y - metrics.origin.y) / metrics.row_height)
        .floor()
        .clamp(0.0, (vis_count - 1) as f32) as usize;
    let x_off = row_x_offsets.get(vis_row).copied().unwrap_or(0.0);
    let max_col = metrics.cols.saturating_sub(1);
    let col = ((pos.x - (metrics.origin.x + x_off)) / metrics.char_width)
        .floor()
        .clamp(0.0, max_col as f32) as usize;
    let max_line = metrics.total_lines.saturating_sub(1);
    let line = (metrics.start_line + vis_row).min(max_line);
    BufferPos { line, col }
}

/// Render the active tab's terminal viewport, handling resize, pills, cells, cursor,
/// scrollbar, mouse-wheel scrolling, and click-drag text selection.
#[allow(clippy::too_many_arguments)]
pub fn show_terminal_view(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    term: &mut TerminalState,
    spawn_error: Option<&str>,
    font_size: f32,
    last_input_time: f64,
    interaction: &mut ViewportInteractionState,
    allow_pointer_interaction: bool,
    corner_radius: u8,
) -> TerminalViewOutput {
    let mut output = TerminalViewOutput::default();

    let avail = ui.available_size();
    let (viewport_rect, resp) = ui.allocate_exact_size(
        Vec2::new(avail.x.max(100.0), avail.y.max(80.0)),
        Sense::click_and_drag(),
    );
    let painter = ui.painter_at(viewport_rect);

    // Dark terminal canvas background with rounded bottom corners when unmaximized
    painter.rect_filled(
        viewport_rect,
        CornerRadius {
            nw: 0,
            ne: 0,
            sw: corner_radius,
            se: corner_radius,
        },
        color32(theme::BG_MAIN),
    );

    // Measure monospace cell metrics accurately
    let font_id = FontId::monospace(font_size);
    let sample_w = painter
        .layout_no_wrap("MMMMMMMMMM".to_owned(), font_id.clone(), Color32::WHITE)
        .size()
        .x;
    let char_width = (sample_w / 10.0).max(4.0);
    let row_height = (font_size * 1.44).round().max(18.0);

    // Compute target terminal grid dimensions from available inner area
    let inner_w =
        (viewport_rect.width() - VIEWPORT_PAD * 2.0 - SCROLLBAR_RESERVE).max(char_width * 10.0);
    let inner_h = (viewport_rect.height() - VIEWPORT_PAD * 2.0).max(row_height * 4.0);
    let target_cols = (inner_w / char_width).floor().max(10.0) as usize;
    let target_rows = (inner_h / row_height).floor().max(4.0) as usize;

    if target_cols != term.cols() || target_rows != term.rows() {
        term.resize(target_cols, target_rows);
        output.resized_to = Some((target_cols, target_rows));
    }

    // Display shell spawn failure if any
    if let Some(err) = spawn_error {
        painter.text(
            pos2(
                viewport_rect.left() + VIEWPORT_PAD,
                viewport_rect.top() + VIEWPORT_PAD,
            ),
            Align2::LEFT_TOP,
            format!("Failed to launch shell:\n{err}"),
            font_id,
            color32(theme::PILL_STATUS_ERR_BG),
        );
        return output;
    }

    let grid_origin = pos2(
        viewport_rect.left() + VIEWPORT_PAD,
        viewport_rect.top() + VIEWPORT_PAD,
    );
    let start_line = term.visible_start_line();
    let total_lines = term.total_lines();
    let cols = term.cols();
    let selection = term.selection();
    let visible_rows = term.visible_rows();

    let mut row_x_offsets: Vec<f32> = Vec::with_capacity(visible_rows.len());
    let sample_text_h = painter
        .layout_no_wrap("Ag".to_owned(), font_id.clone(), Color32::WHITE)
        .size()
        .y;
    let text_y_pad = ((row_height - sample_text_h) * 0.5).max(0.0);

    // Paint visible rows: Powerline pills, cell backgrounds/selection, and foreground text runs
    for (vis_row, row) in visible_rows.iter().enumerate() {
        let row_y = grid_origin.y + vis_row as f32 * row_height;
        let buf_line = start_line + vis_row;

        let x_offset = if let Some(prompt_info) = row.prompt.as_deref() {
            let pills_w = paint_prompt_pills(
                &painter,
                pos2(grid_origin.x, row_y),
                row_height,
                &font_id,
                prompt_info,
            );
            pills_w + PILL_TRAILING_GAP
        } else {
            0.0
        };
        row_x_offsets.push(x_offset);

        let row_x0 = grid_origin.x + x_offset;
        let cell_count = row.cells.len();

        // Pass 1: Batched cell backgrounds & selection highlight
        let mut col = 0;
        while col < cell_count {
            let cell = &row.cells[col];
            let pos = BufferPos {
                line: buf_line,
                col,
            };
            let is_sel = selection.is_some_and(|(s, e)| s <= pos && pos <= e);
            let bg = if is_sel {
                Some(color32(theme::SELECTION_BG))
            } else if cell.flags.inverse {
                Some(color32(cell.fg))
            } else {
                cell.bg.map(color32)
            };

            let Some(bg_color) = bg else {
                col += 1;
                continue;
            };

            let run_start = col;
            col += 1;
            while col < cell_count {
                let next_cell = &row.cells[col];
                let next_pos = BufferPos {
                    line: buf_line,
                    col,
                };
                let next_sel = selection.is_some_and(|(s, e)| s <= next_pos && next_pos <= e);
                let next_bg = if next_sel {
                    Some(color32(theme::SELECTION_BG))
                } else if next_cell.flags.inverse {
                    Some(color32(next_cell.fg))
                } else {
                    next_cell.bg.map(color32)
                };
                if next_bg == Some(bg_color) {
                    col += 1;
                } else {
                    break;
                }
            }

            let rect = Rect::from_min_max(
                pos2(row_x0 + run_start as f32 * char_width, row_y),
                pos2(row_x0 + col as f32 * char_width, row_y + row_height),
            );
            painter.rect_filled(rect, CornerRadius::ZERO, bg_color);
        }

        // Pass 2: Batched foreground text runs & underlines (single LayoutJob per styled span
        // so TrueColor gradients like TUI shimmers don't explode into thousands of draw calls).
        let mut col = 0;
        let mut run_buf = String::with_capacity(cell_count);
        let resolve_style = |c: &crate::types::Cell| -> (Color32, bool, bool, bool) {
            let fg = if c.flags.inverse {
                color32(c.bg.unwrap_or(theme::BG_MAIN))
            } else if c.flags.dim {
                dim_color(c.fg)
            } else if c.flags.bold {
                color32(brighten_for_bold(c.fg))
            } else {
                color32(c.fg)
            };
            (fg, c.flags.bold, c.flags.italic, c.flags.underline)
        };

        while col < cell_count {
            let cell = &row.cells[col];
            if (cell.ch == ' ' || cell.ch == '\0') && !cell.flags.underline {
                col += 1;
                continue;
            }

            let span_start = col;
            let (_, span_bold, _, _) = resolve_style(cell);
            let mut job = LayoutJob::default();
            job.wrap.max_width = f32::INFINITY;

            while col < cell_count {
                let cur = &row.cells[col];
                if (cur.ch == ' ' || cur.ch == '\0') && !cur.flags.underline {
                    break;
                }
                let (fg, bold, italic, underline) = resolve_style(cur);
                if bold != span_bold {
                    break;
                }

                run_buf.clear();
                run_buf.push(if cur.ch == '\0' { ' ' } else { cur.ch });
                col += 1;

                while col < cell_count {
                    let next = &row.cells[col];
                    if (next.ch == ' ' || next.ch == '\0') && !next.flags.underline {
                        break;
                    }
                    let next_style = resolve_style(next);
                    if next_style == (fg, bold, italic, underline) {
                        run_buf.push(if next.ch == '\0' { ' ' } else { next.ch });
                        col += 1;
                    } else {
                        break;
                    }
                }

                job.append(
                    &run_buf,
                    0.0,
                    TextFormat {
                        font_id: font_id.clone(),
                        color: fg,
                        italics: italic,
                        underline: if underline {
                            Stroke::new(1.0_f32, fg)
                        } else {
                            Stroke::NONE
                        },
                        ..Default::default()
                    },
                );
            }

            if job.text.is_empty() {
                continue;
            }
            let run_x = row_x0 + span_start as f32 * char_width;
            let text_pos = pos2(run_x, row_y + text_y_pad);
            let galley = painter.layout_job(job);
            painter.galley(text_pos, galley.clone(), Color32::WHITE);
            if span_bold {
                painter.galley(pos2(text_pos.x + 0.55, text_pos.y), galley, Color32::WHITE);
            }
        }
    }

    // Crisp blinking cursor on the live screen when scrolled to bottom
    if term.scroll_offset() == 0 && term.cursor_visible() {
        let (cur_row, cur_col) = term.cursor();
        if cur_row < row_x_offsets.len() {
            let now = ctx.input(|i| i.time);
            let elapsed = (now - last_input_time).max(0.0);
            let cursor_on = if elapsed < CURSOR_SOLID_AFTER_INPUT_SECS {
                true
            } else {
                let ticks =
                    ((elapsed - CURSOR_SOLID_AFTER_INPUT_SECS) / CURSOR_BLINK_INTERVAL_SECS) as u64;
                ticks.is_multiple_of(2)
            };

            if cursor_on {
                let x_off = row_x_offsets[cur_row];
                let cx = grid_origin.x + x_off + cur_col as f32 * char_width;
                let cy = grid_origin.y + cur_row as f32 * row_height + 2.0;
                let cursor_w = (char_width * 0.72).clamp(5.0, 9.0);
                let cursor_rect =
                    Rect::from_min_size(pos2(cx, cy), vec2(cursor_w, (row_height - 4.0).max(8.0)));
                painter.rect_filled(
                    cursor_rect,
                    CornerRadius::same(1),
                    color32(theme::CURSOR_COLOR),
                );
            }

            // Keep blink ticking at low frequency without spinning CPU
            ctx.request_repaint_after(Duration::from_millis(530));
        }
    }

    // Subtle dark scrollbar on the right when scrollback history exists
    let max_scroll = term.max_scroll_offset();
    let scrollbar_rect = Rect::from_min_max(
        pos2(
            viewport_rect.right() - SCROLLBAR_RESERVE,
            viewport_rect.top() + 4.0,
        ),
        pos2(viewport_rect.right() - 2.0, viewport_rect.bottom() - 4.0),
    );

    let mut pointer_on_scrollbar = false;
    if max_scroll > 0 {
        let track_h = scrollbar_rect.height().max(24.0);
        let vis_rows = term.rows().max(1) as f32;
        let tot_rows = total_lines.max(1) as f32;
        let thumb_h = (track_h * (vis_rows / tot_rows)).clamp(26.0, track_h);
        let scroll_frac = 1.0 - (term.scroll_offset() as f32 / max_scroll as f32);
        let thumb_top = scrollbar_rect.top() + scroll_frac * (track_h - thumb_h);

        let thumb_rect = Rect::from_min_max(
            pos2(scrollbar_rect.left() + 2.0, thumb_top),
            pos2(scrollbar_rect.right() - 1.0, thumb_top + thumb_h),
        );

        let sb_resp = ui.interact(
            scrollbar_rect,
            Id::new("dax_terminal_scrollbar"),
            Sense::click_and_drag(),
        );
        pointer_on_scrollbar = sb_resp.hovered() || sb_resp.dragged();

        if allow_pointer_interaction && (sb_resp.dragged() || sb_resp.clicked()) {
            interaction.dragging_scrollbar = true;
            if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                let usable = (track_h - thumb_h).max(1.0);
                let frac =
                    ((pos.y - scrollbar_rect.top() - thumb_h * 0.5) / usable).clamp(0.0, 1.0);
                let desired_offset = ((1.0 - frac) * max_scroll as f32).round() as usize;
                let current = term.scroll_offset();
                if desired_offset > current {
                    term.scroll_up(desired_offset - current);
                } else if desired_offset < current {
                    term.scroll_down(current - desired_offset);
                }
            }
        } else if !ctx.input(|i| i.pointer.primary_down()) {
            interaction.dragging_scrollbar = false;
        }

        let thumb_alpha = if sb_resp.dragged() || interaction.dragging_scrollbar {
            180
        } else if sb_resp.hovered() {
            135
        } else {
            85
        };
        let thumb_color = Color32::from_rgba_unmultiplied(
            theme::FG_MUTED.r,
            theme::FG_MUTED.g,
            theme::FG_MUTED.b,
            thumb_alpha,
        );
        painter.rect_filled(thumb_rect, CornerRadius::same(3), thumb_color);
    } else {
        interaction.dragging_scrollbar = false;
    }

    if !allow_pointer_interaction {
        return output;
    }

    // I-beam cursor when hovering inside the terminal text area
    if resp.hovered() && !pointer_on_scrollbar {
        ctx.set_cursor_icon(CursorIcon::Text);
    }

    // Smooth mouse-wheel scrollback
    if resp.hovered() {
        let scroll_y = ctx.input(|i| i.smooth_scroll_delta.y);
        if scroll_y.abs() > 0.01 {
            interaction.scroll_accum += scroll_y;
            let step_px = (row_height * 0.65).max(12.0);
            let lines = (interaction.scroll_accum / step_px).trunc() as i32;
            if lines != 0 {
                interaction.scroll_accum -= lines as f32 * step_px;
                if lines > 0 {
                    term.scroll_up(lines as usize);
                } else {
                    term.scroll_down((-lines) as usize);
                }
            }
        }
    }

    // Mouse click-drag text selection (pill-offset aware)
    let (primary_pressed, primary_down, interact_pos) = ctx.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.interact_pos(),
        )
    });

    let grid_metrics = GridMetrics {
        origin: grid_origin,
        char_width,
        row_height,
        start_line,
        total_lines,
        cols,
    };

    if primary_pressed && !pointer_on_scrollbar {
        if let Some(pos) = interact_pos {
            if viewport_rect.contains(pos) {
                let buf_pos = screen_pos_to_buffer_pos(pos, &grid_metrics, &row_x_offsets);
                interaction.selection_anchor = Some(buf_pos);
                interaction.dragging_selection = true;
                term.clear_selection();
            }
        }
    }

    if primary_down && interaction.dragging_selection && !interaction.dragging_scrollbar {
        if let Some(anchor) = interaction.selection_anchor {
            if let Some(pos) = interact_pos {
                let current = screen_pos_to_buffer_pos(pos, &grid_metrics, &row_x_offsets);
                if current != anchor {
                    term.set_selection(anchor, current);
                }
            }
        }
    }

    if !primary_down {
        interaction.dragging_selection = false;
    }

    // Double-click selects the word under the cursor
    if resp.double_clicked_by(PointerButton::Primary) && !pointer_on_scrollbar {
        if let Some(pos) = interact_pos {
            let buf_pos = screen_pos_to_buffer_pos(pos, &grid_metrics, &row_x_offsets);
            let vis_idx = buf_pos.line.saturating_sub(start_line);
            if let Some(row) = term.visible_rows().get(vis_idx) {
                if let Some((w_start, w_end)) = word_bounds_at(&row.cells, buf_pos.col) {
                    term.set_selection(
                        BufferPos {
                            line: buf_pos.line,
                            col: w_start,
                        },
                        BufferPos {
                            line: buf_pos.line,
                            col: w_end,
                        },
                    );
                }
            }
        }
    }

    // Right-click: copy selection if active, otherwise paste clipboard
    if resp.clicked_by(PointerButton::Secondary) {
        if let Some(text) = term.selected_text().filter(|s| !s.is_empty()) {
            if !copy_to_clipboard(&text) {
                ctx.copy_text(text);
            }
            term.clear_selection();
        } else {
            output.paste_requested = true;
        }
    }

    output
}

/// Find inclusive `(start_col, end_col)` of the non-whitespace word containing `col`.
fn word_bounds_at(cells: &[crate::types::Cell], col: usize) -> Option<(usize, usize)> {
    if col >= cells.len() {
        return None;
    }
    let is_word = |ch: char| !ch.is_whitespace() && ch != '\0';
    if !is_word(cells[col].ch) {
        return None;
    }
    let mut start = col;
    while start > 0 && is_word(cells[start - 1].ch) {
        start -= 1;
    }
    let mut end = col;
    while end + 1 < cells.len() && is_word(cells[end + 1].ch) {
        end += 1;
    }
    Some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_pos_accounts_for_pill_x_offset() {
        let metrics = GridMetrics {
            origin: pos2(10.0, 10.0),
            char_width: 10.0,
            row_height: 20.0,
            start_line: 5,
            total_lines: 8,
            cols: 80,
        };
        let offsets = vec![240.0, 0.0, 0.0];
        // Row 0 has a 240px pill offset; clicking at x = 10 + 240 + 25 (char_width = 10) -> col 2
        let p0 = screen_pos_to_buffer_pos(pos2(275.0, 15.0), &metrics, &offsets);
        assert_eq!(p0, BufferPos { line: 5, col: 2 });

        // Clicking inside the pill area clamps cleanly to col 0
        let p0_pill = screen_pos_to_buffer_pos(pos2(120.0, 15.0), &metrics, &offsets);
        assert_eq!(p0_pill, BufferPos { line: 5, col: 0 });

        // Row 1 has 0px offset; clicking at x = 10 + 35 -> col 3
        let p1 = screen_pos_to_buffer_pos(pos2(45.0, 35.0), &metrics, &offsets);
        assert_eq!(p1, BufferPos { line: 6, col: 3 });
    }
}
