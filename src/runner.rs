use std::fs;
use std::path::{Path, PathBuf};

use crate::shell::Shell;

const SIMPLE_RUNNERS: [(&str, &str); 14] = [
    ("js", "node"),
    ("mjs", "node"),
    ("cjs", "node"),
    ("ts", "node"),
    ("sh", "bash"),
    ("bash", "bash"),
    ("zsh", "zsh"),
    ("fish", "fish"),
    ("php", "php"),
    ("rb", "ruby"),
    ("lua", "lua"),
    ("pl", "perl"),
    ("go", "go run"),
    ("kt", "kotlinc -script"),
];

const OPENABLE: [&str; 6] = ["html", "htm", "pdf", "png", "jpg", "svg"];

pub fn command_for(path: &Path, project_root: &Path) -> Option<String> {
    command_with(Shell::native(), path, project_root)
}

pub fn command_with(shell: Shell, path: &Path, project_root: &Path) -> Option<String> {
    Runner::new(shell, path, project_root).command()
}

struct Runner<'a> {
    shell: Shell,
    path: &'a Path,
    root: &'a Path,
    ext: String,
}

impl<'a> Runner<'a> {
    fn new(shell: Shell, path: &'a Path, root: &'a Path) -> Self {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        Self {
            shell,
            path,
            root,
            ext,
        }
    }

    fn command(&self) -> Option<String> {
        if self.ext == "java" {
            return Some(self.java());
        }
        let base = self.base();
        let (workdir, steps) = self.simple(&base)?;
        let mut all = vec![self.shell.cd(&workdir.to_string_lossy())];
        all.extend(steps);
        Some(self.shell.chain(&all))
    }

    fn base(&self) -> PathBuf {
        if self.path.starts_with(self.root) {
            self.root.to_path_buf()
        } else {
            self.path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default()
        }
    }

    fn q(&self, path: &Path) -> String {
        self.shell.quote(&path.to_string_lossy())
    }

    fn relative_to(&self, dir: &Path) -> String {
        self.q(self.path.strip_prefix(dir).unwrap_or(self.path))
    }

    fn find_up(&self, base: &Path, marker: &str) -> Option<PathBuf> {
        let start = self.path.parent()?;
        if !start.starts_with(base) {
            return base.join(marker).exists().then(|| base.to_path_buf());
        }
        start
            .ancestors()
            .take_while(|dir| dir.starts_with(base))
            .find(|dir| dir.join(marker).exists())
            .map(Path::to_path_buf)
    }

    fn temp_binary(&self) -> PathBuf {
        let stem = self
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "salida".to_string());
        let ext = if self.shell == Shell::PowerShell {
            ".exe"
        } else {
            ""
        };
        std::env::temp_dir().join(format!("tcode-{stem}{ext}"))
    }

    fn simple(&self, base: &Path) -> Option<(PathBuf, Vec<String>)> {
        let ext = self.ext.as_str();
        let file = self.relative_to(base);
        let here = |steps: Vec<String>| Some((base.to_path_buf(), steps));
        if ext == "py" {
            let interpreter = if self.shell == Shell::PowerShell {
                "python"
            } else {
                "python3"
            };
            return match self.find_up(base, "pyproject.toml") {
                Some(_) => here(vec![format!("uv run {file}")]),
                None => here(vec![format!("{interpreter} {file}")]),
            };
        }
        if let Some((_, runner)) = SIMPLE_RUNNERS.iter().find(|(e, _)| *e == ext) {
            return here(vec![format!("{runner} {file}")]);
        }
        let bin = self.temp_binary();
        let out = self.q(&bin);
        let run = self.shell.exe(&bin.to_string_lossy());
        match ext {
            "c" => here(vec![format!("gcc {file} -o {out}"), run]),
            "cpp" | "cc" | "cxx" => here(vec![format!("g++ {file} -o {out}"), run]),
            "rs" => match self.find_up(base, "Cargo.toml") {
                Some(dir) => Some((dir, vec!["cargo run".to_string()])),
                None => here(vec![format!("rustc {file} -o {out}"), run]),
            },
            e if OPENABLE.contains(&e) => here(vec![
                self.shell.open(
                    &self
                        .path
                        .strip_prefix(base)
                        .unwrap_or(self.path)
                        .to_string_lossy(),
                ),
            ]),
            _ => None,
        }
    }

    fn java(&self) -> String {
        let package: Vec<String> = fs::read(self.path)
            .ok()
            .map(|bytes| {
                let head = &bytes[..bytes.len().min(4000)];
                package_of(&String::from_utf8_lossy(head))
            })
            .unwrap_or_default();
        let mut src = self
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        for _ in &package {
            src = src.parent().map(Path::to_path_buf).unwrap_or_default();
        }
        let src_is_named_src = src.file_name().map(|n| n == "src").unwrap_or(false);
        let proj = if src_is_named_src {
            src.parent().map(Path::to_path_buf).unwrap_or_default()
        } else {
            src.clone()
        };
        let out_dir = std::env::temp_dir().join(format!(
            "tcode-java-{:08x}",
            fnv1a(src.to_string_lossy().as_bytes())
        ));
        // La carpeta de salida y la lista de fuentes se preparan aquí, sin depender del shell.
        let list = out_dir.join("fuentes.txt");
        let _ = fs::remove_dir_all(&out_dir);
        if fs::create_dir_all(&out_dir).is_ok() {
            let _ = fs::write(&list, java_argfile(&src));
        }
        let has_lib = proj.join("lib").is_dir();
        let sep = if cfg!(windows) { ";" } else { ":" };
        let mut class_parts = package;
        class_parts.push(
            self.path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
        let main = class_parts.join(".");
        let out = out_dir.to_string_lossy().into_owned();
        let sh = self.shell;
        let javac_cp = if has_lib {
            format!(" -cp {}", sh.quote("lib/*"))
        } else {
            String::new()
        };
        let run_cp = if has_lib {
            sh.quote(&format!("{out}{sep}lib/*"))
        } else {
            sh.quote(&out)
        };
        let argfile = sh.quote(&format!("@{}", list.to_string_lossy()));
        sh.chain(&[
            sh.cd(&proj.to_string_lossy()),
            format!(
                "javac -encoding UTF-8{javac_cp} -d {} {argfile}",
                sh.quote(&out)
            ),
            format!("java -cp {run_cp} {main}"),
        ])
    }
}

/// Lista de .java para `javac @archivo`: rutas absolutas con `/` y entre comillas.
fn java_argfile(src: &Path) -> String {
    let mut files = Vec::new();
    collect_java(src, &mut files, 0);
    files.sort();
    files
        .iter()
        .map(|p| format!("\"{}\"\n", p.to_string_lossy().replace('\\', "/")))
        .collect()
}

fn collect_java(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 32 {
        return;
    }
    let Ok(read) = fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            collect_java(&path, out, depth + 1);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("java"))
        {
            out.push(path);
        }
    }
}

fn package_of(text: &str) -> Vec<String> {
    for line in text.lines() {
        let Some(rest) = line.trim_start().strip_prefix("package") else {
            continue;
        };
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let rest = rest.trim_start();
        let end = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
            .unwrap_or(rest.len());
        let (name, tail) = rest.split_at(end);
        if !name.is_empty() && tail.trim_start().starts_with(';') {
            return name.split('.').map(str::to_string).collect();
        }
    }
    Vec::new()
}

fn fnv1a(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(*byte)).wrapping_mul(0x0100_0193)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let root = std::env::temp_dir().join(format!(
                "tcode-runner-test-{}-{}",
                std::process::id(),
                n
            ));
            fs::create_dir_all(&root).unwrap();
            Self { root }
        }

        fn file(&self, rel: &str, content: &str) -> PathBuf {
            let path = rel
                .split('/')
                .fold(self.root.clone(), |p, part| p.join(part));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, content).unwrap();
            path
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn posix(f: &Path, root: &Path) -> String {
        command_with(Shell::Posix, f, root).unwrap()
    }

    fn ps(f: &Path, root: &Path) -> String {
        command_with(Shell::PowerShell, f, root).unwrap()
    }

    #[test]
    fn python_without_pyproject() {
        let t = TempTree::new();
        let f = t.file("a.py", "print(1)");
        assert!(posix(&f, &t.root).ends_with("&& python3 a.py"));
        assert!(ps(&f, &t.root).ends_with("if ($?) { python a.py }"));
        assert!(!posix(&f, &t.root).contains("uv run"));
    }

    #[test]
    fn python_with_pyproject_in_ancestor() {
        let t = TempTree::new();
        t.file("pyproject.toml", "");
        let f = t.file("pkg/a.py", "print(1)");
        let rel = Path::new("pkg").join("a.py");
        assert!(posix(&f, &t.root).ends_with(&format!(
            "uv run {}",
            Shell::Posix.quote(&rel.to_string_lossy())
        )));
    }

    #[test]
    fn javascript_uses_node() {
        let t = TempTree::new();
        let f = t.file("x.js", "");
        assert!(posix(&f, &t.root).ends_with("&& node x.js"));
        assert!(ps(&f, &t.root).starts_with("Set-Location -LiteralPath "));
    }

    #[test]
    fn c_compiles_and_runs() {
        let t = TempTree::new();
        let f = t.file("m.c", "");
        let cmd = posix(&f, &t.root);
        assert!(cmd.contains("gcc m.c -o "));
        assert!(cmd.contains("tcode-m"));
        let cmd = ps(&f, &t.root);
        assert!(cmd.contains("tcode-m.exe"));
        assert!(cmd.contains("if ($?) { & "));
    }

    #[test]
    fn rust_in_cargo_project() {
        let t = TempTree::new();
        t.file("Cargo.toml", "");
        let f = t.file("src/main.rs", "");
        assert!(posix(&f, &t.root).ends_with("&& cargo run"));
    }

    #[test]
    fn rust_without_cargo_uses_rustc() {
        let t = TempTree::new();
        let f = t.file("solo.rs", "");
        assert!(posix(&f, &t.root).contains("rustc solo.rs -o "));
    }

    #[test]
    fn java_with_package() {
        let t = TempTree::new();
        let f = t.file(
            "proj/src/pkg/Main.java",
            "package pkg;\npublic class Main {}\n",
        );
        t.file("proj/src/pkg/Otro.java", "package pkg;\nclass Otro {}\n");
        let cmd = posix(&f, &t.root);
        assert!(cmd.contains("javac -encoding UTF-8"));
        assert!(cmd.contains("pkg.Main"));
        assert!(!cmd.contains("find "));
        let at = cmd.find('@').unwrap();
        let list_path = cmd[at + 1..].split(' ').next().unwrap().trim_matches('\'');
        let list = fs::read_to_string(list_path).unwrap();
        assert_eq!(list.lines().count(), 2);
        assert!(list.contains("Main.java\""));
        assert!(!list.contains('\\'));
        let cmd = ps(&f, &t.root);
        assert!(cmd.contains("'@"));
        assert!(cmd.contains("if ($?) { java -cp "));
    }

    #[test]
    fn unknown_extension_is_none() {
        let t = TempTree::new();
        let f = t.file("notas.xyz", "");
        assert!(command_for(&f, &t.root).is_none());
    }

    #[test]
    fn paths_are_quoted() {
        let t = TempTree::new();
        let f = t.file("con espacio/it's.js", "");
        let rel = Path::new("con espacio")
            .join("it's.js")
            .to_string_lossy()
            .into_owned();
        assert!(posix(&f, &t.root).ends_with(&format!("node {}", Shell::Posix.quote(&rel))));
        assert!(ps(&f, &t.root).contains(&format!("node {}", Shell::PowerShell.quote(&rel))));
    }

    #[test]
    fn fnv_is_stable() {
        assert_eq!(fnv1a(b""), 0x811c_9dc5);
        assert_eq!(fnv1a(b"a"), 0xe40c_292c);
    }
}
