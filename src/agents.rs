//! Pure-Rust domain types for configurable CLI agents and prompt dispatch events.
//!
//! Intentionally decoupled from `egui` and `portable-pty` (Functional Core) so that
//! agent configuration, target resolution, and session routing stay easy to reason
//! about and unit test in isolation.

use std::path::PathBuf;

use crate::types::ShellKind;

/// Configuration for a CLI coding agent target reachable through Dax's internal PTY.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentProfile {
    /// Stable lowercase identifier (e.g. `"claude"`, `"agy"`, `"codex"`).
    pub id: String,
    /// Display name shown in menus and prompts (e.g. `"Claude"`, `"Agy"`, `"Codex"`).
    pub label: String,
    /// Executable/command name invoked inside a Dax terminal session.
    pub command: String,
    /// Optional static CLI arguments passed when launching a new agent session.
    pub args: Vec<String>,
    /// Case-insensitive tokens used to detect an existing running session of this agent.
    pub match_keywords: Vec<String>,
    /// Whether to automatically send Enter (`\r`) after injecting the selected text.
    pub auto_submit: bool,
}

impl AgentProfile {
    /// Create a normalized `AgentProfile` with sensible defaults for missing optional fields.
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        command: impl Into<String>,
    ) -> Self {
        let id = normalize_agent_id(&id.into());
        let command = command.into().trim().to_owned();
        let label_raw = label.into();
        let label = if label_raw.trim().is_empty() {
            capitalize_first(&id)
        } else {
            label_raw.trim().to_owned()
        };
        let mut match_keywords = Vec::new();
        if !id.is_empty() {
            match_keywords.push(id.clone());
        }
        let cmd_stem = command_stem(&command);
        if !cmd_stem.is_empty() && !match_keywords.contains(&cmd_stem) {
            match_keywords.push(cmd_stem);
        }
        Self {
            id,
            label,
            command,
            args: Vec::new(),
            match_keywords,
            auto_submit: true,
        }
    }

    /// Returns `true` when the profile has a valid identifier and non-empty command.
    pub fn is_valid(&self) -> bool {
        !self.id.is_empty() && !self.command.trim().is_empty()
    }
}

/// Read-only view model passed down from `DaxApp` into UI views (unidirectional data flow).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTargetSummary {
    pub id: String,
    pub label: String,
    pub command: String,
    pub has_active_session: bool,
}

impl AgentTargetSummary {
    pub fn from_profile(profile: &AgentProfile, has_active_session: bool) -> Self {
        Self {
            id: profile.id.clone(),
            label: profile.label.clone(),
            command: profile.command.clone(),
            has_active_session,
        }
    }
}

/// Internal event emitted by the Markdown viewer when the user chooses a CLI agent target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendToAgentEvent {
    pub agent_id: String,
    pub agent_label: String,
    pub text: String,
    pub source_file: Option<PathBuf>,
}

/// Built-in default CLI agent presets when the user has not overridden `[[agents]]` in `settings.toml`.
pub fn default_agent_profiles() -> Vec<AgentProfile> {
    let mut claude = AgentProfile::new("claude", "Claude", "claude");
    claude.match_keywords = vec!["claude".to_owned()];

    let mut agy = AgentProfile::new("agy", "Agy", "agy");
    agy.match_keywords = vec!["agy".to_owned(), "antigravity".to_owned()];

    let mut codex = AgentProfile::new("codex", "Codex", "codex");
    codex.match_keywords = vec!["codex".to_owned()];

    vec![claude, agy, codex]
}

/// Return the effective list of valid, deduplicated agent profiles, falling back to
/// `default_agent_profiles()` if `configured` contains no valid entries.
pub fn resolve_agent_profiles(configured: &[AgentProfile]) -> Vec<AgentProfile> {
    let mut resolved = Vec::new();
    for profile in configured {
        if !profile.is_valid() {
            continue;
        }
        if resolved
            .iter()
            .any(|existing: &AgentProfile| existing.id == profile.id)
        {
            continue;
        }
        resolved.push(profile.clone());
    }
    if resolved.is_empty() {
        default_agent_profiles()
    } else {
        resolved
    }
}

/// Read-only snapshot of a terminal tab's runtime state used by the pure session router
/// and delivery state machine (Functional Core: zero `egui` or `portable-pty` coupling).
#[derive(Debug, Clone, PartialEq)]
pub struct TabSessionSnapshot {
    pub tab_id: u64,
    pub alive: bool,
    pub title: Option<String>,
    pub launched_agent_id: Option<String>,
    pub launched_prompt_gen: Option<u64>,
    pub current_prompt_gen: u64,
    pub has_active_child: bool,
    pub child_commands: Vec<String>,
    pub bracketed_paste: bool,
    pub alt_screen: bool,
    pub last_output_at: Option<f64>,
    pub output_bytes_total: u64,
    /// Optional plain-text snapshot of the active screen (populated while a delivery is pending).
    pub active_screen_text: Option<String>,
}

/// Pure routing decision for a `SendToAgentEvent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteDecision {
    /// Focus (optionally) and inject directly into an already-running agent tab.
    InjectIntoExisting { tab_id: u64 },
    /// No active session for this agent was found: open a new terminal tab and launch it.
    SpawnNewSession,
}

/// Detect which configured CLI agent (if any) is actively running in `tab`.
///
/// Safety invariant: never reports an agent as active when the shell is idle at its prompt
/// (no active child process or a newer OSC 9001 prompt appeared after the agent was launched),
/// preventing accidental injection of Markdown text into a bare shell.
pub fn detect_active_agent_id(tab: &TabSessionSnapshot, agents: &[AgentProfile]) -> Option<String> {
    if !tab.alive {
        return None;
    }

    // 1. Agent explicitly launched by Dax in this tab.
    if let Some(launched_id) = &tab.launched_agent_id {
        let returned_to_prompt = tab
            .launched_prompt_gen
            .is_some_and(|gen| tab.current_prompt_gen > gen);
        if !returned_to_prompt
            && (tab.has_active_child || tab.alt_screen || tab.bracketed_paste)
            && agents.iter().any(|a| &a.id == launched_id)
        {
            return Some(launched_id.clone());
        }
    }

    // 2. Manually launched agent inside an existing tab: require a live descendant process
    //    so stale OSC titles on an idle shell never trigger injection.
    if !tab.has_active_child {
        return None;
    }

    // First prefer direct match against descendant process names / command lines.
    for agent in agents {
        if tab
            .child_commands
            .iter()
            .any(|cmd| matches_any_keyword(cmd, &agent.match_keywords))
        {
            return Some(agent.id.clone());
        }
    }

    // Fallback: match against the active OSC window/tab title (catches node/wrapper CLIs on Windows
    // where Toolhelp32 reports `node.exe` while the TUI sets the title to e.g. "Claude Code").
    if let Some(title) = tab.title.as_deref() {
        for agent in agents {
            if matches_any_keyword(title, &agent.match_keywords) {
                return Some(agent.id.clone());
            }
        }
    }

    None
}

/// Decide whether to inject into an existing active tab for `target_agent_id` or spawn a new tab.
pub fn route_send_to_agent(
    target_agent_id: &str,
    agents: &[AgentProfile],
    tabs: &[TabSessionSnapshot],
) -> RouteDecision {
    // Prefer the most recently opened matching tab if multiple exist.
    for tab in tabs.iter().rev() {
        if detect_active_agent_id(tab, agents).as_deref() == Some(target_agent_id) {
            return RouteDecision::InjectIntoExisting { tab_id: tab.tab_id };
        }
    }
    RouteDecision::SpawnNewSession
}

/// Build the shell command line (terminated with `\r`) to launch `profile` inside `shell`.
pub fn build_agent_shell_command(profile: &AgentProfile, shell: ShellKind) -> String {
    let mut parts = Vec::with_capacity(1 + profile.args.len());
    parts.push(quote_shell_token(&profile.command, shell));
    for arg in &profile.args {
        parts.push(quote_shell_token(arg, shell));
    }
    let mut cmd = parts.join(" ");
    cmd.push('\r');
    cmd
}

/// Format a prompt string for safe PTY injection:
/// - Strips dangerous control characters (ESC, NUL, C1) to prevent escape/bracketed-paste breakout.
/// - When the target TUI enables DEC bracketed paste (`\x1b[?2004h`), preserves multi-line prompts
///   wrapped in `\x1b[200~...\x1b[201~`.
/// - When bracketed paste is NOT enabled, flattens internal newlines into single spaces so a
///   multi-line Markdown excerpt isn't split into multiple premature submissions.
pub fn format_agent_prompt_bytes(text: &str, bracketed_paste: bool) -> Vec<u8> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    if bracketed_paste {
        let normalized = trimmed.replace("\r\n", "\r").replace('\n', "\r");
        let sanitized: String = normalized
            .chars()
            .filter(|&c| c == '\r' || c == '\t' || !c.is_control())
            .collect();
        let mut out = Vec::with_capacity(sanitized.len() + 12);
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(sanitized.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        let collapsed = trimmed.replace("\r\n", " ").replace(['\n', '\r'], " ");
        let sanitized: String = collapsed
            .chars()
            .filter(|&c| c == '\t' || !c.is_control())
            .collect();
        sanitized.into_bytes()
    }
}

/// Detect whether the active terminal screen appears to display an interactive
/// folder-trust or onboarding confirmation prompt (common in `agy`, `claude`, `codex`).
pub fn screen_shows_trust_or_onboarding_prompt(screen_text: &str) -> bool {
    let lower = screen_text.to_ascii_lowercase();
    if lower.trim().is_empty() {
        return false;
    }
    const PHRASES: &[&str] = &[
        "trust this folder",
        "trust this directory",
        "trust this workspace",
        "trust the files in this folder",
        "trust the files in this directory",
        "do you trust",
        "yes, i trust",
        "trust folder",
        "workspace trust",
        "allow access to this folder",
        "confirm folder trust",
        "press enter to trust",
        "safety check",
    ];
    PHRASES.iter().any(|p| lower.contains(p))
}

/// Lifecycle phase of an asynchronous, non-blocking prompt delivery to a terminal tab.
#[derive(Debug, Clone, PartialEq)]
pub enum DeliveryPhase {
    /// Newly opened tab: waiting for the shell prompt to finish initializing before launching the agent.
    WaitingForShell {
        started_at: f64,
        initial_prompt_gen: u64,
        initial_output_bytes: u64,
    },
    /// Launch command has been sent: waiting for the CLI agent process/TUI to be ready for stdin.
    WaitingForAgentReady {
        launched_at: f64,
        launch_prompt_gen: u64,
        launch_output_bytes: u64,
    },
    /// The CLI agent is showing a folder-trust / confirmation modal; paused until the user confirms
    /// (or clicks "Send now" / "Cancel").
    WaitingForUserConfirmation {
        paused_at: f64,
        launch_prompt_gen: u64,
        cleared_at: Option<f64>,
    },
    /// Prompt payload was written: waiting briefly (~350 ms + settle) so TUIs with paste-burst
    /// detection (such as Codex on Windows ConPTY) finish ingesting the paste before final Enter (`\r`).
    WaitingForSubmit { payload_sent_at: f64 },
}

/// Concrete side effect produced by [`PendingDelivery::advance`] for `DaxApp` to execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryStep {
    Wait,
    SendLaunchCommand(String),
    SendPayload { text: String, auto_submit: bool },
    SendSubmitEnter,
    Completed,
    Failed(String),
}

/// Non-blocking state machine coordinating spawn -> readiness -> payload -> Enter submission.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingDelivery {
    pub tab_id: u64,
    pub agent_id: String,
    pub agent_label: String,
    pub text: String,
    pub auto_submit: bool,
    pub phase: DeliveryPhase,
}

impl PendingDelivery {
    /// Start a new delivery for a freshly spawned terminal tab.
    pub fn for_new_tab(
        tab_id: u64,
        profile: &AgentProfile,
        text: String,
        now: f64,
        initial_prompt_gen: u64,
        initial_output_bytes: u64,
    ) -> Self {
        Self {
            tab_id,
            agent_id: profile.id.clone(),
            agent_label: profile.label.clone(),
            text,
            auto_submit: profile.auto_submit,
            phase: DeliveryPhase::WaitingForShell {
                started_at: now,
                initial_prompt_gen,
                initial_output_bytes,
            },
        }
    }

    /// Schedule the delayed Enter (`\r`) submit right after injecting into an existing agent tab.
    pub fn for_submit_after_inject(
        tab_id: u64,
        profile: &AgentProfile,
        text: String,
        now: f64,
    ) -> Self {
        Self {
            tab_id,
            agent_id: profile.id.clone(),
            agent_label: profile.label.clone(),
            text,
            auto_submit: profile.auto_submit,
            phase: DeliveryPhase::WaitingForSubmit {
                payload_sent_at: now,
            },
        }
    }

    /// Returns `true` when this delivery is paused waiting for the user to confirm a Trust Folder
    /// or onboarding prompt inside the agent terminal.
    pub fn is_waiting_for_confirmation(&self) -> bool {
        matches!(self.phase, DeliveryPhase::WaitingForUserConfirmation { .. })
    }

    /// Force immediate payload injection when the user clicks "Send now".
    pub fn force_send_now(&mut self, now: f64) -> DeliveryStep {
        let payload = self.text.clone();
        let auto_submit = self.auto_submit;
        if auto_submit {
            self.phase = DeliveryPhase::WaitingForSubmit {
                payload_sent_at: now,
            };
        }
        DeliveryStep::SendPayload {
            text: payload,
            auto_submit,
        }
    }

    /// Advance the state machine without blocking. Returns the next concrete side effect for `DaxApp`.
    pub fn advance(
        &mut self,
        now: f64,
        tab: &TabSessionSnapshot,
        profile: &AgentProfile,
        shell: ShellKind,
    ) -> DeliveryStep {
        const SHELL_QUIET_SECS: f64 = 0.35;
        const SHELL_FALLBACK_SECS: f64 = 1.4;
        const AGENT_TUI_MIN_SECS: f64 = 0.55;
        const AGENT_ALTSCREEN_ONLY_MIN_SECS: f64 = 0.90;
        const AGENT_TUI_QUIET_SECS: f64 = 0.30;
        const AGENT_PLAIN_MIN_SECS: f64 = 1.2;
        const AGENT_PLAIN_QUIET_SECS: f64 = 0.85;
        const AGENT_TIMEOUT_SECS: f64 = 15.0;
        const CONFIRMATION_TIMEOUT_SECS: f64 = 90.0;
        const POST_CONFIRM_SETTLE_SECS: f64 = 0.45;
        const SUBMIT_DELAY_SECS: f64 = 0.35;
        const SUBMIT_QUIET_SECS: f64 = 0.15;
        const SUBMIT_MAX_WAIT_SECS: f64 = 1.0;

        if !tab.alive {
            return DeliveryStep::Failed(format!(
                "{} terminal closed before prompt could be delivered",
                self.agent_label
            ));
        }

        let showing_trust_prompt = tab
            .active_screen_text
            .as_deref()
            .is_some_and(screen_shows_trust_or_onboarding_prompt);

        match self.phase {
            DeliveryPhase::WaitingForShell {
                started_at,
                initial_prompt_gen,
                initial_output_bytes,
            } => {
                let elapsed = now - started_at;
                let prompt_ready = tab.current_prompt_gen > initial_prompt_gen;
                let quiet_after_output = tab.output_bytes_total > initial_output_bytes
                    && tab
                        .last_output_at
                        .is_some_and(|t| now - t >= SHELL_QUIET_SECS)
                    && elapsed >= 0.35;
                let fallback_ready = elapsed >= SHELL_FALLBACK_SECS;

                if prompt_ready || quiet_after_output || fallback_ready {
                    let launch_cmd = build_agent_shell_command(profile, shell);
                    self.phase = DeliveryPhase::WaitingForAgentReady {
                        launched_at: now,
                        launch_prompt_gen: tab.current_prompt_gen,
                        launch_output_bytes: tab.output_bytes_total,
                    };
                    DeliveryStep::SendLaunchCommand(launch_cmd)
                } else {
                    DeliveryStep::Wait
                }
            }

            DeliveryPhase::WaitingForAgentReady {
                launched_at,
                launch_prompt_gen,
                launch_output_bytes,
            } => {
                let elapsed = now - launched_at;
                // Safety invariant: if the shell emits a new OSC 9001 prompt after launch,
                // the command exited/failed immediately (e.g. "command not found"). Never inject!
                if tab.current_prompt_gen > launch_prompt_gen {
                    return DeliveryStep::Failed(format!(
                        "{} exited before accepting input (check that `{}` is installed in PATH)",
                        self.agent_label, profile.command
                    ));
                }

                // Pause automatically if the agent is asking the user to trust the folder/workspace.
                if showing_trust_prompt {
                    self.phase = DeliveryPhase::WaitingForUserConfirmation {
                        paused_at: now,
                        launch_prompt_gen,
                        cleared_at: None,
                    };
                    return DeliveryStep::Wait;
                }

                if elapsed >= AGENT_TIMEOUT_SECS {
                    return DeliveryStep::Failed(format!(
                        "Timed out waiting for {} (`{}`) to become ready",
                        self.agent_label, profile.command
                    ));
                }

                let quiet_secs = tab
                    .last_output_at
                    .map(|t| (now - t).max(0.0))
                    .unwrap_or(elapsed);
                let produced_output = tab.output_bytes_total > launch_output_bytes;

                let tui_ready = if tab.bracketed_paste {
                    elapsed >= AGENT_TUI_MIN_SECS && quiet_secs >= AGENT_TUI_QUIET_SECS
                } else if tab.alt_screen {
                    // Wait slightly longer when alt_screen turns on before bracketed paste so
                    // TUIs still initializing DEC 2004 don't receive prematurely flattened text.
                    elapsed >= AGENT_ALTSCREEN_ONLY_MIN_SECS && quiet_secs >= AGENT_TUI_QUIET_SECS
                } else {
                    false
                };

                let plain_cli_ready = produced_output
                    && tab.has_active_child
                    && elapsed >= AGENT_PLAIN_MIN_SECS
                    && quiet_secs >= AGENT_PLAIN_QUIET_SECS;

                if tui_ready || plain_cli_ready {
                    let payload = self.text.clone();
                    let auto_submit = self.auto_submit;
                    if auto_submit {
                        self.phase = DeliveryPhase::WaitingForSubmit {
                            payload_sent_at: now,
                        };
                    }
                    DeliveryStep::SendPayload {
                        text: payload,
                        auto_submit,
                    }
                } else {
                    DeliveryStep::Wait
                }
            }

            DeliveryPhase::WaitingForUserConfirmation {
                paused_at,
                launch_prompt_gen,
                cleared_at,
            } => {
                if tab.current_prompt_gen > launch_prompt_gen {
                    return DeliveryStep::Failed(format!(
                        "{} exited before folder trust was confirmed",
                        self.agent_label
                    ));
                }
                if now - paused_at >= CONFIRMATION_TIMEOUT_SECS {
                    return DeliveryStep::Failed(format!(
                        "Timed out waiting for {} folder confirmation",
                        self.agent_label
                    ));
                }

                if showing_trust_prompt {
                    self.phase = DeliveryPhase::WaitingForUserConfirmation {
                        paused_at,
                        launch_prompt_gen,
                        cleared_at: None,
                    };
                    return DeliveryStep::Wait;
                }

                let cleared_time = cleared_at.unwrap_or(now);
                if cleared_at.is_none() {
                    self.phase = DeliveryPhase::WaitingForUserConfirmation {
                        paused_at,
                        launch_prompt_gen,
                        cleared_at: Some(cleared_time),
                    };
                    return DeliveryStep::Wait;
                }

                let quiet_secs = tab
                    .last_output_at
                    .map(|t| (now - t).max(0.0))
                    .unwrap_or(now - cleared_time);

                if now - cleared_time >= POST_CONFIRM_SETTLE_SECS
                    && quiet_secs >= AGENT_TUI_QUIET_SECS
                {
                    let payload = self.text.clone();
                    let auto_submit = self.auto_submit;
                    if auto_submit {
                        self.phase = DeliveryPhase::WaitingForSubmit {
                            payload_sent_at: now,
                        };
                    }
                    DeliveryStep::SendPayload {
                        text: payload,
                        auto_submit,
                    }
                } else {
                    DeliveryStep::Wait
                }
            }

            DeliveryPhase::WaitingForSubmit { payload_sent_at } => {
                if !self.auto_submit {
                    return DeliveryStep::Completed;
                }
                let elapsed = now - payload_sent_at;
                let quiet_secs = tab
                    .last_output_at
                    .map(|t| (now - t).max(0.0))
                    .unwrap_or(elapsed);
                let settled = elapsed >= SUBMIT_DELAY_SECS && quiet_secs >= SUBMIT_QUIET_SECS;
                if settled || elapsed >= SUBMIT_MAX_WAIT_SECS {
                    DeliveryStep::SendSubmitEnter
                } else {
                    DeliveryStep::Wait
                }
            }
        }
    }
}

fn matches_any_keyword(haystack: &str, keywords: &[String]) -> bool {
    let lower = haystack.to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    keywords.iter().any(|kw| {
        let needle = kw.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return false;
        }
        // Match as an isolated token/path segment (or prefix before `-`, e.g. `claude-code`)
        // so e.g. "agy" never false-matches "strategy".
        lower
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
            .any(|tok| {
                let stem = tok
                    .strip_suffix(".exe")
                    .or_else(|| tok.strip_suffix(".cmd"))
                    .or_else(|| tok.strip_suffix(".bat"))
                    .unwrap_or(tok);
                stem == needle
                    || stem
                        .strip_prefix(needle.as_str())
                        .is_some_and(|rest| rest.starts_with('-') || rest.starts_with('_'))
            })
    })
}

fn quote_shell_token(token: &str, shell: ShellKind) -> String {
    let needs_quotes = token.is_empty()
        || token
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '&' | '|' | ';' | '$' | '`'));
    if !needs_quotes {
        return token.to_owned();
    }
    match shell {
        ShellKind::PowerShell => format!("'{}'", token.replace('\'', "''")),
        ShellKind::Cmd => format!("\"{}\"", token.replace('"', "\"\"")),
        ShellKind::GitBash | ShellKind::Bash | ShellKind::Zsh | ShellKind::Fish => {
            format!("'{}'", token.replace('\'', "'\\''"))
        }
    }
}

/// Normalize an agent identifier to lowercase ASCII alphanumeric / `-` / `_`.
pub fn normalize_agent_id(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if (ch == '-' || ch == '_' || ch.is_whitespace())
            && !out.is_empty()
            && !out.ends_with('-')
        {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn command_stem(cmd: &str) -> String {
    let token = cmd.split_whitespace().next().unwrap_or("");
    let file_name = token.rsplit(['/', '\\']).next().unwrap_or(token);
    file_name
        .strip_suffix(".exe")
        .or_else(|| file_name.strip_suffix(".cmd"))
        .or_else(|| file_name.strip_suffix(".bat"))
        .unwrap_or(file_name)
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_profiles_include_claude_agy_and_codex() {
        let defaults = default_agent_profiles();
        let ids: Vec<&str> = defaults.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, vec!["claude", "agy", "codex"]);
        assert!(defaults.iter().all(AgentProfile::is_valid));
        assert!(defaults[1]
            .match_keywords
            .contains(&"antigravity".to_owned()));
    }

    #[test]
    fn resolve_agent_profiles_deduplicates_and_falls_back_to_defaults() {
        assert_eq!(resolve_agent_profiles(&[]), default_agent_profiles());

        let invalid = vec![AgentProfile::new("", "Empty", "")];
        assert_eq!(resolve_agent_profiles(&invalid), default_agent_profiles());

        let custom = vec![
            AgentProfile::new("Claude Code", "Claude", "claude"),
            AgentProfile::new("claude-code", "Duplicate", "claude"),
            AgentProfile::new("aider", "Aider", "aider"),
        ];
        let resolved = resolve_agent_profiles(&custom);
        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[0].id, "claude-code");
        assert_eq!(resolved[1].id, "aider");
    }

    #[test]
    fn normalize_agent_id_cleans_whitespace_and_case() {
        assert_eq!(normalize_agent_id("  Claude_CLI "), "claude-cli");
        assert_eq!(normalize_agent_id("Codex!!"), "codex");
    }

    fn base_snapshot(tab_id: u64) -> TabSessionSnapshot {
        TabSessionSnapshot {
            tab_id,
            alive: true,
            title: None,
            launched_agent_id: None,
            launched_prompt_gen: None,
            current_prompt_gen: 1,
            has_active_child: false,
            child_commands: Vec::new(),
            bracketed_paste: false,
            alt_screen: false,
            last_output_at: None,
            output_bytes_total: 0,
            active_screen_text: None,
        }
    }

    #[test]
    fn detects_active_agents_and_enforces_idle_shell_safety_invariant() {
        let agents = default_agent_profiles();

        // 1. Dax-launched codex running under node.exe -> detected
        let mut launched = base_snapshot(10);
        launched.launched_agent_id = Some("codex".to_owned());
        launched.launched_prompt_gen = Some(1);
        launched.has_active_child = true;
        launched.child_commands = vec!["node.exe".to_owned()];
        assert_eq!(
            detect_active_agent_id(&launched, &agents).as_deref(),
            Some("codex")
        );

        // 2. Safety invariant: user exited codex and shell emitted a new prompt -> NOT active!
        launched.current_prompt_gen = 2;
        assert_eq!(detect_active_agent_id(&launched, &agents), None);

        // 3. Manually started claude via native binary -> detected
        let mut manual_exe = base_snapshot(11);
        manual_exe.has_active_child = true;
        manual_exe.child_commands = vec!["claude.exe".to_owned()];
        assert_eq!(
            detect_active_agent_id(&manual_exe, &agents).as_deref(),
            Some("claude")
        );

        // 4. Manually started claude via node + OSC title -> detected while child is alive
        let mut manual_title = base_snapshot(12);
        manual_title.has_active_child = true;
        manual_title.child_commands = vec!["node.exe".to_owned()];
        manual_title.title = Some("✳ Claude Code".to_owned());
        assert_eq!(
            detect_active_agent_id(&manual_title, &agents).as_deref(),
            Some("claude")
        );

        // 5. Safety invariant: stale OSC title on idle shell (no child) must NOT match!
        manual_title.has_active_child = false;
        assert_eq!(detect_active_agent_id(&manual_title, &agents), None);

        // 6. Token boundary check: "strategy" must never false-match "agy"
        let mut false_pos = base_snapshot(13);
        false_pos.has_active_child = true;
        false_pos.title = Some("editing strategy.md".to_owned());
        false_pos.child_commands = vec!["strategy.exe".to_owned()];
        assert_eq!(detect_active_agent_id(&false_pos, &agents), None);
    }

    #[test]
    fn route_prefers_existing_active_session_or_spawns_new() {
        let agents = default_agent_profiles();
        let idle = base_snapshot(1);
        let mut active_claude = base_snapshot(2);
        active_claude.has_active_child = true;
        active_claude.child_commands = vec!["claude.exe".to_owned()];

        assert_eq!(
            route_send_to_agent("claude", &agents, &[idle.clone(), active_claude.clone()]),
            RouteDecision::InjectIntoExisting { tab_id: 2 }
        );
        assert_eq!(
            route_send_to_agent("agy", &agents, &[idle, active_claude]),
            RouteDecision::SpawnNewSession
        );
    }

    #[test]
    fn format_agent_prompt_bytes_sanitizes_and_handles_bracketed_paste() {
        let multiline = "Line 1\n**Line 2**\x1b[201~injected";
        let bracketed = format_agent_prompt_bytes(multiline, true);
        assert_eq!(
            bracketed,
            b"\x1b[200~Line 1\r**Line 2**[201~injected\x1b[201~".to_vec()
        );

        let plain = format_agent_prompt_bytes("Line 1\nLine 2\r\nLine 3", false);
        assert_eq!(plain, b"Line 1 Line 2 Line 3".to_vec());
    }

    #[test]
    fn pending_delivery_state_machine_completes_happy_path_and_aborts_on_exit() {
        let profile = AgentProfile::new("claude", "Claude", "claude");
        let mut delivery =
            PendingDelivery::for_new_tab(42, &profile, "Explain **this**".to_owned(), 10.0, 0, 0);

        let mut tab = base_snapshot(42);
        tab.current_prompt_gen = 0;

        // Still booting shell
        assert_eq!(
            delivery.advance(10.1, &tab, &profile, ShellKind::PowerShell),
            DeliveryStep::Wait
        );

        // Shell emits OSC 9001 prompt -> launches agent command
        tab.current_prompt_gen = 1;
        assert_eq!(
            delivery.advance(10.3, &tab, &profile, ShellKind::PowerShell),
            DeliveryStep::SendLaunchCommand("claude\r".to_owned())
        );

        // Agent TUI enables bracketed paste and settles
        tab.has_active_child = true;
        tab.bracketed_paste = true;
        tab.output_bytes_total = 200;
        tab.last_output_at = Some(10.6);
        assert_eq!(
            delivery.advance(10.7, &tab, &profile, ShellKind::PowerShell),
            DeliveryStep::Wait
        );
        assert_eq!(
            delivery.advance(10.95, &tab, &profile, ShellKind::PowerShell),
            DeliveryStep::SendPayload {
                text: "Explain **this**".to_owned(),
                auto_submit: true,
            }
        );

        // 350ms + settle later -> sends Enter outside TUI paste-burst window
        assert_eq!(
            delivery.advance(11.15, &tab, &profile, ShellKind::PowerShell),
            DeliveryStep::Wait
        );
        assert_eq!(
            delivery.advance(11.35, &tab, &profile, ShellKind::PowerShell),
            DeliveryStep::SendSubmitEnter
        );

        // Trust-folder pause & automatic resume path (e.g. Agy / Claude / Codex in a new folder)
        let agy = AgentProfile::new("agy", "Agy", "agy");
        let mut trust_delivery =
            PendingDelivery::for_new_tab(44, &agy, "Review this spec".to_owned(), 30.0, 0, 0);
        let mut trust_tab = base_snapshot(44);
        trust_tab.current_prompt_gen = 1;
        assert_eq!(
            trust_delivery.advance(30.2, &trust_tab, &agy, ShellKind::PowerShell),
            DeliveryStep::SendLaunchCommand("agy\r".to_owned())
        );

        // Agent shows "Do you trust the files in this folder?" modal
        trust_tab.has_active_child = true;
        trust_tab.alt_screen = true;
        trust_tab.bracketed_paste = true;
        trust_tab.output_bytes_total = 400;
        trust_tab.last_output_at = Some(30.5);
        trust_tab.active_screen_text =
            Some("Do you trust the files in this folder?\n> Yes, I trust this folder".to_owned());
        assert_eq!(
            trust_delivery.advance(31.0, &trust_tab, &agy, ShellKind::PowerShell),
            DeliveryStep::Wait
        );
        assert!(trust_delivery.is_waiting_for_confirmation());

        // Still paused while user reads the Trust prompt
        assert_eq!(
            trust_delivery.advance(35.0, &trust_tab, &agy, ShellKind::PowerShell),
            DeliveryStep::Wait
        );

        // User accepts trust -> screen transitions to normal Agy chat input
        trust_tab.active_screen_text = Some("Agy CLI\n> Type your prompt...".to_owned());
        trust_tab.last_output_at = Some(36.0);
        // First tick records cleared_at
        assert_eq!(
            trust_delivery.advance(36.1, &trust_tab, &agy, ShellKind::PowerShell),
            DeliveryStep::Wait
        );
        // After post-confirm settle + quiet window -> injects prompt automatically!
        assert_eq!(
            trust_delivery.advance(36.65, &trust_tab, &agy, ShellKind::PowerShell),
            DeliveryStep::SendPayload {
                text: "Review this spec".to_owned(),
                auto_submit: true,
            }
        );
        assert_eq!(
            trust_delivery.advance(37.05, &trust_tab, &agy, ShellKind::PowerShell),
            DeliveryStep::SendSubmitEnter
        );

        // Failure safety path: command fails and shell emits a fresh prompt immediately
        let mut failing = PendingDelivery::for_new_tab(
            43,
            &profile,
            "Should not inject into shell".to_owned(),
            20.0,
            0,
            0,
        );
        let mut fail_tab = base_snapshot(43);
        fail_tab.current_prompt_gen = 1;
        assert!(matches!(
            failing.advance(20.2, &fail_tab, &profile, ShellKind::PowerShell),
            DeliveryStep::SendLaunchCommand(_)
        ));
        // Shell prints "command not found" and returns to prompt (gen 1 -> 2)
        fail_tab.current_prompt_gen = 2;
        assert!(matches!(
            failing.advance(20.5, &fail_tab, &profile, ShellKind::PowerShell),
            DeliveryStep::Failed(_)
        ));
    }

    #[test]
    fn build_agent_shell_command_quotes_args_per_shell() {
        let mut p = AgentProfile::new("claude", "Claude", "claude");
        p.args = vec!["--append-system-prompt".to_owned(), "be brief".to_owned()];
        assert_eq!(
            build_agent_shell_command(&p, ShellKind::PowerShell),
            "claude --append-system-prompt 'be brief'\r"
        );
        assert_eq!(
            build_agent_shell_command(&p, ShellKind::Cmd),
            "claude --append-system-prompt \"be brief\"\r"
        );
        assert_eq!(
            build_agent_shell_command(&p, ShellKind::Bash),
            "claude --append-system-prompt 'be brief'\r"
        );
    }
}
