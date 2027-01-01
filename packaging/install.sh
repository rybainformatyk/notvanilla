#!/usr/bin/env bash
# Instaluje NotVanilla dla bieżącego użytkownika (bez sudo) i dodaje do menu aplikacji.
# Działa w rozpakowanym archiwum z wydania oraz w kodzie źródłowym (wtedy najpierw buduje program).
# Użycie: ./install.sh [--uninstall]
set -euo pipefail

bin="$HOME/.local/bin"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
desktop="$data/applications/notvanilla.desktop"
icon="$data/icons/hicolor/256x256/apps/notvanilla.png"

refresh_menu() {
    if command -v update-desktop-database >/dev/null; then
        update-desktop-database "$data/applications" || true
    fi
}

if [[ "${1:-}" == "--uninstall" ]]; then
    rm -f "$bin/nv" "$bin/notvanilla" "$desktop" "$icon"
    refresh_menu
    echo "Usunięto NotVanilla. Mody w grach pozostały bez zmian."
    exit 0
fi

here=$(cd "$(dirname "$0")" && pwd)
if [[ -x "$here/notvanilla" ]]; then
    programs="$here"
    png="$here/notvanilla.png"
else
    cd "$here/.."
    cargo build --release --locked -p modnet -p modnet-gui
    programs=$(cargo metadata --format-version 1 --no-deps --locked |
        python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')/release
    png=crates/gui/assets/notvanilla.png
fi

install -Dm755 -t "$bin" "$programs/nv" "$programs/notvanilla"
install -Dm644 "$png" "$icon"
mkdir -p "$(dirname "$desktop")"
# Pełna ścieżka, bo ~/.local/bin nie zawsze jest w PATH menu.
sed "s|^Exec=notvanilla|Exec=\"$bin/notvanilla\"|" "$here/notvanilla.desktop" > "$desktop"
refresh_menu
echo "Gotowe. Znajdziesz NotVanilla w menu aplikacji."
