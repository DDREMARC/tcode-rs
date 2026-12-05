use std::fs;
use std::path::{Path, PathBuf};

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
    Runner::new(path, project_root).command()
}

struct Runner<'a> {
    path: &'a Path,
    root: &'a Path,
    ext: String,
}

impl<'a> Runner<'a> {
    fn new(path: &'a Path, root: &'a Path) -> Self {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        Self { path, root, ext }
    }

    fn command(&self) -> Option<String> {
        if self.ext == "java" {
            return Some(self.java());
        }
        let base = self.base();
        let (workdir, cmd) = self.simple(&base)?;
        Some(format!("cd -- {} && {}", quote(&workdir), cmd))
    }

    fn base(&self) -> PathBuf {
        if self.path.starts_with(self.root) {
            self.root.to_path_buf()
        } else {
            self.path.parent().map(Path::to_path_buf).unwrap_or_default()
        }
    }

    fn relative_to(&self, dir: &Path) -> String {
        let rel = self.path.strip_prefix(dir).unwrap_or(self.path);
        quote(rel)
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

    fn temp_binary(&self) -> String {
        let stem = self
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "salida".to_string());
        quote(&std::env::temp_dir().join(format!("tcode-{stem}")))
    }

    fn simple(&self, base: &Path) -> Option<(PathBuf, String)> {
        let ext = self.ext.as_str();
        let file = self.relative_to(base);
        if ext == "py" {
            let interpreter = if cfg!(windows) { "python" } else { "python3" };
            let cmd = match self.find_up(base, "pyproject.toml") {
                Some(_) => format!("uv run {file}"),
                None => format!("{interpreter} {file}"),
            };
            return Some((base.to_path_buf(), cmd));
        }
        if let Some((_, runner)) = SIMPLE_RUNNERS.iter().find(|(e, _)| *e == ext) {
            return Some((base.to_path_buf(), format!("{runner} {file}")));
        }
        let out = self.temp_binary();
        match ext {
            "c" => Some((base.to_path_buf(), format!("gcc {file} -o {out} && {out}"))),
            "cpp" | "cc" | "cxx" => {
                Some((base.to_path_buf(), format!("g++ {file} -o {out} && {out}")))
            }
            "rs" => match self.find_up(base, "Cargo.toml") {
                Some(dir) => Some((dir, "cargo run".to_string())),
                None => Some((
                    base.to_path_buf(),
                    format!("rustc {file} -o {out} && {out}"),
                )),
            },
            e if OPENABLE.contains(&e) => {
                Some((base.to_path_buf(), format!("{} {file}", opener())))
            }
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
        let mut src = self.path.parent().map(Path::to_path_buf).unwrap_or_default();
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
        let src_rel = match src.strip_prefix(&proj) {
            Ok(rel) if !rel.as_os_str().is_empty() => rel.to_path_buf(),
            _ => PathBuf::from("."),
        };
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
        let list = quote(&out_dir.join("fuentes.txt"));
        let javac_cp = if has_lib { " -cp 'lib/*'" } else { "" };
        let run_cp = if has_lib {
            quote_str(&format!("{out}{sep}lib/*"))
        } else {
            quote_str(&out)
        };
        let out_q = quote_str(&out);
        format!(
            "cd -- {} && rm -rf {out_q} && mkdir -p {out_q} && find {} -name '*.java' > {list} && javac -encoding UTF-8{javac_cp} -d {out_q} @{list} && java -cp {run_cp} {main}",
            quote(&proj),
            quote(&src_rel),
        )
    }
}

fn opener() -> &'static str {
    if cfg!(windows) {
        "start \"\""
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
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

pub fn quote_str(text: &str) -> String {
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

fn quote(path: &Path) -> String {
    quote_str(&path.to_string_lossy())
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
            let path = self.root.join(rel);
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

    #[test]
    fn python_without_pyproject() {
        let t = TempTree::new();
        let f = t.file("a.py", "print(1)");
        let cmd = command_for(&f, &t.root).unwrap();
        assert!(cmd.ends_with("python3 a.py") || cmd.ends_with("python a.py"));
        assert!(!cmd.contains("uv run"));
    }

    #[test]
    fn python_with_pyproject_in_ancestor() {
        let t = TempTree::new();
        t.file("pyproject.toml", "");
        let f = t.file("pkg/a.py", "print(1)");
        let cmd = command_for(&f, &t.root).unwrap();
        assert!(cmd.ends_with("uv run pkg/a.py"));
    }

    #[test]
    fn javascript_uses_node() {
        let t = TempTree::new();
        let f = t.file("x.js", "");
        let cmd = command_for(&f, &t.root).unwrap();
        assert!(cmd.ends_with("&& node x.js"));
    }

    #[test]
    fn c_compiles_and_runs() {
        let t = TempTree::new();
        let f = t.file("m.c", "");
        let cmd = command_for(&f, &t.root).unwrap();
        assert!(cmd.contains("gcc m.c -o "));
        assert!(cmd.contains("tcode-m"));
    }

    #[test]
    fn rust_in_cargo_project() {
        let t = TempTree::new();
        t.file("Cargo.toml", "");
        let f = t.file("src/main.rs", "");
        let cmd = command_for(&f, &t.root).unwrap();
        assert!(cmd.ends_with("&& cargo run"));
    }

    #[test]
    fn rust_without_cargo_uses_rustc() {
        let t = TempTree::new();
        let f = t.file("solo.rs", "");
        let cmd = command_for(&f, &t.root).unwrap();
        assert!(cmd.contains("rustc solo.rs -o "));
    }

    #[test]
    fn java_with_package() {
        let t = TempTree::new();
        let f = t.file(
            "proj/src/pkg/Main.java",
            "package pkg;\npublic class Main {}\n",
        );
        let cmd = command_for(&f, &t.root).unwrap();
        assert!(cmd.contains("javac"));
        assert!(cmd.contains("-cp"));
        assert!(cmd.contains("pkg.Main"));
        assert!(cmd.contains("find src -name '*.java'"));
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
        let cmd = command_for(&f, &t.root).unwrap();
        assert!(cmd.ends_with("node 'con espacio/it'\\''s.js'"));
    }

    #[test]
    fn fnv_is_stable() {
        assert_eq!(fnv1a(b""), 0x811c_9dc5);
        assert_eq!(fnv1a(b"a"), 0xe40c_292c);
    }
}
