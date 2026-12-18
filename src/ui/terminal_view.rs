//! GPU-accelerated terminal grid renderer, blinking cursor, subtle scrollbar,
//! smooth mouse-wheel scrollback, and pill-aware click-drag text selection.

use std::{ops::Range, time::Duration};

use eframe::egui::{
    self, pos2, text::LayoutJob, vec2, Align2, Color32, CornerRadius, CursorIcon, FontId, Id,
    PointerButton, Pos2, Rect, Sense, Stroke, TextFormat, Vec2,
};

use crate::term::TerminalState;
use crate::types::{theme, BufferPos, Cell, RgbColor};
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
    pressed_link: Option<(usize, Range<usize>, String)>,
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

        // Paint selection highlight across trailing compacted default cells up to logical_cols.
        let logical_cols = row.logical_cols.max(cell_count);
        if let Some((tail_start, tail_end)) =
            trailing_selection_cols(buf_line, cell_count, logical_cols, selection)
        {
            let rect = Rect::from_min_max(
                pos2(row_x0 + tail_start as f32 * char_width, row_y),
                pos2(
                    row_x0 + (tail_end + 1) as f32 * char_width,
                    row_y + row_height,
                ),
            );
            painter.rect_filled(rect, CornerRadius::ZERO, color32(theme::SELECTION_BG));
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
        interaction.pressed_link = None;
        return output;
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

    let hovered_link = if resp.hovered() && !pointer_on_scrollbar {
        let link = ctx.input(|i| i.pointer.hover_pos()).and_then(|pos| {
            if !painter.clip_rect().contains(pos) || pos.y < grid_origin.y {
                return None;
            }
            let row = ((pos.y - grid_origin.y) / row_height) as usize;
            let offset = *row_x_offsets.get(row)?;
            let x = pos.x - grid_origin.x - offset;
            if x < 0.0 {
                return None;
            }
            let col = (x / char_width) as usize;
            let visible = term.visible_rows();
            let (cols, url) = http_link_at(&visible.get(row)?.cells, col)?;
            Some((row, cols, url))
        });
        ctx.set_cursor_icon(if link.is_some() && !resp.dragged() {
            CursorIcon::PointingHand
        } else {
            CursorIcon::Text
        });
        link
    } else {
        None
    };

    if let Some((row, cols, _)) = &hovered_link {
        let x = grid_origin.x + row_x_offsets[*row];
        let y = grid_origin.y + (*row + 1) as f32 * row_height - 2.0;
        painter.line_segment(
            [
                pos2(x + cols.start as f32 * char_width, y),
                pos2(x + cols.end as f32 * char_width, y),
            ],
            Stroke::new(1.0_f32, color32(theme::FG_DEFAULT)),
        );
    }

    if primary_pressed {
        interaction.pressed_link = hovered_link
            .as_ref()
            .map(|(row, cols, url)| (start_line + row, cols.clone(), url.clone()));
    }
    if !primary_down {
        if let (Some((line, pressed_cols, pressed_url)), Some((row, cols, url))) =
            (interaction.pressed_link.take(), hovered_link)
        {
            if resp.clicked_by(PointerButton::Primary)
                && !resp.double_clicked_by(PointerButton::Primary)
                && line == start_line + row
                && pressed_cols == cols
                && pressed_url == url
            {
                ctx.open_url(egui::OpenUrl::new_tab(url));
            }
        }
    }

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

/// Find the HTTP(S) URL under a column in one displayed row.
fn http_link_at(cells: &[Cell], col: usize) -> Option<(Range<usize>, String)> {
    let prefix_at = |start: usize, prefix: &str| {
        cells.get(start..start + prefix.len()).is_some_and(|slice| {
            slice
                .iter()
                .zip(prefix.bytes())
                .all(|(cell, byte)| cell.ch.eq_ignore_ascii_case(&(byte as char)))
        })
    };
    cells.get(col)?;
    let mut start = 0;
    while start <= col {
        let scheme_len = if start > 0
            && (cells[start - 1].ch.is_alphanumeric()
                || matches!(cells[start - 1].ch, '+' | '-' | '.'))
        {
            0
        } else if prefix_at(start, "https://") {
            8
        } else if prefix_at(start, "http://") {
            7
        } else {
            0
        };
        if scheme_len == 0 {
            start += 1;
            continue;
        }

        let host = start + scheme_len;
        let mut end = host;
        let mut parens = 0usize;
        let mut brackets = 0usize;
        for cell in &cells[host..] {
            match cell.ch {
                ch if ch.is_whitespace() || ch.is_control() => break,
                '<' | '>' | '"' | '\'' | '`' | '\\' => break,
                '(' => parens += 1,
                '[' => brackets += 1,
                ')' if parens == 0 => break,
                ']' if brackets == 0 => break,
                ')' => parens -= 1,
                ']' => brackets -= 1,
                _ => {}
            }
            end += 1;
        }
        let next = end.max(start + 1);
        while end > host && matches!(cells[end - 1].ch, '.' | ',' | ';' | ':' | '!' | '?') {
            end -= 1;
        }
        if end > host
            && cells[host..end]
                .iter()
                .take_while(|cell| !matches!(cell.ch, '/' | '?' | '#'))
                .any(|cell| cell.ch.is_alphanumeric())
            && col < end
        {
            return Some((
                start..end,
                cells[start..end].iter().map(|cell| cell.ch).collect(),
            ));
        }
        start = next;
    }
    None
}

/// Compute the inclusive column span `(start, end)` in `cell_count..logical_cols` covered
/// by `selection` on `buf_line`, so compacted trailing default cells still highlight.
fn trailing_selection_cols(
    buf_line: usize,
    cell_count: usize,
    logical_cols: usize,
    selection: Option<(BufferPos, BufferPos)>,
) -> Option<(usize, usize)> {
    if cell_count >= logical_cols {
        return None;
    }
    let (sel_start, sel_end) = selection?;
    if buf_line < sel_start.line || buf_line > sel_end.line {
        return None;
    }
    let s_col = if buf_line == sel_start.line {
        sel_start.col
    } else {
        0
    };
    let e_col = if buf_line == sel_end.line {
        sel_end.col
    } else {
        logical_cols - 1
    };
    let tail_start = s_col.max(cell_count);
    let tail_end = e_col.min(logical_cols - 1);
    (tail_start <= tail_end).then_some((tail_start, tail_end))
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
    fn terminal_links_use_cell_columns_and_exclude_surrounding_punctuation() {
        let line = "á (http://localhost:3000), HTTPS://[::1]:3000/a(b).";
        let cells: Vec<_> = line
            .chars()
            .map(|ch| Cell {
                ch,
                ..Cell::default()
            })
            .collect();
        let (cols, url) = http_link_at(&cells, 10).unwrap();
        assert_eq!(cols, 3..24);
        assert_eq!(url, "http://localhost:3000");
        assert_eq!(http_link_at(&cells, 24), None);
        assert_eq!(
            http_link_at(&cells, 34).unwrap().1,
            "HTTPS://[::1]:3000/a(b)"
        );
        for line in [
            "file:///tmp/file",
            "javascript:alert(1)",
            "http:///example",
            "xhttp://localhost",
        ] {
            let cells: Vec<_> = line
                .chars()
                .map(|ch| Cell {
                    ch,
                    ..Cell::default()
                })
                .collect();
            assert!((0..cells.len()).all(|col| http_link_at(&cells, col).is_none()));
        }
    }

    #[test]
    fn terminal_click_opens_url_and_drag_selects_text() {
        let ctx = egui::Context::default();
        let mut term = TerminalState::new(80, 20);
        term.feed_bytes(b"http://localhost:3000");
        let mut interaction = ViewportInteractionState::default();
        let mut draw = |events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(720.0, 480.0))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        show_terminal_view(
                            ctx,
                            ui,
                            &mut term,
                            None,
                            14.5,
                            0.0,
                            &mut interaction,
                            true,
                            0,
                        );
                    });
                },
            )
        };
        let pos = pos2(35.0, 25.0);
        let mouse = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        draw(vec![egui::Event::PointerMoved(pos)]);
        draw(vec![mouse(pos, true)]);
        let click = draw(vec![mouse(pos, false)]);
        let opened = |output: &egui::FullOutput| {
            output
                .platform_output
                .commands
                .iter()
                .find_map(|cmd| match cmd {
                    egui::OutputCommand::OpenUrl(url) => Some(url.url.clone()),
                    _ => None,
                })
        };
        assert_eq!(opened(&click).as_deref(), Some("http://localhost:3000"));
        let end = pos2(140.0, 25.0);
        draw(vec![mouse(pos, true)]);
        draw(vec![egui::Event::PointerMoved(end)]);
        let drag = draw(vec![mouse(end, false)]);
        assert_eq!(opened(&drag), None);
        assert!(term.selected_text().is_some_and(|text| !text.is_empty()));
    }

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

    #[test]
    fn trailing_selection_cols_covers_compacted_and_blank_rows() {
        let sel = Some((
            BufferPos { line: 10, col: 5 },
            BufferPos { line: 12, col: 20 },
        ));
        // Line 10 has 30 cells out of 135 logical columns: trailing 30..=134 must highlight.
        assert_eq!(trailing_selection_cols(10, 30, 135, sel), Some((30, 134)));
        // Line 11 is an empty compacted row (0 cells, 135 logical_cols): full 0..=134 highlights.
        assert_eq!(trailing_selection_cols(11, 0, 135, sel), Some((0, 134)));
        // Line 12 ends at col 20 with 40 cells: no trailing cells past 40 are selected.
        assert_eq!(trailing_selection_cols(12, 40, 135, sel), None);
        // Line 12 ends at col 20 with 10 cells: trailing 10..=20 must highlight.
        assert_eq!(trailing_selection_cols(12, 10, 135, sel), Some((10, 20)));
        // Full-width live row (cell_count == logical_cols): no trailing span needed.
        assert_eq!(trailing_selection_cols(11, 135, 135, sel), None);
    }

    #[test]
    fn word_bounds_at_handles_compacted_row_boundaries() {
        let cells: Vec<crate::types::Cell> = "hello world"
            .chars()
            .map(|ch| crate::types::Cell {
                ch,
                ..Default::default()
            })
            .collect();
        assert_eq!(word_bounds_at(&cells, 1), Some((0, 4)));
        assert_eq!(word_bounds_at(&cells, 8), Some((6, 10)));
        // Column beyond compacted cells.len() is trailing whitespace, so no word.
        assert_eq!(word_bounds_at(&cells, 11), None);
        assert_eq!(word_bounds_at(&cells, 50), None);
    }
}
