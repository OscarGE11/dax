//! Safe, offline-first GitHub-Flavored Markdown parser, document AST, TOC, search,
//! and local path/link security validators for daX's native Markdown Viewer.

pub mod highlight;
pub mod selection;

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::Arc;
use std::time::SystemTime;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::markdown::highlight::{highlight_code, HighlightSpan};
use crate::shell::is_safe_local_disk_path;

/// Maximum Markdown source file size accepted by the viewer (10 MiB).
pub const MAX_MARKDOWN_BYTES: u64 = 10 * 1024 * 1024;
/// Maximum local image file size loaded into GPU textures (15 MiB).
pub const MAX_IMAGE_BYTES: u64 = 15 * 1024 * 1024;

/// Parsed, render-ready Markdown document.
#[derive(Debug, Clone)]
pub struct MarkdownDocument {
    pub raw: String,
    pub blocks: Vec<BlockNode>,
    pub toc: Vec<TocEntry>,
    pub word_count: usize,
    pub line_count: usize,
}

/// Top-level or nested Markdown block node paired with its exact byte range in `MarkdownDocument::raw`.
#[derive(Debug, Clone)]
pub struct BlockNode {
    pub kind: Block,
    pub range: Range<usize>,
}

/// Entry in the document Table of Contents sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocEntry {
    pub level: u8,
    pub text: String,
    pub slug: String,
    pub block_index: usize,
}

/// Column alignment in a GFM table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableAlign {
    None,
    Left,
    Center,
    Right,
}

/// Single cell inside a GFM table paired with its byte range in `MarkdownDocument::raw`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableCell {
    pub inlines: Vec<InlineNode>,
    pub range: Range<usize>,
}

/// Top-level or nested Markdown block kind.
#[derive(Debug, Clone)]
pub enum Block {
    Heading {
        level: u8,
        text: String,
        slug: String,
        inlines: Vec<InlineNode>,
    },
    Paragraph(Vec<InlineNode>),
    CodeBlock {
        lang: String,
        code: String,
        code_raw_range: Range<usize>,
        highlighted: Vec<Vec<HighlightSpan>>,
    },
    BlockQuote(Vec<BlockNode>),
    List {
        ordered: bool,
        start: u64,
        items: Vec<ListItem>,
    },
    Table {
        alignments: Vec<TableAlign>,
        headers: Vec<TableCell>,
        rows: Vec<Vec<TableCell>>,
    },
    Image {
        alt: String,
        url: String,
        title: String,
    },
    ThematicBreak,
}

/// Single item inside an ordered, unordered, or task list.
#[derive(Debug, Clone)]
pub struct ListItem {
    pub task: Option<bool>,
    pub blocks: Vec<BlockNode>,
    pub range: Range<usize>,
}

/// Inline rich-text node paired with its exact byte range in `MarkdownDocument::raw`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineNode {
    pub kind: Inline,
    pub range: Range<usize>,
}

/// Inline rich-text element inside a paragraph, heading, or table cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inline {
    Text(String),
    Code(String),
    Strong(Vec<InlineNode>),
    Emphasis(Vec<InlineNode>),
    Strikethrough(Vec<InlineNode>),
    Link {
        url: String,
        title: String,
        children: Vec<InlineNode>,
    },
    Image {
        alt: String,
        url: String,
    },
    SoftBreak,
    HardBreak,
}

/// Search match summary for a top-level block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchMatch {
    pub block_index: usize,
    pub count: usize,
}

/// Resolved target when clicking a Markdown link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    Anchor(String),
    LocalMarkdown {
        path: PathBuf,
        anchor: Option<String>,
    },
    ExternalHttp(String),
    Unsupported(String),
}

/// Classification of an image URL (offline-first security policy).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageSource {
    Local(PathBuf),
    RemoteBlocked(String),
    Invalid(String),
}

/// Returns `true` if `path` has a standard Markdown file extension.
pub fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "md" | "markdown" | "mdown" | "mkd" | "mkdn" | "mdx"
            )
        })
}

/// Safely resolve a user-provided local path without accepting UNC/verbatim/device paths.
pub fn resolve_safe_local_path(raw: &Path) -> Result<PathBuf, String> {
    let raw_str = raw.to_string_lossy();
    if raw_str.starts_with(r"\\") || raw_str.starts_with("//") {
        return Err("Network/UNC and device paths are blocked for security.".to_owned());
    }

    let abs = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        let cwd = std::env::current_dir()
            .map_err(|e| format!("Could not determine working directory: {e}"))?;
        cwd.join(raw)
    };

    if !is_safe_local_disk_path(&abs) {
        return Err(format!(
            "Path '{}' is not a safe local disk path.",
            abs.display()
        ));
    }

    // Canonicalize when possible, normalizing Windows `\\?\C:\...` verbatim prefix back to `C:\...`
    if let Ok(canon) = fs::canonicalize(&abs) {
        let normalized = strip_windows_verbatim_disk_prefix(&canon);
        if !is_safe_local_disk_path(&normalized) {
            return Err("Resolved path points outside a safe local disk.".to_owned());
        }
        Ok(normalized)
    } else {
        Ok(abs)
    }
}

fn strip_windows_verbatim_disk_prefix(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            // Never strip `\\?\UNC\...` (network share)
            let bytes = rest.as_bytes();
            if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                return PathBuf::from(rest);
            }
        }
    }
    path.to_path_buf()
}

/// Safely load a UTF-8 Markdown file from local disk with bounded memory reads.
pub fn load_markdown_file(path: &Path) -> Result<(PathBuf, String, Option<SystemTime>), String> {
    let resolved = resolve_safe_local_path(path)?;
    let meta = fs::metadata(&resolved)
        .map_err(|e| format!("Could not open '{}': {e}", resolved.display()))?;
    if !meta.is_file() {
        return Err(format!("'{}' is not a regular file.", resolved.display()));
    }
    if meta.len() > MAX_MARKDOWN_BYTES {
        return Err(format!(
            "File is too large to preview ({:.1} MB, limit {:.0} MB).",
            meta.len() as f64 / (1024.0 * 1024.0),
            MAX_MARKDOWN_BYTES as f64 / (1024.0 * 1024.0),
        ));
    }

    let file = File::open(&resolved)
        .map_err(|e| format!("Could not read '{}': {e}", resolved.display()))?;
    let mut bytes = Vec::with_capacity((meta.len() as usize).min(64 * 1024));
    file.take(MAX_MARKDOWN_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Failed reading '{}': {e}", resolved.display()))?;

    if bytes.len() as u64 > MAX_MARKDOWN_BYTES {
        return Err("File exceeded maximum allowed size while reading.".to_owned());
    }

    let text = String::from_utf8(bytes)
        .unwrap_or_else(|err| String::from_utf8_lossy(&err.into_bytes()).into_owned());
    let cleaned = text
        .strip_prefix('\u{FEFF}')
        .unwrap_or(&text)
        .replace("\r\n", "\n");
    let modified = meta.modified().ok();
    Ok((resolved, cleaned, modified))
}

/// Classify and validate an image reference inside a Markdown file (local-only, zero network).
pub fn classify_image_source(base_file: &Path, raw_url: &str) -> ImageSource {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return ImageSource::Invalid(String::new());
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return ImageSource::RemoteBlocked(trimmed.to_owned());
    }
    if lower.starts_with("data:")
        || lower.starts_with("javascript:")
        || lower.starts_with("file:")
        || trimmed.starts_with(r"\\")
        || trimmed.starts_with("//")
    {
        return ImageSource::Invalid(trimmed.to_owned());
    }

    let cleaned = percent_decode_path(trimmed.split(['?', '#']).next().unwrap_or(trimmed));
    let cleaned_path = Path::new(&cleaned);
    let has_windows_drive_prefix = cleaned
        .as_bytes()
        .get(..2)
        .is_some_and(|b| b[0].is_ascii_alphabetic() && b[1] == b':');
    if cleaned_path.is_absolute()
        || cleaned_path.has_root()
        || cleaned.starts_with('/')
        || cleaned.starts_with('\\')
        || has_windows_drive_prefix
    {
        return ImageSource::Invalid(trimmed.to_owned());
    }

    let candidate = if let Some(parent) = base_file.parent() {
        parent.join(cleaned_path)
    } else {
        PathBuf::from(cleaned_path)
    };

    // Require resolved local images to stay inside the Markdown document's directory tree
    // (blocks `../../` traversal and symlinks escaping the document directory).
    let base_dir = base_file
        .parent()
        .and_then(|p| resolve_safe_local_path(p).ok());

    match resolve_safe_local_path(&candidate) {
        Ok(resolved)
            if resolved.is_file()
                && base_dir
                    .as_ref()
                    .is_some_and(|dir| resolved.starts_with(dir)) =>
        {
            ImageSource::Local(resolved)
        }
        _ => ImageSource::Invalid(trimmed.to_owned()),
    }
}

/// Resolve a clicked Markdown link against the currently open document path.
pub fn resolve_link_target(base_file: &Path, raw_href: &str) -> LinkTarget {
    let href = raw_href.trim();
    if href.is_empty() {
        return LinkTarget::Unsupported(String::new());
    }
    if let Some(anchor) = href.strip_prefix('#') {
        return LinkTarget::Anchor(slugify(anchor));
    }

    let lower = href.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        // Reject control characters or whitespace that could abuse OS URL handlers
        if href.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return LinkTarget::Unsupported(href.to_owned());
        }
        return LinkTarget::ExternalHttp(href.to_owned());
    }

    // Block dangerous URI schemes and network shares
    if lower.contains("://")
        || lower.starts_with("javascript:")
        || lower.starts_with("data:")
        || lower.starts_with("file:")
        || lower.starts_with("mailto:")
        || href.starts_with(r"\\")
        || href.starts_with("//")
    {
        return LinkTarget::Unsupported(href.to_owned());
    }

    let (raw_path, anchor) = match href.split_once('#') {
        Some((p, a)) => (p, Some(slugify(a))),
        None => (href, None),
    };
    let decoded = percent_decode_path(raw_path);
    let candidate = if Path::new(&decoded).is_absolute() {
        PathBuf::from(&decoded)
    } else if let Some(parent) = base_file.parent() {
        parent.join(&decoded)
    } else {
        PathBuf::from(&decoded)
    };

    if is_markdown_path(&candidate) {
        if let Ok(resolved) = resolve_safe_local_path(&candidate) {
            return LinkTarget::LocalMarkdown {
                path: resolved,
                anchor,
            };
        }
    }

    LinkTarget::Unsupported(href.to_owned())
}

fn percent_decode_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Convert heading text into a GitHub-style anchor slug.
pub fn slugify(text: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in text.trim().chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                slug.push(lower);
            }
            last_dash = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '_') && !slug.is_empty() && !last_dash {
            slug.push('-');
            last_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    slug
}

/// Flatten inline nodes into plain text (for TOC labels, image alt text, and search).
pub fn inlines_to_plain_text(inlines: &[InlineNode]) -> String {
    let mut out = String::new();
    append_inlines_text(inlines, &mut out);
    out
}

fn append_inlines_text(inlines: &[InlineNode], out: &mut String) {
    for node in inlines {
        match &node.kind {
            Inline::Text(t) | Inline::Code(t) => out.push_str(t),
            Inline::Strong(c) | Inline::Emphasis(c) | Inline::Strikethrough(c) => {
                append_inlines_text(c, out);
            }
            Inline::Link { children, .. } => append_inlines_text(children, out),
            Inline::Image { alt, .. } => out.push_str(alt),
            Inline::SoftBreak => out.push(' '),
            Inline::HardBreak => out.push('\n'),
        }
    }
}

/// Extract searchable plain text from any block.
pub fn block_to_plain_text(block: &Block) -> String {
    let mut out = String::new();
    append_block_text(block, &mut out);
    out
}

fn append_block_text(block: &Block, out: &mut String) {
    match block {
        Block::Heading { text, .. } => {
            out.push_str(text);
            out.push('\n');
        }
        Block::Paragraph(inlines) => {
            append_inlines_text(inlines, out);
            out.push('\n');
        }
        Block::CodeBlock { code, .. } => {
            out.push_str(code);
            out.push('\n');
        }
        Block::BlockQuote(children) => {
            for b in children {
                append_block_text(&b.kind, out);
            }
        }
        Block::List { items, .. } => {
            for item in items {
                for b in &item.blocks {
                    append_block_text(&b.kind, out);
                }
            }
        }
        Block::Table { headers, rows, .. } => {
            for cell in headers {
                append_inlines_text(&cell.inlines, out);
                out.push(' ');
            }
            out.push('\n');
            for row in rows {
                for cell in row {
                    append_inlines_text(&cell.inlines, out);
                    out.push(' ');
                }
                out.push('\n');
            }
        }
        Block::Image { alt, title, .. } => {
            out.push_str(alt);
            if !title.is_empty() {
                out.push(' ');
                out.push_str(title);
            }
            out.push('\n');
        }
        Block::ThematicBreak => {}
    }
}

/// Find case-insensitive matches across top-level document blocks.
pub fn search_document(doc: &MarkdownDocument, query: &str) -> (Vec<SearchMatch>, usize) {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return (Vec::new(), 0);
    }

    let mut matches = Vec::new();
    let mut total = 0usize;
    for (idx, block) in doc.blocks.iter().enumerate() {
        let hay = block_to_plain_text(&block.kind).to_ascii_lowercase();
        let count = hay.matches(&needle).count();
        if count > 0 {
            total += count;
            matches.push(SearchMatch {
                block_index: idx,
                count,
            });
        }
    }
    (matches, total)
}

/// Request sent to the background `MarkdownLoader` worker thread.
#[derive(Debug, Clone)]
pub struct MarkdownLoadRequest {
    pub tab_id: u64,
    pub generation: u64,
    pub path: PathBuf,
    pub is_auto_reload: bool,
    /// When set, the worker checks the file's `mtime` first and skips reading/parsing
    /// if the timestamp matches (non-blocking live file watching).
    pub if_modified_since: Option<SystemTime>,
}

/// Outcome returned by the background `MarkdownLoader` worker thread.
#[derive(Debug)]
pub enum MarkdownLoadOutcome {
    Unchanged,
    Loaded {
        path: PathBuf,
        doc: Arc<MarkdownDocument>,
        modified: Option<SystemTime>,
    },
    Error(String),
}

/// Completed load result correlated by `(tab_id, generation)` so stale loads are safely ignored.
#[derive(Debug)]
pub struct MarkdownLoadResult {
    pub tab_id: u64,
    pub generation: u64,
    pub is_auto_reload: bool,
    pub outcome: MarkdownLoadOutcome,
}

/// Non-blocking background file-reader and Markdown parser worker (zero UI dependency).
pub struct MarkdownLoader {
    req_tx: SyncSender<MarkdownLoadRequest>,
    res_rx: Receiver<MarkdownLoadResult>,
}

impl MarkdownLoader {
    /// Spawn a dedicated background worker thread that reads, checks mtime, and parses Markdown
    /// files off the UI thread, invoking `on_ready` whenever a result is queued.
    pub fn start(on_ready: impl Fn() + Send + 'static) -> Option<Self> {
        let (req_tx, req_rx) = mpsc::sync_channel::<MarkdownLoadRequest>(32);
        let (res_tx, res_rx) = mpsc::channel::<MarkdownLoadResult>();
        std::thread::Builder::new()
            .name("dax-md-loader".to_owned())
            .spawn(move || {
                while let Ok(req) = req_rx.recv() {
                    let outcome = process_load_request(&req);
                    if res_tx
                        .send(MarkdownLoadResult {
                            tab_id: req.tab_id,
                            generation: req.generation,
                            is_auto_reload: req.is_auto_reload,
                            outcome,
                        })
                        .is_err()
                    {
                        break;
                    }
                    on_ready();
                }
            })
            .ok()?;
        Some(Self { req_tx, res_rx })
    }

    /// Queue a non-blocking Markdown load or mtime-check request.
    pub fn enqueue(&self, req: MarkdownLoadRequest) -> bool {
        self.req_tx.try_send(req).is_ok()
    }

    /// Non-blocking drain of all completed load results.
    pub fn drain_results(&self) -> Vec<MarkdownLoadResult> {
        let mut results = Vec::new();
        while let Ok(res) = self.res_rx.try_recv() {
            results.push(res);
        }
        results
    }
}

fn process_load_request(req: &MarkdownLoadRequest) -> MarkdownLoadOutcome {
    if let Some(prev_mtime) = req.if_modified_since {
        let Ok(resolved) = resolve_safe_local_path(&req.path) else {
            return MarkdownLoadOutcome::Unchanged;
        };
        let Ok(meta) = fs::metadata(&resolved) else {
            return MarkdownLoadOutcome::Unchanged;
        };
        let Ok(cur_mtime) = meta.modified() else {
            return MarkdownLoadOutcome::Unchanged;
        };
        if cur_mtime == prev_mtime {
            return MarkdownLoadOutcome::Unchanged;
        }
    }

    match load_markdown_file(&req.path) {
        Ok((resolved, content, modified)) => MarkdownLoadOutcome::Loaded {
            path: resolved,
            doc: Arc::new(parse_markdown(&content)),
            modified,
        },
        Err(err) => MarkdownLoadOutcome::Error(err),
    }
}

enum Container {
    Document(Vec<BlockNode>),
    Heading {
        level: u8,
        inlines: Vec<InlineNode>,
        start: usize,
    },
    Paragraph {
        inlines: Vec<InlineNode>,
        start: usize,
    },
    BlockQuote {
        blocks: Vec<BlockNode>,
        start: usize,
    },
    List {
        ordered: bool,
        start_num: u64,
        items: Vec<ListItem>,
        start: usize,
    },
    ListItem {
        task: Option<bool>,
        blocks: Vec<BlockNode>,
        pending_inlines: Vec<InlineNode>,
        start: usize,
    },
    CodeBlock {
        lang: String,
        code: String,
        code_raw_range: Option<Range<usize>>,
        start: usize,
    },
    Table {
        alignments: Vec<TableAlign>,
        headers: Vec<TableCell>,
        rows: Vec<Vec<TableCell>>,
        in_head: bool,
        start: usize,
    },
    TableRow {
        cells: Vec<TableCell>,
    },
    TableCell {
        inlines: Vec<InlineNode>,
        start: usize,
    },
    Strong {
        children: Vec<InlineNode>,
        start: usize,
    },
    Emphasis {
        children: Vec<InlineNode>,
        start: usize,
    },
    Strikethrough {
        children: Vec<InlineNode>,
        start: usize,
    },
    Link {
        url: String,
        title: String,
        children: Vec<InlineNode>,
        start: usize,
    },
    Image {
        url: String,
        title: String,
        alt_inlines: Vec<InlineNode>,
        start: usize,
    },
}

fn span_range(start: usize, end_range: Range<usize>, raw_len: usize) -> Range<usize> {
    let s = start.min(raw_len);
    let e = end_range.end.max(s).min(raw_len);
    s..e
}

fn inlines_span(inlines: &[InlineNode], fallback_start: usize, raw_len: usize) -> Range<usize> {
    match (inlines.first(), inlines.last()) {
        (Some(first), Some(last)) => {
            let s = first.range.start.min(raw_len);
            let e = last.range.end.max(s).min(raw_len);
            s..e
        }
        _ => {
            let s = fallback_start.min(raw_len);
            s..s
        }
    }
}

/// Parse GitHub-Flavored Markdown into a render-ready `MarkdownDocument` with exact source offsets.
pub fn parse_markdown(raw: &str) -> MarkdownDocument {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_HEADING_ATTRIBUTES);

    let raw_len = raw.len();
    let parser = Parser::new_ext(raw, options).into_offset_iter();
    let mut stack: Vec<Container> = vec![Container::Document(Vec::new())];
    let mut slug_counts: HashMap<String, usize> = HashMap::new();

    for (event, range) in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => stack.push(Container::Paragraph {
                    inlines: Vec::new(),
                    start: range.start,
                }),
                Tag::Heading { level, .. } => stack.push(Container::Heading {
                    level: heading_level_u8(level),
                    inlines: Vec::new(),
                    start: range.start,
                }),
                Tag::BlockQuote(_) => stack.push(Container::BlockQuote {
                    blocks: Vec::new(),
                    start: range.start,
                }),
                Tag::CodeBlock(kind) => {
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => info.to_string(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    stack.push(Container::CodeBlock {
                        lang,
                        code: String::new(),
                        code_raw_range: None,
                        start: range.start,
                    });
                }
                Tag::List(start_num) => stack.push(Container::List {
                    ordered: start_num.is_some(),
                    start_num: start_num.unwrap_or(1),
                    items: Vec::new(),
                    start: range.start,
                }),
                Tag::Item => stack.push(Container::ListItem {
                    task: None,
                    blocks: Vec::new(),
                    pending_inlines: Vec::new(),
                    start: range.start,
                }),
                Tag::Table(aligns) => stack.push(Container::Table {
                    alignments: aligns.into_iter().map(convert_align).collect(),
                    headers: Vec::new(),
                    rows: Vec::new(),
                    in_head: false,
                    start: range.start,
                }),
                Tag::TableHead => {
                    if let Some(Container::Table { in_head, .. }) = stack.last_mut() {
                        *in_head = true;
                    }
                    stack.push(Container::TableRow { cells: Vec::new() });
                }
                Tag::TableRow => stack.push(Container::TableRow { cells: Vec::new() }),
                Tag::TableCell => stack.push(Container::TableCell {
                    inlines: Vec::new(),
                    start: range.start,
                }),
                Tag::Strong => stack.push(Container::Strong {
                    children: Vec::new(),
                    start: range.start,
                }),
                Tag::Emphasis => stack.push(Container::Emphasis {
                    children: Vec::new(),
                    start: range.start,
                }),
                Tag::Strikethrough => stack.push(Container::Strikethrough {
                    children: Vec::new(),
                    start: range.start,
                }),
                Tag::Link {
                    dest_url, title, ..
                } => stack.push(Container::Link {
                    url: dest_url.to_string(),
                    title: title.to_string(),
                    children: Vec::new(),
                    start: range.start,
                }),
                Tag::Image {
                    dest_url, title, ..
                } => stack.push(Container::Image {
                    url: dest_url.to_string(),
                    title: title.to_string(),
                    alt_inlines: Vec::new(),
                    start: range.start,
                }),
                _ => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Paragraph => {
                    if let Some(Container::Paragraph { inlines, start }) = stack.pop() {
                        let node_range = span_range(start, range, raw_len);
                        // Promote standalone image paragraphs to dedicated Image blocks
                        let kind = if inlines.len() == 1 {
                            if let Inline::Image { alt, url } = &inlines[0].kind {
                                Block::Image {
                                    alt: alt.clone(),
                                    url: url.clone(),
                                    title: String::new(),
                                }
                            } else {
                                Block::Paragraph(inlines)
                            }
                        } else {
                            Block::Paragraph(inlines)
                        };
                        push_block(
                            &mut stack,
                            BlockNode {
                                kind,
                                range: node_range,
                            },
                            raw_len,
                        );
                    }
                }
                TagEnd::Heading(_) => {
                    if let Some(Container::Heading {
                        level,
                        inlines,
                        start,
                    }) = stack.pop()
                    {
                        let text = inlines_to_plain_text(&inlines);
                        let base_slug = slugify(&text);
                        let count = slug_counts.entry(base_slug.clone()).or_insert(0);
                        let slug = if *count == 0 {
                            base_slug
                        } else {
                            format!("{base_slug}-{}", *count)
                        };
                        *count += 1;
                        push_block(
                            &mut stack,
                            BlockNode {
                                kind: Block::Heading {
                                    level,
                                    text,
                                    slug,
                                    inlines,
                                },
                                range: span_range(start, range, raw_len),
                            },
                            raw_len,
                        );
                    }
                }
                TagEnd::BlockQuote(_) => {
                    if let Some(Container::BlockQuote { blocks, start }) = stack.pop() {
                        push_block(
                            &mut stack,
                            BlockNode {
                                kind: Block::BlockQuote(blocks),
                                range: span_range(start, range, raw_len),
                            },
                            raw_len,
                        );
                    }
                }
                TagEnd::CodeBlock => {
                    if let Some(Container::CodeBlock {
                        lang,
                        mut code,
                        code_raw_range,
                        start,
                    }) = stack.pop()
                    {
                        let mut inner_range = code_raw_range
                            .unwrap_or_else(|| span_range(start, range.clone(), raw_len));
                        if code.ends_with('\n') {
                            code.pop();
                            if inner_range.end > inner_range.start
                                && raw.as_bytes().get(inner_range.end - 1) == Some(&b'\n')
                            {
                                inner_range.end -= 1;
                            }
                        }
                        let highlighted = highlight_code(&code, &lang);
                        push_block(
                            &mut stack,
                            BlockNode {
                                kind: Block::CodeBlock {
                                    lang,
                                    code,
                                    code_raw_range: inner_range,
                                    highlighted,
                                },
                                range: span_range(start, range, raw_len),
                            },
                            raw_len,
                        );
                    }
                }
                TagEnd::List(_) => {
                    if let Some(Container::List {
                        ordered,
                        start_num,
                        items,
                        start,
                    }) = stack.pop()
                    {
                        push_block(
                            &mut stack,
                            BlockNode {
                                kind: Block::List {
                                    ordered,
                                    start: start_num,
                                    items,
                                },
                                range: span_range(start, range, raw_len),
                            },
                            raw_len,
                        );
                    }
                }
                TagEnd::Item => {
                    if let Some(Container::ListItem {
                        task,
                        mut blocks,
                        pending_inlines,
                        start,
                    }) = stack.pop()
                    {
                        if !pending_inlines.is_empty() {
                            let para_range = inlines_span(&pending_inlines, start, raw_len);
                            blocks.push(BlockNode {
                                kind: Block::Paragraph(pending_inlines),
                                range: para_range,
                            });
                        }
                        let item_range = span_range(start, range, raw_len);
                        if let Some(Container::List { items, .. }) = stack.last_mut() {
                            items.push(ListItem {
                                task,
                                blocks,
                                range: item_range,
                            });
                        }
                    }
                }
                TagEnd::TableHead => {
                    if let Some(Container::TableRow { cells }) = stack.pop() {
                        if let Some(Container::Table {
                            headers, in_head, ..
                        }) = stack.last_mut()
                        {
                            *headers = cells;
                            *in_head = false;
                        }
                    }
                }
                TagEnd::TableRow => {
                    if let Some(Container::TableRow { cells }) = stack.pop() {
                        if let Some(Container::Table {
                            headers,
                            rows,
                            in_head,
                            ..
                        }) = stack.last_mut()
                        {
                            if *in_head {
                                *headers = cells;
                            } else {
                                rows.push(cells);
                            }
                        }
                    }
                }
                TagEnd::TableCell => {
                    if let Some(Container::TableCell { inlines, start }) = stack.pop() {
                        let cell_range = span_range(start, range, raw_len);
                        if let Some(Container::TableRow { cells }) = stack.last_mut() {
                            cells.push(TableCell {
                                inlines,
                                range: cell_range,
                            });
                        }
                    }
                }
                TagEnd::Table => {
                    if let Some(Container::Table {
                        alignments,
                        headers,
                        rows,
                        start,
                        ..
                    }) = stack.pop()
                    {
                        push_block(
                            &mut stack,
                            BlockNode {
                                kind: Block::Table {
                                    alignments,
                                    headers,
                                    rows,
                                },
                                range: span_range(start, range, raw_len),
                            },
                            raw_len,
                        );
                    }
                }
                TagEnd::Strong => {
                    if let Some(Container::Strong { children, start }) = stack.pop() {
                        push_inline(
                            &mut stack,
                            InlineNode {
                                kind: Inline::Strong(children),
                                range: span_range(start, range, raw_len),
                            },
                        );
                    }
                }
                TagEnd::Emphasis => {
                    if let Some(Container::Emphasis { children, start }) = stack.pop() {
                        push_inline(
                            &mut stack,
                            InlineNode {
                                kind: Inline::Emphasis(children),
                                range: span_range(start, range, raw_len),
                            },
                        );
                    }
                }
                TagEnd::Strikethrough => {
                    if let Some(Container::Strikethrough { children, start }) = stack.pop() {
                        push_inline(
                            &mut stack,
                            InlineNode {
                                kind: Inline::Strikethrough(children),
                                range: span_range(start, range, raw_len),
                            },
                        );
                    }
                }
                TagEnd::Link => {
                    if let Some(Container::Link {
                        url,
                        title,
                        children,
                        start,
                    }) = stack.pop()
                    {
                        push_inline(
                            &mut stack,
                            InlineNode {
                                kind: Inline::Link {
                                    url,
                                    title,
                                    children,
                                },
                                range: span_range(start, range, raw_len),
                            },
                        );
                    }
                }
                TagEnd::Image => {
                    if let Some(Container::Image {
                        url,
                        title: _title,
                        alt_inlines,
                        start,
                    }) = stack.pop()
                    {
                        let alt = inlines_to_plain_text(&alt_inlines);
                        push_inline(
                            &mut stack,
                            InlineNode {
                                kind: Inline::Image { alt, url },
                                range: span_range(start, range, raw_len),
                            },
                        );
                    }
                }
                _ => {}
            },
            Event::Text(text) => {
                if let Some(Container::CodeBlock {
                    code,
                    code_raw_range,
                    ..
                }) = stack.last_mut()
                {
                    code.push_str(&text);
                    match code_raw_range {
                        Some(existing) => {
                            existing.start = existing.start.min(range.start);
                            existing.end = existing.end.max(range.end);
                        }
                        None => {
                            *code_raw_range =
                                Some(range.start.min(raw_len)..range.end.min(raw_len));
                        }
                    }
                } else {
                    push_inline(
                        &mut stack,
                        InlineNode {
                            kind: Inline::Text(text.to_string()),
                            range: span_range(range.start, range, raw_len),
                        },
                    );
                }
            }
            Event::Code(code) => {
                push_inline(
                    &mut stack,
                    InlineNode {
                        kind: Inline::Code(code.to_string()),
                        range: span_range(range.start, range, raw_len),
                    },
                );
            }
            Event::SoftBreak => {
                if let Some(Container::CodeBlock {
                    code,
                    code_raw_range,
                    ..
                }) = stack.last_mut()
                {
                    code.push('\n');
                    if let Some(existing) = code_raw_range {
                        existing.end = existing.end.max(range.end.min(raw_len));
                    }
                } else {
                    push_inline(
                        &mut stack,
                        InlineNode {
                            kind: Inline::SoftBreak,
                            range: span_range(range.start, range, raw_len),
                        },
                    );
                }
            }
            Event::HardBreak => {
                push_inline(
                    &mut stack,
                    InlineNode {
                        kind: Inline::HardBreak,
                        range: span_range(range.start, range, raw_len),
                    },
                );
            }
            Event::Rule => {
                push_block(
                    &mut stack,
                    BlockNode {
                        kind: Block::ThematicBreak,
                        range: span_range(range.start, range, raw_len),
                    },
                    raw_len,
                );
            }
            Event::TaskListMarker(checked) => {
                for frame in stack.iter_mut().rev() {
                    if let Container::ListItem { task, .. } = frame {
                        if task.is_none() {
                            *task = Some(checked);
                        }
                        break;
                    }
                }
            }
            Event::Html(_) | Event::InlineHtml(_) | Event::FootnoteReference(_) => {}
            _ => {}
        }
    }

    let blocks = match stack.into_iter().next() {
        Some(Container::Document(b)) => b,
        _ => Vec::new(),
    };

    let mut toc = Vec::new();
    for (idx, block) in blocks.iter().enumerate() {
        if let Block::Heading {
            level, text, slug, ..
        } = &block.kind
        {
            toc.push(TocEntry {
                level: *level,
                text: text.clone(),
                slug: slug.clone(),
                block_index: idx,
            });
        }
    }

    let word_count = raw.split_whitespace().count();
    let line_count = if raw.is_empty() {
        0
    } else {
        raw.lines().count()
    };

    MarkdownDocument {
        raw: raw.to_owned(),
        blocks,
        toc,
        word_count,
        line_count,
    }
}

fn push_block(stack: &mut [Container], block: BlockNode, raw_len: usize) {
    for frame in stack.iter_mut().rev() {
        match frame {
            Container::Document(blocks) | Container::BlockQuote { blocks, .. } => {
                blocks.push(block);
                return;
            }
            Container::ListItem {
                blocks,
                pending_inlines,
                start,
                ..
            } => {
                if !pending_inlines.is_empty() {
                    let flushed = std::mem::take(pending_inlines);
                    let para_range = inlines_span(&flushed, *start, raw_len);
                    blocks.push(BlockNode {
                        kind: Block::Paragraph(flushed),
                        range: para_range,
                    });
                }
                blocks.push(block);
                return;
            }
            _ => {}
        }
    }
}

fn push_inline(stack: &mut [Container], inline: InlineNode) {
    for frame in stack.iter_mut().rev() {
        match frame {
            Container::Paragraph { inlines: v, .. }
            | Container::Heading { inlines: v, .. }
            | Container::TableCell { inlines: v, .. }
            | Container::Strong { children: v, .. }
            | Container::Emphasis { children: v, .. }
            | Container::Strikethrough { children: v, .. }
            | Container::Link { children: v, .. }
            | Container::Image { alt_inlines: v, .. }
            | Container::ListItem {
                pending_inlines: v, ..
            } => {
                v.push(inline);
                return;
            }
            _ => {}
        }
    }
}

fn heading_level_u8(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn convert_align(a: Alignment) -> TableAlign {
    match a {
        Alignment::None => TableAlign::None,
        Alignment::Left => TableAlign::Left,
        Alignment::Center => TableAlign::Center,
        Alignment::Right => TableAlign::Right,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_toc_lists_tasklists_tables_and_code() {
        let src = "\
# Hello daX

A paragraph with **bold**, *italic*, ~~strike~~, `code`, and [link](https://example.com).

## Tasks

- [x] Done item
- [ ] Pending item

## Table

| Name | Value |
| :--- | ---: |
| Alpha | 10 |

```rust
fn demo() {}
```
";
        let doc = parse_markdown(src);
        assert_eq!(doc.toc.len(), 3);
        assert_eq!(doc.toc[0].level, 1);
        assert_eq!(doc.toc[0].slug, "hello-dax");
        assert_eq!(doc.toc[1].slug, "tasks");
        assert_eq!(doc.toc[2].slug, "table");

        assert!(doc.blocks.iter().any(|b| matches!(
            &b.kind,
            Block::List { items, .. }
                if items.len() == 2 && items[0].task == Some(true) && items[1].task == Some(false)
        )));
        assert!(doc.blocks.iter().any(|b| matches!(
            &b.kind,
            Block::Table { headers, rows, alignments }
                if headers.len() == 2
                    && rows.len() == 1
                    && alignments == &[TableAlign::Left, TableAlign::Right]
        )));
        assert!(doc.blocks.iter().any(|b| matches!(
            &b.kind,
            Block::CodeBlock { lang, highlighted, .. } if lang == "rust" && !highlighted.is_empty()
        )));
    }

    #[test]
    fn duplicate_heading_slugs_are_disambiguated() {
        let doc = parse_markdown("# Setup\n\n## Setup\n\n### Setup");
        let slugs: Vec<&str> = doc.toc.iter().map(|t| t.slug.as_str()).collect();
        assert_eq!(slugs, vec!["setup", "setup-1", "setup-2"]);
    }

    #[test]
    fn search_document_counts_case_insensitive_matches() {
        let doc = parse_markdown("# daX Viewer\n\nOpening DAX markdown files in daX is fast.");
        let (hits, total) = search_document(&doc, "dax");
        assert_eq!(hits.len(), 2);
        assert_eq!(total, 3);
    }

    #[test]
    fn link_and_image_security_blocks_remote_images_and_dangerous_schemes() {
        let base = std::env::temp_dir().join("readme.md");
        assert_eq!(
            resolve_link_target(&base, "#install-guide"),
            LinkTarget::Anchor("install-guide".to_owned())
        );
        assert_eq!(
            resolve_link_target(&base, "https://github.com/OscarGE11/dax"),
            LinkTarget::ExternalHttp("https://github.com/OscarGE11/dax".to_owned())
        );
        assert!(matches!(
            resolve_link_target(&base, "javascript:alert(1)"),
            LinkTarget::Unsupported(_)
        ));
        assert!(matches!(
            resolve_link_target(&base, r"\\attacker\share\evil.md"),
            LinkTarget::Unsupported(_)
        ));
        assert!(matches!(
            classify_image_source(&base, "https://example.com/pic.png"),
            ImageSource::RemoteBlocked(_)
        ));
        assert!(matches!(
            classify_image_source(&base, r"\\attacker\share\pic.png"),
            ImageSource::Invalid(_)
        ));
    }

    #[test]
    fn classify_image_source_rejects_absolute_paths_and_allows_relative_paths() {
        let dir = std::env::temp_dir().join(format!("dax_md_img_test_{}", std::process::id()));
        let assets_dir = dir.join("assets");
        fs::create_dir_all(&assets_dir).unwrap();

        let base = dir.join("README.md");
        let rel_img = assets_dir.join("diagram.png");
        fs::write(&base, "# Doc\n").unwrap();
        fs::write(&rel_img, b"png-stub").unwrap();

        // Legitimate relative local image paths continue to work
        match classify_image_source(&base, "assets/diagram.png") {
            ImageSource::Local(resolved) => {
                assert_eq!(resolved, resolve_safe_local_path(&rel_img).unwrap());
            }
            other => panic!("expected ImageSource::Local, got {other:?}"),
        }

        // Absolute Unix and Windows paths are rejected
        assert_eq!(
            classify_image_source(&base, "/etc/passwd"),
            ImageSource::Invalid("/etc/passwd".to_owned())
        );
        assert_eq!(
            classify_image_source(&base, r"C:\Windows\System32\drivers\etc\hosts"),
            ImageSource::Invalid(r"C:\Windows\System32\drivers\etc\hosts".to_owned())
        );
        assert_eq!(
            classify_image_source(&base, r"C:\Windows\win.ini"),
            ImageSource::Invalid(r"C:\Windows\win.ini".to_owned())
        );
        assert_eq!(
            classify_image_source(&base, "/Windows/win.ini"),
            ImageSource::Invalid("/Windows/win.ini".to_owned())
        );

        // Even an absolute path pointing to an existing sibling image is rejected
        let abs_img = resolve_safe_local_path(&rel_img)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(
            classify_image_source(&base, &abs_img),
            ImageSource::Invalid(abs_img)
        );

        // Parent-directory traversal escaping the document directory must be rejected
        let parent_img = dir.join("outside.png");
        fs::write(&parent_img, b"png-stub").unwrap();
        let nested_doc = assets_dir.join("nested.md");
        fs::write(&nested_doc, "# Nested\n").unwrap();
        assert_eq!(
            classify_image_source(&nested_doc, "../outside.png"),
            ImageSource::Invalid("../outside.png".to_owned())
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_markdown_file_reads_valid_file_and_rejects_unc() {
        assert!(load_markdown_file(Path::new(r"\\attacker\share\README.md")).is_err());

        let tmp = std::env::temp_dir().join(format!("dax_md_test_{}.md", std::process::id()));
        fs::write(&tmp, "\u{FEFF}# Title\r\nBody\r\n").unwrap();
        let (resolved, content, mtime) = load_markdown_file(&tmp).unwrap();
        assert!(resolved.is_file());
        assert_eq!(content, "# Title\nBody\n");
        assert!(mtime.is_some());
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn parser_tracks_exact_source_ranges_for_blocks_and_inlines() {
        let src = "\
# Título 🚀

Texto con **negrita**, *cursiva*, `código` y [daX](https://dax.dev).

- [x] Primer ítem
- [ ] Segundo ítem

> Cita importante

```rust
let x = 42;
println!(\"{x}\");
```
";
        let doc = parse_markdown(src);
        assert_eq!(&doc.raw[doc.blocks[0].range.clone()], "# Título 🚀\n");
        assert!(doc.raw[doc.blocks[1].range.clone()].starts_with("Texto con **negrita**"));
        assert!(doc.raw[doc.blocks[1].range.clone()].contains("[daX](https://dax.dev)."));

        let list = &doc.blocks[2];
        assert!(doc.raw[list.range.clone()].starts_with("- [x] Primer ítem"));
        if let Block::List { items, .. } = &list.kind {
            assert_eq!(
                doc.raw[items[0].range.clone()].trim_end_matches('\n'),
                "- [x] Primer ítem"
            );
            assert_eq!(
                doc.raw[items[1].range.clone()].trim_end_matches('\n'),
                "- [ ] Segundo ítem"
            );
        } else {
            panic!("expected list block");
        }

        let quote = &doc.blocks[3];
        assert!(doc.raw[quote.range.clone()].starts_with("> Cita importante"));

        let code = &doc.blocks[4];
        assert!(doc.raw[code.range.clone()].starts_with("```rust\n"));
        if let Block::CodeBlock {
            code_raw_range,
            code: body,
            ..
        } = &code.kind
        {
            assert_eq!(&doc.raw[code_raw_range.clone()], body.as_str());
        } else {
            panic!("expected code block");
        }
    }

    #[test]
    fn background_markdown_loader_parses_off_thread_and_skips_unchanged_mtime() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let tmp =
            std::env::temp_dir().join(format!("dax_md_loader_test_{}.md", std::process::id()));
        fs::write(&tmp, "# Async\n\nLoaded in **background**.\n").unwrap();

        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_clone = Arc::clone(&wakes);
        let loader = MarkdownLoader::start(move || {
            wakes_clone.fetch_add(1, Ordering::SeqCst);
        })
        .expect("loader thread should spawn");

        assert!(loader.enqueue(MarkdownLoadRequest {
            tab_id: 7,
            generation: 1,
            path: tmp.clone(),
            is_auto_reload: false,
            if_modified_since: None,
        }));

        let mut loaded_mtime = None;
        for _ in 0..80 {
            let results = loader.drain_results();
            if let Some(res) = results.into_iter().next() {
                assert_eq!(res.tab_id, 7);
                assert_eq!(res.generation, 1);
                match res.outcome {
                    MarkdownLoadOutcome::Loaded { doc, modified, .. } => {
                        assert_eq!(doc.toc.len(), 1);
                        assert_eq!(doc.toc[0].text, "Async");
                        loaded_mtime = modified;
                        break;
                    }
                    other => panic!("expected Loaded, got {other:?}"),
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(loaded_mtime.is_some(), "expected background load result");
        assert!(wakes.load(Ordering::SeqCst) >= 1);

        // Request with matching mtime should short-circuit as Unchanged.
        assert!(loader.enqueue(MarkdownLoadRequest {
            tab_id: 7,
            generation: 2,
            path: tmp.clone(),
            is_auto_reload: true,
            if_modified_since: loaded_mtime,
        }));
        let mut saw_unchanged = false;
        for _ in 0..80 {
            for res in loader.drain_results() {
                if res.generation == 2 {
                    assert!(matches!(res.outcome, MarkdownLoadOutcome::Unchanged));
                    saw_unchanged = true;
                }
            }
            if saw_unchanged {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(saw_unchanged, "expected Unchanged outcome for same mtime");

        let _ = fs::remove_file(&tmp);
    }
}
