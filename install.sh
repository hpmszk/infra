#!/bin/sh
# Installs the latest infra release (or INFRA_VERSION=vX.Y.Z) for macOS or Linux.
#   curl -fsSL https://raw.githubusercontent.com/hpmszk/infra/main/install.sh | sh
# Installs to $INFRA_INSTALL_DIR, default ~/.local/bin.
set -eu

REPO="hpmszk/infra"
DIR="${INFRA_INSTALL_DIR:-$HOME/.local/bin}"

say() { printf '\033[1;34m==>\033[0m %s\n' "$*"; }
die() { printf '\033[1;31merror:\033[0m %s\n' "$*" >&2; exit 1; }

case "$(uname -s)" in
  Darwin) os=apple-darwin ;;
  Linux) os=unknown-linux-musl ;;
  *) die "unsupported OS $(uname -s); build from source: cargo install --git https://github.com/$REPO" ;;
esac
case "$(uname -m)" in
  x86_64 | amd64) arch=x86_64 ;;
  arm64 | aarch64) arch=aarch64 ;;
  *) die "unsupported CPU $(uname -m)" ;;
esac
target="$arch-$os"
asset="infra-$target.tar.gz"
if [ -n "${INFRA_VERSION:-}" ]; then
  base="https://github.com/$REPO/releases/download/$INFRA_VERSION"
else
  base="https://github.com/$REPO/releases/latest/download"
fi

command -v curl >/dev/null || die "curl is required"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

say "Downloading $asset"
curl -fsSL "$base/$asset" -o "$tmp/$asset" || die "download failed: $base/$asset"
curl -fsSL "$base/$asset.sha256" -o "$tmp/$asset.sha256" || die "checksum download failed"

expected="$(cut -d' ' -f1 "$tmp/$asset.sha256")"
if command -v sha256sum >/dev/null; then
  actual="$(sha256sum "$tmp/$asset" | cut -d' ' -f1)"
else
  actual="$(shasum -a 256 "$tmp/$asset" | cut -d' ' -f1)"
fi
[ "$expected" = "$actual" ] || die "checksum mismatch for $asset"

tar -xzf "$tmp/$asset" -C "$tmp"
mkdir -p "$DIR"
install -m 755 "$tmp/infra-$target/infra" "$DIR/infra"
say "Installed $("$DIR/infra" --version) to $DIR/infra"

case ":$PATH:" in
  *":$DIR:"*) ;;
  *)
    printf '\nAdd %s to your PATH, e.g.:\n' "$DIR"
    printf '  echo %s >> ~/.zshrc\n' "'export PATH=\"$DIR:\$PATH\"'"
    ;;
esac
printf '\nNext: infra setup\n'
