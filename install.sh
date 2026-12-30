#!/bin/sh
# Builds trkrs and installs it as the `trkrs` command.
set -eu
cd "$(dirname "$0")"

if [ -n "${TERMUX_VERSION:-}" ]; then
    root=$PREFIX
else
    root=$HOME/.local
fi

cargo install --path . --locked --force --root "$root"

case ":$PATH:" in
    *":$root/bin:"*) echo "Done. Type: trkrs" ;;
    *) echo "Installed to $root/bin, which is not on your PATH. Add this to your shell profile:"
       echo "  export PATH=\"$root/bin:\$PATH\"" ;;
esac
