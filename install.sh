#!/bin/sh
# Instala TCode en Linux o macOS: baja el binario de la última versión a ~/.local/bin.
# Uso: curl -fsSL https://raw.githubusercontent.com/DDREMARC/tcode-rs/main/install.sh | sh
set -e
repo=DDREMARC/tcode-rs

termux() {
    [ -n "$TERMUX_VERSION" ] && return 0
    [ "$(uname -o 2>/dev/null)" = Android ] && return 0
    case "$PREFIX" in
        *com.termux*) return 0 ;;
    esac
    return 1
}

if termux; then
    prefix="${PREFIX:-/data/data/com.termux/files/usr}"
    if ! command -v cargo >/dev/null 2>&1 || ! command -v git >/dev/null 2>&1; then
        echo "Instalando rust y git con pkg..."
        pkg install -y rust git
    fi
    if command -v termux-wake-lock >/dev/null 2>&1; then
        termux-wake-lock
    fi
    echo "Compilando TCode: en el teléfono tarda varios minutos..."
    cargo install --git "https://github.com/$repo" --locked --profile termux -j2 --root "$prefix"
    if command -v termux-wake-unlock >/dev/null 2>&1; then
        termux-wake-unlock
    fi
    echo "Listo. Escribe: tcode"
    echo "Para copiar y pegar con Android instala la app Termux:API y luego: pkg install termux-api"
    exit 0
fi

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
