#!/bin/sh
# Install the `4harness` command. Rust is not required.
#
#   curl -fsSL https://github.com/Lesedi-coder07/4harness/releases/latest/download/install.sh | sh
#
#   ./install.sh                 # download the latest release for this machine
#   ./install.sh --from-source   # build this checkout instead (needs Rust)
#   ./install.sh --uninstall
#
# HARNESS_VERSION       release to install, such as v0.1.0 (default: latest)
# HARNESS_INSTALL_DIR   where to put the binary (default: ~/.local/bin)
# HARNESS_DOWNLOAD_URL  folder to download from, for an internal mirror
set -eu

REPO_URL="https://github.com/Lesedi-coder07/4harness"

fail() {
  echo "error: $*" >&2
  exit 1
}

need() {
  command -v "$1" >/dev/null 2>&1 || fail "$1 is required but was not found."
}

detect_target() {
  os="$(uname -s)"
  arch="$(uname -m)"
  case "$os" in
    Darwin)
      # A shell running under Rosetta reports x86_64 on Apple Silicon.
      if [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = "1" ]; then arch=arm64; fi
      suffix=apple-darwin
      ;;
    Linux) suffix=unknown-linux-musl ;;
    *) fail "there is no prebuilt binary for $os. Supported: macOS and Linux." ;;
  esac
  case "$arch" in
    arm64 | aarch64) echo "aarch64-$suffix" ;;
    x86_64 | amd64) echo "x86_64-$suffix" ;;
    *) fail "there is no prebuilt binary for $os on $arch. Build with ./install.sh --from-source." ;;
  esac
}

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d ' ' -f 1
  else
    need shasum
    shasum -a 256 "$1" | cut -d ' ' -f 1
  fi
}

download() {
  curl -fsSL --retry 3 --proto-redir '=https' -o "$2" "$1" || fail "could not download $1"
}

# Put the binary $1 in place. The rename is atomic, so a running 4harness is not disturbed.
place_binary() {
  mkdir -p "$INSTALL_DIR"
  cp "$1" "$INSTALL_DIR/.4harness.new"
  chmod 755 "$INSTALL_DIR/.4harness.new"
  mv -f "$INSTALL_DIR/.4harness.new" "$INSTALL_DIR/4harness"
}

# Global .env, so the API key is found no matter which directory you run from. $1 is the template.
create_config() {
  if [ -f "$CONFIG_DIR/.env" ]; then
    echo "==> Keeping existing $CONFIG_DIR/.env"
    return
  fi
  mkdir -p "$CONFIG_DIR"
  (umask 077 && cat "$1" >"$CONFIG_DIR/.env")
  echo "==> Created $CONFIG_DIR/.env. Edit it and set OPENAI_API_KEY."
}

install_release() {
  need curl
  need tar
  target="$(detect_target)"
  name="4harness-$target"
  version="${HARNESS_VERSION:-latest}"
  if [ -n "${HARNESS_DOWNLOAD_URL:-}" ]; then
    base="${HARNESS_DOWNLOAD_URL%/}"
  elif [ "$version" = latest ]; then
    base="$REPO_URL/releases/latest/download"
  else
    base="$REPO_URL/releases/download/v${version#v}"
  fi

  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  trap 'exit 1' HUP INT TERM

  echo "==> Downloading $name..."
  download "$base/$name.tar.gz" "$tmp/$name.tar.gz"
  download "$base/$name.tar.gz.sha256" "$tmp/$name.tar.gz.sha256"
  expected="$(cut -d ' ' -f 1 "$tmp/$name.tar.gz.sha256")"
  actual="$(sha256_of "$tmp/$name.tar.gz")"
  if [ -z "$expected" ] || [ "$expected" != "$actual" ]; then
    fail "checksum mismatch for $name.tar.gz (expected $expected, got $actual). Nothing was installed."
  fi

  tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
  installed="$("$tmp/$name/4harness" --version)" || fail "the downloaded binary does not run on this machine."
  place_binary "$tmp/$name/4harness"
  echo "==> Installed $installed to $INSTALL_DIR/4harness"
  create_config "$tmp/$name/.env.example"
}

install_from_source() {
  repo_dir="$(cd "$(dirname "$0")" && pwd)"
  [ -f "$repo_dir/crates/harness-cli/Cargo.toml" ] ||
    fail "--from-source must be run as ./install.sh from a checkout of $REPO_URL"
  command -v cargo >/dev/null 2>&1 || fail "cargo not found. Install Rust from https://rustup.rs first."

  echo "==> Building 4harness (release)..."
  target_dir="${CARGO_TARGET_DIR:-$repo_dir/target}"
  cargo build --release --locked --manifest-path "$repo_dir/Cargo.toml" -p harness-cli --target-dir "$target_dir"
  place_binary "$target_dir/release/4harness"
  echo "==> Installed to $INSTALL_DIR/4harness"
  if [ -f "$repo_dir/.env" ]; then
    create_config "$repo_dir/.env"
  else
    create_config "$repo_dir/.env.example"
  fi
}

uninstall() {
  rm -f "$INSTALL_DIR/4harness"
  # Earlier versions of this script installed with cargo.
  if [ -f "$CARGO_BIN/4harness" ] && command -v cargo >/dev/null 2>&1; then
    cargo uninstall harness-cli
  fi
  echo "Removed the 4harness binary. Config left in place at: $CONFIG_DIR"
}

check_path() {
  found="$(command -v 4harness || true)"
  if [ "$found" = "$INSTALL_DIR/4harness" ]; then
    echo "==> Done. Run \`4harness doctor\` from any directory to verify."
    return
  fi
  echo
  if [ -n "$found" ]; then
    echo "NOTE: another copy at $found comes first on your PATH and will run instead."
    if [ "$found" = "$CARGO_BIN/4harness" ]; then
      echo "It is from an earlier install. Remove it with: cargo uninstall harness-cli"
    fi
  fi
  case ":$PATH:" in
    *":$INSTALL_DIR:"*) ;;
    *)
      echo "NOTE: $INSTALL_DIR is not on your PATH. Add this to your shell profile (~/.zshrc or ~/.bashrc):"
      echo "    export PATH=\"$INSTALL_DIR:\$PATH\""
      ;;
  esac
  echo "Then open a new terminal and run \`4harness doctor\`."
}

# Everything runs from here, so a download cut off partway through does nothing.
main() {
  INSTALL_DIR="${HARNESS_INSTALL_DIR:-$HOME/.local/bin}"
  CONFIG_DIR="${HARNESS_HOME:-${XDG_CONFIG_HOME:-$HOME/.config}/harness}"
  CARGO_BIN="${CARGO_HOME:-$HOME/.cargo}/bin"

  case "${1:-}" in
    "") install_release ;;
    --from-source) install_from_source ;;
    --uninstall)
      uninstall
      return
      ;;
    *) fail "unknown option: $1 (expected --from-source or --uninstall)" ;;
  esac
  check_path
}

main "$@"
