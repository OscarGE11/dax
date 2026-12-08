//! OSC 9001 native daX prompt parsing, path normalization, and fast pure-Rust `.git/HEAD` reader.

use std::fs;
use std::path::{Path, PathBuf};

use crate::types::PromptInfo;

/// Parse the parameters of an OSC `9001` sequence (`params` excludes the leading `9001`).
///
/// Expected payload format:
/// `user=<u1>;cwd=<path>;ms=<num>;exit=<num>` (optional `git=<branch>`).
/// Note that `vte` splits OSC payloads on `;`, so each `key=value` pair typically arrives as a
/// separate slice in `params`; we also split on `;` defensively.
pub(crate) fn parse_osc_9001(params: &[&[u8]]) -> PromptInfo {
    let home = std::env::var("USERPROFILE")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("HOME").ok().filter(|s| !s.is_empty()));

    parse_osc_9001_with_home(params, home.as_deref())
}

pub(crate) fn parse_osc_9001_with_home(params: &[&[u8]], home: Option<&str>) -> PromptInfo {
    let mut user: Option<String> = None;
    let mut raw_cwd: Option<String> = None;
    let mut duration_ms: u64 = 0;
    let mut exit_code: i32 = 0;
    let mut git_branch: Option<String> = None;

    for slice in params {
        let chunk = String::from_utf8_lossy(slice);
        for part in chunk.split(';') {
            if let Some((key, val)) = part.split_once('=') {
                match key.trim() {
                    "user" => {
                        if !val.is_empty() {
                            user = Some(val.to_string());
                        }
                    }
                    "cwd" => {
                        raw_cwd = Some(val.to_string());
                    }
                    "ms" => {
                        let trimmed = val.trim();
                        if let Ok(ms) = trimmed.parse::<u64>() {
                            duration_ms = ms;
                        } else if let Ok(f) = trimmed.parse::<f64>() {
                            if f.is_finite() && f >= 0.0 {
                                duration_ms = f.round() as u64;
                            }
                        }
                    }
                    "exit" => {
                        if let Ok(code) = val.trim().parse::<i32>() {
                            exit_code = code;
                        }
                    }
                    "git" => {
                        let trimmed = val.trim();
                        if !trimmed.is_empty() {
                            git_branch = Some(trimmed.to_string());
                        }
                    }
                    _ => {}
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

    if git_branch.is_none() {
        if let Some(path) = fs_path.as_deref() {
            git_branch = read_git_branch(path);
        }
    }

    PromptInfo {
        user: resolved_user,
        cwd: display_cwd,
        duration_ms,
        exit_code,
        git_branch,
    }
}

/// Convert an MSYS/Git Bash drive path such as `/c/Users/alice/dev` or `/c` into a Windows path
/// (`C:\Users\alice\dev` or `C:\`). Non-MSYS paths are returned as-is.
pub(crate) fn msys_to_windows_path(raw: &str) -> PathBuf {
    if let Some(converted) = convert_msys_drive_str(raw) {
        PathBuf::from(converted)
    } else {
        PathBuf::from(raw)
    }
}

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
    let normalized = convert_msys_drive_str(raw).unwrap_or_else(|| raw.to_string());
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

    let display_base = convert_msys_drive_str(trimmed).unwrap_or_else(|| trimmed.to_string());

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
                return format!("~/{rest}");
            }
        }
    }

    strip_trailing_slash(display_base)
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

/// Fast pure-Rust `.git/HEAD` reader. Walks ancestor directories starting from `start_dir`
/// and supports both standard `.git/HEAD` directories and `.git` worktree/submodule files.
pub(crate) fn read_git_branch(start_dir: &Path) -> Option<String> {
    let mut cur = start_dir;
    for _ in 0..64 {
        let dot_git = cur.join(".git");
        let head_path = if dot_git.is_dir() {
            Some(dot_git.join("HEAD"))
        } else if dot_git.is_file() {
            resolve_gitdir_file(&dot_git, cur).map(|gd| gd.join("HEAD"))
        } else {
            None
        };

        if let Some(head_path) = head_path {
            if let Ok(content) = fs::read_to_string(&head_path) {
                return parse_head_content(&content);
            }
            return None;
        }

        cur = cur.parent()?;
    }
    None
}

fn resolve_gitdir_file(dot_git_file: &Path, base_dir: &Path) -> Option<PathBuf> {
    let content = fs::read_to_string(dot_git_file).ok()?;
    let first_line = content.lines().next()?.trim();
    let gitdir = first_line.strip_prefix("gitdir:")?.trim();
    if gitdir.is_empty() {
        return None;
    }
    let path = PathBuf::from(gitdir);
    if path.is_absolute() {
        Some(path)
    } else {
        Some(base_dir.join(path))
    }
}

fn parse_head_content(content: &str) -> Option<String> {
    let line = content.lines().next()?.trim();
    if line.is_empty() {
        return None;
    }
    if let Some(branch) = line.strip_prefix("ref: refs/heads/") {
        let branch = branch.trim();
        if !branch.is_empty() {
            return Some(branch.to_string());
        }
    }
    if let Some(reference) = line.strip_prefix("ref: ") {
        let short = reference
            .trim()
            .strip_prefix("refs/")
            .unwrap_or(reference.trim());
        if !short.is_empty() {
            return Some(short.to_string());
        }
    }
    // Detached HEAD commit hash
    if line.len() >= 7 && line.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(line[..7].to_string());
    }
    None
}
