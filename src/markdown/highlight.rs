//! Lightweight, zero-dependency, pure-Rust syntax highlighter for fenced code blocks
//! using daX's One Dark color palette.

use crate::types::{theme, RgbColor};

/// Semantic token category for code syntax highlighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Keyword,
    Type,
    String,
    Comment,
    Number,
    Function,
    Attribute,
    Key,
    DiffAdd,
    DiffDel,
    DiffHunk,
}

impl TokenKind {
    /// Map each token category to daX's One Dark palette.
    pub fn color(self) -> RgbColor {
        match self {
            TokenKind::Plain => theme::FG_DEFAULT,
            TokenKind::Keyword => theme::ANSI_16[5], // Magenta #C678DD
            TokenKind::Type => theme::ANSI_16[3],    // Yellow  #E5C07B
            TokenKind::String => theme::ANSI_16[2],  // Green   #98C379
            TokenKind::Comment => theme::ANSI_16[8], // Muted   #5C6370
            TokenKind::Number => RgbColor::new(0xD1, 0x9A, 0x66), // Warm orange
            TokenKind::Function => theme::ANSI_16[4], // Blue    #61AFEF
            TokenKind::Attribute => theme::ANSI_16[6], // Cyan    #56B6C2
            TokenKind::Key => theme::ANSI_16[1],     // Coral   #E06C75
            TokenKind::DiffAdd => theme::ANSI_16[2], // Green
            TokenKind::DiffDel => theme::ANSI_16[1], // Red
            TokenKind::DiffHunk => theme::ANSI_16[6], // Cyan
        }
    }
}

/// A highlighted slice of text on a single line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightSpan {
    pub text: String,
    pub kind: TokenKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LangFamily {
    Rust,
    JsTs,
    Python,
    Shell,
    CLike,
    Sql,
    Json,
    Toml,
    Yaml,
    Markup,
    Css,
    Diff,
    Generic,
}

fn classify_lang(lang: &str) -> LangFamily {
    let token = lang
        .trim()
        .split(|c: char| c.is_whitespace() || c == ',' || c == '{')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match token.as_str() {
        "rs" | "rust" => LangFamily::Rust,
        "js" | "jsx" | "ts" | "tsx" | "javascript" | "typescript" | "mjs" | "cjs" => {
            LangFamily::JsTs
        }
        "py" | "python" | "py3" => LangFamily::Python,
        "sh" | "bash" | "zsh" | "fish" | "shell" | "console" | "powershell" | "pwsh" | "ps1"
        | "bat" | "cmd" => LangFamily::Shell,
        "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" | "go" | "golang" | "java" | "cs" | "csharp"
        | "swift" | "kotlin" | "kt" | "zig" => LangFamily::CLike,
        "sql" | "postgres" | "postgresql" | "sqlite" | "mysql" => LangFamily::Sql,
        "json" | "jsonc" | "json5" => LangFamily::Json,
        "toml" | "ini" | "cfg" => LangFamily::Toml,
        "yaml" | "yml" => LangFamily::Yaml,
        "html" | "htm" | "xml" | "svg" | "xhtml" => LangFamily::Markup,
        "css" | "scss" | "less" => LangFamily::Css,
        "diff" | "patch" => LangFamily::Diff,
        _ => LangFamily::Generic,
    }
}

/// Highlight `code` line by line for the given fenced code language tag.
pub fn highlight_code(code: &str, lang: &str) -> Vec<Vec<HighlightSpan>> {
    let family = classify_lang(lang);
    let mut in_block_comment = false;

    // Preserve empty trailing/intermediate lines faithfully
    let lines: Vec<&str> = if code.is_empty() {
        vec![""]
    } else {
        code.lines().collect()
    };

    lines
        .into_iter()
        .map(|line| highlight_line(line, family, &mut in_block_comment))
        .collect()
}

fn push_span(spans: &mut Vec<HighlightSpan>, text: &str, kind: TokenKind) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut() {
        if last.kind == kind {
            last.text.push_str(text);
            return;
        }
    }
    spans.push(HighlightSpan {
        text: text.to_owned(),
        kind,
    });
}

fn highlight_line(
    line: &str,
    family: LangFamily,
    in_block_comment: &mut bool,
) -> Vec<HighlightSpan> {
    let mut spans = Vec::new();
    if line.is_empty() {
        return spans;
    }

    if family == LangFamily::Diff {
        let kind = if line.starts_with("+++") || line.starts_with("---") || line.starts_with("@@") {
            TokenKind::DiffHunk
        } else if line.starts_with('+') {
            TokenKind::DiffAdd
        } else if line.starts_with('-') {
            TokenKind::DiffDel
        } else {
            TokenKind::Plain
        };
        push_span(&mut spans, line, kind);
        return spans;
    }

    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    // Leading section headers for TOML (`[section]`)
    if family == LangFamily::Toml {
        let trimmed = line.trim_start();
        if trimmed.starts_with('[') && !trimmed.starts_with("[[") || trimmed.starts_with("[[") {
            let lead = len - trimmed.len();
            if lead > 0 {
                push_span(&mut spans, &line[..lead], TokenKind::Plain);
            }
            if let Some(end_bracket) = trimmed.rfind(']') {
                push_span(&mut spans, &trimmed[..=end_bracket], TokenKind::Type);
                let rest = &trimmed[end_bracket + 1..];
                if !rest.is_empty() {
                    let tail = highlight_line(rest, LangFamily::Toml, in_block_comment);
                    spans.extend(tail);
                }
                return spans;
            }
        }
    }

    // YAML/TOML leading `key:` or `key =` detection
    if matches!(family, LangFamily::Yaml | LangFamily::Toml) {
        let trimmed = line.trim_start();
        if !trimmed.starts_with('#') {
            let lead = len - trimmed.len();
            let sep = if family == LangFamily::Yaml { ':' } else { '=' };
            if let Some(pos) = trimmed.find(sep) {
                let candidate = trimmed[..pos].trim();
                let valid_key = !candidate.is_empty()
                    && !candidate.starts_with('"')
                    && !candidate.starts_with('\'')
                    && !candidate.starts_with('-')
                    && candidate
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
                if valid_key {
                    push_span(&mut spans, &line[..lead], TokenKind::Plain);
                    push_span(&mut spans, &trimmed[..pos], TokenKind::Key);
                    i = lead + pos;
                }
            }
        }
    }

    let supports_c_comments = matches!(
        family,
        LangFamily::Rust
            | LangFamily::JsTs
            | LangFamily::CLike
            | LangFamily::Css
            | LangFamily::Json
            | LangFamily::Generic
    );
    let supports_hash_comments = matches!(
        family,
        LangFamily::Python
            | LangFamily::Shell
            | LangFamily::Toml
            | LangFamily::Yaml
            | LangFamily::Generic
    );

    while i < len {
        // Inside multi-line /* ... */ comment
        if *in_block_comment {
            if let Some(end_rel) = line[i..].find("*/") {
                let end = i + end_rel + 2;
                push_span(&mut spans, &line[i..end], TokenKind::Comment);
                i = end;
                *in_block_comment = false;
                continue;
            } else {
                push_span(&mut spans, &line[i..], TokenKind::Comment);
                break;
            }
        }

        let rest = &line[i..];

        // Markup comments <!-- ... -->
        if family == LangFamily::Markup && rest.starts_with("<!--") {
            if let Some(end_rel) = rest.find("-->") {
                let end = i + end_rel + 3;
                push_span(&mut spans, &line[i..end], TokenKind::Comment);
                i = end;
                continue;
            } else {
                push_span(&mut spans, rest, TokenKind::Comment);
                break;
            }
        }

        // Line comments
        if supports_c_comments && rest.starts_with("//") {
            push_span(&mut spans, rest, TokenKind::Comment);
            break;
        }
        if family == LangFamily::Sql && rest.starts_with("--") {
            push_span(&mut spans, rest, TokenKind::Comment);
            break;
        }
        if supports_hash_comments && bytes[i] == b'#' {
            // In Rust, `#` starts attributes (`#[derive(...)]`), not comments
            if family != LangFamily::Rust {
                push_span(&mut spans, rest, TokenKind::Comment);
                break;
            }
        }

        // Block comment start /*
        if supports_c_comments && rest.starts_with("/*") {
            if let Some(end_rel) = rest[2..].find("*/") {
                let end = i + 2 + end_rel + 2;
                push_span(&mut spans, &line[i..end], TokenKind::Comment);
                i = end;
                continue;
            } else {
                push_span(&mut spans, rest, TokenKind::Comment);
                *in_block_comment = true;
                break;
            }
        }

        // Rust attributes `#[...]` / `#![...]`
        if family == LangFamily::Rust && (rest.starts_with("#[") || rest.starts_with("#![")) {
            if let Some(end_rel) = rest.find(']') {
                let end = i + end_rel + 1;
                push_span(&mut spans, &line[i..end], TokenKind::Attribute);
                i = end;
                continue;
            }
        }

        // Python / TS decorators `@name`
        if matches!(family, LangFamily::Python | LangFamily::JsTs) && bytes[i] == b'@' {
            let start = i;
            i += 1;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            push_span(&mut spans, &line[start..i], TokenKind::Attribute);
            continue;
        }

        // Markup tags `<tag` / `</tag`
        if family == LangFamily::Markup && bytes[i] == b'<' {
            let start = i;
            i += 1;
            if i < len && (bytes[i] == b'/' || bytes[i] == b'!') {
                i += 1;
            }
            let name_start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b':')
            {
                i += 1;
            }
            push_span(&mut spans, &line[start..name_start], TokenKind::Plain);
            push_span(&mut spans, &line[name_start..i], TokenKind::Key);
            continue;
        }

        // Quoted strings (`"`, `'`, `` ` ``)
        let b = bytes[i];
        if b == b'"' || b == b'`' || (b == b'\'' && !is_rust_lifetime(family, line, i)) {
            let quote = b;
            let start = i;
            i += 1;
            let mut escaped = false;
            while i < len {
                let cur = bytes[i];
                if escaped {
                    escaped = false;
                } else if cur == b'\\' {
                    escaped = true;
                } else if cur == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            let after = line[i..].trim_start();
            let kind = if family == LangFamily::Json && quote == b'"' && after.starts_with(':') {
                TokenKind::Key
            } else {
                TokenKind::String
            };
            push_span(&mut spans, &line[start..i], kind);
            continue;
        }

        // Rust lifetime `'a` / `'static`
        if family == LangFamily::Rust && b == b'\'' {
            let start = i;
            i += 1;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            push_span(&mut spans, &line[start..i], TokenKind::Attribute);
            continue;
        }

        // Shell variables `$VAR`, `${VAR}`
        if family == LangFamily::Shell && b == b'$' {
            let start = i;
            i += 1;
            if i < len && bytes[i] == b'{' {
                if let Some(close) = line[i..].find('}') {
                    i += close + 1;
                }
            } else {
                while i < len && is_ident_continue(bytes[i]) {
                    i += 1;
                }
            }
            push_span(&mut spans, &line[start..i], TokenKind::Attribute);
            continue;
        }

        // Numbers (starting with ASCII digit, not preceded by ident char)
        if b.is_ascii_digit() && (i == 0 || !is_ident_continue(bytes[i - 1])) {
            let start = i;
            i += 1;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.')
            {
                i += 1;
            }
            push_span(&mut spans, &line[start..i], TokenKind::Number);
            continue;
        }

        // Identifiers / Keywords / Types / Functions
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            let word = &line[start..i];
            let next_byte = bytes.get(i).copied();

            let kind = if family == LangFamily::Rust && next_byte == Some(b'!') {
                // Rust macro invocation (`println!`, `vec!`)
                i += 1;
                TokenKind::Function
            } else if is_keyword(family, word) {
                TokenKind::Keyword
            } else if is_builtin_type(family, word) {
                TokenKind::Type
            } else if is_literal_const(family, word) {
                TokenKind::Number
            } else if next_byte == Some(b'(') {
                TokenKind::Function
            } else if matches!(
                family,
                LangFamily::Rust | LangFamily::JsTs | LangFamily::CLike | LangFamily::Python
            ) && word.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                && word.chars().any(|c| c.is_ascii_lowercase())
            {
                TokenKind::Type
            } else {
                TokenKind::Plain
            };
            push_span(&mut spans, &line[start..i], kind);
            continue;
        }

        // Advance one UTF-8 char
        let ch_len = rest.chars().next().map(char::len_utf8).unwrap_or(1);
        push_span(&mut spans, &line[i..i + ch_len], TokenKind::Plain);
        i += ch_len;
    }

    spans
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_rust_lifetime(family: LangFamily, line: &str, idx: usize) -> bool {
    if family != LangFamily::Rust {
        return false;
    }
    let rest = &line.as_bytes()[idx + 1..];
    if rest.is_empty() || !is_ident_start(rest[0]) {
        return false;
    }
    // Single-char literal like `'a'` has a closing quote immediately after 1 char
    if rest.len() >= 2 && rest[1] == b'\'' {
        return false;
    }
    true
}

fn is_literal_const(family: LangFamily, word: &str) -> bool {
    match family {
        LangFamily::Python => matches!(word, "True" | "False" | "None"),
        LangFamily::Sql => {
            let u = word.to_ascii_uppercase();
            matches!(u.as_str(), "TRUE" | "FALSE" | "NULL")
        }
        _ => matches!(
            word,
            "true" | "false" | "null" | "nil" | "undefined" | "NaN"
        ),
    }
}

fn is_keyword(family: LangFamily, word: &str) -> bool {
    match family {
        LangFamily::Rust => matches!(
            word,
            "as" | "async"
                | "await"
                | "break"
                | "const"
                | "continue"
                | "crate"
                | "dyn"
                | "else"
                | "enum"
                | "extern"
                | "fn"
                | "for"
                | "if"
                | "impl"
                | "in"
                | "let"
                | "loop"
                | "match"
                | "mod"
                | "move"
                | "mut"
                | "pub"
                | "ref"
                | "return"
                | "self"
                | "Self"
                | "static"
                | "struct"
                | "super"
                | "trait"
                | "type"
                | "unsafe"
                | "use"
                | "where"
                | "while"
        ),
        LangFamily::JsTs => matches!(
            word,
            "as" | "async"
                | "await"
                | "break"
                | "case"
                | "catch"
                | "class"
                | "const"
                | "continue"
                | "default"
                | "delete"
                | "do"
                | "else"
                | "enum"
                | "export"
                | "extends"
                | "finally"
                | "for"
                | "from"
                | "function"
                | "if"
                | "implements"
                | "import"
                | "in"
                | "instanceof"
                | "interface"
                | "let"
                | "new"
                | "of"
                | "private"
                | "protected"
                | "public"
                | "readonly"
                | "return"
                | "static"
                | "super"
                | "switch"
                | "this"
                | "throw"
                | "try"
                | "type"
                | "typeof"
                | "var"
                | "void"
                | "while"
                | "yield"
        ),
        LangFamily::Python => matches!(
            word,
            "and"
                | "as"
                | "assert"
                | "async"
                | "await"
                | "break"
                | "class"
                | "continue"
                | "def"
                | "del"
                | "elif"
                | "else"
                | "except"
                | "finally"
                | "for"
                | "from"
                | "global"
                | "if"
                | "import"
                | "in"
                | "is"
                | "lambda"
                | "match"
                | "nonlocal"
                | "not"
                | "or"
                | "pass"
                | "raise"
                | "return"
                | "try"
                | "while"
                | "with"
                | "yield"
        ),
        LangFamily::Shell => matches!(
            word,
            "if" | "then"
                | "else"
                | "elif"
                | "fi"
                | "for"
                | "in"
                | "do"
                | "done"
                | "while"
                | "until"
                | "case"
                | "esac"
                | "function"
                | "return"
                | "local"
                | "export"
                | "unset"
                | "set"
                | "exit"
                | "cd"
                | "echo"
                | "printf"
                | "sudo"
                | "cargo"
                | "git"
                | "npm"
                | "npx"
                | "foreach"
                | "param"
        ),
        LangFamily::CLike => matches!(
            word,
            "auto"
                | "break"
                | "case"
                | "catch"
                | "class"
                | "const"
                | "continue"
                | "default"
                | "defer"
                | "do"
                | "else"
                | "enum"
                | "extern"
                | "final"
                | "for"
                | "func"
                | "go"
                | "goto"
                | "if"
                | "import"
                | "include"
                | "interface"
                | "namespace"
                | "new"
                | "package"
                | "private"
                | "protected"
                | "public"
                | "range"
                | "return"
                | "select"
                | "sizeof"
                | "static"
                | "struct"
                | "switch"
                | "template"
                | "this"
                | "throw"
                | "try"
                | "type"
                | "typedef"
                | "typename"
                | "using"
                | "var"
                | "virtual"
                | "void"
                | "while"
        ),
        LangFamily::Sql => {
            let u = word.to_ascii_uppercase();
            matches!(
                u.as_str(),
                "SELECT"
                    | "FROM"
                    | "WHERE"
                    | "JOIN"
                    | "LEFT"
                    | "RIGHT"
                    | "INNER"
                    | "OUTER"
                    | "ON"
                    | "AS"
                    | "AND"
                    | "OR"
                    | "NOT"
                    | "IN"
                    | "IS"
                    | "ORDER"
                    | "BY"
                    | "GROUP"
                    | "HAVING"
                    | "LIMIT"
                    | "OFFSET"
                    | "INSERT"
                    | "INTO"
                    | "VALUES"
                    | "UPDATE"
                    | "SET"
                    | "DELETE"
                    | "CREATE"
                    | "TABLE"
                    | "INDEX"
                    | "DROP"
                    | "ALTER"
                    | "DISTINCT"
                    | "UNION"
                    | "ALL"
                    | "ASC"
                    | "DESC"
                    | "CASE"
                    | "WHEN"
                    | "THEN"
                    | "ELSE"
                    | "END"
                    | "WITH"
            )
        }
        LangFamily::Css => matches!(
            word,
            "important" | "media" | "keyframes" | "from" | "to" | "auto" | "none" | "flex" | "grid"
        ),
        LangFamily::Json
        | LangFamily::Toml
        | LangFamily::Yaml
        | LangFamily::Markup
        | LangFamily::Diff => false,
        LangFamily::Generic => matches!(
            word,
            "if" | "else"
                | "for"
                | "while"
                | "return"
                | "fn"
                | "def"
                | "function"
                | "class"
                | "struct"
                | "let"
                | "const"
                | "var"
                | "import"
                | "from"
                | "export"
                | "pub"
                | "async"
                | "await"
        ),
    }
}

fn is_builtin_type(family: LangFamily, word: &str) -> bool {
    match family {
        LangFamily::Rust => matches!(
            word,
            "bool"
                | "char"
                | "str"
                | "u8"
                | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "f32"
                | "f64"
                | "String"
                | "Vec"
                | "Option"
                | "Result"
                | "Box"
                | "Arc"
                | "Path"
                | "PathBuf"
                | "Some"
                | "None"
                | "Ok"
                | "Err"
        ),
        LangFamily::JsTs => matches!(
            word,
            "string"
                | "number"
                | "boolean"
                | "any"
                | "unknown"
                | "never"
                | "object"
                | "symbol"
                | "bigint"
                | "Promise"
                | "Array"
                | "Record"
                | "Map"
                | "Set"
        ),
        LangFamily::Python => matches!(
            word,
            "int" | "float" | "str" | "bool" | "list" | "dict" | "tuple" | "set" | "bytes" | "self"
        ),
        LangFamily::CLike => matches!(
            word,
            "int"
                | "long"
                | "short"
                | "char"
                | "float"
                | "double"
                | "bool"
                | "string"
                | "byte"
                | "uint"
                | "int32"
                | "int64"
                | "uint32"
                | "uint64"
                | "size_t"
                | "error"
        ),
        LangFamily::Sql => {
            let u = word.to_ascii_uppercase();
            matches!(
                u.as_str(),
                "INT"
                    | "INTEGER"
                    | "BIGINT"
                    | "TEXT"
                    | "VARCHAR"
                    | "BOOLEAN"
                    | "TIMESTAMP"
                    | "UUID"
                    | "JSONB"
            )
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_rust_keywords_strings_comments_and_macros() {
        let code = "pub fn main() {\n    // greet\n    println!(\"hello\");\n}";
        let lines = highlight_code(code, "rust");
        assert_eq!(lines.len(), 4);
        assert!(lines[0]
            .iter()
            .any(|s| s.text == "pub" && s.kind == TokenKind::Keyword));
        assert!(lines[0]
            .iter()
            .any(|s| s.text == "fn" && s.kind == TokenKind::Keyword));
        assert!(lines[0]
            .iter()
            .any(|s| s.text == "main" && s.kind == TokenKind::Function));
        assert!(lines[1].iter().any(|s| s.kind == TokenKind::Comment));
        assert!(lines[2]
            .iter()
            .any(|s| s.text == "println!" && s.kind == TokenKind::Function));
        assert!(lines[2]
            .iter()
            .any(|s| s.text == "\"hello\"" && s.kind == TokenKind::String));
    }

    #[test]
    fn highlights_json_keys_and_diff_lines() {
        let json = highlight_code("{\"name\": \"dax\", \"port\": 42}", "json");
        assert!(json[0]
            .iter()
            .any(|s| s.text == "\"name\"" && s.kind == TokenKind::Key));
        assert!(json[0]
            .iter()
            .any(|s| s.text == "\"dax\"" && s.kind == TokenKind::String));
        assert!(json[0]
            .iter()
            .any(|s| s.text == "42" && s.kind == TokenKind::Number));

        let diff = highlight_code("@@ -1,2 +1,2 @@\n-old\n+new", "diff");
        assert_eq!(diff[0][0].kind, TokenKind::DiffHunk);
        assert_eq!(diff[1][0].kind, TokenKind::DiffDel);
        assert_eq!(diff[2][0].kind, TokenKind::DiffAdd);
    }

    #[test]
    fn handles_multiline_block_comments() {
        let code = "/* start\n   middle\n   end */ let x = 1;";
        let lines = highlight_code(code, "js");
        assert_eq!(lines[0][0].kind, TokenKind::Comment);
        assert_eq!(lines[1][0].kind, TokenKind::Comment);
        assert!(lines[2].iter().any(|s| s.kind == TokenKind::Comment));
        assert!(lines[2]
            .iter()
            .any(|s| s.text == "let" && s.kind == TokenKind::Keyword));
    }
}
