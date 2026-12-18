# Cambios

Formato basado en [Keep a Changelog](https://keepachangelog.com/es-ES/1.1.0/). Versiones según [SemVer](https://semver.org/lang/es/).

## [Sin publicar]

### Añadido
- Ocultar y mostrar el explorador y la terminal, y modo zen con solo el editor.
- Guías de sangría, resaltado de la línea actual y de pares de llaves y etiquetas HTML.
- Pantalla de proyectos con búsqueda, vista previa y botones de acción.
- Guía de contribución, código de conducta, plantillas de issues y CI.
- Android con Termux: perfil de compilación `termux` (más liviano que `--release`), instalador `install.sh` que detecta Termux y compila desde el código, y sección de Termux en el README.
- Terminal: shell explícita en Termux, tomada de `$SHELL` o, si no está, de `$PREFIX/bin/bash`.
- Menú táctil F10 con las acciones de las teclas de función.
- Pantallas cortas y angostas: se ve solo el panel enfocado; con menos de 70 columnas el explorador ocupa como máximo el 35 % del ancho.
- Pestañas táctiles: se arrastran para cambiarlas de orden, la fila se desplaza sola con las marcas ‹ ›, y cada una tiene un × para cerrarla respetando el aviso de cambios sin guardar.
- Toque: divisores con zona de toque más ancha, objetivos de al menos 3 celdas y etiquetas con puntos suspensivos cuando no caben.

### Cambiado
- Barra superior con 4 atajos; el resto aparece abajo según el panel enfocado.
- Android: el portapapeles no usa `arboard`; usa `termux-clipboard-set` y `termux-clipboard-get` (Termux:API). Los comandos externos del portapapeles tienen un límite de 3 s.

### Corregido
- La terminal integrada ya no pierde contenido al cambiar de tamaño.
- Alineación de caracteres anchos en la terminal integrada.

**Estado (Android):** en la PC, las pruebas del host pasan (134), `cargo fmt --check` y clippy con `-D warnings` no dan errores. La compilación para Android no está verificada. Una compilación anterior, sin estos cambios, del binario estático aarch64-musl se probó en el Ubuntu de proot de Zafiro en un teléfono real: arranca, abre y guarda archivos, muestra el panel de terminal y Ctrl+Q funciona. Los cambios táctiles nuevos no se han probado en teléfono.

## [0.1.0]

- Primera versión: explorador, editor con pestañas y resaltado, terminal integrada y gestor de proyectos.
