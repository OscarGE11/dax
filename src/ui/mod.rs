//! Native egui/eframe UI, custom dark tab bar, GPU terminal renderer,
//! Powerline pill painter, and built-in read-only Markdown viewer.

pub mod input;
pub mod markdown_view;
pub mod pills;
pub mod settings;
pub mod terminal_view;
pub mod titlebar;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use eframe::egui::{
    self, Color32, CornerRadius, Event, FontData, FontDefinitions, FontFamily, Id, Key, LayerId,
    Margin, Order, Stroke, StrokeKind, ViewportCommand,
};

use crate::agents::{
    detect_active_agent_id, format_agent_prompt_bytes, route_send_to_agent, AgentTargetSummary,
    DeliveryPhase, DeliveryStep, PendingDelivery, RouteDecision, SendToAgentEvent,
    TabSessionSnapshot,
};
use crate::config::{config_file_path, AppConfig};
use crate::ipc::IpcListener;
use crate::macos_open;
use crate::markdown::{is_markdown_path, resolve_safe_local_path, MarkdownLoader};
use crate::pty::{ProcessInspector, PtySession, TabProcessInfo};
use crate::shell::{detect_git_branch, discover_profiles, resolve_default_profile};
use crate::term::TerminalState;
use crate::types::{theme, ShellKind, ShellProfile};
use crate::ui::input::{
    copy_to_clipboard, detect_shortcut, format_paste_bytes, key_to_vt_bytes, read_from_clipboard,
    ShortcutAction,
};
use crate::ui::markdown_view::{paint_drop_overlay, show_markdown_view, MarkdownTabState};
use crate::ui::pills::color32;
use crate::ui::settings::{show_settings_modal, SettingsStatus};
use crate::ui::terminal_view::{show_terminal_view, ViewportInteractionState};
use crate::ui::titlebar::{
    handle_window_edge_resize, show_titlebar, TabHeader, TabIcon, TITLEBAR_HEIGHT,
};
use crate::win_dwm;

/// Default monospace terminal font size in logical points.
pub const DEFAULT_FONT_SIZE: f32 = 14.5;
const MIN_FONT_SIZE: f32 = 9.0;
const MAX_FONT_SIZE: f32 = 32.0;
const INITIAL_COLS: usize = 120;
const INITIAL_ROWS: usize = 32;

/// Returns `true` when daX should use a transparent window surface with rounded corners.
///
/// Disabled on Windows (avoids AMD/DWM OpenGL framebuffer corruption under high-FPS TUI redraws)
/// and when `DAX_OPAQUE` is set in the environment (for non-composited X11 window managers on Linux).
pub fn use_transparent_window_surface() -> bool {
    !cfg!(windows) && std::env::var_os("DAX_OPAQUE").is_none()
}

struct TerminalTab {
    profile: ShellProfile,
    pty: Option<PtySession>,
    term: TerminalState,
    spawn_error: Option<String>,
    last_input_time: f64,
    default_user: String,
    launched_agent_id: Option<String>,
    launched_prompt_gen: Option<u64>,
    process_info: TabProcessInfo,
    last_output_at: Option<f64>,
    output_bytes_total: u64,
}

impl TerminalTab {
    fn session_snapshot(&self, tab_id: u64, include_screen_text: bool) -> TabSessionSnapshot {
        TabSessionSnapshot {
            tab_id,
            alive: self.pty.as_ref().is_some_and(PtySession::is_alive),
            title: self.term.title().map(ToOwned::to_owned),
            launched_agent_id: self.launched_agent_id.clone(),
            launched_prompt_gen: self.launched_prompt_gen,
            current_prompt_gen: self.term.prompt_generation(),
            has_active_child: self.process_info.has_active_child,
            child_commands: self.process_info.child_commands.clone(),
            bracketed_paste: self.term.bracketed_paste_enabled(),
            alt_screen: self.term.is_alt_screen(),
            last_output_at: self.last_output_at,
            output_bytes_total: self.output_bytes_total,
            active_screen_text: include_screen_text.then(|| self.term.active_screen_text()),
        }
    }
    fn display_title(&self) -> String {
        if let Some(title) = self.term.title().map(str::trim).filter(|s| !s.is_empty()) {
            return title.to_owned();
        }
        let user = self
            .term
            .current_prompt()
            .map(|p| p.user.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.default_user);
        format!("{} in {}", self.profile.kind.short_label(), user)
    }

    fn write_to_pty(&mut self, bytes: &[u8], now: f64) {
        if bytes.is_empty() {
            return;
        }
        self.term.scroll_to_bottom();
        self.term.clear_selection();
        self.last_input_time = now;
        if let Some(pty) = &mut self.pty {
            let _ = pty.write_bytes(bytes);
        }
    }
}

enum TabContent {
    Terminal(Box<TerminalTab>),
    Markdown(Box<MarkdownTabState>),
}

struct Tab {
    id: u64,
    content: TabContent,
}

impl Tab {
    fn display_title(&self) -> String {
        match &self.content {
            TabContent::Terminal(t) => t.display_title(),
            TabContent::Markdown(m) => m.display_title(),
        }
    }

    fn icon(&self) -> TabIcon {
        match &self.content {
            TabContent::Terminal(t) => TabIcon::Shell(t.profile.kind),
            TabContent::Markdown(_) => TabIcon::Markdown,
        }
    }

    fn is_markdown(&self) -> bool {
        matches!(self.content, TabContent::Markdown(_))
    }

    fn kill_pty_async(&mut self) -> Option<JoinHandle<()>> {
        if let TabContent::Terminal(t) = &mut self.content {
            if let Some(pty) = &mut t.pty {
                return pty.kill_async();
            }
        }
        None
    }
}

/// Root eframe application state for daX terminal and Markdown viewer.
pub struct DaxApp {
    config: AppConfig,
    config_path: PathBuf,
    profiles: Vec<ShellProfile>,
    default_profile: ShellProfile,
    tabs: Vec<Tab>,
    active_tab: usize,
    next_tab_id: u64,
    font_size: f32,
    profile_menu_open: bool,
    settings_open: bool,
    settings_status: Option<SettingsStatus>,
    terminal_keyboard_events: Vec<Event>,
    viewport_interaction: ViewportInteractionState,
    default_user: String,
    ipc: Option<IpcListener>,
    git_lookup_tx: Option<SyncSender<(u64, u64, PathBuf)>>,
    git_lookup_rx: Option<Receiver<(u64, u64, Option<String>)>>,
    md_loader: Option<MarkdownLoader>,
    proc_inspector: Option<ProcessInspector>,
    last_proc_poll: f64,
    pending_deliveries: Vec<PendingDelivery>,
    agent_notice: Option<(String, f64)>,
    last_agent_event: Option<SendToAgentEvent>,
    pending_reapers: Vec<JoinHandle<()>>,
    #[cfg(not(target_os = "macos"))]
    file_picker_rx: Option<Receiver<Vec<PathBuf>>>,
}

impl DaxApp {
    /// Initialize fonts, dark theme visuals, discovered shell profiles, single-instance IPC,
    /// and either the requested Markdown file tab(s) or the initial default terminal tab.
    pub fn new(cc: &eframe::CreationContext<'_>, mut initial_files: Vec<PathBuf>) -> Self {
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        win_dwm::apply_native_window_chrome(cc);
        configure_fonts(&cc.egui_ctx);
        configure_visuals(&cc.egui_ctx);
        macos_open::set_repaint_context(cc.egui_ctx.clone());
        initial_files.extend(macos_open::drain_opened_files());

        let config = AppConfig::load();
        let config_path = config_file_path();
        let profiles = discover_profiles();
        let def_profile = resolve_default_profile(&profiles, config.default_shell);
        let default_user = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "user".to_owned());

        let ipc_ctx = cc.egui_ctx.clone();
        let ipc = IpcListener::start(move || {
            ipc_ctx.request_repaint();
        });

        // Single background worker for asynchronous `.git/HEAD` resolution so untrusted
        // OSC 9001 sequences or slow mounts can never block the UI thread.
        let (git_lookup_tx, git_lookup_rx) = {
            let (req_tx, req_rx) = mpsc::sync_channel::<(u64, u64, PathBuf)>(16);
            let (res_tx, res_rx) = mpsc::channel::<(u64, u64, Option<String>)>();
            let git_ctx = cc.egui_ctx.clone();
            match std::thread::Builder::new()
                .name("dax-git-branch".to_owned())
                .spawn(move || {
                    while let Ok((tab_id, gen, cwd)) = req_rx.recv() {
                        let branch = detect_git_branch(&cwd);
                        if res_tx.send((tab_id, gen, branch)).is_err() {
                            break;
                        }
                        git_ctx.request_repaint();
                    }
                }) {
                Ok(_) => (Some(req_tx), Some(res_rx)),
                Err(_) => (None, None),
            }
        };

        let md_ctx = cc.egui_ctx.clone();
        let md_loader = MarkdownLoader::start(move || {
            md_ctx.request_repaint();
        });

        let proc_ctx = cc.egui_ctx.clone();
        let proc_inspector = ProcessInspector::start(move || {
            proc_ctx.request_repaint();
        });

        let mut app = Self {
            config,
            config_path,
            profiles,
            default_profile: def_profile.clone(),
            tabs: Vec::new(),
            active_tab: 0,
            next_tab_id: 1,
            font_size: DEFAULT_FONT_SIZE,
            profile_menu_open: false,
            settings_open: false,
            settings_status: None,
            terminal_keyboard_events: Vec::new(),
            viewport_interaction: ViewportInteractionState::default(),
            default_user,
            ipc,
            git_lookup_tx,
            git_lookup_rx,
            md_loader,
            proc_inspector,
            last_proc_poll: -10.0,
            pending_deliveries: Vec::new(),
            agent_notice: None,
            last_agent_event: None,
            pending_reapers: Vec::new(),
            #[cfg(not(target_os = "macos"))]
            file_picker_rx: None,
        };

        if initial_files.is_empty() {
            app.open_terminal_tab(&cc.egui_ctx, def_profile, None);
        } else {
            for path in initial_files {
                app.open_external_path(&cc.egui_ctx, &path);
            }
        }
        app
    }

    /// Open a locally-delivered path (CLI, IPC, Finder Service, or `open -a daX`):
    /// directories open as a new terminal tab in that working directory; files open
    /// in the built-in read-only Markdown viewer.
    fn open_external_path(&mut self, ctx: &egui::Context, path: &Path) {
        if let Ok(resolved) = resolve_safe_local_path(path) {
            if std::fs::metadata(&resolved).is_ok_and(|m| m.is_dir()) {
                let profile = self.default_profile.clone();
                self.open_terminal_tab(ctx, profile, Some(&resolved));
                return;
            }
        }
        self.open_markdown_tab(ctx, path);
    }

    fn toggle_settings(&mut self) {
        self.settings_open = !self.settings_open;
        if self.settings_open {
            self.profile_menu_open = false;
            self.settings_status = None;
        }
    }

    fn set_default_shell(&mut self, choice: Option<ShellKind>) {
        self.config.default_shell = choice;
        self.default_profile = resolve_default_profile(&self.profiles, self.config.default_shell);
        match self.config.save() {
            Ok(_) => {
                let label = if self.default_profile.name.is_empty() {
                    self.default_profile.kind.display_name()
                } else {
                    self.default_profile.name.as_str()
                };
                self.settings_status = Some(SettingsStatus::Saved(format!(
                    "Saved — new tabs & next launch will use {label}"
                )));
            }
            Err(err) => {
                self.settings_status = Some(SettingsStatus::Error(format!(
                    "Could not save settings: {err}"
                )));
            }
        }
    }

    fn open_terminal_tab(
        &mut self,
        ctx: &egui::Context,
        profile: ShellProfile,
        cwd: Option<&Path>,
    ) -> u64 {
        let id = self.next_tab_id;
        self.next_tab_id += 1;

        let egui_ctx = ctx.clone();
        let (pty, spawn_error) = match PtySession::spawn(
            &profile,
            INITIAL_COLS as u16,
            INITIAL_ROWS as u16,
            cwd,
            move || {
                egui_ctx.request_repaint();
            },
        ) {
            Ok(session) => (Some(session), None),
            Err(err) => (None, Some(err)),
        };

        let now = ctx.input(|i| i.time);
        self.tabs.push(Tab {
            id,
            content: TabContent::Terminal(Box::new(TerminalTab {
                profile,
                pty,
                term: TerminalState::new(INITIAL_COLS, INITIAL_ROWS),
                spawn_error,
                last_input_time: now,
                default_user: self.default_user.clone(),
                launched_agent_id: None,
                launched_prompt_gen: None,
                process_info: TabProcessInfo::default(),
                last_output_at: None,
                output_bytes_total: 0,
            })),
        });
        self.active_tab = self.tabs.len() - 1;
        self.viewport_interaction = ViewportInteractionState::default();
        id
    }

    fn open_markdown_tab(&mut self, ctx: &egui::Context, path: &Path) {
        ensure_markdown_fonts(ctx);
        let now = ctx.input(|i| i.time);
        let canonical = resolve_safe_local_path(path).unwrap_or_else(|_| path.to_path_buf());

        // Focus & reload existing tab if the exact same file is already open
        if let Some(existing_idx) = self.tabs.iter().position(|tab| match &tab.content {
            TabContent::Markdown(md) => md.path == canonical,
            TabContent::Terminal(_) => false,
        }) {
            self.active_tab = existing_idx;
            if let Some(Tab {
                content: TabContent::Markdown(md),
                ..
            }) = self.tabs.get_mut(existing_idx)
            {
                if self.md_loader.is_some() {
                    md.request_reload(now, false);
                } else {
                    md.reload_from_disk(now, false);
                }
            }
            self.viewport_interaction = ViewportInteractionState::default();
            return;
        }

        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let md_state = if self.md_loader.is_some() {
            MarkdownTabState::open_deferred(path, now)
        } else {
            MarkdownTabState::open(path, now)
        };
        self.tabs.push(Tab {
            id,
            content: TabContent::Markdown(Box::new(md_state)),
        });
        self.active_tab = self.tabs.len() - 1;
        self.viewport_interaction = ViewportInteractionState::default();
    }

    fn trigger_open_file_dialog(&mut self, ctx: &egui::Context) {
        #[cfg(target_os = "macos")]
        {
            if let Some(paths) = rfd::FileDialog::new()
                .set_title("Open Markdown file")
                .add_filter(
                    "Markdown",
                    &["md", "markdown", "mdown", "mkd", "mkdn", "mdx"],
                )
                .add_filter("All files", &["*"])
                .pick_files()
            {
                for path in paths {
                    self.open_markdown_tab(ctx, &path);
                }
            }
        }

        #[cfg(not(target_os = "macos"))]
        {
            if self.file_picker_rx.is_some() {
                return;
            }
            let (tx, rx) = mpsc::channel();
            self.file_picker_rx = Some(rx);
            let egui_ctx = ctx.clone();
            let _ = std::thread::Builder::new()
                .name("dax-file-picker".to_owned())
                .spawn(move || {
                    let chosen = rfd::FileDialog::new()
                        .set_title("Open Markdown file")
                        .add_filter(
                            "Markdown",
                            &["md", "markdown", "mdown", "mkd", "mkdn", "mdx"],
                        )
                        .add_filter("All files", &["*"])
                        .pick_files()
                        .unwrap_or_default();
                    let _ = tx.send(chosen);
                    egui_ctx.request_repaint();
                });
        }
    }

    fn poll_ipc_and_picker(&mut self, ctx: &egui::Context) {
        // 1. Drain files and folders delivered by macOS Finder (`application:openURLs:` / Services)
        let macos_incoming = macos_open::drain_opened_files();
        if !macos_incoming.is_empty() {
            for path in macos_incoming {
                self.open_external_path(ctx, &path);
            }
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }

        // 2. Drain files and folders forwarded by secondary daX launches (file manager / CLI)
        if let Some(ipc) = &self.ipc {
            let incoming = ipc.try_recv_paths();
            if !incoming.is_empty() {
                for path in incoming {
                    self.open_external_path(ctx, &path);
                }
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
        }

        // 3. Drain background native file picker result (Windows/Linux)
        #[cfg(not(target_os = "macos"))]
        if let Some(rx) = &self.file_picker_rx {
            match rx.try_recv() {
                Ok(paths) => {
                    self.file_picker_rx = None;
                    for path in paths {
                        self.open_markdown_tab(ctx, &path);
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.file_picker_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() {
            return;
        }

        let mut md_paths = Vec::new();
        let mut other_paths = Vec::new();
        for file in dropped {
            if let Some(path) = file.path {
                if is_markdown_path(&path) {
                    md_paths.push(path);
                } else {
                    other_paths.push(path);
                }
            }
        }

        // Open any dropped Markdown files as new Markdown viewer tab(s) inside daX
        if !md_paths.is_empty() {
            for path in md_paths {
                self.open_markdown_tab(ctx, &path);
            }
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            return;
        }

        // For non-Markdown files/folders dropped onto an active terminal tab, paste quoted path(s)
        if !other_paths.is_empty() {
            let now = ctx.input(|i| i.time);
            if let Some(Tab {
                content: TabContent::Terminal(term_tab),
                ..
            }) = self.tabs.get_mut(self.active_tab)
            {
                let shell_kind = term_tab.profile.kind;
                let joined = other_paths
                    .iter()
                    .map(|p| quote_dropped_path_for_shell(p, shell_kind))
                    .collect::<Vec<_>>()
                    .join(" ");
                let bracketed = term_tab.term.bracketed_paste_enabled();
                let bytes = format_paste_bytes(&joined, bracketed);
                term_tab.write_to_pty(&bytes, now);
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
        }
    }

    fn show_drop_hover_overlay(&self, ctx: &egui::Context, corner_radius: u8) {
        let hovered = ctx.input(|i| i.raw.hovered_files.clone());
        if hovered.is_empty() {
            return;
        }

        let paths: Vec<&Path> = hovered.iter().filter_map(|f| f.path.as_deref()).collect();
        let md_count = paths.iter().filter(|p| is_markdown_path(p)).count();
        let active_is_terminal = self
            .tabs
            .get(self.active_tab)
            .is_some_and(|t| !t.is_markdown());

        if md_count > 0 || paths.is_empty() {
            let title = if md_count > 1 {
                format!("Open {md_count} Markdown tabs in daX")
            } else {
                "Drop Markdown file to open in new tab".to_owned()
            };
            let subtitle = if md_count == 1 {
                paths
                    .iter()
                    .find(|p| is_markdown_path(p))
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .unwrap_or("Read-only Markdown preview")
                    .to_owned()
            } else {
                ".md · .markdown · read-only preview in daX".to_owned()
            };
            paint_drop_overlay(
                ctx,
                corner_radius,
                &title,
                &subtitle,
                color32(theme::DAX_ACCENT_BLUE),
            );
        } else if active_is_terminal {
            let subtitle = if paths.len() == 1 {
                paths[0]
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Selected item")
                    .to_owned()
            } else {
                format!("{} items", paths.len())
            };
            paint_drop_overlay(
                ctx,
                corner_radius,
                "Drop to paste path into terminal",
                &subtitle,
                color32(theme::PILL_GIT_BG),
            );
        } else {
            paint_drop_overlay(
                ctx,
                corner_radius,
                "Drop a Markdown file (.md)",
                "Non-Markdown files can be dropped onto a terminal tab",
                color32(theme::BORDER_SUBTLE),
            );
        }
    }

    fn close_tab(&mut self, ctx: &egui::Context, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.pending_reapers.retain(|h| !h.is_finished());
        let mut removed = self.tabs.remove(idx);
        if let Some(reaper) = removed.kill_pty_async() {
            self.pending_reapers.push(reaper);
        }
        if self.tabs.is_empty() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        } else if idx < self.active_tab {
            self.active_tab = self.active_tab.saturating_sub(1);
        }
        self.viewport_interaction = ViewportInteractionState::default();
    }

    /// Terminate every open PTY session concurrently and await all in-flight reapers before exit
    /// so child dev servers (e.g. `yarn dev`, `node`, `vite`) cannot outlive the window.
    fn shutdown_all_ptys(&mut self) {
        let mut reapers = std::mem::take(&mut self.pending_reapers);
        for tab in &mut self.tabs {
            if let Some(reaper) = tab.kill_pty_async() {
                reapers.push(reaper);
            }
        }
        for reaper in reapers {
            let _ = reaper.join();
        }
    }

    fn poll_ptys(&mut self, ctx: &egui::Context) {
        const MAX_PTY_BYTES_PER_FRAME: usize = 256 * 1024;
        let mut exited_indices = Vec::new();
        let mut needs_more_frames = false;
        let mut git_requests: Vec<(u64, u64, PathBuf)> = Vec::new();
        let now = ctx.input(|i| i.time);
        for (idx, tab) in self.tabs.iter_mut().enumerate() {
            let tab_id = tab.id;
            if let TabContent::Terminal(term_tab) = &mut tab.content {
                if let Some(pty) = &mut term_tab.pty {
                    let (bytes, has_more) = pty.try_read_up_to(MAX_PTY_BYTES_PER_FRAME);
                    if !bytes.is_empty() {
                        term_tab.last_output_at = Some(now);
                        term_tab.output_bytes_total = term_tab
                            .output_bytes_total
                            .saturating_add(bytes.len() as u64);
                        term_tab.term.feed_bytes(&bytes);
                        for resp in term_tab.term.take_pending_responses() {
                            let _ = pty.write_bytes(&resp);
                        }
                        if let Some((gen, cwd)) = term_tab.term.take_pending_git_lookup() {
                            git_requests.push((tab_id, gen, cwd));
                        }
                        if term_tab
                            .launched_prompt_gen
                            .is_some_and(|g| term_tab.term.prompt_generation() > g)
                        {
                            // Shell returned to prompt after the launched agent exited.
                            term_tab.launched_agent_id = None;
                            term_tab.launched_prompt_gen = None;
                        }
                    }
                    if has_more {
                        needs_more_frames = true;
                    } else if !pty.is_alive() {
                        let tail = pty.try_read_all();
                        if !tail.is_empty() {
                            term_tab.term.feed_bytes(&tail);
                        }
                        exited_indices.push(idx);
                    }
                }
            }
        }
        if let Some(tx) = &self.git_lookup_tx {
            for req in git_requests {
                let _ = tx.try_send(req);
            }
        }
        if let Some(rx) = &self.git_lookup_rx {
            while let Ok((tab_id, gen, branch)) = rx.try_recv() {
                if let Some(Tab {
                    content: TabContent::Terminal(term_tab),
                    ..
                }) = self.tabs.iter_mut().find(|t| t.id == tab_id)
                {
                    term_tab.term.apply_git_branch(gen, branch);
                }
            }
        }
        if needs_more_frames {
            ctx.request_repaint();
        }

        // Close exited terminal tabs from back to front so indices stay valid
        for idx in exited_indices.into_iter().rev() {
            self.close_tab(ctx, idx);
        }
    }

    fn poll_markdown_watchers(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        if let Some(loader) = &self.md_loader {
            for result in loader.drain_results() {
                if let Some(Tab {
                    content: TabContent::Markdown(md),
                    ..
                }) = self.tabs.iter_mut().find(|t| t.id == result.tab_id)
                {
                    md.apply_load_result(result, now);
                }
            }
        }

        let mut has_markdown = false;
        for tab in &mut self.tabs {
            let tab_id = tab.id;
            if let TabContent::Markdown(md) = &mut tab.content {
                has_markdown = true;
                if let Some(loader) = &self.md_loader {
                    if let Some(req) = md.take_background_load_request(tab_id, now) {
                        if !loader.enqueue(req) {
                            // Queue saturated: retry on next frame rather than blocking UI.
                            md.request_reload(now, false);
                        }
                    }
                } else {
                    md.poll_file_changes(now);
                }
            }
        }
        if has_markdown {
            ctx.request_repaint_after(Duration::from_millis(800));
        }
    }

    fn copy_active_selection(&mut self, ctx: &egui::Context) {
        if let Some(Tab {
            content: TabContent::Terminal(term_tab),
            ..
        }) = self.tabs.get_mut(self.active_tab)
        {
            if let Some(text) = term_tab.term.selected_text().filter(|s| !s.is_empty()) {
                if !copy_to_clipboard(&text) {
                    // Fallback to egui-winit's native clipboard (e.g. smithay-clipboard on GNOME Wayland).
                    ctx.copy_text(text);
                }
                term_tab.term.clear_selection();
            }
        }
    }

    fn paste_into_active(&mut self, ctx: &egui::Context, supplied: Option<&str>, now: f64) {
        let text = supplied
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or_else(read_from_clipboard);
        if let Some(text) = text {
            if !text.is_empty() {
                if let Some(Tab {
                    content: TabContent::Terminal(term_tab),
                    ..
                }) = self.tabs.get_mut(self.active_tab)
                {
                    let bracketed = term_tab.term.bracketed_paste_enabled();
                    let bytes = format_paste_bytes(&text, bracketed);
                    term_tab.write_to_pty(&bytes, now);
                }
            }
        } else if supplied.is_none() {
            // Fallback to egui-winit's native clipboard paste event (e.g. GNOME Wayland without wlr-data-control).
            ctx.send_viewport_cmd(ViewportCommand::RequestPaste);
        }
    }

    fn execute_shortcut(&mut self, ctx: &egui::Context, action: ShortcutAction, now: f64) {
        match action {
            ShortcutAction::Copy => self.copy_active_selection(ctx),
            ShortcutAction::Paste => self.paste_into_active(ctx, None, now),
            ShortcutAction::NewTab => {
                let profile = self.default_profile.clone();
                self.open_terminal_tab(ctx, profile, None);
            }
            ShortcutAction::CloseTab => {
                let idx = self.active_tab;
                self.close_tab(ctx, idx);
            }
            ShortcutAction::NextTab => {
                if self.tabs.len() > 1 {
                    self.active_tab = (self.active_tab + 1) % self.tabs.len();
                    self.viewport_interaction = ViewportInteractionState::default();
                }
            }
            ShortcutAction::PrevTab => {
                if self.tabs.len() > 1 {
                    self.active_tab = (self.active_tab + self.tabs.len() - 1) % self.tabs.len();
                    self.viewport_interaction = ViewportInteractionState::default();
                }
            }
            ShortcutAction::ZoomIn => {
                self.font_size = (self.font_size + 1.0).min(MAX_FONT_SIZE);
            }
            ShortcutAction::ZoomOut => {
                self.font_size = (self.font_size - 1.0).max(MIN_FONT_SIZE);
            }
            ShortcutAction::ZoomReset => {
                self.font_size = DEFAULT_FONT_SIZE;
            }
            ShortcutAction::OpenSettings => {
                self.toggle_settings();
            }
            ShortcutAction::OpenFile => {
                self.trigger_open_file_dialog(ctx);
            }
        }
    }

    fn process_keyboard_events(&mut self, ctx: &egui::Context) {
        let terminal_events = std::mem::take(&mut self.terminal_keyboard_events);
        if self.settings_open {
            let events = ctx.input(|i| i.events.clone());
            for event in events {
                if let Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                {
                    if key == Key::Escape
                        || detect_shortcut(key, modifiers) == Some(ShortcutAction::OpenSettings)
                    {
                        self.settings_open = false;
                        break;
                    }
                }
            }
            return;
        }

        if self.profile_menu_open || self.tabs.is_empty() {
            return;
        }

        let is_md = self.tabs.get(self.active_tab).is_some_and(Tab::is_markdown);

        if is_md {
            self.process_markdown_keyboard_events(ctx);
            return;
        }

        let (global_mods, now) = ctx.input(|i| (i.modifiers, i.time));

        for event in terminal_events {
            match event {
                // On macOS, `Event::Copy` comes from `Cmd+C` (never `Ctrl+C`).
                // On Windows/Linux, `egui-winit` maps both Ctrl+C and Ctrl+Shift+C to `Event::Copy`,
                // so Ctrl+Shift+C copies selection while plain Ctrl+C sends SIGINT (`\x03`).
                Event::Copy => {
                    if cfg!(target_os = "macos") || global_mods.shift {
                        self.copy_active_selection(ctx);
                    } else if let Some(Tab {
                        content: TabContent::Terminal(term_tab),
                        ..
                    }) = self.tabs.get_mut(self.active_tab)
                    {
                        term_tab.write_to_pty(&[0x03], now);
                    }
                }
                Event::Cut => {
                    if !cfg!(target_os = "macos") && !global_mods.shift {
                        if let Some(Tab {
                            content: TabContent::Terminal(term_tab),
                            ..
                        }) = self.tabs.get_mut(self.active_tab)
                        {
                            term_tab.write_to_pty(&[0x18], now);
                        }
                    }
                }
                Event::Paste(text) => {
                    self.paste_into_active(ctx, Some(&text), now);
                }
                Event::Text(text) => {
                    // Forward printable UTF-8 text (including AltGr on Windows/Linux and Option symbols on macOS),
                    // skipping Ctrl-only control chars and macOS Cmd shortcuts.
                    let ctrl_without_alt = global_mods.ctrl && !global_mods.alt;
                    if !global_mods.mac_cmd
                        && !ctrl_without_alt
                        && !text.is_empty()
                        && !text.chars().all(char::is_control)
                    {
                        if let Some(Tab {
                            content: TabContent::Terminal(term_tab),
                            ..
                        }) = self.tabs.get_mut(self.active_tab)
                        {
                            term_tab.write_to_pty(text.as_bytes(), now);
                        }
                    }
                }
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    if let Some(action) = detect_shortcut(key, modifiers) {
                        self.execute_shortcut(ctx, action, now);
                    } else if let Some(bytes) = key_to_vt_bytes(key, modifiers) {
                        if let Some(Tab {
                            content: TabContent::Terminal(term_tab),
                            ..
                        }) = self.tabs.get_mut(self.active_tab)
                        {
                            term_tab.write_to_pty(&bytes, now);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn terminal_session_snapshots(&self) -> Vec<TabSessionSnapshot> {
        self.tabs
            .iter()
            .filter_map(|tab| match &tab.content {
                TabContent::Terminal(t) => Some(t.session_snapshot(tab.id, false)),
                TabContent::Markdown(_) => None,
            })
            .collect()
    }

    fn agent_target_summaries(&self) -> Vec<AgentTargetSummary> {
        let agents = self.config.effective_agents();
        let snapshots = self.terminal_session_snapshots();
        agents
            .iter()
            .map(|profile| {
                let active = snapshots.iter().any(|snap| {
                    detect_active_agent_id(snap, &agents).as_deref() == Some(profile.id.as_str())
                });
                AgentTargetSummary::from_profile(profile, active)
            })
            .collect()
    }

    fn poll_process_inspector(&mut self, ctx: &egui::Context) {
        let Some(inspector) = &self.proc_inspector else {
            return;
        };

        for (tab_id, info) in inspector.drain_results() {
            if let Some(Tab {
                content: TabContent::Terminal(term_tab),
                ..
            }) = self.tabs.iter_mut().find(|t| t.id == tab_id)
            {
                let has_pending = self.pending_deliveries.iter().any(|d| d.tab_id == tab_id);
                if !info.has_active_child
                    && !has_pending
                    && !term_tab.term.is_alt_screen()
                    && !term_tab.term.bracketed_paste_enabled()
                {
                    term_tab.launched_agent_id = None;
                    term_tab.launched_prompt_gen = None;
                }
                term_tab.process_info = info;
            }
        }

        let now = ctx.input(|i| i.time);
        let interval = if !self.pending_deliveries.is_empty() {
            0.25
        } else {
            1.0
        };
        if now - self.last_proc_poll >= interval {
            let targets: Vec<(u64, u32)> = self
                .tabs
                .iter()
                .filter_map(|tab| match &tab.content {
                    TabContent::Terminal(t) => {
                        let pid = t.pty.as_ref().and_then(PtySession::shell_pid)?;
                        Some((tab.id, pid))
                    }
                    TabContent::Markdown(_) => None,
                })
                .collect();
            if !targets.is_empty() {
                self.last_proc_poll = now;
                let _ = inspector.request_scan(targets);
            }
        }
    }

    /// Route an internal `(agent_id, selected_text)` event from the Markdown viewer to an active
    /// CLI agent PTY session, or open a new terminal tab and launch the agent non-blockingly.
    fn handle_send_to_agent_event(&mut self, ctx: &egui::Context, event: SendToAgentEvent) {
        let now = ctx.input(|i| i.time);
        let agents = self.config.effective_agents();
        let Some(profile) = agents.iter().find(|a| a.id == event.agent_id).cloned() else {
            self.agent_notice = Some((format!("Unknown CLI agent '{}'", event.agent_id), now));
            return;
        };

        let snapshots = self.terminal_session_snapshots();
        let decision = route_send_to_agent(&profile.id, &agents, &snapshots);
        self.last_agent_event = Some(event.clone());

        match decision {
            RouteDecision::InjectIntoExisting { tab_id } => {
                if let Some(tab_idx) = self.tabs.iter().position(|t| t.id == tab_id) {
                    self.active_tab = tab_idx;
                    self.viewport_interaction = ViewportInteractionState::default();

                    if let Some(Tab {
                        content: TabContent::Terminal(term_tab),
                        ..
                    }) = self.tabs.get_mut(tab_idx)
                    {
                        let bracketed = term_tab.term.bracketed_paste_enabled();
                        let bytes = format_agent_prompt_bytes(&event.text, bracketed);
                        term_tab.write_to_pty(&bytes, now);
                        if profile.auto_submit {
                            self.pending_deliveries
                                .push(PendingDelivery::for_submit_after_inject(
                                    tab_id, &profile, event.text, now,
                                ));
                            ctx.request_repaint_after(Duration::from_millis(60));
                        }
                        self.agent_notice = Some((
                            format!("Sent selection to active {} session", profile.label),
                            now,
                        ));
                    }
                }
            }
            RouteDecision::SpawnNewSession => {
                let cwd = event
                    .source_file
                    .as_deref()
                    .and_then(Path::parent)
                    .filter(|p| p.is_dir())
                    .map(Path::to_path_buf);
                let shell_profile = self.default_profile.clone();
                let new_tab_id = self.open_terminal_tab(ctx, shell_profile, cwd.as_deref());
                let (initial_prompt_gen, initial_output_bytes) = self
                    .tabs
                    .iter()
                    .find(|t| t.id == new_tab_id)
                    .and_then(|t| match &t.content {
                        TabContent::Terminal(tt) => {
                            Some((tt.term.prompt_generation(), tt.output_bytes_total))
                        }
                        TabContent::Markdown(_) => None,
                    })
                    .unwrap_or((0, 0));

                self.pending_deliveries.push(PendingDelivery::for_new_tab(
                    new_tab_id,
                    &profile,
                    event.text,
                    now,
                    initial_prompt_gen,
                    initial_output_bytes,
                ));
                self.agent_notice = Some((
                    format!("Starting {} and delivering selection…", profile.label),
                    now,
                ));
                ctx.request_repaint_after(Duration::from_millis(60));
            }
        }
    }

    /// Advance all non-blocking prompt deliveries (shell ready -> agent launch -> payload -> Enter).
    fn advance_pending_deliveries(&mut self, ctx: &egui::Context) {
        if self.pending_deliveries.is_empty() {
            return;
        }
        let now = ctx.input(|i| i.time);
        let agents = self.config.effective_agents();
        let mut remaining = Vec::with_capacity(self.pending_deliveries.len());
        let mut trigger_proc_scan = false;

        for mut delivery in std::mem::take(&mut self.pending_deliveries) {
            let Some(profile) = agents.iter().find(|a| a.id == delivery.agent_id).cloned() else {
                continue;
            };
            let Some((snapshot, shell_kind)) = self
                .tabs
                .iter()
                .find(|t| t.id == delivery.tab_id)
                .and_then(|t| match &t.content {
                    TabContent::Terminal(tt) => {
                        Some((tt.session_snapshot(t.id, true), tt.profile.kind))
                    }
                    TabContent::Markdown(_) => None,
                })
            else {
                continue;
            };

            match delivery.advance(now, &snapshot, &profile, shell_kind) {
                DeliveryStep::Wait => {
                    remaining.push(delivery);
                }
                DeliveryStep::SendLaunchCommand(cmd) => {
                    if let Some(Tab {
                        content: TabContent::Terminal(term_tab),
                        ..
                    }) = self.tabs.iter_mut().find(|t| t.id == delivery.tab_id)
                    {
                        term_tab.launched_agent_id = Some(delivery.agent_id.clone());
                        term_tab.launched_prompt_gen = Some(term_tab.term.prompt_generation());
                        term_tab.write_to_pty(cmd.as_bytes(), now);
                    }
                    trigger_proc_scan = true;
                    remaining.push(delivery);
                }
                DeliveryStep::SendPayload { text, auto_submit } => {
                    if let Some(Tab {
                        content: TabContent::Terminal(term_tab),
                        ..
                    }) = self.tabs.iter_mut().find(|t| t.id == delivery.tab_id)
                    {
                        let bracketed = term_tab.term.bracketed_paste_enabled();
                        let bytes = format_agent_prompt_bytes(&text, bracketed);
                        term_tab.write_to_pty(&bytes, now);
                    }
                    if auto_submit {
                        remaining.push(delivery);
                    } else {
                        self.agent_notice = Some((
                            format!("Inserted selection into {}", delivery.agent_label),
                            now,
                        ));
                    }
                }
                DeliveryStep::SendSubmitEnter => {
                    if let Some(Tab {
                        content: TabContent::Terminal(term_tab),
                        ..
                    }) = self.tabs.iter_mut().find(|t| t.id == delivery.tab_id)
                    {
                        term_tab.write_to_pty(b"\r", now);
                    }
                    self.agent_notice =
                        Some((format!("Sent selection to {}", delivery.agent_label), now));
                }
                DeliveryStep::Completed => {}
                DeliveryStep::Failed(err) => {
                    self.agent_notice = Some((err, now));
                }
            }
        }

        self.pending_deliveries = remaining;
        if trigger_proc_scan {
            self.last_proc_poll = -10.0;
        }
        if !self.pending_deliveries.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
    }

    fn process_markdown_keyboard_events(&mut self, ctx: &egui::Context) {
        let typing_in_widget = ctx.wants_keyboard_input();
        let (events, now) = ctx.input(|i| (i.events.clone(), i.time));
        let agent_targets = self.agent_target_summaries();
        let mut emitted_agent_event: Option<SendToAgentEvent> = None;

        for event in events {
            let Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                continue;
            };

            let primary_mod = if cfg!(target_os = "macos") {
                modifiers.mac_cmd && !modifiers.ctrl && !modifiers.alt
            } else {
                (modifiers.ctrl || modifiers.command) && !modifiers.alt
            };

            // App-wide shortcuts (skip Copy/Paste so egui TextEdit/Label selection copy works natively!)
            if let Some(action) = detect_shortcut(key, modifiers) {
                if !matches!(action, ShortcutAction::Copy | ShortcutAction::Paste) {
                    self.execute_shortcut(ctx, action, now);
                    if self.tabs.is_empty() {
                        return;
                    }
                    continue;
                }
            }

            // Plain Ctrl+W closes Markdown tab cleanly on Windows/Linux (no shell readline conflict)
            if primary_mod && !modifiers.shift && key == Key::W {
                let idx = self.active_tab;
                self.close_tab(ctx, idx);
                return;
            }

            let Some(Tab {
                content: TabContent::Markdown(md),
                ..
            }) = self.tabs.get_mut(self.active_tab)
            else {
                continue;
            };

            // When the "Send to CLI Agent" quick-picker is open, intercept navigation & selection keys.
            if md.is_agent_menu_open() {
                match key {
                    Key::Escape => md.close_agent_menu(),
                    Key::ArrowDown | Key::J => {
                        md.move_agent_menu_highlight(1, agent_targets.len());
                    }
                    Key::ArrowUp | Key::K => {
                        md.move_agent_menu_highlight(-1, agent_targets.len());
                    }
                    Key::Enter => {
                        if let Some(ev) = md.confirm_agent_menu_index(None, &agent_targets) {
                            emitted_agent_event = Some(ev);
                        }
                    }
                    Key::Num1 => {
                        emitted_agent_event = md.confirm_agent_menu_index(Some(0), &agent_targets);
                    }
                    Key::Num2 => {
                        emitted_agent_event = md.confirm_agent_menu_index(Some(1), &agent_targets);
                    }
                    Key::Num3 => {
                        emitted_agent_event = md.confirm_agent_menu_index(Some(2), &agent_targets);
                    }
                    Key::Num4 => {
                        emitted_agent_event = md.confirm_agent_menu_index(Some(3), &agent_targets);
                    }
                    Key::Num5 => {
                        emitted_agent_event = md.confirm_agent_menu_index(Some(4), &agent_targets);
                    }
                    Key::Num6 => {
                        emitted_agent_event = md.confirm_agent_menu_index(Some(5), &agent_targets);
                    }
                    Key::Num7 => {
                        emitted_agent_event = md.confirm_agent_menu_index(Some(6), &agent_targets);
                    }
                    Key::Num8 => {
                        emitted_agent_event = md.confirm_agent_menu_index(Some(7), &agent_targets);
                    }
                    Key::Num9 => {
                        emitted_agent_event = md.confirm_agent_menu_index(Some(8), &agent_targets);
                    }
                    _ => {}
                }
                continue;
            }

            // Ctrl+Shift+E / Cmd+Shift+E opens the "Send to CLI Agent" quick-picker for active selection.
            if !typing_in_widget && primary_mod && modifiers.shift && key == Key::E {
                if md.has_selection() {
                    md.open_agent_menu(None);
                } else {
                    md.set_status_notice("Select text first to send to a CLI agent", now);
                }
                continue;
            }

            if primary_mod && key == Key::F {
                md.open_search();
                continue;
            }
            if !typing_in_widget && primary_mod && !modifiers.shift && key == Key::A {
                md.select_all();
                continue;
            }
            if (primary_mod && key == Key::R) || key == Key::F5 {
                if self.md_loader.is_some() {
                    md.request_reload(now, true);
                } else {
                    md.reload_from_disk(now, true);
                }
                continue;
            }
            if key == Key::Escape {
                if md.search_open {
                    md.close_search();
                    continue;
                }
                if md.has_selection() {
                    md.clear_selection();
                    continue;
                }
            }

            // Reader navigation keys when not typing inside the search field
            if !typing_in_widget && !modifiers.ctrl && !modifiers.mac_cmd && !modifiers.alt {
                match key {
                    Key::PageDown | Key::Space => md.queue_scroll_delta(380.0),
                    Key::PageUp => md.queue_scroll_delta(-380.0),
                    Key::ArrowDown | Key::J => md.queue_scroll_delta(64.0),
                    Key::ArrowUp | Key::K => md.queue_scroll_delta(-64.0),
                    Key::Home => md.scroll_home(),
                    Key::End => md.scroll_end(),
                    _ => {}
                }
            }
        }

        if let Some(ev) = emitted_agent_event {
            self.handle_send_to_agent_event(ctx, ev);
        }
    }
}

impl Drop for DaxApp {
    fn drop(&mut self) {
        self.shutdown_all_ptys();
    }
}

impl eframe::App for DaxApp {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shutdown_all_ptys();
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if use_transparent_window_surface() {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            color32(theme::BG_MAIN).to_normalized_gamma_f32()
        }
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if !self.settings_open
            && !self.profile_menu_open
            && self
                .tabs
                .get(self.active_tab)
                .is_some_and(|tab| !tab.is_markdown())
        {
            // egui uses Tab for focus traversal and Enter/Space to click focused buttons.
            // Route those keys through the terminal's keyboard handler before egui sees them.
            self.terminal_keyboard_events
                .extend(raw_input.events.extract_if(.., |event| {
                    matches!(
                        event,
                        Event::Key { .. }
                            | Event::Text(_)
                            | Event::Copy
                            | Event::Cut
                            | Event::Paste(_)
                    )
                }));
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.update_ui(ctx);
    }
}

impl DaxApp {
    fn update_ui(&mut self, ctx: &egui::Context) {
        // 1. Drain IPC requests, file picker results, dropped files, PTY output, process scans, and MD watchers
        self.poll_ipc_and_picker(ctx);
        self.handle_dropped_files(ctx);
        self.poll_ptys(ctx);
        if self.tabs.is_empty() {
            return;
        }
        self.poll_process_inspector(ctx);
        self.advance_pending_deliveries(ctx);
        self.poll_markdown_watchers(ctx);

        let (is_maximized, is_fullscreen) = ctx.input(|i| {
            (
                i.viewport().maximized.unwrap_or(false),
                i.viewport().fullscreen.unwrap_or(false),
            )
        });
        let transparent_surface = use_transparent_window_surface();
        let corner_radius: u8 = if !transparent_surface || is_maximized || is_fullscreen {
            0
        } else {
            12
        };

        // 2. Borderless window edge resizing
        let edge_resize_started = handle_window_edge_resize(ctx, is_maximized || is_fullscreen);

        // 3. Process keyboard shortcuts and VT/reader input
        self.process_keyboard_events(ctx);
        if self.tabs.is_empty() {
            return;
        }

        // 4. Integrated dark titlebar & tabs (38px tall)
        let tab_titles: Vec<String> = self.tabs.iter().map(Tab::display_title).collect();
        let tab_headers: Vec<TabHeader<'_>> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(idx, tab)| TabHeader {
                id: tab.id,
                icon: tab.icon(),
                title: tab_titles[idx].as_str(),
                active: idx == self.active_tab,
            })
            .collect();

        let mut titlebar_actions = titlebar::TitlebarActions::default();
        egui::TopBottomPanel::top("dax_titlebar")
            .exact_height(TITLEBAR_HEIGHT)
            .frame(
                egui::Frame::NONE
                    .fill(Color32::TRANSPARENT)
                    .inner_margin(Margin::ZERO),
            )
            .show(ctx, |ui| {
                titlebar_actions = show_titlebar(
                    ctx,
                    ui,
                    &tab_headers,
                    &self.profiles,
                    self.default_profile.kind,
                    &mut self.profile_menu_open,
                    self.settings_open,
                    is_maximized,
                    corner_radius,
                );
            });

        if titlebar_actions.open_settings {
            self.toggle_settings();
        }
        if titlebar_actions.open_markdown {
            self.trigger_open_file_dialog(ctx);
        }
        if let Some(idx) = titlebar_actions.activate_tab {
            if idx < self.tabs.len() {
                self.active_tab = idx;
                self.viewport_interaction = ViewportInteractionState::default();
            }
        }
        if let Some(idx) = titlebar_actions.close_tab {
            self.close_tab(ctx, idx);
            if self.tabs.is_empty() {
                return;
            }
        }
        if titlebar_actions.new_tab_default {
            let profile = self.default_profile.clone();
            self.open_terminal_tab(ctx, profile, None);
        } else if let Some(profile) = titlebar_actions.new_tab_profile {
            self.open_terminal_tab(ctx, profile, None);
        }

        // 5. Active tab viewport (Terminal or Markdown viewer)
        let allow_pointer = !edge_resize_started && !self.profile_menu_open && !self.settings_open;
        let mut paste_requested = false;
        let mut resized_terminal_dims: Option<(usize, usize)> = None;
        let mut md_actions = markdown_view::MarkdownViewActions::default();
        let agent_targets = self.agent_target_summaries();

        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(Color32::TRANSPARENT)
                    .inner_margin(Margin::ZERO),
            )
            .show(ctx, |ui| {
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    match &mut tab.content {
                        TabContent::Terminal(term_tab) => {
                            let view_out = show_terminal_view(
                                ctx,
                                ui,
                                &mut term_tab.term,
                                term_tab.spawn_error.as_deref(),
                                self.font_size,
                                term_tab.last_input_time,
                                &mut self.viewport_interaction,
                                allow_pointer,
                                corner_radius,
                            );

                            if let Some((cols, rows)) = view_out.resized_to {
                                resized_terminal_dims = Some((cols, rows));
                                if let Some(pty) = &mut term_tab.pty {
                                    let _ = pty.resize(cols as u16, rows as u16);
                                }
                            }
                            paste_requested = view_out.paste_requested;
                        }
                        TabContent::Markdown(md_state) => {
                            md_actions = show_markdown_view(
                                ctx,
                                ui,
                                tab.id,
                                md_state,
                                &agent_targets,
                                self.font_size,
                                corner_radius,
                            );
                        }
                    }
                }
            });

        // Keep inactive terminal tabs synchronized with the current viewport dimensions.
        if let Some((cols, rows)) = resized_terminal_dims {
            for (idx, tab) in self.tabs.iter_mut().enumerate() {
                if idx == self.active_tab {
                    continue;
                }
                if let TabContent::Terminal(term_tab) = &mut tab.content {
                    if term_tab.term.cols() != cols || term_tab.term.rows() != rows {
                        term_tab.term.resize(cols, rows);
                        if let Some(pty) = &mut term_tab.pty {
                            let _ = pty.resize(cols as u16, rows as u16);
                        }
                    }
                }
            }
        }

        if paste_requested {
            let now = ctx.input(|i| i.time);
            self.paste_into_active(ctx, None, now);
        }
        if md_actions.open_file_dialog {
            self.trigger_open_file_dialog(ctx);
        }
        if let Some(path) = md_actions.open_markdown_new_tab {
            self.open_markdown_tab(ctx, &path);
        }
        if let Some(dir) = md_actions.open_terminal_in_dir {
            let profile = self.default_profile.clone();
            self.open_terminal_tab(ctx, profile, Some(&dir));
        }
        if let Some(event) = md_actions.send_to_agent {
            self.handle_send_to_agent_event(ctx, event);
        }

        // 6. Drag-and-drop overlay when hovering files over window
        self.show_drop_hover_overlay(ctx, corner_radius);

        // 7. Settings modal overlay (when open)
        if self.settings_open {
            let settings_actions = show_settings_modal(
                ctx,
                &self.profiles,
                self.config.default_shell,
                self.default_profile.kind,
                &self.config_path,
                self.settings_status.as_ref(),
                corner_radius,
            );
            if let Some(choice) = settings_actions.set_default_shell {
                self.set_default_shell(choice);
            }
            if settings_actions.open_new_tab {
                let profile = self.default_profile.clone();
                self.open_terminal_tab(ctx, profile, None);
            }
            if settings_actions.close {
                self.settings_open = false;
            }
        }

        // 7b. Interactive delivery status bar (for Trust Folder pause / queued prompt) or transient toast
        let active_tab_id = self.tabs.get(self.active_tab).map(|t| t.id);
        let active_pending = active_tab_id.and_then(|tid| {
            self.pending_deliveries
                .iter()
                .position(|d| {
                    d.tab_id == tid && !matches!(d.phase, DeliveryPhase::WaitingForSubmit { .. })
                })
                .map(|idx| {
                    let d = &self.pending_deliveries[idx];
                    (
                        idx,
                        d.tab_id,
                        d.agent_label.clone(),
                        d.is_waiting_for_confirmation(),
                    )
                })
        });

        if let Some((delivery_idx, tab_id, label, waiting_confirm)) = active_pending {
            let mut force_send = false;
            let mut cancel_delivery = false;
            let status_text = if waiting_confirm {
                format!("Confirm Trust Folder in {label} — prompt queued")
            } else {
                format!("Starting {label} — prompt queued…")
            };
            let border_col = if waiting_confirm {
                color32(theme::ANSI_16[3])
            } else {
                color32(theme::DAX_ACCENT_BLUE)
            };

            egui::Area::new(Id::new("dax_agent_pending_bar"))
                .order(Order::Foreground)
                .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-18.0, -16.0))
                .show(ctx, |ui| {
                    egui::Frame::NONE
                        .fill(color32(theme::BG_TITLEBAR))
                        .stroke(Stroke::new(1.0_f32, border_col))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.label(
                                    egui::RichText::new(status_text)
                                        .font(egui::FontId::new(12.0, FontFamily::Proportional))
                                        .color(color32(theme::FG_DEFAULT)),
                                );
                                let send_btn = egui::Button::new(
                                    egui::RichText::new("Send now")
                                        .font(egui::FontId::new(11.5, FontFamily::Proportional))
                                        .color(color32(theme::TEXT_ON_ACCENT)),
                                )
                                .fill(color32(theme::DAX_ACCENT_BLUE))
                                .corner_radius(CornerRadius::same(5));
                                if ui.add(send_btn).clicked() {
                                    force_send = true;
                                }
                                let cancel_btn = egui::Button::new(
                                    egui::RichText::new("Cancel")
                                        .font(egui::FontId::new(11.5, FontFamily::Proportional))
                                        .color(color32(theme::FG_MUTED)),
                                )
                                .fill(color32(theme::BG_TAB_ACTIVE))
                                .corner_radius(CornerRadius::same(5));
                                if ui.add(cancel_btn).clicked() {
                                    cancel_delivery = true;
                                }
                            });
                        });
                });

            let now = ctx.input(|i| i.time);
            if cancel_delivery {
                if delivery_idx < self.pending_deliveries.len() {
                    self.pending_deliveries.remove(delivery_idx);
                }
                self.agent_notice = Some((format!("Canceled queued prompt for {label}"), now));
            } else if force_send && delivery_idx < self.pending_deliveries.len() {
                let step = self.pending_deliveries[delivery_idx].force_send_now(now);
                if let DeliveryStep::SendPayload { text, auto_submit } = step {
                    if let Some(Tab {
                        content: TabContent::Terminal(term_tab),
                        ..
                    }) = self.tabs.iter_mut().find(|t| t.id == tab_id)
                    {
                        let bracketed = term_tab.term.bracketed_paste_enabled();
                        let bytes = format_agent_prompt_bytes(&text, bracketed);
                        term_tab.write_to_pty(&bytes, now);
                    }
                    if !auto_submit {
                        self.pending_deliveries.remove(delivery_idx);
                        self.agent_notice = Some((format!("Inserted selection into {label}"), now));
                    } else {
                        ctx.request_repaint_after(Duration::from_millis(60));
                    }
                }
            }
        } else if let Some((msg, ts)) = self.agent_notice.clone() {
            let now = ctx.input(|i| i.time);
            let remaining = 4.0 - (now - ts);
            if remaining <= 0.0 {
                self.agent_notice = None;
            } else {
                ctx.request_repaint_after(Duration::from_secs_f64(remaining));
                egui::Area::new(Id::new("dax_agent_toast"))
                    .order(Order::Foreground)
                    .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-18.0, -16.0))
                    .show(ctx, |ui| {
                        egui::Frame::NONE
                            .fill(color32(theme::BG_TAB_ACTIVE))
                            .stroke(Stroke::new(1.0_f32, color32(theme::DAX_ACCENT_BLUE)))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(12, 7))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(msg)
                                        .font(egui::FontId::new(12.0, FontFamily::Proportional))
                                        .color(color32(theme::FG_DEFAULT)),
                                );
                            });
                    });
            }
        }

        // 8. Subtle 1px outer border on unmaximized borderless window (Windows uses DWM border)
        if !cfg!(windows) && !is_maximized && !is_fullscreen {
            let fg_painter = ctx.layer_painter(LayerId::new(
                Order::Foreground,
                Id::new("dax_window_border"),
            ));
            fg_painter.rect_stroke(
                ctx.screen_rect(),
                CornerRadius::same(corner_radius),
                Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
                StrokeKind::Inside,
            );
        }
    }
}

const DEFERRED_FONTS_DATA_ID: &str = "dax_deferred_markdown_fonts";

#[derive(Clone)]
struct DeferredMarkdownFonts {
    fonts: FontDefinitions,
    ui_font_path: Option<PathBuf>,
}

#[cfg(windows)]
fn win_fonts_dir() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("Fonts")
}

fn markdown_bold_candidates() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let dir = win_fonts_dir();
        ["segoeuib.ttf", "arialbd.ttf"]
            .iter()
            .map(|f| dir.join(f))
            .collect()
    }
    #[cfg(target_os = "macos")]
    {
        [
            "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
            "/System/Library/Fonts/SFNS.ttf",
        ]
        .iter()
        .map(PathBuf::from)
        .collect()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        [
            // DejaVu Sans Bold (Debian/Ubuntu, Arch, Fedora/RHEL, openSUSE)
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/truetype/DejaVuSans-Bold.ttf",
            // Liberation Sans Bold (Debian/Ubuntu, Fedora/RHEL, Arch, openSUSE)
            "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
            "/usr/share/fonts/liberation-sans/LiberationSans-Bold.ttf",
            "/usr/share/fonts/liberation/LiberationSans-Bold.ttf",
            "/usr/share/fonts/truetype/LiberationSans-Bold.ttf",
            // Noto Sans Bold (Debian/Ubuntu, Arch, Fedora/RHEL, openSUSE)
            "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
            "/usr/share/fonts/noto/NotoSans-Bold.ttf",
            "/usr/share/fonts/google-noto/NotoSans-Bold.ttf",
            "/usr/share/fonts/truetype/NotoSans-Bold.ttf",
            // Cantarell / Ubuntu Bold
            "/usr/share/fonts/cantarell/Cantarell-Bold.otf",
            "/usr/share/fonts/opentype/cantarell/Cantarell-Bold.otf",
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-B.ttf",
        ]
        .iter()
        .map(PathBuf::from)
        .collect()
    }
}

fn markdown_italic_candidates() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let dir = win_fonts_dir();
        ["segoeuii.ttf", "ariali.ttf"]
            .iter()
            .map(|f| dir.join(f))
            .collect()
    }
    #[cfg(target_os = "macos")]
    {
        [
            "/System/Library/Fonts/Supplemental/Arial Italic.ttf",
            "/System/Library/Fonts/SFNS.ttf",
        ]
        .iter()
        .map(PathBuf::from)
        .collect()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        [
            // DejaVu Sans Oblique (Debian/Ubuntu, Arch, Fedora/RHEL, openSUSE)
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Oblique.ttf",
            "/usr/share/fonts/TTF/DejaVuSans-Oblique.ttf",
            "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans-Oblique.ttf",
            "/usr/share/fonts/truetype/DejaVuSans-Oblique.ttf",
            // Liberation Sans Italic (Debian/Ubuntu, Fedora/RHEL, Arch, openSUSE)
            "/usr/share/fonts/truetype/liberation/LiberationSans-Italic.ttf",
            "/usr/share/fonts/liberation-sans/LiberationSans-Italic.ttf",
            "/usr/share/fonts/liberation/LiberationSans-Italic.ttf",
            "/usr/share/fonts/truetype/LiberationSans-Italic.ttf",
            // Noto Sans Italic (Debian/Ubuntu, Arch, Fedora/RHEL, openSUSE)
            "/usr/share/fonts/truetype/noto/NotoSans-Italic.ttf",
            "/usr/share/fonts/noto/NotoSans-Italic.ttf",
            "/usr/share/fonts/google-noto/NotoSans-Italic.ttf",
            "/usr/share/fonts/truetype/NotoSans-Italic.ttf",
            // Ubuntu Italic
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-RI.ttf",
        ]
        .iter()
        .map(PathBuf::from)
        .collect()
    }
}

/// Load crisp OS system monospace and proportional base fonts with graceful fallback.
/// Markdown-only bold and italic font files are deferred until the first Markdown tab opens,
/// while `dax_bold` and `dax_italic` families are pre-registered against proportional fallbacks
/// so all `egui` font families resolve on the first frame.
fn configure_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    #[cfg(windows)]
    let win_dir = win_fonts_dir();

    #[cfg(windows)]
    let mono_candidates: Vec<PathBuf> = ["CascadiaMono.ttf", "CascadiaCode.ttf", "consola.ttf"]
        .iter()
        .map(|f| win_dir.join(f))
        .collect();
    #[cfg(target_os = "macos")]
    let mono_candidates: &[&str] = &[
        "/System/Library/Fonts/SFNSMono.ttf",
        "/System/Library/Fonts/Monaco.ttf",
        "/System/Library/Fonts/Supplemental/Andale Mono.ttf",
        "/System/Library/Fonts/Supplemental/Courier New.ttf",
    ];
    #[cfg(all(unix, not(target_os = "macos")))]
    let mono_candidates: &[&str] = &[
        // JetBrains Mono (Debian/Ubuntu, Arch, Fedora/RHEL, openSUSE)
        "/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Regular.ttf",
        "/usr/share/fonts/TTF/JetBrainsMono-Regular.ttf",
        "/usr/share/fonts/jetbrains-mono-fonts/JetBrainsMono-Regular.ttf",
        "/usr/share/fonts/jetbrains-mono/JetBrainsMono-Regular.ttf",
        // DejaVu Sans Mono (Debian/Ubuntu, Arch, Fedora/RHEL, openSUSE)
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
        "/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf",
        "/usr/share/fonts/truetype/DejaVuSansMono.ttf",
        // Liberation Mono (Debian/Ubuntu, Fedora/RHEL, Arch, openSUSE)
        "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
        "/usr/share/fonts/liberation-mono/LiberationMono-Regular.ttf",
        "/usr/share/fonts/liberation/LiberationMono-Regular.ttf",
        "/usr/share/fonts/truetype/LiberationMono-Regular.ttf",
        // Noto Sans Mono (Debian/Ubuntu, Arch, Fedora/RHEL, openSUSE)
        "/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf",
        "/usr/share/fonts/noto/NotoSansMono-Regular.ttf",
        "/usr/share/fonts/google-noto/NotoSansMono-Regular.ttf",
        "/usr/share/fonts/truetype/NotoSansMono-Regular.ttf",
        // Ubuntu Mono (Ubuntu/Debian)
        "/usr/share/fonts/truetype/ubuntu/UbuntuMono-R.ttf",
    ];

    for path in mono_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("dax_mono".to_owned(), Arc::new(FontData::from_owned(bytes)));
            if let Some(family) = fonts.families.get_mut(&FontFamily::Monospace) {
                family.insert(0, "dax_mono".to_owned());
            }
            break;
        }
    }

    #[cfg(windows)]
    let ui_candidates: Vec<PathBuf> = vec![win_dir.join("segoeui.ttf")];
    #[cfg(target_os = "macos")]
    let ui_candidates: Vec<PathBuf> = [
        "/System/Library/Fonts/SFNS.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    #[cfg(all(unix, not(target_os = "macos")))]
    let ui_candidates: Vec<PathBuf> = [
        // DejaVu Sans (Debian/Ubuntu, Arch, Fedora/RHEL, openSUSE)
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/DejaVuSans.ttf",
        // Liberation Sans (Debian/Ubuntu, Fedora/RHEL, Arch, openSUSE)
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/liberation-sans/LiberationSans-Regular.ttf",
        "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/truetype/LiberationSans-Regular.ttf",
        // Noto Sans (Debian/Ubuntu, Arch, Fedora/RHEL, openSUSE)
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/NotoSans-Regular.ttf",
        // Cantarell / Ubuntu (GNOME/Fedora/Arch/Ubuntu)
        "/usr/share/fonts/cantarell/Cantarell-Regular.otf",
        "/usr/share/fonts/opentype/cantarell/Cantarell-Regular.otf",
        "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();

    let mut ui_font_path: Option<PathBuf> = None;
    for path in ui_candidates {
        if let Ok(bytes) = std::fs::read(&path) {
            fonts
                .font_data
                .insert("dax_ui".to_owned(), Arc::new(FontData::from_owned(bytes)));
            if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
                family.insert(0, "dax_ui".to_owned());
            }
            ui_font_path = Some(path);
            break;
        }
    }

    let prop_fallbacks = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    fonts
        .families
        .insert(FontFamily::Name("dax_bold".into()), prop_fallbacks.clone());
    fonts
        .families
        .insert(FontFamily::Name("dax_italic".into()), prop_fallbacks);

    ctx.data_mut(|d| {
        d.insert_temp(
            Id::new(DEFERRED_FONTS_DATA_ID),
            DeferredMarkdownFonts {
                fonts: fonts.clone(),
                ui_font_path,
            },
        );
    });
    ctx.set_fonts(fonts);
}

/// Load a Markdown font variant (`dax_ui_bold` / `dax_ui_italic`), skipping disk reads
/// when the winning candidate matches an already-loaded base font file.
fn load_markdown_variant_font(
    fonts: &mut FontDefinitions,
    family_name: &str,
    data_key: &str,
    candidates: &[PathBuf],
    reusable: &[(Option<&PathBuf>, &str)],
) -> Option<PathBuf> {
    let family_key = FontFamily::Name(family_name.into());
    for path in candidates {
        if let Some((_, existing_key)) = reusable
            .iter()
            .find(|(existing_path, _)| *existing_path == Some(path))
        {
            if let Some(chain) = fonts.families.get_mut(&family_key) {
                if chain.first().map(String::as_str) != Some(*existing_key) {
                    chain.insert(0, (*existing_key).to_owned());
                }
            }
            return Some(path.clone());
        }
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert(data_key.to_owned(), Arc::new(FontData::from_owned(bytes)));
            if let Some(chain) = fonts.families.get_mut(&family_key) {
                chain.insert(0, data_key.to_owned());
            }
            return Some(path.clone());
        }
    }
    None
}

/// Lazily register bold and italic Markdown fonts once per `egui::Context`.
fn ensure_markdown_fonts(ctx: &egui::Context) {
    let Some(mut state) =
        ctx.data_mut(|d| d.get_temp::<DeferredMarkdownFonts>(Id::new(DEFERRED_FONTS_DATA_ID)))
    else {
        return;
    };
    ctx.data_mut(|d| d.remove::<DeferredMarkdownFonts>(Id::new(DEFERRED_FONTS_DATA_ID)));

    let bold_path = load_markdown_variant_font(
        &mut state.fonts,
        "dax_bold",
        "dax_ui_bold",
        &markdown_bold_candidates(),
        &[(state.ui_font_path.as_ref(), "dax_ui")],
    );
    load_markdown_variant_font(
        &mut state.fonts,
        "dax_italic",
        "dax_ui_italic",
        &markdown_italic_candidates(),
        &[
            (state.ui_font_path.as_ref(), "dax_ui"),
            (bold_path.as_ref(), "dax_ui_bold"),
        ],
    );

    ctx.set_fonts(state.fonts);
}

fn configure_visuals(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.window_fill = color32(theme::BG_MAIN);
    visuals.extreme_bg_color = color32(theme::BG_TITLEBAR);
    visuals.override_text_color = Some(color32(theme::FG_DEFAULT));
    ctx.set_visuals(visuals);
}

/// Safely quote a local path dropped onto a terminal tab according to the active shell.
/// Strips control characters (such as `\r`, `\n`, `\0`, `ESC`) so dropped filenames can never
/// inject commands or break out of quoting.
fn quote_dropped_path_for_shell(path: &Path, kind: ShellKind) -> String {
    let sanitized: String = path
        .to_string_lossy()
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let is_safe_unquoted = |c: char| match kind {
        ShellKind::PowerShell | ShellKind::Cmd => {
            c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | ':' | '\\')
        }
        ShellKind::GitBash | ShellKind::Bash | ShellKind::Zsh | ShellKind::Fish => {
            c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | ':')
        }
    };
    let needs_quotes = sanitized.is_empty() || !sanitized.chars().all(is_safe_unquoted);
    if !needs_quotes {
        return sanitized;
    }
    match kind {
        ShellKind::PowerShell => format!("'{}'", sanitized.replace('\'', "''")),
        ShellKind::Cmd => {
            // Double quotes in cmd.exe do not prevent `%VAR%` expansion; strip `"` and double `%`.
            let safe = sanitized.replace('"', "").replace('%', "%%");
            format!("\"{safe}\"")
        }
        ShellKind::GitBash | ShellKind::Bash | ShellKind::Zsh | ShellKind::Fish => {
            format!("'{}'", sanitized.replace('\'', "'\\''"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::App;

    #[test]
    fn terminal_typing_does_not_activate_focused_titlebar_buttons() {
        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        let profile = ShellProfile {
            kind: ShellKind::PowerShell,
            name: "Test shell".to_owned(),
            executable: String::new(),
            args: Vec::new(),
            available: false,
        };
        let mut app = DaxApp {
            config: AppConfig::default(),
            config_path: PathBuf::new(),
            profiles: Vec::new(),
            default_profile: profile.clone(),
            tabs: vec![Tab {
                id: 1,
                content: TabContent::Terminal(Box::new(TerminalTab {
                    profile,
                    pty: None,
                    term: TerminalState::new(INITIAL_COLS, INITIAL_ROWS),
                    spawn_error: None,
                    last_input_time: 0.0,
                    default_user: "test".to_owned(),
                    launched_agent_id: None,
                    launched_prompt_gen: None,
                    process_info: TabProcessInfo::default(),
                    last_output_at: None,
                    output_bytes_total: 0,
                })),
            }],
            active_tab: 0,
            next_tab_id: 2,
            font_size: DEFAULT_FONT_SIZE,
            profile_menu_open: false,
            settings_open: false,
            settings_status: None,
            terminal_keyboard_events: Vec::new(),
            viewport_interaction: ViewportInteractionState::default(),
            default_user: "test".to_owned(),
            ipc: None,
            git_lookup_tx: None,
            git_lookup_rx: None,
            md_loader: None,
            proc_inspector: None,
            last_proc_poll: 0.0,
            pending_deliveries: Vec::new(),
            agent_notice: None,
            last_agent_event: None,
            pending_reapers: Vec::new(),
            #[cfg(not(target_os = "macos"))]
            file_picker_rx: None,
        };

        let run_frame = |app: &mut DaxApp, events| {
            let mut input = egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1120.0, 680.0),
                )),
                time: Some(1.0),
                ..Default::default()
            };
            app.raw_input_hook(&ctx, &mut input);
            ctx.run(input, |ctx| app.update_ui(ctx))
        };
        let key_press = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = run_frame(&mut app, vec![]);
        for id in [
            Id::new("dax_new_tab_btn"),
            Id::new(("dax_tab_close", 1_u64)),
            Id::new("dax_win_close"),
        ] {
            for key in [Key::Space, Key::Enter] {
                assert!(ctx.read_response(id).is_some());
                if let TabContent::Terminal(tab) = &mut app.tabs[0].content {
                    tab.last_input_time = 0.0;
                }
                ctx.memory_mut(|mem| mem.request_focus(id));
                let output = run_frame(
                    &mut app,
                    vec![Event::Text("cd Downloads".to_owned()), key_press(key)],
                );
                assert_eq!(app.tabs.len(), 1, "{key:?} activated button {id:?}");
                assert!(output
                    .viewport_output
                    .values()
                    .all(|viewport| { !viewport.commands.contains(&ViewportCommand::Close) }));
                let TabContent::Terminal(tab) = &app.tabs[0].content else {
                    panic!("Expected a terminal tab");
                };
                assert!(tab.last_input_time > 0.0);
            }
        }

        let add_tab = Id::new("dax_new_tab_btn");
        ctx.memory_mut(|mem| mem.request_focus(add_tab));
        let _ = run_frame(&mut app, vec![key_press(Key::Tab)]);
        assert_eq!(ctx.memory(|mem| mem.focused()), Some(add_tab));

        let pos = ctx.read_response(add_tab).unwrap().rect.center();
        for pressed in [true, false] {
            let _ = run_frame(
                &mut app,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        assert_eq!(app.tabs.len(), 2);

        let close_modifiers = if cfg!(target_os = "macos") {
            egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND
        } else {
            egui::Modifiers::CTRL | egui::Modifiers::SHIFT | egui::Modifiers::COMMAND
        };
        let _ = run_frame(
            &mut app,
            vec![Event::Key {
                key: Key::W,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: close_modifiers,
            }],
        );
        assert_eq!(app.tabs.len(), 1);
    }

    #[test]
    fn quote_dropped_path_handles_spaces_and_quotes_per_shell() {
        let simple = Path::new(r"C:\dev\file.txt");
        assert_eq!(
            quote_dropped_path_for_shell(simple, ShellKind::PowerShell),
            r"C:\dev\file.txt"
        );

        let spaced = Path::new(r"C:\My Docs\o'brien.txt");
        assert_eq!(
            quote_dropped_path_for_shell(spaced, ShellKind::PowerShell),
            r"'C:\My Docs\o''brien.txt'"
        );
        assert_eq!(
            quote_dropped_path_for_shell(spaced, ShellKind::Cmd),
            r#""C:\My Docs\o'brien.txt""#
        );
        assert_eq!(
            quote_dropped_path_for_shell(spaced, ShellKind::Bash),
            r"'C:\My Docs\o'\''brien.txt'"
        );

        // Control chars are stripped, `%` is escaped in Cmd, and globs/backslashes are quoted
        let tricky = Path::new("dir/%COMSPEC%\nfile*.txt");
        assert_eq!(
            quote_dropped_path_for_shell(tricky, ShellKind::Cmd),
            r#""dir/%%COMSPEC%%file*.txt""#
        );
        assert_eq!(
            quote_dropped_path_for_shell(tricky, ShellKind::Bash),
            "'dir/%COMSPEC%file*.txt'"
        );
        assert_eq!(
            quote_dropped_path_for_shell(tricky, ShellKind::PowerShell),
            "'dir/%COMSPEC%file*.txt'"
        );
    }

    #[test]
    fn open_external_path_routes_directories_to_terminal_and_files_to_markdown() {
        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        let profile = ShellProfile {
            kind: ShellKind::PowerShell,
            name: "Test shell".to_owned(),
            executable: String::new(),
            args: Vec::new(),
            available: false,
        };
        let mut app = DaxApp {
            config: AppConfig::default(),
            config_path: PathBuf::new(),
            profiles: Vec::new(),
            default_profile: profile,
            tabs: Vec::new(),
            active_tab: 0,
            next_tab_id: 1,
            font_size: DEFAULT_FONT_SIZE,
            profile_menu_open: false,
            settings_open: false,
            settings_status: None,
            terminal_keyboard_events: Vec::new(),
            viewport_interaction: ViewportInteractionState::default(),
            default_user: "test".to_owned(),
            ipc: None,
            git_lookup_tx: None,
            git_lookup_rx: None,
            md_loader: None,
            proc_inspector: None,
            last_proc_poll: 0.0,
            pending_deliveries: Vec::new(),
            agent_notice: None,
            last_agent_event: None,
            pending_reapers: Vec::new(),
            #[cfg(not(target_os = "macos"))]
            file_picker_rx: None,
        };

        let temp_dir = std::env::temp_dir();
        app.open_external_path(&ctx, &temp_dir);
        assert_eq!(app.tabs.len(), 1);
        assert!(
            !app.tabs[0].is_markdown(),
            "Directories should open as a terminal tab"
        );

        let md_path = temp_dir.join("dax_open_external_test_nonexistent.md");
        app.open_external_path(&ctx, &md_path);
        assert_eq!(app.tabs.len(), 2);
        assert!(
            app.tabs[1].is_markdown(),
            "Files should open as a Markdown viewer tab"
        );

        // UNC/network paths must never be opened as terminal tabs
        app.open_external_path(&ctx, Path::new(r"\\server\share"));
        assert_eq!(app.tabs.len(), 3);
        assert!(
            app.tabs[2].is_markdown(),
            "Blocked UNC paths must not spawn a terminal tab"
        );
    }

    #[test]
    fn markdown_shortcut_emits_send_to_agent_event_to_dax_app() {
        let tmp = std::env::temp_dir().join(format!(
            "dax_phase2_shortcut_test_{}.md",
            std::process::id()
        ));
        std::fs::write(&tmp, "# Plan\n\nSend **this** fragment to `codex`.\n").unwrap();

        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        let profile = ShellProfile {
            kind: ShellKind::PowerShell,
            name: "Test shell".to_owned(),
            executable: String::new(),
            args: Vec::new(),
            available: false,
        };
        let md_state = MarkdownTabState::open(&tmp, 0.0);
        let mut app = DaxApp {
            config: AppConfig::default(),
            config_path: PathBuf::new(),
            profiles: Vec::new(),
            default_profile: profile,
            tabs: vec![Tab {
                id: 1,
                content: TabContent::Markdown(Box::new(md_state)),
            }],
            active_tab: 0,
            next_tab_id: 2,
            font_size: DEFAULT_FONT_SIZE,
            profile_menu_open: false,
            settings_open: false,
            settings_status: None,
            terminal_keyboard_events: Vec::new(),
            viewport_interaction: ViewportInteractionState::default(),
            default_user: "test".to_owned(),
            ipc: None,
            git_lookup_tx: None,
            git_lookup_rx: None,
            md_loader: None,
            proc_inspector: None,
            last_proc_poll: 0.0,
            pending_deliveries: Vec::new(),
            agent_notice: None,
            last_agent_event: None,
            pending_reapers: Vec::new(),
            #[cfg(not(target_os = "macos"))]
            file_picker_rx: None,
        };

        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(960.0, 720.0));

        // Frame 1: render Markdown so selectable regions are populated
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| app.update_ui(ctx),
        );

        // Select entire document
        if let TabContent::Markdown(md) = &mut app.tabs[0].content {
            md.select_all();
        }

        // Frame 2: Ctrl+Shift+E (or Cmd+Shift+E on macOS) opens quick picker, Num3 picks Codex
        let mut mods = egui::Modifiers {
            shift: true,
            ..Default::default()
        };
        if cfg!(target_os = "macos") {
            mods.mac_cmd = true;
            mods.command = true;
        } else {
            mods.ctrl = true;
            mods.command = true;
        }
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![
                    Event::Key {
                        key: Key::E,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: mods,
                    },
                    Event::Key {
                        key: Key::Num3,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ctx| app.update_ui(ctx),
        );

        let emitted = app
            .last_agent_event
            .as_ref()
            .expect("expected SendToAgentEvent to be received by DaxApp");
        assert_eq!(emitted.agent_id, "codex");
        assert_eq!(emitted.agent_label, "Codex");
        assert_eq!(emitted.text, "# Plan\n\nSend **this** fragment to `codex`.");

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn markdown_fonts_are_deferred_until_first_markdown_tab_and_families_resolve() {
        let ctx = egui::Context::default();
        configure_fonts(&ctx);

        // Deferred state is present before opening any Markdown tab, and dax_bold/dax_italic
        // already resolve cleanly via proportional fallbacks on the first frame.
        let deferred = ctx
            .data(|d| d.get_temp::<DeferredMarkdownFonts>(Id::new(DEFERRED_FONTS_DATA_ID)))
            .expect("expected deferred font state after configure_fonts");
        assert!(
            !deferred.fonts.font_data.contains_key("dax_ui_bold"),
            "bold font must not be loaded at startup"
        );
        assert!(
            !deferred.fonts.font_data.contains_key("dax_ui_italic"),
            "italic font must not be loaded at startup"
        );
        assert!(deferred
            .fonts
            .families
            .contains_key(&FontFamily::Name("dax_bold".into())));
        assert!(deferred
            .fonts
            .families
            .contains_key(&FontFamily::Name("dax_italic".into())));

        // First frame must resolve dax_bold and dax_italic without panicking.
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 200.0));
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                ctx.fonts(|f| {
                    assert!(
                        f.families().contains(&FontFamily::Name("dax_bold".into())),
                        "dax_bold family must resolve on first frame"
                    );
                    assert!(
                        f.families()
                            .contains(&FontFamily::Name("dax_italic".into())),
                        "dax_italic family must resolve on first frame"
                    );
                });
            },
        );

        let profile = ShellProfile {
            kind: ShellKind::PowerShell,
            name: "Test shell".to_owned(),
            executable: String::new(),
            args: Vec::new(),
            available: false,
        };
        let mut app = DaxApp {
            config: AppConfig::default(),
            config_path: PathBuf::new(),
            profiles: Vec::new(),
            default_profile: profile,
            tabs: Vec::new(),
            active_tab: 0,
            next_tab_id: 1,
            font_size: DEFAULT_FONT_SIZE,
            profile_menu_open: false,
            settings_open: false,
            settings_status: None,
            terminal_keyboard_events: Vec::new(),
            viewport_interaction: ViewportInteractionState::default(),
            default_user: "test".to_owned(),
            ipc: None,
            git_lookup_tx: None,
            git_lookup_rx: None,
            md_loader: None,
            proc_inspector: None,
            last_proc_poll: 0.0,
            pending_deliveries: Vec::new(),
            agent_notice: None,
            last_agent_event: None,
            pending_reapers: Vec::new(),
            #[cfg(not(target_os = "macos"))]
            file_picker_rx: None,
        };

        let md_path = std::env::temp_dir().join("dax_deferred_fonts_test_nonexistent.md");
        app.open_markdown_tab(&ctx, &md_path);
        assert!(
            ctx.data(|d| d.get_temp::<DeferredMarkdownFonts>(Id::new(DEFERRED_FONTS_DATA_ID)))
                .is_none(),
            "deferred font state must be consumed once on first Markdown tab"
        );

        // Opening a second Markdown tab is a no-op for font loading.
        let md_path2 = std::env::temp_dir().join("dax_deferred_fonts_test_nonexistent_2.md");
        app.open_markdown_tab(&ctx, &md_path2);
        assert!(ctx
            .data(|d| d.get_temp::<DeferredMarkdownFonts>(Id::new(DEFERRED_FONTS_DATA_ID)))
            .is_none());
    }

    #[test]
    fn load_markdown_variant_font_reuses_existing_base_font_without_duplicate_read() {
        let mut fonts = FontDefinitions::default();
        let prop = fonts
            .families
            .get(&FontFamily::Proportional)
            .cloned()
            .unwrap_or_default();
        fonts
            .families
            .insert(FontFamily::Name("dax_bold".into()), prop);

        let same_path = PathBuf::from("/virtual/nonexistent/SFNS.ttf");
        let chosen = load_markdown_variant_font(
            &mut fonts,
            "dax_bold",
            "dax_ui_bold",
            std::slice::from_ref(&same_path),
            &[(Some(&same_path), "dax_ui")],
        );
        assert_eq!(chosen.as_ref(), Some(&same_path));
        assert!(
            !fonts.font_data.contains_key("dax_ui_bold"),
            "must not insert duplicate font data when reusing base font"
        );
        assert_eq!(
            fonts
                .families
                .get(&FontFamily::Name("dax_bold".into()))
                .and_then(|c| c.first())
                .map(String::as_str),
            Some("dax_ui")
        );
    }
}
