#!/usr/bin/env bash
set -euo pipefail

# Per-user Linux installer for daX (no root/sudo privileges required).
# Works both from an extracted release tarball and from a local source checkout
# after `cargo build --release --locked`.

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"

if [[ ${HOME:-} != /* || -z ${HOME//\//} ]]; then
  echo "error: HOME must be an absolute home directory" >&2
  exit 1
fi

if [[ -n "${XDG_BIN_HOME:-}" && "${XDG_BIN_HOME}" == /* ]]; then
  BIN_DIR="${XDG_BIN_HOME}"
else
  BIN_DIR="${HOME}/.local/bin"
fi

if [[ -n "${XDG_DATA_HOME:-}" && "${XDG_DATA_HOME}" == /* ]]; then
  DATA_DIR="${XDG_DATA_HOME}"
else
  DATA_DIR="${HOME}/.local/share"
fi

APP_ID="com.oscarge11.dax"

# Locate binary: release tarball layout first, then repo target/release layout
if [[ -f "${SCRIPT_DIR}/dax" ]]; then
  BIN_SRC="${SCRIPT_DIR}/dax"
elif [[ -f "${SCRIPT_DIR}/../../target/release/dax" ]]; then
  BIN_SRC="${SCRIPT_DIR}/../../target/release/dax"
else
  echo "error: could not find 'dax' binary next to install.sh or in target/release/dax" >&2
  echo "       Run 'cargo build --release --locked' first if installing from source." >&2
  exit 1
fi

# Locate app icon: release tarball layout first, then repo assets/ layout
if [[ -f "${SCRIPT_DIR}/app_icon.png" ]]; then
  ICON_SRC="${SCRIPT_DIR}/app_icon.png"
elif [[ -f "${SCRIPT_DIR}/../../assets/app_icon.png" ]]; then
  ICON_SRC="${SCRIPT_DIR}/../../assets/app_icon.png"
else
  echo "error: could not find app_icon.png" >&2
  exit 1
fi

DESKTOP_SRC="${SCRIPT_DIR}/${APP_ID}.desktop"
METAINFO_SRC="${SCRIPT_DIR}/${APP_ID}.metainfo.xml"

if [[ ! -f "${DESKTOP_SRC}" ]]; then
  echo "error: missing ${DESKTOP_SRC}" >&2
  exit 1
fi

BIN_DEST="${BIN_DIR}/dax"
if [[ "$BIN_DEST" == *=* || "$BIN_DEST" =~ [[:cntrl:]] ]]; then
  echo "error: the desktop launcher requires a binary path without '=' or control characters" >&2
  exit 1
fi

# Exec quoting is decoded after desktop-entry string escapes.
exec_path="$BIN_DEST"
exec_path="${exec_path//\\/\\\\}"
exec_path="${exec_path//\"/\\\"}"
exec_path="${exec_path//\$/\\\$}"
exec_path="${exec_path//\`/\\\`}"
exec_path="${exec_path//%/%%}"
EXEC_BIN="\"${exec_path//\\/\\\\}\""
TRY_EXEC="${BIN_DEST//\\/\\\\}"

mkdir -p \
  "${BIN_DIR}" \
  "${DATA_DIR}/applications" \
  "${DATA_DIR}/metainfo" \
  "${DATA_DIR}/icons/hicolor/512x512/apps"

DESKTOP_DEST="${DATA_DIR}/applications/${APP_ID}.desktop"
METAINFO_DEST="${DATA_DIR}/metainfo/${APP_ID}.metainfo.xml"
ICON_DEST="${DATA_DIR}/icons/hicolor/512x512/apps/${APP_ID}.png"

install -m 0755 "${BIN_SRC}" "${BIN_DEST}"
install -m 0644 "${ICON_SRC}" "${ICON_DEST}"

if [[ -f "${METAINFO_SRC}" ]]; then
  install -m 0644 "${METAINFO_SRC}" "${METAINFO_DEST}"
fi

# Write .desktop entry pointing to the installed per-user binary so desktop launchers
# find daX even when ~/.local/bin is not in the graphical session's default PATH.
TMP_DESKTOP="$(mktemp "${DATA_DIR}/applications/.${APP_ID}.desktop.XXXXXX")"
trap 'rm -f "${TMP_DESKTOP}"' EXIT

while IFS= read -r line || [[ -n "${line}" ]]; do
  case "${line}" in
    "Exec=dax %F")
      printf 'Exec=%s %%F\n' "${EXEC_BIN}"
      ;;
    "Exec=dax --new-window")
      printf 'Exec=%s --new-window\n' "${EXEC_BIN}"
      ;;
    "TryExec=dax")
      printf 'TryExec=%s\n' "${TRY_EXEC}"
      ;;
    *)
      printf '%s\n' "${line}"
      ;;
  esac
done < "${DESKTOP_SRC}" > "${TMP_DESKTOP}"

chmod 0644 "${TMP_DESKTOP}"
mv -f "${TMP_DESKTOP}" "${DESKTOP_DEST}"
trap - EXIT

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "${DATA_DIR}/applications" >/dev/null 2>&1 || true
fi

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t "${DATA_DIR}/icons/hicolor" >/dev/null 2>&1 || true
fi

echo "daX installed successfully:"
echo "  Binary:   ${BIN_DEST}"
echo "  Desktop:  ${DESKTOP_DEST}"
echo "  Icon:     ${ICON_DEST}"

case ":${PATH}:" in
  *":${BIN_DIR}:"*) ;;
  *)
    echo ""
    echo "Note: ${BIN_DIR} is not currently in your PATH."
    echo "Add this line to your shell profile (~/.bashrc, ~/.zshrc, or ~/.profile):"
    printf '  export PATH=%q:"$PATH"\n' "${BIN_DIR}"
    ;;
esac
