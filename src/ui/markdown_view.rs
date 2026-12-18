//! Editorial dark-themed native Markdown viewer for daX (Warp-inspired read-only preview).

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{Cursor, Read};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use eframe::egui::{
    self, pos2, text::LayoutJob, vec2, Align, Align2, Color32, ColorImage, CornerRadius,
    CursorIcon, FontFamily, FontId, Frame, Id, Layout, Margin, Pos2, Rect, RichText, ScrollArea,
    Sense, Stroke, StrokeKind, TextFormat, TextureHandle, TextureOptions, UiBuilder,
};

use crate::agents::{AgentTargetSummary, SendToAgentEvent};
use crate::markdown::selection::{
    build_raw_view_region, extract_selected_markdown, word_bounds_at, CharSourceSpan, DocCursor,
    DocSelection, InlineWrapper, RegionKind, SelectableRegion, SelectedFragment,
};
use crate::markdown::{
    classify_image_source, load_markdown_file, parse_markdown, resolve_link_target,
    search_document, Block, BlockNode, ImageSource, Inline, InlineNode, LinkTarget,
    MarkdownDocument, MarkdownLoadOutcome, MarkdownLoadRequest, MarkdownLoadResult, SearchMatch,
    TableAlign, TableCell, MAX_IMAGE_BYTES,
};
use crate::shell::shorten_path;
use crate::types::theme;
use crate::ui::input::copy_to_clipboard;
use crate::ui::pills::color32;

const TOOLBAR_HEIGHT: f32 = 38.0;
const SEARCHBAR_HEIGHT: f32 = 38.0;
const TOC_WIDTH: f32 = 228.0;
const MAX_READING_WIDTH: f32 = 820.0;
const WATCH_INTERVAL_SECS: f64 = 0.75;
const RELOAD_BADGE_SECS: f64 = 2.2;
const COPY_FEEDBACK_SECS: f64 = 1.6;
const MAX_IMAGE_DIMENSION: u32 = 4096;
const MAX_IMAGE_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_IMAGE_CACHE_BYTES: usize = 128 * 1024 * 1024;
const MAX_IMAGE_CACHE_ENTRIES: usize = 64;

const DOUBLE_CLICK_WINDOW_SECS: f64 = 0.42;
const DOUBLE_CLICK_MAX_DIST: f32 = 6.0;

#[derive(Debug, Clone)]
struct PendingMarkdownLoad {
    is_auto_reload: bool,
    if_modified_since: Option<SystemTime>,
}

#[derive(Debug, Clone)]
struct AgentMenuState {
    anchor_pos: Option<Pos2>,
    highlighted_idx: usize,
}

/// Actions emitted by the Markdown viewer to the root `DaxApp`.
#[derive(Debug, Default)]
pub struct MarkdownViewActions {
    pub open_file_dialog: bool,
    pub open_markdown_new_tab: Option<PathBuf>,
    pub open_terminal_in_dir: Option<PathBuf>,
    pub send_to_agent: Option<SendToAgentEvent>,
}

/// Persistent state for a single open Markdown tab.
pub struct MarkdownTabState {
    pub path: PathBuf,
    pub doc: Option<Arc<MarkdownDocument>>,
    pub load_error: Option<String>,
    last_modified: Option<SystemTime>,
    last_watch_check: f64,
    reloaded_at: Option<f64>,
    load_generation: u64,
    pending_load: Option<PendingMarkdownLoad>,
    watch_in_flight: bool,
    toc_initialized: bool,
    pub raw_mode: bool,
    pub toc_open: bool,
    pub search_open: bool,
    pub search_focus_requested: bool,
    pub search_query: String,
    search_cached_query: String,
    search_matches: Vec<SearchMatch>,
    search_total_hits: usize,
    search_active_idx: usize,
    scroll_to_block: Option<usize>,
    pending_scroll_delta: f32,
    scroll_to_top: bool,
    scroll_to_bottom: bool,
    copied_block_feedback: Option<(usize, f64)>,
    copied_raw_at: Option<f64>,
    back_history: Vec<PathBuf>,
    forward_history: Vec<PathBuf>,
    image_cache: HashMap<PathBuf, Result<(TextureHandle, usize), String>>,
    image_cache_order: VecDeque<PathBuf>,
    image_cache_bytes: usize,
    status_notice: Option<(String, f64)>,
    pub selection: Option<DocSelection>,
    is_dragging_selection: bool,
    last_regions: Vec<SelectableRegion>,
    last_click_at: f64,
    last_click_pos: Option<Pos2>,
    click_streak: u8,
    agent_menu: Option<AgentMenuState>,
}

impl MarkdownTabState {
    fn base(path: &Path, now: f64) -> Self {
        Self {
            path: path.to_path_buf(),
            doc: None,
            load_error: None,
            last_modified: None,
            last_watch_check: now,
            reloaded_at: None,
            load_generation: 0,
            pending_load: None,
            watch_in_flight: false,
            toc_initialized: false,
            raw_mode: false,
            toc_open: false,
            search_open: false,
            search_focus_requested: false,
            search_query: String::new(),
            search_cached_query: String::new(),
            search_matches: Vec::new(),
            search_total_hits: 0,
            search_active_idx: 0,
            scroll_to_block: None,
            pending_scroll_delta: 0.0,
            scroll_to_top: false,
            scroll_to_bottom: false,
            copied_block_feedback: None,
            copied_raw_at: None,
            back_history: Vec::new(),
            forward_history: Vec::new(),
            image_cache: HashMap::new(),
            image_cache_order: VecDeque::new(),
            image_cache_bytes: 0,
            status_notice: None,
            selection: None,
            is_dragging_selection: false,
            last_regions: Vec::new(),
            last_click_at: -10.0,
            last_click_pos: None,
            click_streak: 0,
            agent_menu: None,
        }
    }

    /// Synchronously load a Markdown file from disk (primarily for tests or fallback).
    pub fn open(path: &Path, now: f64) -> Self {
        let mut state = Self::base(path, now);
        state.reload_from_disk(now, false);
        state
    }

    /// Initialize a Markdown tab and queue a non-blocking background load via `MarkdownLoader`.
    pub fn open_deferred(path: &Path, now: f64) -> Self {
        let mut state = Self::base(path, now);
        state.request_reload(now, false);
        state
    }

    /// Short tab title (filename).
    pub fn display_title(&self) -> String {
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Markdown")
            .to_owned()
    }

    /// Queue a non-blocking reload of the current file on the background `MarkdownLoader` worker.
    pub fn request_reload(&mut self, now: f64, is_auto: bool) {
        self.load_generation = self.load_generation.wrapping_add(1);
        self.pending_load = Some(PendingMarkdownLoad {
            is_auto_reload: is_auto,
            if_modified_since: None,
        });
        self.watch_in_flight = false;
        self.last_watch_check = now;
    }

    /// Take the next pending background load or periodic mtime-check request for `MarkdownLoader`.
    pub fn take_background_load_request(
        &mut self,
        tab_id: u64,
        now: f64,
    ) -> Option<MarkdownLoadRequest> {
        if let Some(pending) = self.pending_load.take() {
            return Some(MarkdownLoadRequest {
                tab_id,
                generation: self.load_generation,
                path: self.path.clone(),
                is_auto_reload: pending.is_auto_reload,
                if_modified_since: pending.if_modified_since,
            });
        }

        if !self.watch_in_flight && now - self.last_watch_check >= WATCH_INTERVAL_SECS {
            self.last_watch_check = now;
            if let Some(prev_mtime) = self.last_modified {
                self.watch_in_flight = true;
                return Some(MarkdownLoadRequest {
                    tab_id,
                    generation: self.load_generation,
                    path: self.path.clone(),
                    is_auto_reload: true,
                    if_modified_since: Some(prev_mtime),
                });
            }
        }
        None
    }

    /// Apply a completed background load result, discarding stale generations.
    pub fn apply_load_result(&mut self, result: MarkdownLoadResult, now: f64) {
        if result.generation != self.load_generation {
            return;
        }
        self.watch_in_flight = false;
        self.last_watch_check = now;

        match result.outcome {
            MarkdownLoadOutcome::Unchanged => {}
            MarkdownLoadOutcome::Loaded {
                path,
                doc,
                modified,
            } => {
                self.apply_loaded_document(path, doc, modified, now, result.is_auto_reload);
            }
            MarkdownLoadOutcome::Error(err) => {
                self.load_error = Some(err);
            }
        }
    }

    fn apply_loaded_document(
        &mut self,
        resolved: PathBuf,
        doc: Arc<MarkdownDocument>,
        mtime: Option<SystemTime>,
        now: f64,
        is_auto: bool,
    ) {
        self.path = resolved;
        self.last_modified = mtime;
        if !self.toc_initialized {
            self.toc_open = doc.toc.len() >= 3;
            self.toc_initialized = true;
        }
        self.doc = Some(doc);
        self.load_error = None;
        self.image_cache.clear();
        self.image_cache_order.clear();
        self.image_cache_bytes = 0;
        self.clear_selection();
        self.recompute_search(true);
        if is_auto {
            self.reloaded_at = Some(now);
        }
    }

    /// Synchronously reload the current file from disk, refreshing AST, TOC, and search matches.
    pub fn reload_from_disk(&mut self, now: f64, is_auto: bool) {
        self.load_generation = self.load_generation.wrapping_add(1);
        self.pending_load = None;
        self.watch_in_flight = false;
        match load_markdown_file(&self.path) {
            Ok((resolved, content, mtime)) => {
                let doc = Arc::new(parse_markdown(&content));
                self.apply_loaded_document(resolved, doc, mtime, now, is_auto);
            }
            Err(err) => {
                self.load_error = Some(err);
            }
        }
        self.last_watch_check = now;
    }

    /// Poll `mtime` synchronously (fallback when background `MarkdownLoader` is unavailable).
    pub fn poll_file_changes(&mut self, now: f64) -> bool {
        if now - self.last_watch_check < WATCH_INTERVAL_SECS {
            return false;
        }
        self.last_watch_check = now;
        let Ok(meta) = fs::metadata(&self.path) else {
            return false;
        };
        let Ok(mtime) = meta.modified() else {
            return false;
        };
        if self.last_modified.is_some_and(|prev| prev != mtime) {
            self.reload_from_disk(now, true);
            return true;
        }
        false
    }

    /// Extract the active selection with its original Markdown formatting preserved.
    pub fn selected_fragment(&self) -> Option<SelectedFragment> {
        let doc = self.doc.as_ref()?;
        let selection = self.selection?;
        extract_selected_markdown(&doc.raw, &self.last_regions, selection)
    }

    /// Returns `true` when there is a non-empty text selection in the Markdown viewer.
    pub fn has_selection(&self) -> bool {
        self.selection.is_some_and(|s| !s.is_empty())
    }

    /// Clear any active text selection and close any open selection menu.
    pub fn clear_selection(&mut self) {
        self.selection = None;
        self.is_dragging_selection = false;
        self.agent_menu = None;
    }

    /// Select the entire currently rendered document (`Ctrl+A` / `Cmd+A`).
    pub fn select_all(&mut self) {
        let Some(last) = self.last_regions.last() else {
            return;
        };
        self.selection = Some(DocSelection::new(
            DocCursor::new(0, 0),
            DocCursor::new(last.region_idx, last.char_len),
        ));
        self.is_dragging_selection = false;
    }

    /// Open the "Send to CLI Agent" context menu / quick picker if text is selected.
    pub fn open_agent_menu(&mut self, anchor_pos: Option<Pos2>) {
        if !self.has_selection() {
            return;
        }
        self.agent_menu = Some(AgentMenuState {
            anchor_pos,
            highlighted_idx: 0,
        });
    }

    /// Close the "Send to CLI Agent" menu while preserving the active selection.
    pub fn close_agent_menu(&mut self) {
        self.agent_menu = None;
    }

    /// Returns `true` while the "Send to CLI Agent" context menu / quick picker is open.
    pub fn is_agent_menu_open(&self) -> bool {
        self.agent_menu.is_some()
    }

    /// Move the highlighted item inside the open agent menu (wraps around).
    pub fn move_agent_menu_highlight(&mut self, delta: isize, agent_count: usize) {
        if agent_count == 0 {
            return;
        }
        if let Some(menu) = &mut self.agent_menu {
            let cur = menu.highlighted_idx.min(agent_count - 1) as isize;
            let next = (cur + delta).rem_euclid(agent_count as isize) as usize;
            menu.highlighted_idx = next;
        }
    }

    /// Build a `SendToAgentEvent` from the currently selected Markdown fragment.
    pub fn build_send_to_agent_event(
        &self,
        agent: &AgentTargetSummary,
    ) -> Option<SendToAgentEvent> {
        let fragment = self.selected_fragment()?;
        let text = fragment.markdown;
        if text.trim().is_empty() {
            return None;
        }
        Some(SendToAgentEvent {
            agent_id: agent.id.clone(),
            agent_label: agent.label.clone(),
            text,
            source_file: Some(self.path.clone()),
        })
    }

    /// Confirm the currently highlighted agent (or an explicit index) from keyboard navigation,
    /// closing the menu and returning the emitted `SendToAgentEvent`.
    pub fn confirm_agent_menu_index(
        &mut self,
        index: Option<usize>,
        agents: &[AgentTargetSummary],
    ) -> Option<SendToAgentEvent> {
        let menu = self.agent_menu.as_ref()?;
        let target_idx = index.unwrap_or(menu.highlighted_idx);
        let agent = agents.get(target_idx)?;
        let event = self.build_send_to_agent_event(agent);
        self.agent_menu = None;
        event
    }

    /// Display a transient status toast at the bottom-right of this Markdown tab.
    pub fn set_status_notice(&mut self, msg: impl Into<String>, now: f64) {
        self.status_notice = Some((msg.into(), now));
    }

    /// Copy the currently selected fragment as clean original Markdown to the system clipboard.
    pub fn copy_selection_markdown(&mut self, ctx: &egui::Context, now: f64) -> bool {
        let Some(fragment) = self.selected_fragment() else {
            return false;
        };
        let char_count = fragment.markdown.chars().count();
        if !copy_to_clipboard(&fragment.markdown) {
            ctx.copy_text(fragment.markdown);
        }
        self.status_notice = Some((format!("Copied Markdown ({char_count} chars)"), now));
        true
    }

    /// Copy the currently selected fragment as rendered plain text to the system clipboard.
    pub fn copy_selection_plain_text(&mut self, ctx: &egui::Context, now: f64) -> bool {
        let Some(fragment) = self.selected_fragment() else {
            return false;
        };
        let char_count = fragment.plain_text.chars().count();
        if !copy_to_clipboard(&fragment.plain_text) {
            ctx.copy_text(fragment.plain_text);
        }
        self.status_notice = Some((format!("Copied plain text ({char_count} chars)"), now));
        true
    }

    /// Navigate to another local `.md` file in the same tab (recording Back/Forward history).
    pub fn navigate_to(&mut self, target: PathBuf, anchor: Option<String>, now: f64) {
        if target != self.path {
            self.back_history.push(self.path.clone());
            self.forward_history.clear();
            self.path = target;
            self.toc_initialized = false;
            self.clear_selection();
            self.request_reload(now, false);
            self.scroll_to_top = anchor.is_none();
        }
        if let Some(slug) = anchor {
            self.jump_to_slug(&slug);
        }
    }

    /// Open and focus the inline search bar (`Ctrl+F` / `Cmd+F`).
    pub fn open_search(&mut self) {
        self.search_open = true;
        self.search_focus_requested = true;
    }

    /// Close the inline search bar (`Escape`).
    pub fn close_search(&mut self) {
        self.search_open = false;
        self.search_focus_requested = false;
    }

    /// Queue a smooth keyboard scroll delta (positive = scroll down, negative = scroll up).
    pub fn queue_scroll_delta(&mut self, dy: f32) {
        self.pending_scroll_delta += dy;
    }

    pub fn scroll_home(&mut self) {
        self.scroll_to_top = true;
    }

    pub fn scroll_end(&mut self) {
        self.scroll_to_bottom = true;
    }

    fn jump_to_slug(&mut self, slug: &str) {
        if let Some(doc) = &self.doc {
            if let Some(entry) = doc.toc.iter().find(|e| e.slug == slug) {
                self.scroll_to_block = Some(entry.block_index);
            }
        }
    }

    fn recompute_search(&mut self, force: bool) {
        if !force && self.search_query == self.search_cached_query {
            return;
        }
        self.search_cached_query = self.search_query.clone();
        if let Some(doc) = &self.doc {
            let (matches, total) = search_document(doc, &self.search_query);
            self.search_matches = matches;
            self.search_total_hits = total;
            self.search_active_idx = 0;
            if let Some(first) = self.search_matches.first() {
                self.scroll_to_block = Some(first.block_index);
            }
        } else {
            self.search_matches.clear();
            self.search_total_hits = 0;
            self.search_active_idx = 0;
        }
    }

    fn step_search(&mut self, forward: bool) {
        if self.search_matches.is_empty() {
            return;
        }
        let n = self.search_matches.len();
        self.search_active_idx = if forward {
            (self.search_active_idx + 1) % n
        } else {
            (self.search_active_idx + n - 1) % n
        };
        if let Some(hit) = self.search_matches.get(self.search_active_idx) {
            self.scroll_to_block = Some(hit.block_index);
        }
    }

    fn active_search_block(&self) -> Option<usize> {
        self.search_matches
            .get(self.search_active_idx)
            .map(|m| m.block_index)
    }

    fn load_or_get_image(
        &mut self,
        ctx: &egui::Context,
        img_path: &Path,
    ) -> Result<TextureHandle, String> {
        if let Some(cached) = self.image_cache.get(img_path) {
            return cached
                .as_ref()
                .map(|(tex, _)| tex.clone())
                .map_err(Clone::clone);
        }
        let result = load_local_texture(ctx, img_path);
        let new_bytes = result.as_ref().map(|(_, b)| *b).unwrap_or(0);

        // Enforce aggregate resident texture memory and entry budgets per tab.
        while self.image_cache.len() >= MAX_IMAGE_CACHE_ENTRIES
            || (self.image_cache_bytes.saturating_add(new_bytes) > MAX_IMAGE_CACHE_BYTES
                && !self.image_cache_order.is_empty())
        {
            if let Some(oldest) = self.image_cache_order.pop_front() {
                if let Some(Ok((_, evicted_bytes))) = self.image_cache.remove(&oldest) {
                    self.image_cache_bytes = self.image_cache_bytes.saturating_sub(evicted_bytes);
                }
            } else {
                break;
            }
        }

        let key = img_path.to_path_buf();
        self.image_cache_bytes = self.image_cache_bytes.saturating_add(new_bytes);
        self.image_cache_order.push_back(key.clone());
        let out = result
            .as_ref()
            .map(|(tex, _)| tex.clone())
            .map_err(Clone::clone);
        self.image_cache.insert(key, result);
        out
    }
}

fn load_local_texture(
    ctx: &egui::Context,
    img_path: &Path,
) -> Result<(TextureHandle, usize), String> {
    let meta = fs::metadata(img_path).map_err(|e| format!("Image unreadable: {e}"))?;
    if !meta.is_file() {
        return Err("Not a regular image file".to_owned());
    }
    if meta.len() > MAX_IMAGE_BYTES {
        return Err("Image exceeds 15 MB limit".to_owned());
    }
    let file = File::open(img_path).map_err(|e| format!("Image open error: {e}"))?;
    let mut bytes = Vec::with_capacity((meta.len() as usize).min(256 * 1024));
    file.take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Image read error: {e}"))?;
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err("Image exceeded 15 MB limit".to_owned());
    }

    // Inspect image dimensions before full RGBA decode to prevent decompression bombs.
    let reader = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|e| format!("Unsupported or corrupt image: {e}"))?;
    let (w, h) = reader
        .into_dimensions()
        .map_err(|e| format!("Unsupported or corrupt image: {e}"))?;
    if w == 0 || h == 0 || w > MAX_IMAGE_DIMENSION || h > MAX_IMAGE_DIMENSION {
        return Err(format!(
            "Image dimensions ({w}x{h}) exceed {MAX_IMAGE_DIMENSION}px limit"
        ));
    }
    let pixels = (w as u64).saturating_mul(h as u64);
    if pixels > MAX_IMAGE_PIXELS {
        return Err(format!("Image resolution ({w}x{h}) exceeds pixel budget"));
    }

    let img = image::load_from_memory(&bytes)
        .map_err(|e| format!("Unsupported or corrupt image: {e}"))?
        .into_rgba8();
    let (dw, dh) = img.dimensions();
    let rgba_bytes = (dw as usize).saturating_mul(dh as usize).saturating_mul(4);
    let color_image =
        ColorImage::from_rgba_unmultiplied([dw as usize, dh as usize], &img.into_raw());
    let name = format!("dax_md_img_{}", img_path.display());
    Ok((
        ctx.load_texture(name, color_image, TextureOptions::LINEAR),
        rgba_bytes,
    ))
}

fn font_body(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

fn font_bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("dax_bold".into()))
}

fn font_italic(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("dax_italic".into()))
}

fn font_mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

#[derive(Clone)]
struct LinkRegion {
    char_start: usize,
    char_end: usize,
    url: String,
    title: String,
}

#[derive(Clone, Copy)]
struct InlineStyle {
    size: f32,
    color: Color32,
    bold: bool,
    italic: bool,
    strike: bool,
    is_link: bool,
}

#[derive(Default)]
struct RenderEvents {
    clicked_link: Option<(String, bool)>, // (url, open_in_new_tab)
    copied_code_block: Option<(usize, String)>,
    consumed_primary_click: bool,
}

struct RenderedRegionGeom {
    region_idx: usize,
    char_len: usize,
    rect: Rect,
    galley_pos: Pos2,
    galley: Arc<egui::Galley>,
}

struct SelectionFrame {
    active_selection: Option<(DocCursor, DocCursor)>,
    regions: Vec<SelectableRegion>,
    geoms: Vec<RenderedRegionGeom>,
    allow_link_click: bool,
}

impl SelectionFrame {
    fn new(state: &MarkdownTabState) -> Self {
        Self {
            active_selection: state
                .selection
                .filter(|s| !s.is_empty())
                .map(DocSelection::ordered),
            regions: Vec::new(),
            geoms: Vec::new(),
            allow_link_click: !state.is_dragging_selection && !state.has_selection(),
        }
    }
}

/// Render the full Markdown viewer panel for the active Markdown tab.
#[allow(clippy::too_many_arguments)]
pub fn show_markdown_view(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    tab_id: u64,
    state: &mut MarkdownTabState,
    agents: &[AgentTargetSummary],
    font_size: f32,
    corner_radius: u8,
) -> MarkdownViewActions {
    let mut actions = MarkdownViewActions::default();
    let now = ctx.input(|i| i.time);
    let panel_rect = ui.max_rect();

    // Paint main rounded bottom canvas matching terminal_view.rs
    let bottom_rounding = CornerRadius {
        nw: 0,
        ne: 0,
        sw: corner_radius,
        se: corner_radius,
    };
    ui.painter()
        .rect_filled(panel_rect, bottom_rounding, color32(theme::BG_MAIN));

    // Expire temporary toast notice
    if let Some((_, ts)) = &state.status_notice {
        if now - *ts > 3.2 {
            state.status_notice = None;
        }
    }

    // 1. Compact reader toolbar
    show_reader_toolbar(ctx, ui, state, agents, now, &mut actions);

    // 2. Inline search bar (when Ctrl+F / Cmd+F is active)
    if state.search_open {
        show_search_bar(ui, state);
    }

    // 3. Error state if file could not be loaded
    if let Some(err) = state.load_error.clone() {
        Frame::NONE
            .inner_margin(Margin::symmetric(32, 28))
            .show(ui, |ui| {
                Frame::NONE
                    .fill(Color32::from_rgb(0x22, 0x16, 0x1D))
                    .stroke(Stroke::new(1.0_f32, color32(theme::PILL_STATUS_ERR_BG)))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(18))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("Could not open Markdown file")
                                .font(font_bold(15.5))
                                .color(color32(theme::ANSI_16[9])),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(err)
                                .font(font_body(13.5))
                                .color(color32(theme::FG_DEFAULT)),
                        );
                        ui.add_space(12.0);
                        if toolbar_pill_button(ui, "Retry", false, false).clicked() {
                            state.request_reload(now, false);
                        }
                    });
            });
        return actions;
    }

    let Some(doc) = state.doc.as_ref().map(Arc::clone) else {
        Frame::NONE
            .inner_margin(Margin::symmetric(32, 28))
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Loading Markdown…")
                        .font(font_body(13.5))
                        .color(color32(theme::FG_MUTED)),
                );
            });
        return actions;
    };

    let available = ui.available_rect_before_wrap();
    let show_toc =
        state.toc_open && !state.raw_mode && !doc.toc.is_empty() && available.width() >= 680.0;

    // 4. Main split: optional TOC sidebar + scrollable reading pane.
    // Explicitly assign top-down layouts and clip rects to both panes so neither can
    // inherit horizontal flow or paint outside its bounds.
    if show_toc {
        let toc_rect = Rect::from_min_size(available.min, vec2(TOC_WIDTH, available.height()));
        ui.allocate_new_ui(
            UiBuilder::new()
                .max_rect(toc_rect)
                .layout(Layout::top_down(Align::LEFT)),
            |ui| {
                ui.set_clip_rect(toc_rect);
                ui.painter().rect_filled(
                    toc_rect,
                    CornerRadius {
                        nw: 0,
                        ne: 0,
                        sw: corner_radius,
                        se: 0,
                    },
                    color32(theme::BG_TITLEBAR),
                );
                ui.painter().line_segment(
                    [
                        pos2(toc_rect.right() - 0.5, toc_rect.top()),
                        pos2(toc_rect.right() - 0.5, toc_rect.bottom()),
                    ],
                    Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
                );

                Frame::NONE
                    .inner_margin(Margin {
                        left: 12,
                        right: 10,
                        top: 14,
                        bottom: 14,
                    })
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("OUTLINE")
                                .font(font_bold(10.5))
                                .color(color32(theme::FG_MUTED)),
                        );
                        ui.add_space(8.0);

                        ScrollArea::vertical()
                            .id_salt(("dax_md_toc", tab_id))
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                let row_w = (TOC_WIDTH - 26.0).max(80.0);
                                for entry in &doc.toc {
                                    let indent =
                                        ((entry.level.saturating_sub(1)) as f32 * 12.0).min(36.0);
                                    let (row_rect, resp) =
                                        ui.allocate_exact_size(vec2(row_w, 26.0), Sense::click());
                                    if resp.hovered() {
                                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                        ui.painter().rect_filled(
                                            row_rect,
                                            CornerRadius::same(5),
                                            color32(theme::BG_TAB_HOVER),
                                        );
                                    }
                                    let text_rect = Rect::from_min_max(
                                        pos2(row_rect.left() + 6.0 + indent, row_rect.top()),
                                        pos2(row_rect.right() - 6.0, row_rect.bottom()),
                                    );
                                    let fg = if resp.hovered() {
                                        Color32::WHITE
                                    } else if entry.level <= 2 {
                                        color32(theme::FG_DEFAULT)
                                    } else {
                                        color32(theme::FG_MUTED)
                                    };
                                    let f = if entry.level == 1 {
                                        font_bold(12.2)
                                    } else {
                                        font_body(12.0)
                                    };

                                    // Ellipsize long headings cleanly inside the sidebar width
                                    let mut job = LayoutJob::single_section(
                                        entry.text.clone(),
                                        TextFormat {
                                            font_id: f,
                                            color: fg,
                                            ..Default::default()
                                        },
                                    );
                                    job.wrap.max_width = text_rect.width().max(16.0);
                                    job.wrap.max_rows = 1;
                                    job.wrap.break_anywhere = true;
                                    let galley = ui.fonts(|fonts| fonts.layout_job(job));
                                    let text_y = text_rect.center().y - galley.size().y * 0.5;
                                    ui.painter_at(text_rect).galley(
                                        pos2(text_rect.left(), text_y),
                                        galley,
                                        fg,
                                    );

                                    let resp = resp.on_hover_text(&entry.text);
                                    if resp.clicked() {
                                        state.scroll_to_block = Some(entry.block_index);
                                    }
                                }
                            });
                    });
            },
        );
    }

    let content_left = if show_toc {
        available.left() + TOC_WIDTH
    } else {
        available.left()
    };
    let content_rect = Rect::from_min_max(pos2(content_left, available.top()), available.max);

    ui.allocate_new_ui(
        UiBuilder::new()
            .max_rect(content_rect)
            .layout(Layout::top_down(Align::LEFT)),
        |ui| {
            ui.set_clip_rect(content_rect);
            let mut events = RenderEvents::default();
            let mut sel_frame = SelectionFrame::new(state);
            let base_scale = (font_size / 14.5).clamp(0.7, 2.1);

            let mut scroll_area = ScrollArea::vertical()
                .id_salt(("dax_md_scroll", tab_id, state.raw_mode))
                .auto_shrink([false, false]);

            if state.scroll_to_top {
                scroll_area = scroll_area.vertical_scroll_offset(0.0);
                state.scroll_to_top = false;
            }

            let scroll_out = scroll_area.show(ui, |ui| {
                let avail_w = ui.available_width();
                let side_pad = ((avail_w - MAX_READING_WIDTH) * 0.5).max(26.0);
                let col_w = (avail_w - side_pad * 2.0).max(220.0);

                ui.add_space(24.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(side_pad);
                    ui.vertical(|ui| {
                        ui.set_width(col_w);

                        if state.raw_mode {
                            render_raw_view(
                                ui,
                                &doc.raw,
                                base_scale,
                                state,
                                now,
                                &mut sel_frame,
                                &mut events,
                            );
                        } else {
                            let query = if state.search_open {
                                state.search_query.trim().to_owned()
                            } else {
                                String::new()
                            };
                            let active_hit_block = state.active_search_block();
                            let target_scroll_block = state.scroll_to_block.take();

                            for (block_idx, block) in doc.blocks.iter().enumerate() {
                                let is_active_hit =
                                    !query.is_empty() && active_hit_block == Some(block_idx);
                                let block_resp = ui.scope(|ui| {
                                    render_block(
                                        ctx,
                                        ui,
                                        block,
                                        block_idx,
                                        None,
                                        base_scale,
                                        col_w,
                                        &query,
                                        is_active_hit,
                                        state,
                                        now,
                                        &mut sel_frame,
                                        &mut events,
                                    );
                                });
                                if target_scroll_block == Some(block_idx) {
                                    block_resp.response.scroll_to_me(Some(Align::TOP));
                                }
                            }

                            // Subtle document footer metadata
                            ui.add_space(20.0);
                            let sep = ui.allocate_exact_size(vec2(col_w, 1.0), Sense::hover()).0;
                            ui.painter().line_segment(
                                [sep.left_center(), sep.right_center()],
                                Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
                            );
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new(format!(
                                    "{} words  ·  {} lines  ·  Read-only Markdown preview",
                                    doc.word_count, doc.line_count
                                ))
                                .font(font_body(11.5))
                                .color(color32(theme::FG_MUTED)),
                            );
                        }

                        if state.scroll_to_bottom {
                            ui.scroll_to_cursor(Some(Align::BOTTOM));
                            state.scroll_to_bottom = false;
                        }
                    });
                });
                ui.add_space(48.0);
            });

            // Update document-wide pointer selection (supports multi-block drag, double/triple click)
            // Skip starting a new selection while the floating agent menu is open.
            let menu_was_open = state.is_agent_menu_open();
            if !menu_was_open {
                handle_document_selection(
                    ctx,
                    content_rect,
                    now,
                    state,
                    &sel_frame,
                    events.consumed_primary_click,
                );
            }
            state.last_regions = sel_frame.regions;

            // Right-click inside the reading pane while text is selected opens the agent menu.
            let (secondary_pressed, pointer_pos) =
                ctx.input(|i| (i.pointer.secondary_pressed(), i.pointer.interact_pos()));
            if secondary_pressed {
                if let Some(pos) = pointer_pos {
                    if content_rect.contains(pos) && state.has_selection() {
                        state.open_agent_menu(Some(pos));
                    } else {
                        state.close_agent_menu();
                    }
                }
            }

            // Intercept Ctrl+C / Cmd+C (Event::Copy) when not typing in the search field
            if !ctx.wants_keyboard_input() && state.has_selection() {
                let copy_pressed =
                    ctx.input(|i| i.events.iter().any(|ev| matches!(ev, egui::Event::Copy)));
                if copy_pressed {
                    state.copy_selection_markdown(ctx, now);
                }
            }

            // Apply queued keyboard scroll delta cleanly
            if state.pending_scroll_delta.abs() > 0.1 {
                let mut offset = scroll_out.state.offset;
                offset.y = (offset.y + state.pending_scroll_delta).max(0.0);
                let mut new_state = scroll_out.state;
                new_state.offset = offset;
                new_state.store(ctx, scroll_out.id);
                state.pending_scroll_delta = 0.0;
                ctx.request_repaint();
            }

            // Handle copy button clicks from code blocks
            if let Some((idx, code)) = events.copied_code_block {
                if !copy_to_clipboard(&code) {
                    ctx.copy_text(code);
                }
                state.copied_block_feedback = Some((idx, now));
            }

            // Handle clicked Markdown links
            if let Some((href, open_new_tab)) = events.clicked_link {
                match resolve_link_target(&state.path, &href) {
                    LinkTarget::Anchor(slug) => {
                        state.jump_to_slug(&slug);
                    }
                    LinkTarget::LocalMarkdown { path, anchor } => {
                        if path.is_file() {
                            if open_new_tab {
                                actions.open_markdown_new_tab = Some(path);
                            } else {
                                state.navigate_to(path, anchor, now);
                            }
                        } else {
                            state.status_notice =
                                Some((format!("Linked file not found: {}", path.display()), now));
                        }
                    }
                    LinkTarget::ExternalHttp(url) => {
                        ctx.open_url(egui::OpenUrl::new_tab(url));
                    }
                    LinkTarget::Unsupported(raw) => {
                        state.status_notice =
                            Some((format!("Blocked unsupported link: {raw}"), now));
                    }
                }
            }
        },
    );

    // Floating context menu / quick-picker for sending the active selection to a CLI agent
    if state.is_agent_menu_open() {
        if !state.has_selection() {
            state.close_agent_menu();
        } else {
            show_agent_context_menu(ctx, tab_id, content_rect, state, agents, now, &mut actions);
        }
    }

    // Optional transient toast notice at bottom-right
    if let Some((msg, _)) = &state.status_notice {
        egui::Area::new(Id::new(("dax_md_toast", tab_id)))
            .order(egui::Order::Foreground)
            .anchor(Align2::RIGHT_BOTTOM, vec2(-18.0, -16.0))
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(color32(theme::BG_TAB_ACTIVE))
                    .stroke(Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::symmetric(12, 7))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(msg)
                                .font(font_body(12.0))
                                .color(color32(theme::FG_DEFAULT)),
                        );
                    });
            });
    }

    actions
}

fn show_reader_toolbar(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    state: &mut MarkdownTabState,
    agents: &[AgentTargetSummary],
    now: f64,
    actions: &mut MarkdownViewActions,
) {
    let (bar_rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), TOOLBAR_HEIGHT), Sense::hover());
    let painter = ui.painter_at(bar_rect);
    painter.rect_filled(bar_rect, CornerRadius::ZERO, color32(theme::BG_TITLEBAR));
    painter.line_segment(
        [
            pos2(bar_rect.left(), bar_rect.bottom() - 0.5),
            pos2(bar_rect.right(), bar_rect.bottom() - 0.5),
        ],
        Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
    );

    let inner = bar_rect.shrink2(vec2(12.0, 5.0));
    ui.allocate_new_ui(UiBuilder::new().max_rect(inner), |ui| {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;

            // Back / Forward buttons when history exists
            let can_back = !state.back_history.is_empty();
            let can_fwd = !state.forward_history.is_empty();
            if can_back || can_fwd {
                if toolbar_pill_button(ui, "←", false, !can_back)
                    .on_hover_text("Back")
                    .clicked()
                    && can_back
                {
                    if let Some(prev) = state.back_history.pop() {
                        state.forward_history.push(state.path.clone());
                        state.path = prev;
                        state.toc_initialized = false;
                        state.clear_selection();
                        state.request_reload(now, false);
                        state.scroll_to_top = true;
                    }
                }
                if toolbar_pill_button(ui, "→", false, !can_fwd)
                    .on_hover_text("Forward")
                    .clicked()
                    && can_fwd
                {
                    if let Some(next) = state.forward_history.pop() {
                        state.back_history.push(state.path.clone());
                        state.path = next;
                        state.toc_initialized = false;
                        state.clear_selection();
                        state.request_reload(now, false);
                        state.scroll_to_top = true;
                    }
                }
            }

            // Outline / TOC toggle
            let has_toc = state.doc.as_ref().is_some_and(|d| !d.toc.is_empty());
            if toolbar_pill_button(
                ui,
                "≡ Outline",
                state.toc_open && !state.raw_mode,
                !has_toc || state.raw_mode,
            )
            .on_hover_text("Toggle Table of Contents sidebar")
            .clicked()
                && has_toc
                && !state.raw_mode
            {
                state.toc_open = !state.toc_open;
            }

            // Shortened path breadcrumb
            let full_path = state.path.to_string_lossy().into_owned();
            let short = shorten_path(&full_path);
            let path_label = ui.add(
                egui::Label::new(
                    RichText::new(short)
                        .font(font_mono(11.8))
                        .color(color32(theme::FG_MUTED)),
                )
                .truncate(),
            );
            path_label.on_hover_text(&full_path);

            // Live-reload pulse badge
            if let Some(remaining) = state
                .reloaded_at
                .map(|t| RELOAD_BADGE_SECS - (now - t))
                .filter(|&r| r > 0.0)
            {
                ui.ctx()
                    .request_repaint_after(Duration::from_secs_f64(remaining));
                Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(0x23, 0x7A, 0x63, 70))
                    .stroke(Stroke::new(1.0_f32, color32(theme::PILL_GIT_BG)))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(7, 2))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("Updated")
                                .font(font_body(10.5))
                                .color(color32(theme::ANSI_16[10])),
                        );
                    });
            }

            // Right-aligned controls
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                // Open terminal in this file's folder
                if toolbar_pill_button(ui, ">_ Term", false, false)
                    .on_hover_text("Open a new terminal tab in this file's folder")
                    .clicked()
                {
                    if let Some(parent) = state.path.parent() {
                        actions.open_terminal_in_dir = Some(parent.to_path_buf());
                    }
                }

                // Open another Markdown file (Ctrl+O / Cmd+O)
                let open_hint = if cfg!(target_os = "macos") {
                    "Open Markdown file (Cmd+O)"
                } else {
                    "Open Markdown file (Ctrl+O)"
                };
                if toolbar_pill_button(ui, "Open…", false, false)
                    .on_hover_text(open_hint)
                    .clicked()
                {
                    actions.open_file_dialog = true;
                }

                // Preview / Raw segmented switch
                if toolbar_pill_button(ui, "Raw", state.raw_mode, false)
                    .on_hover_text("Read-only raw Markdown source")
                    .clicked()
                    && !state.raw_mode
                {
                    state.raw_mode = true;
                    state.clear_selection();
                }
                if toolbar_pill_button(ui, "Preview", !state.raw_mode, false)
                    .on_hover_text("Formatted Markdown preview")
                    .clicked()
                    && state.raw_mode
                {
                    state.raw_mode = false;
                    state.clear_selection();
                }

                // Search toggle (Ctrl+F / Cmd+F)
                let find_hint = if cfg!(target_os = "macos") {
                    "Find in document (Cmd+F)"
                } else {
                    "Find in document (Ctrl+F)"
                };
                if toolbar_pill_button(ui, "Find", state.search_open, false)
                    .on_hover_text(find_hint)
                    .clicked()
                {
                    if state.search_open {
                        state.close_search();
                    } else {
                        state.open_search();
                    }
                }

                // Manual reload button
                if toolbar_pill_button(ui, "↻", false, false)
                    .on_hover_text("Reload from disk (F5)")
                    .clicked()
                {
                    state.request_reload(now, true);
                }

                // Active selection quick actions: Send to CLI agent + Copy Markdown
                if state.has_selection() {
                    if !agents.is_empty() {
                        let send_hint = if cfg!(target_os = "macos") {
                            "Send selected Markdown to a CLI agent (Cmd+Shift+E or right-click)"
                        } else {
                            "Send selected Markdown to a CLI agent (Ctrl+Shift+E or right-click)"
                        };
                        let send_btn =
                            toolbar_pill_button(ui, "Send to ▾", state.is_agent_menu_open(), false)
                                .on_hover_text(send_hint);
                        if send_btn.clicked() {
                            if state.is_agent_menu_open() {
                                state.close_agent_menu();
                            } else {
                                let anchor =
                                    pos2(send_btn.rect.left(), send_btn.rect.bottom() + 6.0);
                                state.open_agent_menu(Some(anchor));
                            }
                        }
                    }

                    let copy_hint = if cfg!(target_os = "macos") {
                        "Copy selected fragment as original Markdown (Cmd+C)"
                    } else {
                        "Copy selected fragment as original Markdown (Ctrl+C)"
                    };
                    if toolbar_pill_button(ui, "Copy MD", false, false)
                        .on_hover_text(copy_hint)
                        .clicked()
                    {
                        state.copy_selection_markdown(ctx, now);
                    }
                }
            });
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn show_agent_context_menu(
    ctx: &egui::Context,
    tab_id: u64,
    content_rect: Rect,
    state: &mut MarkdownTabState,
    agents: &[AgentTargetSummary],
    now: f64,
    actions: &mut MarkdownViewActions,
) {
    let Some(menu_state) = state.agent_menu.clone() else {
        return;
    };
    let selected_chars = state
        .selected_fragment()
        .map(|f| f.markdown.chars().count())
        .unwrap_or(0);
    if selected_chars == 0 {
        state.close_agent_menu();
        return;
    }

    let menu_w = 248.0_f32;
    let est_h = 112.0 + (agents.len() as f32 * 32.0);
    let screen = ctx.screen_rect();

    let desired_pos = menu_state.anchor_pos.unwrap_or_else(|| {
        pos2(
            content_rect.center().x - menu_w * 0.5,
            content_rect.top() + 42.0,
        )
    });
    let clamped_x = desired_pos.x.clamp(
        screen.left() + 8.0,
        (screen.right() - menu_w - 8.0).max(screen.left() + 8.0),
    );
    let clamped_y = desired_pos.y.clamp(
        screen.top() + 8.0,
        (screen.bottom() - est_h - 8.0).max(screen.top() + 8.0),
    );

    let mut close_menu = false;
    let mut copy_md = false;
    let mut copy_plain = false;
    let mut chosen_agent: Option<usize> = None;
    let mut hovered_agent: Option<usize> = None;

    let area_resp = egui::Area::new(Id::new(("dax_md_agent_menu", tab_id)))
        .order(egui::Order::Foreground)
        .fixed_pos(pos2(clamped_x, clamped_y))
        .show(ctx, |ui| {
            Frame::NONE
                .fill(color32(theme::BG_TITLEBAR))
                .stroke(Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)))
                .corner_radius(CornerRadius::same(9))
                .inner_margin(Margin::same(6))
                .shadow(egui::Shadow {
                    offset: [0, 6],
                    blur: 18,
                    spread: 0,
                    color: Color32::from_black_alpha(120),
                })
                .show(ui, |ui| {
                    ui.set_width(menu_w - 12.0);
                    ui.spacing_mut().item_spacing.y = 2.0;

                    // Header strip: selected char count
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!("SELECTION  ·  {selected_chars} chars"))
                                .font(font_bold(10.0))
                                .color(color32(theme::FG_MUTED)),
                        );
                    });
                    ui.add_space(2.0);

                    let copy_shortcut = if cfg!(target_os = "macos") {
                        "⌘C"
                    } else {
                        "Ctrl+C"
                    };
                    if context_menu_row(ui, "Copy Markdown", copy_shortcut, false, false, None)
                        .clicked()
                    {
                        copy_md = true;
                        close_menu = true;
                    }
                    if context_menu_row(ui, "Copy Plain Text", "", false, false, None).clicked() {
                        copy_plain = true;
                        close_menu = true;
                    }

                    if !agents.is_empty() {
                        ui.add_space(4.0);
                        let (sep_rect, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                        ui.painter().line_segment(
                            [sep_rect.left_center(), sep_rect.right_center()],
                            Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
                        );
                        ui.add_space(4.0);

                        ui.horizontal(|ui| {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("SEND TO CLI AGENT")
                                    .font(font_bold(10.0))
                                    .color(color32(theme::FG_MUTED)),
                            );
                        });
                        ui.add_space(2.0);

                        for (idx, agent) in agents.iter().enumerate() {
                            let is_kbd_selected = idx == menu_state.highlighted_idx;
                            let num_badge = (idx < 9).then(|| format!("{}", idx + 1));
                            let title = format!("Send to {}", agent.label);
                            let resp = context_menu_row(
                                ui,
                                &title,
                                &agent.command,
                                is_kbd_selected,
                                agent.has_active_session,
                                num_badge.as_deref(),
                            );
                            if resp.hovered() {
                                hovered_agent = Some(idx);
                            }
                            if resp.clicked() {
                                chosen_agent = Some(idx);
                                close_menu = true;
                            }
                        }
                    }
                });
        });

    if let Some(idx) = hovered_agent {
        if let Some(m) = &mut state.agent_menu {
            m.highlighted_idx = idx;
        }
    }

    if copy_md {
        state.copy_selection_markdown(ctx, now);
    } else if copy_plain {
        state.copy_selection_plain_text(ctx, now);
    } else if let Some(idx) = chosen_agent {
        if let Some(agent) = agents.get(idx) {
            actions.send_to_agent = state.build_send_to_agent_event(agent);
        }
    }

    // Dismiss menu if clicking outside its bounds
    let clicked_outside = ctx.input(|i| {
        (i.pointer.primary_pressed() || i.pointer.secondary_pressed())
            && i.pointer
                .interact_pos()
                .is_some_and(|p| !area_resp.response.rect.contains(p))
    });
    if close_menu || clicked_outside {
        state.close_agent_menu();
    }
}

fn context_menu_row(
    ui: &mut egui::Ui,
    label: &str,
    right_hint: &str,
    highlighted: bool,
    active_dot: bool,
    shortcut_badge: Option<&str>,
) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 28.0), Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let bg = if hovered || highlighted {
        color32(theme::BG_TAB_HOVER)
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
    }
    if highlighted && !hovered {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(6),
            Stroke::new(
                1.0_f32,
                Color32::from_rgba_unmultiplied(
                    theme::DAX_ACCENT_BLUE.r,
                    theme::DAX_ACCENT_BLUE.g,
                    theme::DAX_ACCENT_BLUE.b,
                    120,
                ),
            ),
            StrokeKind::Inside,
        );
    }

    let mut left_x = rect.left() + 8.0;
    if let Some(badge) = shortcut_badge {
        let badge_rect =
            Rect::from_center_size(pos2(left_x + 8.0, rect.center().y), vec2(16.0, 16.0));
        ui.painter().rect_filled(
            badge_rect,
            CornerRadius::same(4),
            color32(theme::BG_TAB_ACTIVE),
        );
        ui.painter().text(
            badge_rect.center(),
            Align2::CENTER_CENTER,
            badge,
            font_mono(10.0),
            color32(theme::FG_MUTED),
        );
        left_x += 22.0;
    }

    if active_dot {
        ui.painter().circle_filled(
            pos2(left_x + 3.0, rect.center().y),
            3.0,
            color32(theme::ANSI_16[10]),
        );
        left_x += 11.0;
    }

    let fg = if hovered || highlighted {
        Color32::WHITE
    } else {
        color32(theme::FG_DEFAULT)
    };
    ui.painter().text(
        pos2(left_x, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font_body(12.2),
        fg,
    );

    if !right_hint.is_empty() {
        ui.painter().text(
            pos2(rect.right() - 8.0, rect.center().y),
            Align2::RIGHT_CENTER,
            right_hint,
            font_mono(10.8),
            color32(theme::FG_MUTED),
        );
    }

    resp
}

fn show_search_bar(ui: &mut egui::Ui, state: &mut MarkdownTabState) {
    let (bar_rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), SEARCHBAR_HEIGHT), Sense::hover());
    let painter = ui.painter_at(bar_rect);
    painter.rect_filled(bar_rect, CornerRadius::ZERO, color32(theme::BG_TAB_ACTIVE));
    painter.line_segment(
        [
            pos2(bar_rect.left(), bar_rect.bottom() - 0.5),
            pos2(bar_rect.right(), bar_rect.bottom() - 0.5),
        ],
        Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
    );

    let inner = bar_rect.shrink2(vec2(14.0, 5.0));
    ui.allocate_new_ui(UiBuilder::new().max_rect(inner), |ui| {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;

            ui.label(
                RichText::new("Find:")
                    .font(font_body(12.0))
                    .color(color32(theme::FG_MUTED)),
            );

            let edit = egui::TextEdit::singleline(&mut state.search_query)
                .desired_width(240.0)
                .hint_text("Search in document…")
                .font(font_body(12.5));
            let resp = ui.add(edit);

            if state.search_focus_requested {
                resp.request_focus();
                state.search_focus_requested = false;
            }

            state.recompute_search(false);

            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let shift = ui.input(|i| i.modifiers.shift);
                state.step_search(!shift);
                resp.request_focus();
            }

            let count_text = if state.search_query.trim().is_empty() {
                String::new()
            } else if state.search_matches.is_empty() {
                "No matches".to_owned()
            } else {
                format!(
                    "{} / {} blocks ({} hits)",
                    state.search_active_idx + 1,
                    state.search_matches.len(),
                    state.search_total_hits
                )
            };
            if !count_text.is_empty() {
                let fg = if state.search_matches.is_empty() {
                    color32(theme::ANSI_16[1])
                } else {
                    color32(theme::FG_MUTED)
                };
                ui.label(RichText::new(count_text).font(font_body(11.5)).color(fg));
            }

            let no_matches = state.search_matches.is_empty();
            if toolbar_pill_button(ui, "↑", false, no_matches)
                .on_hover_text("Previous match (Shift+Enter)")
                .clicked()
                && !no_matches
            {
                state.step_search(false);
            }
            if toolbar_pill_button(ui, "↓", false, no_matches)
                .on_hover_text("Next match (Enter)")
                .clicked()
                && !no_matches
            {
                state.step_search(true);
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if toolbar_pill_button(ui, "×", false, false)
                    .on_hover_text("Close search (Esc)")
                    .clicked()
                {
                    state.close_search();
                }
            });
        });
    });
}

fn toolbar_pill_button(
    ui: &mut egui::Ui,
    label: &str,
    active: bool,
    disabled: bool,
) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        font_body(11.8),
        color32(theme::FG_DEFAULT),
    );
    let size = vec2(galley.size().x + 14.0, 24.0);
    let sense = if disabled {
        Sense::hover()
    } else {
        Sense::click()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);

    let bg = if disabled {
        Color32::TRANSPARENT
    } else if active {
        Color32::from_rgba_unmultiplied(0xFF, 0x78, 0x49, 44)
    } else if resp.hovered() {
        color32(theme::BG_TAB_HOVER)
    } else {
        color32(theme::BG_TAB_ACTIVE)
    };
    let border = if active && !disabled {
        color32(theme::DAX_ACCENT_BLUE)
    } else if disabled {
        Color32::from_rgba_unmultiplied(0x34, 0x37, 0x3D, 120)
    } else {
        color32(theme::BORDER_SUBTLE)
    };
    let fg = if disabled {
        Color32::from_rgb(0x5A, 0x5E, 0x66)
    } else if active {
        Color32::from_rgb(0xFF, 0xB4, 0x99)
    } else if resp.hovered() {
        Color32::WHITE
    } else {
        color32(theme::FG_DEFAULT)
    };

    if resp.hovered() && !disabled {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(5), bg);
    p.rect_stroke(
        rect,
        CornerRadius::same(5),
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font_body(11.8),
        fg,
    );

    resp
}

fn render_raw_view(
    ui: &mut egui::Ui,
    raw: &str,
    scale: f32,
    state: &mut MarkdownTabState,
    now: f64,
    sel_frame: &mut SelectionFrame,
    events: &mut RenderEvents,
) {
    Frame::NONE
        .fill(color32(theme::BG_TITLEBAR))
        .stroke(Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("RAW MARKDOWN (READ-ONLY)")
                        .font(font_bold(10.5))
                        .color(color32(theme::FG_MUTED)),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let copied_rem = state
                        .copied_raw_at
                        .map(|t| COPY_FEEDBACK_SECS - (now - t))
                        .filter(|&r| r > 0.0);
                    let copied = copied_rem.is_some();
                    if let Some(rem) = copied_rem {
                        ui.ctx().request_repaint_after(Duration::from_secs_f64(rem));
                    }
                    let label = if copied { "Copied ✓" } else { "Copy all" };
                    if toolbar_pill_button(ui, label, copied, false).clicked() {
                        events.consumed_primary_click = true;
                        if !copy_to_clipboard(raw) {
                            ui.ctx().copy_text(raw.to_owned());
                        }
                        state.copied_raw_at = Some(now);
                    }
                });
            });
            ui.add_space(10.0);

            let query = if state.search_open {
                state.search_query.trim().to_owned()
            } else {
                String::new()
            };
            let mono_size = (13.2 * scale).clamp(10.0, 26.0);
            let mut job = LayoutJob::default();
            job.wrap.max_width = ui.available_width();

            let lines: Vec<&str> = if raw.is_empty() {
                Vec::new()
            } else {
                raw.split('\n').collect()
            };
            for (idx, line) in lines.iter().enumerate() {
                job.append(
                    &format!("{:>4}  ", idx + 1),
                    0.0,
                    TextFormat {
                        font_id: font_mono(mono_size * 0.9),
                        color: Color32::from_rgb(0x5E, 0x62, 0x6B),
                        ..Default::default()
                    },
                );
                append_with_search_highlight(
                    &mut job,
                    line,
                    TextFormat {
                        font_id: font_mono(mono_size),
                        color: color32(theme::FG_DEFAULT),
                        ..Default::default()
                    },
                    &query,
                    false,
                );
                if idx + 1 < lines.len() {
                    job.append(
                        "\n",
                        0.0,
                        TextFormat {
                            font_id: font_mono(mono_size),
                            color: color32(theme::FG_DEFAULT),
                            ..Default::default()
                        },
                    );
                }
            }
            let galley = ui.fonts(|f| f.layout_job(job));
            let region = build_raw_view_region(raw, 6);
            render_selectable_region(ui, galley, region, &[], sel_frame, events);
        });
}

#[allow(clippy::too_many_arguments)]
fn render_block(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    block: &BlockNode,
    block_idx: usize,
    semantic_range_override: Option<Range<usize>>,
    scale: f32,
    col_w: f32,
    query: &str,
    is_active_hit: bool,
    state: &mut MarkdownTabState,
    now: f64,
    sel_frame: &mut SelectionFrame,
    events: &mut RenderEvents,
) {
    let semantic_range = semantic_range_override.unwrap_or_else(|| block.range.clone());
    match &block.kind {
        Block::Heading { level, inlines, .. } => {
            let top_space = match level {
                1 => {
                    if block_idx == 0 {
                        2.0
                    } else {
                        22.0
                    }
                }
                2 => 20.0,
                3 => 16.0,
                _ => 12.0,
            };
            ui.add_space(top_space);

            let heading_size = match level {
                1 => 26.0 * scale,
                2 => 20.5 * scale,
                3 => 17.0 * scale,
                4 => 15.2 * scale,
                5 => 14.0 * scale,
                _ => 13.0 * scale,
            };
            let heading_color = if *level >= 6 {
                color32(theme::FG_MUTED)
            } else {
                Color32::from_rgb(0xF4, 0xF6, 0xFA)
            };

            render_inlines(
                ui,
                block_idx,
                semantic_range,
                inlines,
                InlineStyle {
                    size: heading_size,
                    color: heading_color,
                    bold: true,
                    italic: false,
                    strike: false,
                    is_link: false,
                },
                query,
                is_active_hit,
                sel_frame,
                events,
            );

            if *level <= 2 {
                ui.add_space(6.0);
                let (line_rect, _) = ui.allocate_exact_size(vec2(col_w, 1.0), Sense::hover());
                ui.painter().line_segment(
                    [line_rect.left_center(), line_rect.right_center()],
                    Stroke::new(
                        1.0_f32,
                        if *level == 1 {
                            Color32::from_rgb(0x34, 0x37, 0x3D)
                        } else {
                            color32(theme::BORDER_SUBTLE)
                        },
                    ),
                );
            }
            ui.add_space(10.0);
        }

        Block::Paragraph(inlines) => {
            render_inlines(
                ui,
                block_idx,
                semantic_range,
                inlines,
                InlineStyle {
                    size: 14.8 * scale,
                    color: color32(theme::FG_DEFAULT),
                    bold: false,
                    italic: false,
                    strike: false,
                    is_link: false,
                },
                query,
                is_active_hit,
                sel_frame,
                events,
            );
            ui.add_space(11.0);
        }

        Block::CodeBlock {
            lang,
            code,
            code_raw_range,
            highlighted,
        } => {
            ui.add_space(2.0);
            Frame::NONE
                .fill(color32(theme::BG_TITLEBAR))
                .stroke(Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::ZERO)
                .show(ui, |ui| {
                    ui.set_width(col_w);

                    // Header strip with language badge + Copy button
                    let (hdr_rect, _) = ui.allocate_exact_size(vec2(col_w, 30.0), Sense::hover());
                    let hp = ui.painter_at(hdr_rect);
                    hp.rect_filled(
                        hdr_rect,
                        CornerRadius {
                            nw: 8,
                            ne: 8,
                            sw: 0,
                            se: 0,
                        },
                        Color32::from_rgb(0x1E, 0x20, 0x25),
                    );
                    hp.line_segment(
                        [
                            pos2(hdr_rect.left(), hdr_rect.bottom() - 0.5),
                            pos2(hdr_rect.right(), hdr_rect.bottom() - 0.5),
                        ],
                        Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
                    );

                    let lang_label = if lang.trim().is_empty() {
                        "text"
                    } else {
                        lang.trim()
                    };
                    hp.text(
                        pos2(hdr_rect.left() + 12.0, hdr_rect.center().y),
                        Align2::LEFT_CENTER,
                        lang_label,
                        font_mono(11.2),
                        color32(theme::FG_MUTED),
                    );

                    let copied_rem = state
                        .copied_block_feedback
                        .filter(|(idx, _)| *idx == block_idx)
                        .map(|(_, ts)| COPY_FEEDBACK_SECS - (now - ts))
                        .filter(|&r| r > 0.0);
                    let copied = copied_rem.is_some();
                    if let Some(rem) = copied_rem {
                        ui.ctx().request_repaint_after(Duration::from_secs_f64(rem));
                    }
                    let copy_label = if copied { "Copied ✓" } else { "Copy" };
                    let btn_w = if copied { 68.0 } else { 50.0 };
                    let copy_rect = Rect::from_center_size(
                        pos2(hdr_rect.right() - btn_w * 0.5 - 8.0, hdr_rect.center().y),
                        vec2(btn_w, 20.0),
                    );
                    let copy_resp = ui.interact(
                        copy_rect,
                        Id::new(("dax_md_copy_code", block_idx)),
                        Sense::click(),
                    );
                    if copy_resp.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    let btn_bg = if copied {
                        Color32::from_rgba_unmultiplied(0x23, 0x7A, 0x63, 75)
                    } else if copy_resp.hovered() {
                        color32(theme::BG_TAB_HOVER)
                    } else {
                        color32(theme::BG_TAB_ACTIVE)
                    };
                    let btn_fg = if copied {
                        color32(theme::ANSI_16[10])
                    } else if copy_resp.hovered() {
                        Color32::WHITE
                    } else {
                        color32(theme::FG_MUTED)
                    };
                    hp.rect_filled(copy_rect, CornerRadius::same(4), btn_bg);
                    hp.rect_stroke(
                        copy_rect,
                        CornerRadius::same(4),
                        Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
                        StrokeKind::Inside,
                    );
                    hp.text(
                        copy_rect.center(),
                        Align2::CENTER_CENTER,
                        copy_label,
                        font_body(11.0),
                        btn_fg,
                    );
                    if copy_resp.clicked() {
                        events.consumed_primary_click = true;
                        events.copied_code_block = Some((block_idx, code.clone()));
                    }

                    // Highlighted code body with horizontal scrolling for long lines
                    Frame::NONE
                        .inner_margin(Margin::symmetric(14, 12))
                        .show(ui, |ui| {
                            ScrollArea::horizontal()
                                .id_salt(("dax_md_code_hscroll", block_idx))
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    let mono_size = (13.2 * scale).clamp(10.0, 26.0);
                                    let mut job = LayoutJob::default();
                                    for (li, spans) in highlighted.iter().enumerate() {
                                        if li > 0 {
                                            job.append(
                                                "\n",
                                                0.0,
                                                TextFormat {
                                                    font_id: font_mono(mono_size),
                                                    color: color32(theme::FG_DEFAULT),
                                                    ..Default::default()
                                                },
                                            );
                                        }
                                        for span in spans {
                                            append_with_search_highlight(
                                                &mut job,
                                                &span.text,
                                                TextFormat {
                                                    font_id: font_mono(mono_size),
                                                    color: color32(span.kind.color()),
                                                    ..Default::default()
                                                },
                                                query,
                                                is_active_hit,
                                            );
                                        }
                                    }
                                    let plain_text = job.text.clone();
                                    let char_len = plain_text.chars().count();
                                    let galley = ui.fonts(|f| f.layout_job(job));
                                    let region = SelectableRegion {
                                        region_idx: 0,
                                        block_idx,
                                        char_len,
                                        plain_text,
                                        kind: RegionKind::CodeBlock {
                                            lang: lang.clone(),
                                            block_range: semantic_range.clone(),
                                            code_raw_range: code_raw_range.clone(),
                                        },
                                        spans: vec![CharSourceSpan {
                                            char_range: 0..char_len,
                                            raw_range: code_raw_range.clone(),
                                            atomic_syntax: false,
                                        }],
                                        wrappers: Vec::new(),
                                    };
                                    render_selectable_region(
                                        ui,
                                        galley,
                                        region,
                                        &[],
                                        sel_frame,
                                        events,
                                    );
                                });
                        });
                });
            ui.add_space(14.0);
        }

        Block::BlockQuote(children) => {
            let inner_w = (col_w - 28.0).max(160.0);
            let child_count = children.len();
            let frame_resp = Frame::NONE
                .fill(Color32::from_rgb(0x16, 0x18, 0x1C))
                .corner_radius(CornerRadius {
                    nw: 2,
                    ne: 7,
                    sw: 2,
                    se: 7,
                })
                .inner_margin(Margin {
                    left: 16,
                    right: 14,
                    top: 10,
                    bottom: 4,
                })
                .show(ui, |ui| {
                    ui.set_width(inner_w);
                    for (ci, child) in children.iter().enumerate() {
                        let child_sem = if child_count == 1 {
                            Some(semantic_range.clone())
                        } else if ci == 0 {
                            Some(semantic_range.start..child.range.end.max(semantic_range.start))
                        } else if ci + 1 == child_count {
                            Some(child.range.start..semantic_range.end.max(child.range.start))
                        } else {
                            None
                        };
                        render_block(
                            ctx,
                            ui,
                            child,
                            block_idx,
                            child_sem,
                            scale,
                            inner_w,
                            query,
                            is_active_hit,
                            state,
                            now,
                            sel_frame,
                            events,
                        );
                    }
                });

            // Paint electric-blue left accent bar
            let r = frame_resp.response.rect;
            let bar = Rect::from_min_max(r.min, pos2(r.left() + 3.5, r.bottom()));
            ui.painter()
                .rect_filled(bar, CornerRadius::same(2), color32(theme::DAX_ACCENT_BLUE));
            ui.add_space(12.0);
        }

        Block::List {
            ordered,
            start,
            items,
        } => {
            let marker_w = if *ordered { 28.0 } else { 22.0 };
            let item_w = (col_w - marker_w - 6.0).max(150.0);

            for (i, item) in items.iter().enumerate() {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    let (m_rect, _) =
                        ui.allocate_exact_size(vec2(marker_w, 20.0 * scale), Sense::hover());
                    let mp = ui.painter();

                    if let Some(checked) = item.task {
                        let box_rect = Rect::from_center_size(m_rect.center(), vec2(14.0, 14.0));
                        if checked {
                            mp.rect_filled(
                                box_rect,
                                CornerRadius::same(3),
                                color32(theme::PILL_GIT_BG),
                            );
                            let c = box_rect.center();
                            let s = Stroke::new(1.7_f32, Color32::WHITE);
                            mp.line_segment(
                                [pos2(c.x - 3.6, c.y + 0.2), pos2(c.x - 1.0, c.y + 2.8)],
                                s,
                            );
                            mp.line_segment(
                                [pos2(c.x - 1.0, c.y + 2.8), pos2(c.x + 3.8, c.y - 2.6)],
                                s,
                            );
                        } else {
                            mp.rect_stroke(
                                box_rect,
                                CornerRadius::same(3),
                                Stroke::new(1.3_f32, color32(theme::FG_MUTED)),
                                StrokeKind::Inside,
                            );
                        }
                    } else if *ordered {
                        let num = format!("{}.", start + i as u64);
                        mp.text(
                            pos2(m_rect.right() - 2.0, m_rect.center().y),
                            Align2::RIGHT_CENTER,
                            num,
                            font_body(13.8 * scale),
                            color32(theme::FG_MUTED),
                        );
                    } else {
                        mp.circle_filled(m_rect.center(), 2.6, color32(theme::DAX_ACCENT_BLUE));
                    }

                    ui.vertical(|ui| {
                        ui.set_width(item_w);
                        let sub_count = item.blocks.len();
                        for (si, sub) in item.blocks.iter().enumerate() {
                            let sub_sem = if sub_count == 1 {
                                Some(item.range.clone())
                            } else if si == 0 {
                                Some(item.range.start..sub.range.end.max(item.range.start))
                            } else if si + 1 == sub_count {
                                Some(sub.range.start..item.range.end.max(sub.range.start))
                            } else {
                                None
                            };
                            render_block(
                                ctx,
                                ui,
                                sub,
                                block_idx,
                                sub_sem,
                                scale,
                                item_w,
                                query,
                                is_active_hit,
                                state,
                                now,
                                sel_frame,
                                events,
                            );
                        }
                    });
                });
            }
            ui.add_space(6.0);
        }

        Block::Table {
            alignments,
            headers,
            rows,
        } => {
            render_table(
                ui,
                block_idx,
                alignments,
                headers,
                rows,
                scale,
                col_w,
                query,
                is_active_hit,
                sel_frame,
                events,
            );
        }

        Block::Image { alt, url, .. } => {
            ui.add_space(4.0);
            match classify_image_source(&state.path, url) {
                ImageSource::Local(img_path) => match state.load_or_get_image(ctx, &img_path) {
                    Ok(tex) => {
                        let natural = tex.size_vec2();
                        let max_w = col_w.min(760.0);
                        let scale_fit = if natural.x > max_w && natural.x > 0.0 {
                            max_w / natural.x
                        } else {
                            1.0
                        };
                        let draw_size = natural * scale_fit;
                        let img_widget = egui::Image::new((tex.id(), draw_size))
                            .corner_radius(CornerRadius::same(6));
                        ui.add(img_widget);
                        if !alt.trim().is_empty() {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(alt)
                                    .font(font_italic(12.0 * scale))
                                    .color(color32(theme::FG_MUTED)),
                            );
                        }
                    }
                    Err(err) => {
                        render_image_placeholder(ui, alt, &format!("Local image error: {err}"));
                    }
                },
                ImageSource::RemoteBlocked(remote) => {
                    render_image_placeholder(
                        ui,
                        alt,
                        &format!("Remote image blocked (offline security mode): {remote}"),
                    );
                }
                ImageSource::Invalid(raw) => {
                    render_image_placeholder(ui, alt, &format!("Image not found: {raw}"));
                }
            }
            ui.add_space(12.0);
        }

        Block::ThematicBreak => {
            ui.add_space(8.0);
            let (rect, _) = ui.allocate_exact_size(vec2(col_w, 2.0), Sense::hover());
            ui.painter().line_segment(
                [rect.left_center(), rect.right_center()],
                Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
            );
            ui.add_space(14.0);
        }
    }
}

struct PreparedTableCell {
    galley: std::sync::Arc<egui::Galley>,
    links: Vec<LinkRegion>,
    region: SelectableRegion,
    align: Align,
}

struct PreparedTableRow {
    is_header: bool,
    body_index: usize,
    cells: Vec<PreparedTableCell>,
    height: f32,
}

/// Compute optimal column widths for a Markdown table from each column's natural
/// (single-line) width and the available viewport width.
///
/// - When all columns fit naturally inside `available_w`, distribute leftover
///   space proportionally so the table fills the reading width with zero wrapping.
/// - When natural widths exceed `available_w` but comfortable minimums still fit,
///   lock narrow columns at their natural width (water-filling) and wrap wider
///   columns proportionally within `available_w`.
/// - When even the minimum readable column widths exceed `available_w` (many
///   columns), size each column comfortably (capped at `max_scroll_col_w`) so
///   horizontal scrolling works cleanly without crushing text.
fn compute_table_column_widths(
    natural_widths: &[f32],
    available_w: f32,
    min_col_w: f32,
    min_wrap_col_w: f32,
    max_scroll_col_w: f32,
) -> Vec<f32> {
    let n = natural_widths.len();
    if n == 0 {
        return Vec::new();
    }

    let nat: Vec<f32> = natural_widths.iter().map(|&w| w.max(min_col_w)).collect();
    let mins: Vec<f32> = nat
        .iter()
        .map(|&w| w.min(min_wrap_col_w).max(min_col_w))
        .collect();

    let total_nat: f32 = nat.iter().sum();
    let total_min: f32 = mins.iter().sum();

    if total_nat <= available_w {
        let extra = available_w - total_nat;
        return nat
            .iter()
            .map(|&w| w + extra * (w / total_nat.max(1.0)))
            .collect();
    }

    if total_min > available_w {
        let cap = max_scroll_col_w.max(min_wrap_col_w);
        return nat
            .iter()
            .zip(mins.iter())
            .map(|(&w, &m)| w.clamp(m, cap.max(m)))
            .collect();
    }

    let mut locked = vec![false; n];
    let mut widths = vec![0.0_f32; n];
    let mut remaining = available_w;

    loop {
        let unlocked_count = locked.iter().filter(|&&is_locked| !is_locked).count();
        if unlocked_count == 0 {
            break;
        }
        let fair_share = remaining / unlocked_count as f32;
        let mut locked_any = false;
        for i in 0..n {
            if !locked[i] && nat[i] <= fair_share {
                widths[i] = nat[i];
                locked[i] = true;
                remaining -= nat[i];
                locked_any = true;
            }
        }
        if !locked_any {
            break;
        }
    }

    let unlocked_min_sum: f32 = (0..n).filter(|&i| !locked[i]).map(|i| mins[i]).sum();
    let extra = (remaining - unlocked_min_sum).max(0.0);
    let total_deficit: f32 = (0..n)
        .filter(|&i| !locked[i])
        .map(|i| (nat[i] - mins[i]).max(1.0))
        .sum();

    for i in 0..n {
        if !locked[i] {
            let deficit = (nat[i] - mins[i]).max(1.0);
            widths[i] = mins[i] + extra * (deficit / total_deficit.max(1.0));
        }
    }

    widths
}

#[allow(clippy::too_many_arguments)]
fn render_table(
    ui: &mut egui::Ui,
    block_idx: usize,
    alignments: &[TableAlign],
    headers: &[TableCell],
    rows: &[Vec<TableCell>],
    scale: f32,
    col_w: f32,
    query: &str,
    is_active_hit: bool,
    sel_frame: &mut SelectionFrame,
    events: &mut RenderEvents,
) {
    let num_cols = headers
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0))
        .max(alignments.len());
    if num_cols == 0 {
        return;
    }

    let font_sz = 13.5 * scale;
    let cell_pad_x = (14.0 * scale).clamp(10.0, 20.0);
    let cell_pad_y = (8.5 * scale).clamp(6.0, 14.0);
    let min_col_w = (44.0 * scale).max(36.0);
    let min_wrap_col_w = (120.0 * scale).clamp(96.0, 180.0);
    let max_scroll_col_w = (320.0 * scale).clamp(240.0, 460.0);

    let header_style = InlineStyle {
        size: font_sz,
        color: Color32::from_rgb(0xF4, 0xF6, 0xFA),
        bold: true,
        italic: false,
        strike: false,
        is_link: false,
    };
    let body_style = InlineStyle {
        size: font_sz,
        color: color32(theme::FG_DEFAULT),
        bold: false,
        italic: false,
        strike: false,
        is_link: false,
    };

    // Pass 1: Measure natural single-line width of each column across header and body rows.
    let mut natural_widths = vec![min_col_w; num_cols];
    let measure_unwrapped = |ui: &egui::Ui, inlines: &[InlineNode], style: InlineStyle| -> f32 {
        if inlines.is_empty() {
            return 0.0;
        }
        let mut job = LayoutJob::default();
        job.wrap.max_width = f32::INFINITY;
        let mut links = Vec::new();
        let mut spans = Vec::new();
        let mut wrappers = Vec::new();
        let mut char_cursor = 0usize;
        build_inline_job(
            inlines,
            style,
            query,
            is_active_hit,
            &mut job,
            &mut links,
            &mut spans,
            &mut wrappers,
            &mut char_cursor,
        );
        ui.fonts(|f| f.layout_job(job).size().x)
    };

    for (ci, cell) in headers.iter().enumerate() {
        let w = measure_unwrapped(ui, &cell.inlines, header_style).ceil() + cell_pad_x * 2.0 + 2.0;
        natural_widths[ci] = natural_widths[ci].max(w);
    }
    for row in rows {
        for (ci, cell) in row.iter().enumerate() {
            let w =
                measure_unwrapped(ui, &cell.inlines, body_style).ceil() + cell_pad_x * 2.0 + 2.0;
            natural_widths[ci] = natural_widths[ci].max(w);
        }
    }

    let inner_avail_w = (col_w - 2.0).max(160.0);
    let col_widths = compute_table_column_widths(
        &natural_widths,
        inner_avail_w,
        min_col_w,
        min_wrap_col_w,
        max_scroll_col_w,
    );
    let table_w: f32 = col_widths.iter().sum();
    let needs_hscroll = table_w > inner_avail_w + 0.5;

    // Pass 2: Pre-layout every cell at its resolved column width to compute exact row heights.
    let prepare_row = |ui: &egui::Ui,
                       cells: &[TableCell],
                       style: InlineStyle,
                       is_header: bool,
                       body_index: usize|
     -> PreparedTableRow {
        let mut prepared_cells = Vec::with_capacity(num_cols);
        let mut max_text_h = font_sz * 1.25;

        for (ci, &col_width) in col_widths.iter().enumerate() {
            let align = table_cell_align(alignments.get(ci).copied());
            let content_w = (col_width - cell_pad_x * 2.0).max(16.0);
            let mut job = LayoutJob::default();
            job.wrap.max_width = content_w;
            job.halign = align;
            let mut links = Vec::new();
            let mut spans = Vec::new();
            let mut wrappers = Vec::new();
            let mut char_cursor = 0usize;
            let mut cell_range = 0..0;

            if let Some(cell) = cells.get(ci) {
                cell_range = cell.range.clone();
                build_inline_job(
                    &cell.inlines,
                    style,
                    query,
                    is_active_hit,
                    &mut job,
                    &mut links,
                    &mut spans,
                    &mut wrappers,
                    &mut char_cursor,
                );
            }

            let plain_text = job.text.clone();
            let galley = ui.fonts(|f| f.layout_job(job));
            max_text_h = max_text_h.max(galley.size().y);
            let region = SelectableRegion {
                region_idx: 0,
                block_idx,
                char_len: char_cursor,
                plain_text,
                kind: RegionKind::Inline {
                    semantic_range: cell_range,
                },
                spans,
                wrappers,
            };
            prepared_cells.push(PreparedTableCell {
                galley,
                links,
                region,
                align,
            });
        }

        PreparedTableRow {
            is_header,
            body_index,
            cells: prepared_cells,
            height: max_text_h + cell_pad_y * 2.0,
        }
    };

    let mut prepared_rows = Vec::with_capacity(rows.len() + usize::from(!headers.is_empty()));
    if !headers.is_empty() {
        prepared_rows.push(prepare_row(ui, headers, header_style, true, 0));
    }
    for (ri, row) in rows.iter().enumerate() {
        prepared_rows.push(prepare_row(ui, row, body_style, false, ri));
    }
    let total_rows = prepared_rows.len();

    // Pass 3: Render card frame and full-width rows with subtle dividers and zebra striping.
    ui.add_space(4.0);
    Frame::NONE
        .fill(color32(theme::BG_TITLEBAR))
        .stroke(Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(1))
        .show(ui, |ui| {
            ui.set_width(inner_avail_w);

            let render_rows = |ui: &mut egui::Ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                let header_bg = Color32::from_rgb(0x21, 0x24, 0x2A);
                let stripe_bg = Color32::from_rgb(0x1D, 0x1F, 0x24);
                let header_sep = Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE));
                let row_sep = Stroke::new(
                    1.0_f32,
                    Color32::from_rgba_unmultiplied(0x34, 0x37, 0x3D, 130),
                );
                let col_sep = Stroke::new(
                    1.0_f32,
                    Color32::from_rgba_unmultiplied(0x34, 0x37, 0x3D, 75),
                );

                for (row_idx, row) in prepared_rows.into_iter().enumerate() {
                    let (_, row_rect) = ui.allocate_space(vec2(table_w, row.height));
                    let is_first = row_idx == 0;
                    let is_last = row_idx + 1 == total_rows;

                    let fill = if row.is_header {
                        Some(header_bg)
                    } else if row.body_index % 2 == 1 {
                        Some(stripe_bg)
                    } else {
                        None
                    };

                    let painter = ui.painter();
                    if let Some(bg) = fill {
                        let rounding = if needs_hscroll {
                            CornerRadius::ZERO
                        } else {
                            CornerRadius {
                                nw: if is_first { 7 } else { 0 },
                                ne: if is_first { 7 } else { 0 },
                                sw: if is_last { 7 } else { 0 },
                                se: if is_last { 7 } else { 0 },
                            }
                        };
                        painter.rect_filled(row_rect, rounding, bg);
                    }

                    if !is_last {
                        let sep = if row.is_header { header_sep } else { row_sep };
                        let y = row_rect.bottom() - 0.5;
                        painter.line_segment(
                            [pos2(row_rect.left(), y), pos2(row_rect.right(), y)],
                            sep,
                        );
                    }

                    let mut x = row_rect.left();
                    for (ci, cell) in row.cells.into_iter().enumerate() {
                        let cw = col_widths[ci];
                        if ci > 0 {
                            ui.painter().line_segment(
                                [pos2(x, row_rect.top()), pos2(x, row_rect.bottom())],
                                col_sep,
                            );
                        }

                        let cell_content_rect = Rect::from_min_max(
                            pos2(x + cell_pad_x, row_rect.top() + cell_pad_y),
                            pos2(
                                (x + cw - cell_pad_x).max(x + cell_pad_x + 1.0),
                                (row_rect.bottom() - cell_pad_y)
                                    .max(row_rect.top() + cell_pad_y + 1.0),
                            ),
                        );
                        let cell_clip_rect = Rect::from_min_max(
                            pos2(x + 2.0, row_rect.top() + 1.0),
                            pos2(
                                (x + cw - 2.0).max(x + 3.0),
                                (row_rect.bottom() - 1.0).max(row_rect.top() + 2.0),
                            ),
                        );
                        let mut cell_ui = ui.new_child(
                            UiBuilder::new()
                                .id_salt(("dax_md_cell", block_idx, row_idx, ci))
                                .max_rect(cell_content_rect)
                                .layout(Layout::top_down(cell.align)),
                        );
                        cell_ui.set_clip_rect(cell_clip_rect.intersect(cell_ui.clip_rect()));
                        render_selectable_region(
                            &mut cell_ui,
                            cell.galley,
                            cell.region,
                            &cell.links,
                            sel_frame,
                            events,
                        );

                        x += cw;
                    }
                }
            };

            if needs_hscroll {
                ScrollArea::horizontal()
                    .id_salt(("dax_md_table_hscroll", block_idx))
                    .auto_shrink([false, true])
                    .show(ui, render_rows);
            } else {
                render_rows(ui);
            }
        });
    ui.add_space(14.0);
}

fn table_cell_align(align: Option<TableAlign>) -> Align {
    match align.unwrap_or(TableAlign::None) {
        TableAlign::None | TableAlign::Left => Align::LEFT,
        TableAlign::Center => Align::Center,
        TableAlign::Right => Align::RIGHT,
    }
}

fn render_image_placeholder(ui: &mut egui::Ui, alt: &str, detail: &str) {
    Frame::NONE
        .fill(color32(theme::BG_TITLEBAR))
        .stroke(Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            if !alt.trim().is_empty() {
                ui.label(
                    RichText::new(format!("Image: {alt}"))
                        .font(font_bold(12.2))
                        .color(color32(theme::FG_DEFAULT)),
                );
            }
            ui.label(
                RichText::new(detail)
                    .font(font_mono(11.2))
                    .color(color32(theme::FG_MUTED)),
            );
        });
}

#[allow(clippy::too_many_arguments)]
fn render_inlines(
    ui: &mut egui::Ui,
    block_idx: usize,
    semantic_range: Range<usize>,
    inlines: &[InlineNode],
    base: InlineStyle,
    query: &str,
    is_active_hit: bool,
    sel_frame: &mut SelectionFrame,
    events: &mut RenderEvents,
) {
    let mut job = LayoutJob::default();
    job.wrap.max_width = ui.available_width();
    let mut links = Vec::new();
    let mut spans = Vec::new();
    let mut wrappers = Vec::new();
    let mut char_cursor = 0usize;

    build_inline_job(
        inlines,
        base,
        query,
        is_active_hit,
        &mut job,
        &mut links,
        &mut spans,
        &mut wrappers,
        &mut char_cursor,
    );

    let plain_text = job.text.clone();
    let galley = ui.fonts(|f| f.layout_job(job));
    let region = SelectableRegion {
        region_idx: 0,
        block_idx,
        char_len: char_cursor,
        plain_text,
        kind: RegionKind::Inline { semantic_range },
        spans,
        wrappers,
    };
    render_selectable_region(ui, galley, region, &links, sel_frame, events);
}

fn render_selectable_region(
    ui: &mut egui::Ui,
    galley: std::sync::Arc<egui::Galley>,
    mut region: SelectableRegion,
    links: &[LinkRegion],
    sel_frame: &mut SelectionFrame,
    events: &mut RenderEvents,
) {
    let region_idx = sel_frame.regions.len();
    region.region_idx = region_idx;
    let char_len = region.char_len;

    let alloc_size = vec2(galley.size().x.max(1.0), galley.size().y.max(1.0));
    let (rect, resp) = ui.allocate_exact_size(alloc_size, Sense::click_and_drag());
    let galley_pos = match galley.job.halign {
        Align::LEFT => rect.left_top(),
        Align::Center => rect.center_top(),
        Align::RIGHT => rect.right_top(),
    };

    // Paint selection highlight beneath glyphs when this region overlaps the active selection.
    if let Some((sel_start, sel_end)) = sel_frame.active_selection {
        if region_idx >= sel_start.region_idx && region_idx <= sel_end.region_idx {
            let local_start = if region_idx == sel_start.region_idx {
                sel_start.char_idx.min(char_len)
            } else {
                0
            };
            let local_end = if region_idx == sel_end.region_idx {
                sel_end.char_idx.min(char_len)
            } else {
                char_len
            };
            if local_start < local_end {
                paint_galley_selection(ui.painter(), &galley, galley_pos, local_start, local_end);
            }
        }
    }

    // Paint formatted text glyphs.
    ui.painter()
        .galley(galley_pos, galley.clone(), color32(theme::FG_DEFAULT));

    // Link hover/click or text I-beam cursor.
    let mut hovering_link = false;
    if let Some(hover_pos) = resp.hover_pos() {
        let local = hover_pos - galley_pos;
        let cursor = galley.cursor_from_pos(local);
        let idx = cursor.ccursor.index;
        if let Some(region_link) = links
            .iter()
            .find(|r| idx >= r.char_start && idx < r.char_end)
        {
            hovering_link = true;
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            let tip = if region_link.title.is_empty() {
                region_link.url.clone()
            } else {
                format!("{} — {}", region_link.title, region_link.url)
            };
            resp.clone().on_hover_text(tip);

            if sel_frame.allow_link_click && resp.clicked() {
                let open_new_tab = ui.input(|i| i.modifiers.ctrl || i.modifiers.mac_cmd);
                events.clicked_link = Some((region_link.url.clone(), open_new_tab));
                events.consumed_primary_click = true;
            }
        }
        if !hovering_link {
            ui.ctx().set_cursor_icon(CursorIcon::Text);
        }
    }

    sel_frame.geoms.push(RenderedRegionGeom {
        region_idx,
        char_len,
        rect,
        galley_pos,
        galley,
    });
    sel_frame.regions.push(region);
}

fn paint_galley_selection(
    painter: &egui::Painter,
    galley: &egui::Galley,
    galley_pos: Pos2,
    local_start: usize,
    local_end: usize,
) {
    let sel_fill = Color32::from_rgba_unmultiplied(
        theme::DAX_ACCENT_BLUE.r,
        theme::DAX_ACCENT_BLUE.g,
        theme::DAX_ACCENT_BLUE.b,
        62,
    );
    let mut row_char_start = 0usize;
    for placed_row in &galley.rows {
        let row_chars = placed_row.char_count_excluding_newline();
        let row_total = row_chars + usize::from(placed_row.ends_with_newline);
        let row_char_end = row_char_start + row_total;

        if local_end > row_char_start && local_start < row_char_end {
            let c0 = local_start.saturating_sub(row_char_start).min(row_chars);
            let c1 = local_end.saturating_sub(row_char_start).min(row_chars);
            let x0 = placed_row.x_offset(c0);
            let mut x1 = placed_row.x_offset(c1);
            if local_end > row_char_start + row_chars && placed_row.ends_with_newline {
                x1 = (x1 + 6.0).max(x0 + 6.0);
            }
            if x1 > x0 {
                let row_rect = placed_row.rect;
                let hl_rect = Rect::from_min_max(
                    pos2(galley_pos.x + x0, galley_pos.y + row_rect.top()),
                    pos2(galley_pos.x + x1, galley_pos.y + row_rect.bottom()),
                );
                painter.rect_filled(hl_rect, CornerRadius::same(2), sel_fill);
            }
        }
        row_char_start = row_char_end;
    }
}

fn hit_test_regions(geoms: &[RenderedRegionGeom], pos: Pos2) -> Option<DocCursor> {
    if geoms.is_empty() {
        return None;
    }

    // 1. Direct vertical band match (preferring the closest region in X for table rows).
    let mut band_best: Option<(&RenderedRegionGeom, f32)> = None;
    for g in geoms {
        if pos.y >= g.rect.top() && pos.y <= g.rect.bottom() {
            let dx = if pos.x < g.rect.left() {
                g.rect.left() - pos.x
            } else if pos.x > g.rect.right() {
                pos.x - g.rect.right()
            } else {
                0.0
            };
            if band_best.is_none_or(|(_, best_dx)| dx < best_dx) {
                band_best = Some((g, dx));
            }
        }
    }
    if let Some((g, _)) = band_best {
        let local = pos - g.galley_pos;
        let idx = g
            .galley
            .cursor_from_pos(local)
            .ccursor
            .index
            .min(g.char_len);
        return Some(DocCursor::new(g.region_idx, idx));
    }

    // 2. Pointer lies in vertical padding above, below, or between blocks.
    let first = &geoms[0];
    if pos.y < first.rect.top() {
        return Some(DocCursor::new(first.region_idx, 0));
    }
    let last = geoms.last().unwrap();
    if pos.y > last.rect.bottom() {
        return Some(DocCursor::new(last.region_idx, last.char_len));
    }

    // Snap cleanly to the end of the nearest block above or start of the nearest block below.
    let mut closest_above: Option<&RenderedRegionGeom> = None;
    let mut closest_below: Option<&RenderedRegionGeom> = None;
    for g in geoms {
        if g.rect.bottom() <= pos.y {
            if closest_above.is_none_or(|prev| g.rect.bottom() >= prev.rect.bottom()) {
                closest_above = Some(g);
            }
        } else if g.rect.top() >= pos.y
            && closest_below.is_none_or(|prev| g.rect.top() < prev.rect.top())
        {
            closest_below = Some(g);
        }
    }

    match (closest_above, closest_below) {
        (Some(above), Some(below)) => {
            if (pos.y - above.rect.bottom()) <= (below.rect.top() - pos.y) {
                Some(DocCursor::new(above.region_idx, above.char_len))
            } else {
                Some(DocCursor::new(below.region_idx, 0))
            }
        }
        (Some(above), None) => Some(DocCursor::new(above.region_idx, above.char_len)),
        (None, Some(below)) => Some(DocCursor::new(below.region_idx, 0)),
        (None, None) => None,
    }
}

fn handle_document_selection(
    ctx: &egui::Context,
    content_rect: Rect,
    now: f64,
    state: &mut MarkdownTabState,
    sel_frame: &SelectionFrame,
    consumed_primary_click: bool,
) {
    let (primary_pressed, primary_down, pointer_pos, shift_held) = ctx.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.interact_pos(),
            i.modifiers.shift,
        )
    });

    // Reserve right 14px margin for vertical ScrollArea bar so scrollbar drags don't select text.
    let selectable_rect = Rect::from_min_max(
        content_rect.min,
        pos2(
            (content_rect.right() - 14.0).max(content_rect.left()),
            content_rect.bottom(),
        ),
    );

    if primary_pressed && !consumed_primary_click {
        if let Some(pos) = pointer_pos {
            if selectable_rect.contains(pos) {
                if let Some(cursor) = hit_test_regions(&sel_frame.geoms, pos) {
                    let near_prev = state.last_click_pos.is_some_and(|prev| {
                        (now - state.last_click_at) <= DOUBLE_CLICK_WINDOW_SECS
                            && prev.distance(pos) <= DOUBLE_CLICK_MAX_DIST
                    });
                    state.click_streak = if near_prev {
                        (state.click_streak % 3) + 1
                    } else {
                        1
                    };
                    state.last_click_at = now;
                    state.last_click_pos = Some(pos);

                    if shift_held {
                        if let Some(existing) = state.selection {
                            state.selection = Some(DocSelection::new(existing.anchor, cursor));
                            state.is_dragging_selection = true;
                            return;
                        }
                    }

                    match state.click_streak {
                        2 => {
                            if let Some(region) = sel_frame.regions.get(cursor.region_idx) {
                                let bounds = word_bounds_at(&region.plain_text, cursor.char_idx);
                                state.selection = Some(DocSelection::new(
                                    DocCursor::new(cursor.region_idx, bounds.start),
                                    DocCursor::new(cursor.region_idx, bounds.end),
                                ));
                                state.is_dragging_selection = false;
                            }
                        }
                        3 => {
                            if let Some(region) = sel_frame.regions.get(cursor.region_idx) {
                                state.selection = Some(DocSelection::new(
                                    DocCursor::new(cursor.region_idx, 0),
                                    DocCursor::new(cursor.region_idx, region.char_len),
                                ));
                                state.is_dragging_selection = false;
                            }
                        }
                        _ => {
                            state.selection = Some(DocSelection::new(cursor, cursor));
                            state.is_dragging_selection = true;
                        }
                    }
                } else {
                    state.clear_selection();
                }
            }
        }
    } else if state.is_dragging_selection && primary_down {
        if let Some(pos) = pointer_pos {
            if let Some(cursor) = hit_test_regions(&sel_frame.geoms, pos) {
                if let Some(sel) = &mut state.selection {
                    sel.focus = cursor;
                }
            }
            // Gentle auto-scroll when dragging near the top or bottom edge of the viewport.
            if pos.y < content_rect.top() + 24.0 {
                state.queue_scroll_delta(-18.0);
            } else if pos.y > content_rect.bottom() - 24.0 {
                state.queue_scroll_delta(18.0);
            }
        }
    } else if state.is_dragging_selection && !primary_down {
        state.is_dragging_selection = false;
        if state.selection.is_some_and(DocSelection::is_empty) {
            state.selection = None;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_inline_job(
    inlines: &[InlineNode],
    style: InlineStyle,
    query: &str,
    is_active_hit: bool,
    job: &mut LayoutJob,
    links: &mut Vec<LinkRegion>,
    spans: &mut Vec<CharSourceSpan>,
    wrappers: &mut Vec<InlineWrapper>,
    char_cursor: &mut usize,
) {
    for node in inlines {
        match &node.kind {
            Inline::Text(text) => {
                let start = *char_cursor;
                let fmt = inline_text_format(style);
                append_with_search_highlight(job, text, fmt, query, is_active_hit);
                *char_cursor += text.chars().count();
                if *char_cursor > start {
                    spans.push(CharSourceSpan {
                        char_range: start..*char_cursor,
                        raw_range: node.range.clone(),
                        atomic_syntax: false,
                    });
                }
            }
            Inline::Code(code) => {
                let start = *char_cursor;
                let padded = format!(" {code} ");
                let fmt = TextFormat {
                    font_id: font_mono((style.size * 0.88).max(10.0)),
                    color: if style.is_link {
                        color32(theme::ANSI_16[12])
                    } else {
                        Color32::from_rgb(0xE8, 0xB8, 0x7A)
                    },
                    background: color32(theme::BG_TAB_ACTIVE),
                    ..Default::default()
                };
                append_with_search_highlight(job, &padded, fmt, query, is_active_hit);
                *char_cursor += padded.chars().count();
                if *char_cursor > start {
                    spans.push(CharSourceSpan {
                        char_range: start..*char_cursor,
                        raw_range: node.range.clone(),
                        atomic_syntax: true,
                    });
                    wrappers.push(InlineWrapper {
                        char_range: start..*char_cursor,
                        raw_range: node.range.clone(),
                        delimiter: None,
                    });
                }
            }
            Inline::Strong(children) => {
                let start = *char_cursor;
                let mut next = style;
                next.bold = true;
                build_inline_job(
                    children,
                    next,
                    query,
                    is_active_hit,
                    job,
                    links,
                    spans,
                    wrappers,
                    char_cursor,
                );
                if *char_cursor > start {
                    wrappers.push(InlineWrapper {
                        char_range: start..*char_cursor,
                        raw_range: node.range.clone(),
                        delimiter: Some("**"),
                    });
                }
            }
            Inline::Emphasis(children) => {
                let start = *char_cursor;
                let mut next = style;
                next.italic = true;
                build_inline_job(
                    children,
                    next,
                    query,
                    is_active_hit,
                    job,
                    links,
                    spans,
                    wrappers,
                    char_cursor,
                );
                if *char_cursor > start {
                    wrappers.push(InlineWrapper {
                        char_range: start..*char_cursor,
                        raw_range: node.range.clone(),
                        delimiter: Some("*"),
                    });
                }
            }
            Inline::Strikethrough(children) => {
                let start = *char_cursor;
                let mut next = style;
                next.strike = true;
                build_inline_job(
                    children,
                    next,
                    query,
                    is_active_hit,
                    job,
                    links,
                    spans,
                    wrappers,
                    char_cursor,
                );
                if *char_cursor > start {
                    wrappers.push(InlineWrapper {
                        char_range: start..*char_cursor,
                        raw_range: node.range.clone(),
                        delimiter: Some("~~"),
                    });
                }
            }
            Inline::Link {
                url,
                title,
                children,
            } => {
                let start = *char_cursor;
                let mut next = style;
                next.is_link = true;
                next.color = color32(theme::ANSI_16[4]); // Crisp One Dark blue #61AFEF
                build_inline_job(
                    children,
                    next,
                    query,
                    is_active_hit,
                    job,
                    links,
                    spans,
                    wrappers,
                    char_cursor,
                );
                let end = *char_cursor;
                if end > start {
                    links.push(LinkRegion {
                        char_start: start,
                        char_end: end,
                        url: url.clone(),
                        title: title.clone(),
                    });
                    wrappers.push(InlineWrapper {
                        char_range: start..end,
                        raw_range: node.range.clone(),
                        delimiter: None,
                    });
                }
            }
            Inline::Image { alt, url } => {
                let start = *char_cursor;
                let label = if alt.trim().is_empty() {
                    format!("[image: {url}]")
                } else {
                    format!("[{alt}]")
                };
                let fmt = TextFormat {
                    font_id: font_italic(style.size * 0.92),
                    color: color32(theme::FG_MUTED),
                    ..Default::default()
                };
                job.append(&label, 0.0, fmt);
                *char_cursor += label.chars().count();
                if *char_cursor > start {
                    spans.push(CharSourceSpan {
                        char_range: start..*char_cursor,
                        raw_range: node.range.clone(),
                        atomic_syntax: true,
                    });
                    wrappers.push(InlineWrapper {
                        char_range: start..*char_cursor,
                        raw_range: node.range.clone(),
                        delimiter: None,
                    });
                }
            }
            Inline::SoftBreak => {
                let start = *char_cursor;
                job.append(" ", 0.0, inline_text_format(style));
                *char_cursor += 1;
                spans.push(CharSourceSpan {
                    char_range: start..*char_cursor,
                    raw_range: node.range.clone(),
                    atomic_syntax: false,
                });
            }
            Inline::HardBreak => {
                let start = *char_cursor;
                job.append("\n", 0.0, inline_text_format(style));
                *char_cursor += 1;
                spans.push(CharSourceSpan {
                    char_range: start..*char_cursor,
                    raw_range: node.range.clone(),
                    atomic_syntax: false,
                });
            }
        }
    }
}

fn inline_text_format(style: InlineStyle) -> TextFormat {
    let font_id = if style.bold {
        font_bold(style.size)
    } else if style.italic {
        font_italic(style.size)
    } else {
        font_body(style.size)
    };
    let mut fmt = TextFormat {
        font_id,
        color: style.color,
        italics: style.italic && style.bold,
        ..Default::default()
    };
    if style.strike {
        fmt.strikethrough = Stroke::new(1.1_f32, style.color);
    }
    if style.is_link {
        fmt.underline = Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(0xFF, 0x78, 0x49, 150),
        );
    }
    fmt
}

fn append_with_search_highlight(
    job: &mut LayoutJob,
    text: &str,
    base_fmt: TextFormat,
    query: &str,
    is_active_hit: bool,
) {
    if query.is_empty() || text.is_empty() {
        job.append(text, 0.0, base_fmt);
        return;
    }

    let lower_query = query.to_ascii_lowercase();
    let lower_text = text.to_ascii_lowercase();
    // Guard against rare Unicode case-expansion length mismatch
    if lower_text.len() != text.len() {
        job.append(text, 0.0, base_fmt);
        return;
    }

    let hl_bg = if is_active_hit {
        Color32::from_rgba_unmultiplied(0xE5, 0xC0, 0x7B, 145)
    } else {
        Color32::from_rgba_unmultiplied(0xE5, 0xC0, 0x7B, 70)
    };

    let mut cursor = 0usize;
    while let Some(rel) = lower_text[cursor..].find(&lower_query) {
        let start = cursor + rel;
        let end = start + lower_query.len();
        if start > cursor {
            job.append(&text[cursor..start], 0.0, base_fmt.clone());
        }
        let mut hit_fmt = base_fmt.clone();
        hit_fmt.background = hl_bg;
        if is_active_hit {
            hit_fmt.color = Color32::from_rgb(0x10, 0x11, 0x13);
        }
        job.append(&text[start..end], 0.0, hit_fmt);
        cursor = end;
    }
    if cursor < text.len() {
        job.append(&text[cursor..], 0.0, base_fmt);
    }
}

/// Paint a sleek translucent drop overlay when dragging files over the daX window.
pub fn paint_drop_overlay(
    ctx: &egui::Context,
    corner_radius: u8,
    title: &str,
    subtitle: &str,
    accent: Color32,
) {
    let screen = ctx.screen_rect();
    egui::Area::new(Id::new("dax_file_drop_overlay"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .interactable(false)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::hover());
            let p = ui.painter();
            p.rect_filled(
                rect,
                CornerRadius::same(corner_radius),
                Color32::from_rgba_unmultiplied(16, 17, 19, 195),
            );
            let card = Rect::from_center_size(rect.center(), vec2(380.0, 128.0));
            p.rect_filled(card, CornerRadius::same(12), color32(theme::BG_TITLEBAR));
            p.rect_stroke(
                card,
                CornerRadius::same(12),
                Stroke::new(2.0_f32, accent),
                StrokeKind::Inside,
            );
            p.text(
                pos2(card.center().x, card.center().y - 12.0),
                Align2::CENTER_CENTER,
                title,
                font_bold(16.0),
                Color32::WHITE,
            );
            let sub_rect = Rect::from_center_size(
                pos2(card.center().x, card.center().y + 18.0),
                vec2(344.0, 22.0),
            );
            ui.painter_at(sub_rect).text(
                sub_rect.center(),
                Align2::CENTER_CENTER,
                subtitle,
                font_body(12.2),
                color32(theme::FG_MUTED),
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_column_widths_expand_when_natural_fits() {
        let widths = compute_table_column_widths(&[200.0, 320.0, 180.0], 800.0, 44.0, 120.0, 320.0);
        assert_eq!(widths.len(), 3);
        let sum: f32 = widths.iter().sum();
        assert!((sum - 800.0).abs() < 0.01, "expected sum 800.0, got {sum}");
        assert!(widths[0] > 200.0);
        assert!(widths[1] > 320.0);
        assert!(widths[2] > 180.0);
        assert!(widths[1] > widths[0] && widths[0] > widths[2]);
    }

    #[test]
    fn table_column_widths_water_fill_protects_short_columns() {
        let widths = compute_table_column_widths(&[110.0, 900.0, 75.0], 800.0, 44.0, 120.0, 320.0);
        let sum: f32 = widths.iter().sum();
        assert!((sum - 800.0).abs() < 0.01, "expected sum 800.0, got {sum}");
        assert!((widths[0] - 110.0).abs() < 0.01);
        assert!((widths[2] - 75.0).abs() < 0.01);
        assert!((widths[1] - 615.0).abs() < 0.01);
    }

    #[test]
    fn table_column_widths_overflow_to_horizontal_scroll_when_many_columns() {
        let natural = [150.0, 220.0, 180.0, 450.0, 160.0, 140.0, 200.0, 240.0];
        let widths = compute_table_column_widths(&natural, 760.0, 44.0, 120.0, 320.0);
        let sum: f32 = widths.iter().sum();
        assert!(
            sum > 760.0,
            "expected horizontal scroll overflow, got {sum}"
        );
        assert!(widths.iter().all(|w| (120.0..=320.0).contains(w)));
        assert!((widths[3] - 320.0).abs() < 0.01);
    }

    #[test]
    fn table_renders_without_collapsing_columns_in_egui() {
        let src = "\
| Mecanismo | Beneficio | Elimina avisos del sistema |
| :--- | :--- | :--- |
| SHA-256 | Integridad respecto al hash publicado | No |
| GitHub Artifact Attestations | Procedencia verificable del artefacto y su build | No |
| SBOM | Inventario de dependencias | No |
";
        let doc = parse_markdown(src);
        let table = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, Block::Table { .. }))
            .expect("expected parsed table block");

        let ctx = egui::Context::default();
        crate::ui::configure_fonts(&ctx);
        let mut rendered_rect = Rect::NOTHING;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(960.0, 720.0))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut events = RenderEvents::default();
                    let mut sel_frame = SelectionFrame {
                        active_selection: None,
                        regions: Vec::new(),
                        geoms: Vec::new(),
                        allow_link_click: true,
                    };
                    let col_w = 780.0;
                    ui.set_width(col_w);
                    let resp = ui.scope(|ui| {
                        if let Block::Table {
                            alignments,
                            headers,
                            rows,
                        } = &table.kind
                        {
                            render_table(
                                ui,
                                0,
                                alignments,
                                headers,
                                rows,
                                1.0,
                                col_w,
                                "",
                                false,
                                &mut sel_frame,
                                &mut events,
                            );
                        }
                    });
                    rendered_rect = resp.response.rect;
                });
            },
        );

        // Table must span the reading column width instead of collapsing to ~180px
        assert!(
            rendered_rect.width() >= 760.0,
            "expected full-width table, got width {}",
            rendered_rect.width()
        );
        // 4 compact rows (1 header + 3 body rows) should not blow up vertically from ~40px wrapping
        assert!(
            rendered_rect.height() < 260.0,
            "table height {} looks collapsed/over-wrapped",
            rendered_rect.height()
        );
    }

    #[test]
    fn table_multiline_rows_do_not_overlap_when_last_column_is_short() {
        let single_line_src = "\
| Mecanismo | Beneficio | Elimina avisos |
| :--- | :--- | :--- |
| SHA-256 | Corto | No |
| Attestations | Corto | No |
| Auditoria | Corto | No |
";
        let multiline_src = "\
| Mecanismo | Beneficio | Elimina avisos |
| :--- | :--- | :--- |
| SHA-256 | Integridad respecto al hash publicado y verificable en cada release oficial | No |
| Attestations | Procedencia verificable del artefacto y su build completo en GitHub Actions | No |
| Auditoria | Deteccion de vulnerabilidades conocidas en dependencias de Rust y sistema | No |
";
        let render_height = |src: &str| -> f32 {
            let doc = parse_markdown(src);
            let table = doc
                .blocks
                .iter()
                .find(|b| matches!(b.kind, Block::Table { .. }))
                .expect("expected parsed table block");
            let ctx = egui::Context::default();
            crate::ui::configure_fonts(&ctx);
            let mut height = 0.0_f32;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 900.0))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let mut events = RenderEvents::default();
                        let mut sel_frame = SelectionFrame {
                            active_selection: None,
                            regions: Vec::new(),
                            geoms: Vec::new(),
                            allow_link_click: true,
                        };
                        let col_w = 600.0;
                        ui.set_width(col_w);
                        let resp = ui.scope(|ui| {
                            if let Block::Table {
                                alignments,
                                headers,
                                rows,
                            } = &table.kind
                            {
                                render_table(
                                    ui,
                                    0,
                                    alignments,
                                    headers,
                                    rows,
                                    1.0,
                                    col_w,
                                    "",
                                    false,
                                    &mut sel_frame,
                                    &mut events,
                                );
                            }
                        });
                        height = resp.response.rect.height();
                    });
                },
            );
            height
        };

        let h_single = render_height(single_line_src);
        let h_multi = render_height(multiline_src);

        // Three body rows each wrap to 2+ lines in the middle column while the last column
        // stays a single line ("No"), so total height must grow by at least ~3 extra lines.
        assert!(
            h_multi >= h_single + 40.0,
            "multiline rows overlapped instead of expanding vertically: single={h_single}, multi={h_multi}"
        );
    }

    #[test]
    fn rendered_markdown_multi_block_selection_preserves_original_syntax() {
        let src = "\
# Arquitectura Dax

Usa **pulldown-cmark** con `into_offset_iter()` y [enlaces](https://dax.dev).

- [x] Fase 1 lista
- [ ] Fase 2 pendiente

```rust
fn hello() {
    println!(\"hi\");
}
```
";
        let doc = Arc::new(parse_markdown(src));
        let mut state = MarkdownTabState::base(Path::new("spec.md"), 0.0);
        state.doc = Some(doc);
        state.toc_open = false;

        let agents: Vec<AgentTargetSummary> = crate::agents::default_agent_profiles()
            .iter()
            .map(|p| AgentTargetSummary::from_profile(p, false))
            .collect();

        let ctx = egui::Context::default();
        crate::ui::configure_fonts(&ctx);
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(960.0, 900.0))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = show_markdown_view(ctx, ui, 1, &mut state, &agents, 14.5, 0);
                });
            },
        );

        assert!(
            state.last_regions.len() >= 5,
            "expected heading + paragraph + 2 list items + code block regions, got {}",
            state.last_regions.len()
        );

        // 1. Multi-block selection from Heading (region 0) through first List item (region 2)
        state.selection = Some(DocSelection::new(
            DocCursor::new(0, 0),
            DocCursor::new(2, state.last_regions[2].char_len),
        ));
        let frag = state
            .selected_fragment()
            .expect("multi-block selection should extract original Markdown");
        assert_eq!(
            frag.markdown,
            "# Arquitectura Dax\n\nUsa **pulldown-cmark** con `into_offset_iter()` y [enlaces](https://dax.dev).\n\n- [x] Fase 1 lista"
        );

        // 2. Agent quick-picker emits clean SendToAgentEvent with exact original Markdown
        state.open_agent_menu(None);
        assert!(state.is_agent_menu_open());
        state.move_agent_menu_highlight(1, agents.len()); // Claude -> Agy
        let emitted = state
            .confirm_agent_menu_index(None, &agents)
            .expect("confirming highlighted agent should emit SendToAgentEvent");
        assert!(!state.is_agent_menu_open());
        assert_eq!(emitted.agent_id, "agy");
        assert_eq!(emitted.agent_label, "Agy");
        assert_eq!(emitted.text, frag.markdown);
        assert_eq!(emitted.source_file, Some(PathBuf::from("spec.md")));

        // 3. Select all preserves the entire Markdown document cleanly
        state.select_all();
        let all = state
            .selected_fragment()
            .expect("select_all should extract full Markdown");
        assert_eq!(all.markdown, src.trim_end_matches('\n'));

        // 4. Raw mode selection strips line-number gutter
        state.raw_mode = true;
        state.clear_selection();
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(960.0, 900.0))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = show_markdown_view(ctx, ui, 1, &mut state, &agents, 14.5, 0);
                });
            },
        );
        state.select_all();
        let raw_frag = state
            .selected_fragment()
            .expect("raw mode select_all should extract clean Markdown");
        assert_eq!(raw_frag.markdown, src.trim_end_matches('\n'));
    }
}
