import { readFileSync } from 'node:fs';

function readCargoVersion(fallback: string): string {
  try {
    const cargoToml = readFileSync(new URL('../../../Cargo.toml', import.meta.url), 'utf8');
    const match = cargoToml.match(/^version\s*=\s*"([^"]+)"/m);
    return match?.[1] ?? fallback;
  } catch {
    return fallback;
  }
}

const version = readCargoVersion('0.5.3');

// Single source of truth for daX product copy, shared by every landing variant.
export const dax = {
  name: 'daX',
  tagline: 'The fast, native Rust terminal for Windows, macOS & Linux',
  pitch:
    'A GPU-rendered terminal with a built-in Powerline prompt, tabs, a Markdown viewer and zero telemetry. No OhMyPosh, no OhMyZsh, no Nerd Fonts. Just open it.',
  version,
  repo: 'https://github.com/OscarGE11/dax',
  releases: 'https://github.com/OscarGE11/dax/releases/latest',
  latestReleaseApi: 'https://api.github.com/repos/OscarGE11/dax/releases/latest',
  issues: 'https://github.com/OscarGE11/dax/issues',
  security: 'https://github.com/OscarGE11/dax/blob/main/SECURITY.md',
  license: 'MIT',
  buildCmd: 'cargo build --release --locked',
  cloneCmd: 'git clone https://github.com/OscarGE11/dax && cd dax',
};

export const downloads = [
  {
    os: 'macOS',
    arch: 'Apple Silicon (M1–M4)',
    file: `daX-${dax.version}-macos-arm64.dmg`,
    note: 'Drag to Applications. No admin password.',
  },
  {
    os: 'Windows',
    arch: 'x86_64',
    file: `daX-${dax.version}-windows-x86_64-setup.exe`,
    note: 'Per-user install. No admin rights.',
  },
  {
    os: 'Linux',
    arch: 'x86_64 · Wayland & X11',
    file: `daX-${dax.version}-linux-x86_64.deb`,
    note: '.deb for Debian and Ubuntu, or .tar.gz for compatible glibc-based distros.',
  },
];

export const features = [
  {
    key: 'prompt',
    title: 'Powerline prompt, built in',
    body: 'CWD, Git branch and exit-status pills rendered natively on the GPU. No OhMyPosh, OhMyZsh or Nerd Fonts required.',
  },
  {
    key: 'markdown',
    title: 'Markdown viewer',
    body: 'GitHub-flavored preview with outline, find, syntax highlighting, live reload and one-click “open terminal here”.',
  },
  {
    key: 'native',
    title: 'Native & GPU-fast',
    body: 'Written in Rust with eframe/glow. Tiny footprint, instant startup, smooth scrolling.',
  },
  {
    key: 'shells',
    title: 'Every shell you use',
    body: 'Bash, Zsh and Fish on macOS & Linux. Git Bash, PowerShell and CMD on Windows via ConPTY. Pick your default in Settings.',
  },
  {
    key: 'tabs',
    title: 'Tabs & borderless window',
    body: 'Dark rounded window with an integrated tab bar, shell profile selector and settings — all where you expect them.',
  },
  {
    key: 'security',
    title: 'Secure by design',
    body: 'Safe Rust core, zero network access, zero telemetry, paste-jacking protection and no OSC 52 clipboard access.',
  },
];

export const security = [
  'Safe Rust core (#![deny(unsafe_code)]), with one isolated macOS Finder FFI bridge',
  'Zero network access, zero telemetry',
  'No OSC 52: output can’t touch your clipboard',
  'Bracketed paste + control-sequence stripping',
  'Local-only Git inspection, bounded .git reads',
  'Locked & audited builds: cargo audit, cargo deny, SBOM, SHA256SUMS & attestations',
];

export const shells = {
  macOS: ['Zsh', 'Bash', 'Fish'],
  Linux: ['Bash', 'Zsh', 'Fish'],
  Windows: ['Git Bash', 'PowerShell', 'CMD'],
};

export const shortcuts = [
  { action: 'New tab', mac: '⌘ T', win: 'Ctrl Shift T' },
  { action: 'Close tab', mac: '⌘ W', win: 'Ctrl Shift W' },
  { action: 'Open Markdown', mac: '⌘ O', win: 'Ctrl O' },
  { action: 'Find in Markdown', mac: '⌘ F', win: 'Ctrl F' },
  { action: 'Settings', mac: '⌘ ,', win: 'Ctrl ,' },
  { action: 'Copy / Paste', mac: '⌘ C / ⌘ V', win: 'Ctrl Shift C / V' },
];

export const stats = [
  { value: 'Safe', label: 'Rust core' },
  { value: '0', label: 'telemetry calls' },
  { value: '6', label: 'shells supported' },
  { value: '0', label: 'fonts to install' },
];
