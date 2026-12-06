# T-CODE

Editor de código para la terminal: explorador de archivos, editor con pestañas y resaltado, terminal integrada y gestor de proyectos.

## Instalar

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
tcode-rs              # elegir proyecto
tcode-rs mi-carpeta   # abrir una carpeta
```

| Tecla | Acción |
|---|---|
| F1 | ayuda |
| F2 / F3 / F4 | archivos / editor / terminal |
| F6 | proyectos |
| F7 | ejecutar el archivo abierto |
| F8 | terminal abajo o a la derecha |
| F9 | cambiar tema |
| Ctrl+Q | salir |

En el explorador: `n` archivo, `N` carpeta, `R` renombrar, `Supr` borrar, `/` buscar.

En el editor: `Ctrl+S` guardar, `Ctrl+F` buscar, `Ctrl+W` cerrar pestaña.

## Personalizar

Los archivos están en `~/.config/tcode/` (en Windows, `%APPDATA%\tcode\`).

- `logo.txt`: el dibujo del logo; la línea `colors:` define los colores.
- `state.json`: agrega `"icons": false` dentro de `"ui"` si no usas una [Nerd Font](https://www.nerdfonts.com) y ves cuadritos.

## Licencia

[MIT](LICENSE) © 2026 DDREMARC
