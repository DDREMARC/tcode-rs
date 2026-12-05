use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const COPY_COMMANDS: [&[&str]; 3] = [
    &["wl-copy"],
    &["xclip", "-selection", "clipboard"],
    &["xsel", "-ib"],
];

const PASTE_COMMANDS: [&[&str]; 3] = [
    &["wl-paste", "-n"],
    &["xclip", "-selection", "clipboard", "-o"],
    &["xsel", "-ob"],
];

pub struct Clipboard {
    handle: Option<arboard::Clipboard>,
    handle_failed: bool,
    fallback: String,
}

impl Clipboard {
    pub fn new() -> Self {
        Self {
            handle: None,
            handle_failed: false,
            fallback: String::new(),
        }
    }

    pub fn copy(&mut self, text: &str) -> bool {
        self.fallback = text.to_string();
        if self.copy_with_arboard(text) {
            return true;
        }
        COPY_COMMANDS
            .iter()
            .filter(|cmd| find_in_path(cmd[0]).is_some())
            .any(|cmd| run_copy(cmd, text))
    }

    pub fn paste(&mut self) -> Option<String> {
        if let Some(text) = self.paste_with_arboard() {
            return Some(text);
        }
        let external = PASTE_COMMANDS
            .iter()
            .filter(|cmd| find_in_path(cmd[0]).is_some())
            .find_map(|cmd| run_paste(cmd));
        if external.is_some() {
            return external;
        }
        if self.fallback.is_empty() {
            None
        } else {
            Some(self.fallback.clone())
        }
    }

    fn handle(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.handle.is_none() && !self.handle_failed {
            match arboard::Clipboard::new() {
                Ok(handle) => self.handle = Some(handle),
                Err(_) => self.handle_failed = true,
            }
        }
        self.handle.as_mut()
    }

    fn copy_with_arboard(&mut self, text: &str) -> bool {
        match self.handle() {
            Some(handle) => handle.set_text(text.to_string()).is_ok(),
            None => false,
        }
    }

    fn paste_with_arboard(&mut self) -> Option<String> {
        self.handle()?.get_text().ok()
    }
}

fn find_in_path(program: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

fn run_copy(cmd: &[&str], text: &str) -> bool {
    let Some((program, args)) = cmd.split_first() else {
        return false;
    };
    let spawned = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = spawned else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        if stdin.write_all(text.as_bytes()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
    }
    child.wait().map(|status| status.success()).unwrap_or(false)
}

fn run_paste(cmd: &[&str]) -> Option<String> {
    let (program, args) = cmd.split_first()?;
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if output.status.success() {
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_then_paste_returns_same_text() {
        let mut clipboard = Clipboard::new();
        let text = "tcode clipboard prueba \u{e9}\u{f1} 123";
        clipboard.copy(text);
        assert_eq!(clipboard.paste().as_deref(), Some(text));
    }

    #[test]
    fn find_in_path_rejects_missing_program() {
        assert!(find_in_path("tcode-no-existe-xyz").is_none());
    }
}
