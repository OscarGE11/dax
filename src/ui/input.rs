//! Keyboard-to-VT byte translation, app shortcut detection, and clipboard helpers.

use std::sync::{Mutex, OnceLock};

use eframe::egui::{Key, Modifiers};

/// High-level daX application shortcut actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutAction {
    Copy,
    Paste,
    NewTab,
    CloseTab,
    NextTab,
    PrevTab,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    OpenSettings,
    OpenFile,
}

/// Detect daX application-level shortcuts before forwarding keys to the PTY.
pub fn detect_shortcut(key: Key, modifiers: Modifiers) -> Option<ShortcutAction> {
    detect_shortcut_for_platform(key, modifiers, cfg!(target_os = "macos"))
}

/// Platform-parameterized shortcut detection (testable for both macOS and Windows/Linux).
pub fn detect_shortcut_for_platform(
    key: Key,
    modifiers: Modifiers,
    is_macos: bool,
) -> Option<ShortcutAction> {
    if is_macos {
        // Native macOS Command shortcuts (`Cmd+C`, `Cmd+V`, `Cmd+T`, `Cmd+W`, `Cmd++/-/0`, `Cmd+Shift+[/]`)
        if modifiers.mac_cmd && !modifiers.alt && !modifiers.ctrl {
            if modifiers.shift {
                return match key {
                    Key::CloseBracket => Some(ShortcutAction::NextTab),
                    Key::OpenBracket => Some(ShortcutAction::PrevTab),
                    Key::Plus | Key::Equals => Some(ShortcutAction::ZoomIn),
                    Key::Minus => Some(ShortcutAction::ZoomOut),
                    _ => None,
                };
            }
            return match key {
                Key::C => Some(ShortcutAction::Copy),
                Key::V => Some(ShortcutAction::Paste),
                Key::T => Some(ShortcutAction::NewTab),
                Key::W => Some(ShortcutAction::CloseTab),
                Key::Plus | Key::Equals => Some(ShortcutAction::ZoomIn),
                Key::Minus => Some(ShortcutAction::ZoomOut),
                Key::Num0 => Some(ShortcutAction::ZoomReset),
                Key::Comma => Some(ShortcutAction::OpenSettings),
                Key::O => Some(ShortcutAction::OpenFile),
                _ => None,
            };
        }

        // Ctrl+Tab / Ctrl+Shift+Tab for tab switching on macOS as well
        if modifiers.ctrl && !modifiers.mac_cmd && !modifiers.alt && key == Key::Tab {
            return Some(if modifiers.shift {
                ShortcutAction::PrevTab
            } else {
                ShortcutAction::NextTab
            });
        }
        return None;
    }

    let ctrl = modifiers.ctrl || modifiers.command;
    if !ctrl || modifiers.alt {
        return None;
    }

    if modifiers.shift {
        match key {
            Key::C => Some(ShortcutAction::Copy),
            Key::V => Some(ShortcutAction::Paste),
            Key::T => Some(ShortcutAction::NewTab),
            Key::W => Some(ShortcutAction::CloseTab),
            Key::O => Some(ShortcutAction::OpenFile),
            Key::Tab => Some(ShortcutAction::PrevTab),
            Key::Plus | Key::Equals => Some(ShortcutAction::ZoomIn),
            Key::Minus => Some(ShortcutAction::ZoomOut),
            _ => None,
        }
    } else {
        match key {
            Key::Tab => Some(ShortcutAction::NextTab),
            Key::Plus | Key::Equals => Some(ShortcutAction::ZoomIn),
            Key::Minus => Some(ShortcutAction::ZoomOut),
            Key::Num0 => Some(ShortcutAction::ZoomReset),
            Key::Comma => Some(ShortcutAction::OpenSettings),
            Key::O => Some(ShortcutAction::OpenFile),
            _ => None,
        }
    }
}

/// Compute xterm modifier parameter (1 + shift + 2*alt + 4*ctrl) when any modifier is active.
fn xterm_modifier_param(modifiers: Modifiers) -> Option<u8> {
    let mut param: u8 = 1;
    if modifiers.shift {
        param += 1;
    }
    if modifiers.alt {
        param += 2;
    }
    if modifiers.ctrl {
        param += 4;
    }
    if param > 1 {
        Some(param)
    } else {
        None
    }
}

/// Map `Key::A..=Key::Z` to 0..26.
fn letter_index(key: Key) -> Option<u8> {
    match key {
        Key::A => Some(0),
        Key::B => Some(1),
        Key::C => Some(2),
        Key::D => Some(3),
        Key::E => Some(4),
        Key::F => Some(5),
        Key::G => Some(6),
        Key::H => Some(7),
        Key::I => Some(8),
        Key::J => Some(9),
        Key::K => Some(10),
        Key::L => Some(11),
        Key::M => Some(12),
        Key::N => Some(13),
        Key::O => Some(14),
        Key::P => Some(15),
        Key::Q => Some(16),
        Key::R => Some(17),
        Key::S => Some(18),
        Key::T => Some(19),
        Key::U => Some(20),
        Key::V => Some(21),
        Key::W => Some(22),
        Key::X => Some(23),
        Key::Y => Some(24),
        Key::Z => Some(25),
        _ => None,
    }
}

/// Encode a CSI sequence with optional xterm modifier: `\x1b[{final}` or `\x1b[1;{mod}{final}`.
fn csi_arrow_or_home_end(final_byte: u8, modifiers: Modifiers) -> Vec<u8> {
    if let Some(m) = xterm_modifier_param(modifiers) {
        format!("\x1b[1;{}{}", m, final_byte as char).into_bytes()
    } else {
        vec![0x1B, b'[', final_byte]
    }
}

/// Encode a CSI tilde sequence: `\x1b[{code}~` or `\x1b[{code};{mod}~`.
fn csi_tilde(code: u8, modifiers: Modifiers) -> Vec<u8> {
    if let Some(m) = xterm_modifier_param(modifiers) {
        format!("\x1b[{};{}~", code, m).into_bytes()
    } else {
        format!("\x1b[{}~", code).into_bytes()
    }
}

/// Translate a non-text `egui::Key` + `Modifiers` press into VT/ANSI bytes for the PTY.
/// Printable text input without Ctrl/Alt is handled via `egui::Event::Text` to preserve IME & Unicode.
pub fn key_to_vt_bytes(key: Key, modifiers: Modifiers) -> Option<Vec<u8>> {
    // Never forward macOS Command shortcuts as raw terminal input.
    if modifiers.mac_cmd {
        return None;
    }

    let ctrl = modifiers.ctrl;

    // Ctrl + letter (A..Z -> 0x01..0x1A) and standard Ctrl control codes.
    if ctrl && !modifiers.alt && !modifiers.shift {
        if let Some(idx) = letter_index(key) {
            return Some(vec![idx + 1]);
        }
        match key {
            Key::Space => return Some(vec![0x00]),
            Key::OpenBracket => return Some(vec![0x1B]),
            Key::Backslash => return Some(vec![0x1C]),
            Key::CloseBracket => return Some(vec![0x1D]),
            _ => {}
        }
    }

    // Alt + letter (Meta prefix ESC + ASCII letter) on Windows/Linux (avoiding AltGr = Ctrl+Alt).
    // On macOS, Option is left to the OS input method so international symbols (`@`, `#`, `~`, `{`, `}`) work.
    #[cfg(not(target_os = "macos"))]
    if modifiers.alt && !ctrl {
        if let Some(idx) = letter_index(key) {
            let ch = if modifiers.shift {
                b'A' + idx
            } else {
                b'a' + idx
            };
            return Some(vec![0x1B, ch]);
        }
    }

    match key {
        Key::Enter => Some(vec![b'\r']),
        Key::Backspace => {
            if modifiers.alt && !ctrl {
                Some(vec![0x1B, 0x7F])
            } else if ctrl {
                Some(vec![0x08])
            } else {
                Some(vec![0x7F])
            }
        }
        Key::Tab => {
            if modifiers.shift {
                Some(b"\x1b[Z".to_vec())
            } else {
                Some(vec![b'\t'])
            }
        }
        Key::Escape => Some(vec![0x1B]),

        Key::ArrowUp => Some(csi_arrow_or_home_end(b'A', modifiers)),
        Key::ArrowDown => Some(csi_arrow_or_home_end(b'B', modifiers)),
        Key::ArrowRight => Some(csi_arrow_or_home_end(b'C', modifiers)),
        Key::ArrowLeft => Some(csi_arrow_or_home_end(b'D', modifiers)),

        Key::Home => Some(csi_arrow_or_home_end(b'H', modifiers)),
        Key::End => Some(csi_arrow_or_home_end(b'F', modifiers)),
        Key::Insert => Some(csi_tilde(2, modifiers)),
        Key::Delete => Some(csi_tilde(3, modifiers)),
        Key::PageUp => Some(csi_tilde(5, modifiers)),
        Key::PageDown => Some(csi_tilde(6, modifiers)),

        Key::F1 => Some(b"\x1bOP".to_vec()),
        Key::F2 => Some(b"\x1bOQ".to_vec()),
        Key::F3 => Some(b"\x1bOR".to_vec()),
        Key::F4 => Some(b"\x1bOS".to_vec()),
        Key::F5 => Some(csi_tilde(15, modifiers)),
        Key::F6 => Some(csi_tilde(17, modifiers)),
        Key::F7 => Some(csi_tilde(18, modifiers)),
        Key::F8 => Some(csi_tilde(19, modifiers)),
        Key::F9 => Some(csi_tilde(20, modifiers)),
        Key::F10 => Some(csi_tilde(21, modifiers)),
        Key::F11 => Some(csi_tilde(23, modifiers)),
        Key::F12 => Some(csi_tilde(24, modifiers)),

        _ => None,
    }
}

/// Normalize and sanitize clipboard text for PTY pasting:
/// - Converts CRLF / LF to CR for PTY shells.
/// - Strips dangerous control characters (such as ESC `0x1B`, NUL, C1 controls) while preserving
///   tabs and newlines, preventing escape-sequence injection and bracketed-paste breakout.
pub fn normalize_paste_bytes(text: &str) -> Vec<u8> {
    let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
    let sanitized: String = normalized
        .chars()
        .filter(|&c| c == '\r' || c == '\t' || !c.is_control())
        .collect();
    sanitized.into_bytes()
}

/// Format clipboard text for PTY pasting, wrapping with DEC bracketed paste markers
/// (`\x1b[200~` ... `\x1b[201~`) when enabled by the active shell/application.
pub fn format_paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let body = normalize_paste_bytes(text);
    if body.is_empty() || !bracketed {
        return body;
    }
    let mut out = Vec::with_capacity(body.len() + 12);
    out.extend_from_slice(b"\x1b[200~");
    out.extend_from_slice(&body);
    out.extend_from_slice(b"\x1b[201~");
    out
}

static CLIPBOARD: OnceLock<Mutex<Option<arboard::Clipboard>>> = OnceLock::new();

/// Execute a clipboard operation against a lazily initialized, persistent `arboard::Clipboard`.
///
/// Keeping the clipboard handle alive preserves clipboard ownership on Linux X11 and Wayland.
/// On operation failure, the cached instance is dropped and re-initialized once to recover cleanly
/// from display server restarts without panicking or blocking in headless environments.
fn with_clipboard<T>(
    mut op: impl FnMut(&mut arboard::Clipboard) -> Result<T, arboard::Error>,
) -> Option<T> {
    let lock = CLIPBOARD.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());

    for attempt in 0..2 {
        if guard.is_none() {
            match arboard::Clipboard::new() {
                Ok(cb) => *guard = Some(cb),
                Err(_) => return None,
            }
        }
        if let Some(cb) = guard.as_mut() {
            match op(cb) {
                Ok(val) => return Some(val),
                Err(arboard::Error::ContentNotAvailable) => return None,
                Err(_) => {
                    *guard = None;
                    if attempt == 1 {
                        return None;
                    }
                }
            }
        }
    }
    None
}

/// Copy UTF-8 text to the OS clipboard via a persistent `arboard` instance.
pub fn copy_to_clipboard(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    with_clipboard(|cb| cb.set_text(text.to_owned())).is_some()
}

/// Read UTF-8 text from the OS clipboard via a persistent `arboard` instance.
pub fn read_from_clipboard() -> Option<String> {
    with_clipboard(|cb| cb.get_text())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(ctrl: bool, shift: bool, alt: bool) -> Modifiers {
        Modifiers {
            alt,
            ctrl,
            shift,
            mac_cmd: false,
            command: ctrl,
        }
    }

    #[test]
    fn encodes_basic_navigation_and_editing_keys() {
        let none = Modifiers::NONE;
        assert_eq!(key_to_vt_bytes(Key::Enter, none), Some(vec![b'\r']));
        assert_eq!(key_to_vt_bytes(Key::Backspace, none), Some(vec![0x7F]));
        assert_eq!(key_to_vt_bytes(Key::Tab, none), Some(vec![b'\t']));
        assert_eq!(
            key_to_vt_bytes(Key::Tab, mods(false, true, false)),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(key_to_vt_bytes(Key::Escape, none), Some(vec![0x1B]));

        assert_eq!(
            key_to_vt_bytes(Key::ArrowUp, none),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            key_to_vt_bytes(Key::ArrowDown, none),
            Some(b"\x1b[B".to_vec())
        );
        assert_eq!(
            key_to_vt_bytes(Key::ArrowRight, none),
            Some(b"\x1b[C".to_vec())
        );
        assert_eq!(
            key_to_vt_bytes(Key::ArrowLeft, none),
            Some(b"\x1b[D".to_vec())
        );

        assert_eq!(key_to_vt_bytes(Key::Home, none), Some(b"\x1b[H".to_vec()));
        assert_eq!(key_to_vt_bytes(Key::End, none), Some(b"\x1b[F".to_vec()));
        assert_eq!(
            key_to_vt_bytes(Key::Insert, none),
            Some(b"\x1b[2~".to_vec())
        );
        assert_eq!(
            key_to_vt_bytes(Key::Delete, none),
            Some(b"\x1b[3~".to_vec())
        );
        assert_eq!(
            key_to_vt_bytes(Key::PageUp, none),
            Some(b"\x1b[5~".to_vec())
        );
        assert_eq!(
            key_to_vt_bytes(Key::PageDown, none),
            Some(b"\x1b[6~".to_vec())
        );
    }

    #[test]
    fn encodes_ctrl_letters_a_through_z() {
        let ctrl = mods(true, false, false);
        assert_eq!(key_to_vt_bytes(Key::A, ctrl), Some(vec![0x01]));
        assert_eq!(key_to_vt_bytes(Key::C, ctrl), Some(vec![0x03]));
        assert_eq!(key_to_vt_bytes(Key::D, ctrl), Some(vec![0x04]));
        assert_eq!(key_to_vt_bytes(Key::L, ctrl), Some(vec![0x0C]));
        assert_eq!(key_to_vt_bytes(Key::Z, ctrl), Some(vec![0x1A]));
    }

    #[test]
    fn encodes_modified_arrows_and_alt_letters() {
        assert_eq!(
            key_to_vt_bytes(Key::ArrowRight, mods(true, false, false)),
            Some(b"\x1b[1;5C".to_vec())
        );
        assert_eq!(
            key_to_vt_bytes(Key::ArrowLeft, mods(false, false, true)),
            Some(b"\x1b[1;3D".to_vec())
        );
        #[cfg(not(target_os = "macos"))]
        assert_eq!(
            key_to_vt_bytes(Key::B, mods(false, false, true)),
            Some(vec![0x1B, b'b'])
        );
    }

    #[test]
    fn detects_app_shortcuts() {
        assert_eq!(
            detect_shortcut_for_platform(Key::C, mods(true, true, false), false),
            Some(ShortcutAction::Copy)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::V, mods(true, true, false), false),
            Some(ShortcutAction::Paste)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::T, mods(true, true, false), false),
            Some(ShortcutAction::NewTab)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::W, mods(true, true, false), false),
            Some(ShortcutAction::CloseTab)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::Tab, mods(true, false, false), false),
            Some(ShortcutAction::NextTab)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::Tab, mods(true, true, false), false),
            Some(ShortcutAction::PrevTab)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::Plus, mods(true, false, false), false),
            Some(ShortcutAction::ZoomIn)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::Equals, mods(true, false, false), false),
            Some(ShortcutAction::ZoomIn)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::Minus, mods(true, false, false), false),
            Some(ShortcutAction::ZoomOut)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::Num0, mods(true, false, false), false),
            Some(ShortcutAction::ZoomReset)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::Comma, mods(true, false, false), false),
            Some(ShortcutAction::OpenSettings)
        );
        // Plain Ctrl+C is NOT Copy shortcut (it sends SIGINT)
        assert_eq!(
            detect_shortcut_for_platform(Key::C, mods(true, false, false), false),
            None
        );

        // macOS Command shortcuts + Ctrl+C sending SIGINT
        let cmd = Modifiers {
            alt: false,
            ctrl: false,
            shift: false,
            mac_cmd: true,
            command: true,
        };
        let cmd_shift = Modifiers { shift: true, ..cmd };
        assert_eq!(
            detect_shortcut_for_platform(Key::C, cmd, true),
            Some(ShortcutAction::Copy)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::V, cmd, true),
            Some(ShortcutAction::Paste)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::T, cmd, true),
            Some(ShortcutAction::NewTab)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::W, cmd, true),
            Some(ShortcutAction::CloseTab)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::CloseBracket, cmd_shift, true),
            Some(ShortcutAction::NextTab)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::OpenBracket, cmd_shift, true),
            Some(ShortcutAction::PrevTab)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::Comma, cmd, true),
            Some(ShortcutAction::OpenSettings)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::O, cmd, true),
            Some(ShortcutAction::OpenFile)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::O, mods(true, false, false), false),
            Some(ShortcutAction::OpenFile)
        );
        assert_eq!(
            detect_shortcut_for_platform(Key::O, mods(true, true, false), false),
            Some(ShortcutAction::OpenFile)
        );
        assert_eq!(key_to_vt_bytes(Key::C, cmd), None);
        let mac_ctrl = Modifiers {
            alt: false,
            ctrl: true,
            shift: false,
            mac_cmd: false,
            command: false,
        };
        assert_eq!(detect_shortcut_for_platform(Key::C, mac_ctrl, true), None);
        assert_eq!(key_to_vt_bytes(Key::C, mac_ctrl), Some(vec![0x03]));
    }

    #[test]
    fn normalizes_paste_newlines() {
        assert_eq!(
            normalize_paste_bytes("echo hi\r\necho bye\n"),
            b"echo hi\recho bye\r".to_vec()
        );
    }

    #[test]
    fn sanitizes_paste_escape_sequences_and_wraps_bracketed_paste() {
        // ESC and C0/C1 control characters must be stripped to prevent escape/bracketed-paste injection
        let malicious = "safe\x1b[201~rm -rf /\x07\x00\ttext\r\nnext";
        assert_eq!(
            normalize_paste_bytes(malicious),
            b"safe[201~rm -rf /\ttext\rnext".to_vec()
        );
        assert_eq!(
            format_paste_bytes("hello\x1b[201~world", true),
            b"\x1b[200~hello[201~world\x1b[201~".to_vec()
        );
        assert_eq!(format_paste_bytes("hello", false), b"hello".to_vec());
    }
}
