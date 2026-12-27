#!/bin/sh
# Installs Pane Viewer for the current user (~/.local).
#   curl -fsSL https://raw.githubusercontent.com/mellecs/pane-viewer/main/install.sh | sh
# Options: --uninstall, --build (compile from a checkout instead of downloading).
set -eu

main() {
    bin="$HOME/.local/bin/pane-viewer"
    data="${XDG_DATA_HOME:-$HOME/.local/share}"
    desktop="$data/applications/pane-viewer.desktop"
    icon="$data/icons/hicolor/512x512/apps/pane-viewer.png"

    case "${1:-}" in
    --uninstall)
        rm -f "$bin" "$desktop" "$icon"
        update-desktop-database "$data/applications" 2>/dev/null || true
        echo "Pane Viewer removed."
        return
        ;;
    --build)
        cd "$(dirname "$0")"
        cargo build --release --locked
        put target/release/pane-viewer assets/icon.png data/pane-viewer.desktop
        ;;
    "") download ;;
    *)
        echo "Unknown option: $1" >&2
        exit 1
        ;;
    esac

    echo "Pane Viewer installed in $bin"
    case ":$PATH:" in
    *":$HOME/.local/bin:"*) ;;
    *) echo "Note: ~/.local/bin is not in your PATH; open it from the applications menu." ;;
    esac
}

download() {
    if [ "$(uname -s)-$(uname -m)" != "Linux-x86_64" ]; then
        echo "Only Linux x86_64 builds are published. Use --build from a checkout." >&2
        exit 1
    fi
    name=pane-viewer-linux-x86_64
    url="https://github.com/mellecs/pane-viewer/releases/latest/download"
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    curl -fL --progress-bar -o "$tmp/$name.tar.gz" "$url/$name.tar.gz"
    curl -fsSL -o "$tmp/SHA256SUMS" "$url/SHA256SUMS"
    (cd "$tmp" && grep " $name.tar.gz\$" SHA256SUMS | sha256sum -c - >/dev/null) || {
        echo "Checksum mismatch, nothing was installed." >&2
        exit 1
    }
    tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
    put "$tmp/$name/pane-viewer" "$tmp/$name/pane-viewer.png" "$tmp/$name/pane-viewer.desktop"
}

# put BINARY ICON DESKTOP
put() {
    install -Dm755 "$1" "$bin"
    install -Dm644 "$2" "$icon"
    install -Dm644 "$3" "$desktop"
    # Absolute path: ~/.local/bin may not be in the session's PATH.
    sed -i "s|^Exec=pane-viewer|Exec=\"$bin\"|" "$desktop"
    update-desktop-database "$data/applications" 2>/dev/null || true
}

main "$@"
