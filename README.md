# T-CODE

T-CODE es un editor de código que corre dentro de la terminal. Trae lo que se usa a diario en un solo programa: explorador de archivos, editor con pestañas y resaltado de sintaxis, terminal integrada y un selector de proyectos conectado a GitHub. Es de código abierto, está escrito en Rust y es un solo ejecutable que ocupa unos 60 MB de RAM en reposo. Funciona en Linux, Windows y macOS.

- Proyectos: abre una carpeta, clona un repositorio por URL o elige uno de tus repos de GitHub. Ves la rama y el último commit antes de entrar.
- Editor: pestañas, deshacer y rehacer, buscar, guías de sangría y resaltado de los pares de llaves y de las etiquetas HTML.
- Terminal integrada: usa tu shell y se adapta al tamaño de la ventana sin perder lo que ya escribiste.
- Paneles a tu medida: oculta el explorador o la terminal, o deja solo el código con el modo zen. Se recuerda al volver a abrir.
- Ejecutar: F7 corre el archivo abierto con los lenguajes que tengas instalados.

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

## Android (Termux)

En Android se compila en el propio teléfono dentro de [Termux](https://termux.dev). Todavía sin probar en todos los equipos. El instalador de un comando (`install.sh`) detecta Termux y hace estos pasos solo; a mano son:

```bash
pkg install rust git
git clone https://github.com/DDREMARC/tcode-rs
cd tcode-rs
termux-wake-lock              # que Android no duerma Termux mientras compila
cargo build --profile termux -j2
termux-wake-unlock
cp target/termux/tcode $PREFIX/bin/
```

- El perfil `termux` compila sin LTO y en paralelo, más rápido y con menos memoria que `--release`. `-j2` evita que el teléfono se quede sin RAM.
- El ejecutable queda en `target/termux/tcode`; al copiarlo a `$PREFIX/bin` basta con escribir `tcode`.
- Para copiar y pegar con el resto de Android instala la app Termux:API y `pkg install termux-api`. Sin ella el portapapeles funciona solo dentro de T-CODE.
- Sin teclas F: toca el chip **F10 menú** de la barra de arriba para ir a archivos, ejecutar, mover la terminal o cambiar el tema. Con el teclado en pantalla abierto se muestra solo el panel enfocado.
- Pestañas: se arrastran para cambiar su orden y la fila se desplaza sola; las marcas ‹ › indican que hay más pestañas a un lado. Cada una tiene su × para cerrarla, y T-CODE avisa si tiene cambios sin guardar.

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
| F10 | menú táctil con estas acciones |
| Ctrl+B | mostrar u ocultar archivos |
| Ctrl+J | mostrar u ocultar la terminal |
| Ctrl+K | modo zen: solo el editor (otra vez para volver) |
| Ctrl+Q | salir |

La barra de arriba tiene F1, F6, F3, F4 y F10 menú (resalta el panel activo). La fila de abajo muestra las acciones del panel enfocado y se pueden pulsar con el ratón. F2 y F4 vuelven a mostrar un panel oculto. Lo que ocultas se recuerda al volver a abrir.

En el explorador: `n` archivo, `N` carpeta, `R` renombrar, `Supr` borrar, `/` buscar, `r` recargar.

En el editor: `Ctrl+S` guardar, `Ctrl+F` buscar, `Ctrl+W` cerrar pestaña.

## Primeros pasos

1. Escribe `tcode` en una terminal. Se abre el selector de proyectos.
2. Elige un proyecto reciente con las flechas y pulsa Enter, o usa `/` para buscar por nombre. Con los botones de abajo (Tab para llegar a ellos) puedes abrir una carpeta, clonar un repositorio o ver tus repos de GitHub.
3. En el explorador (F2) muévete con las flechas y abre un archivo con Enter. Se abre en una pestaña del editor (F3).
4. Edita y guarda con Ctrl+S. Con Ctrl+F buscas dentro del archivo.
5. Abre la terminal integrada con F4 y trabaja sin salir del editor. F8 la mueve abajo o a la derecha.
6. Pulsa F7 para ejecutar el archivo abierto.
7. Cuando quieras ver solo el código, Ctrl+K activa el modo zen. Ctrl+B y Ctrl+J ocultan el explorador y la terminal por separado.
8. F9 cambia el tema, F1 abre la ayuda y F6 vuelve a los proyectos.

## Personalizar

Los archivos están en `~/.config/tcode/` (en Windows, `%APPDATA%\tcode\`).

- `logo.txt`: el dibujo del logo; la línea `colors:` define los colores.
- `state.json`: agrega `"icons": false` dentro de `"ui"` si no usas una [Nerd Font](https://www.nerdfonts.com) y ves cuadritos.

## Publicar una versión

```bash
git tag v0.1.0 && git push origin v0.1.0
```

GitHub Actions compila para Windows, Linux y macOS, corre las pruebas y sube los archivos a Releases.

## Apoyar el proyecto

T-CODE es gratis y lo mantiene una sola persona. Si te sirve y quieres ayudar a que siga creciendo, puedes donar:

- PayPal: [paypal.me/ddremarc](https://paypal.me/ddremarc)
- Bitcoin (red BTC): `bc1qunn2wug338z49y8d6ja97q0t4jgte7xay8sme7`
- Ethereum (red ERC20): `0xE70E5ff6D1812ed7ec270675d882425C5E42D5E9`

Contribuir con código, errores o ideas también cuenta: mira [CONTRIBUTING.md](CONTRIBUTING.md).

## Licencia

[MIT](LICENSE) © 2026 DDREMARC
