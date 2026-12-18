use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const MAX_NAME: usize = 18;
const MIN_NAME: usize = 4;
const MIN_BODY: usize = 3;
const MARKER: usize = 3;
const CLOSE: &str = " × ";
const PREV: &str = " ‹ ";
const NEXT: &str = " › ";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TabHit {
    Tab(usize),
    Close(usize),
    Prev,
    Next,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub hit: TabHit,
    pub x: u16,
    pub text: String,
}

impl Piece {
    pub fn width(&self) -> u16 {
        self.text.width() as u16
    }
}

pub struct TabLabel {
    pub name: String,
    pub modified: bool,
}

#[derive(Default)]
pub struct TabStrip {
    start: usize,
}

impl TabStrip {
    pub fn shorten(name: &str, budget: usize) -> String {
        if name.width() <= budget {
            return name.to_string();
        }
        let mut out = String::new();
        let mut used = 0;
        for c in name.chars() {
            let w = c.width().unwrap_or(0);
            if used + w + 1 > budget {
                break;
            }
            used += w;
            out.push(c);
        }
        out.push('…');
        out
    }

    fn body(label: &TabLabel, budget: usize) -> String {
        let dot = if label.modified { " ●" } else { "" };
        let text = format!(" {}{dot}", Self::shorten(&label.name, budget));
        let pad = MIN_BODY.saturating_sub(text.width());
        format!("{text}{}", " ".repeat(pad))
    }

    fn width_of(label: &TabLabel, budget: usize) -> usize {
        Self::body(label, budget).width() + CLOSE.width()
    }

    fn budget(labels: &[TabLabel], width: usize) -> usize {
        (MIN_NAME..=MAX_NAME)
            .rev()
            .find(|&b| labels.iter().map(|l| Self::width_of(l, b)).sum::<usize>() <= width)
            .unwrap_or(MIN_NAME)
    }

    fn window(widths: &[usize], start: usize, width: usize) -> usize {
        let left = if start > 0 { MARKER } else { 0 };
        let fit = |avail: usize| {
            let mut used = 0;
            let mut end = start;
            while end < widths.len() && used + widths[end] <= avail {
                used += widths[end];
                end += 1;
            }
            end
        };
        let end = fit(width.saturating_sub(left));
        if end == widths.len() {
            end
        } else {
            fit(width.saturating_sub(left + MARKER))
        }
    }

    pub fn plan(&mut self, labels: &[TabLabel], active: usize, width: u16) -> Vec<Piece> {
        if labels.is_empty() || width == 0 {
            self.start = 0;
            return Vec::new();
        }
        let width = usize::from(width);
        let count = labels.len();
        let active = active.min(count - 1);
        let budget = Self::budget(labels, width);
        let widths: Vec<usize> = labels.iter().map(|l| Self::width_of(l, budget)).collect();
        let mut start = self.start.min(active);
        while start < active && Self::window(&widths, start, width) <= active {
            start += 1;
        }
        while start > 0 && Self::window(&widths, start - 1, width) == count {
            start -= 1;
        }
        self.start = start;
        let end = Self::window(&widths, start, width).max(start + 1);
        let mut pieces = Vec::new();
        let mut x = 0;
        if start > 0 {
            pieces.push(Piece {
                hit: TabHit::Prev,
                x: 0,
                text: PREV.to_string(),
            });
            x = MARKER;
        }
        for (i, label) in labels.iter().enumerate().take(end).skip(start) {
            let body = Self::body(label, budget);
            let body_width = body.width();
            pieces.push(Piece {
                hit: TabHit::Tab(i),
                x: x as u16,
                text: body,
            });
            x += body_width;
            pieces.push(Piece {
                hit: TabHit::Close(i),
                x: x as u16,
                text: CLOSE.to_string(),
            });
            x += CLOSE.width();
        }
        if end < count {
            pieces.push(Piece {
                hit: TabHit::Next,
                x: width.saturating_sub(MARKER) as u16,
                text: NEXT.to_string(),
            });
        }
        pieces
    }

    pub fn reorder<T>(items: &mut Vec<T>, active: usize, from: usize, to: usize) -> usize {
        if from >= items.len() || to >= items.len() || from == to {
            return active;
        }
        let item = items.remove(from);
        items.insert(to, item);
        if active == from {
            to
        } else if from < active && active <= to {
            active - 1
        } else if to <= active && active < from {
            active + 1
        } else {
            active
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(names: &[&str]) -> Vec<TabLabel> {
        names
            .iter()
            .map(|n| TabLabel {
                name: n.to_string(),
                modified: false,
            })
            .collect()
    }

    fn tabs(pieces: &[Piece]) -> Vec<usize> {
        pieces
            .iter()
            .filter_map(|p| match p.hit {
                TabHit::Tab(i) => Some(i),
                _ => None,
            })
            .collect()
    }

    fn has(pieces: &[Piece], hit: TabHit) -> bool {
        pieces.iter().any(|p| p.hit == hit)
    }

    #[test]
    fn long_names_get_an_ellipsis() {
        assert_eq!(TabStrip::shorten("main.rs", 18), "main.rs");
        assert_eq!(TabStrip::shorten("configuration.json", 8), "configu…");
        assert_eq!(TabStrip::shorten("configuration.json", 8).width(), 8);
    }

    #[test]
    fn wide_strip_shows_every_tab_without_markers() {
        let mut strip = TabStrip::default();
        let pieces = strip.plan(&labels(&["a.rs", "b.rs", "c.rs"]), 0, 60);
        assert_eq!(tabs(&pieces), [0, 1, 2]);
        assert!(!has(&pieces, TabHit::Prev) && !has(&pieces, TabHit::Next));
        assert!(has(&pieces, TabHit::Close(2)));
    }

    #[test]
    fn labels_shrink_before_tabs_scroll() {
        let names = ["un_nombre_largo.rs", "otro_nombre_largo.rs"];
        let mut strip = TabStrip::default();
        let pieces = strip.plan(&labels(&names), 0, 30);
        assert_eq!(tabs(&pieces), [0, 1]);
        assert!(pieces.iter().any(|p| p.text.contains('…')));
        assert!(pieces.iter().map(|p| p.x + p.width()).max().unwrap() <= 30);
    }

    #[test]
    fn active_tab_stays_visible_on_a_narrow_strip() {
        let names = [
            "uno.rs",
            "dos.rs",
            "tres.rs",
            "cuatro.rs",
            "cinco.rs",
            "seis.rs",
        ];
        let mut strip = TabStrip::default();
        let pieces = strip.plan(&labels(&names), 5, 30);
        assert!(tabs(&pieces).contains(&5));
        assert!(has(&pieces, TabHit::Prev));
        assert!(!has(&pieces, TabHit::Next));
        let pieces = strip.plan(&labels(&names), 0, 30);
        assert_eq!(tabs(&pieces)[0], 0);
        assert!(has(&pieces, TabHit::Next) && !has(&pieces, TabHit::Prev));
        assert!(pieces.iter().all(|p| p.x + p.width() <= 30));
    }

    #[test]
    fn hit_areas_are_at_least_three_cells() {
        let mut strip = TabStrip::default();
        let pieces = strip.plan(&labels(&["a", "b"]), 0, 40);
        let names = [
            "uno.rs",
            "dos.rs",
            "tres.rs",
            "cuatro.rs",
            "cinco.rs",
            "seis.rs",
        ];
        let narrow = strip.plan(&labels(&names), 3, 30);
        assert!(has(&narrow, TabHit::Prev) && has(&narrow, TabHit::Next));
        for piece in pieces.iter().chain(&narrow) {
            assert!(piece.width() >= 3, "{piece:?}");
        }
    }

    #[test]
    fn closing_tabs_pulls_the_window_back() {
        let names = [
            "uno.rs",
            "dos.rs",
            "tres.rs",
            "cuatro.rs",
            "cinco.rs",
            "seis.rs",
        ];
        let mut strip = TabStrip::default();
        strip.plan(&labels(&names), 5, 30);
        let pieces = strip.plan(&labels(&names[..2]), 1, 30);
        assert_eq!(tabs(&pieces), [0, 1]);
    }

    #[test]
    fn reorder_moves_the_tab_and_the_active_index() {
        let mut items = vec!['a', 'b', 'c', 'd'];
        assert_eq!(TabStrip::reorder(&mut items, 0, 0, 2), 2);
        assert_eq!(items, ['b', 'c', 'a', 'd']);
        assert_eq!(TabStrip::reorder(&mut items, 3, 0, 2), 3);
        assert_eq!(items, ['c', 'a', 'b', 'd']);
        assert_eq!(TabStrip::reorder(&mut items, 1, 3, 0), 2);
        assert_eq!(items, ['d', 'c', 'a', 'b']);
        assert_eq!(TabStrip::reorder(&mut items, 2, 0, 3), 1);
        assert_eq!(items, ['c', 'a', 'b', 'd']);
        assert_eq!(TabStrip::reorder(&mut items, 1, 1, 9), 1);
        assert_eq!(items, ['c', 'a', 'b', 'd']);
    }
}
