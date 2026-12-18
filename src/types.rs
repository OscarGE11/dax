//! Shared types and theme palette for daX terminal.

/// Supported shell profiles across Windows and macOS/Unix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShellKind {
    GitBash,
    PowerShell,
    Cmd,
    Zsh,
    Bash,
    Fish,
}

impl ShellKind {
    pub fn display_name(&self) -> &'static str {
        match self {
            ShellKind::GitBash => "Git Bash",
            ShellKind::PowerShell => "PowerShell",
            ShellKind::Cmd => "Command Prompt",
            ShellKind::Zsh => "Zsh",
            ShellKind::Bash => "Bash",
            ShellKind::Fish => "Fish",
        }
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            ShellKind::GitBash => "bash",
            ShellKind::PowerShell => "pwsh",
            ShellKind::Cmd => "cmd",
            ShellKind::Zsh => "zsh",
            ShellKind::Bash => "bash",
            ShellKind::Fish => "fish",
        }
    }

    /// Stable, lowercase identifier used in `settings.toml`.
    pub fn config_id(&self) -> &'static str {
        match self {
            ShellKind::GitBash => "git_bash",
            ShellKind::PowerShell => "powershell",
            ShellKind::Cmd => "cmd",
            ShellKind::Zsh => "zsh",
            ShellKind::Bash => "bash",
            ShellKind::Fish => "fish",
        }
    }

    /// Parse a `ShellKind` from its `settings.toml` identifier (case-insensitive).
    pub fn from_config_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "git_bash" | "git-bash" | "gitbash" => Some(ShellKind::GitBash),
            "powershell" | "pwsh" => Some(ShellKind::PowerShell),
            "cmd" | "command_prompt" => Some(ShellKind::Cmd),
            "zsh" => Some(ShellKind::Zsh),
            "bash" => Some(ShellKind::Bash),
            "fish" => Some(ShellKind::Fish),
            _ => None,
        }
    }
}

/// Resolved launch configuration for a shell profile.
#[derive(Debug, Clone)]
pub struct ShellProfile {
    pub kind: ShellKind,
    pub name: String,
    pub executable: String,
    pub args: Vec<String>,
    pub available: bool,
}

/// Metadata emitted by the lightweight OSC 9001 prompt hook (no OhMyPosh).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptInfo {
    pub user: String,
    pub cwd: String,
    pub duration_ms: u64,
    pub exit_code: i32,
    pub git_branch: Option<String>,
}

impl Default for PromptInfo {
    fn default() -> Self {
        Self {
            user: std::env::var("USERNAME")
                .or_else(|_| std::env::var("USER"))
                .unwrap_or_else(|_| "user".to_string()),
            cwd: "~".to_string(),
            duration_ms: 0,
            exit_code: 0,
            git_branch: None,
        }
    }
}

/// 24-bit RGB color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbColor {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }
}

/// daX visual palette matching the dark rounded UI and two-pill prompt design.
pub mod theme {
    use super::RgbColor;

    // Window & chrome (graphite + coral palette)
    pub const BG_MAIN: RgbColor = RgbColor::new(0x10, 0x11, 0x13);
    pub const BG_TITLEBAR: RgbColor = RgbColor::new(0x19, 0x1B, 0x1F);
    pub const BG_TAB_ACTIVE: RgbColor = RgbColor::new(0x23, 0x26, 0x2C);
    pub const BG_TAB_HOVER: RgbColor = RgbColor::new(0x2C, 0x2F, 0x36);
    pub const BORDER_SUBTLE: RgbColor = RgbColor::new(0x34, 0x37, 0x3D);
    pub const FG_DEFAULT: RgbColor = RgbColor::new(0xF4, 0xF4, 0xF5);
    pub const FG_MUTED: RgbColor = RgbColor::new(0xA1, 0xA1, 0xAA);
    pub const CURSOR_COLOR: RgbColor = RgbColor::new(0xF4, 0xF4, 0xF5);
    pub const SELECTION_BG: RgbColor = RgbColor::new(0x3C, 0x2B, 0x24);
    pub const DAX_ACCENT_BLUE: RgbColor = RgbColor::new(0xFF, 0x78, 0x49);
    pub const ACCENT_SECONDARY: RgbColor = RgbColor::new(0x73, 0x77, 0x80);
    pub const TEXT_ON_ACCENT: RgbColor = RgbColor::new(0x10, 0x11, 0x13);

    // Prompt pills (CWD capsule + chevron separator + optional Git branch capsule)
    pub const PILL_CWD_BG: RgbColor = RgbColor::new(0xFF, 0x78, 0x49); // coral accent
    pub const PILL_CWD_FG: RgbColor = RgbColor::new(0x10, 0x11, 0x13); // dark ink on accent
    pub const PILL_GIT_BG: RgbColor = RgbColor::new(0x23, 0x7A, 0x63); // emerald-teal
    pub const PILL_CHEVRON_OK: RgbColor = RgbColor::new(0x73, 0x77, 0x80); // secondary slate `>`
    pub const PILL_CHEVRON_ERR: RgbColor = RgbColor::new(0xE0, 0x6C, 0x75); // soft red `>` on error
    pub const PILL_STATUS_ERR_BG: RgbColor = RgbColor::new(0xD9, 0x53, 0x6F); // spawn error accent
    pub const PILL_FG: RgbColor = RgbColor::new(0xF4, 0xF4, 0xF5);

    // 16 ANSI colors (One Dark / modern dark palette)
    pub const ANSI_16: [RgbColor; 16] = [
        RgbColor::new(0x28, 0x2C, 0x34), // 0 Black
        RgbColor::new(0xE0, 0x6C, 0x75), // 1 Red
        RgbColor::new(0x98, 0xC3, 0x79), // 2 Green
        RgbColor::new(0xE5, 0xC0, 0x7B), // 3 Yellow
        RgbColor::new(0x61, 0xAF, 0xEF), // 4 Blue
        RgbColor::new(0xC6, 0x78, 0xDD), // 5 Magenta
        RgbColor::new(0x56, 0xB6, 0xC2), // 6 Cyan
        RgbColor::new(0xAB, 0xB2, 0xBF), // 7 White
        RgbColor::new(0x5C, 0x63, 0x70), // 8 Bright Black
        RgbColor::new(0xE8, 0x83, 0x88), // 9 Bright Red
        RgbColor::new(0xA8, 0xCC, 0x8C), // 10 Bright Green
        RgbColor::new(0xEB, 0xCB, 0x8B), // 11 Bright Yellow
        RgbColor::new(0x71, 0xBE, 0xF2), // 12 Bright Blue
        RgbColor::new(0xD2, 0x90, 0xE4), // 13 Bright Magenta
        RgbColor::new(0x66, 0xC2, 0xCD), // 14 Bright Cyan
        RgbColor::new(0xFF, 0xFF, 0xFF), // 15 Bright White
    ];
}

/// Cell style flags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CellFlags {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
    pub dim: bool,
}

/// Single character cell in the terminal grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: RgbColor,
    pub bg: Option<RgbColor>,
    pub flags: CellFlags,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: theme::FG_DEFAULT,
            bg: None,
            flags: CellFlags::default(),
        }
    }
}

/// A logical terminal row, optionally carrying native Powerline prompt pill metadata.
#[derive(Debug, Clone)]
pub struct TerminalRow {
    pub cells: Vec<Cell>,
    pub prompt: Option<Box<PromptInfo>>,
    pub logical_cols: usize,
}

impl TerminalRow {
    pub fn blank(cols: usize) -> Self {
        Self {
            cells: vec![Cell::default(); cols],
            prompt: None,
            logical_cols: cols,
        }
    }
}

/// Position in the combined (scrollback + active viewport) buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct BufferPos {
    pub line: usize,
    pub col: usize,
}
