#!/usr/bin/env sh
set -eu

REPO="decocereus/kalam"
INSTALL_DIR="${KALAM_INSTALL_DIR:-$HOME/.local/bin}"

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  Darwin) OS_TAG="apple-darwin" ;;
  Linux)  OS_TAG="unknown-linux-gnu" ;;
  *) echo "Unsupported OS: $OS" >&2; exit 1 ;;
esac

case "$ARCH" in
  arm64|aarch64) ARCH_TAG="aarch64" ;;
  x86_64|amd64)  ARCH_TAG="x86_64" ;;
  *) echo "Unsupported architecture: $ARCH" >&2; exit 1 ;;
esac

TARGET="${ARCH_TAG}-${OS_TAG}"
URL="https://github.com/${REPO}/releases/latest/download/kalam-${TARGET}.tar.gz"

mkdir -p "$INSTALL_DIR"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "Downloading kalam (${TARGET})..." >&2
if ! curl -fsSL "$URL" -o "$TMP_DIR/kalam.tar.gz"; then
  echo "No prebuilt binary found at $URL." >&2
  echo "Install from source instead: cargo install --git https://github.com/${REPO}" >&2
  exit 1
fi

tar -xzf "$TMP_DIR/kalam.tar.gz" -C "$TMP_DIR"
install -m 755 "$TMP_DIR/kalam" "$INSTALL_DIR/kalam"
echo "Installed kalam to ${INSTALL_DIR}/kalam" >&2
echo "Run 'kalam setup' to download Cadence-9B and get started." >&2
