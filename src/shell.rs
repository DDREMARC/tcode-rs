// Órdenes para la terminal interna: sh/bash en Linux y Mac, PowerShell en Windows.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shell {
    Posix,
    PowerShell,
}

impl Shell {
    pub fn native() -> Self {
        if cfg!(windows) {
            Shell::PowerShell
        } else {
            Shell::Posix
        }
    }

    pub fn quote(self, text: &str) -> String {
        match self {
            Shell::Posix => {
                let safe = !text.is_empty()
                    && text
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c));
                if safe {
                    text.to_string()
                } else {
                    format!("'{}'", text.replace('\'', "'\\''"))
                }
            }
            Shell::PowerShell => {
                let safe = !text.is_empty()
                    && !text.starts_with('-')
                    && text
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || ":./-_\\".contains(c));
                if safe {
                    return text.to_string();
                }
                // En PowerShell las comillas tipográficas también cierran la cadena: se duplican.
                let mut out = String::from("'");
                for c in text.chars() {
                    if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
                        out.push(c);
                    }
                    out.push(c);
                }
                out.push('\'');
                out
            }
        }
    }

    pub fn cd(self, dir: &str) -> String {
        match self {
            Shell::Posix => format!("cd -- {}", self.quote(dir)),
            Shell::PowerShell => format!("Set-Location -LiteralPath {}", self.quote(dir)),
        }
    }

    pub fn mkdir_p(self, dir: &str) -> String {
        match self {
            Shell::Posix => format!("mkdir -p {}", self.quote(dir)),
            Shell::PowerShell => format!(
                "New-Item -ItemType Directory -Force -Path {} | Out-Null",
                self.quote(dir)
            ),
        }
    }

    /// Ejecuta un programa dado por su ruta.
    pub fn exe(self, path: &str) -> String {
        match self {
            Shell::Posix => self.quote(path),
            Shell::PowerShell => format!("& {}", self.quote(path)),
        }
    }

    /// Abre un archivo con el programa del sistema (navegador, visor de imágenes…).
    pub fn open(self, file: &str) -> String {
        match self {
            Shell::PowerShell => format!("Invoke-Item {}", self.quote(file)),
            Shell::Posix if cfg!(target_os = "macos") => format!("open {}", self.quote(file)),
            Shell::Posix => format!("xdg-open {}", self.quote(file)),
        }
    }

    pub fn echo(self, text: &str) -> String {
        match (self, text.is_empty()) {
            (Shell::Posix, true) => "echo".to_string(),
            (Shell::Posix, false) => format!("echo {}", self.quote(text)),
            (Shell::PowerShell, _) => format!(
                "Write-Host {}",
                if text.is_empty() {
                    "''".to_string()
                } else {
                    self.quote(text)
                }
            ),
        }
    }

    /// Une pasos: cada uno corre solo si el anterior terminó bien.
    pub fn chain(self, steps: &[String]) -> String {
        match self {
            Shell::Posix => steps.join(" && "),
            // PowerShell 5.1 no tiene `&&`: se anida con `if ($?)`.
            Shell::PowerShell => {
                let mut out = String::new();
                for step in steps.iter().rev() {
                    out = if out.is_empty() {
                        step.clone()
                    } else {
                        format!("{step}; if ($?) {{ {out} }}")
                    };
                }
                out
            }
        }
    }

    /// Byte que borra la línea a medio escribir antes de mandar una orden.
    pub fn clear_line(self) -> u8 {
        match self {
            Shell::Posix => 0x15,      // Ctrl+U en readline
            Shell::PowerShell => 0x1b, // Esc en PSReadLine
        }
    }
}

/// `canonicalize` en Windows da `\\?\C:\...`; se quita el prefijo si la ruta es normal.
pub fn plain_path(path: std::path::PathBuf) -> std::path::PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' {
            return std::path::PathBuf::from(rest);
        }
    }
    path
}

/// `canonicalize` que deja rutas normales en Windows.
pub fn canonical(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    path.canonicalize().map(plain_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_verbatim_prefix() {
        use std::path::PathBuf;
        assert_eq!(
            plain_path(PathBuf::from(r"\\?\C:\a\b")),
            PathBuf::from(r"C:\a\b")
        );
        assert_eq!(
            plain_path(PathBuf::from(r"\\?\UNC\srv\x")),
            PathBuf::from(r"\\?\UNC\srv\x")
        );
        assert_eq!(
            plain_path(PathBuf::from("/home/u")),
            PathBuf::from("/home/u")
        );
    }

    #[test]
    fn posix_quoting() {
        assert_eq!(Shell::Posix.quote("/a/b-c.txt"), "/a/b-c.txt");
        assert_eq!(Shell::Posix.quote("it's"), "'it'\\''s'");
        assert_eq!(Shell::Posix.quote(""), "''");
    }

    #[test]
    fn powershell_quoting() {
        let ps = Shell::PowerShell;
        assert_eq!(ps.quote("C:\\Users\\a\\x.py"), "C:\\Users\\a\\x.py");
        assert_eq!(ps.quote("con espacio"), "'con espacio'");
        assert_eq!(ps.quote("it's"), "'it''s'");
        assert_eq!(ps.quote("-x"), "'-x'");
        assert_eq!(ps.quote("@lista"), "'@lista'");
        assert_eq!(ps.quote("$env:X"), "'$env:X'");
    }

    #[test]
    fn chains() {
        let steps = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        assert_eq!(Shell::Posix.chain(&steps), "a && b && c");
        assert_eq!(
            Shell::PowerShell.chain(&steps),
            "a; if ($?) { b; if ($?) { c } }"
        );
        assert_eq!(Shell::PowerShell.chain(&steps[..1]), "a");
    }

    #[test]
    fn cd_and_echo() {
        assert_eq!(Shell::Posix.cd("/x y"), "cd -- '/x y'");
        assert_eq!(
            Shell::PowerShell.cd("C:\\x y"),
            "Set-Location -LiteralPath 'C:\\x y'"
        );
        assert_eq!(Shell::Posix.echo(""), "echo");
        assert_eq!(Shell::PowerShell.echo(""), "Write-Host ''");
    }
}
