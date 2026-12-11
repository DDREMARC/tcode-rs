# Contribuir a T-CODE

Gracias por querer ayudar. Toda ayuda suma: reportar errores, proponer ideas, mejorar la documentación o enviar código.

## Reportar un error o pedir algo

Abre un [issue](https://github.com/DDREMARC/tcode-rs/issues/new/choose) con la plantilla que corresponda. Indica tu sistema operativo, la terminal que usas y los pasos para reproducir el problema.

## Enviar cambios

1. Haz un fork y crea una rama desde `main`.
2. Prepara el entorno: [Rust](https://rustup.rs) actualizado y un compilador de C (`gcc` en Linux, Build Tools en Windows, `xcode-select --install` en macOS).
3. Antes de abrir el pull request, comprueba que pase todo:

   ```bash
   cargo fmt --check
   cargo clippy --all-targets -- -D warnings
   cargo test
   ```

4. Explica en el pull request qué cambia y por qué. Si cambia algo visible, adjunta una captura.

## Estilo del código

- Sin comentarios ni docstrings: el código debe explicarse con buenos nombres y funciones cortas.
- Cada cambio de comportamiento lleva su prueba.
- No se añaden dependencias sin una buena razón: T-CODE debe seguir siendo ligero.

## Conducta

Al participar aceptas el [código de conducta](CODE_OF_CONDUCT.md).
