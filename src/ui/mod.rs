//! Native egui/eframe UI, custom dark tab bar, GPU terminal renderer, and Powerline pill painter.

pub mod input;
pub mod pills;
pub mod settings;
pub mod terminal_view;
pub mod titlebar;

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, Event, FontData, FontDefinitions, FontFamily, Id, LayerId, Margin,
    Order, Stroke, StrokeKind, ViewportCommand,
};

use crate::config::{AppConfig, config_file_path};
use crate::pty::PtySession;
use crate::shell::{discover_profiles, resolve_default_profile};
use crate::term::TerminalState;
use crate::types::{ShellKind, ShellProfile, theme};
use crate::ui::input::{
    ShortcutAction, copy_to_clipboard, detect_shortcut, format_paste_bytes, key_to_vt_bytes,
    read_from_clipboard,
};
use crate::ui::pills::color32;
use crate::ui::settings::{SettingsStatus, show_settings_modal};
use crate::ui::terminal_view::{ViewportInteractionState, show_terminal_view};
use crate::ui::titlebar::{
    TITLEBAR_HEIGHT, TabHeader, handle_window_edge_resize, show_titlebar,
};

/// Default monospace terminal font size in logical points.
pub const DEFAULT_FONT_SIZE: f32 = 14.5;
const MIN_FONT_SIZE: f32 = 9.0;
const MAX_FONT_SIZE: f32 = 32.0;
const INITIAL_COLS: usize = 120;
const INITIAL_ROWS: usize = 32;

struct Tab {
    id: u64,
    profile: ShellProfile,
    pty: Option<PtySession>,
    term: TerminalState,
    spawn_error: Option<String>,
    last_input_time: f64,
    default_user: String,
}

impl Tab {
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

/// Root eframe application state for daX terminal.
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
    viewport_interaction: ViewportInteractionState,
    default_user: String,
}

impl DaxApp {
    /// Initialize fonts, dark theme visuals, discovered shell profiles, and the first terminal tab.
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        configure_fonts(&cc.egui_ctx);
        configure_visuals(&cc.egui_ctx);

        let config = AppConfig::load();
        let config_path = config_file_path();
        let profiles = discover_profiles();
        let def_profile = resolve_default_profile(&profiles, config.default_shell);
        let default_user = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "user".to_owned());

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
            viewport_interaction: ViewportInteractionState::default(),
            default_user,
        };

        app.open_tab(&cc.egui_ctx, def_profile);
        app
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

    fn open_tab(&mut self, ctx: &egui::Context, profile: ShellProfile) {
        let id = self.next_tab_id;
        self.next_tab_id += 1;

        let egui_ctx = ctx.clone();
        let (pty, spawn_error) = match PtySession::spawn(
            &profile,
            INITIAL_COLS as u16,
            INITIAL_ROWS as u16,
            None,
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
            profile,
            pty,
            term: TerminalState::new(INITIAL_COLS, INITIAL_ROWS),
            spawn_error,
            last_input_time: now,
            default_user: self.default_user.clone(),
        });
        self.active_tab = self.tabs.len() - 1;
        self.viewport_interaction = ViewportInteractionState::default();
    }

    fn close_tab(&mut self, ctx: &egui::Context, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let mut removed = self.tabs.remove(idx);
        if let Some(pty) = &mut removed.pty {
            pty.kill();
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

    fn poll_ptys(&mut self, ctx: &egui::Context) {
        let mut exited_indices = Vec::new();
        for (idx, tab) in self.tabs.iter_mut().enumerate() {
            if let Some(pty) = &mut tab.pty {
                let bytes = pty.try_read_all();
                if !bytes.is_empty() {
                    tab.term.feed_bytes(&bytes);
                    for resp in tab.term.take_pending_responses() {
                        let _ = pty.write_bytes(&resp);
                    }
                }
                if !pty.is_alive() {
                    let tail = pty.try_read_all();
                    if !tail.is_empty() {
                        tab.term.feed_bytes(&tail);
                    }
                    exited_indices.push(idx);
                }
            }
        }

        // Close exited tabs from back to front so indices stay valid
        for idx in exited_indices.into_iter().rev() {
            self.close_tab(ctx, idx);
        }
    }

    fn copy_active_selection(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            if let Some(text) = tab.term.selected_text().filter(|s| !s.is_empty()) {
                copy_to_clipboard(&text);
                tab.term.clear_selection();
            }
        }
    }

    fn paste_into_active(&mut self, fallback: Option<&str>, now: f64) {
        let text = read_from_clipboard().or_else(|| fallback.map(ToOwned::to_owned));
        if let Some(text) = text {
            if !text.is_empty() {
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    let bracketed = tab.term.bracketed_paste_enabled();
                    let bytes = format_paste_bytes(&text, bracketed);
                    tab.write_to_pty(&bytes, now);
                }
            }
        }
    }

    fn execute_shortcut(&mut self, ctx: &egui::Context, action: ShortcutAction, now: f64) {
        match action {
            ShortcutAction::Copy => self.copy_active_selection(),
            ShortcutAction::Paste => self.paste_into_active(None, now),
            ShortcutAction::NewTab => {
                let profile = self.default_profile.clone();
                self.open_tab(ctx, profile);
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
        }
    }

    fn process_keyboard_events(&mut self, ctx: &egui::Context) {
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
                    if key == egui::Key::Escape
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

        let (events, global_mods, now) =
            ctx.input(|i| (i.events.clone(), i.modifiers, i.time));

        for event in events {
            match event {
                // On macOS, `Event::Copy` comes from `Cmd+C` (never `Ctrl+C`).
                // On Windows/Linux, `egui-winit` maps both Ctrl+C and Ctrl+Shift+C to `Event::Copy`,
                // so Ctrl+Shift+C copies selection while plain Ctrl+C sends SIGINT (`\x03`).
                Event::Copy => {
                    if cfg!(target_os = "macos") || global_mods.shift {
                        self.copy_active_selection();
                    } else if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                        tab.write_to_pty(&[0x03], now);
                    }
                }
                Event::Cut => {
                    if !cfg!(target_os = "macos") && !global_mods.shift {
                        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                            tab.write_to_pty(&[0x18], now);
                        }
                    }
                }
                Event::Paste(text) => {
                    self.paste_into_active(Some(&text), now);
                }
                Event::Text(text) => {
                    // Forward printable UTF-8 text (including AltGr on Windows and Option symbols on macOS),
                    // skipping Ctrl-only control chars and macOS Cmd shortcuts.
                    let ctrl_without_alt = global_mods.ctrl && !global_mods.alt;
                    if !global_mods.mac_cmd
                        && !ctrl_without_alt
                        && !text.is_empty()
                        && !text.chars().all(char::is_control)
                    {
                        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                            tab.write_to_pty(text.as_bytes(), now);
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
                        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                            tab.write_to_pty(&bytes, now);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

impl Drop for DaxApp {
    fn drop(&mut self) {
        for tab in &mut self.tabs {
            if let Some(pty) = &mut tab.pty {
                pty.kill();
            }
        }
    }
}

impl eframe::App for DaxApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 1. Drain live PTY output across all tabs
        self.poll_ptys(ctx);
        if self.tabs.is_empty() {
            return;
        }

        let is_maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let corner_radius: u8 = if is_maximized { 0 } else { 12 };

        // 2. Borderless window edge resizing
        let edge_resize_started = handle_window_edge_resize(ctx, is_maximized);

        // 3. Process keyboard shortcuts and VT input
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
                kind: tab.profile.kind,
                title: tab_titles[idx].as_str(),
                active: idx == self.active_tab,
            })
            .collect();

        let mut titlebar_actions = titlebar::TitlebarActions::default();
        egui::TopBottomPanel::top("dax_titlebar")
            .exact_height(TITLEBAR_HEIGHT)
            .frame(egui::Frame::NONE.fill(Color32::TRANSPARENT).inner_margin(Margin::ZERO))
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
            self.open_tab(ctx, profile);
        } else if let Some(profile) = titlebar_actions.new_tab_profile {
            self.open_tab(ctx, profile);
        }

        // 5. Terminal viewport panel
        let allow_pointer = !edge_resize_started && !self.profile_menu_open && !self.settings_open;
        let mut paste_requested = false;

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(Color32::TRANSPARENT).inner_margin(Margin::ZERO))
            .show(ctx, |ui| {
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    let view_out = show_terminal_view(
                        ctx,
                        ui,
                        &mut tab.term,
                        tab.spawn_error.as_deref(),
                        self.font_size,
                        tab.last_input_time,
                        &mut self.viewport_interaction,
                        allow_pointer,
                        corner_radius,
                    );

                    if let Some((cols, rows)) = view_out.resized_to {
                        if let Some(pty) = &mut tab.pty {
                            let _ = pty.resize(cols as u16, rows as u16);
                        }
                    }
                    paste_requested = view_out.paste_requested;
                }
            });

        if paste_requested {
            let now = ctx.input(|i| i.time);
            self.paste_into_active(None, now);
        }

        // 6. Settings modal overlay (when open)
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
                self.open_tab(ctx, profile);
            }
            if settings_actions.close {
                self.settings_open = false;
            }
        }

        // 7. Subtle 1px outer border on unmaximized borderless window
        if !is_maximized {
            let fg_painter =
                ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("dax_window_border")));
            fg_painter.rect_stroke(
                ctx.screen_rect(),
                CornerRadius::same(corner_radius),
                Stroke::new(1.0_f32, color32(theme::BORDER_SUBTLE)),
                StrokeKind::Inside,
            );
        }
    }
}

/// Load crisp OS system monospace and UI fonts with graceful fallback to egui's built-in fonts.
fn configure_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    #[cfg(windows)]
    let mono_candidates: &[&str] = &[
        r"C:\Windows\Fonts\CascadiaMono.ttf",
        r"C:\Windows\Fonts\CascadiaCode.ttf",
        r"C:\Windows\Fonts\consola.ttf",
    ];
    #[cfg(target_os = "macos")]
    let mono_candidates: &[&str] = &[
        "/System/Library/Fonts/SFNSMono.ttf",
        "/System/Library/Fonts/Monaco.ttf",
        "/System/Library/Fonts/Supplemental/Andale Mono.ttf",
        "/System/Library/Fonts/Supplemental/Courier New.ttf",
    ];
    #[cfg(all(unix, not(target_os = "macos")))]
    let mono_candidates: &[&str] = &[
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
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
    let ui_candidates: &[&str] = &[r"C:\Windows\Fonts\segoeui.ttf"];
    #[cfg(target_os = "macos")]
    let ui_candidates: &[&str] = &[
        "/System/Library/Fonts/SFNS.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
    ];
    #[cfg(all(unix, not(target_os = "macos")))]
    let ui_candidates: &[&str] = &[
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    ];

    for path in ui_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("dax_ui".to_owned(), Arc::new(FontData::from_owned(bytes)));
            if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
                family.insert(0, "dax_ui".to_owned());
            }
            break;
        }
    }

    ctx.set_fonts(fonts);
}

fn configure_visuals(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.window_fill = color32(theme::BG_MAIN);
    visuals.extreme_bg_color = color32(theme::BG_TITLEBAR);
    visuals.override_text_color = Some(color32(theme::FG_DEFAULT));
    ctx.set_visuals(visuals);
}
