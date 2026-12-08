use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::sync::mpsc::Sender;
use std::sync::OnceLock;

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use syntect::highlighting::{
    FontStyle, HighlightState, Highlighter, RangedHighlightIterator, Theme as SynTheme, ThemeSet,
};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::image_view::ImageView;
use crate::theme::Theme;
use crate::Msg;

const MAX_BYTES: u64 = 5 * 1024 * 1024;
const MAX_HIGHLIGHT_LINE: usize = 2000;
const MAX_UNDO: usize = 2000;
const INDENT: &str = "    ";
const TAB_WIDTH: usize = 4;

type Pos = (usize, usize);

struct Assets {
    syntaxes: SyntaxSet,
    themes: ThemeSet,
    fallback: SynTheme,
}

impl Assets {
    fn theme(&self, name: &str) -> &SynTheme {
        self.themes.themes.get(name).unwrap_or(&self.fallback)
    }
}

fn assets() -> &'static Assets {
    static CELL: OnceLock<Assets> = OnceLock::new();
    CELL.get_or_init(|| {
        Assets {
            syntaxes: SyntaxSet::load_defaults_newlines(),
            themes: ThemeSet::load_defaults(),
            fallback: SynTheme::default(),
        }
    })
}

fn char_width(ch: char) -> usize {
    if ch == '\t' { TAB_WIDTH } else { ch.width().unwrap_or(0) }
}

fn convert(style: syntect::highlighting::Style) -> Style {
    let c = style.foreground;
    let mut out = Style::default().fg(Color::Rgb(c.r, c.g, c.b));
    if style.font_style.contains(FontStyle::BOLD) {
        out = out.add_modifier(Modifier::BOLD);
    }
    if style.font_style.contains(FontStyle::ITALIC) {
        out = out.add_modifier(Modifier::ITALIC);
    }
    if style.font_style.contains(FontStyle::UNDERLINE) {
        out = out.add_modifier(Modifier::UNDERLINED);
    }
    out
}

struct SyntaxCache {
    syntax: &'static SyntaxReference,
    theme: &'static str,
    states: Vec<(ParseState, HighlightState)>,
    spans: Vec<Vec<(Style, usize)>>,
}

impl SyntaxCache {
    fn new(path: &Path, first_line: &str, theme: &'static str) -> Self {
        let syntaxes = &assets().syntaxes;
        let by_ext = path
            .extension()
            .and_then(|e| e.to_str())
            .and_then(|e| syntaxes.find_syntax_by_extension(e));
        let by_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| syntaxes.find_syntax_by_extension(n));
        let syntax = by_ext
            .or(by_name)
            .or_else(|| syntaxes.find_syntax_by_first_line(first_line))
            .unwrap_or_else(|| syntaxes.find_syntax_plain_text());
        Self { syntax, theme, states: Vec::new(), spans: Vec::new() }
    }

    fn retheme(&mut self, theme: &'static str) {
        self.theme = theme;
        self.states.clear();
        self.spans.clear();
    }

    fn invalidate(&mut self, from: usize) {
        if from < self.spans.len() {
            self.spans.truncate(from);
            self.states.truncate(from + 1);
        }
    }

    fn ensure(&mut self, lines: &[String], upto: usize) {
        let a = assets();
        let hl = Highlighter::new(a.theme(self.theme));
        if self.states.is_empty() {
            let fresh = (ParseState::new(self.syntax), HighlightState::new(&hl, ScopeStack::new()));
            self.states.push(fresh);
        }
        let end = (upto + 1).min(lines.len());
        while self.spans.len() < end {
            let i = self.spans.len();
            let line = &lines[i];
            let (mut parse, mut state) = self.states[i].clone();
            let spans = if line.len() > MAX_HIGHLIGHT_LINE {
                vec![(Style::default(), line.len())]
            } else {
                Self::line_spans(&mut parse, &mut state, &hl, line, &a.syntaxes)
            };
            self.spans.push(spans);
            self.states.push((parse, state));
        }
    }

    fn line_spans(
        parse: &mut ParseState,
        state: &mut HighlightState,
        hl: &Highlighter,
        line: &str,
        syntaxes: &SyntaxSet,
    ) -> Vec<(Style, usize)> {
        let text = format!("{line}\n");
        let Ok(ops) = parse.parse_line(&text, syntaxes) else {
            return vec![(Style::default(), line.len())];
        };
        RangedHighlightIterator::new(state, &ops, &text, hl)
            .map(|(style, _, range)| (convert(style), range.end.min(line.len())))
            .collect()
    }

    fn line(&self, i: usize) -> &[(Style, usize)] {
        self.spans.get(i).map(Vec::as_slice).unwrap_or(&[])
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Typing,
    Other,
}

struct Edit {
    start: usize,
    removed: Vec<String>,
    inserted: Vec<String>,
    before: Pos,
    after: Pos,
}

pub struct Editor {
    path: PathBuf,
    name: String,
    lines: Vec<String>,
    cursor: Pos,
    anchor: Option<Pos>,
    want: usize,
    top: usize,
    left: usize,
    follow: bool,
    area: Rect,
    gutter: usize,
    screen_cursor: Option<(u16, u16)>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    typing: bool,
    clean: Option<usize>,
    cache: SyntaxCache,
    crlf: bool,
    final_newline: bool,
    stamp: Option<(SystemTime, u64)>,
}

impl Editor {
    pub fn open(path: &Path, theme: &'static str) -> Result<Self, String> {
        let meta = fs::metadata(path).map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err("no es un archivo".into());
        }
        if meta.len() > MAX_BYTES {
            return Err("supera 5 MiB".into());
        }
        let bytes = fs::read(path).map_err(|e| e.to_string())?;
        if bytes.iter().take(8192).any(|&b| b == 0) {
            return Err("es un archivo binario".into());
        }
        let text = String::from_utf8(bytes).map_err(|_| "no es UTF-8".to_string())?;
        let crlf = text.contains("\r\n");
        let mut lines: Vec<String> = text
            .split('\n')
            .map(|l| l.strip_suffix('\r').filter(|_| crlf).unwrap_or(l).to_string())
            .collect();
        let final_newline = text.ends_with('\n') || text.is_empty();
        if lines.len() > 1 && lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let cache = SyntaxCache::new(path, lines.first().map(String::as_str).unwrap_or(""), theme);
        Ok(Self {
            path: path.to_path_buf(),
            name,
            lines,
            cursor: (0, 0),
            anchor: None,
            want: 0,
            top: 0,
            left: 0,
            follow: true,
            area: Rect::default(),
            gutter: 5,
            screen_cursor: None,
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
            clean: Some(0),
            cache,
            crlf,
            final_newline,
            stamp: Self::stamp_of(path),
        })
    }

    pub fn retheme(&mut self, theme: &'static str) {
        self.cache.retheme(theme);
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn modified(&self) -> bool {
        self.clean != Some(self.undo.len())
    }

    pub fn cursor_screen(&self) -> Option<(u16, u16)> {
        self.screen_cursor
    }

    fn stamp_of(path: &Path) -> Option<(SystemTime, u64)> {
        let meta = fs::metadata(path).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    }

    pub fn save(&mut self) -> Result<(), String> {
        let disk = Self::stamp_of(&self.path);
        if disk.is_some() && disk != self.stamp {
            self.stamp = disk;
            return Err("el archivo cambió en disco; guarda otra vez para sobrescribirlo".into());
        }
        let eol = if self.crlf { "\r\n" } else { "\n" };
        let mut text = self.lines.join(eol);
        let typed_nothing = self.lines.len() == 1 && self.lines[0].is_empty() && self.stamp.is_some_and(|s| s.1 == 0);
        if self.final_newline && !typed_nothing {
            text.push_str(eol);
        }
        let dir = self.path.parent().unwrap_or_else(|| Path::new("."));
        let tmp = dir.join(format!(".{}.tcode-tmp", self.name));
        fs::write(&tmp, text).map_err(|e| e.to_string())?;
        if let Ok(meta) = fs::metadata(&self.path) {
            let _ = fs::set_permissions(&tmp, meta.permissions());
        }
        if let Err(e) = fs::rename(&tmp, &self.path) {
            let _ = fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        self.stamp = Self::stamp_of(&self.path);
        self.clean = Some(self.undo.len());
        self.typing = false;
        Ok(())
    }

    fn line_chars(&self, line: usize) -> usize {
        self.lines[line].chars().count()
    }

    fn byte(&self, line: usize, col: usize) -> usize {
        let text = &self.lines[line];
        text.char_indices().nth(col).map(|(b, _)| b).unwrap_or(text.len())
    }

    fn vcol(&self, line: usize, col: usize) -> usize {
        self.lines[line].chars().take(col).map(char_width).sum()
    }

    fn end_pos(&self) -> Pos {
        let last = self.lines.len() - 1;
        (last, self.line_chars(last))
    }

    fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        match a.cmp(&self.cursor) {
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Less => Some((a, self.cursor)),
            std::cmp::Ordering::Greater => Some((self.cursor, a)),
        }
    }

    fn text_in(&self, from: Pos, to: Pos) -> String {
        if from.0 == to.0 {
            return self.lines[from.0][self.byte(from.0, from.1)..self.byte(to.0, to.1)].to_string();
        }
        let mut out = self.lines[from.0][self.byte(from.0, from.1)..].to_string();
        for line in &self.lines[from.0 + 1..to.0] {
            out.push('\n');
            out.push_str(line);
        }
        out.push('\n');
        out.push_str(&self.lines[to.0][..self.byte(to.0, to.1)]);
        out
    }

    pub fn selected_text(&self) -> Option<String> {
        self.selection().map(|(a, b)| self.text_in(a, b))
    }

    pub fn cut_selection(&mut self) -> Option<String> {
        let (a, b) = self.selection()?;
        let text = self.text_in(a, b);
        self.replace_range(a, b, "", Kind::Other);
        Some(text)
    }

    pub fn insert_text(&mut self, s: &str) {
        let text = s.replace("\r\n", "\n").replace('\r', "\n");
        let (a, b) = self.selection().unwrap_or((self.cursor, self.cursor));
        self.replace_range(a, b, &text, Kind::Other);
    }

    fn replace_range(&mut self, from: Pos, to: Pos, text: &str, kind: Kind) {
        let head = self.lines[from.0][..self.byte(from.0, from.1)].to_string();
        let tail = self.lines[to.0][self.byte(to.0, to.1)..].to_string();
        let parts: Vec<&str> = text.split('\n').collect();
        let last = parts.len() - 1;
        let new: Vec<String> = parts
            .iter()
            .enumerate()
            .map(|(i, part)| {
                let mut s = String::new();
                if i == 0 {
                    s.push_str(&head);
                }
                s.push_str(part);
                if i == last {
                    s.push_str(&tail);
                }
                s
            })
            .collect();
        let end_col = parts[last].chars().count() + if last == 0 { from.1 } else { 0 };
        self.apply(from.0, to.0 - from.0 + 1, new, kind, (from.0 + last, end_col));
    }

    fn splice(&mut self, start: usize, count: usize, new: Vec<String>) -> Vec<String> {
        let end = (start + count).min(self.lines.len());
        let removed: Vec<String> = self.lines.splice(start..end, new).collect();
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.cache.invalidate(start);
        removed
    }

    fn apply(&mut self, start: usize, count: usize, new: Vec<String>, kind: Kind, after: Pos) {
        let removed = self.splice(start, count, new.clone());
        if !self.redo.is_empty() {
            self.redo.clear();
            if self.clean.is_some_and(|d| d > self.undo.len()) {
                self.clean = None;
            }
        }
        let cursor = self.cursor;
        let merge = kind == Kind::Typing
            && self.typing
            && removed.len() == 1
            && new.len() == 1
            && self
                .undo
                .last()
                .is_some_and(|e| e.start == start && e.inserted.len() == 1 && e.after == cursor);
        if merge {
            if let Some(last) = self.undo.last_mut() {
                last.inserted = new;
                last.after = after;
            }
        } else {
            self.undo.push(Edit { start, removed, inserted: new, before: cursor, after });
            if self.undo.len() > MAX_UNDO {
                self.undo.remove(0);
                self.clean = self.clean.and_then(|d| d.checked_sub(1));
            }
        }
        self.typing = kind == Kind::Typing;
        self.set_cursor(after);
    }

    fn set_cursor(&mut self, pos: Pos) {
        self.cursor = pos;
        self.anchor = None;
        self.want = pos.1;
        self.follow = true;
    }

    fn restore(&mut self, start: usize, count: usize, new: Vec<String>, cursor: Pos) {
        self.splice(start, count, new);
        self.typing = false;
        let last = self.lines.len() - 1;
        let line = cursor.0.min(last);
        self.set_cursor((line, cursor.1.min(self.line_chars(line))));
    }

    pub fn undo(&mut self) {
        let Some(edit) = self.undo.pop() else { return };
        self.restore(edit.start, edit.inserted.len(), edit.removed.clone(), edit.before);
        self.redo.push(edit);
    }

    pub fn redo(&mut self) {
        let Some(edit) = self.redo.pop() else { return };
        self.restore(edit.start, edit.removed.len(), edit.inserted.clone(), edit.after);
        self.undo.push(edit);
    }

    fn folded(text: &str) -> Vec<char> {
        text.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect()
    }

    fn matches_in(hay: &[char], needle: &[char], from: usize) -> Option<usize> {
        (from..=hay.len().saturating_sub(needle.len()))
            .find(|&i| hay.len() >= needle.len() && hay[i..i + needle.len()] == *needle)
    }

    pub fn find_next(&mut self, query: &str) -> Option<(usize, usize)> {
        let needle = Self::folded(query);
        if needle.is_empty() {
            return None;
        }
        let total = self.lines.len();
        let (start, col) = self.cursor;
        for step in 0..=total {
            let line = (start + step) % total;
            let hay = Self::folded(&self.lines[line]);
            let from = if step == 0 { col } else { 0 };
            if let Some(at) = Self::matches_in(&hay, &needle, from) {
                self.anchor = Some((line, at));
                self.cursor = (line, at + needle.len());
                self.want = self.cursor.1;
                self.typing = false;
                self.follow = true;
                let count = self
                    .lines
                    .iter()
                    .map(|l| {
                        let hay = Self::folded(l);
                        let mut n = 0;
                        let mut i = 0;
                        while let Some(at) = Self::matches_in(&hay, &needle, i) {
                            n += 1;
                            i = at + needle.len();
                        }
                        n
                    })
                    .sum();
                return Some((line + 1, count));
            }
        }
        None
    }

    fn move_to(&mut self, pos: Pos, extend: bool, keep_want: bool) {
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = pos;
        if !keep_want {
            self.want = pos.1;
        }
        self.typing = false;
        self.follow = true;
    }

    fn step_left(&self) -> Pos {
        let (l, c) = self.cursor;
        if c > 0 {
            (l, c - 1)
        } else if l > 0 {
            (l - 1, self.line_chars(l - 1))
        } else {
            (0, 0)
        }
    }

    fn step_right(&self) -> Pos {
        let (l, c) = self.cursor;
        if c < self.line_chars(l) {
            (l, c + 1)
        } else if l + 1 < self.lines.len() {
            (l + 1, 0)
        } else {
            (l, c)
        }
    }

    fn move_left(&mut self, extend: bool) {
        match self.selection() {
            Some((start, _)) if !extend => self.move_to(start, false, false),
            _ => self.move_to(self.step_left(), extend, false),
        }
    }

    fn move_right(&mut self, extend: bool) {
        match self.selection() {
            Some((_, end)) if !extend => self.move_to(end, false, false),
            _ => self.move_to(self.step_right(), extend, false),
        }
    }

    fn move_vertical(&mut self, delta: isize, extend: bool) {
        let (l, _) = self.cursor;
        let target = l as isize + delta;
        if target < 0 {
            return self.move_to((0, 0), extend, false);
        }
        if target as usize >= self.lines.len() {
            return self.move_to(self.end_pos(), extend, false);
        }
        let t = target as usize;
        let col = self.want.min(self.line_chars(t));
        self.move_to((t, col), extend, true);
    }

    fn move_home(&mut self, extend: bool) {
        let (l, c) = self.cursor;
        let indent = self.lines[l].chars().take_while(|ch| ch.is_whitespace()).count();
        let col = if c == indent || indent == self.line_chars(l) { 0 } else { indent };
        self.move_to((l, col), extend, false);
    }

    fn move_end(&mut self, extend: bool) {
        let l = self.cursor.0;
        self.move_to((l, self.line_chars(l)), extend, false);
    }

    fn word_class(ch: char) -> u8 {
        if ch.is_whitespace() {
            0
        } else if ch.is_alphanumeric() || ch == '_' {
            1
        } else {
            2
        }
    }

    fn word_left(&self) -> Pos {
        let (l, c) = self.cursor;
        if c == 0 {
            return self.step_left();
        }
        let chars: Vec<char> = self.lines[l].chars().collect();
        let mut i = c;
        while i > 0 && Self::word_class(chars[i - 1]) == 0 {
            i -= 1;
        }
        if i > 0 {
            let class = Self::word_class(chars[i - 1]);
            while i > 0 && Self::word_class(chars[i - 1]) == class {
                i -= 1;
            }
        }
        (l, i)
    }

    fn word_right(&self) -> Pos {
        let (l, c) = self.cursor;
        let chars: Vec<char> = self.lines[l].chars().collect();
        if c >= chars.len() {
            return self.step_right();
        }
        let mut i = c;
        let class = Self::word_class(chars[i]);
        if class != 0 {
            while i < chars.len() && Self::word_class(chars[i]) == class {
                i += 1;
            }
        }
        while i < chars.len() && Self::word_class(chars[i]) == 0 {
            i += 1;
        }
        (l, i)
    }

    fn page(&self) -> isize {
        (self.area.height as isize - 1).max(1)
    }

    fn select_all(&mut self) {
        self.anchor = Some((0, 0));
        self.cursor = self.end_pos();
        self.follow = true;
        self.typing = false;
    }

    fn type_text(&mut self, text: &str) {
        let kind = if self.selection().is_some() { Kind::Other } else { Kind::Typing };
        let (a, b) = self.selection().unwrap_or((self.cursor, self.cursor));
        self.replace_range(a, b, text, kind);
    }

    fn newline(&mut self) {
        let (l, c) = self.cursor;
        let indent: String = self.lines[l]
            .chars()
            .take(c)
            .take_while(|ch| *ch == ' ' || *ch == '\t')
            .collect();
        let (a, b) = self.selection().unwrap_or((self.cursor, self.cursor));
        self.replace_range(a, b, &format!("\n{indent}"), Kind::Other);
    }

    fn backspace(&mut self) {
        if let Some((a, b)) = self.selection() {
            return self.replace_range(a, b, "", Kind::Other);
        }
        let from = self.step_left();
        if from != self.cursor {
            let kind = if from.0 == self.cursor.0 { Kind::Typing } else { Kind::Other };
            self.replace_range(from, self.cursor, "", kind);
        }
    }

    fn delete(&mut self) {
        if let Some((a, b)) = self.selection() {
            return self.replace_range(a, b, "", Kind::Other);
        }
        let to = self.step_right();
        if to != self.cursor {
            let kind = if to.0 == self.cursor.0 { Kind::Typing } else { Kind::Other };
            self.replace_range(self.cursor, to, "", kind);
        }
    }

    fn delete_word(&mut self, backwards: bool) {
        if let Some((a, b)) = self.selection() {
            return self.replace_range(a, b, "", Kind::Other);
        }
        let other = if backwards { self.word_left() } else { self.word_right() };
        let (a, b) = if backwards { (other, self.cursor) } else { (self.cursor, other) };
        if a != b {
            self.replace_range(a, b, "", Kind::Other);
        }
    }

    fn duplicate_line(&mut self) {
        let (l, c) = self.cursor;
        let copy = self.lines[l].clone();
        self.apply(l + 1, 0, vec![copy], Kind::Other, (l + 1, c));
    }

    fn line_span(&self) -> (usize, usize) {
        match self.selection() {
            Some((a, b)) => (a.0, if b.1 == 0 && b.0 > a.0 { b.0 - 1 } else { b.0 }),
            None => (self.cursor.0, self.cursor.0),
        }
    }

    fn rewrite_lines(&mut self, new: Vec<String>, shifts: Vec<isize>) {
        let (first, last) = self.line_span();
        let sel = self.selection();
        let cursor_at_end = self.anchor.is_none_or(|a| self.cursor >= a);
        let adjust = |p: Pos| -> Pos {
            let i = p.0 - first;
            let col = (p.1 as isize + shifts.get(i).copied().unwrap_or(0)).max(0) as usize;
            (p.0, col)
        };
        let cursor = adjust(self.cursor);
        let anchor = self.anchor.map(adjust);
        self.apply(first, last - first + 1, new, Kind::Other, cursor);
        if let Some((a, b)) = sel {
            let (new_a, new_b) = (adjust(a), adjust(b));
            let (anchor_pos, cursor_pos) = if cursor_at_end { (new_a, new_b) } else { (new_b, new_a) };
            self.anchor = Some(anchor_pos);
            self.cursor = cursor_pos;
            self.want = cursor_pos.1;
        } else {
            self.anchor = anchor;
        }
    }

    fn indent(&mut self) {
        let (first, last) = self.line_span();
        let multi = self.selection().is_some_and(|(a, b)| a.0 != b.0);
        if !multi {
            return self.type_text(INDENT);
        }
        let mut shifts = Vec::new();
        let new = self.lines[first..=last]
            .iter()
            .map(|l| {
                if l.is_empty() {
                    shifts.push(0);
                    l.clone()
                } else {
                    shifts.push(INDENT.len() as isize);
                    format!("{INDENT}{l}")
                }
            })
            .collect();
        self.rewrite_lines(new, shifts);
    }

    fn dedent(&mut self) {
        let (first, last) = self.line_span();
        let mut shifts = Vec::new();
        let new = self.lines[first..=last]
            .iter()
            .map(|l| {
                let spaces = l.chars().take(TAB_WIDTH).take_while(|c| *c == ' ').count();
                let cut = if spaces == 0 && l.starts_with('\t') { 1 } else { spaces };
                shifts.push(-(cut as isize));
                l[cut..].to_string()
            })
            .collect();
        self.rewrite_lines(new, shifts);
    }

    pub fn key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL) && !k.modifiers.contains(KeyModifiers::ALT);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        match k.code {
            KeyCode::Char(c) if ctrl => self.ctrl_char(c, shift),
            KeyCode::Char(c) => self.type_text(c.encode_utf8(&mut [0; 4])),
            KeyCode::Enter => self.newline(),
            KeyCode::Backspace if ctrl => self.delete_word(true),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete if ctrl => self.delete_word(false),
            KeyCode::Delete => self.delete(),
            KeyCode::Tab => self.indent(),
            KeyCode::BackTab => self.dedent(),
            KeyCode::Left if ctrl => self.move_to(self.word_left(), shift, false),
            KeyCode::Right if ctrl => self.move_to(self.word_right(), shift, false),
            KeyCode::Left => self.move_left(shift),
            KeyCode::Right => self.move_right(shift),
            KeyCode::Up => self.move_vertical(-1, shift),
            KeyCode::Down => self.move_vertical(1, shift),
            KeyCode::Home if ctrl => self.move_to((0, 0), shift, false),
            KeyCode::End if ctrl => self.move_to(self.end_pos(), shift, false),
            KeyCode::Home => self.move_home(shift),
            KeyCode::End => self.move_end(shift),
            KeyCode::PageUp => self.move_vertical(-self.page(), shift),
            KeyCode::PageDown => self.move_vertical(self.page(), shift),
            _ => {}
        }
    }

    fn ctrl_char(&mut self, c: char, shift: bool) {
        match c.to_ascii_lowercase() {
            'a' => self.select_all(),
            'z' if shift => self.redo(),
            'z' => self.undo(),
            'y' => self.redo(),
            'd' => self.duplicate_line(),
            _ => {}
        }
    }

    fn pos_at(&self, col: u16, row: u16) -> Pos {
        let last = self.lines.len() as isize - 1;
        let line = (self.top as isize + row as isize - self.area.y as isize).clamp(0, last) as usize;
        let origin = self.area.x as isize + self.gutter as isize;
        let vx = (self.left as isize + col as isize - origin).max(0) as usize;
        let mut acc = 0;
        let mut index = 0;
        for ch in self.lines[line].chars() {
            let w = char_width(ch);
            if acc + w > vx {
                break;
            }
            acc += w;
            index += 1;
        }
        (line, index)
    }

    pub fn mouse_down(&mut self, col: u16, row: u16) {
        let pos = self.pos_at(col, row);
        self.cursor = pos;
        self.anchor = Some(pos);
        self.want = pos.1;
        self.typing = false;
        self.follow = true;
    }

    pub fn mouse_drag(&mut self, col: u16, row: u16) {
        self.cursor = self.pos_at(col, row);
        self.want = self.cursor.1;
        self.follow = true;
    }

    pub fn scroll(&mut self, delta: isize) {
        let last = self.lines.len() as isize - 1;
        self.top = (self.top as isize + delta).clamp(0, last) as usize;
        self.follow = false;
    }

    fn follow_cursor(&mut self, text_w: usize) {
        let height = self.area.height as usize;
        if height > 0 {
            if self.cursor.0 < self.top {
                self.top = self.cursor.0;
            } else if self.cursor.0 >= self.top + height {
                self.top = self.cursor.0 + 1 - height;
            }
        }
        let v = self.vcol(self.cursor.0, self.cursor.1);
        if text_w > 0 {
            if v < self.left {
                self.left = v;
            } else if v >= self.left + text_w {
                self.left = v + 1 - text_w;
            }
        }
        self.follow = false;
    }

    pub fn render(&mut self, area: Rect, buf: &mut Buffer, focused: bool, theme: &Theme) {
        self.area = area;
        let digits = self.lines.len().to_string().len().max(3);
        self.gutter = digits + 2;
        let text_w = (area.width as usize).saturating_sub(self.gutter);
        if self.follow {
            self.follow_cursor(text_w);
        }
        self.top = self.top.min(self.lines.len() - 1);
        let height = area.height as usize;
        self.cache.ensure(&self.lines, self.top + height);
        self.screen_cursor = None;
        for row in 0..height {
            let idx = self.top + row;
            if idx >= self.lines.len() {
                break;
            }
            let y = area.y + row as u16;
            self.draw_gutter(buf, area, y, idx, digits, theme);
            self.draw_line(buf, Rect::new(area.x + self.gutter as u16, y, text_w as u16, 1), idx, theme);
        }
        if focused {
            self.locate_cursor(area, text_w);
        }
    }

    fn locate_cursor(&mut self, area: Rect, text_w: usize) {
        let (l, c) = self.cursor;
        let v = self.vcol(l, c);
        if l < self.top || l >= self.top + area.height as usize || v < self.left || v >= self.left + text_w {
            return;
        }
        let x = area.x as usize + self.gutter + v - self.left;
        self.screen_cursor = Some((x as u16, area.y + (l - self.top) as u16));
    }

    fn draw_gutter(&self, buf: &mut Buffer, area: Rect, y: u16, idx: usize, digits: usize, theme: &Theme) {
        let current = idx == self.cursor.0;
        let fg = if current { theme.text } else { theme.guide };
        let text = format!("{:>digits$}  ", idx + 1);
        buf.set_stringn(area.x, y, text, self.gutter.min(area.width as usize), Style::default().fg(fg));
    }

    fn selected_cols(&self, idx: usize) -> Option<(usize, usize)> {
        let (a, b) = self.selection()?;
        if idx < a.0 || idx > b.0 {
            return None;
        }
        let start = if idx == a.0 { a.1 } else { 0 };
        let end = if idx == b.0 { b.1 } else { usize::MAX };
        Some((start, end))
    }

    fn draw_line(&self, buf: &mut Buffer, rect: Rect, idx: usize, theme: &Theme) {
        if rect.width == 0 {
            return;
        }
        let base = if idx == self.cursor.0 {
            Style::default().bg(theme.current_line)
        } else {
            Style::default()
        };
        buf.set_style(rect, base);
        let selected = self.selected_cols(idx);
        let spans = self.cache.line(idx);
        let text_w = rect.width as usize;
        let mut x = 0usize;
        let mut span = 0usize;
        for (col, (byte, ch)) in self.lines[idx].char_indices().enumerate() {
            while span + 1 < spans.len() && byte >= spans[span].1 {
                span += 1;
            }
            let w = char_width(ch);
            if w == 0 {
                continue;
            }
            if x + w <= self.left {
                x += w;
                continue;
            }
            if x >= self.left + text_w {
                break;
            }
            let mut style = base.patch(spans.get(span).map(|s| s.0).unwrap_or_default());
            if selected.is_some_and(|(s, e)| col >= s && col < e) {
                style = style.bg(theme.selection);
            }
            self.put_char(buf, rect, x, w, ch, style);
            x += w;
        }
        if selected.is_some_and(|(_, e)| e == usize::MAX) && x >= self.left && x - self.left < text_w {
            buf[(rect.x + (x - self.left) as u16, rect.y)].set_symbol(" ").set_style(base.bg(theme.selection));
        }
    }

    fn put_char(&self, buf: &mut Buffer, rect: Rect, x: usize, w: usize, ch: char, style: Style) {
        let text_w = rect.width as usize;
        let fits = x >= self.left && x + w <= self.left + text_w;
        if ch == '\t' || !fits {
            for k in x..x + w {
                if k >= self.left && k < self.left + text_w {
                    buf[(rect.x + (k - self.left) as u16, rect.y)].set_symbol(" ").set_style(style);
                }
            }
            return;
        }
        let sx = rect.x + (x - self.left) as u16;
        buf[(sx, rect.y)].set_symbol(ch.encode_utf8(&mut [0; 4])).set_style(style);
        for k in 1..w as u16 {
            buf[(sx + k, rect.y)].set_symbol(" ").set_style(style);
        }
    }
}

// Pestaña del editor: texto editable o imagen de solo lectura.
pub enum Tab {
    Text(Editor),
    Image(ImageView),
}

impl Tab {
    fn open(path: &Path, theme: &'static str) -> Result<Self, String> {
        if ImageView::is_image(path) {
            return ImageView::open(path).map(Tab::Image);
        }
        Editor::open(path, theme).map(Tab::Text)
    }

    fn name(&self) -> &str {
        match self {
            Tab::Text(e) => e.name(),
            Tab::Image(i) => i.name(),
        }
    }

    fn path(&self) -> &Path {
        match self {
            Tab::Text(e) => e.path(),
            Tab::Image(i) => i.path(),
        }
    }

    fn modified(&self) -> bool {
        matches!(self, Tab::Text(e) if e.modified())
    }

    fn text_mut(&mut self) -> Option<&mut Editor> {
        match self {
            Tab::Text(e) => Some(e),
            Tab::Image(_) => None,
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, focused: bool, theme: &Theme) {
        match self {
            Tab::Text(e) => e.render(area, buf, focused, theme),
            Tab::Image(i) => i.render(area, buf),
        }
    }
}

pub struct Editors {
    items: Vec<Tab>,
    active: usize,
    close_armed: bool,
    dragging: bool,
    syntect: &'static str,
    hits: Vec<(usize, u16, u16)>,
}

impl Editors {
    pub fn new(syntect: &'static str) -> Self {
        Self { items: Vec::new(), active: 0, close_armed: false, dragging: false, syntect, hits: Vec::new() }
    }

    pub fn preload(tx: Sender<Msg>) {
        std::thread::spawn(move || {
            assets();
            let _ = tx.send(Msg::Loaded);
        });
    }

    pub fn set_theme(&mut self, syntect: &'static str) {
        self.syntect = syntect;
        for editor in self.items.iter_mut().filter_map(Tab::text_mut) {
            editor.retheme(syntect);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn any_modified(&self) -> bool {
        self.items.iter().any(Tab::modified)
    }

    // Texto de la esquina: línea y columna, o tamaño de la imagen.
    pub fn position(&self) -> Option<String> {
        match self.items.get(self.active)? {
            Tab::Text(e) => Some(format!("Ln {}, Col {}", e.cursor.0 + 1, e.cursor.1 + 1)),
            Tab::Image(i) => Some(i.label()),
        }
    }

    pub fn has_under(&self, path: &Path) -> bool {
        self.items.iter().any(|e| e.path().starts_with(path))
    }

    // Solo las pestañas de texto se editan.
    pub fn active_mut(&mut self) -> Option<&mut Editor> {
        self.items.get_mut(self.active).and_then(Tab::text_mut)
    }

    pub fn disarm(&mut self) {
        self.close_armed = false;
    }

    pub fn open(&mut self, path: &Path) -> Result<(), String> {
        let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if let Some(i) = self.items.iter().position(|e| e.path() == canon) {
            self.activate(i);
            return Ok(());
        }
        let tab = Tab::open(&canon, self.syntect)?;
        self.items.push(tab);
        self.activate(self.items.len() - 1);
        Ok(())
    }

    pub fn activate(&mut self, index: usize) {
        if index < self.items.len() {
            self.active = index;
            self.close_armed = false;
        }
    }

    pub fn close_active(&mut self) -> Option<&'static str> {
        let modified = self.items.get(self.active).is_some_and(Tab::modified);
        if modified && !self.close_armed {
            self.close_armed = true;
            return Some("Cambios sin guardar: Ctrl+W otra vez para cerrar");
        }
        if self.active < self.items.len() {
            self.items.remove(self.active);
        }
        self.active = self.active.min(self.items.len().saturating_sub(1));
        self.close_armed = false;
        None
    }

    pub fn save_active(&mut self) -> Result<String, String> {
        let tab = self.items.get_mut(self.active).ok_or("No hay archivo abierto")?;
        let editor = tab.text_mut().ok_or("las imágenes son de solo lectura")?;
        editor.save()?;
        Ok(editor.name().to_string())
    }

    pub fn tab_at(&self, x: u16) -> Option<usize> {
        self.hits.iter().find(|(_, a, b)| x >= *a && x < *b).map(|(i, _, _)| *i)
    }

    pub fn mouse_down(&mut self, col: u16, row: u16) {
        self.dragging = true;
        if let Some(e) = self.active_mut() {
            e.mouse_down(col, row);
        }
    }

    pub fn mouse_drag(&mut self, col: u16, row: u16) {
        if !self.dragging {
            return;
        }
        if let Some(e) = self.active_mut() {
            e.mouse_drag(col, row);
        }
    }

    pub fn mouse_up(&mut self) {
        self.dragging = false;
    }

    pub fn scroll(&mut self, delta: isize) {
        if let Some(e) = self.active_mut() {
            e.scroll(delta);
        }
    }

    pub fn cursor(&self) -> Option<(u16, u16)> {
        match self.items.get(self.active)? {
            Tab::Text(e) => e.cursor_screen(),
            Tab::Image(_) => None,
        }
    }

    pub fn render(&mut self, area: Rect, buf: &mut Buffer, focused: bool, theme: &Theme) {
        if let Some(tab) = self.items.get_mut(self.active) {
            tab.render(area, buf, focused, theme);
        }
    }

    pub fn render_tabs(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        self.hits.clear();
        let labels: Vec<String> = self
            .items
            .iter()
            .map(|e| format!(" {}{} ", e.name(), if e.modified() { " ●" } else { "" }))
            .collect();
        let widths: Vec<usize> = labels.iter().map(|l| l.width()).collect();
        let mut start = 0;
        while start < self.active && widths[start..=self.active].iter().sum::<usize>() > area.width as usize {
            start += 1;
        }
        let mut x = area.x;
        for i in start..labels.len() {
            if x >= area.right() {
                break;
            }
            let style = if i == self.active {
                Style::default().fg(theme.main).bg(theme.tab_active).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.dim)
            };
            let room = (area.right() - x) as usize;
            buf.set_stringn(x, area.y, &labels[i], room, style);
            let end = x + (widths[i].min(room)) as u16;
            self.hits.push((i, x, end));
            x = end;
        }
    }
}

#[cfg(test)]
mod find_tests {
    use super::*;

    #[test]
    fn find_next_selects_and_wraps() {
        let path = std::env::temp_dir().join(format!("tcode-find-text-{}.txt", std::process::id()));
        std::fs::write(&path, "uno Hola\ndos\nhola tres\n").unwrap();
        let mut editor = Editor::open(&path, "base16-ocean.dark").unwrap();
        assert_eq!(editor.find_next("HOLA"), Some((1, 2)));
        assert_eq!(editor.selected_text().as_deref(), Some("Hola"));
        assert_eq!(editor.find_next("hola"), Some((3, 2)));
        assert_eq!(editor.find_next("hola"), Some((1, 2)));
        assert_eq!(editor.find_next("nada"), None);
        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(test)]
mod save_tests {
    use super::*;

    #[test]
    fn save_keeps_bytes_and_warns_on_external_change() {
        let path = std::env::temp_dir().join(format!("tcode-save-{}.txt", std::process::id()));
        for original in ["", "a", "\n", "a\n", "a\r\nb"] {
            std::fs::write(&path, original).unwrap();
            let mut editor = Editor::open(&path, "base16-ocean.dark").unwrap();
            editor.save().unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        }
        let mut editor = Editor::open(&path, "base16-ocean.dark").unwrap();
        std::fs::write(&path, "cambiado fuera").unwrap();
        assert!(editor.save().is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "cambiado fuera");
        assert!(editor.save().is_ok());
        let _ = std::fs::remove_file(&path);
    }
}
