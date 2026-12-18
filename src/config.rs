//! Persistent user settings for daX (`settings.toml`), stored in the per-user daX config directory:
//! - Windows: `%LOCALAPPDATA%\daX\settings.toml`
//! - macOS: `~/Library/Application Support/daX/settings.toml`
//! - Linux/Unix: `$XDG_CONFIG_HOME/daX/settings.toml` (or `~/.config/daX/settings.toml`)

use std::fs;
use std::path::{Path, PathBuf};

use crate::agents::{normalize_agent_id, resolve_agent_profiles, AgentProfile};
use crate::shell::{
    dax_config_dir, dax_config_dir_checked, ensure_private_dir, write_managed_file,
};
use crate::types::ShellKind;

const SETTINGS_FILENAME: &str = "settings.toml";
const MAX_SETTINGS_BYTES: u64 = 64 * 1024;

/// Persistent application settings loaded on startup and saved from the Settings modal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppConfig {
    /// Preferred default shell profile (`None` means automatic OS default).
    pub default_shell: Option<ShellKind>,
    /// Optional custom CLI agent targets (`[[agents]]`). When empty, built-in presets
    /// (`claude`, `agy`, `codex`) are used via [`AppConfig::effective_agents`].
    pub agents: Vec<AgentProfile>,
}

/// Full path to the user's `settings.toml` file.
pub fn config_file_path() -> PathBuf {
    dax_config_dir().join(SETTINGS_FILENAME)
}

impl AppConfig {
    /// Load settings from the default per-user `settings.toml`, falling back to defaults if missing or unreadable.
    pub fn load() -> Self {
        Self::load_from_path(&config_file_path())
    }

    /// Load settings from an explicit path, falling back to defaults on any I/O error.
    pub fn load_from_path(path: &Path) -> Self {
        let Ok(meta) = fs::metadata(path) else {
            return Self::default();
        };
        if !meta.is_file() || meta.len() > MAX_SETTINGS_BYTES {
            return Self::default();
        }
        match fs::read_to_string(path) {
            Ok(content) => Self::parse(&content),
            Err(_) => Self::default(),
        }
    }

    /// Atomically persist settings to the default per-user `settings.toml` with private permissions.
    pub fn save(&self) -> Result<PathBuf, String> {
        let dir = dax_config_dir_checked()?;
        ensure_private_dir(&dir)?;
        write_managed_file(&dir, SETTINGS_FILENAME, &self.serialize())
    }

    /// Atomically persist settings to an explicit file path (primarily for testing).
    pub fn save_to_path(&self, path: &Path) -> Result<(), String> {
        let dir = path
            .parent()
            .ok_or_else(|| format!("Invalid config path '{}'", path.display()))?;
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("Invalid config filename '{}'", path.display()))?;
        ensure_private_dir(dir)?;
        write_managed_file(dir, filename, &self.serialize())?;
        Ok(())
    }

    /// Return the resolved list of CLI agents (configured `[[agents]]`, or built-in defaults).
    pub fn effective_agents(&self) -> Vec<AgentProfile> {
        resolve_agent_profiles(&self.agents)
    }

    /// Serialize settings to a clean, human-readable TOML file.
    pub fn serialize(&self) -> String {
        let shell_val = match self.default_shell {
            Some(kind) => kind.config_id(),
            None => "auto",
        };
        let mut out = format!("# daX terminal settings\ndefault_shell = \"{shell_val}\"\n");
        for agent in &self.agents {
            if !agent.is_valid() {
                continue;
            }
            out.push_str("\n[[agents]]\n");
            out.push_str(&format!("id = \"{}\"\n", escape_toml_str(&agent.id)));
            out.push_str(&format!("label = \"{}\"\n", escape_toml_str(&agent.label)));
            out.push_str(&format!(
                "command = \"{}\"\n",
                escape_toml_str(&agent.command)
            ));
            if !agent.args.is_empty() {
                out.push_str(&format!("args = {}\n", format_toml_str_array(&agent.args)));
            }
            if !agent.match_keywords.is_empty() {
                out.push_str(&format!(
                    "match_keywords = {}\n",
                    format_toml_str_array(&agent.match_keywords)
                ));
            }
            out.push_str(&format!("auto_submit = {}\n", agent.auto_submit));
        }
        out
    }

    /// Parse settings from TOML-compatible `key = value` lines and optional `[[agents]]` tables.
    /// Unknown keys, comments, and invalid values are ignored gracefully.
    pub fn parse(content: &str) -> Self {
        let mut cfg = Self::default();
        let mut in_agent_section = false;
        let mut current_agent: Option<PartialAgent> = None;

        let flush_agent = |current: &mut Option<PartialAgent>, agents: &mut Vec<AgentProfile>| {
            if let Some(partial) = current.take() {
                if let Some(profile) = partial.finish() {
                    agents.push(profile);
                }
            }
        };

        for raw_line in content.lines() {
            let line = strip_inline_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') {
                flush_agent(&mut current_agent, &mut cfg.agents);
                if line == "[[agents]]" {
                    in_agent_section = true;
                    current_agent = Some(PartialAgent::default());
                } else {
                    in_agent_section = false;
                }
                continue;
            }
            let Some((raw_key, raw_val)) = line.split_once('=') else {
                continue;
            };
            let key = raw_key.trim();
            let raw_val = raw_val.trim();

            if in_agent_section {
                if let Some(agent) = current_agent.as_mut() {
                    match key {
                        "id" => agent.id = Some(unescape_toml_str(unquote_value(raw_val))),
                        "label" => agent.label = Some(unescape_toml_str(unquote_value(raw_val))),
                        "command" => {
                            agent.command = Some(unescape_toml_str(unquote_value(raw_val)))
                        }
                        "args" => {
                            if let Some(items) = parse_toml_str_array(raw_val) {
                                agent.args = items;
                            }
                        }
                        "match_keywords" => {
                            if let Some(items) = parse_toml_str_array(raw_val) {
                                agent.match_keywords = Some(items);
                            }
                        }
                        "auto_submit" => {
                            if raw_val.eq_ignore_ascii_case("true") {
                                agent.auto_submit = Some(true);
                            } else if raw_val.eq_ignore_ascii_case("false") {
                                agent.auto_submit = Some(false);
                            }
                        }
                        _ => {}
                    }
                }
            } else if key == "default_shell" {
                let val = unquote_value(raw_val);
                if val.is_empty() || val.eq_ignore_ascii_case("auto") {
                    cfg.default_shell = None;
                } else {
                    cfg.default_shell = ShellKind::from_config_id(val);
                }
            }
        }
        flush_agent(&mut current_agent, &mut cfg.agents);
        cfg
    }
}

#[derive(Default)]
struct PartialAgent {
    id: Option<String>,
    label: Option<String>,
    command: Option<String>,
    args: Vec<String>,
    match_keywords: Option<Vec<String>>,
    auto_submit: Option<bool>,
}

impl PartialAgent {
    fn finish(self) -> Option<AgentProfile> {
        let command = self.command?.trim().to_owned();
        if command.is_empty() {
            return None;
        }
        let raw_id = self
            .id
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.label.clone())
            .unwrap_or_else(|| command.clone());
        let id = normalize_agent_id(&raw_id);
        if id.is_empty() {
            return None;
        }
        let label = self.label.unwrap_or_default();
        let mut profile = AgentProfile::new(id, label, command);
        profile.args = self.args;
        if let Some(kws) = self.match_keywords {
            let cleaned: Vec<String> = kws
                .into_iter()
                .map(|k| k.trim().to_ascii_lowercase())
                .filter(|k| !k.is_empty())
                .collect();
            if !cleaned.is_empty() {
                profile.match_keywords = cleaned;
            }
        }
        if let Some(auto) = self.auto_submit {
            profile.auto_submit = auto;
        }
        profile.is_valid().then_some(profile)
    }
}

fn escape_toml_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

fn unescape_toml_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn format_toml_str_array(items: &[String]) -> String {
    let inner: Vec<String> = items
        .iter()
        .map(|s| format!("\"{}\"", escape_toml_str(s)))
        .collect();
    format!("[{}]", inner.join(", "))
}

fn parse_toml_str_array(raw: &str) -> Option<Vec<String>> {
    let trimmed = raw.trim();
    let inner = trimmed.strip_prefix('[')?.strip_suffix(']')?;
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    let mut token_started = false;

    for ch in inner.chars() {
        if let Some(q) = in_quote {
            if escaped {
                cur.push('\\');
                cur.push(ch);
                escaped = false;
            } else if q == '"' && ch == '\\' {
                escaped = true;
            } else if ch == q {
                in_quote = None;
                let val = if q == '"' {
                    unescape_toml_str(&cur)
                } else {
                    cur.clone()
                };
                out.push(val);
                cur.clear();
                token_started = false;
            } else {
                cur.push(ch);
            }
        } else {
            match ch {
                '"' | '\'' => {
                    in_quote = Some(ch);
                    cur.clear();
                    token_started = true;
                }
                ',' => {
                    if token_started {
                        let t = cur.trim();
                        if !t.is_empty() {
                            out.push(t.to_owned());
                        }
                        cur.clear();
                        token_started = false;
                    }
                }
                c if c.is_whitespace() => {}
                other => {
                    cur.push(other);
                    token_started = true;
                }
            }
        }
    }
    if in_quote.is_some() {
        return None;
    }
    if token_started {
        let t = cur.trim();
        if !t.is_empty() {
            out.push(t.to_owned());
        }
    }
    Some(out)
}

fn strip_inline_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' if !in_single && !in_double => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn unquote_value(val: &str) -> &str {
    let bytes = val.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        &val[1..val.len() - 1]
    } else {
        val
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "dax_cfg_test_{label}_{}_{nanos}",
                std::process::id()
            ))
            .join(SETTINGS_FILENAME)
    }

    #[test]
    fn serialize_and_parse_all_shell_kinds() {
        let all = [
            ShellKind::GitBash,
            ShellKind::PowerShell,
            ShellKind::Cmd,
            ShellKind::Zsh,
            ShellKind::Bash,
            ShellKind::Fish,
        ];
        for kind in all {
            let cfg = AppConfig {
                default_shell: Some(kind),
                ..Default::default()
            };
            let text = cfg.serialize();
            assert_eq!(AppConfig::parse(&text), cfg);
        }

        let auto_cfg = AppConfig {
            default_shell: None,
            ..Default::default()
        };
        assert_eq!(AppConfig::parse(&auto_cfg.serialize()), auto_cfg);
    }

    #[test]
    fn parse_handles_comments_unknown_keys_and_invalid_values() {
        let raw = r#"
            # User comment
            [general]
            unknown_key = "ignored"
            default_shell = 'bash' # inline comment
        "#;
        assert_eq!(
            AppConfig::parse(raw),
            AppConfig {
                default_shell: Some(ShellKind::Bash),
                ..Default::default()
            }
        );

        let invalid = "default_shell = \"nonexistent_shell\"\n";
        assert_eq!(
            AppConfig::parse(invalid),
            AppConfig {
                default_shell: None,
                ..Default::default()
            }
        );

        let auto = "default_shell = \"auto\"\n";
        assert_eq!(
            AppConfig::parse(auto),
            AppConfig {
                default_shell: None,
                ..Default::default()
            }
        );
    }

    #[test]
    fn save_and_load_round_trip_on_disk() {
        let path = unique_temp_path("roundtrip");
        assert_eq!(AppConfig::load_from_path(&path), AppConfig::default());

        let saved = AppConfig {
            default_shell: Some(ShellKind::PowerShell),
            ..Default::default()
        };
        saved.save_to_path(&path).expect("save should succeed");
        assert_eq!(AppConfig::load_from_path(&path), saved);

        let updated = AppConfig {
            default_shell: Some(ShellKind::Bash),
            ..Default::default()
        };
        updated
            .save_to_path(&path)
            .expect("overwrite should succeed");
        assert_eq!(AppConfig::load_from_path(&path), updated);

        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn serialize_and_parse_custom_agents_round_trip() {
        let mut custom = AgentProfile::new("claude", "Claude Code", "claude");
        custom.args = vec!["--model".to_owned(), "sonnet".to_owned()];
        custom.match_keywords = vec!["claude".to_owned(), "claude-code".to_owned()];
        custom.auto_submit = false;

        let cfg = AppConfig {
            default_shell: Some(ShellKind::PowerShell),
            agents: vec![custom.clone(), AgentProfile::new("agy", "Agy", "agy")],
        };

        let serialized = cfg.serialize();
        let parsed = AppConfig::parse(&serialized);
        assert_eq!(parsed, cfg);
        assert_eq!(parsed.effective_agents().len(), 2);
        assert_eq!(parsed.effective_agents()[0], custom);
    }

    #[test]
    fn default_config_uses_builtin_agents_when_none_configured() {
        let cfg = AppConfig::default();
        let ids: Vec<String> = cfg.effective_agents().into_iter().map(|a| a.id).collect();
        assert_eq!(ids, vec!["claude", "agy", "codex"]);
    }
}
