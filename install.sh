#!/bin/sh
# Instala TCode en Linux o macOS: baja el binario de la última versión a ~/.local/bin.
# Uso: curl -fsSL https://raw.githubusercontent.com/DDREMARC/tcode-rs/main/install.sh | sh
set -e
repo=DDREMARC/tcode-rs
case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) asset=TCode-linux-x64 ;;
    Darwin-arm64) asset=TCode-macos-arm64 ;;
    *) echo "Sistema no soportado: $(uname -s) $(uname -m)"; exit 1 ;;
esac
dir="$HOME/.local/bin"
mkdir -p "$dir"
echo "Descargando TCode..."
curl -fsSL "https://github.com/$repo/releases/latest/download/$asset" -o "$dir/tcode"
chmod +x "$dir/tcode"
case ":$PATH:" in
    *":$dir:"*) ;;
    *) echo "Agrega $dir a tu PATH (por ejemplo en ~/.bashrc): export PATH=\"$dir:\$PATH\"" ;;
esac
echo "Listo. Escribe: tcode"
