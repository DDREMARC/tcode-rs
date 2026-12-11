use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub struct Files;

impl Files {
    pub fn name_of(path: &Path) -> String {
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string())
    }

    pub fn valid_name(name: &str) -> Result<&str, String> {
        let name = name.trim();
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
            return Err("Nombre no válido".into());
        }
        Ok(name)
    }

    pub fn create_file(dir: &Path, name: &str) -> Result<PathBuf, String> {
        let path = dir.join(Self::valid_name(name)?);
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| Self::failure(&e, &path))?;
        Ok(path)
    }

    pub fn create_dir(dir: &Path, name: &str) -> Result<PathBuf, String> {
        let path = dir.join(Self::valid_name(name)?);
        fs::create_dir(&path).map_err(|e| Self::failure(&e, &path))?;
        Ok(path)
    }

    pub fn rename(path: &Path, name: &str) -> Result<PathBuf, String> {
        let target = path.with_file_name(Self::valid_name(name)?);
        if target.exists() {
            return Err(format!("Ya existe {}", Self::name_of(&target)));
        }
        fs::rename(path, &target).map_err(|e| Self::failure(&e, &target))?;
        Ok(target)
    }

    pub fn delete(path: &Path) -> Result<(), String> {
        let meta = fs::symlink_metadata(path).map_err(|e| Self::failure(&e, path))?;
        let result = if meta.is_dir() {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        };
        result.map_err(|e| Self::failure(&e, path))
    }

    fn failure(error: &std::io::Error, path: &Path) -> String {
        let name = Self::name_of(path);
        match error.kind() {
            ErrorKind::AlreadyExists => format!("Ya existe {name}"),
            ErrorKind::PermissionDenied => format!("Sin permiso para {name}"),
            _ => format!("No se pudo operar en {name}: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tcode-files-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn rejects_bad_names() {
        assert!(Files::valid_name("").is_err());
        assert!(Files::valid_name("  ").is_err());
        assert!(Files::valid_name("..").is_err());
        assert!(Files::valid_name("a/b").is_err());
        assert!(Files::valid_name("a\\b").is_err());
        assert_eq!(Files::valid_name("  nota.md ").unwrap(), "nota.md");
    }

    #[test]
    fn creates_renames_and_deletes() {
        let dir = scratch("crud");
        let file = Files::create_file(&dir, "a.txt").unwrap();
        assert!(file.is_file());
        assert!(
            Files::create_file(&dir, "a.txt")
                .unwrap_err()
                .contains("Ya existe")
        );
        let sub = Files::create_dir(&dir, "carpeta").unwrap();
        assert!(sub.is_dir());
        let moved = Files::rename(&file, "b.txt").unwrap();
        assert!(!file.exists() && moved.is_file());
        Files::create_file(&dir, "c.txt").unwrap();
        assert!(
            Files::rename(&moved, "c.txt")
                .unwrap_err()
                .contains("Ya existe")
        );
        Files::create_file(&sub, "dentro.txt").unwrap();
        Files::delete(&sub).unwrap();
        assert!(!sub.exists());
        Files::delete(&moved).unwrap();
        assert!(!moved.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
