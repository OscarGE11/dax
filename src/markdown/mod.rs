//! Safe, offline-first GitHub-Flavored Markdown parser, document AST, TOC, search,
//! and local path/link security validators for daX's native Markdown Viewer.

pub mod highlight;

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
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
    pub blocks: Vec<Block>,
    pub toc: Vec<TocEntry>,
    pub word_count: usize,
    pub line_count: usize,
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

/// Top-level or nested Markdown block node.
#[derive(Debug, Clone)]
pub enum Block {
    Heading {
        level: u8,
        text: String,
        slug: String,
        inlines: Vec<Inline>,
    },
    Paragraph(Vec<Inline>),
    CodeBlock {
        lang: String,
        code: String,
        highlighted: Vec<Vec<HighlightSpan>>,
    },
    BlockQuote(Vec<Block>),
    List {
        ordered: bool,
        start: u64,
        items: Vec<ListItem>,
    },
    Table {
        alignments: Vec<TableAlign>,
        headers: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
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
    pub blocks: Vec<Block>,
}

/// Inline rich-text element inside a paragraph, heading, or table cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inline {
    Text(String),
    Code(String),
    Strong(Vec<Inline>),
    Emphasis(Vec<Inline>),
    Strikethrough(Vec<Inline>),
    Link {
        url: String,
        title: String,
        children: Vec<Inline>,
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
pub fn inlines_to_plain_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    append_inlines_text(inlines, &mut out);
    out
}

fn append_inlines_text(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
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
                append_block_text(b, out);
            }
        }
        Block::List { items, .. } => {
            for item in items {
                for b in &item.blocks {
                    append_block_text(b, out);
                }
            }
        }
        Block::Table { headers, rows, .. } => {
            for cell in headers {
                append_inlines_text(cell, out);
                out.push(' ');
            }
            out.push('\n');
            for row in rows {
                for cell in row {
                    append_inlines_text(cell, out);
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
        let hay = block_to_plain_text(block).to_ascii_lowercase();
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

enum Container {
    Document(Vec<Block>),
    Heading {
        level: u8,
        inlines: Vec<Inline>,
    },
    Paragraph(Vec<Inline>),
    BlockQuote(Vec<Block>),
    List {
        ordered: bool,
        start: u64,
        items: Vec<ListItem>,
    },
    ListItem {
        task: Option<bool>,
        blocks: Vec<Block>,
        pending_inlines: Vec<Inline>,
    },
    CodeBlock {
        lang: String,
        code: String,
    },
    Table {
        alignments: Vec<TableAlign>,
        headers: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
        in_head: bool,
    },
    TableRow {
        cells: Vec<Vec<Inline>>,
    },
    TableCell {
        inlines: Vec<Inline>,
    },
    Strong(Vec<Inline>),
    Emphasis(Vec<Inline>),
    Strikethrough(Vec<Inline>),
    Link {
        url: String,
        title: String,
        children: Vec<Inline>,
    },
    Image {
        url: String,
        title: String,
        alt_inlines: Vec<Inline>,
    },
}

/// Parse GitHub-Flavored Markdown into a render-ready `MarkdownDocument`.
pub fn parse_markdown(raw: &str) -> MarkdownDocument {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_HEADING_ATTRIBUTES);

    let parser = Parser::new_ext(raw, options);
    let mut stack: Vec<Container> = vec![Container::Document(Vec::new())];
    let mut slug_counts: HashMap<String, usize> = HashMap::new();

    for event in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => stack.push(Container::Paragraph(Vec::new())),
                Tag::Heading { level, .. } => stack.push(Container::Heading {
                    level: heading_level_u8(level),
                    inlines: Vec::new(),
                }),
                Tag::BlockQuote(_) => stack.push(Container::BlockQuote(Vec::new())),
                Tag::CodeBlock(kind) => {
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => info.to_string(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    stack.push(Container::CodeBlock {
                        lang,
                        code: String::new(),
                    });
                }
                Tag::List(start) => stack.push(Container::List {
                    ordered: start.is_some(),
                    start: start.unwrap_or(1),
                    items: Vec::new(),
                }),
                Tag::Item => stack.push(Container::ListItem {
                    task: None,
                    blocks: Vec::new(),
                    pending_inlines: Vec::new(),
                }),
                Tag::Table(aligns) => stack.push(Container::Table {
                    alignments: aligns.into_iter().map(convert_align).collect(),
                    headers: Vec::new(),
                    rows: Vec::new(),
                    in_head: false,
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
                }),
                Tag::Strong => stack.push(Container::Strong(Vec::new())),
                Tag::Emphasis => stack.push(Container::Emphasis(Vec::new())),
                Tag::Strikethrough => stack.push(Container::Strikethrough(Vec::new())),
                Tag::Link {
                    dest_url, title, ..
                } => stack.push(Container::Link {
                    url: dest_url.to_string(),
                    title: title.to_string(),
                    children: Vec::new(),
                }),
                Tag::Image {
                    dest_url, title, ..
                } => stack.push(Container::Image {
                    url: dest_url.to_string(),
                    title: title.to_string(),
                    alt_inlines: Vec::new(),
                }),
                _ => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Paragraph => {
                    if let Some(Container::Paragraph(inlines)) = stack.pop() {
                        // Promote standalone image paragraphs to dedicated Image blocks
                        let block = if inlines.len() == 1 {
                            if let Inline::Image { alt, url } = &inlines[0] {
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
                        push_block(&mut stack, block);
                    }
                }
                TagEnd::Heading(_) => {
                    if let Some(Container::Heading { level, inlines }) = stack.pop() {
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
                            Block::Heading {
                                level,
                                text,
                                slug,
                                inlines,
                            },
                        );
                    }
                }
                TagEnd::BlockQuote(_) => {
                    if let Some(Container::BlockQuote(blocks)) = stack.pop() {
                        push_block(&mut stack, Block::BlockQuote(blocks));
                    }
                }
                TagEnd::CodeBlock => {
                    if let Some(Container::CodeBlock { lang, mut code }) = stack.pop() {
                        if code.ends_with('\n') {
                            code.pop();
                        }
                        let highlighted = highlight_code(&code, &lang);
                        push_block(
                            &mut stack,
                            Block::CodeBlock {
                                lang,
                                code,
                                highlighted,
                            },
                        );
                    }
                }
                TagEnd::List(_) => {
                    if let Some(Container::List {
                        ordered,
                        start,
                        items,
                    }) = stack.pop()
                    {
                        push_block(
                            &mut stack,
                            Block::List {
                                ordered,
                                start,
                                items,
                            },
                        );
                    }
                }
                TagEnd::Item => {
                    if let Some(Container::ListItem {
                        task,
                        mut blocks,
                        pending_inlines,
                    }) = stack.pop()
                    {
                        if !pending_inlines.is_empty() {
                            blocks.push(Block::Paragraph(pending_inlines));
                        }
                        if let Some(Container::List { items, .. }) = stack.last_mut() {
                            items.push(ListItem { task, blocks });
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
                    if let Some(Container::TableCell { inlines }) = stack.pop() {
                        if let Some(Container::TableRow { cells }) = stack.last_mut() {
                            cells.push(inlines);
                        }
                    }
                }
                TagEnd::Table => {
                    if let Some(Container::Table {
                        alignments,
                        headers,
                        rows,
                        ..
                    }) = stack.pop()
                    {
                        push_block(
                            &mut stack,
                            Block::Table {
                                alignments,
                                headers,
                                rows,
                            },
                        );
                    }
                }
                TagEnd::Strong => {
                    if let Some(Container::Strong(children)) = stack.pop() {
                        push_inline(&mut stack, Inline::Strong(children));
                    }
                }
                TagEnd::Emphasis => {
                    if let Some(Container::Emphasis(children)) = stack.pop() {
                        push_inline(&mut stack, Inline::Emphasis(children));
                    }
                }
                TagEnd::Strikethrough => {
                    if let Some(Container::Strikethrough(children)) = stack.pop() {
                        push_inline(&mut stack, Inline::Strikethrough(children));
                    }
                }
                TagEnd::Link => {
                    if let Some(Container::Link {
                        url,
                        title,
                        children,
                    }) = stack.pop()
                    {
                        push_inline(
                            &mut stack,
                            Inline::Link {
                                url,
                                title,
                                children,
                            },
                        );
                    }
                }
                TagEnd::Image => {
                    if let Some(Container::Image {
                        url,
                        title: _title,
                        alt_inlines,
                    }) = stack.pop()
                    {
                        let alt = inlines_to_plain_text(&alt_inlines);
                        push_inline(&mut stack, Inline::Image { alt, url });
                    }
                }
                _ => {}
            },
            Event::Text(text) => {
                if let Some(Container::CodeBlock { code, .. }) = stack.last_mut() {
                    code.push_str(&text);
                } else {
                    push_inline(&mut stack, Inline::Text(text.to_string()));
                }
            }
            Event::Code(code) => {
                push_inline(&mut stack, Inline::Code(code.to_string()));
            }
            Event::SoftBreak => {
                if let Some(Container::CodeBlock { code, .. }) = stack.last_mut() {
                    code.push('\n');
                } else {
                    push_inline(&mut stack, Inline::SoftBreak);
                }
            }
            Event::HardBreak => {
                push_inline(&mut stack, Inline::HardBreak);
            }
            Event::Rule => {
                push_block(&mut stack, Block::ThematicBreak);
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
        } = block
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

fn push_block(stack: &mut [Container], block: Block) {
    for frame in stack.iter_mut().rev() {
        match frame {
            Container::Document(blocks) | Container::BlockQuote(blocks) => {
                blocks.push(block);
                return;
            }
            Container::ListItem {
                blocks,
                pending_inlines,
                ..
            } => {
                if !pending_inlines.is_empty() {
                    let flushed = std::mem::take(pending_inlines);
                    blocks.push(Block::Paragraph(flushed));
                }
                blocks.push(block);
                return;
            }
            _ => {}
        }
    }
}

fn push_inline(stack: &mut [Container], inline: Inline) {
    for frame in stack.iter_mut().rev() {
        match frame {
            Container::Paragraph(v)
            | Container::Heading { inlines: v, .. }
            | Container::TableCell { inlines: v }
            | Container::Strong(v)
            | Container::Emphasis(v)
            | Container::Strikethrough(v)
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
            b,
            Block::List { items, .. }
                if items.len() == 2 && items[0].task == Some(true) && items[1].task == Some(false)
        )));
        assert!(doc.blocks.iter().any(|b| matches!(
            b,
            Block::Table { headers, rows, alignments }
                if headers.len() == 2
                    && rows.len() == 1
                    && alignments == &[TableAlign::Left, TableAlign::Right]
        )));
        assert!(doc.blocks.iter().any(|b| matches!(
            b,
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
}
