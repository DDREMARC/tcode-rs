use std::fs;
use std::path::{Path, PathBuf};

use image::imageops::{self, FilterType};
use image::{ImageReader, Limits, RgbaImage};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

const MAX_BYTES: u64 = 30 * 1024 * 1024;
// Lado máximo de la copia que se guarda en memoria.
const MAX_SIDE: u32 = 1024;
const MAX_DIM: u32 = 20_000;
const MAX_ALLOC: u64 = 512 * 1024 * 1024;
// Por debajo de este alfa el píxel cuenta como transparente.
const ALPHA_MIN: u8 = 128;
const EXTENSIONS: [&str; 7] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico"];

// Imagen abierta en una pestaña, dibujada con medios bloques.
pub struct ImageView {
    path: PathBuf,
    name: String,
    size: (u32, u32),
    source: RgbaImage,
    cache: Option<((u16, u16), RgbaImage)>,
}

impl ImageView {
    pub fn is_image(path: &Path) -> bool {
        path.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
    }

    pub fn open(path: &Path) -> Result<Self, String> {
        let meta = fs::metadata(path).map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err("no es un archivo".into());
        }
        if meta.len() > MAX_BYTES {
            return Err("la imagen supera 30 MiB".into());
        }
        let full = Self::decode(path)?;
        let size = full.dimensions();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        Ok(Self {
            path: path.to_path_buf(),
            name,
            size,
            source: Self::shrink(full),
            cache: None,
        })
    }

    fn decode(path: &Path) -> Result<RgbaImage, String> {
        let bad = |e: &dyn std::fmt::Display| format!("imagen no válida: {e}");
        let mut reader = ImageReader::open(path).map_err(|e| e.to_string())?;
        reader = reader.with_guessed_format().map_err(|e| bad(&e))?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_DIM);
        limits.max_image_height = Some(MAX_DIM);
        limits.max_alloc = Some(MAX_ALLOC);
        reader.limits(limits);
        Ok(reader.decode().map_err(|e| bad(&e))?.to_rgba8())
    }

    // Reduce la imagen original para no guardar megapíxeles inútiles.
    fn shrink(img: RgbaImage) -> RgbaImage {
        let (w, h) = img.dimensions();
        if w.max(h) <= MAX_SIDE {
            return img;
        }
        let (tw, th) = Self::fit((w, h), (MAX_SIDE, MAX_SIDE));
        imageops::resize(&img, tw, th, FilterType::Triangle)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn label(&self) -> String {
        format!("{}×{} px", self.size.0, self.size.1)
    }

    // Tamaño en píxeles que cabe en `room` conservando la proporción.
    pub fn fit(img: (u32, u32), room: (u32, u32)) -> (u32, u32) {
        if img.0 == 0 || img.1 == 0 || room.0 == 0 || room.1 == 0 {
            return (0, 0);
        }
        let scale = (room.0 as f64 / img.0 as f64).min(room.1 as f64 / img.1 as f64);
        let w = ((img.0 as f64 * scale).round() as u32).clamp(1, room.0);
        let h = ((img.1 as f64 * scale).round() as u32).clamp(1, room.1);
        (w, h)
    }

    // Versión escalada para el área; se recalcula solo si cambia el tamaño.
    fn scaled(&mut self, area: Rect) -> &RgbaImage {
        let key = (area.width, area.height);
        if self.cache.as_ref().is_none_or(|(k, _)| *k != key) {
            let room = (area.width as u32, area.height as u32 * 2);
            let (w, h) = Self::fit(self.source.dimensions(), room);
            let filter = if w < self.source.width() {
                FilterType::Triangle
            } else {
                FilterType::Nearest
            };
            self.cache = Some((key, imageops::resize(&self.source, w, h, filter)));
        }
        &self.cache.as_ref().expect("caché recién creada").1
    }

    pub fn render(&mut self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let img = self.scaled(area);
        let (w, h) = img.dimensions();
        let rows = h.div_ceil(2);
        let x0 = area.x + (area.width - w as u16) / 2;
        let y0 = area.y + (area.height - rows as u16) / 2;
        for cy in 0..rows {
            for cx in 0..w {
                let top = Self::pixel(img, cx, cy * 2);
                let bottom = Self::pixel(img, cx, cy * 2 + 1);
                Self::paint(buf, (x0 + cx as u16, y0 + cy as u16), top, bottom);
            }
        }
    }

    // Color del píxel, o None si es transparente o está fuera.
    fn pixel(img: &RgbaImage, x: u32, y: u32) -> Option<Color> {
        let p = img.get_pixel_checked(x, y)?;
        (p[3] >= ALPHA_MIN).then(|| Color::Rgb(p[0], p[1], p[2]))
    }

    // Una celda = dos píxeles; lo transparente deja el fondo del terminal.
    fn paint(buf: &mut Buffer, pos: (u16, u16), top: Option<Color>, bottom: Option<Color>) {
        let (symbol, fg, bg) = match (top, bottom) {
            (Some(t), Some(b)) => ("▀", t, b),
            (Some(t), None) => ("▀", t, Color::Reset),
            (None, Some(b)) => ("▄", b, Color::Reset),
            (None, None) => return,
        };
        buf[pos].set_symbol(symbol).set_fg(fg).set_bg(bg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("tcode-img-{}-{name}", std::process::id()))
    }

    #[test]
    fn detects_by_extension() {
        assert!(ImageView::is_image(Path::new("a/b.PNG")));
        assert!(ImageView::is_image(Path::new("foto.jpeg")));
        assert!(!ImageView::is_image(Path::new("main.rs")));
        assert!(!ImageView::is_image(Path::new("png")));
    }

    #[test]
    fn fit_keeps_ratio() {
        assert_eq!(ImageView::fit((800, 600), (100, 60)), (80, 60));
        assert_eq!(ImageView::fit((600, 800), (100, 60)), (45, 60));
        assert_eq!(ImageView::fit((10, 10), (100, 60)), (60, 60));
        assert_eq!(ImageView::fit((1000, 1), (10, 10)), (10, 1));
        assert_eq!(ImageView::fit((0, 5), (10, 10)), (0, 0));
    }

    #[test]
    fn renders_centered_with_half_blocks() {
        let path = temp("rojo-azul.png");
        // Mitad de arriba roja, mitad de abajo azul.
        let img = RgbaImage::from_fn(4, 4, |_, y| {
            if y < 2 {
                Rgba([255, 0, 0, 255])
            } else {
                Rgba([0, 0, 255, 255])
            }
        });
        img.save(&path).unwrap();
        let mut view = ImageView::open(&path).unwrap();
        assert_eq!(view.label(), "4×4 px");
        let area = Rect::new(0, 0, 10, 4);
        let mut buf = Buffer::empty(area);
        view.render(area, &mut buf);
        // 4x4 cabe en 8x8 px → 8 celdas x 4 filas, centrado en x=1.
        assert_eq!(buf[(0, 0)].symbol(), " ");
        let cell = &buf[(1, 0)];
        assert_eq!(
            (cell.symbol(), cell.fg, cell.bg),
            ("▀", Color::Rgb(255, 0, 0), Color::Rgb(255, 0, 0))
        );
        let cell = &buf[(8, 3)];
        assert_eq!(
            (cell.symbol(), cell.fg, cell.bg),
            ("▀", Color::Rgb(0, 0, 255), Color::Rgb(0, 0, 255))
        );
        assert_eq!(buf[(9, 3)].symbol(), " ");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn transparent_pixels_leave_no_background() {
        let path = temp("alfa.png");
        // Columna 0: arriba opaco; columna 1: abajo opaco; columna 2: todo transparente.
        let img = RgbaImage::from_fn(3, 2, |x, y| match (x, y) {
            (0, 0) | (1, 1) => Rgba([0, 255, 0, 255]),
            _ => Rgba([9, 9, 9, 0]),
        });
        img.save(&path).unwrap();
        let mut view = ImageView::open(&path).unwrap();
        let area = Rect::new(0, 0, 3, 1);
        let mut buf = Buffer::empty(area);
        view.render(area, &mut buf);
        let green = Color::Rgb(0, 255, 0);
        assert_eq!(
            (buf[(0, 0)].symbol(), buf[(0, 0)].fg, buf[(0, 0)].bg),
            ("▀", green, Color::Reset)
        );
        assert_eq!(
            (buf[(1, 0)].symbol(), buf[(1, 0)].fg, buf[(1, 0)].bg),
            ("▄", green, Color::Reset)
        );
        assert_eq!((buf[(2, 0)].symbol(), buf[(2, 0)].bg), (" ", Color::Reset));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn caches_scaled_by_area() {
        let path = temp("cache.png");
        RgbaImage::from_pixel(20, 10, Rgba([1, 2, 3, 255]))
            .save(&path)
            .unwrap();
        let mut view = ImageView::open(&path).unwrap();
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 20));
        view.render(Rect::new(0, 0, 10, 10), &mut buf);
        assert_eq!(
            view.cache.as_ref().map(|(k, i)| (*k, i.dimensions())),
            Some(((10, 10), (10, 5)))
        );
        view.render(Rect::new(0, 0, 40, 20), &mut buf);
        assert_eq!(
            view.cache.as_ref().map(|(k, i)| (*k, i.dimensions())),
            Some(((40, 20), (40, 20)))
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn invalid_file_gives_clear_error() {
        let path = temp("roto.png");
        std::fs::write(&path, b"esto no es un png").unwrap();
        let err = ImageView::open(&path).err().unwrap();
        assert!(err.starts_with("imagen no válida"), "{err}");
        assert!(ImageView::open(&temp("no-existe.png")).is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn big_images_are_shrunk_in_memory() {
        let img = RgbaImage::new(3000, 1500);
        let small = ImageView::shrink(img);
        assert_eq!(small.dimensions(), (1024, 512));
    }
}
