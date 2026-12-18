//! VT100/ANSI parser, terminal grid, scrollback, and text selection — owned by Worker 2 (term-core).

mod color;
mod prompt;

use std::collections::VecDeque;
use std::path::PathBuf;

use vte::{Params, Parser, Perform};

use crate::types::{theme, BufferPos, Cell, CellFlags, PromptInfo, RgbColor, TerminalRow};

/// Maximum number of lines retained in the primary scrollback ring buffer.
pub const MAX_SCROLLBACK: usize = 5_000;

/// Saved cursor and graphic rendition state (for DECSC/DECRC and alt-screen transitions).
#[derive(Debug, Clone)]
struct SavedCursor {
    row: usize,
    col: usize,
    fg: RgbColor,
    bg: Option<RgbColor>,
    flags: CellFlags,
    pending_wrap: bool,
}

/// Snapshot of the primary screen saved while in the alternate screen buffer (`?1049h`).
#[derive(Debug, Clone)]
struct PrimaryScreenBackup {
    screen: Vec<TerminalRow>,
    cursor: SavedCursor,
    scroll_top: usize,
    scroll_bottom: usize,
}

/// Core terminal grid and emulation state (kept separate from `vte::Parser` to allow
/// `parser.advance(&mut core, byte)` without borrow conflicts).
struct TerminalCore {
    cols: usize,
    rows: usize,
    screen: Vec<TerminalRow>,
    scrollback: VecDeque<TerminalRow>,
    scroll_offset: usize,

    cursor_row: usize,
    cursor_col: usize,
    cursor_visible: bool,
    pending_wrap: bool,

    scroll_top: usize,
    scroll_bottom: usize,

    cur_fg: RgbColor,
    cur_bg: Option<RgbColor>,
    cur_flags: CellFlags,

    saved_cursor: Option<SavedCursor>,
    in_alt_screen: bool,
    primary_backup: Option<PrimaryScreenBackup>,
    bracketed_paste: bool,

    title: Option<String>,
    current_prompt: Option<PromptInfo>,
    prompt_generation: u64,
    pending_git_lookup: Option<(u64, PathBuf)>,
    selection: Option<(BufferPos, BufferPos)>,
    pending_responses: Vec<Vec<u8>>,
}

impl TerminalCore {
    fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        Self {
            cols,
            rows,
            screen: vec![TerminalRow::blank(cols); rows],
            scrollback: VecDeque::new(),
            scroll_offset: 0,
            cursor_row: 0,
            cursor_col: 0,
            cursor_visible: true,
            pending_wrap: false,
            scroll_top: 0,
            scroll_bottom: rows - 1,
            cur_fg: theme::FG_DEFAULT,
            cur_bg: None,
            cur_flags: CellFlags::default(),
            saved_cursor: None,
            in_alt_screen: false,
            primary_backup: None,
            bracketed_paste: false,
            title: None,
            current_prompt: None,
            prompt_generation: 0,
            pending_git_lookup: None,
            selection: None,
            pending_responses: Vec::new(),
        }
    }

    fn push_response(&mut self, bytes: Vec<u8>) {
        if self.pending_responses.len() < 64 {
            self.pending_responses.push(bytes);
        }
    }

    #[inline]
    fn blank_cell(&self) -> Cell {
        Cell {
            ch: ' ',
            fg: theme::FG_DEFAULT,
            bg: self.cur_bg,
            flags: CellFlags::default(),
        }
    }

    #[inline]
    fn blank_row(&self) -> TerminalRow {
        TerminalRow {
            cells: vec![self.blank_cell(); self.cols],
            prompt: None,
            logical_cols: self.cols,
        }
    }

    /// Return the old full-width storage when a compact copy goes into history.
    fn push_scrollback(&mut self, mut row: TerminalRow) -> Option<Vec<Cell>> {
        let spare = compact_scrollback_row(&mut row);
        self.scrollback.push_back(row);
        if self.scrollback.len() > MAX_SCROLLBACK {
            self.scrollback.pop_front();
            // Shift selection line indices if the oldest line was evicted.
            if let Some((a, b)) = self.selection {
                if a.line == 0 && b.line == 0 {
                    self.selection = None;
                } else {
                    self.selection = Some((
                        BufferPos {
                            line: a.line.saturating_sub(1),
                            col: a.col,
                        },
                        BufferPos {
                            line: b.line.saturating_sub(1),
                            col: b.col,
                        },
                    ));
                }
            }
        } else if self.scroll_offset > 0 {
            // Keep viewport anchored to the lines the user is reading when new output arrives.
            self.scroll_offset = (self.scroll_offset + 1).min(self.scrollback.len());
        }
        spare
    }

    fn scroll_up_region(&mut self, count: usize) {
        if self.scroll_top > self.scroll_bottom || self.scroll_bottom >= self.rows {
            return;
        }
        let region_height = self.scroll_bottom - self.scroll_top + 1;
        let n = count.min(region_height);
        let full_primary_scroll =
            !self.in_alt_screen && self.scroll_top == 0 && self.scroll_bottom == self.rows - 1;

        for _ in 0..n {
            let removed = self.screen.remove(self.scroll_top);
            let spare = if full_primary_scroll {
                self.push_scrollback(removed)
            } else {
                None
            };
            let blank = match spare {
                Some(mut cells) => {
                    cells.fill(self.blank_cell());
                    TerminalRow {
                        cells,
                        prompt: None,
                        logical_cols: self.cols,
                    }
                }
                None => self.blank_row(),
            };
            self.screen.insert(self.scroll_bottom, blank);
        }
    }

    fn scroll_down_region(&mut self, count: usize) {
        if self.scroll_top > self.scroll_bottom || self.scroll_bottom >= self.rows {
            return;
        }
        let region_height = self.scroll_bottom - self.scroll_top + 1;
        let n = count.min(region_height);

        for _ in 0..n {
            self.screen.remove(self.scroll_bottom);
            self.screen.insert(self.scroll_top, self.blank_row());
        }
    }

    fn line_feed(&mut self) {
        self.pending_wrap = false;
        if self.cursor_row == self.scroll_bottom {
            self.scroll_up_region(1);
        } else if self.cursor_row + 1 < self.rows {
            self.cursor_row += 1;
        }
    }

    fn reverse_index(&mut self) {
        self.pending_wrap = false;
        if self.cursor_row == self.scroll_top {
            self.scroll_down_region(1);
        } else {
            self.cursor_row = self.cursor_row.saturating_sub(1);
        }
    }

    fn save_cursor_state(&self) -> SavedCursor {
        SavedCursor {
            row: self.cursor_row,
            col: self.cursor_col,
            fg: self.cur_fg,
            bg: self.cur_bg,
            flags: self.cur_flags,
            pending_wrap: self.pending_wrap,
        }
    }

    fn restore_cursor_state(&mut self, saved: SavedCursor) {
        self.cursor_row = saved.row.min(self.rows - 1);
        self.cursor_col = saved.col.min(self.cols - 1);
        self.cur_fg = saved.fg;
        self.cur_bg = saved.bg;
        self.cur_flags = saved.flags;
        self.pending_wrap = saved.pending_wrap && self.cursor_col == self.cols - 1;
    }

    fn enter_alt_screen(&mut self, save_cursor: bool) {
        if self.in_alt_screen {
            return;
        }
        let saved = self.save_cursor_state();
        if save_cursor {
            self.saved_cursor = Some(saved.clone());
        }
        let primary_screen = std::mem::replace(
            &mut self.screen,
            vec![TerminalRow::blank(self.cols); self.rows],
        );
        self.primary_backup = Some(PrimaryScreenBackup {
            screen: primary_screen,
            cursor: saved,
            scroll_top: self.scroll_top,
            scroll_bottom: self.scroll_bottom,
        });
        self.in_alt_screen = true;
        self.cursor_row = 0;
        self.cursor_col = 0;
        self.pending_wrap = false;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.selection = None;
    }

    fn exit_alt_screen(&mut self, restore_cursor: bool) {
        if !self.in_alt_screen {
            return;
        }
        self.in_alt_screen = false;
        if let Some(mut backup) = self.primary_backup.take() {
            // Reconcile primary screen dimensions in case a resize happened while in alt-screen.
            for row in &mut backup.screen {
                row.cells.resize(self.cols, Cell::default());
                row.logical_cols = self.cols;
            }
            if backup.screen.len() < self.rows {
                let add = self.rows - backup.screen.len();
                for _ in 0..add {
                    backup.screen.push(TerminalRow::blank(self.cols));
                }
            } else if backup.screen.len() > self.rows {
                backup.screen.truncate(self.rows);
            }
            self.screen = backup.screen;
            self.scroll_top = backup.scroll_top.min(self.rows - 1);
            self.scroll_bottom = backup.scroll_bottom.min(self.rows - 1);
            if self.scroll_top >= self.scroll_bottom {
                self.scroll_top = 0;
                self.scroll_bottom = self.rows - 1;
            }
            if restore_cursor {
                self.restore_cursor_state(backup.cursor);
            } else {
                self.cursor_row = self.cursor_row.min(self.rows - 1);
                self.cursor_col = self.cursor_col.min(self.cols - 1);
                self.pending_wrap = false;
            }
        }
        self.scroll_offset = self.scroll_offset.min(self.scrollback.len());
        self.selection = None;
    }

    fn reset(&mut self) {
        let cols = self.cols;
        let rows = self.rows;
        self.screen = vec![TerminalRow::blank(cols); rows];
        self.cursor_row = 0;
        self.cursor_col = 0;
        self.cursor_visible = true;
        self.pending_wrap = false;
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        self.cur_fg = theme::FG_DEFAULT;
        self.cur_bg = None;
        self.cur_flags = CellFlags::default();
        self.saved_cursor = None;
        self.in_alt_screen = false;
        self.primary_backup = None;
        self.bracketed_paste = false;
        self.scroll_offset = 0;
        self.selection = None;
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        let new_cols = cols.max(1);
        let new_rows = rows.max(1);

        for row in &mut self.screen {
            row.cells.resize(new_cols, Cell::default());
            row.logical_cols = new_cols;
        }

        if new_rows < self.rows {
            let excess = self.rows - new_rows;
            if self.cursor_row >= new_rows {
                let pull_top = (self.cursor_row + 1 - new_rows).min(excess);
                for _ in 0..pull_top {
                    let removed = self.screen.remove(0);
                    if !self.in_alt_screen {
                        self.push_scrollback(removed);
                    }
                }
                self.cursor_row -= pull_top;
            }
            self.screen.truncate(new_rows);
        } else if new_rows > self.rows {
            let add = new_rows - self.rows;
            for _ in 0..add {
                self.screen.push(TerminalRow::blank(new_cols));
            }
        }

        self.cols = new_cols;
        self.rows = new_rows;
        self.scroll_top = 0;
        self.scroll_bottom = new_rows - 1;
        self.cursor_row = self.cursor_row.min(new_rows - 1);
        self.cursor_col = self.cursor_col.min(new_cols - 1);
        self.pending_wrap = false;
        self.scroll_offset = self.scroll_offset.min(self.scrollback.len());
    }

    fn row_at_buffer_line(&self, line: usize) -> Option<&TerminalRow> {
        if self.in_alt_screen {
            self.screen.get(line)
        } else {
            let sb_len = self.scrollback.len();
            if line < sb_len {
                self.scrollback.get(line)
            } else {
                self.screen.get(line - sb_len)
            }
        }
    }
}

/// Selectively release trailing `Cell::default()` padding on a primary scrollback row
/// while preserving logical width, styled blanks, and prompt metadata.
/// Avoids reallocating nearly full rows where savings would be negligible.
fn compact_scrollback_row(row: &mut TerminalRow) -> Option<Vec<Cell>> {
    debug_assert_eq!(row.logical_cols, row.cells.len());
    let trimmed_len = row
        .cells
        .iter()
        .rposition(|c| *c != Cell::default())
        .map_or(0, |idx| idx + 1);
    let padding = row.cells.len() - trimmed_len;
    if trimmed_len != 0 && (padding < 32 || padding * 4 < row.cells.len()) {
        return None;
    }
    let compact = row.cells[..trimmed_len].to_vec();
    Some(std::mem::replace(&mut row.cells, compact))
}

fn param_at(params: &Params, idx: usize) -> u16 {
    params
        .iter()
        .nth(idx)
        .and_then(|sub| sub.first().copied())
        .unwrap_or(0)
}

fn param_or_1(params: &Params, idx: usize) -> usize {
    let v = param_at(params, idx) as usize;
    if v == 0 {
        1
    } else {
        v
    }
}

fn param_or_0(params: &Params, idx: usize) -> usize {
    param_at(params, idx) as usize
}

impl Perform for TerminalCore {
    fn print(&mut self, c: char) {
        if self.pending_wrap {
            self.cursor_col = 0;
            self.line_feed();
        }

        if let Some(row) = self.screen.get_mut(self.cursor_row) {
            if let Some(cell) = row.cells.get_mut(self.cursor_col) {
                *cell = Cell {
                    ch: c,
                    fg: self.cur_fg,
                    bg: self.cur_bg,
                    flags: self.cur_flags,
                };
            }
        }

        if self.cursor_col + 1 >= self.cols {
            self.pending_wrap = true;
        } else {
            self.cursor_col += 1;
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x07 => {
                // BEL — no-op
            }
            0x08 => {
                // BS
                self.pending_wrap = false;
                self.cursor_col = self.cursor_col.saturating_sub(1);
            }
            0x09 => {
                // HT — 8-column tab stops
                self.pending_wrap = false;
                let next_tab = ((self.cursor_col / 8) + 1) * 8;
                self.cursor_col = next_tab.min(self.cols - 1);
            }
            0x0A..=0x0C => {
                // LF, VT, FF
                self.line_feed();
            }
            0x0D => {
                // CR
                self.pending_wrap = false;
                self.cursor_col = 0;
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        if ignore {
            return;
        }

        // Private DEC modes (`CSI ? ... h/l`)
        if intermediates == b"?" {
            match action {
                'h' => {
                    for sub in params.iter() {
                        match sub.first().copied().unwrap_or(0) {
                            25 => self.cursor_visible = true,
                            1048 => self.saved_cursor = Some(self.save_cursor_state()),
                            47 | 1047 => self.enter_alt_screen(false),
                            1049 => self.enter_alt_screen(true),
                            2004 => self.bracketed_paste = true,
                            _ => {}
                        }
                    }
                }
                'l' => {
                    for sub in params.iter() {
                        match sub.first().copied().unwrap_or(0) {
                            25 => self.cursor_visible = false,
                            1048 => {
                                if let Some(saved) = self.saved_cursor.clone() {
                                    self.restore_cursor_state(saved);
                                }
                            }
                            47 | 1047 => self.exit_alt_screen(false),
                            1049 => self.exit_alt_screen(true),
                            2004 => self.bracketed_paste = false,
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            return;
        }

        if intermediates == b">" {
            if action == 'c' && param_or_0(params, 0) == 0 {
                // Secondary Device Attributes (DA2)
                self.push_response(b"\x1b[>0;10;1c".to_vec());
            }
            return;
        }

        if !intermediates.is_empty() {
            return;
        }

        match action {
            // Cursor Up (CUU)
            'A' => {
                let n = param_or_1(params, 0);
                let top_limit = if self.cursor_row >= self.scroll_top {
                    self.scroll_top
                } else {
                    0
                };
                self.cursor_row = self.cursor_row.saturating_sub(n).max(top_limit);
                self.pending_wrap = false;
            }
            // Cursor Down (CUD)
            'B' => {
                let n = param_or_1(params, 0);
                let bottom_limit = if self.cursor_row <= self.scroll_bottom {
                    self.scroll_bottom
                } else {
                    self.rows - 1
                };
                self.cursor_row = self.cursor_row.saturating_add(n).min(bottom_limit);
                self.pending_wrap = false;
            }
            // Cursor Forward (CUF)
            'C' => {
                let n = param_or_1(params, 0);
                self.cursor_col = self.cursor_col.saturating_add(n).min(self.cols - 1);
                self.pending_wrap = false;
            }
            // Cursor Backward (CUB)
            'D' => {
                let n = param_or_1(params, 0);
                self.cursor_col = self.cursor_col.saturating_sub(n);
                self.pending_wrap = false;
            }
            // Cursor Next Line (CNL)
            'E' => {
                let n = param_or_1(params, 0);
                self.cursor_row = self.cursor_row.saturating_add(n).min(self.rows - 1);
                self.cursor_col = 0;
                self.pending_wrap = false;
            }
            // Cursor Previous Line (CPL)
            'F' => {
                let n = param_or_1(params, 0);
                self.cursor_row = self.cursor_row.saturating_sub(n);
                self.cursor_col = 0;
                self.pending_wrap = false;
            }
            // Cursor Horizontal Absolute (CHA)
            'G' => {
                let col = param_or_1(params, 0) - 1;
                self.cursor_col = col.min(self.cols - 1);
                self.pending_wrap = false;
            }
            // Cursor Position (CUP / HVP)
            'H' | 'f' => {
                let row = param_or_1(params, 0) - 1;
                let col = param_or_1(params, 1) - 1;
                self.cursor_row = row.min(self.rows - 1);
                self.cursor_col = col.min(self.cols - 1);
                self.pending_wrap = false;
            }
            // Vertical Position Absolute (VPA)
            'd' => {
                let row = param_or_1(params, 0) - 1;
                self.cursor_row = row.min(self.rows - 1);
                self.pending_wrap = false;
            }
            // Erase in Display (ED)
            'J' => {
                let mode = param_or_0(params, 0);
                let blank = self.blank_cell();
                match mode {
                    0 => {
                        // Cursor to end of screen.
                        // Preserve `prompt` metadata on the current row (just like CSI K) so
                        // Zsh's ZLE / Fish prompt redraws (`\r\x1b[J` at col 0) never wipe out
                        // the native Powerline pill on the active prompt line.
                        for cell in &mut self.screen[self.cursor_row].cells[self.cursor_col..] {
                            *cell = blank;
                        }
                        for r in (self.cursor_row + 1)..self.rows {
                            self.screen[r] = self.blank_row();
                        }
                    }
                    1 => {
                        // Start of screen to cursor (inclusive)
                        for r in 0..self.cursor_row {
                            self.screen[r] = self.blank_row();
                        }
                        let end = (self.cursor_col + 1).min(self.cols);
                        if end >= self.cols {
                            self.screen[self.cursor_row].prompt = None;
                        }
                        for cell in &mut self.screen[self.cursor_row].cells[..end] {
                            *cell = blank;
                        }
                    }
                    2 => {
                        // Entire screen
                        for r in 0..self.rows {
                            self.screen[r] = self.blank_row();
                        }
                    }
                    3 => {
                        // Erase saved lines (scrollback)
                        if !self.in_alt_screen {
                            self.scrollback.clear();
                            self.scroll_offset = 0;
                            self.selection = None;
                        }
                    }
                    _ => {}
                }
            }
            // Erase in Line (EL)
            'K' => {
                let mode = param_or_0(params, 0);
                let blank = self.blank_cell();
                let cells = &mut self.screen[self.cursor_row].cells;
                match mode {
                    0 => {
                        for cell in &mut cells[self.cursor_col..] {
                            *cell = blank;
                        }
                    }
                    1 => {
                        let end = (self.cursor_col + 1).min(self.cols);
                        for cell in &mut cells[..end] {
                            *cell = blank;
                        }
                    }
                    2 => {
                        for cell in cells.iter_mut() {
                            *cell = blank;
                        }
                    }
                    _ => {}
                }
            }
            // Insert Lines (IL)
            'L' => {
                if self.cursor_row >= self.scroll_top && self.cursor_row <= self.scroll_bottom {
                    let max_lines = self.scroll_bottom - self.cursor_row + 1;
                    let n = param_or_1(params, 0).min(max_lines);
                    for _ in 0..n {
                        self.screen.remove(self.scroll_bottom);
                        self.screen.insert(self.cursor_row, self.blank_row());
                    }
                }
                self.pending_wrap = false;
            }
            // Delete Lines (DL)
            'M' => {
                if self.cursor_row >= self.scroll_top && self.cursor_row <= self.scroll_bottom {
                    let max_lines = self.scroll_bottom - self.cursor_row + 1;
                    let n = param_or_1(params, 0).min(max_lines);
                    for _ in 0..n {
                        self.screen.remove(self.cursor_row);
                        self.screen.insert(self.scroll_bottom, self.blank_row());
                    }
                }
                self.pending_wrap = false;
            }
            // Insert Characters (ICH)
            '@' => {
                let n = param_or_1(params, 0).min(self.cols - self.cursor_col);
                let blank = self.blank_cell();
                let cells = &mut self.screen[self.cursor_row].cells;
                cells.splice(
                    self.cursor_col..self.cursor_col,
                    std::iter::repeat_n(blank, n),
                );
                cells.truncate(self.cols);
                self.pending_wrap = false;
            }
            // Delete Characters (DCH)
            'P' => {
                let n = param_or_1(params, 0).min(self.cols - self.cursor_col);
                let blank = self.blank_cell();
                let cells = &mut self.screen[self.cursor_row].cells;
                cells.drain(self.cursor_col..self.cursor_col + n);
                cells.resize(self.cols, blank);
                self.pending_wrap = false;
            }
            // Erase Characters (ECH)
            'X' => {
                let n = param_or_1(params, 0);
                let end = self.cursor_col.saturating_add(n).min(self.cols);
                let blank = self.blank_cell();
                for cell in &mut self.screen[self.cursor_row].cells[self.cursor_col..end] {
                    *cell = blank;
                }
                self.pending_wrap = false;
            }
            // Set Scrolling Region (DECSTBM)
            'r' => {
                let top = param_or_1(params, 0) - 1;
                let bottom_raw = param_or_0(params, 1);
                let bottom = if bottom_raw == 0 {
                    self.rows - 1
                } else {
                    (bottom_raw - 1).min(self.rows - 1)
                };
                if top < bottom && bottom < self.rows {
                    self.scroll_top = top;
                    self.scroll_bottom = bottom;
                    self.cursor_row = 0;
                    self.cursor_col = 0;
                    self.pending_wrap = false;
                }
            }
            // Scroll Up (SU)
            'S' => {
                let n = param_or_1(params, 0);
                self.scroll_up_region(n);
            }
            // Scroll Down (SD)
            'T' => {
                let n = param_or_1(params, 0);
                self.scroll_down_region(n);
            }
            // Primary Device Attributes (DA1)
            'c' => {
                if param_or_0(params, 0) == 0 {
                    self.push_response(b"\x1b[?1;0c".to_vec());
                }
            }
            // Device Status Report (DSR) & Cursor Position Report (CPR)
            'n' => match param_or_0(params, 0) {
                5 => self.push_response(b"\x1b[0n".to_vec()),
                6 => {
                    let reply = format!("\x1b[{};{}R", self.cursor_row + 1, self.cursor_col + 1);
                    self.push_response(reply.into_bytes());
                }
                _ => {}
            },
            // Select Graphic Rendition (SGR)
            'm' => {
                color::apply_sgr(
                    params,
                    &mut self.cur_fg,
                    &mut self.cur_bg,
                    &mut self.cur_flags,
                );
            }
            // Save Cursor Position (SCP)
            's' => {
                self.saved_cursor = Some(self.save_cursor_state());
            }
            // Restore Cursor Position (RCP)
            'u' => {
                if let Some(saved) = self.saved_cursor.clone() {
                    self.restore_cursor_state(saved);
                }
            }
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
        if ignore || !intermediates.is_empty() {
            return;
        }
        match byte {
            // DECSC — Save Cursor
            b'7' => {
                self.saved_cursor = Some(self.save_cursor_state());
            }
            // DECRC — Restore Cursor
            b'8' => {
                if let Some(saved) = self.saved_cursor.clone() {
                    self.restore_cursor_state(saved);
                }
            }
            // IND — Index (move down one line, scrolling if needed)
            b'D' => {
                self.line_feed();
            }
            // NEL — Next Line
            b'E' => {
                self.cursor_col = 0;
                self.line_feed();
            }
            // RI — Reverse Index
            b'M' => {
                self.reverse_index();
            }
            // RIS — Full Reset
            b'c' => {
                self.reset();
            }
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        if params.is_empty() {
            return;
        }

        match params[0] {
            b"0" | b"2" => {
                if params.len() > 1 {
                    let parts: Vec<String> = params[1..]
                        .iter()
                        .map(|p| String::from_utf8_lossy(p).into_owned())
                        .collect();
                    let mut title: String = parts
                        .join(";")
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect();
                    if title.len() > 256 {
                        let mut end = 256;
                        while end > 0 && !title.is_char_boundary(end) {
                            end -= 1;
                        }
                        title.truncate(end);
                    }
                    if title.is_empty() {
                        self.title = None;
                    } else {
                        self.title = Some(title);
                    }
                } else {
                    self.title = None;
                }
            }
            b"9001" => {
                let (info, pending_cwd) = prompt::parse_osc_9001(&params[1..]);
                self.prompt_generation = self.prompt_generation.wrapping_add(1);
                let gen = self.prompt_generation;
                if let Some(row) = self.screen.get_mut(self.cursor_row) {
                    row.prompt = Some(Box::new(info.clone()));
                }
                self.current_prompt = Some(info);
                self.pending_git_lookup = pending_cwd.map(|p| (gen, p));
            }
            _ => {}
        }
    }
}

/// Complete VT100/ANSI terminal emulator state with scrollback, selection, alternate screen,
/// and daX native OSC 9001 prompt metadata.
pub struct TerminalState {
    parser: Parser,
    core: TerminalCore,
}

impl TerminalState {
    /// Create a new terminal grid with `cols` columns and `rows` rows (clamped to at least 1x1).
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            parser: Parser::new(),
            core: TerminalCore::new(cols, rows),
        }
    }

    /// Feed raw PTY output bytes into the VT100/ANSI state machine.
    pub fn feed_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.parser.advance(&mut self.core, byte);
        }
    }

    /// Drain queued terminal responses (such as DA1/DA2/DSR cursor position reports)
    /// that must be written back to the PTY immediately.
    pub fn take_pending_responses(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.core.pending_responses)
    }

    /// Take the latest pending asynchronous Git branch lookup `(generation, cwd)` queued by OSC 9001.
    pub fn take_pending_git_lookup(&mut self) -> Option<(u64, PathBuf)> {
        self.core.pending_git_lookup.take()
    }

    /// Apply an asynchronously resolved Git branch to the active prompt if `generation` is still current.
    pub fn apply_git_branch(&mut self, generation: u64, branch: Option<String>) {
        if generation != self.core.prompt_generation {
            return;
        }
        let sanitized = branch.and_then(|b| prompt::sanitize_git_branch(&b));
        let Some(ref mut cur) = self.core.current_prompt else {
            return;
        };
        if cur.git_branch == sanitized {
            return;
        }
        let old_prompt = cur.clone();
        cur.git_branch = sanitized.clone();

        // Update the most recent matching prompt row in screen (or scrollback if it just scrolled off).
        for row in self.core.screen.iter_mut().rev() {
            if row.prompt.as_deref() == Some(&old_prompt) {
                if let Some(rp) = row.prompt.as_deref_mut() {
                    rp.git_branch = sanitized;
                }
                return;
            }
        }
        for row in self.core.scrollback.iter_mut().rev().take(8) {
            if row.prompt.as_deref() == Some(&old_prompt) {
                if let Some(rp) = row.prompt.as_deref_mut() {
                    rp.git_branch = sanitized;
                }
                return;
            }
        }
    }

    /// Resize the visible terminal grid to `cols` x `rows`.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.core.resize(cols, rows);
    }

    /// Current column count.
    pub fn cols(&self) -> usize {
        self.core.cols
    }

    /// Current row count.
    pub fn rows(&self) -> usize {
        self.core.rows
    }

    /// Current screen cursor coordinates as `(row, col)` (0-indexed).
    pub fn cursor(&self) -> (usize, usize) {
        (self.core.cursor_row, self.core.cursor_col)
    }

    /// Whether the cursor is currently visible (`?25h` / `?25l`).
    pub fn cursor_visible(&self) -> bool {
        self.core.cursor_visible
    }

    /// Current window/tab title set via OSC 0 or OSC 2.
    pub fn title(&self) -> Option<&str> {
        self.core.title.as_deref()
    }

    /// Monotonic counter incremented each time the shell emits an OSC 9001 prompt hook.
    pub fn prompt_generation(&self) -> u64 {
        self.core.prompt_generation
    }

    /// Plain-text snapshot of the currently active terminal screen rows (trimmed per row).
    /// Used by the CLI agent delivery coordinator to detect interactive trust/onboarding prompts.
    pub fn active_screen_text(&self) -> String {
        let mut out = String::new();
        for row in &self.core.screen {
            let line: String = row.cells.iter().map(|c| c.ch).collect();
            let trimmed = line.trim_end();
            if !trimmed.is_empty() {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(trimmed);
            }
        }
        out
    }

    /// Most recent daX prompt metadata emitted via OSC 9001.
    pub fn current_prompt(&self) -> Option<&PromptInfo> {
        self.core.current_prompt.as_ref()
    }

    /// Whether the terminal is currently displaying the alternate screen buffer (`?1049h`).
    pub fn is_alt_screen(&self) -> bool {
        self.core.in_alt_screen
    }

    /// Whether DEC bracketed paste mode (`?2004h`) is currently active.
    pub fn bracketed_paste_enabled(&self) -> bool {
        self.core.bracketed_paste
    }

    /// Current scrollback offset in lines (`0` = bottom / live view).
    pub fn scroll_offset(&self) -> usize {
        if self.core.in_alt_screen {
            0
        } else {
            self.core.scroll_offset
        }
    }

    /// Maximum valid scrollback offset (number of lines in scrollback; `0` in alt-screen).
    pub fn max_scroll_offset(&self) -> usize {
        if self.core.in_alt_screen {
            0
        } else {
            self.core.scrollback.len()
        }
    }

    /// Scroll upward into history by `lines` rows.
    pub fn scroll_up(&mut self, lines: usize) {
        if self.core.in_alt_screen {
            return;
        }
        let max = self.core.scrollback.len();
        self.core.scroll_offset = self.core.scroll_offset.saturating_add(lines).min(max);
    }

    /// Scroll downward toward live output by `lines` rows.
    pub fn scroll_down(&mut self, lines: usize) {
        if self.core.in_alt_screen {
            return;
        }
        self.core.scroll_offset = self.core.scroll_offset.saturating_sub(lines);
    }

    /// Jump immediately to the live bottom of the terminal.
    pub fn scroll_to_bottom(&mut self) {
        self.core.scroll_offset = 0;
    }

    /// Total number of lines in the combined buffer (`scrollback + screen`, or `rows` in alt-screen).
    pub fn total_lines(&self) -> usize {
        if self.core.in_alt_screen {
            self.core.screen.len()
        } else {
            self.core.scrollback.len() + self.core.screen.len()
        }
    }

    /// Buffer line index of the topmost currently visible row.
    pub fn visible_start_line(&self) -> usize {
        if self.core.in_alt_screen {
            0
        } else {
            let offset = self.core.scroll_offset.min(self.core.scrollback.len());
            self.core.scrollback.len() - offset
        }
    }

    /// Up to `rows` currently visible terminal rows, accounting for `scroll_offset`.
    /// In alternate screen mode, scrollback is ignored and active alt-screen rows are returned.
    pub fn visible_rows(&self) -> Vec<&TerminalRow> {
        if self.core.in_alt_screen {
            return self.core.screen.iter().collect();
        }

        let start = self.visible_start_line();
        let total = self.total_lines();
        let end = (start + self.core.rows).min(total);
        let sb_len = self.core.scrollback.len();

        let mut out = Vec::with_capacity(end.saturating_sub(start));
        for line_idx in start..end {
            if line_idx < sb_len {
                out.push(&self.core.scrollback[line_idx]);
            } else {
                out.push(&self.core.screen[line_idx - sb_len]);
            }
        }
        out
    }

    /// Set the active text selection range in combined-buffer coordinates.
    pub fn set_selection(&mut self, start: BufferPos, end: BufferPos) {
        self.core.selection = Some((start, end));
    }

    /// Clear any active text selection.
    pub fn clear_selection(&mut self) {
        self.core.selection = None;
    }

    /// Return the normalized `(min, max)` selection bounds, if a selection is active.
    pub fn selection(&self) -> Option<(BufferPos, BufferPos)> {
        self.core
            .selection
            .map(|(a, b)| if a <= b { (a, b) } else { (b, a) })
    }

    /// Extract the selected text as right-trimmed lines joined by `\n`.
    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection()?;
        let total = self.total_lines();
        if total == 0 || start.line >= total {
            return None;
        }

        let end_line = end.line.min(total - 1);
        let mut lines = Vec::with_capacity(end_line - start.line + 1);

        for line_idx in start.line..=end_line {
            let Some(row) = self.core.row_at_buffer_line(line_idx) else {
                continue;
            };
            if row.cells.is_empty() {
                lines.push(String::new());
                continue;
            }

            let col_start = if line_idx == start.line { start.col } else { 0 };
            let col_end = if line_idx == end.line {
                end.col.min(row.cells.len() - 1)
            } else {
                row.cells.len() - 1
            };

            if col_start > col_end || col_start >= row.cells.len() {
                lines.push(String::new());
            } else {
                let raw: String = row.cells[col_start..=col_end]
                    .iter()
                    .map(|c| c.ch)
                    .collect();
                lines.push(raw.trim_end().to_string());
            }
        }

        Some(lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_text(row: &TerminalRow) -> String {
        row.cells
            .iter()
            .map(|c| c.ch)
            .collect::<String>()
            .trim_end()
            .to_string()
    }

    #[test]
    fn basic_text_crlf_backspace_tab_and_wrapping() {
        let mut term = TerminalState::new(10, 4);
        assert_eq!(term.cols(), 10);
        assert_eq!(term.rows(), 4);
        assert_eq!(term.cursor(), (0, 0));
        assert!(term.cursor_visible());

        // Basic text + backspace overwrite
        term.feed_bytes(b"hellx\x08o");
        assert_eq!(row_text(term.visible_rows()[0]), "hello");
        assert_eq!(term.cursor(), (0, 5));

        // Tab stop (8 columns): from col 5 -> col 8
        term.feed_bytes(b"\t!");
        assert_eq!(row_text(term.visible_rows()[0]), "hello   !");
        assert_eq!(term.cursor(), (0, 9));

        // CR + LF moves to next line col 0
        term.feed_bytes(b"\r\n");
        assert_eq!(term.cursor(), (1, 0));

        // Auto-wrap across 10-column boundary
        term.feed_bytes(b"0123456789AB");
        let rows = term.visible_rows();
        assert_eq!(row_text(rows[1]), "0123456789");
        assert_eq!(row_text(rows[2]), "AB");
        assert_eq!(term.cursor(), (2, 2));

        // Delayed wrap: filling exact row width followed by \r\n should NOT insert a blank line
        term.feed_bytes(b"\r\n1234567890\r\nZ");
        let rows = term.visible_rows();
        assert_eq!(row_text(rows[2]), "1234567890");
        assert_eq!(row_text(rows[3]), "Z");
        assert_eq!(term.cursor(), (3, 1));
    }

    #[test]
    fn sgr_colors_16_256_truecolor_and_flags() {
        let mut term = TerminalState::new(40, 4);

        // Bold + Red fg (31) + Blue bg (44)
        term.feed_bytes(b"\x1b[1;31;44mA");
        // Bright green fg (92) + Bright yellow bg (103) + italic (3) + underline (4) + inverse (7)
        term.feed_bytes(b"\x1b[0;3;4;7;92;103mB");
        // Clear italic (23), underline (24), inverse (27), set dim (2)
        term.feed_bytes(b"\x1b[23;24;27;2mC");
        // Normal intensity (22), default fg (39), default bg (49)
        term.feed_bytes(b"\x1b[22;39;49mD");
        // 256-color fg (196 = pure red) and 256-color bg (232 = dark gray 8,8,8)
        term.feed_bytes(b"\x1b[38;5;196;48;5;232mE");
        // TrueColor fg (12, 34, 56) and bg (200, 150, 100)
        term.feed_bytes(b"\x1b[38;2;12;34;56;48;2;200;150;100mF");
        // Full reset
        term.feed_bytes(b"\x1b[0mG");

        let cells = &term.visible_rows()[0].cells;

        // A
        assert_eq!(cells[0].ch, 'A');
        assert_eq!(cells[0].fg, theme::ANSI_16[1]);
        assert_eq!(cells[0].bg, Some(theme::ANSI_16[4]));
        assert!(cells[0].flags.bold);
        assert!(!cells[0].flags.italic);

        // B
        assert_eq!(cells[1].ch, 'B');
        assert_eq!(cells[1].fg, theme::ANSI_16[10]);
        assert_eq!(cells[1].bg, Some(theme::ANSI_16[11]));
        assert!(!cells[1].flags.bold);
        assert!(cells[1].flags.italic);
        assert!(cells[1].flags.underline);
        assert!(cells[1].flags.inverse);

        // C
        assert_eq!(cells[2].ch, 'C');
        assert!(!cells[2].flags.italic);
        assert!(!cells[2].flags.underline);
        assert!(!cells[2].flags.inverse);
        assert!(cells[2].flags.dim);

        // D
        assert_eq!(cells[3].ch, 'D');
        assert_eq!(cells[3].fg, theme::FG_DEFAULT);
        assert_eq!(cells[3].bg, None);
        assert!(!cells[3].flags.dim);

        // E (256-color)
        assert_eq!(cells[4].ch, 'E');
        assert_eq!(cells[4].fg, RgbColor::new(255, 0, 0));
        assert_eq!(cells[4].bg, Some(RgbColor::new(8, 8, 8)));

        // F (TrueColor)
        assert_eq!(cells[5].ch, 'F');
        assert_eq!(cells[5].fg, RgbColor::new(12, 34, 56));
        assert_eq!(cells[5].bg, Some(RgbColor::new(200, 150, 100)));

        // G (Reset)
        assert_eq!(cells[6].ch, 'G');
        assert_eq!(cells[6].fg, theme::FG_DEFAULT);
        assert_eq!(cells[6].bg, None);
        assert_eq!(cells[6].flags, CellFlags::default());
    }

    #[test]
    fn cursor_movement_erase_and_editing_csi() {
        let mut term = TerminalState::new(20, 5);

        // Position cursor at row 2, col 3 (1-based: 2;3 -> 0-based: 1,2)
        term.feed_bytes(b"\x1b[2;3Habcdef");
        assert_eq!(term.cursor(), (1, 8));
        assert_eq!(row_text(term.visible_rows()[1]), "  abcdef");

        // Move back 3 (D), erase to end of line (K / 0K)
        term.feed_bytes(b"\x1b[3D\x1b[K");
        assert_eq!(term.cursor(), (1, 5));
        assert_eq!(row_text(term.visible_rows()[1]), "  abc");

        // Move up 1 (A), column 1 (G), write line 0, then move down 2 (B)
        term.feed_bytes(b"\x1b[1A\x1b[1Gtop_line\x1b[2B\x1b[1Gmid_line");
        assert_eq!(row_text(term.visible_rows()[0]), "top_line");
        assert_eq!(row_text(term.visible_rows()[2]), "mid_line");

        // Insert chars (@), delete chars (P), erase chars (X)
        term.feed_bytes(b"\x1b[3;4H\x1b[2@XY");
        assert_eq!(row_text(term.visible_rows()[2]), "midXY_line");
        term.feed_bytes(b"\x1b[3;4H\x1b[2P");
        assert_eq!(row_text(term.visible_rows()[2]), "mid_line");
        term.feed_bytes(b"\x1b[3;4H\x1b[1X");
        assert_eq!(row_text(term.visible_rows()[2]), "mid line");

        // Erase entire screen (2J) + home (H)
        term.feed_bytes(b"\x1b[2J\x1b[H");
        assert_eq!(term.cursor(), (0, 0));
        for r in term.visible_rows() {
            assert_eq!(row_text(r), "");
        }

        // Cursor visibility (?25l / ?25h)
        term.feed_bytes(b"\x1b[?25l");
        assert!(!term.cursor_visible());
        term.feed_bytes(b"\x1b[?25h");
        assert!(term.cursor_visible());
    }

    #[test]
    fn scroll_region_insert_delete_lines_and_scroll_csi() {
        let mut term = TerminalState::new(10, 5);
        term.feed_bytes(b"line0\r\nline1\r\nline2\r\nline3\r\nline4");

        // Set scroll region rows 2..4 (1-based => 0-based indices 1..=3)
        term.feed_bytes(b"\x1b[2;4r");
        assert_eq!(term.cursor(), (0, 0));

        // Scroll up 1 inside region (S): line1 leaves, line2->1, line3->2, blank->3; line0 & line4 untouched
        term.feed_bytes(b"\x1b[1S");
        let rows = term.visible_rows();
        assert_eq!(row_text(rows[0]), "line0");
        assert_eq!(row_text(rows[1]), "line2");
        assert_eq!(row_text(rows[2]), "line3");
        assert_eq!(row_text(rows[3]), "");
        assert_eq!(row_text(rows[4]), "line4");

        // Scroll down 1 inside region (T): blank->1, line2->2, line3->3
        term.feed_bytes(b"\x1b[1T");
        let rows = term.visible_rows();
        assert_eq!(row_text(rows[0]), "line0");
        assert_eq!(row_text(rows[1]), "");
        assert_eq!(row_text(rows[2]), "line2");
        assert_eq!(row_text(rows[3]), "line3");
        assert_eq!(row_text(rows[4]), "line4");

        // Delete line (M) at row 2 (0-based 1)
        term.feed_bytes(b"\x1b[2;1H\x1b[1M");
        let rows = term.visible_rows();
        assert_eq!(row_text(rows[1]), "line2");
        assert_eq!(row_text(rows[2]), "line3");
        assert_eq!(row_text(rows[3]), "");

        // Insert line (L) at row 2 (0-based 1)
        term.feed_bytes(b"\x1b[2;1H\x1b[1L");
        let rows = term.visible_rows();
        assert_eq!(row_text(rows[1]), "");
        assert_eq!(row_text(rows[2]), "line2");
        assert_eq!(row_text(rows[3]), "line3");
        assert_eq!(row_text(rows[4]), "line4");
    }

    #[test]
    fn scrollback_navigation_cap_and_text_selection() {
        let mut term = TerminalState::new(20, 3);

        // Emit 6 lines (0..=5) on a 3-row screen -> 3 lines pushed to scrollback
        for i in 0..6 {
            if i > 0 {
                term.feed_bytes(b"\r\n");
            }
            term.feed_bytes(format!("row-{i}").as_bytes());
        }

        assert_eq!(term.max_scroll_offset(), 3);
        assert_eq!(term.scroll_offset(), 0);
        assert_eq!(term.total_lines(), 6);
        assert_eq!(term.visible_start_line(), 3);

        let live = term.visible_rows();
        assert_eq!(row_text(live[0]), "row-3");
        assert_eq!(row_text(live[1]), "row-4");
        assert_eq!(row_text(live[2]), "row-5");

        // Scroll up 2 lines
        term.scroll_up(2);
        assert_eq!(term.scroll_offset(), 2);
        assert_eq!(term.visible_start_line(), 1);
        let scrolled = term.visible_rows();
        assert_eq!(row_text(scrolled[0]), "row-1");
        assert_eq!(row_text(scrolled[1]), "row-2");
        assert_eq!(row_text(scrolled[2]), "row-3");

        // Scroll up past top clamps at max_scroll_offset
        term.scroll_up(100);
        assert_eq!(term.scroll_offset(), 3);
        assert_eq!(term.visible_start_line(), 0);
        assert_eq!(row_text(term.visible_rows()[0]), "row-0");

        // Scroll down 1 and then jump to bottom
        term.scroll_down(1);
        assert_eq!(term.scroll_offset(), 2);
        term.scroll_to_bottom();
        assert_eq!(term.scroll_offset(), 0);

        // Selection normalization (reversed start/end) across scrollback and live screen
        term.set_selection(BufferPos { line: 4, col: 4 }, BufferPos { line: 1, col: 2 });
        assert_eq!(
            term.selection(),
            Some((BufferPos { line: 1, col: 2 }, BufferPos { line: 4, col: 4 }))
        );
        assert_eq!(
            term.selected_text().as_deref(),
            Some("w-1\nrow-2\nrow-3\nrow-4")
        );

        // Single-line partial selection
        term.set_selection(BufferPos { line: 0, col: 0 }, BufferPos { line: 0, col: 2 });
        assert_eq!(term.selected_text().as_deref(), Some("row"));

        term.clear_selection();
        assert_eq!(term.selection(), None);
        assert_eq!(term.selected_text(), None);

        // CSI 3J clears scrollback
        term.feed_bytes(b"\x1b[3J");
        assert_eq!(term.max_scroll_offset(), 0);
        assert_eq!(term.total_lines(), 3);
    }

    #[test]
    fn scrollback_ring_buffer_caps_at_5000() {
        let mut term = TerminalState::new(10, 2);
        for i in 0..(MAX_SCROLLBACK + 25) {
            term.feed_bytes(format!("L{i}\r\n").as_bytes());
        }
        assert_eq!(term.max_scroll_offset(), MAX_SCROLLBACK);
        assert_eq!(term.total_lines(), MAX_SCROLLBACK + 2);
    }

    #[test]
    fn osc_title_and_9001_prompt_parsing_and_row_attachment() {
        let mut term = TerminalState::new(80, 10);

        // OSC 0 sets title
        term.feed_bytes(b"\x1b]0;daX - bash\x07");
        assert_eq!(term.title(), Some("daX - bash"));

        // OSC 2 updates title (ST terminated)
        term.feed_bytes(b"\x1b]2;project;main\x1b\\");
        assert_eq!(term.title(), Some("project;main"));

        // Move to row 2 and emit OSC 9001 with explicit git branch
        term.feed_bytes(b"\r\n\r\n");
        assert_eq!(term.cursor(), (2, 0));
        term.feed_bytes(b"\x1b]9001;user=alice;cwd=D:\\work\\dax;ms=42;exit=0;git=main\x07");

        let expected = PromptInfo {
            user: "alice".to_string(),
            cwd: "D:\\work\\dax".to_string(),
            duration_ms: 42,
            exit_code: 0,
            git_branch: Some("main".to_string()),
        };
        assert_eq!(term.current_prompt(), Some(&expected));
        assert_eq!(term.visible_rows()[2].prompt.as_deref(), Some(&expected));
        assert_eq!(term.visible_rows()[0].prompt, None);

        // Typing on the same row preserves the attached prompt metadata
        term.feed_bytes(b"cargo test");
        assert_eq!(row_text(term.visible_rows()[2]), "cargo test");
        assert_eq!(term.visible_rows()[2].prompt.as_deref(), Some(&expected));

        // Zsh ZLE emits `\r\x1b[J` (ED 0 at col 0) when refreshing a prompt line;
        // the current row's pill must survive while rows below are cleared.
        term.feed_bytes(b"\r\x1b[J");
        assert_eq!(row_text(term.visible_rows()[2]), "");
        assert_eq!(term.visible_rows()[2].prompt.as_deref(), Some(&expected));

        // Full screen clear (ED 2) clears all prompt pills.
        term.feed_bytes(b"\x1b[2J\x1b[3;1H");
        assert_eq!(term.visible_rows()[2].prompt, None);

        // Verify home shortening & MSYS conversion + pure-Rust .git/HEAD detection via helper
        let home = Some("C:\\Users\\alice");
        #[cfg(windows)]
        {
            assert_eq!(prompt::shorten_cwd_for_display("/c/Users/alice", home), "~");
            assert_eq!(
                prompt::shorten_cwd_for_display("/c/Users/alice/projects/dax", home),
                "~/projects/dax"
            );
        }
        assert_eq!(
            prompt::shorten_cwd_for_display("C:\\Users\\alice\\projects\\dax\\", home),
            "~/projects/dax"
        );

        // Real repo check using current workspace manifest dir
        let manifest_dir = env!("CARGO_MANIFEST_DIR");
        let detected = prompt::read_git_branch(std::path::Path::new(manifest_dir));
        assert!(
            detected.is_some(),
            "expected to detect git branch for workspace {manifest_dir}"
        );

        // OSC 9001 without git= queues an async git lookup without performing sync filesystem I/O
        let osc = format!("\x1b]9001;user=dev;cwd={manifest_dir};ms=7;exit=127\x07");
        term.feed_bytes(b"\r\n");
        term.feed_bytes(osc.as_bytes());
        let info = term.current_prompt().expect("prompt should be set");
        assert_eq!(info.user, "dev");
        assert_eq!(info.duration_ms, 7);
        assert_eq!(info.exit_code, 127);
        assert_eq!(info.git_branch, None);

        let (gen, lookup_path) = term
            .take_pending_git_lookup()
            .expect("expected pending async git lookup");
        assert_eq!(lookup_path, std::path::PathBuf::from(manifest_dir));
        let resolved = crate::shell::detect_git_branch(&lookup_path);
        assert_eq!(resolved, detected);
        term.apply_git_branch(gen, resolved);

        let info_after = term.current_prompt().expect("prompt should be set");
        assert_eq!(info_after.git_branch, detected);
        assert_eq!(term.visible_rows()[3].prompt.as_deref(), Some(info_after));
    }

    #[test]
    fn alt_screen_enter_and_exit_preserves_primary_and_ignores_scrollback() {
        let mut term = TerminalState::new(20, 4);

        // Populate primary screen + scrollback
        term.feed_bytes(b"old0\r\nold1\r\nprimary0\r\nprimary1\r\nprimary2\r\nprimary3");
        assert_eq!(term.max_scroll_offset(), 2);
        assert_eq!(term.cursor(), (3, 8));
        assert!(!term.is_alt_screen());

        // Enter alternate screen (?1049h)
        term.feed_bytes(b"\x1b[?1049h");
        assert!(term.is_alt_screen());
        assert_eq!(term.cursor(), (0, 0));
        assert_eq!(term.max_scroll_offset(), 0);
        assert_eq!(term.scroll_offset(), 0);
        assert_eq!(term.total_lines(), 4);
        assert_eq!(term.visible_start_line(), 0);
        for r in term.visible_rows() {
            assert_eq!(row_text(r), "");
        }

        // Write & scroll inside alt screen — scrollback must stay untouched
        term.feed_bytes(b"vim0\r\nvim1\r\nvim2\r\nvim3\r\nvim4");
        assert_eq!(row_text(term.visible_rows()[0]), "vim1");
        assert_eq!(row_text(term.visible_rows()[3]), "vim4");
        term.scroll_up(5);
        assert_eq!(term.scroll_offset(), 0);

        // Leave alternate screen (?1049l) — primary content, cursor, and scrollback restored
        term.feed_bytes(b"\x1b[?1049l");
        assert!(!term.is_alt_screen());
        assert_eq!(term.cursor(), (3, 8));
        assert_eq!(term.max_scroll_offset(), 2);
        assert_eq!(row_text(term.visible_rows()[0]), "primary0");
        assert_eq!(row_text(term.visible_rows()[1]), "primary1");
        assert_eq!(row_text(term.visible_rows()[2]), "primary2");
        assert_eq!(row_text(term.visible_rows()[3]), "primary3");
    }

    #[test]
    fn resize_adjusts_grid_and_clamps_cursor() {
        let mut term = TerminalState::new(10, 4);
        term.feed_bytes(b"r0\r\nr1\r\nr2\r\nr3");
        assert_eq!(term.cursor(), (3, 2));

        // Shrink height: top rows pushed into scrollback so cursor stays visible
        term.resize(6, 2);
        assert_eq!(term.cols(), 6);
        assert_eq!(term.rows(), 2);
        assert_eq!(term.cursor(), (1, 2));
        assert_eq!(term.max_scroll_offset(), 2);
        assert_eq!(row_text(term.visible_rows()[0]), "r2");
        assert_eq!(row_text(term.visible_rows()[1]), "r3");

        // Grow height & width
        term.resize(12, 4);
        assert_eq!(term.cols(), 12);
        assert_eq!(term.rows(), 4);
        assert_eq!(term.visible_rows().len(), 4);
        assert_eq!(term.visible_rows()[0].cells.len(), 12);
    }

    #[test]
    fn csi_e_f_d_erase_modes_and_colon_sgr() {
        let mut term = TerminalState::new(12, 4);

        // HVP (f), CNL (E), CPL (F), VPA (d)
        term.feed_bytes(b"\x1b[1;4fA\x1b[2EB\x1b[1FC\x1b[4d\x1b[3GD");
        assert_eq!(row_text(term.visible_rows()[0]), "   A");
        assert_eq!(row_text(term.visible_rows()[1]), "C");
        assert_eq!(row_text(term.visible_rows()[2]), "B");
        assert_eq!(row_text(term.visible_rows()[3]), "  D");

        // EL 1 (start to cursor inclusive) and EL 2 (whole line)
        term.feed_bytes(b"\x1b[1;1H0123456789");
        term.feed_bytes(b"\x1b[1;4H\x1b[1K");
        assert_eq!(row_text(term.visible_rows()[0]), "    456789");
        term.feed_bytes(b"\x1b[2K");
        assert_eq!(row_text(term.visible_rows()[0]), "");

        // ED 0 (cursor to end) and ED 1 (start to cursor)
        term.feed_bytes(b"\x1b[Hline0\r\nline1\r\nline2\r\nline3");
        term.feed_bytes(b"\x1b[3;3H\x1b[0J");
        assert_eq!(row_text(term.visible_rows()[0]), "line0");
        assert_eq!(row_text(term.visible_rows()[1]), "line1");
        assert_eq!(row_text(term.visible_rows()[2]), "li");
        assert_eq!(row_text(term.visible_rows()[3]), "");

        term.feed_bytes(b"\x1b[2;3H\x1b[1J");
        assert_eq!(row_text(term.visible_rows()[0]), "");
        assert_eq!(row_text(term.visible_rows()[1]), "   e1");
        assert_eq!(row_text(term.visible_rows()[2]), "li");

        // Colon-separated SGR 256-color and TrueColor (including ISO colorspace form)
        term.feed_bytes(b"\x1b[2J\x1b[H\x1b[38:5:196;48:2::10:20:30mX\x1b[38:2:1:2:3mY");
        let cells = &term.visible_rows()[0].cells;
        assert_eq!(cells[0].ch, 'X');
        assert_eq!(cells[0].fg, RgbColor::new(255, 0, 0));
        assert_eq!(cells[0].bg, Some(RgbColor::new(10, 20, 30)));
        assert_eq!(cells[1].ch, 'Y');
        assert_eq!(cells[1].fg, RgbColor::new(1, 2, 3));
    }

    #[test]
    fn utf8_zero_dimensions_and_alt_screen_resize() {
        // Zero-dimension clamping should never panic
        let mut tiny = TerminalState::new(0, 0);
        assert_eq!(tiny.cols(), 1);
        assert_eq!(tiny.rows(), 1);
        tiny.feed_bytes("é❯".as_bytes());
        assert_eq!(tiny.visible_rows()[0].cells[0].ch, '❯');
        tiny.resize(0, 0);
        assert_eq!(tiny.cols(), 1);
        assert_eq!(tiny.rows(), 1);

        // Resize while inside alt-screen reconciles primary screen upon exit
        let mut term = TerminalState::new(10, 4);
        term.feed_bytes(b"hello");
        term.feed_bytes(b"\x1b[?1049h");
        term.resize(15, 6);
        term.feed_bytes(b"\x1b[?1049l");
        assert!(!term.is_alt_screen());
        assert_eq!(term.cols(), 15);
        assert_eq!(term.rows(), 6);
        assert_eq!(term.visible_rows().len(), 6);
        assert_eq!(term.visible_rows()[0].cells.len(), 15);
        assert_eq!(term.visible_rows()[0].logical_cols, 15);
        assert_eq!(row_text(term.visible_rows()[0]), "hello");

        // Narrower resize while in alt-screen shrinks restored primary logical_cols too
        term.feed_bytes(b"\x1b[?1049h");
        term.resize(8, 3);
        term.feed_bytes(b"\x1b[?1049l");
        assert_eq!(term.cols(), 8);
        assert_eq!(term.visible_rows()[0].cells.len(), 8);
        assert_eq!(term.visible_rows()[0].logical_cols, 8);
    }

    #[test]
    fn osc_9001_malformed_worktree_and_detached_head() {
        let mut term = TerminalState::new(40, 4);
        // Malformed numeric fields fall back safely without panicking
        term.feed_bytes(b"\x1b]9001;user=bob;cwd=~/dev;ms=notanumber;exit=oops\x07");
        let p = term.current_prompt().expect("prompt present");
        assert_eq!(p.user, "bob");
        assert_eq!(p.cwd, "~/dev");
        assert_eq!(p.duration_ms, 0);
        assert_eq!(p.exit_code, 0);

        // Create temporary fake git worktree + detached HEAD to verify pure-Rust reader
        let base = std::env::temp_dir().join(format!("dax_term_git_test_{}", std::process::id()));
        let gitdir = base.join("actual_gitdir");
        let worktree = base.join("wt");
        let nested = worktree.join("sub").join("dir");
        let _ = std::fs::create_dir_all(&gitdir);
        let _ = std::fs::create_dir_all(&nested);
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", gitdir.display()),
        )
        .unwrap();
        std::fs::write(gitdir.join("HEAD"), "ref: refs/heads/feat/test-branch\n").unwrap();

        assert_eq!(
            prompt::read_git_branch(&nested).as_deref(),
            Some("feat/test-branch")
        );

        // Detached HEAD returns 7-char short SHA
        std::fs::write(
            gitdir.join("HEAD"),
            "0123456789abcdef0123456789abcdef01234567\n",
        )
        .unwrap();
        assert_eq!(prompt::read_git_branch(&nested).as_deref(), Some("0123456"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn responds_to_da1_da2_and_dsr_queries() {
        let mut term = TerminalState::new(80, 24);
        term.feed_bytes(b"\x1b[3;5H\x1b[c\x1b[>c\x1b[5n\x1b[6n");
        let replies = term.take_pending_responses();
        assert_eq!(
            replies,
            vec![
                b"\x1b[?1;0c".to_vec(),
                b"\x1b[>0;10;1c".to_vec(),
                b"\x1b[0n".to_vec(),
                b"\x1b[3;5R".to_vec(),
            ]
        );
        assert!(term.take_pending_responses().is_empty());
    }

    #[test]
    fn bracketed_paste_mode_toggles_and_resets() {
        let mut term = TerminalState::new(80, 24);
        assert!(!term.bracketed_paste_enabled());

        term.feed_bytes(b"\x1b[?2004h");
        assert!(term.bracketed_paste_enabled());

        term.feed_bytes(b"\x1b[?2004l");
        assert!(!term.bracketed_paste_enabled());

        term.feed_bytes(b"\x1b[?2004h\x1bc");
        assert!(!term.bracketed_paste_enabled());
    }

    #[test]
    fn scrollback_viewport_stays_anchored_when_new_output_arrives() {
        let mut term = TerminalState::new(20, 3);
        for i in 0..6 {
            if i > 0 {
                term.feed_bytes(b"\r\n");
            }
            term.feed_bytes(format!("row-{i}").as_bytes());
        }
        term.scroll_up(2);
        assert_eq!(row_text(term.visible_rows()[0]), "row-1");

        // New lines arrive while scrolled up: visible top row must stay on "row-1"
        term.feed_bytes(b"\r\nrow-6\r\nrow-7");
        assert_eq!(row_text(term.visible_rows()[0]), "row-1");
        assert_eq!(term.scroll_offset(), 4);
    }

    #[test]
    fn recycled_row_resets_content_prompt_and_background() {
        let mut term = TerminalState::new(120, 2);
        term.feed_bytes(b"\x1b]9001;user=alice;cwd=/tmp;exit=0\x07old\r\nline");
        let original = term.visible_rows()[0].cells.as_ptr();
        term.feed_bytes(b"\x1b[44m\r\n");
        let row = term.visible_rows()[1];
        assert_eq!(row.cells.as_ptr(), original);
        assert!(row.prompt.is_none());
        assert_eq!(row.cells.len(), 120);
        let blank = Cell {
            bg: Some(theme::ANSI_16[4]),
            ..Cell::default()
        };
        assert!(row.cells.iter().all(|cell| *cell == blank));
    }

    #[test]
    fn selective_scrollback_compaction_shrinks_sparse_and_blank_rows_only() {
        let mut term = TerminalState::new(135, 3);

        // 1. Short line (30 chars in 135 cols) -> compacted
        let short_line = "x".repeat(30);
        // 2. Empty line -> compacted to capacity 0
        // 3. Nearly full line (130 chars in 135 cols) -> NOT compacted (avoids costly shrink)
        let nearly_full_line = "y".repeat(130);
        // 4. Preserve all ten styled spaces after "hi".
        term.feed_bytes(short_line.as_bytes());
        term.feed_bytes(b"\r\n\r\n");
        term.feed_bytes(nearly_full_line.as_bytes());
        term.feed_bytes(b"\r\n");
        term.feed_bytes(b"hi\x1b[44m");
        term.feed_bytes(" ".repeat(10).as_bytes());
        term.feed_bytes(b"\x1b[0m\r\n\r\n\r\n");

        // Scroll up to inspect the first 4 pushed scrollback rows
        term.scroll_up(term.max_scroll_offset());
        let rows = term.visible_rows();
        assert_eq!(rows[0].cells.len(), 30);
        assert_eq!(rows[0].cells.capacity(), 30);
        assert_eq!(rows[0].logical_cols, 135);
        assert_eq!(row_text(rows[0]), short_line);

        assert_eq!(rows[1].cells.len(), 0);
        assert_eq!(rows[1].cells.capacity(), 0);
        assert_eq!(rows[1].logical_cols, 135);

        assert_eq!(rows[2].cells.len(), 135);
        assert_eq!(rows[2].cells.capacity(), 135);
        assert_eq!(rows[2].logical_cols, 135);
        assert_eq!(row_text(rows[2]), nearly_full_line);

        // Live screen rows remain full width (135 cells)
        term.scroll_to_bottom();
        for live in term.visible_rows() {
            assert_eq!(live.cells.len(), 135);
            assert_eq!(live.logical_cols, 135);
        }

        // Styled trailing blanks are preserved in scrollback
        term.scroll_up(term.max_scroll_offset() - 3);
        let styled_row = term.visible_rows()[0];
        assert_eq!(styled_row.cells.len(), 12);
        assert_eq!(styled_row.cells.capacity(), 12);
        assert_eq!(styled_row.cells[11].bg, Some(theme::ANSI_16[4]));
    }

    #[test]
    fn compacted_scrollback_preserves_prompt_selection_copy_and_resize() {
        let mut term = TerminalState::new(120, 4);
        // Resize to 135 cols (screen Vec capacity may grow to 240)
        term.resize(135, 4);

        // Attach OSC 9001 prompt metadata on row 0, then scroll it into scrollback
        term.feed_bytes(
            b"\x1b]9001;user=alice;cwd=/tmp/repo;branch=main;exit=0\x07$ echo ok\r\n\r\nnext\r\n1\r\n2\r\n3",
        );

        term.scroll_up(term.max_scroll_offset());
        let rows = term.visible_rows();
        let prompt_row = rows[0];
        assert!(prompt_row.prompt.is_some());
        assert_eq!(prompt_row.prompt.as_ref().unwrap().user, "alice");
        assert_eq!(prompt_row.cells.capacity(), 9);
        assert_eq!(prompt_row.logical_cols, 135);

        // Selection spanning compacted prompt row, blank row (0 cells), and text row
        term.set_selection(
            BufferPos { line: 0, col: 2 },
            BufferPos { line: 2, col: 10 },
        );
        assert_eq!(term.selected_text().as_deref(), Some("echo ok\n\nnext"));
    }
}
