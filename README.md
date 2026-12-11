# T-CODE

Editor de código para la terminal: explorador de archivos, editor con pestañas y resaltado, terminal integrada y gestor de proyectos.

## Instalar con un comando

No hace falta Rust ni Visual Studio: se baja el programa ya compilado.

**Windows** (PowerShell):

```powershell
irm https://raw.githubusercontent.com/DDREMARC/tcode-rs/main/install.ps1 | iex
```

**Linux / macOS:**

```bash
curl -fsSL https://raw.githubusercontent.com/DDREMARC/tcode-rs/main/install.sh | sh
```

Después escribe `tcode` en la terminal.

## Descargar a mano

En [Releases](https://github.com/DDREMARC/tcode-rs/releases) baja el archivo de tu sistema y ábrelo con doble clic. Se abre la terminal con T-CODE adentro; no hace falta Rust.

- **Windows:** `TCode-windows-x64.exe`. La terminal interna usa PowerShell.
- **Linux:** `TCode-linux-x64` (antes: `chmod +x TCode-linux-x64`).
- **macOS (Apple Silicon):** `TCode-macos-arm64` (la primera vez: clic derecho → Abrir).

Para abrir una carpeta directo, arrástrala sobre el archivo. Ejecutar (F7) usa los lenguajes instalados en esa PC (Python, Java, Node…), y clonar usa `git` y `gh`.

## Instalar desde el código

Necesitas [Rust](https://rustup.rs) actualizado y Git.

- **Linux:** además, un compilador de C (`gcc`).
- **Windows:** además, las *Build Tools* de Visual Studio (el instalador de Rust las ofrece). Todavía sin probar.
- **macOS:** además, `xcode-select --install`. Todavía sin probar.

```bash
cargo install --git https://github.com/DDREMARC/tcode-rs --locked
```

Para actualizar, repite el comando con `--force`.

## Usar

```bash
tcode                 # elegir proyecto
tcode mi-carpeta      # abrir una carpeta
```

| Tecla | Acción |
|---|---|
| F1 | ayuda |
| F2 / F3 / F4 | archivos / editor / terminal |
| F6 | proyectos |
| F7 | ejecutar el archivo abierto |
| F8 | terminal abajo o a la derecha |
| F9 | cambiar tema |
| Ctrl+B | mostrar u ocultar archivos |
| Ctrl+J | mostrar u ocultar la terminal |
| Ctrl+K | modo zen: solo el editor (otra vez para volver) |
| Ctrl+Q | salir |

La barra de arriba tiene F1, F6, F3 y F4 (resalta el panel activo). La fila de abajo muestra las acciones del panel enfocado y se pueden pulsar con el ratón. F2 y F4 vuelven a mostrar un panel oculto. Lo que ocultas se recuerda al volver a abrir.

En el explorador: `n` archivo, `N` carpeta, `R` renombrar, `Supr` borrar, `/` buscar, `r` recargar.

En el editor: `Ctrl+S` guardar, `Ctrl+F` buscar, `Ctrl+W` cerrar pestaña.

## Personalizar

Los archivos están en `~/.config/tcode/` (en Windows, `%APPDATA%\tcode\`).

- `logo.txt`: el dibujo del logo; la línea `colors:` define los colores.
- `state.json`: agrega `"icons": false` dentro de `"ui"` si no usas una [Nerd Font](https://www.nerdfonts.com) y ves cuadritos.

## Publicar una versión

```bash
git tag v0.1.0 && git push origin v0.1.0
```

GitHub Actions compila para Windows, Linux y macOS, corre las pruebas y sube los archivos a Releases.

## Licencia

[MIT](LICENSE) © 2026 DDREMARC
