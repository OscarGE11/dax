//! OSC 9001 native daX prompt parsing and path normalization (zero synchronous filesystem I/O).

use std::path::PathBuf;

use crate::types::PromptInfo;

const MAX_OSC_FIELD_BYTES: usize = 256;

fn sanitize_osc_text(s: &str, max_bytes: usize) -> String {
    let cleaned: String = s.chars().filter(|c| !c.is_control()).collect();
    truncate_utf8(&cleaned, max_bytes)
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// Parse the parameters of an OSC `9001` sequence (`params` excludes the leading `9001`).
///
/// Returns `(PromptInfo, pending_git_cwd)` where `pending_git_cwd` is `Some(path)` only when
/// no `git=` field was supplied and the caller may resolve `.git/HEAD` asynchronously off the UI thread.
pub(crate) fn parse_osc_9001(params: &[&[u8]]) -> (PromptInfo, Option<PathBuf>) {
    let home = std::env::var("USERPROFILE")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("HOME").ok().filter(|s| !s.is_empty()));

    parse_osc_9001_with_home(params, home.as_deref())
}

pub(crate) fn parse_osc_9001_with_home(
    params: &[&[u8]],
    home: Option<&str>,
) -> (PromptInfo, Option<PathBuf>) {
    let mut user: Option<String> = None;
    let mut raw_cwd: Option<String> = None;
    let mut duration_ms: u64 = 0;
    let mut exit_code: i32 = 0;
    let mut git_branch: Option<String> = None;

    let mut in_cwd = false;
    for slice in params {
        let chunk = String::from_utf8_lossy(slice);
        for part in chunk.split(';') {
            if let Some((key, val)) = part.split_once('=') {
                match key.trim() {
                    "user" => {
                        in_cwd = false;
                        if !val.is_empty() {
                            user = Some(truncate_utf8(val, MAX_OSC_FIELD_BYTES));
                        }
                        continue;
                    }
                    "cwd" => {
                        in_cwd = true;
                        raw_cwd = Some(truncate_utf8(val, MAX_OSC_FIELD_BYTES * 2));
                        continue;
                    }
                    "ms" => {
                        in_cwd = false;
                        let trimmed = val.trim();
                        if let Ok(ms) = trimmed.parse::<u64>() {
                            duration_ms = ms;
                        } else if let Ok(f) = trimmed.parse::<f64>() {
                            if f.is_finite() && f >= 0.0 {
                                duration_ms = f.round() as u64;
                            }
                        }
                        continue;
                    }
                    "exit" => {
                        in_cwd = false;
                        if let Ok(code) = val.trim().parse::<i32>() {
                            exit_code = code;
                        }
                        continue;
                    }
                    "git" => {
                        in_cwd = false;
                        let trimmed = val.trim();
                        if !trimmed.is_empty() {
                            git_branch = Some(truncate_utf8(trimmed, MAX_OSC_FIELD_BYTES));
                        }
                        continue;
                    }
                    _ => {}
                }
            }
            // If `cwd=` is the final field and the directory name itself contained `;`, rejoin it.
            if in_cwd {
                if let Some(ref mut existing) = raw_cwd {
                    existing.push(';');
                    existing.push_str(part);
                    if existing.len() > MAX_OSC_FIELD_BYTES * 2 {
                        *existing = truncate_utf8(existing, MAX_OSC_FIELD_BYTES * 2);
                    }
                }
            }
        }
    }

    let resolved_user = user.unwrap_or_else(|| PromptInfo::default().user);

    let (display_cwd, fs_path) = match raw_cwd.as_deref() {
        Some(raw) if !raw.is_empty() => (
            shorten_cwd_for_display(raw, home),
            Some(msys_to_windows_path(raw)),
        ),
        _ => ("~".to_string(), None),
    };

    let pending_git_cwd = if git_branch.is_none() { fs_path } else { None };

    (
        PromptInfo {
            user: sanitize_osc_text(&resolved_user, MAX_OSC_FIELD_BYTES),
            cwd: sanitize_osc_text(&display_cwd, MAX_OSC_FIELD_BYTES),
            duration_ms,
            exit_code,
            git_branch: git_branch.map(|b| sanitize_osc_text(&b, MAX_OSC_FIELD_BYTES)),
        },
        pending_git_cwd,
    )
}

/// Convert an MSYS/Git Bash drive path such as `/c/Users/alice/dev` or `/c` into a Windows path
/// (`C:\Users\alice\dev` or `C:\`) on Windows. On Unix/macOS, returns the path verbatim.
pub(crate) fn msys_to_windows_path(raw: &str) -> PathBuf {
    #[cfg(windows)]
    if let Some(converted) = convert_msys_drive_str(raw) {
        return PathBuf::from(converted);
    }
    PathBuf::from(raw)
}

#[cfg(windows)]
fn convert_msys_drive_str(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() {
        if bytes.len() == 2 {
            let drive = (bytes[1] as char).to_ascii_uppercase();
            return Some(format!("{drive}:\\"));
        }
        if bytes[2] == b'/' {
            let drive = (bytes[1] as char).to_ascii_uppercase();
            let rest = raw[3..].replace('/', "\\");
            return Some(format!("{drive}:\\{rest}"));
        }
    }
    None
}

/// Normalize a path string into forward-slash lowercase form for cross-style prefix matching
/// on Windows (handling `C:\Users\Foo`, `c:/users/foo/`, and `/c/Users/Foo`).
fn canonical_match_key(raw: &str) -> String {
    #[cfg(windows)]
    let normalized = convert_msys_drive_str(raw).unwrap_or_else(|| raw.to_string());
    #[cfg(not(windows))]
    let normalized = raw.to_string();
    let mut s = normalized.replace('\\', "/").to_ascii_lowercase();
    while s.len() > 1 && s.ends_with('/') && !s.ends_with(":/") {
        s.pop();
    }
    s
}

/// Normalize and shorten `cwd` for display, replacing the home directory prefix with `~`.
pub(crate) fn shorten_cwd_for_display(raw: &str, home: Option<&str>) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "~".to_string();
    }
    if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        let normalized = trimmed.replace('\\', "/");
        return strip_trailing_slash(normalized);
    }

    #[cfg(windows)]
    let display_base = convert_msys_drive_str(trimmed).unwrap_or_else(|| trimmed.to_string());
    #[cfg(not(windows))]
    let display_base = trimmed.to_string();

    if let Some(home_dir) = home.filter(|h| !h.trim().is_empty()) {
        let home_key = canonical_match_key(home_dir);
        let path_key = canonical_match_key(trimmed);

        if path_key == home_key {
            return "~".to_string();
        }

        let home_prefix = if home_key.ends_with('/') {
            home_key
        } else {
            format!("{home_key}/")
        };

        if path_key.starts_with(&home_prefix) {
            // Preserve original casing from display_base normalized to forward slashes
            let forward = display_base.replace('\\', "/");
            let forward = strip_trailing_slash(forward);
            if forward.len() >= home_prefix.len() && forward.is_char_boundary(home_prefix.len()) {
                let rest = &forward[home_prefix.len()..];
                if rest.is_empty() {
                    return "~".to_string();
                }
                return collapse_deep_path(&format!("~/{rest}"));
            }
        }
    }

    collapse_deep_path(&strip_trailing_slash(display_base))
}

/// Collapse paths with more than 3 trailing components (e.g. `~/a/b/c/d` -> `~/.../c/d`)
/// so the CWD Powerline pill stays compact inside the terminal viewport.
fn collapse_deep_path(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    if let Some(rest) = normalized.strip_prefix("~/") {
        let parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
        if parts.len() > 3 {
            let n = parts.len();
            return format!("~/.../{}/{}", parts[n - 2], parts[n - 1]);
        }
        return format!("~/{}", parts.join("/"));
    }

    // Drive-rooted path like `C:/a/b/c/d`
    let bytes = normalized.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/' {
        let drive = &normalized[..2];
        let parts: Vec<&str> = normalized[3..]
            .split('/')
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() > 3 {
            let n = parts.len();
            return format!("{drive}/.../{}/{}", parts[n - 2], parts[n - 1]);
        }
    }

    // POSIX-rooted path like `/usr/local/share/doc/dax`
    if let Some(rest) = normalized.strip_prefix('/') {
        let parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
        if parts.len() > 3 {
            let n = parts.len();
            return format!("/.../{}/{}", parts[n - 2], parts[n - 1]);
        }
    }

    path.to_string()
}

fn strip_trailing_slash(mut s: String) -> String {
    while s.len() > 1 && (s.ends_with('/') || s.ends_with('\\')) {
        // Keep root drive slash like `C:\` or `C:/`
        if s.len() == 3 && s.as_bytes()[1] == b':' {
            break;
        }
        s.pop();
    }
    s
}

/// Delegate `.git/HEAD` resolution to the single canonical implementation in `crate::shell`.
#[cfg(test)]
pub(crate) fn read_git_branch(start_dir: &std::path::Path) -> Option<String> {
    crate::shell::detect_git_branch(start_dir)
}

/// Sanitize an asynchronously resolved git branch name before storing in `PromptInfo`.
pub(crate) fn sanitize_git_branch(branch: &str) -> Option<String> {
    let cleaned = sanitize_osc_text(branch.trim(), MAX_OSC_FIELD_BYTES);
    (!cleaned.is_empty()).then_some(cleaned)
}
