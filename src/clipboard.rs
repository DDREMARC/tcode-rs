use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const COPY_COMMANDS: [&[&str]; 4] = [
    &["termux-clipboard-set"],
    &["wl-copy"],
    &["xclip", "-selection", "clipboard"],
    &["xsel", "-ib"],
];

const PASTE_COMMANDS: [&[&str]; 4] = [
    &["termux-clipboard-get"],
    &["wl-paste", "-n"],
    &["xclip", "-selection", "clipboard", "-o"],
    &["xsel", "-ob"],
];

const COMMAND_TIMEOUT: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_millis(10);

#[cfg(not(target_os = "android"))]
struct Native {
    handle: Option<arboard::Clipboard>,
    failed: bool,
}

#[cfg(not(target_os = "android"))]
impl Native {
    fn new() -> Self {
        Self {
            handle: None,
            failed: false,
        }
    }

    fn handle(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.handle.is_none() && !self.failed {
            match arboard::Clipboard::new() {
                Ok(handle) => self.handle = Some(handle),
                Err(_) => self.failed = true,
            }
        }
        self.handle.as_mut()
    }

    fn copy(&mut self, text: &str) -> bool {
        match self.handle() {
            Some(handle) => handle.set_text(text.to_string()).is_ok(),
            None => false,
        }
    }

    fn paste(&mut self) -> Option<String> {
        self.handle()?.get_text().ok()
    }
}

#[cfg(target_os = "android")]
struct Native;

#[cfg(target_os = "android")]
impl Native {
    fn new() -> Self {
        Self
    }

    fn copy(&mut self, _text: &str) -> bool {
        false
    }

    fn paste(&mut self) -> Option<String> {
        None
    }
}

struct Commands;

impl Commands {
    fn usable<'a>(
        commands: &'a [&'a [&'a str]],
        exists: impl Fn(&str) -> bool + 'a,
    ) -> impl Iterator<Item = &'a [&'a str]> + 'a {
        commands
            .iter()
            .copied()
            .filter(move |cmd| cmd.first().is_some_and(|program| exists(program)))
    }

    fn installed(program: &str) -> bool {
        find_in_path(program).is_some()
    }
}

pub struct Clipboard {
    native: Native,
    fallback: String,
}

impl Clipboard {
    pub fn new() -> Self {
        Self {
            native: Native::new(),
            fallback: String::new(),
        }
    }

    pub fn copy(&mut self, text: &str) -> bool {
        self.fallback = text.to_string();
        if self.native.copy(text) {
            return true;
        }
        Commands::usable(&COPY_COMMANDS, Commands::installed).any(|cmd| run_copy(cmd, text))
    }

    pub fn paste(&mut self) -> Option<String> {
        if let Some(text) = self.native.paste() {
            return Some(text);
        }
        let external = Commands::usable(&PASTE_COMMANDS, Commands::installed).find_map(run_paste);
        if external.is_some() {
            return external;
        }
        if self.fallback.is_empty() {
            None
        } else {
            Some(self.fallback.clone())
        }
    }
}

fn find_in_path(program: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

fn finished_in_time(child: &mut Child, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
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
        let bytes = text.as_bytes().to_vec();
        std::thread::spawn(move || stdin.write_all(&bytes));
    }
    finished_in_time(&mut child, COMMAND_TIMEOUT)
}

fn run_paste(cmd: &[&str]) -> Option<String> {
    let (program, args) = cmd.split_first()?;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).map(|_| bytes)
    });
    if !finished_in_time(&mut child, COMMAND_TIMEOUT) {
        return None;
    }
    let bytes = reader.join().ok()?.ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names<'a>(commands: impl Iterator<Item = &'a [&'a str]>) -> Vec<&'a str> {
        commands.map(|cmd| cmd[0]).collect()
    }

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

    #[test]
    fn termux_commands_are_chosen_when_installed() {
        let termux = |program: &str| program.starts_with("termux-");
        assert_eq!(
            names(Commands::usable(&COPY_COMMANDS, termux)),
            ["termux-clipboard-set"]
        );
        assert_eq!(
            names(Commands::usable(&PASTE_COMMANDS, termux)),
            ["termux-clipboard-get"]
        );
    }

    #[test]
    fn desktop_commands_keep_their_order() {
        let desktop = |program: &str| matches!(program, "xclip" | "wl-copy" | "wl-paste");
        assert_eq!(
            names(Commands::usable(&COPY_COMMANDS, desktop)),
            ["wl-copy", "xclip"]
        );
        assert_eq!(
            names(Commands::usable(&PASTE_COMMANDS, desktop)),
            ["wl-paste", "xclip"]
        );
    }

    #[test]
    fn nothing_installed_means_no_commands() {
        assert_eq!(Commands::usable(&COPY_COMMANDS, |_| false).count(), 0);
    }

    #[test]
    fn slow_commands_are_cut_off() {
        let Ok(mut child) = Command::new("sleep").arg("5").spawn() else {
            return;
        };
        let start = Instant::now();
        assert!(!finished_in_time(&mut child, Duration::from_millis(50)));
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
