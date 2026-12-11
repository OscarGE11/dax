//! Persistent user settings for daX (`settings.toml`), stored in the per-user daX config directory:
//! - Windows: `%LOCALAPPDATA%\daX\settings.toml`
//! - macOS: `~/Library/Application Support/daX/settings.toml`
//! - Linux/Unix: `$XDG_CONFIG_HOME/daX/settings.toml` (or `~/.config/daX/settings.toml`)

use std::fs;
use std::path::{Path, PathBuf};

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

    /// Serialize settings to a clean, human-readable TOML file.
    pub fn serialize(&self) -> String {
        let shell_val = match self.default_shell {
            Some(kind) => kind.config_id(),
            None => "auto",
        };
        format!("# daX terminal settings\ndefault_shell = \"{shell_val}\"\n")
    }

    /// Parse settings from TOML-compatible `key = value` lines.
    /// Unknown keys, comments, and invalid values are ignored gracefully.
    pub fn parse(content: &str) -> Self {
        let mut cfg = Self::default();
        for raw_line in content.lines() {
            let line = strip_inline_comment(raw_line).trim();
            if line.is_empty() || line.starts_with('[') {
                continue;
            }
            let Some((raw_key, raw_val)) = line.split_once('=') else {
                continue;
            };
            let key = raw_key.trim();
            let val = unquote_value(raw_val.trim());

            if key == "default_shell" {
                if val.is_empty() || val.eq_ignore_ascii_case("auto") {
                    cfg.default_shell = None;
                } else {
                    cfg.default_shell = ShellKind::from_config_id(val);
                }
            }
        }
        cfg
    }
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
            };
            let text = cfg.serialize();
            assert_eq!(AppConfig::parse(&text), cfg);
        }

        let auto_cfg = AppConfig {
            default_shell: None,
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
            }
        );

        let invalid = "default_shell = \"nonexistent_shell\"\n";
        assert_eq!(
            AppConfig::parse(invalid),
            AppConfig {
                default_shell: None,
            }
        );

        let auto = "default_shell = \"auto\"\n";
        assert_eq!(
            AppConfig::parse(auto),
            AppConfig {
                default_shell: None,
            }
        );
    }

    #[test]
    fn save_and_load_round_trip_on_disk() {
        let path = unique_temp_path("roundtrip");
        assert_eq!(AppConfig::load_from_path(&path), AppConfig::default());

        let saved = AppConfig {
            default_shell: Some(ShellKind::PowerShell),
        };
        saved.save_to_path(&path).expect("save should succeed");
        assert_eq!(AppConfig::load_from_path(&path), saved);

        let updated = AppConfig {
            default_shell: Some(ShellKind::Bash),
        };
        updated
            .save_to_path(&path)
            .expect("overwrite should succeed");
        assert_eq!(AppConfig::load_from_path(&path), updated);

        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }
}
