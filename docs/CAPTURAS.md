# Capturas para el README

Guarda los archivos en `docs/img/` con estos nombres y avísame para añadirlos al README.

| Archivo | Qué mostrar |
|---|---|
| `proyectos.png` | Pantalla de proyectos con un proyecto seleccionado y su vista previa |
| `editor.png` | Editor con un archivo HTML o Rust abierto, el explorador a la izquierda y la terminal abajo |
| `zen.png` | El mismo archivo en modo zen (Ctrl+K) |
| `guias.png` | Detalle de las guías de sangría y del par de llaves o etiquetas resaltado |
| `demo.gif` | 15 a 20 segundos: elegir proyecto, abrir un archivo, editar, F4, F7 y Ctrl+K |

## Cómo capturar en Linux

Captura de pantalla de una ventana con Spectacle: `spectacle -a -b -n -o docs/img/editor.png` (ventana activa, sin avisos).

Para el GIF, graba la ventana con Spectacle (modo grabación de pantalla, guarda un `.webm`) y conviértelo:

```bash
ffmpeg -i grabacion.webm -vf "fps=12,scale=900:-1:flags=lanczos,split[a][b];[a]palettegen[p];[b][p]paletteuse" docs/img/demo.gif
```

Mantén el GIF por debajo de unos 5 MB para que GitHub lo cargue rápido. Antes de capturar, cierra cualquier cosa privada que se vea en la ventana (rutas de otros proyectos, nombres de repos).
