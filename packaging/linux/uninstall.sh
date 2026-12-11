#!/usr/bin/env bash
set -euo pipefail

# Per-user Linux uninstaller for daX.
# Pass --purge to also remove user configuration in ${XDG_CONFIG_HOME:-$HOME/.config}/daX.

PURGE=0
for arg in "$@"; do
  case "${arg}" in
    --purge)
      PURGE=1
      ;;
    -h|--help)
      echo "Usage: $0 [--purge]"
      echo "  --purge   Also delete user settings and shell hooks in ~/.config/daX"
      exit 0
      ;;
    *)
      echo "error: unknown option '${arg}'" >&2
      exit 1
      ;;
  esac
done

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

if [[ -n "${XDG_CONFIG_HOME:-}" && "${XDG_CONFIG_HOME}" == /* ]]; then
  CONFIG_DIR="${XDG_CONFIG_HOME}/daX"
else
  CONFIG_DIR="${HOME}/.config/daX"
fi

if [[ "$PURGE" -eq 1 ]]; then
  config_parent="$(realpath -m -- "$(dirname -- "$CONFIG_DIR")")"
  if [[ -z ${config_parent//\//} ]]; then
    echo "error: refusing to purge configuration directly under /" >&2
    exit 1
  fi
  CONFIG_DIR="$config_parent/daX"
fi

APP_ID="com.oscarge11.dax"

rm -f \
  "${BIN_DIR}/dax" \
  "${DATA_DIR}/applications/${APP_ID}.desktop" \
  "${DATA_DIR}/metainfo/${APP_ID}.metainfo.xml" \
  "${DATA_DIR}/icons/hicolor/512x512/apps/${APP_ID}.png"

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "${DATA_DIR}/applications" >/dev/null 2>&1 || true
fi

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t "${DATA_DIR}/icons/hicolor" >/dev/null 2>&1 || true
fi

if [[ "${PURGE}" -eq 1 ]]; then
  rm -rf --one-file-system -- "${CONFIG_DIR}"
  echo "daX uninstalled and configuration removed (${CONFIG_DIR})."
else
  echo "daX uninstalled."
  if [[ -d "${CONFIG_DIR}" ]]; then
    echo "User settings preserved in ${CONFIG_DIR} (pass --purge to remove)."
  fi
fi
