#!/usr/bin/env bash
# Install the `4harness` binary onto your PATH so you can run it from any directory.
#
#   ./install.sh            # build + install to ~/.cargo/bin (via `cargo install`)
#   ./install.sh --uninstall
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CONFIG_DIR="${HARNESS_HOME:-${XDG_CONFIG_HOME:-$HOME/.config}/harness}"
CARGO_BIN="${CARGO_HOME:-$HOME/.cargo}/bin"

if [[ "${1:-}" == "--uninstall" ]]; then
  cargo uninstall harness-cli
  echo "Removed 4harness binary. Config left in place at: $CONFIG_DIR"
  exit 0
fi

if ! command -v cargo >/dev/null 2>&1; then
  echo "error: cargo not found. Install Rust from https://rustup.rs first." >&2
  exit 1
fi

echo "==> Building and installing 4harness (release)..."
cargo install --path "$REPO_DIR/crates/harness-cli" --locked --force

# Global .env so the API key is found no matter which directory you run from.
mkdir -p "$CONFIG_DIR"
if [[ ! -f "$CONFIG_DIR/.env" ]]; then
  if [[ -f "$REPO_DIR/.env" ]]; then
    cp "$REPO_DIR/.env" "$CONFIG_DIR/.env"
    echo "==> Copied existing repo .env to $CONFIG_DIR/.env"
  else
    cp "$REPO_DIR/.env.example" "$CONFIG_DIR/.env"
    echo "==> Created $CONFIG_DIR/.env — edit it and set OPENAI_API_KEY"
  fi
  chmod 600 "$CONFIG_DIR/.env"
else
  echo "==> Keeping existing $CONFIG_DIR/.env"
fi

case ":$PATH:" in
  *":$CARGO_BIN:"*)
    echo "==> Done. Run \`4harness doctor\` from any directory to verify."
    ;;
  *)
    echo
    echo "NOTE: $CARGO_BIN is not on your PATH. Add this to your shell profile (~/.zshrc):"
    echo "    export PATH=\"$CARGO_BIN:\$PATH\""
    echo "Then open a new terminal and run \`4harness doctor\`."
    ;;
esac
