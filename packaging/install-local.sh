#!/usr/bin/env bash
# User-local install for Omarchy / Arch desktops (no sudo required).
# Installs binaries to ~/.local/bin, assets to ~/.local/share/chess-study/{pieces,textures},
# and the desktop launcher + icon so Walker and GTK find Chess Study automatically.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${HOME}/.local/bin"
SHARE_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}"
APP_DIR="${SHARE_DIR}/applications"
ICON_DIR="${SHARE_DIR}/icons/hicolor/scalable/apps"
ASSET_DIR="${SHARE_DIR}/chess-study"

APP_BIN="${REPO_ROOT}/crates/chess-app/target/release/chess-study"
CLI_BIN="${REPO_ROOT}/target/release/chess-study-cli"

if [[ ! -x "${APP_BIN}" || ! -x "${CLI_BIN}" ]]; then
  echo "Release binaries missing; building first..." >&2
  export PATH="${HOME}/.cargo/bin:${PATH}"
  (cd "${REPO_ROOT}" && cargo build --release --locked --workspace && cargo build --release --locked --manifest-path crates/chess-app/Cargo.toml)
fi

install -Dm755 "${APP_BIN}" "${BIN_DIR}/chess-study"
install -Dm755 "${CLI_BIN}" "${BIN_DIR}/chess-study-cli"

install -dm755 "${ASSET_DIR}/pieces" "${ASSET_DIR}/textures"
install -m644 "${REPO_ROOT}/assets/pieces/"*.svg "${ASSET_DIR}/pieces/"
install -m644 "${REPO_ROOT}/assets/textures/"*.jpg "${ASSET_DIR}/textures/"

install -Dm644 "${REPO_ROOT}/assets/icons/dev.orderandchaos.ChessStudy.svg" \
  "${ICON_DIR}/dev.orderandchaos.ChessStudy.svg"

install -dm755 "${APP_DIR}"
sed "s|^Exec=chess-study$|Exec=${BIN_DIR}/chess-study|" \
  "${REPO_ROOT}/packaging/arch/dev.orderandchaos.ChessStudy.desktop" \
  > "${APP_DIR}/dev.orderandchaos.ChessStudy.desktop"
chmod 644 "${APP_DIR}/dev.orderandchaos.ChessStudy.desktop"

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "${APP_DIR}" 2>/dev/null || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t "${SHARE_DIR}/icons/hicolor" 2>/dev/null || true
fi

echo "Installed Chess Study to ${BIN_DIR}/chess-study"
echo "Desktop entry: ${APP_DIR}/dev.orderandchaos.ChessStudy.desktop"
echo "Assets: ${ASSET_DIR}/{pieces,textures}"
