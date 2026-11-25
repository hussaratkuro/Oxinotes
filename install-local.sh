#!/usr/bin/env bash
# Builds Oxinotes and installs it for this user so it shows up in rofi (and
# every other app launcher). The command name comes from Cargo.toml's `name`.
set -euo pipefail

project_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$project_dir"
name="$(sed -n 's/^name *= *"\(.*\)"/\1/p' Cargo.toml | head -1)"
export PATH="$HOME/.cargo/bin:$PATH"

cargo build --release
install -Dm755 "target/release/$name" "$HOME/.local/bin/$name"
install -Dm644 oxinotes.png "$HOME/.local/share/icons/$name/$name.png"
mkdir -p "$HOME/.local/share/applications"
cat > "$HOME/.local/share/applications/$name.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Oxinotes
GenericName=Handwritten notes
Comment=Handwritten notes with stylus pressure on blank, lined, squared or dotted pages
Exec=$HOME/.local/bin/$name %f
TryExec=$HOME/.local/bin/$name
Icon=$HOME/.local/share/icons/$name/$name.png
Terminal=false
Categories=Office;Graphics;Utility;
Keywords=notes;notebook;handwriting;stylus;pen;draw;sketch;highlighter;
StartupNotify=true
StartupWMClass=$name
EOF

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$HOME/.local/share/applications"
fi

echo "Installed $name in $HOME/.local/bin (rofi lists it as \"Oxinotes\")"
