use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, BorderType, Widget};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::Msg;
use crate::shell::Shell;
use crate::theme::Theme;

const FILE_CAP: usize = 1000;
const PREVIEW_MIN_WIDTH: u16 = 90;
const MAX_RECENT: usize = 12;
const MAX_DEPTH: usize = 32;
const LOGOUT_COMMAND: &str = "gh auth logout --hostname github.com";

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.pos += 1;
            return true;
        }
        false
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn literal(&mut self, word: &str, value: Json) -> Option<Json> {
        let end = self.pos + word.len();
        if self.bytes.get(self.pos..end)? == word.as_bytes() {
            self.pos = end;
            return Some(value);
        }
        None
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.skip_ws();
        match self.peek()? {
            b'n' => self.literal("null", Json::Null),
            b't' => self.literal("true", Json::Bool(true)),
            b'f' => self.literal("false", Json::Bool(false)),
            b'"' => self.string().map(Json::Str),
            b'[' => self.array(depth),
            b'{' => self.object(depth),
            _ => self.number(),
        }
    }

    fn number(&mut self) -> Option<Json> {
        let start = self.pos;
        while matches!(
            self.peek(),
            Some(b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E')
        ) {
            self.pos += 1;
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        text.parse::<f64>().ok()?;
        Some(Json::Num(text.to_string()))
    }

    fn hex4(&mut self) -> Option<u32> {
        let mut value = 0;
        for _ in 0..4 {
            value = value * 16 + (self.next()? as char).to_digit(16)?;
        }
        Some(value)
    }

    fn unicode(&mut self) -> Option<char> {
        let high = self.hex4()?;
        if !(0xD800..0xDC00).contains(&high) {
            return char::from_u32(high);
        }
        if self.next()? != b'\\' || self.next()? != b'u' {
            return None;
        }
        let low = self.hex4()?;
        if !(0xDC00..0xE000).contains(&low) {
            return None;
        }
        char::from_u32(0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00))
    }

    fn string(&mut self) -> Option<String> {
        if !self.eat(b'"') {
            return None;
        }
        let mut out = Vec::new();
        loop {
            match self.next()? {
                b'"' => break,
                b'\\' => match self.next()? {
                    b'"' => out.push(b'"'),
                    b'\\' => out.push(b'\\'),
                    b'/' => out.push(b'/'),
                    b'b' => out.push(8),
                    b'f' => out.push(12),
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'u' => {
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(self.unicode()?.encode_utf8(&mut buf).as_bytes());
                    }
                    _ => return None,
                },
                c if c < 0x20 => return None,
                c => out.push(c),
            }
        }
        String::from_utf8(out).ok()
    }

    fn array(&mut self, depth: usize) -> Option<Json> {
        self.eat(b'[');
        let mut items = Vec::new();
        self.skip_ws();
        if self.eat(b']') {
            return Some(Json::Arr(items));
        }
        loop {
            items.push(self.value(depth + 1)?);
            self.skip_ws();
            if self.eat(b']') {
                return Some(Json::Arr(items));
            }
            if !self.eat(b',') {
                return None;
            }
        }
    }

    fn object(&mut self, depth: usize) -> Option<Json> {
        self.eat(b'{');
        let mut items = Vec::new();
        self.skip_ws();
        if self.eat(b'}') {
            return Some(Json::Obj(items));
        }
        loop {
            self.skip_ws();
            let key = self.string()?;
            self.skip_ws();
            if !self.eat(b':') {
                return None;
            }
            items.push((key, self.value(depth + 1)?));
            self.skip_ws();
            if self.eat(b'}') {
                return Some(Json::Obj(items));
            }
            if !self.eat(b',') {
                return None;
            }
        }
    }
}

impl Json {
    pub fn parse(text: &str) -> Option<Json> {
        let mut parser = JsonParser {
            bytes: text.as_bytes(),
            pos: 0,
        };
        let value = parser.value(0)?;
        parser.skip_ws();
        (parser.pos == parser.bytes.len()).then_some(value)
    }

    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(items) => items.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_u16(&self) -> Option<u16> {
        match self {
            Json::Num(n) => n
                .parse::<f64>()
                .ok()
                .filter(|v| (0.0..=65535.0).contains(v))
                .map(|v| v as u16),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(items) => Some(items),
            _ => None,
        }
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, 0);
        out.push('\n');
        out
    }

    fn write(&self, out: &mut String, level: usize) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Num(n) => out.push_str(n),
            Json::Str(s) => Self::write_string(out, s),
            Json::Arr(items) if items.is_empty() => out.push_str("[]"),
            Json::Obj(items) if items.is_empty() => out.push_str("{}"),
            Json::Arr(items) => {
                out.push_str("[\n");
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(",\n");
                    }
                    out.push_str(&"  ".repeat(level + 1));
                    item.write(out, level + 1);
                }
                out.push('\n');
                out.push_str(&"  ".repeat(level));
                out.push(']');
            }
            Json::Obj(items) => {
                out.push_str("{\n");
                for (i, (key, item)) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(",\n");
                    }
                    out.push_str(&"  ".repeat(level + 1));
                    Self::write_string(out, key);
                    out.push_str(": ");
                    item.write(out, level + 1);
                }
                out.push('\n');
                out.push_str(&"  ".repeat(level));
                out.push('}');
            }
        }
    }

    fn write_string(out: &mut String, text: &str) {
        out.push('"');
        for c in text.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
    }
}

#[derive(Clone)]
pub struct ProjectStore {
    file: PathBuf,
}

impl ProjectStore {
    pub fn new(file: PathBuf) -> Self {
        Self { file }
    }

    pub fn at_default(home: &Path) -> Self {
        Self::new(Self::default_file(home))
    }

    fn default_file(home: &Path) -> PathBuf {
        let env_dir = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let dir = if cfg!(windows) {
            env_dir("APPDATA").unwrap_or_else(|| home.join("AppData").join("Roaming"))
        } else {
            env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"))
        };
        dir.join("tcode").join("state.json")
    }

    fn load(&self) -> Vec<(String, Json)> {
        let text = std::fs::read_to_string(&self.file).ok();
        match text.as_deref().and_then(Json::parse) {
            Some(Json::Obj(items)) => items,
            _ => Vec::new(),
        }
    }

    fn stored_recent(items: &[(String, Json)]) -> Vec<String> {
        items
            .iter()
            .find(|(k, _)| k == "recent")
            .and_then(|(_, v)| v.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|j| j.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn recent(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        for text in Self::stored_recent(&self.load()) {
            let path = PathBuf::from(text);
            if path.is_dir() && !out.contains(&path) {
                out.push(path);
            }
        }
        out
    }

    pub fn add_recent(&self, path: &Path) -> io::Result<()> {
        let mut items = self.load();
        let current = path.to_string_lossy().into_owned();
        let mut list = vec![current.clone()];
        list.extend(
            Self::stored_recent(&items)
                .into_iter()
                .filter(|p| *p != current),
        );
        list.truncate(MAX_RECENT);
        let value = Json::Arr(list.into_iter().map(Json::Str).collect());
        match items.iter_mut().find(|(k, _)| k == "recent") {
            Some(entry) => entry.1 = value,
            None => items.push(("recent".to_string(), value)),
        }
        self.save(&Json::Obj(items).render())
    }

    pub fn dir(&self) -> Option<&Path> {
        self.file.parent()
    }

    pub fn ui(&self) -> Option<Json> {
        self.load()
            .into_iter()
            .find(|(k, _)| k == "ui")
            .map(|(_, v)| v)
    }

    pub fn set_ui(&self, fields: Vec<(String, Json)>) -> io::Result<()> {
        let mut items = self.load();
        let at = match items.iter().position(|(k, _)| k == "ui") {
            Some(i) => i,
            None => {
                items.push(("ui".to_string(), Json::Obj(Vec::new())));
                items.len() - 1
            }
        };
        let mut ui = match std::mem::replace(&mut items[at].1, Json::Null) {
            Json::Obj(existing) => existing,
            _ => Vec::new(),
        };
        for (key, value) in fields {
            match ui.iter_mut().find(|(k, _)| *k == key) {
                Some(entry) => entry.1 = value,
                None => ui.push((key, value)),
            }
        }
        items[at].1 = Json::Obj(ui);
        self.save(&Json::Obj(items).render())
    }

    fn save(&self, text: &str) -> io::Result<()> {
        if let Some(parent) = self.file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut tmp = self.file.clone().into_os_string();
        tmp.push(format!(".{}.tmp", std::process::id()));
        let tmp = PathBuf::from(tmp);
        let result = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &self.file));
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }
}

#[derive(Clone)]
pub struct Places {
    home: PathBuf,
    base: PathBuf,
}

impl Places {
    #[cfg(test)]
    pub fn new(home: PathBuf, base: PathBuf) -> Self {
        Self { home, base }
    }

    pub fn detect() -> Self {
        let var = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let home = var("HOME")
            .or_else(|| var("USERPROFILE"))
            .unwrap_or_else(|| PathBuf::from("."));
        let base = var("TCODE_PROJECTS_DIR").unwrap_or_else(|| home.join("Proyectos"));
        Self { home, base }
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn base(&self) -> &Path {
        &self.base
    }

    pub fn expand(&self, text: &str) -> PathBuf {
        let text = text.trim();
        if text == "~" {
            return self.home.clone();
        }
        match text.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None => PathBuf::from(text),
        }
    }

    pub fn short(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home) {
            Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        }
    }

    pub fn local_projects(&self) -> Vec<PathBuf> {
        let Ok(read) = std::fs::read_dir(&self.base) else {
            return Vec::new();
        };
        let mut dirs: Vec<PathBuf> = read
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_dir()
                    && !p
                        .file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            })
            .collect();
        dirs.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
        dirs
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CloneSpec {
    src: String,
}

impl CloneSpec {
    pub fn parse(text: &str) -> Option<Self> {
        let src = text.trim();
        (!src.is_empty()).then(|| Self {
            src: src.to_string(),
        })
    }

    pub fn name(&self) -> String {
        let tail = self
            .src
            .trim_end_matches('/')
            .rsplit(['/', ':'])
            .next()
            .unwrap_or("");
        let name = tail.strip_suffix(".git").unwrap_or(tail);
        if name.is_empty() || name == "." || name == ".." {
            return "proyecto".to_string();
        }
        name.to_string()
    }

    pub fn is_short_github(&self) -> bool {
        let word =
            |s: &str| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || "_.-".contains(c));
        match self.src.split_once('/') {
            Some((owner, repo)) => word(owner) && word(repo),
            None => false,
        }
    }

    pub fn command(&self, dest: &Path, base: &Path) -> String {
        self.command_with(Shell::native(), dest, base)
    }

    pub fn command_with(&self, sh: Shell, dest: &Path, base: &Path) -> String {
        let dest_text = dest.to_string_lossy();
        let (dest_q, src) = (sh.quote(&dest_text), sh.quote(&self.src));
        let fetch = if self.is_short_github() {
            format!("gh repo clone {src} {dest_q}")
        } else {
            format!("git clone -- {src} {dest_q}")
        };
        sh.chain(&[
            sh.mkdir_p(&base.to_string_lossy()),
            fetch,
            sh.cd(&dest_text),
        ])
    }
}

fn login_command(sh: Shell) -> String {
    sh.chain(&[
        "gh auth login --hostname github.com --git-protocol https --web".to_string(),
        "gh auth setup-git".to_string(),
        sh.echo(""),
        sh.echo("✔ Sesión iniciada. Vuelve con F6."),
    ])
}

#[derive(Clone, Debug, PartialEq)]
pub struct Repo {
    pub full_name: String,
    pub description: String,
}

impl Repo {
    pub fn parse_list(text: &str) -> Option<Vec<Repo>> {
        let json = Json::parse(text)?;
        let repos = json
            .as_array()?
            .iter()
            .filter_map(|item| {
                let full_name = item.get("nameWithOwner")?.as_str()?.to_string();
                let description = item
                    .get("description")
                    .and_then(Json::as_str)
                    .unwrap_or("")
                    .to_string();
                Some(Repo {
                    full_name,
                    description,
                })
            })
            .collect();
        Some(repos)
    }
}

struct Gh;

impl Gh {
    fn run(args: &[&str]) -> Result<String, String> {
        let out = Command::new("gh")
            .args(args)
            .env("GH_PROMPT_DISABLED", "1")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| match e.kind() {
                io::ErrorKind::NotFound => "gh no está instalado".to_string(),
                _ => format!("no se pudo ejecutar gh: {e}"),
            })?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("gh auth login") {
            return Err("Sin sesión en GitHub: inicia sesión primero".to_string());
        }
        let last = err.lines().rev().map(str::trim).find(|l| !l.is_empty());
        Err(last.unwrap_or("gh falló").to_string())
    }

    fn spawn_account(tx: Sender<Msg>) {
        std::thread::spawn(move || {
            let user = Gh::run(&["api", "user", "--jq", ".login"])
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let _ = tx.send(Msg::Account(user));
        });
    }

    fn spawn_repos(tx: Sender<Msg>) {
        std::thread::spawn(move || {
            let result = Gh::run(&[
                "repo",
                "list",
                "--limit",
                "200",
                "--json",
                "nameWithOwner,description",
            ])
            .and_then(|text| {
                Repo::parse_list(&text).ok_or_else(|| "respuesta inesperada de gh".to_string())
            });
            let _ = tx.send(Msg::Repos(result));
        });
    }
}

pub struct LineInput {
    text: String,
    cursor: usize,
}

impl LineInput {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.to_string(),
            cursor: text.chars().count(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    fn byte_at(&self, chars: usize) -> usize {
        self.text
            .char_indices()
            .nth(chars)
            .map(|(i, _)| i)
            .unwrap_or(self.text.len())
    }

    pub fn insert_str(&mut self, s: &str) {
        let clean: String = s.chars().filter(|c| !c.is_control()).collect();
        let at = self.byte_at(self.cursor);
        self.text.insert_str(at, &clean);
        self.cursor += clean.chars().count();
    }

    pub fn handle(&mut self, k: KeyEvent) -> bool {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let len = self.text.chars().count();
        match k.code {
            KeyCode::Char('u') if ctrl => {
                self.text.clear();
                self.cursor = 0;
            }
            KeyCode::Char(c) if !ctrl && !alt => self.insert_str(&c.to_string()),
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                let at = self.byte_at(self.cursor);
                self.text.remove(at);
            }
            KeyCode::Delete if self.cursor < len => {
                let at = self.byte_at(self.cursor);
                self.text.remove(at);
            }
            KeyCode::Left => {
                self.cursor = self.cursor.saturating_sub(1);
                return false;
            }
            KeyCode::Right => {
                self.cursor = (self.cursor + 1).min(len);
                return false;
            }
            KeyCode::Home => {
                self.cursor = 0;
                return false;
            }
            KeyCode::End => {
                self.cursor = len;
                return false;
            }
            _ => return false,
        }
        true
    }

    fn cursor_column(&self) -> usize {
        self.text[..self.byte_at(self.cursor)].width()
    }
}

#[derive(Default)]
struct ListState {
    selected: usize,
    offset: usize,
    height: usize,
}

impl ListState {
    fn set_height(&mut self, height: usize, len: usize) {
        self.height = height;
        self.clamp(len);
    }

    fn page(&self) -> isize {
        self.height.max(1) as isize
    }

    fn clamp(&mut self, len: usize) {
        let h = self.height.max(1);
        if self.selected < self.offset {
            self.offset = self.selected;
        } else if self.selected >= self.offset + h {
            self.offset = self.selected + 1 - h;
        }
        self.offset = self.offset.min(len.saturating_sub(h));
    }

    fn select(&mut self, index: isize, len: usize) {
        self.selected = index.clamp(0, (len as isize - 1).max(0)) as usize;
        self.clamp(len);
    }

    fn scroll(&mut self, delta: isize, len: usize) {
        let max = len.saturating_sub(self.height.max(1)) as isize;
        self.offset = (self.offset as isize + delta).clamp(0, max) as usize;
    }
}

enum Load {
    Loading,
    Failed(String),
    Ready(Vec<Repo>),
}

pub struct RepoPicker {
    load: Load,
    filter: LineInput,
    list: ListState,
}

impl RepoPicker {
    pub fn new() -> Self {
        Self {
            load: Load::Loading,
            filter: LineInput::new(""),
            list: ListState::default(),
        }
    }

    pub fn finish(&mut self, result: Result<Vec<Repo>, String>) {
        self.load = match result {
            Ok(repos) => Load::Ready(repos),
            Err(e) => Load::Failed(e),
        };
        self.list = ListState {
            height: self.list.height,
            ..ListState::default()
        };
    }

    fn matches(&self) -> Vec<&Repo> {
        let Load::Ready(repos) = &self.load else {
            return Vec::new();
        };
        let needle = self.filter.text().to_lowercase();
        repos
            .iter()
            .filter(|r| {
                needle.is_empty()
                    || r.full_name.to_lowercase().contains(&needle)
                    || r.description.to_lowercase().contains(&needle)
            })
            .collect()
    }

    fn chosen(&self) -> Option<String> {
        self.matches()
            .get(self.list.selected)
            .map(|r| r.full_name.clone())
    }

    fn row(&self, row: usize) -> Option<String> {
        self.matches()
            .get(self.list.offset + row)
            .map(|r| r.full_name.clone())
    }

    fn move_by(&mut self, delta: isize) {
        let len = self.matches().len();
        self.list.select(self.list.selected as isize + delta, len);
    }

    fn type_key(&mut self, k: KeyEvent) {
        if self.filter.handle(k) {
            self.list = ListState {
                height: self.list.height,
                ..ListState::default()
            };
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let count = self.matches().len();
        self.list.set_height(area.height as usize, count);
        let matches = self.matches();
        let message = match &self.load {
            Load::Loading => Some(("Cargando repositorios de GitHub…", theme.dim)),
            Load::Failed(e) => Some((e.as_str(), theme.failed)),
            Load::Ready(_) if count == 0 => Some(("Sin resultados", theme.dim)),
            Load::Ready(_) => None,
        };
        if let Some((text, color)) = message {
            buf.set_stringn(
                area.x + 2,
                area.y,
                text,
                area.width.saturating_sub(2) as usize,
                Style::default().fg(color),
            );
            return;
        }
        for (i, repo) in matches
            .iter()
            .enumerate()
            .skip(self.list.offset)
            .take(area.height as usize)
        {
            let y = area.y + (i - self.list.offset) as u16;
            let mut name_style = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
            let mut desc_style = Style::default().fg(theme.dim);
            if i == self.list.selected {
                name_style = name_style.bg(theme.row_focus);
                desc_style = desc_style.bg(theme.row_focus);
                buf.set_style(
                    Rect::new(area.x, y, area.width, 1),
                    Style::default().bg(theme.row_focus),
                );
            }
            let width = area.width as usize;
            let (x, _) = buf.set_stringn(
                area.x + 2,
                y,
                &repo.full_name,
                width.saturating_sub(2),
                name_style,
            );
            let used = (x - area.x) as usize;
            if !repo.description.is_empty() && used + 3 < width {
                buf.set_stringn(
                    x,
                    y,
                    format!("  {}", repo.description),
                    width - used,
                    desc_style,
                );
            }
        }
    }
}

pub enum Outcome {
    None,
    Close,
    Open(PathBuf),
    Status(String),
    Run { command: String, note: String },
}

#[derive(Clone, Copy, PartialEq)]
enum PromptKind {
    Open,
    Clone,
}

enum Mode {
    List,
    Prompt(PromptKind, LineInput),
    Repos(RepoPicker),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    OpenFolder,
    Clone,
    Repos,
    Account,
}

const ACTIONS: [Action; 4] = [
    Action::OpenFolder,
    Action::Clone,
    Action::Repos,
    Action::Account,
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Focus {
    List,
    Search,
    Button(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Head {
    Branch(String),
    Detached(String),
}

impl Head {
    pub fn parse(text: &str) -> Option<Head> {
        let text = text.trim();
        if let Some(target) = text.strip_prefix("ref:") {
            let target = target.trim();
            let name = target.strip_prefix("refs/heads/").unwrap_or(target);
            return (!name.is_empty()).then(|| Head::Branch(name.to_string()));
        }
        let hash = text.len() >= 7 && text.chars().all(|c| c.is_ascii_hexdigit());
        hash.then(|| Head::Detached(text[..7].to_string()))
    }

    pub fn label(&self) -> &str {
        match self {
            Head::Branch(name) | Head::Detached(name) => name,
        }
    }
}

pub fn git_dir(project: &Path) -> Option<PathBuf> {
    let dot = project.join(".git");
    if dot.is_dir() {
        return Some(dot);
    }
    let text = std::fs::read_to_string(&dot).ok()?;
    let target = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
    Some(if target.is_absolute() {
        target
    } else {
        project.join(target)
    })
}

pub fn relative_time(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    let (min, hour, day) = (60, 3600, 86_400);
    match secs {
        s if s < min => "ahora".to_string(),
        s if s < hour => format!("hace {} min", s / min),
        s if s < day => format!("hace {}h", s / hour),
        s if s < 7 * day => format!("hace {}d", s / day),
        s if s < 30 * day => format!("hace {} sem", s / (7 * day)),
        s if s < 365 * day => match s / (30 * day) {
            1 => "hace 1 mes".to_string(),
            n => format!("hace {n} meses"),
        },
        s => match s / (365 * day) {
            1 => "hace 1 año".to_string(),
            n => format!("hace {n} años"),
        },
    }
}

pub fn matches_query(name: &str, path: &str, query: &str) -> bool {
    let name = name.to_lowercase();
    let path = path.to_lowercase();
    query
        .split_whitespace()
        .map(str::to_lowercase)
        .all(|w| name.contains(&w) || path.contains(&w))
}

fn count_files(root: &Path, cap: usize) -> usize {
    let mut stack = vec![root.to_path_buf()];
    let mut count = 0;
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if entry.file_name() != ".git" {
                    stack.push(entry.path());
                }
                continue;
            }
            count += 1;
            if count > cap {
                return count;
            }
        }
    }
    count
}

fn count_label(count: usize) -> String {
    if count > FILE_CAP {
        return format!("{FILE_CAP}+");
    }
    count.to_string()
}

fn last_commit(path: &Path) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["log", "-1", "--format=%h %s"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

struct Project {
    path: PathBuf,
    name: String,
    short: String,
    head: Option<Head>,
    git: bool,
    touched: Option<SystemTime>,
    recent: bool,
}

impl Project {
    fn scan(path: PathBuf, recent: bool, places: &Places) -> Self {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let short = places.short(&path);
        let dir = git_dir(&path);
        let head = dir
            .as_ref()
            .and_then(|d| std::fs::read_to_string(d.join("HEAD")).ok())
            .and_then(|t| Head::parse(&t));
        let mut stamps = vec![path.clone()];
        if let Some(d) = &dir {
            stamps.extend([d.join("HEAD"), d.join("index"), d.join("logs").join("HEAD")]);
        }
        let touched = stamps
            .iter()
            .filter_map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
            .max();
        Self {
            path,
            name,
            short,
            head,
            git: dir.is_some(),
            touched,
            recent,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Details {
    commit: Option<String>,
    files: usize,
}

#[derive(Default)]
struct DetailCache {
    done: HashMap<PathBuf, Details>,
    pending: HashSet<PathBuf>,
}

struct Inspector {
    shared: Arc<Mutex<DetailCache>>,
    worker: Option<Sender<PathBuf>>,
    tx: Sender<Msg>,
}

impl Inspector {
    fn new(tx: Sender<Msg>) -> Self {
        Self {
            shared: Arc::default(),
            worker: None,
            tx,
        }
    }

    fn lock(shared: &Mutex<DetailCache>) -> MutexGuard<'_, DetailCache> {
        shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn get(&self, path: &Path) -> Option<Details> {
        Self::lock(&self.shared).done.get(path).cloned()
    }

    fn clear(&self) {
        Self::lock(&self.shared).done.clear();
    }

    fn request(&mut self, path: &Path) {
        {
            let mut cache = Self::lock(&self.shared);
            if cache.done.contains_key(path) || !cache.pending.insert(path.to_path_buf()) {
                return;
            }
        }
        let path = path.to_path_buf();
        if let Some(worker) = &self.worker
            && worker.send(path.clone()).is_ok()
        {
            return;
        }
        let (worker, jobs) = mpsc::channel();
        let _ = worker.send(path);
        self.worker = Some(worker);
        let shared = Arc::clone(&self.shared);
        let tx = self.tx.clone();
        std::thread::spawn(move || Self::work(&jobs, &shared, &tx));
    }

    fn work(jobs: &Receiver<PathBuf>, shared: &Mutex<DetailCache>, tx: &Sender<Msg>) {
        while let Ok(first) = jobs.recv() {
            let mut batch: Vec<PathBuf> = std::iter::once(first).chain(jobs.try_iter()).collect();
            let Some(path) = batch.pop() else { continue };
            {
                let mut cache = Self::lock(shared);
                for skipped in &batch {
                    cache.pending.remove(skipped);
                }
            }
            let details = Details {
                commit: last_commit(&path),
                files: count_files(&path, FILE_CAP),
            };
            {
                let mut cache = Self::lock(shared);
                cache.pending.remove(&path);
                cache.done.insert(path, details);
            }
            if tx.send(Msg::Tick).is_err() {
                break;
            }
        }
    }
}

enum Row {
    Header(&'static str),
    Gap,
    Item(usize),
}

impl Row {
    fn selectable(&self) -> bool {
        matches!(self, Row::Item(_))
    }
}

#[derive(Default)]
struct Hits {
    list: Rect,
    search: Rect,
    account: Rect,
    buttons: Vec<(Rect, Action)>,
}

fn button_cells(width: u16, full: &[&str; 4], short: &[&str; 4]) -> (Vec<(u16, u16, u16)>, bool) {
    for (labels, compact) in [(full, false), (short, true)] {
        let natural: Vec<u16> = labels.iter().map(|l| l.width() as u16 + 4).collect();
        let total = natural.iter().sum::<u16>() + 3;
        if total <= width {
            let extra = width - total;
            let mut x = 0;
            let mut cells = Vec::new();
            for (i, w) in natural.iter().enumerate() {
                let w = w + extra / 4 + u16::from((i as u16) < extra % 4);
                cells.push((x, 0, w));
                x += w + 1;
            }
            return (cells, compact);
        }
    }
    let half = width.saturating_sub(1) / 2;
    (
        (0..4u16)
            .map(|i| ((i % 2) * (half + 1), i / 2, half))
            .collect(),
        true,
    )
}

fn fit(text: &str, max: usize) -> String {
    if text.width() <= max {
        return text.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w + 1 > max {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    out
}

fn put(buf: &mut Buffer, x: u16, y: u16, text: &str, max: u16, style: Style) -> u16 {
    if max == 0 {
        return x;
    }
    buf.set_stringn(x, y, fit(text, max as usize), max as usize, style)
        .0
}

pub struct ProjectsScreen {
    places: Places,
    store: ProjectStore,
    tx: Sender<Msg>,
    visible: bool,
    projects: Vec<Project>,
    rows: Vec<Row>,
    list: ListState,
    query: LineInput,
    focus: Focus,
    user: Option<String>,
    checked: bool,
    mode: Mode,
    inspector: Inspector,
    hits: Hits,
}

impl ProjectsScreen {
    pub fn new(places: Places, store: ProjectStore, tx: Sender<Msg>) -> Self {
        Self {
            places,
            store,
            inspector: Inspector::new(tx.clone()),
            tx,
            visible: false,
            projects: Vec::new(),
            rows: Vec::new(),
            list: ListState::default(),
            query: LineInput::new(""),
            focus: Focus::List,
            user: None,
            checked: false,
            mode: Mode::List,
            hits: Hits::default(),
        }
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn show(&mut self) {
        self.visible = true;
        self.mode = Mode::List;
        self.focus = Focus::List;
        self.query = LineInput::new("");
        self.inspector.clear();
        self.reload();
        Gh::spawn_account(self.tx.clone());
    }

    pub fn hide(&mut self) {
        self.visible = false;
        self.mode = Mode::List;
    }

    pub fn remember(&self, path: &Path) -> io::Result<()> {
        self.store.add_recent(path)
    }

    pub fn set_user(&mut self, user: Option<String>) {
        self.user = user;
        self.checked = true;
    }

    pub fn set_repos(&mut self, result: Result<Vec<Repo>, String>) {
        if let Mode::Repos(picker) = &mut self.mode {
            picker.finish(result);
        }
    }

    fn reload(&mut self) {
        let recent = self.store.recent();
        let local: Vec<PathBuf> = self
            .places
            .local_projects()
            .into_iter()
            .filter(|p| !recent.contains(p))
            .collect();
        let places = &self.places;
        let mut projects: Vec<Project> = recent
            .into_iter()
            .map(|p| Project::scan(p, true, places))
            .collect();
        projects.extend(local.into_iter().map(|p| Project::scan(p, false, places)));
        self.projects = projects;
        self.refilter();
    }

    fn refilter(&mut self) {
        let query = self.query.text();
        let hits: Vec<usize> = (0..self.projects.len())
            .filter(|&i| matches_query(&self.projects[i].name, &self.projects[i].short, query))
            .collect();
        let mut rows = Vec::new();
        for (title, recent) in [("RECIENTES", true), ("LOCALES", false)] {
            let group: Vec<usize> = hits
                .iter()
                .copied()
                .filter(|&i| self.projects[i].recent == recent)
                .collect();
            if group.is_empty() {
                continue;
            }
            if !rows.is_empty() {
                rows.push(Row::Gap);
            }
            rows.push(Row::Header(title));
            rows.extend(group.into_iter().map(Row::Item));
        }
        self.rows = rows;
        self.list = ListState {
            height: self.list.height,
            ..ListState::default()
        };
        if let Some(first) = self.rows.iter().position(Row::selectable) {
            self.list.select(first as isize, self.rows.len());
            self.list.offset = 0;
        }
    }

    fn selected(&self) -> Option<&Project> {
        match self.rows.get(self.list.selected) {
            Some(Row::Item(i)) => self.projects.get(*i),
            _ => None,
        }
    }

    fn go(&mut self, target: isize, dir: isize) {
        let len = self.rows.len() as isize;
        if len == 0 {
            return;
        }
        let mut i = target.clamp(0, len - 1);
        while i >= 0 && i < len && !self.rows[i as usize].selectable() {
            i += dir;
        }
        if i >= 0 && i < len {
            self.list.select(i, len as usize);
            if self.rows[..i as usize].iter().all(|r| !r.selectable()) {
                self.list.offset = 0;
            }
        }
    }

    fn clone_outcome(&self, text: &str) -> Outcome {
        let Some(spec) = CloneSpec::parse(text) else {
            return Outcome::Status("Falta la URL o dueño/repo".to_string());
        };
        let dest = self.places.base().join(spec.name());
        if dest.is_dir() {
            return Outcome::Open(dest);
        }
        if dest.exists() {
            return Outcome::Status(format!(
                "Ya existe {} y no es una carpeta",
                self.places.short(&dest)
            ));
        }
        Outcome::Run {
            command: spec.command(&dest, self.places.base()),
            note: format!(
                "Clonando {} en la terminal. Cuando termine, abre {} desde F6",
                spec.name(),
                spec.name()
            ),
        }
    }

    fn open_outcome(&self, text: &str) -> Outcome {
        match crate::shell::canonical(&self.places.expand(text)) {
            Ok(path) if path.is_dir() => Outcome::Open(path),
            _ => Outcome::Status(format!("No existe la carpeta {}", text.trim())),
        }
    }

    fn open_selected(&self) -> Outcome {
        match self.selected() {
            Some(project) => Outcome::Open(project.path.clone()),
            None => Outcome::None,
        }
    }

    fn run_action(&mut self, action: Action) -> Outcome {
        match action {
            Action::OpenFolder => {
                let start = format!("{}/", self.places.short(self.places.base()));
                self.mode = Mode::Prompt(PromptKind::Open, LineInput::new(&start));
            }
            Action::Clone => self.mode = Mode::Prompt(PromptKind::Clone, LineInput::new("")),
            Action::Repos if self.checked && self.user.is_none() => {
                return Outcome::Status("Inicia sesión en GitHub primero".to_string());
            }
            Action::Repos => {
                self.mode = Mode::Repos(RepoPicker::new());
                Gh::spawn_repos(self.tx.clone());
            }
            Action::Account if self.user.is_some() => {
                let note = "Cerrando sesión de GitHub en la terminal".to_string();
                return Outcome::Run {
                    command: LOGOUT_COMMAND.to_string(),
                    note,
                };
            }
            Action::Account => {
                let note = "Sigue los pasos en la terminal y vuelve con F6".to_string();
                return Outcome::Run {
                    command: login_command(Shell::native()),
                    note,
                };
            }
        }
        Outcome::None
    }

    pub fn key(&mut self, k: KeyEvent) -> Outcome {
        match &mut self.mode {
            Mode::List => self.list_key(k),
            Mode::Prompt(..) => self.prompt_key(k),
            Mode::Repos(_) => self.repos_key(k),
        }
    }

    fn list_key(&mut self, k: KeyEvent) -> Outcome {
        let last = ACTIONS.len() - 1;
        match k.code {
            KeyCode::Tab => {
                self.focus = match self.focus {
                    Focus::Button(i) if i < last => Focus::Button(i + 1),
                    Focus::Button(_) => Focus::List,
                    _ => Focus::Button(0),
                };
                return Outcome::None;
            }
            KeyCode::BackTab => {
                self.focus = match self.focus {
                    Focus::Button(0) => Focus::List,
                    Focus::Button(i) => Focus::Button(i - 1),
                    _ => Focus::Button(last),
                };
                return Outcome::None;
            }
            _ => {}
        }
        match self.focus {
            Focus::Button(i) => self.button_key(i, k),
            Focus::Search => self.search_key(k),
            Focus::List => self.browse_key(k),
        }
    }

    fn navigate(&mut self, k: KeyEvent) -> Option<Outcome> {
        let s = self.list.selected as isize;
        let page = self.list.page();
        match k.code {
            KeyCode::Up => self.go(s - 1, -1),
            KeyCode::Down => self.go(s + 1, 1),
            KeyCode::PageUp => self.go(s - page, -1),
            KeyCode::PageDown => self.go(s + page, 1),
            KeyCode::Enter => return Some(self.open_selected()),
            _ => return None,
        }
        Some(Outcome::None)
    }

    fn browse_key(&mut self, k: KeyEvent) -> Outcome {
        if let Some(outcome) = self.navigate(k) {
            return outcome;
        }
        let plain = !k
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match k.code {
            KeyCode::Esc => return self.escape(),
            KeyCode::Home => self.go(0, 1),
            KeyCode::End => self.go(isize::MAX / 2, -1),
            KeyCode::Char('/') => self.focus = Focus::Search,
            KeyCode::Char(_) | KeyCode::Backspace if plain => {
                self.focus = Focus::Search;
                return self.search_key(k);
            }
            _ => {}
        }
        Outcome::None
    }

    fn search_key(&mut self, k: KeyEvent) -> Outcome {
        if let Some(outcome) = self.navigate(k) {
            return outcome;
        }
        if k.code == KeyCode::Esc {
            return self.escape();
        }
        if self.query.handle(k) {
            self.refilter();
        }
        Outcome::None
    }

    fn escape(&mut self) -> Outcome {
        if self.query.text().is_empty() {
            return Outcome::Close;
        }
        self.query = LineInput::new("");
        self.focus = Focus::List;
        self.refilter();
        Outcome::None
    }

    fn button_key(&mut self, i: usize, k: KeyEvent) -> Outcome {
        match k.code {
            KeyCode::Left => self.focus = Focus::Button(i.saturating_sub(1)),
            KeyCode::Right => self.focus = Focus::Button((i + 1).min(ACTIONS.len() - 1)),
            KeyCode::Up | KeyCode::Esc => self.focus = Focus::List,
            KeyCode::Char('/') => self.focus = Focus::Search,
            KeyCode::Enter | KeyCode::Char(' ') => return self.run_action(ACTIONS[i]),
            _ => {}
        }
        Outcome::None
    }

    fn prompt_key(&mut self, k: KeyEvent) -> Outcome {
        let Mode::Prompt(kind, input) = &mut self.mode else {
            return Outcome::None;
        };
        match k.code {
            KeyCode::Esc => self.mode = Mode::List,
            KeyCode::Enter => {
                let text = input.text().to_string();
                return match kind {
                    PromptKind::Open => self.open_outcome(&text),
                    PromptKind::Clone => self.clone_outcome(&text),
                };
            }
            _ => {
                input.handle(k);
            }
        }
        Outcome::None
    }

    fn repos_key(&mut self, k: KeyEvent) -> Outcome {
        let Mode::Repos(picker) = &mut self.mode else {
            return Outcome::None;
        };
        let page = picker.list.page();
        match k.code {
            KeyCode::Esc => self.mode = Mode::List,
            KeyCode::Up => picker.move_by(-1),
            KeyCode::Down => picker.move_by(1),
            KeyCode::PageUp => picker.move_by(-page),
            KeyCode::PageDown => picker.move_by(page),
            KeyCode::Enter => {
                if let Some(name) = picker.chosen() {
                    return self.clone_outcome(&name);
                }
            }
            _ => picker.type_key(k),
        }
        Outcome::None
    }

    pub fn paste(&mut self, text: &str) {
        match &mut self.mode {
            Mode::Prompt(_, input) => input.insert_str(text),
            Mode::Repos(picker) => {
                picker.filter.insert_str(text);
                picker.list = ListState {
                    height: picker.list.height,
                    ..ListState::default()
                };
            }
            Mode::List => {
                self.focus = Focus::Search;
                self.query.insert_str(text);
                self.refilter();
            }
        }
    }

    pub fn mouse(&mut self, m: MouseEvent) -> Outcome {
        let pos = Position::new(m.column, m.row);
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => self.press(pos),
            MouseEventKind::ScrollUp => self.wheel(-3),
            MouseEventKind::ScrollDown => self.wheel(3),
            _ => Outcome::None,
        }
    }

    fn press(&mut self, pos: Position) -> Outcome {
        if let Some(&(_, action)) = self.hits.buttons.iter().find(|(r, _)| r.contains(pos)) {
            if let Some(i) = ACTIONS.iter().position(|a| *a == action) {
                self.focus = Focus::Button(i);
            }
            self.mode = Mode::List;
            return self.run_action(action);
        }
        if self.hits.account.contains(pos) {
            return self.run_action(Action::Account);
        }
        let in_list = matches!(self.mode, Mode::List);
        if in_list && self.hits.search.contains(pos) {
            self.focus = Focus::Search;
            return Outcome::None;
        }
        if self.hits.list.contains(pos) {
            return self.click((pos.y - self.hits.list.y) as usize);
        }
        Outcome::None
    }

    fn wheel(&mut self, delta: isize) -> Outcome {
        match &mut self.mode {
            Mode::List => self.list.scroll(delta, self.rows.len()),
            Mode::Repos(picker) => {
                let len = picker.matches().len();
                picker.list.scroll(delta, len);
            }
            Mode::Prompt(..) => {}
        }
        Outcome::None
    }

    fn click(&mut self, row: usize) -> Outcome {
        match &mut self.mode {
            Mode::List => {
                let index = self.list.offset + row;
                if !self.rows.get(index).is_some_and(Row::selectable) {
                    return Outcome::None;
                }
                if matches!(self.focus, Focus::Button(_)) {
                    self.focus = Focus::List;
                }
                if index == self.list.selected {
                    return self.open_selected();
                }
                self.list.select(index as isize, self.rows.len());
                Outcome::None
            }
            Mode::Repos(picker) => match picker.row(row) {
                Some(name) => self.clone_outcome(&name),
                None => Outcome::None,
            },
            Mode::Prompt(..) => Outcome::None,
        }
    }

    fn hint(&self) -> &'static str {
        match (&self.mode, self.focus) {
            (Mode::Prompt(..), _) => "Enter confirmar · Esc cancelar",
            (Mode::Repos(_), _) => "↑↓ elegir · Enter clonar y abrir · Esc volver",
            (Mode::List, Focus::Search) => {
                "Escribe para filtrar · ↑↓ elegir · Enter abrir · Tab acciones · Esc limpiar"
            }
            (Mode::List, Focus::Button(_)) => {
                "←→ elegir · Enter activar · Tab siguiente · Esc volver a la lista"
            }
            (Mode::List, Focus::List) => {
                "↑↓ elegir · Enter abrir · / buscar · Tab acciones · Esc cerrar"
            }
        }
    }

    fn account_label(&self) -> (String, bool, &'static str) {
        match (&self.user, self.checked) {
            (Some(user), _) => (format!("● GitHub: {user}"), false, "Cerrar sesión"),
            (None, true) => ("○ Iniciar sesión".to_string(), true, "Iniciar sesión"),
            (None, false) => ("… GitHub".to_string(), false, "Iniciar sesión"),
        }
    }

    pub fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) -> Option<(u16, u16)> {
        self.hits = Hits::default();
        if area.width < 12 || area.height < 5 {
            return None;
        }
        let inner = Rect::new(area.x + 1, area.y, area.width - 2, area.height);
        let dim = Style::default().fg(theme.dim);
        let footer = inner.bottom() - 1;
        put(buf, inner.x, footer, self.hint(), inner.width, dim);

        let (status, clickable, account) = self.account_label();
        let status_style = match (&self.user, clickable) {
            (Some(_), _) => Style::default().fg(theme.done),
            (None, true) => Style::default().fg(theme.warn).add_modifier(Modifier::BOLD),
            (None, false) => dim,
        };
        let status_w = (status.width() as u16).min(inner.width / 2);
        let status_x = inner.right() - status_w;
        put(buf, status_x, inner.y, &status, status_w, status_style);
        if clickable {
            self.hits.account = Rect::new(status_x, inner.y, status_w, 1);
        }

        let buttons_top = self.render_buttons(inner, footer, account, buf, theme);
        let field = Rect::new(inner.x, inner.y, status_x.saturating_sub(inner.x + 2), 1);
        let mut cursor = None;
        match &mut self.mode {
            Mode::List => {
                let focused = self.focus == Focus::Search;
                let bg = if focused {
                    theme.row_focus
                } else {
                    theme.row_idle
                };
                buf.set_style(field, Style::default().bg(bg));
                put(
                    buf,
                    field.x + 1,
                    field.y,
                    "/",
                    field.width.saturating_sub(1),
                    Style::default().fg(theme.main).bg(bg),
                );
                let text_x = field.x + 3;
                let room = field.right().saturating_sub(text_x + 1);
                if self.query.text().is_empty() && !focused {
                    put(buf, text_x, field.y, "buscar proyectos", room, dim.bg(bg));
                } else {
                    put(
                        buf,
                        text_x,
                        field.y,
                        self.query.text(),
                        room,
                        Style::default().fg(theme.text).bg(bg),
                    );
                }
                let col = text_x + self.query.cursor_column() as u16;
                if focused && col < field.right() {
                    cursor = Some((col, field.y));
                }
                self.hits.search = field;
                let top = inner.y + 2;
                let content = Rect::new(
                    inner.x,
                    top,
                    inner.width,
                    buttons_top.saturating_sub(top + 1),
                );
                self.render_browser(content, buf, theme);
            }
            Mode::Prompt(kind, input) => {
                let label = match kind {
                    PromptKind::Open => "Abrir carpeta (ruta, ~ es tu home)",
                    PromptKind::Clone => "Clonar (URL de git o dueño/repo de GitHub)",
                };
                put(buf, inner.x, inner.y, label, field.width, dim);
                cursor = Self::render_input(buf, inner, input, theme);
            }
            Mode::Repos(picker) => {
                put(
                    buf,
                    inner.x,
                    inner.y,
                    "Mis repositorios de GitHub · escribe para filtrar",
                    field.width,
                    dim,
                );
                cursor = Self::render_input(buf, inner, &picker.filter, theme);
                let top = inner.y + 3;
                let list = Rect::new(area.x, top, area.width, buttons_top.saturating_sub(top + 1));
                self.hits.list = list;
                picker.render(list, buf, theme);
            }
        }
        cursor
    }

    fn render_input(
        buf: &mut Buffer,
        inner: Rect,
        input: &LineInput,
        theme: &Theme,
    ) -> Option<(u16, u16)> {
        let y = inner.y + 1;
        if y >= inner.bottom() {
            return None;
        }
        let style = Style::default().fg(theme.text).bg(theme.row_idle);
        buf.set_style(Rect::new(inner.x, y, inner.width, 1), style);
        put(
            buf,
            inner.x + 1,
            y,
            input.text(),
            inner.width.saturating_sub(2),
            style,
        );
        let col = inner.x + 1 + input.cursor_column() as u16;
        (col < inner.right()).then_some((col, y))
    }

    fn render_buttons(
        &mut self,
        inner: Rect,
        footer: u16,
        account: &str,
        buf: &mut Buffer,
        theme: &Theme,
    ) -> u16 {
        let full = [
            "Abrir carpeta",
            "Clonar repositorio",
            "Mis repositorios de GitHub",
            account,
        ];
        let short = ["Abrir", "Clonar", "Mis repos", account];
        let (cells, compact) = button_cells(inner.width, &full, &short);
        let labels = if compact { short } else { full };
        let rows = cells.iter().map(|c| c.1).max().unwrap_or(0) + 1;
        let height = if inner.height >= 16 { 3 } else { 1 };
        let top = footer.saturating_sub(rows * height);
        if top < inner.y + 3 {
            return footer;
        }
        for (i, &(dx, row, w)) in cells.iter().enumerate() {
            let rect = Rect::new(inner.x + dx, top + row * height, w, height);
            let focused = matches!(self.mode, Mode::List) && self.focus == Focus::Button(i);
            let label = fit(labels[i], w.saturating_sub(4) as usize);
            let label_x = rect.x + (w.saturating_sub(label.width() as u16)) / 2;
            let label_y = rect.y + height / 2;
            if height == 3 {
                Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(theme.border(focused))
                    .render(rect, buf);
                let style = if focused {
                    Style::default().fg(theme.main).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text)
                };
                put(buf, label_x, label_y, &label, w.saturating_sub(2), style);
            } else {
                let style = if focused {
                    Style::default()
                        .fg(theme.on_main)
                        .bg(theme.main)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text).bg(theme.row_idle)
                };
                buf.set_style(rect, style);
                put(buf, label_x, label_y, &label, w.saturating_sub(2), style);
            }
            self.hits.buttons.push((rect, ACTIONS[i]));
        }
        top
    }

    fn render_browser(&mut self, content: Rect, buf: &mut Buffer, theme: &Theme) {
        if content.height == 0 {
            return;
        }
        let wide = content.width + 2 >= PREVIEW_MIN_WIDTH;
        let list_w = if wide {
            content.width * 3 / 5
        } else {
            content.width
        };
        let list = Rect::new(content.x, content.y, list_w, content.height);
        self.render_list(list, buf, theme);
        if wide {
            let card = Rect::new(
                list.right() + 2,
                content.y,
                content.right().saturating_sub(list.right() + 2),
                content.height,
            );
            self.render_card(card, buf, theme);
        }
    }

    fn render_list(&mut self, rect: Rect, buf: &mut Buffer, theme: &Theme) {
        self.hits.list = rect;
        self.list.set_height(rect.height as usize, self.rows.len());
        let dim = Style::default().fg(theme.dim);
        if self.rows.is_empty() {
            let message = if self.query.text().is_empty() {
                format!(
                    "No hay proyectos en {}. Abre una carpeta o clona un repositorio",
                    self.places.short(self.places.base())
                )
            } else {
                format!("Sin resultados para «{}»", self.query.text())
            };
            put(
                buf,
                rect.x + 1,
                rect.y,
                &message,
                rect.width.saturating_sub(1),
                dim,
            );
            return;
        }
        let now = SystemTime::now();
        let active =
            matches!(self.mode, Mode::List) && matches!(self.focus, Focus::List | Focus::Search);
        let (offset, selected) = (self.list.offset, self.list.selected);
        for (i, row) in self
            .rows
            .iter()
            .enumerate()
            .skip(offset)
            .take(rect.height as usize)
        {
            let y = rect.y + (i - offset) as u16;
            let index = match row {
                Row::Gap => continue,
                Row::Header(title) => {
                    put(
                        buf,
                        rect.x + 1,
                        y,
                        title,
                        rect.width.saturating_sub(1),
                        dim.add_modifier(Modifier::BOLD),
                    );
                    continue;
                }
                Row::Item(index) => *index,
            };
            let project = &self.projects[index];
            let mut name = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
            let mut branch = Style::default().fg(theme.main);
            let mut muted = dim;
            if i == selected {
                let (fg, bg) = if active {
                    (Some(theme.on_main), theme.main)
                } else {
                    (None, theme.row_focus)
                };
                buf.set_style(Rect::new(rect.x, y, rect.width, 1), Style::default().bg(bg));
                for style in [&mut name, &mut branch, &mut muted] {
                    *style = style.bg(bg);
                    if let Some(fg) = fg {
                        *style = style.fg(fg);
                    }
                }
            }
            let right = rect.right().saturating_sub(1);
            let mut limit = right;
            let when = project
                .touched
                .map(|t| relative_time(now.duration_since(t).unwrap_or_default()));
            if let Some(when) = when.filter(|_| rect.width >= 36) {
                let w = when.width() as u16;
                put(buf, right - w, y, &when, w, muted);
                limit = right.saturating_sub(w + 2);
            }
            let mut x = put(
                buf,
                rect.x + 2,
                y,
                &project.name,
                limit.saturating_sub(rect.x + 2),
                name,
            );
            if let Some(head) = &project.head
                && x + 6 < limit
            {
                x = put(
                    buf,
                    x + 2,
                    y,
                    &format!("⎇ {}", head.label()),
                    limit - x - 2,
                    branch,
                );
            }
            if x + 6 < limit {
                put(buf, x + 2, y, &project.short, limit - x - 2, muted);
            }
        }
    }

    fn render_card(&mut self, rect: Rect, buf: &mut Buffer, theme: &Theme) {
        if rect.width < 10 || rect.height < 3 {
            return;
        }
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(theme.border(false))
            .render(rect, buf);
        let body = Rect::new(
            rect.x + 2,
            rect.y + 1,
            rect.width.saturating_sub(4),
            rect.height.saturating_sub(2),
        );
        let dim = Style::default().fg(theme.dim);
        let Some(project) = self.selected() else {
            put(
                buf,
                body.x,
                body.y,
                "Ningún proyecto seleccionado",
                body.width,
                dim,
            );
            return;
        };
        let path = project.path.clone();
        let details = self.inspector.get(&path);
        let mut lines: Vec<(&str, String)> = vec![("Ruta", project.short.clone())];
        lines.push((
            "Rama",
            project
                .head
                .as_ref()
                .map_or_else(|| "sin git".to_string(), |h| h.label().to_string()),
        ));
        let commit = match (&details, project.git) {
            (_, false) => "—".to_string(),
            (None, true) => "cargando…".to_string(),
            (Some(d), true) => d
                .commit
                .clone()
                .unwrap_or_else(|| "sin commits".to_string()),
        };
        lines.push(("Último commit", commit));
        lines.push((
            "Archivos",
            details
                .as_ref()
                .map_or_else(|| "…".to_string(), |d| count_label(d.files)),
        ));
        if let Some(t) = project.touched {
            lines.push((
                "Modificado",
                relative_time(SystemTime::now().duration_since(t).unwrap_or_default()),
            ));
        }
        let title = Style::default().fg(theme.main).add_modifier(Modifier::BOLD);
        put(buf, body.x, body.y, &project.name, body.width, title);
        let label_w = 15.min(body.width / 2);
        let value = Style::default().fg(theme.text);
        for (n, (label, text)) in lines.iter().enumerate() {
            let y = body.y + 2 + n as u16;
            if y >= body.bottom() {
                break;
            }
            put(buf, body.x, y, label, label_w, dim);
            put(buf, body.x + label_w, y, text, body.width - label_w, value);
        }
        if details.is_none() {
            self.inspector.request(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!("tcode-test-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn dir(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            std::fs::create_dir_all(&path).unwrap();
            path
        }

        fn store(&self) -> ProjectStore {
            ProjectStore::new(self.0.join("cfg").join("tcode").join("state.json"))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn spec(text: &str) -> CloneSpec {
        CloneSpec::parse(text).unwrap()
    }

    #[test]
    fn missing_file_gives_no_recent() {
        let tmp = TempDir::new();
        assert!(tmp.store().recent().is_empty());
    }

    #[test]
    fn corrupt_file_is_ignored() {
        let tmp = TempDir::new();
        let store = tmp.store();
        std::fs::create_dir_all(tmp.0.join("cfg").join("tcode")).unwrap();
        std::fs::write(&store.file, "{no es json").unwrap();
        assert!(store.recent().is_empty());
        let a = tmp.dir("a");
        store.add_recent(&a).unwrap();
        assert_eq!(store.recent(), vec![a]);
    }

    #[test]
    fn add_recent_puts_latest_first_and_dedupes() {
        let tmp = TempDir::new();
        let store = tmp.store();
        let (a, b) = (tmp.dir("a"), tmp.dir("b"));
        store.add_recent(&a).unwrap();
        store.add_recent(&b).unwrap();
        store.add_recent(&a).unwrap();
        assert_eq!(store.recent(), vec![a, b]);
    }

    #[test]
    fn recent_is_capped_at_twelve() {
        let tmp = TempDir::new();
        let store = tmp.store();
        let dirs: Vec<PathBuf> = (0..15).map(|i| tmp.dir(&format!("p{i}"))).collect();
        for d in &dirs {
            store.add_recent(d).unwrap();
        }
        let recent = store.recent();
        assert_eq!(recent.len(), MAX_RECENT);
        assert_eq!(recent[0], dirs[14]);
        assert_eq!(recent[11], dirs[3]);
    }

    #[test]
    fn recent_skips_missing_dirs() {
        let tmp = TempDir::new();
        let store = tmp.store();
        let (a, b) = (tmp.dir("a"), tmp.dir("b"));
        store.add_recent(&a).unwrap();
        store.add_recent(&b).unwrap();
        std::fs::remove_dir_all(&b).unwrap();
        assert_eq!(store.recent(), vec![a]);
    }

    #[test]
    fn round_trip_with_odd_names() {
        let tmp = TempDir::new();
        let store = tmp.store();
        // Windows no permite comillas dobles, barras invertidas ni tabulaciones en nombres.
        let mut names = vec!["con espacios", "comilla's", "ñandú ✔ 日本"];
        if cfg!(unix) {
            names.extend(["comi\"lla", "back\\slash", "tab\tnombre"]);
        }
        let dirs: Vec<PathBuf> = names.iter().map(|n| tmp.dir(n)).collect();
        for d in &dirs {
            store.add_recent(d).unwrap();
        }
        let mut expected = dirs.clone();
        expected.reverse();
        assert_eq!(store.recent(), expected);
    }

    #[test]
    fn other_keys_are_preserved() {
        let tmp = TempDir::new();
        let store = tmp.store();
        std::fs::create_dir_all(tmp.0.join("cfg").join("tcode")).unwrap();
        std::fs::write(&store.file, "{\"theme\": \"x\", \"n\": 3, \"recent\": []}").unwrap();
        store.add_recent(&tmp.dir("a")).unwrap();
        let json = Json::parse(&std::fs::read_to_string(&store.file).unwrap()).unwrap();
        assert_eq!(json.get("theme").and_then(Json::as_str), Some("x"));
        assert_eq!(json.get("n"), Some(&Json::Num("3".to_string())));
    }

    #[test]
    fn ui_prefs_keep_recent_and_unknown_keys() {
        let tmp = TempDir::new();
        let store = tmp.store();
        std::fs::create_dir_all(tmp.0.join("cfg").join("tcode")).unwrap();
        std::fs::write(
            &store.file,
            "{\"extra\": 1, \"ui\": {\"otra\": true, \"theme\": \"mono\"}}",
        )
        .unwrap();
        let a = tmp.dir("a");
        store.add_recent(&a).unwrap();
        store
            .set_ui(vec![("theme".to_string(), Json::Str("retro".to_string()))])
            .unwrap();
        let json = Json::parse(&std::fs::read_to_string(&store.file).unwrap()).unwrap();
        assert_eq!(json.get("extra"), Some(&Json::Num("1".to_string())));
        assert_eq!(store.recent(), vec![a]);
        let ui = store.ui().unwrap();
        assert_eq!(ui.get("theme").and_then(Json::as_str), Some("retro"));
        assert_eq!(ui.get("otra"), Some(&Json::Bool(true)));
    }

    #[test]
    fn ui_is_created_when_missing() {
        let tmp = TempDir::new();
        let store = tmp.store();
        assert!(store.ui().is_none());
        store
            .set_ui(vec![("split".to_string(), Json::Num("300".to_string()))])
            .unwrap();
        assert_eq!(
            store
                .ui()
                .and_then(|u| u.get("split").and_then(Json::as_u16)),
            Some(300)
        );
    }

    #[test]
    fn written_shape_is_recent_array() {
        let tmp = TempDir::new();
        let store = tmp.store();
        store.add_recent(&tmp.dir("a")).unwrap();
        let json = Json::parse(&std::fs::read_to_string(&store.file).unwrap()).unwrap();
        assert_eq!(
            json.get("recent")
                .and_then(Json::as_array)
                .map(<[Json]>::len),
            Some(1)
        );
    }

    #[test]
    fn json_reads_escapes_and_surrogates() {
        let json = Json::parse("[\"\\u00f1\\n\\ud83d\\ude00\", \"\\\"\"]").unwrap();
        let items = json.as_array().unwrap();
        assert_eq!(items[0].as_str(), Some("ñ\n😀"));
        assert_eq!(items[1].as_str(), Some("\""));
    }

    #[test]
    fn json_rejects_garbage() {
        assert!(Json::parse("").is_none());
        assert!(Json::parse("{\"a\": }").is_none());
        assert!(Json::parse("[1, 2").is_none());
        assert!(Json::parse("[] x").is_none());
        assert!(Json::parse(&"[".repeat(500)).is_none());
    }

    #[test]
    fn name_from_sources() {
        assert_eq!(spec("owner/repo").name(), "repo");
        assert_eq!(spec("https://github.com/owner/repo").name(), "repo");
        assert_eq!(spec("https://github.com/owner/repo.git").name(), "repo");
        assert_eq!(spec("https://github.com/owner/repo/").name(), "repo");
        assert_eq!(spec("git@github.com:owner/repo.git").name(), "repo");
        assert_eq!(spec("ssh://git@host:2222/o/r.git").name(), "r");
        assert_eq!(spec("a/..").name(), "proyecto");
        assert_eq!(spec("  owner/mi.repo  ").name(), "mi.repo");
    }

    #[test]
    fn short_github_detection() {
        assert!(spec("owner/repo").is_short_github());
        assert!(spec("o-w_n.er/re.po-1").is_short_github());
        assert!(!spec("https://github.com/owner/repo").is_short_github());
        assert!(!spec("git@github.com:owner/repo.git").is_short_github());
        assert!(!spec("a/b/c").is_short_github());
        assert!(!spec("repo").is_short_github());
    }

    #[test]
    fn empty_source_is_rejected() {
        assert!(CloneSpec::parse("   ").is_none());
    }

    #[test]
    fn clone_command_is_quoted() {
        let base = Path::new("/home/u/Proyectos");
        let dest = base.join("repo");
        let dest_s = dest.to_string_lossy();
        let q = |s: &str| Shell::Posix.quote(s);
        assert_eq!(
            spec("owner/repo").command_with(Shell::Posix, &dest, base),
            format!(
                "mkdir -p /home/u/Proyectos && gh repo clone owner/repo {} && cd -- {}",
                q(&dest_s),
                q(&dest_s)
            )
        );
        let cmd = spec("https://x.org/a b/r.git").command_with(Shell::Posix, &dest, base);
        assert!(cmd.contains("git clone -- 'https://x.org/a b/r.git' "));
        let cmd = spec("owner/repo").command_with(Shell::PowerShell, &dest, base);
        assert!(cmd.starts_with("New-Item -ItemType Directory -Force -Path "));
        assert!(cmd.contains("; if ($?) { gh repo clone owner/repo "));
        assert!(cmd.ends_with(&format!(
            "Set-Location -LiteralPath {} }} }}",
            Shell::PowerShell.quote(&dest_s)
        )));
    }

    #[test]
    fn login_command_per_shell() {
        assert!(
            login_command(Shell::Posix)
                .ends_with("&& echo && echo '✔ Sesión iniciada. Vuelve con F6.'")
        );
        assert!(login_command(Shell::PowerShell).contains("if ($?) { Write-Host ''; "));
    }

    #[test]
    fn places_expand_and_shorten() {
        let places = Places::new(PathBuf::from("/home/u"), PathBuf::from("/home/u/Proyectos"));
        assert_eq!(places.expand("~"), PathBuf::from("/home/u"));
        assert_eq!(places.expand(" ~/x y "), PathBuf::from("/home/u/x y"));
        assert_eq!(places.expand("/tmp/a"), PathBuf::from("/tmp/a"));
        assert_eq!(
            places.short(Path::new("/home/u/Proyectos/a")),
            "~/Proyectos/a"
        );
        assert_eq!(places.short(Path::new("/opt/a")), "/opt/a");
    }

    #[test]
    fn local_projects_are_sorted_and_skip_hidden() {
        let tmp = TempDir::new();
        let base = tmp.dir("base");
        std::fs::create_dir_all(base.join("Beta")).unwrap();
        std::fs::create_dir_all(base.join("alfa")).unwrap();
        std::fs::create_dir_all(base.join(".oculta")).unwrap();
        std::fs::write(base.join("archivo"), "x").unwrap();
        let places = Places::new(tmp.0.clone(), base.clone());
        assert_eq!(
            places.local_projects(),
            vec![base.join("alfa"), base.join("Beta")]
        );
    }

    #[test]
    fn repo_list_parses() {
        let text = "[{\"nameWithOwner\":\"a/b\",\"description\":\"hola\"},{\"nameWithOwner\":\"c/d\",\"description\":null}]";
        let repos = Repo::parse_list(text).unwrap();
        assert_eq!(repos.len(), 2);
        assert_eq!(
            repos[0],
            Repo {
                full_name: "a/b".into(),
                description: "hola".into()
            }
        );
        assert_eq!(repos[1].description, "");
        assert!(Repo::parse_list("nope").is_none());
    }

    #[test]
    fn line_input_edits_unicode() {
        let mut input = LineInput::new("añb");
        input.handle(KeyCode::Left.into());
        input.handle(KeyCode::Backspace.into());
        assert_eq!(input.text(), "ab");
        input.insert_str("ñ\n");
        assert_eq!(input.text(), "añb");
    }

    fn screen(tmp: &TempDir) -> (ProjectsScreen, std::sync::mpsc::Receiver<Msg>) {
        let base = tmp.dir("base");
        for name in ["alfa", "beta", "gamma-web"] {
            std::fs::create_dir_all(base.join(name)).unwrap();
        }
        std::fs::create_dir_all(base.join("alfa").join(".git")).unwrap();
        std::fs::write(
            base.join("alfa").join(".git").join("HEAD"),
            "ref: refs/heads/main\n",
        )
        .unwrap();
        let (tx, rx) = mpsc::channel();
        let places = Places::new(tmp.0.clone(), base);
        let mut screen = ProjectsScreen::new(places, tmp.store(), tx);
        screen.reload();
        (screen, rx)
    }

    fn names(screen: &ProjectsScreen) -> Vec<String> {
        screen
            .rows
            .iter()
            .filter_map(|r| match r {
                Row::Item(i) => Some(screen.projects[*i].name.clone()),
                _ => None,
            })
            .collect()
    }

    fn dump(buf: &Buffer) -> String {
        let area = buf.area;
        let mut out = String::new();
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn type_text(screen: &mut ProjectsScreen, text: &str) {
        for c in text.chars() {
            screen.key(KeyCode::Char(c).into());
        }
    }

    #[test]
    fn head_parses_branch_and_detached() {
        assert_eq!(
            Head::parse("ref: refs/heads/main\n"),
            Some(Head::Branch("main".into()))
        );
        assert_eq!(
            Head::parse("ref: refs/heads/feature/x"),
            Some(Head::Branch("feature/x".into()))
        );
        assert_eq!(
            Head::parse("ref: refs/remotes/o/m"),
            Some(Head::Branch("refs/remotes/o/m".into()))
        );
        assert_eq!(
            Head::parse("0123456789abcdef0123456789abcdef01234567\n"),
            Some(Head::Detached("0123456".into()))
        );
        assert_eq!(Head::parse("ref: "), None);
        assert_eq!(Head::parse("basura"), None);
        assert_eq!(Head::parse(""), None);
    }

    #[test]
    fn git_dir_follows_gitdir_files() {
        let tmp = TempDir::new();
        let plain = tmp.dir("plain");
        assert_eq!(git_dir(&plain), None);
        let repo = tmp.dir("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        assert_eq!(git_dir(&repo), Some(repo.join(".git")));
        let linked = tmp.dir("linked");
        std::fs::write(
            linked.join(".git"),
            "gitdir: ../repo/.git/worktrees/linked\n",
        )
        .unwrap();
        assert_eq!(
            git_dir(&linked),
            Some(linked.join("../repo/.git/worktrees/linked"))
        );
        let absolute = tmp.dir("absolute");
        std::fs::write(
            absolute.join(".git"),
            format!("gitdir: {}", repo.join(".git").display()),
        )
        .unwrap();
        assert_eq!(git_dir(&absolute), Some(repo.join(".git")));
    }

    #[test]
    fn project_scan_reads_branch() {
        let tmp = TempDir::new();
        let repo = tmp.dir("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join(".git").join("HEAD"), "ref: refs/heads/dev\n").unwrap();
        let places = Places::new(tmp.0.clone(), tmp.0.clone());
        let project = Project::scan(repo, false, &places);
        assert_eq!(project.head, Some(Head::Branch("dev".into())));
        assert!(project.git);
        assert_eq!(project.short, "~/repo");
        assert!(project.touched.is_some());
        let plain = Project::scan(tmp.dir("plain"), true, &places);
        assert_eq!(plain.head, None);
        assert!(!plain.git);
    }

    #[test]
    fn relative_time_formats() {
        let s = Duration::from_secs;
        assert_eq!(relative_time(s(5)), "ahora");
        assert_eq!(relative_time(s(5 * 60)), "hace 5 min");
        assert_eq!(relative_time(s(2 * 3600 + 59)), "hace 2h");
        assert_eq!(relative_time(s(3 * 86_400)), "hace 3d");
        assert_eq!(relative_time(s(15 * 86_400)), "hace 2 sem");
        assert_eq!(relative_time(s(40 * 86_400)), "hace 1 mes");
        assert_eq!(relative_time(s(100 * 86_400)), "hace 3 meses");
        assert_eq!(relative_time(s(400 * 86_400)), "hace 1 año");
        assert_eq!(relative_time(s(800 * 86_400)), "hace 2 años");
    }

    #[test]
    fn query_matches_name_or_path_ignoring_case() {
        assert!(matches_query("TCode", "~/Proyectos/tcode", ""));
        assert!(matches_query("TCode", "~/Proyectos/tcode", "tco"));
        assert!(matches_query("web", "~/Trabajo/web", "trabajo"));
        assert!(matches_query("web", "~/Trabajo/web", "trab  WEB"));
        assert!(!matches_query("web", "~/Trabajo/web", "api"));
        assert!(!matches_query("web", "~/Trabajo/web", "web api"));
    }

    #[test]
    fn typing_filters_and_esc_clears_then_closes() {
        let tmp = TempDir::new();
        let (mut screen, _rx) = screen(&tmp);
        assert_eq!(names(&screen), vec!["alfa", "beta", "gamma-web"]);
        screen.key(KeyCode::Char('/').into());
        assert_eq!(screen.focus, Focus::Search);
        type_text(&mut screen, "ET");
        assert_eq!(names(&screen), vec!["beta"]);
        assert_eq!(screen.selected().map(|p| p.name.as_str()), Some("beta"));
        assert!(
            matches!(screen.key(KeyCode::Enter.into()), Outcome::Open(p) if p.ends_with("beta"))
        );
        type_text(&mut screen, "zz");
        assert!(names(&screen).is_empty());
        assert!(matches!(screen.key(KeyCode::Esc.into()), Outcome::None));
        assert_eq!(screen.query.text(), "");
        assert_eq!(names(&screen).len(), 3);
        assert!(matches!(screen.key(KeyCode::Esc.into()), Outcome::Close));
    }

    #[test]
    fn recent_and_local_are_grouped() {
        let tmp = TempDir::new();
        let (mut screen, _rx) = screen(&tmp);
        screen
            .remember(&tmp.0.join("base").join("gamma-web"))
            .unwrap();
        screen.reload();
        let headers: Vec<&str> = screen
            .rows
            .iter()
            .filter_map(|r| match r {
                Row::Header(h) => Some(*h),
                _ => None,
            })
            .collect();
        assert_eq!(headers, vec!["RECIENTES", "LOCALES"]);
        assert_eq!(names(&screen), vec!["gamma-web", "alfa", "beta"]);
        assert_eq!(
            screen.selected().map(|p| p.name.as_str()),
            Some("gamma-web")
        );
        screen.key(KeyCode::Down.into());
        assert_eq!(screen.selected().map(|p| p.name.as_str()), Some("alfa"));
    }

    #[test]
    fn tab_moves_through_buttons() {
        let tmp = TempDir::new();
        let (mut screen, _rx) = screen(&tmp);
        screen.key(KeyCode::Tab.into());
        assert_eq!(screen.focus, Focus::Button(0));
        screen.key(KeyCode::Right.into());
        assert_eq!(screen.focus, Focus::Button(1));
        screen.key(KeyCode::Enter.into());
        assert!(matches!(screen.mode, Mode::Prompt(PromptKind::Clone, _)));
        screen.key(KeyCode::Esc.into());
        for _ in 0..3 {
            screen.key(KeyCode::Tab.into());
        }
        assert_eq!(screen.focus, Focus::List);
        screen.key(KeyCode::BackTab.into());
        assert_eq!(screen.focus, Focus::Button(3));
    }

    #[test]
    fn files_are_counted_with_a_cap() {
        let tmp = TempDir::new();
        let root = tmp.dir("root");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("a"), "").unwrap();
        std::fs::write(root.join("src").join("b"), "").unwrap();
        std::fs::write(root.join(".git").join("HEAD"), "").unwrap();
        assert_eq!(count_files(&root, 10), 2);
        assert_eq!(count_files(&root, 1), 2);
        assert_eq!(count_label(999), "999");
        assert_eq!(count_label(FILE_CAP + 1), "1000+");
    }

    #[test]
    fn buttons_shorten_then_wrap() {
        let full = [
            "Abrir carpeta",
            "Clonar repositorio",
            "Mis repositorios de GitHub",
            "Cerrar sesión",
        ];
        let short = ["Abrir", "Clonar", "Mis repos", "Cerrar sesión"];
        let (cells, compact) = button_cells(120, &full, &short);
        assert!(!compact);
        assert!(cells.iter().all(|c| c.1 == 0));
        let last = cells[3];
        assert_eq!(last.0 + last.2, 120);
        let (cells, compact) = button_cells(70, &full, &short);
        assert!(compact && cells.iter().all(|c| c.1 == 0));
        let (cells, compact) = button_cells(40, &full, &short);
        assert!(compact);
        assert_eq!(cells.iter().map(|c| c.1).max(), Some(1));
    }

    #[test]
    fn render_wide_and_narrow() {
        let tmp = TempDir::new();
        let (mut screen, _rx) = screen(&tmp);
        let theme = Theme::by_name("original");
        let mut wide = Buffer::empty(Rect::new(0, 0, 130, 30));
        screen.render(Rect::new(1, 1, 128, 28), &mut wide, &theme);
        let text = dump(&wide);
        assert!(
            !text
                .lines()
                .any(|l| l.trim_start().starts_with("Proyectos"))
        );
        for needle in [
            "buscar proyectos",
            "LOCALES",
            "⎇ main",
            "Último commit",
            "Abrir carpeta",
            "Mis repositorios de GitHub",
            "Tab acciones",
        ] {
            assert!(text.contains(needle), "falta {needle}:\n{text}");
        }
        assert_eq!(screen.hits.buttons.len(), 4);
        let (button, action) = screen.hits.buttons[1];
        assert_eq!(action, Action::Clone);
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: button.x + 1,
            row: button.y + 1,
            modifiers: KeyModifiers::NONE,
        };
        screen.mouse(click);
        assert!(matches!(screen.mode, Mode::Prompt(PromptKind::Clone, _)));
        screen.key(KeyCode::Esc.into());
        let mut narrow = Buffer::empty(Rect::new(0, 0, 60, 20));
        screen.render(Rect::new(1, 1, 58, 18), &mut narrow, &theme);
        let text = dump(&narrow);
        assert!(!text.contains("Último commit"));
        assert!(text.contains("Abrir"));
    }
}
