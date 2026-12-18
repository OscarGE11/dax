//! Pure-Rust document selection model and Markdown source-mapping extractor.
//!
//! This module is intentionally decoupled from `egui` (Functional Core) so that
//! rendered-character-to-Markdown-byte mapping, delimiter balancing, code-block
//! slicing, and multi-block extraction are deterministic and fast to unit test.

use std::ops::Range;

/// Logical cursor position within the rendered Markdown document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DocCursor {
    /// Index of the selectable text region in visual reading order (`0..regions.len()`).
    pub region_idx: usize,
    /// Unicode character index within that region's rendered text (`0..=region.char_len`).
    pub char_idx: usize,
}

impl DocCursor {
    pub const fn new(region_idx: usize, char_idx: usize) -> Self {
        Self {
            region_idx,
            char_idx,
        }
    }
}

/// Active selection spanning from `anchor` (drag start) to `focus` (drag end).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocSelection {
    pub anchor: DocCursor,
    pub focus: DocCursor,
}

impl DocSelection {
    pub const fn new(anchor: DocCursor, focus: DocCursor) -> Self {
        Self { anchor, focus }
    }

    /// Return `(start, end)` ordered in reading direction.
    pub fn ordered(self) -> (DocCursor, DocCursor) {
        if self.anchor <= self.focus {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }

    /// Returns `true` when the selection has zero length.
    pub fn is_empty(self) -> bool {
        self.anchor == self.focus
    }
}

/// Extracted text for an active selection, preserving original Markdown alongside plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedFragment {
    /// Clean Markdown preserving the original document syntax.
    pub markdown: String,
    /// Flattened rendered plain text for the same selection.
    pub plain_text: String,
}

/// Mapping from a leaf rendered character range to its exact byte range in `MarkdownDocument::raw`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharSourceSpan {
    /// Character range in the rendered region (`char_start..char_end`, Unicode scalar indices).
    pub char_range: Range<usize>,
    /// Exact byte range in `doc.raw` corresponding to this rendered text content.
    pub raw_range: Range<usize>,
    /// True for atomic inline syntax (e.g. `` `code` ``, inline image placeholder) whose rendered
    /// character indices do not map 1:1 to `raw_range` bytes.
    pub atomic_syntax: bool,
}

/// Enclosing inline formatting wrapper (e.g. `**bold**`, `*italic*`, `` `code` ``, `[text](url)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineWrapper {
    /// Rendered character range covered by this formatted node.
    pub char_range: Range<usize>,
    /// Byte range in `doc.raw` including opening and closing Markdown syntax.
    pub raw_range: Range<usize>,
    /// Symmetric Markdown delimiter (`"**"`, `"*"`, `"~~"`) for clean partial cuts, or `None`
    /// for non-symmetric wrappers (`Link`, `Code`, `Image`).
    pub delimiter: Option<&'static str>,
}

/// Semantic kind of a selectable rendered region.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegionKind {
    /// Inline text block (heading, paragraph, list item paragraph, blockquote paragraph, table cell).
    Inline {
        /// Byte range of the enclosing semantic block/prefix in `doc.raw`
        /// (e.g. `## Heading`, `- list item`, `> quote`, or paragraph).
        semantic_range: Range<usize>,
    },
    /// Fenced or indented code block.
    CodeBlock {
        /// Language info string (e.g. `"rust"`, or `""` if none).
        lang: String,
        /// Full byte range of the code block in `doc.raw` (including fences).
        block_range: Range<usize>,
        /// Byte range of the inner code payload inside `doc.raw` (if known).
        code_raw_range: Range<usize>,
    },
    /// Raw Markdown source view (spans map each line's content directly to `doc.raw`,
    /// skipping the rendered line-number gutter).
    RawView,
}

/// Metadata recorded for each selectable text region rendered on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectableRegion {
    pub region_idx: usize,
    pub block_idx: usize,
    pub char_len: usize,
    pub plain_text: String,
    pub kind: RegionKind,
    pub spans: Vec<CharSourceSpan>,
    pub wrappers: Vec<InlineWrapper>,
}

impl SelectableRegion {
    /// Semantic start byte in `doc.raw` when selection starts at the beginning of this region.
    pub fn semantic_start(&self) -> Option<usize> {
        match &self.kind {
            RegionKind::Inline { semantic_range } => Some(semantic_range.start),
            RegionKind::CodeBlock { block_range, .. } => Some(block_range.start),
            RegionKind::RawView => self.spans.first().map(|s| s.raw_range.start),
        }
    }

    /// Semantic end byte in `doc.raw` when selection reaches the end of this region.
    pub fn semantic_end(&self) -> Option<usize> {
        match &self.kind {
            RegionKind::Inline { semantic_range } => Some(semantic_range.end),
            RegionKind::CodeBlock { block_range, .. } => Some(block_range.end),
            RegionKind::RawView => self.spans.last().map(|s| s.raw_range.end),
        }
    }
}

/// Build a `SelectableRegion` for the read-only Raw Markdown view where each line is rendered
/// with a fixed-width line-number gutter prefix (e.g. `"{:>4}  "`).
pub fn build_raw_view_region(raw: &str, gutter_chars: usize) -> SelectableRegion {
    let mut plain_text = String::new();
    let mut spans = Vec::new();
    let mut char_cursor = 0usize;
    let mut byte_cursor = 0usize;

    let lines: Vec<&str> = if raw.is_empty() {
        Vec::new()
    } else {
        raw.split('\n').collect()
    };

    for (idx, line) in lines.iter().enumerate() {
        let line_len = line.len();
        let line_chars = line.chars().count();

        let gutter = format!("{:>width$}", format!("{}  ", idx + 1), width = gutter_chars);
        let actual_gutter_chars = gutter.chars().count();
        plain_text.push_str(&gutter);
        char_cursor += actual_gutter_chars;

        let line_start_char = char_cursor;
        plain_text.push_str(line);
        char_cursor += line_chars;

        let has_newline = idx + 1 < lines.len();
        let raw_end = if has_newline {
            plain_text.push('\n');
            char_cursor += 1;
            byte_cursor + line_len + 1
        } else {
            byte_cursor + line_len
        };

        spans.push(CharSourceSpan {
            char_range: line_start_char..char_cursor,
            raw_range: byte_cursor..raw_end,
            atomic_syntax: false,
        });

        byte_cursor = raw_end;
    }

    SelectableRegion {
        region_idx: 0,
        block_idx: 0,
        char_len: char_cursor,
        plain_text,
        kind: RegionKind::RawView,
        spans,
        wrappers: Vec::new(),
    }
}

/// Extract the selected fragment from `raw` and `regions`, preserving original Markdown syntax.
pub fn extract_selected_markdown(
    raw: &str,
    regions: &[SelectableRegion],
    selection: DocSelection,
) -> Option<SelectedFragment> {
    let (start, end) = selection.ordered();
    if start == end || regions.is_empty() {
        return None;
    }

    let start_region = regions.get(start.region_idx)?;
    let end_region = regions.get(end.region_idx)?;

    let start_char = start.char_idx.min(start_region.char_len);
    let end_char = end.char_idx.min(end_region.char_len);

    if start.region_idx == end.region_idx && start_char >= end_char {
        return None;
    }

    let plain_text = extract_plain_text(regions, start, end);
    let markdown = if start.region_idx == end.region_idx {
        extract_single_region_markdown(raw, start_region, start_char, end_char, &plain_text)
    } else {
        extract_multi_region_markdown(
            raw,
            start_region,
            start_char,
            end_region,
            end_char,
            &plain_text,
        )
    };

    if markdown.is_empty() && plain_text.is_empty() {
        return None;
    }

    Some(SelectedFragment {
        markdown,
        plain_text,
    })
}

/// Find word boundaries around `char_idx` within a region's rendered text (for double-click selection).
pub fn word_bounds_at(text: &str, char_idx: usize) -> Range<usize> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return 0..0;
    }
    let idx = char_idx.min(chars.len().saturating_sub(1));
    let is_word = |c: char| c.is_alphanumeric() || c == '_';

    if is_word(chars[idx]) {
        let mut s = idx;
        while s > 0 && is_word(chars[s - 1]) {
            s -= 1;
        }
        let mut e = idx + 1;
        while e < chars.len() && is_word(chars[e]) {
            e += 1;
        }
        s..e
    } else {
        let target_ws = chars[idx].is_whitespace();
        let mut s = idx;
        while s > 0 && chars[s - 1].is_whitespace() == target_ws && !is_word(chars[s - 1]) {
            s -= 1;
        }
        let mut e = idx + 1;
        while e < chars.len() && chars[e].is_whitespace() == target_ws && !is_word(chars[e]) {
            e += 1;
        }
        s..e
    }
}

fn extract_plain_text(regions: &[SelectableRegion], start: DocCursor, end: DocCursor) -> String {
    if start.region_idx == end.region_idx {
        let r = &regions[start.region_idx];
        return char_slice(&r.plain_text, start.char_idx, end.char_idx).to_owned();
    }

    let mut out = String::new();
    for idx in start.region_idx..=end.region_idx {
        let Some(region) = regions.get(idx) else {
            break;
        };
        let s = if idx == start.region_idx {
            start.char_idx
        } else {
            0
        };
        let e = if idx == end.region_idx {
            end.char_idx
        } else {
            region.char_len
        };
        let part = char_slice(&region.plain_text, s, e);
        if !part.is_empty() {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(part);
        }
    }
    out
}

fn extract_single_region_markdown(
    raw: &str,
    region: &SelectableRegion,
    start_char: usize,
    end_char: usize,
    plain_fallback: &str,
) -> String {
    match &region.kind {
        RegionKind::RawView => extract_raw_view_slice(raw, region, start_char, end_char)
            .unwrap_or_else(|| plain_fallback.to_owned()),

        RegionKind::CodeBlock {
            lang, block_range, ..
        } => {
            if start_char == 0 && end_char >= region.char_len {
                if let Some(slice) = safe_slice(raw, block_range.clone()) {
                    return slice.trim_end_matches('\n').to_owned();
                }
            }
            let code_excerpt = char_slice(&region.plain_text, start_char, end_char);
            if code_excerpt.contains('\n') {
                format_fenced_code(lang, code_excerpt)
            } else {
                code_excerpt.to_owned()
            }
        }

        RegionKind::Inline { semantic_range } => {
            // Selecting the whole inline region preserves its semantic prefix (`## `, `- `, `> `, etc.).
            if start_char == 0 && end_char >= region.char_len {
                if let Some(slice) = safe_slice(raw, semantic_range.clone()) {
                    let trimmed = slice.trim_end_matches('\n');
                    if !trimmed.is_empty() {
                        return trimmed.to_owned();
                    }
                }
            }

            // If selection falls completely inside a single atomic inline span (e.g. a substring
            // inside inline `code` or an image alt), return the clean text unless the full span
            // was selected.
            if let Some(span) = region.spans.iter().find(|s| {
                s.atomic_syntax && start_char >= s.char_range.start && end_char <= s.char_range.end
            }) {
                let covers_full =
                    start_char == span.char_range.start && end_char == span.char_range.end;
                if covers_full {
                    if let Some(slice) = safe_slice(raw, span.raw_range.clone()) {
                        return slice.to_owned();
                    }
                } else {
                    return plain_fallback.trim().to_owned();
                }
            }

            let Some(start_byte) = map_start_char_to_byte(raw, region, start_char, end_char) else {
                return plain_fallback.to_owned();
            };
            let Some(end_byte) = map_end_char_to_byte(raw, region, start_char, end_char) else {
                return plain_fallback.to_owned();
            };

            if start_byte >= end_byte {
                return plain_fallback.to_owned();
            }

            let Some(raw_slice) = safe_slice(raw, start_byte..end_byte) else {
                return plain_fallback.to_owned();
            };

            balance_inline_delimiters(
                region, start_char, end_char, start_byte, end_byte, raw_slice,
            )
        }
    }
}

fn extract_multi_region_markdown(
    raw: &str,
    start_region: &SelectableRegion,
    start_char: usize,
    end_region: &SelectableRegion,
    end_char: usize,
    plain_fallback: &str,
) -> String {
    let mut prefix = String::new();
    let mut suffix = String::new();

    let start_byte = match &start_region.kind {
        RegionKind::CodeBlock {
            lang,
            block_range,
            code_raw_range,
        } => {
            if start_char == 0 {
                Some(block_range.start)
            } else {
                // Starting mid-way inside a fenced code block: reopen its fence so output stays valid Markdown.
                prefix.push_str(&format!("```{}\n", lang.trim()));
                map_char_in_raw_range(raw, code_raw_range.clone(), start_char)
                    .or(Some(code_raw_range.start))
            }
        }
        RegionKind::Inline { semantic_range } => {
            if start_char == 0 {
                Some(semantic_range.start)
            } else {
                // Check for partially-crossed inline delimiters at the start of the selection.
                for w in &start_region.wrappers {
                    if let Some(delim) = w.delimiter {
                        if w.char_range.start < start_char && start_char < w.char_range.end {
                            prefix.push_str(delim);
                        }
                    }
                }
                map_start_char_to_byte(raw, start_region, start_char, start_region.char_len)
                    .or(Some(semantic_range.start))
            }
        }
        RegionKind::RawView => start_region.semantic_start(),
    };

    let end_byte = match &end_region.kind {
        RegionKind::CodeBlock {
            block_range,
            code_raw_range,
            ..
        } => {
            if end_char >= end_region.char_len {
                Some(block_range.end)
            } else {
                // Ending mid-way inside a fenced code block: close the fence cleanly.
                suffix.push_str("\n```");
                map_char_in_raw_range(raw, code_raw_range.clone(), end_char)
                    .or(Some(code_raw_range.end))
            }
        }
        RegionKind::Inline { semantic_range } => {
            if end_char >= end_region.char_len {
                Some(semantic_range.end)
            } else {
                for w in end_region.wrappers.iter().rev() {
                    if let Some(delim) = w.delimiter {
                        if w.char_range.start < end_char && end_char < w.char_range.end {
                            suffix.push_str(delim);
                        }
                    }
                }
                map_end_char_to_byte(raw, end_region, 0, end_char).or(Some(semantic_range.end))
            }
        }
        RegionKind::RawView => end_region.semantic_end(),
    };

    if let (Some(sb), Some(eb)) = (start_byte, end_byte) {
        if sb < eb {
            if let Some(slice) = safe_slice(raw, sb..eb) {
                let mut combined = String::with_capacity(prefix.len() + slice.len() + suffix.len());
                combined.push_str(&prefix);
                combined.push_str(slice.trim_end_matches('\n'));
                combined.push_str(&suffix);
                return combined;
            }
        }
    }

    plain_fallback.to_owned()
}

fn extract_raw_view_slice(
    raw: &str,
    region: &SelectableRegion,
    start_char: usize,
    end_char: usize,
) -> Option<String> {
    let mut out = String::new();
    for span in &region.spans {
        if span.char_range.end <= start_char || span.char_range.start >= end_char {
            continue;
        }
        let local_start = start_char.saturating_sub(span.char_range.start);
        let local_end = end_char
            .min(span.char_range.end)
            .saturating_sub(span.char_range.start);
        let sb = map_char_in_raw_range(raw, span.raw_range.clone(), local_start)?;
        let eb = map_char_in_raw_range(raw, span.raw_range.clone(), local_end)?;
        if sb < eb {
            if let Some(piece) = safe_slice(raw, sb..eb) {
                out.push_str(piece);
            }
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out.trim_end_matches('\n').to_owned())
    }
}

fn map_start_char_to_byte(
    raw: &str,
    region: &SelectableRegion,
    start_char: usize,
    end_char: usize,
) -> Option<usize> {
    // If selection begins exactly at the start of an enclosing wrapper and covers it completely,
    // snap to the wrapper's opening Markdown syntax (`**`, `*`, `` ` ``, `[`).
    if let Some(wrapper_start) = region
        .wrappers
        .iter()
        .filter(|w| w.char_range.start == start_char && w.char_range.end <= end_char)
        .map(|w| w.raw_range.start)
        .min()
    {
        return Some(wrapper_start);
    }

    // Locate the first span overlapping `start_char..end_char`.
    let span = region
        .spans
        .iter()
        .find(|s| s.char_range.end > start_char && s.char_range.start < end_char)?;

    if start_char <= span.char_range.start || span.atomic_syntax {
        return Some(span.raw_range.start);
    }

    let rel_char = start_char - span.char_range.start;
    map_char_in_raw_range(raw, span.raw_range.clone(), rel_char).or(Some(span.raw_range.start))
}

fn map_end_char_to_byte(
    raw: &str,
    region: &SelectableRegion,
    start_char: usize,
    end_char: usize,
) -> Option<usize> {
    // If selection ends exactly at the end of an enclosing wrapper and covers it completely,
    // snap to the wrapper's closing Markdown syntax (`**`, `*`, `` ` ``, `](url)`).
    if let Some(wrapper_end) = region
        .wrappers
        .iter()
        .filter(|w| w.char_range.end == end_char && w.char_range.start >= start_char)
        .map(|w| w.raw_range.end)
        .max()
    {
        return Some(wrapper_end);
    }

    // Locate the last span overlapping `start_char..end_char`.
    let span = region
        .spans
        .iter()
        .rev()
        .find(|s| s.char_range.start < end_char && s.char_range.end > start_char)?;

    if end_char >= span.char_range.end || span.atomic_syntax {
        return Some(span.raw_range.end);
    }

    let rel_char = end_char - span.char_range.start;
    map_char_in_raw_range(raw, span.raw_range.clone(), rel_char).or(Some(span.raw_range.end))
}

fn balance_inline_delimiters(
    region: &SelectableRegion,
    start_char: usize,
    end_char: usize,
    start_byte: usize,
    end_byte: usize,
    raw_slice: &str,
) -> String {
    let mut prefix = String::new();
    let mut suffix = String::new();

    for w in &region.wrappers {
        let Some(delim) = w.delimiter else {
            continue;
        };
        let starts_strictly_inside =
            w.char_range.start < start_char && start_char < w.char_range.end;
        let ends_strictly_inside = w.char_range.start < end_char && end_char < w.char_range.end;

        // Prepend opening delimiter only when the raw slice actually includes the closing delimiter.
        if starts_strictly_inside && end_byte >= w.raw_range.end {
            prefix.push_str(delim);
        }
        // Append closing delimiter only when the raw slice actually includes the opening delimiter.
        if ends_strictly_inside && start_byte <= w.raw_range.start {
            suffix.insert_str(0, delim);
        }
    }

    if prefix.is_empty() && suffix.is_empty() {
        raw_slice.to_owned()
    } else {
        format!("{prefix}{raw_slice}{suffix}")
    }
}

fn format_fenced_code(lang: &str, code: &str) -> String {
    let fence = if code.contains("```") { "~~~~" } else { "```" };
    let info = lang.trim();
    let body = code.trim_end_matches('\n');
    format!("{fence}{info}\n{body}\n{fence}")
}

fn map_char_in_raw_range(raw: &str, range: Range<usize>, char_offset: usize) -> Option<usize> {
    let slice = safe_slice(raw, range.clone())?;
    let rel_byte = char_to_byte_idx(slice, char_offset);
    Some((range.start + rel_byte).min(range.end))
}

fn safe_slice(raw: &str, range: Range<usize>) -> Option<&str> {
    if range.start > range.end || range.end > raw.len() {
        return None;
    }
    if !raw.is_char_boundary(range.start) || !raw.is_char_boundary(range.end) {
        return None;
    }
    raw.get(range)
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    if char_idx == 0 {
        return 0;
    }
    s.char_indices()
        .nth(char_idx)
        .map(|(byte_idx, _)| byte_idx)
        .unwrap_or(s.len())
}

pub(crate) fn char_slice(s: &str, start_char: usize, end_char: usize) -> &str {
    if start_char >= end_char {
        return "";
    }
    let sb = char_to_byte_idx(s, start_char);
    let eb = char_to_byte_idx(s, end_char);
    s.get(sb..eb).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_inline_region(raw: &str) -> SelectableRegion {
        // raw = "Hola **mundo bonito** con `cod` y [daX](https://dax.dev)."
        // rendered = "Hola mundo bonito con  cod  y daX."
        let plain = "Hola mundo bonito con  cod  y daX.".to_owned();
        let char_len = plain.chars().count();
        let spans = vec![
            CharSourceSpan {
                char_range: 0..5,
                raw_range: 0..5, // "Hola "
                atomic_syntax: false,
            },
            CharSourceSpan {
                char_range: 5..17,
                raw_range: 7..19, // "mundo bonito" inside **mundo bonito**
                atomic_syntax: false,
            },
            CharSourceSpan {
                char_range: 17..22,
                raw_range: 21..26, // " con "
                atomic_syntax: false,
            },
            CharSourceSpan {
                char_range: 22..27,
                raw_range: 26..31, // "`cod`"
                atomic_syntax: true,
            },
            CharSourceSpan {
                char_range: 27..30,
                raw_range: 31..34, // " y "
                atomic_syntax: false,
            },
            CharSourceSpan {
                char_range: 30..33,
                raw_range: 35..38, // "daX" inside [daX](https://dax.dev)
                atomic_syntax: false,
            },
            CharSourceSpan {
                char_range: 33..34,
                raw_range: 56..57, // "."
                atomic_syntax: false,
            },
        ];
        let wrappers = vec![
            InlineWrapper {
                char_range: 5..17,
                raw_range: 5..21, // "**mundo bonito**"
                delimiter: Some("**"),
            },
            InlineWrapper {
                char_range: 22..27,
                raw_range: 26..31, // "`cod`"
                delimiter: None,
            },
            InlineWrapper {
                char_range: 30..33,
                raw_range: 34..56, // "[daX](https://dax.dev)"
                delimiter: None,
            },
        ];
        SelectableRegion {
            region_idx: 0,
            block_idx: 0,
            char_len,
            plain_text: plain,
            kind: RegionKind::Inline {
                semantic_range: 0..raw.len(),
            },
            spans,
            wrappers,
        }
    }

    #[test]
    fn preserves_inline_markdown_for_bold_code_and_links() {
        let raw = "Hola **mundo bonito** con `cod` y [daX](https://dax.dev).";
        let region = sample_inline_region(raw);
        let regions = [region];

        // Select "mundo bonito con  cod  y daX" -> should include **, `, and [daX](url)
        let frag = extract_selected_markdown(
            raw,
            &regions,
            DocSelection::new(DocCursor::new(0, 5), DocCursor::new(0, 33)),
        )
        .expect("should extract fragment");
        assert_eq!(
            frag.markdown,
            "**mundo bonito** con `cod` y [daX](https://dax.dev)"
        );
        assert_eq!(frag.plain_text, "mundo bonito con  cod  y daX");
    }

    #[test]
    fn partial_selection_inside_bold_balances_or_unwraps_cleanly() {
        let raw = "Hola **mundo bonito** con `cod` y [daX](https://dax.dev).";
        let regions = [sample_inline_region(raw)];

        // Strictly inside **mundo bonito**: selecting only "bonito" should NOT emit stray `**`
        let inner = extract_selected_markdown(
            raw,
            &regions,
            DocSelection::new(DocCursor::new(0, 11), DocCursor::new(0, 17)),
        )
        .expect("inner slice");
        assert_eq!(inner.markdown, "bonito");

        let strict_mid = extract_selected_markdown(
            raw,
            &regions,
            DocSelection::new(DocCursor::new(0, 11), DocCursor::new(0, 15)),
        )
        .expect("strict middle slice");
        assert_eq!(strict_mid.markdown, "boni");

        // Crossing into **mundo bonito** and stopping mid-way: appends closing ** cleanly
        let enter_cross = extract_selected_markdown(
            raw,
            &regions,
            DocSelection::new(DocCursor::new(0, 0), DocCursor::new(0, 10)),
        )
        .expect("entering bold slice");
        assert_eq!(enter_cross.markdown, "Hola **mundo**");

        // Crossing out of **mundo bonito** into " con `cod`": prepends opening ** cleanly
        let cross = extract_selected_markdown(
            raw,
            &regions,
            DocSelection::new(DocCursor::new(0, 11), DocCursor::new(0, 27)),
        )
        .expect("crossing slice");
        assert_eq!(cross.markdown, "**bonito** con `cod`");
    }

    #[test]
    fn code_block_selection_preserves_full_fence_or_wraps_multiline_excerpt() {
        let raw = "```rust\nlet a = 1;\nlet b = 2;\nlet c = 3;\n```\n";
        let code = "let a = 1;\nlet b = 2;\nlet c = 3;";
        let code_start = raw.find("let a").unwrap();
        let code_end = code_start + code.len();
        let region = SelectableRegion {
            region_idx: 0,
            block_idx: 0,
            char_len: code.chars().count(),
            plain_text: code.to_owned(),
            kind: RegionKind::CodeBlock {
                lang: "rust".to_owned(),
                block_range: 0..raw.len(),
                code_raw_range: code_start..code_end,
            },
            spans: vec![CharSourceSpan {
                char_range: 0..code.chars().count(),
                raw_range: code_start..code_end,
                atomic_syntax: false,
            }],
            wrappers: Vec::new(),
        };
        let regions = [region];

        // Full code block
        let full = extract_selected_markdown(
            raw,
            &regions,
            DocSelection::new(
                DocCursor::new(0, 0),
                DocCursor::new(0, code.chars().count()),
            ),
        )
        .unwrap();
        assert_eq!(full.markdown, raw.trim_end_matches('\n'));

        // Partial multiline excerpt wraps cleanly in ```rust
        let multi = extract_selected_markdown(
            raw,
            &regions,
            DocSelection::new(DocCursor::new(0, 0), DocCursor::new(0, 21)),
        )
        .unwrap();
        assert_eq!(multi.markdown, "```rust\nlet a = 1;\nlet b = 2;\n```");

        // Single-line token returns clean code snippet
        let single = extract_selected_markdown(
            raw,
            &regions,
            DocSelection::new(DocCursor::new(0, 4), DocCursor::new(0, 9)),
        )
        .unwrap();
        assert_eq!(single.markdown, "a = 1");
    }

    #[test]
    fn raw_view_selection_strips_line_number_gutter() {
        let raw = "# Heading\n\nLine with **bold**\n";
        let region = build_raw_view_region(raw, 6);
        let regions = [region];
        // Select all of Raw view -> must equal exact original Markdown without "   1  " gutters
        let full = extract_selected_markdown(
            raw,
            &regions,
            DocSelection::new(DocCursor::new(0, 0), DocCursor::new(0, regions[0].char_len)),
        )
        .unwrap();
        assert_eq!(full.markdown, "# Heading\n\nLine with **bold**");
    }

    #[test]
    fn word_bounds_handles_unicode_identifiers() {
        let s = "Hola España_2026 mundo";
        let r = word_bounds_at(s, 7); // inside "España_2026"
        assert_eq!(char_slice(s, r.start, r.end), "España_2026");
    }
}
