use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Constraint, Layout, Position, Rect};

const MIN_EXPLORER: u16 = 16;
const MAX_EXPLORER_PERCENT: u16 = 60;
const NARROW_BODY: u16 = 70;
const NARROW_EXPLORER_PERCENT: u16 = 35;
const MIN_RIGHT_WIDTH: u16 = 20;
const MIN_EDITOR_ROWS: u16 = 5;
const MIN_TERM_ROWS: u16 = 4;
const MIN_PANE_COLS: u16 = 20;
const BORDER: u16 = 2;
const DEFAULT_EXPLORER: u16 = 30;
const DEFAULT_SPLIT_BOTTOM: u16 = 350;
const DEFAULT_SPLIT_RIGHT: u16 = 500;
const PERMILLE: u32 = 1000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Bottom,
    Right,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Side::Bottom => "bottom",
            Side::Right => "right",
        }
    }

    pub fn parse(text: &str) -> Side {
        if text == "right" {
            Side::Right
        } else {
            Side::Bottom
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Side::Bottom => "abajo",
            Side::Right => "a la derecha",
        }
    }

    pub fn toggled(self) -> Side {
        match self {
            Side::Bottom => Side::Right,
            Side::Right => Side::Bottom,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Areas {
    pub bar: Rect,
    pub body: Rect,
    pub status: Rect,
    pub explorer: Rect,
    pub explorer_inner: Rect,
    pub editor: Rect,
    pub editor_inner: Rect,
    pub term: Rect,
    pub term_inner: Rect,
}

impl Areas {
    fn with_inner(mut self) -> Self {
        self.explorer_inner = inner(self.explorer);
        self.editor_inner = inner(self.editor);
        self.term_inner = inner(self.term);
        self
    }
}

fn inner(area: Rect) -> Rect {
    if area.is_empty() {
        return Rect::default();
    }
    Rect::new(
        area.x + 1,
        area.y + 1,
        area.width.saturating_sub(BORDER),
        area.height.saturating_sub(BORDER),
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    Explorer(i32),
    Split(i32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PaneEvent {
    Ignored,
    Moved,
    Dropped,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sizes {
    pub explorer: u16,
    pub split_bottom: u16,
    pub split_right: u16,
    pub side: Side,
    pub show_explorer: bool,
    pub show_term: bool,
}

impl Default for Sizes {
    fn default() -> Self {
        Self {
            explorer: DEFAULT_EXPLORER,
            split_bottom: DEFAULT_SPLIT_BOTTOM,
            split_right: DEFAULT_SPLIT_RIGHT,
            side: Side::Bottom,
            show_explorer: true,
            show_term: true,
        }
    }
}

pub struct Panes {
    sizes: Sizes,
    zen: Option<(bool, bool)>,
    drag: Option<Drag>,
    areas: Areas,
    split_live: bool,
    term_focused: bool,
}

impl Panes {
    pub fn new(sizes: Sizes) -> Self {
        Self {
            sizes,
            zen: None,
            drag: None,
            areas: Areas::default(),
            split_live: false,
            term_focused: false,
        }
    }

    pub fn sizes(&self) -> Sizes {
        self.sizes
    }

    pub fn areas(&self) -> Areas {
        self.areas
    }

    pub fn explorer_shown(&self) -> bool {
        self.sizes.show_explorer
    }

    pub fn term_shown(&self) -> bool {
        self.sizes.show_term
    }

    pub fn set_term_focused(&mut self, focused: bool) {
        self.term_focused = focused;
    }

    pub fn zen(&self) -> bool {
        self.zen.is_some()
    }

    pub fn toggle_explorer(&mut self) -> bool {
        self.zen = None;
        self.sizes.show_explorer = !self.sizes.show_explorer;
        self.sizes.show_explorer
    }

    pub fn toggle_term(&mut self) -> bool {
        self.zen = None;
        self.sizes.show_term = !self.sizes.show_term;
        self.sizes.show_term
    }

    pub fn show_explorer(&mut self) {
        self.zen = None;
        self.sizes.show_explorer = true;
    }

    pub fn show_term(&mut self) {
        self.zen = None;
        self.sizes.show_term = true;
    }

    pub fn toggle_zen(&mut self) -> bool {
        let sizes = &mut self.sizes;
        match self.zen.take() {
            Some((explorer, term)) => (sizes.show_explorer, sizes.show_term) = (explorer, term),
            None if !sizes.show_explorer && !sizes.show_term => {
                (sizes.show_explorer, sizes.show_term) = (true, true)
            }
            None => {
                self.zen = Some((sizes.show_explorer, sizes.show_term));
                (sizes.show_explorer, sizes.show_term) = (false, false);
            }
        }
        self.zen.is_some()
    }

    pub fn toggle_side(&mut self) -> Side {
        self.sizes.side = self.sizes.side.toggled();
        self.sizes.side
    }

    pub fn explorer_limits(width: u16) -> (u16, u16) {
        let percent = if width < NARROW_BODY {
            NARROW_EXPLORER_PERCENT
        } else {
            MAX_EXPLORER_PERCENT
        };
        let max = ((u32::from(width) * u32::from(percent) / 100) as u16)
            .min(width.saturating_sub(MIN_RIGHT_WIDTH));
        (MIN_EXPLORER.min(max), max.max(MIN_EXPLORER.min(max)))
    }

    fn split_limits(extent: u16, side: Side) -> Option<(u16, u16)> {
        let (min_term, min_editor) = match side {
            Side::Bottom => (MIN_TERM_ROWS + BORDER, MIN_EDITOR_ROWS + BORDER),
            Side::Right => (MIN_PANE_COLS, MIN_PANE_COLS),
        };
        (extent >= min_term + min_editor).then_some((min_term, extent - min_editor))
    }

    fn split(&self) -> u16 {
        match self.sizes.side {
            Side::Bottom => self.sizes.split_bottom,
            Side::Right => self.sizes.split_right,
        }
    }

    fn set_split(&mut self, value: u16) {
        match self.sizes.side {
            Side::Bottom => self.sizes.split_bottom = value,
            Side::Right => self.sizes.split_right = value,
        }
    }

    fn effective_side(&self, right: Rect) -> Side {
        match self.sizes.side {
            Side::Right if right.width < MIN_PANE_COLS * 3 + BORDER * 5 => Side::Bottom,
            side => side,
        }
    }

    pub fn layout(&mut self, full: Rect) -> Areas {
        let [bar, body, status] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(full);
        let mut areas = Areas {
            bar,
            body,
            status,
            ..Default::default()
        };
        let mut right = body;
        if self.sizes.show_explorer && body.width >= MIN_EXPLORER + MIN_RIGHT_WIDTH {
            let (low, high) = Self::explorer_limits(body.width);
            let width = self.sizes.explorer.clamp(low, high);
            let [explorer, rest] =
                Layout::horizontal([Constraint::Length(width), Constraint::Fill(1)]).areas(body);
            areas.explorer = explorer;
            right = rest;
        }
        self.split_live = false;
        if self.sizes.show_term {
            areas.term = right;
            self.split_right_side(&mut areas, right);
        } else {
            areas.term = Rect::default();
            areas.editor = right;
        }
        self.areas = areas.with_inner();
        self.areas
    }

    fn split_right_side(&mut self, areas: &mut Areas, right: Rect) {
        let side = self.effective_side(right);
        let extent = if side == Side::Bottom {
            right.height
        } else {
            right.width
        };
        let Some((low, high)) = Self::split_limits(extent, side) else {
            if !self.term_focused {
                areas.term = Rect::default();
                areas.editor = right;
            }
            return;
        };
        let wanted = (extent as u32 * self.split() as u32 / PERMILLE) as u16;
        let size = wanted.clamp(low, high);
        self.split_live = true;
        match side {
            Side::Bottom => {
                let [editor, term] =
                    Layout::vertical([Constraint::Fill(1), Constraint::Length(size)]).areas(right);
                areas.editor = editor;
                areas.term = term;
            }
            Side::Right => {
                let [editor, term] =
                    Layout::horizontal([Constraint::Fill(1), Constraint::Length(size)])
                        .areas(right);
                areas.editor = editor;
                areas.term = term;
            }
        }
    }

    fn stacked(&self) -> bool {
        self.areas.editor.x == self.areas.term.x
    }

    pub fn mouse(&mut self, m: MouseEvent) -> PaneEvent {
        let pos = Position::new(m.column, m.row);
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => match self.grab(pos) {
                Some(drag) => {
                    self.drag = Some(drag);
                    PaneEvent::Moved
                }
                None => PaneEvent::Ignored,
            },
            MouseEventKind::Drag(MouseButton::Left) if self.drag.is_some() => {
                self.follow(pos);
                PaneEvent::Moved
            }
            MouseEventKind::Up(MouseButton::Left) if self.drag.take().is_some() => {
                PaneEvent::Dropped
            }
            _ => PaneEvent::Ignored,
        }
    }

    fn grab(&self, pos: Position) -> Option<Drag> {
        let a = self.areas;
        if !a.explorer.is_empty() && a.body.contains(Position::new(pos.x, pos.y)) {
            let edge = a.explorer.right() - 1;
            if Self::near(pos.x, edge) {
                return Some(Drag::Explorer(i32::from(pos.x) - i32::from(edge)));
            }
        }
        if !self.split_live {
            return None;
        }
        if self.stacked() {
            let edge = a.term.y - 1;
            let on_edge = pos.y == edge || pos.y == edge + 1;
            (on_edge && pos.x >= a.term.x && pos.x < a.term.right())
                .then(|| Drag::Split(i32::from(pos.y) - i32::from(edge)))
        } else {
            let edge = a.term.x - 1;
            (Self::near(pos.x, edge) && pos.y >= a.term.y && pos.y < a.term.bottom())
                .then(|| Drag::Split(i32::from(pos.x) - i32::from(edge)))
        }
    }

    fn near(column: u16, edge: u16) -> bool {
        (edge.saturating_sub(1)..=edge.saturating_add(1)).contains(&column)
    }

    fn follow(&mut self, pos: Position) {
        match self.drag {
            Some(Drag::Explorer(delta)) => self.drag_explorer(pos.x, delta),
            Some(Drag::Split(delta)) if self.split_live => self.drag_split(pos, delta),
            Some(Drag::Split(_)) => {}
            None => {}
        }
    }

    fn drag_explorer(&mut self, column: u16, delta: i32) {
        let body = self.areas.body;
        let (low, high) = Self::explorer_limits(body.width);
        let width = (i32::from(column) + 1 - delta - i32::from(body.x)).max(0);
        self.sizes.explorer = (width.min(i32::from(u16::MAX)) as u16).clamp(low, high);
    }

    fn drag_split(&mut self, pos: Position, delta: i32) {
        let a = self.areas;
        let stacked = self.stacked();
        let (start, end, extent) = if stacked {
            (a.editor.y, a.term.bottom(), a.editor.height + a.term.height)
        } else {
            (a.editor.x, a.term.right(), a.editor.width + a.term.width)
        };
        let side = if stacked { Side::Bottom } else { Side::Right };
        let Some((low, high)) = Self::split_limits(extent, side) else {
            return;
        };
        let cursor = if stacked { pos.y } else { pos.x };
        let boundary =
            (i32::from(cursor) + 1 - delta).clamp(i32::from(start), i32::from(end)) as u16;
        let size = end.saturating_sub(boundary).clamp(low, high);
        let permille = (size as u32 * PERMILLE).div_ceil(extent as u32);
        self.set_split(permille.min(PERMILLE) as u16);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyModifiers;

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn press(panes: &mut Panes, x: u16, y: u16) -> PaneEvent {
        panes.mouse(mouse(MouseEventKind::Down(MouseButton::Left), x, y))
    }

    fn drag(panes: &mut Panes, x: u16, y: u16) -> PaneEvent {
        panes.mouse(mouse(MouseEventKind::Drag(MouseButton::Left), x, y))
    }

    fn release(panes: &mut Panes, x: u16, y: u16) -> PaneEvent {
        panes.mouse(mouse(MouseEventKind::Up(MouseButton::Left), x, y))
    }

    fn full() -> Rect {
        Rect::new(0, 0, 120, 40)
    }

    #[test]
    fn explorer_width_is_clamped_to_limits() {
        let mut panes = Panes::new(Sizes {
            explorer: 3,
            ..Sizes::default()
        });
        assert_eq!(panes.layout(full()).explorer.width, 16);
        let mut panes = Panes::new(Sizes {
            explorer: 500,
            ..Sizes::default()
        });
        assert_eq!(panes.layout(full()).explorer.width, 72);
    }

    #[test]
    fn explorer_hides_when_the_window_is_narrow() {
        let mut panes = Panes::new(Sizes::default());
        let areas = panes.layout(Rect::new(0, 0, 30, 20));
        assert!(areas.explorer.is_empty());
        assert_eq!(areas.term.width, 30);
    }

    #[test]
    fn bottom_split_keeps_minimum_rows() {
        let mut panes = Panes::new(Sizes {
            split_bottom: 5,
            ..Sizes::default()
        });
        let areas = panes.layout(full());
        assert_eq!(areas.term_inner.height, 4);
        let mut panes = Panes::new(Sizes {
            split_bottom: 990,
            ..Sizes::default()
        });
        let areas = panes.layout(full());
        assert_eq!(areas.editor_inner.height, 5);
    }

    #[test]
    fn short_screen_shows_only_the_focused_pane() {
        let short = Rect::new(0, 0, 120, 10);
        let mut panes = Panes::new(Sizes::default());
        let areas = panes.layout(short);
        assert!(areas.term.is_empty() && areas.term_inner.is_empty());
        assert_eq!(areas.editor.height, 8);
        assert_eq!(areas.editor.right(), areas.body.right());
        panes.set_term_focused(true);
        let areas = panes.layout(short);
        assert!(areas.editor.is_empty());
        assert_eq!(areas.term.height, 8);
        assert_eq!(press(&mut panes, 60, areas.term.y), PaneEvent::Ignored);
    }

    #[test]
    fn soft_keyboard_on_a_phone_keeps_the_editor_visible() {
        let mut panes = Panes::new(Sizes {
            show_explorer: false,
            ..Sizes::default()
        });
        let areas = panes.layout(Rect::new(0, 0, 54, 12));
        assert_eq!(areas.editor, areas.body);
        assert!(areas.term.is_empty());
        let areas = panes.layout(Rect::new(0, 0, 54, 24));
        assert!(!areas.editor.is_empty() && !areas.term.is_empty());
    }

    #[test]
    fn narrow_body_caps_the_explorer() {
        let mut panes = Panes::new(Sizes::default());
        let areas = panes.layout(Rect::new(0, 0, 54, 20));
        assert_eq!(areas.explorer.width, 18);
        assert!(areas.editor.width >= 36);
        let mut panes = Panes::new(Sizes::default());
        assert_eq!(panes.layout(Rect::new(0, 0, 70, 20)).explorer.width, 30);
        assert_eq!(Panes::explorer_limits(60), (16, 21));
    }

    #[test]
    fn vertical_dividers_accept_a_three_cell_touch() {
        let mut panes = Panes::new(Sizes::default());
        let areas = panes.layout(full());
        let edge = areas.explorer.right() - 1;
        for x in [edge - 1, edge, edge + 1] {
            assert_eq!(press(&mut panes, x, 10), PaneEvent::Moved);
            release(&mut panes, x, 10);
        }
        assert_eq!(press(&mut panes, edge - 2, 10), PaneEvent::Ignored);
        assert_eq!(press(&mut panes, edge + 2, 10), PaneEvent::Ignored);
        press(&mut panes, edge - 1, 10);
        drag(&mut panes, edge + 9, 10);
        release(&mut panes, edge + 9, 10);
        assert_eq!(panes.sizes().explorer, 40);
        let mut panes = Panes::new(Sizes {
            side: Side::Right,
            ..Sizes::default()
        });
        let areas = panes.layout(full());
        let left = areas.term.x;
        assert_eq!(press(&mut panes, left - 2, 12), PaneEvent::Moved);
        drag(&mut panes, left + 8, 12);
        release(&mut panes, left + 8, 12);
        assert_eq!(panes.layout(full()).term.x, left + 10);
    }

    #[test]
    fn status_row_sits_below_the_body() {
        let mut panes = Panes::new(Sizes::default());
        let areas = panes.layout(full());
        assert_eq!(areas.bar.y, 0);
        assert_eq!(areas.status, Rect::new(0, 39, 120, 1));
        assert_eq!(areas.body.bottom(), areas.status.y);
    }

    #[test]
    fn right_side_places_terminal_beside_editor() {
        let mut panes = Panes::new(Sizes {
            side: Side::Right,
            ..Sizes::default()
        });
        let areas = panes.layout(full());
        assert_eq!(areas.editor.y, areas.term.y);
        assert_eq!(areas.editor.height, areas.term.height);
        assert_eq!(areas.editor.right(), areas.term.x);
        assert!(areas.term.width >= 20 && areas.editor.width >= 20);
    }

    #[test]
    fn terminal_inner_area_excludes_borders() {
        let mut panes = Panes::new(Sizes::default());
        let areas = panes.layout(full());
        assert_eq!(areas.term_inner.width, areas.term.width - 2);
        assert_eq!(areas.term_inner.height, areas.term.height - 2);
    }

    #[test]
    fn dragging_the_explorer_border_resizes_it() {
        let mut panes = Panes::new(Sizes::default());
        let areas = panes.layout(full());
        let edge = areas.explorer.right() - 1;
        assert_eq!(press(&mut panes, edge, 10), PaneEvent::Moved);
        assert_eq!(drag(&mut panes, 44, 10), PaneEvent::Moved);
        assert_eq!(release(&mut panes, 44, 10), PaneEvent::Dropped);
        assert_eq!(panes.sizes().explorer, 45);
        drag(&mut panes, 2, 10);
        assert_eq!(panes.sizes().explorer, 45);
        panes.layout(full());
        press(&mut panes, 44, 10);
        drag(&mut panes, 2, 10);
        assert_eq!(panes.sizes().explorer, 16);
        drag(&mut panes, 119, 10);
        assert_eq!(panes.sizes().explorer, 72);
    }

    #[test]
    fn dragging_the_horizontal_border_resizes_the_terminal() {
        let mut panes = Panes::new(Sizes::default());
        let areas = panes.layout(full());
        let top = areas.term.y;
        let x = areas.term.x + 5;
        assert_eq!(press(&mut panes, x, top), PaneEvent::Moved);
        drag(&mut panes, x, top - 10);
        release(&mut panes, x, top - 10);
        let after = panes.layout(full());
        assert_eq!(after.term.y, top - 10);
        press(&mut panes, x, after.term.y);
        drag(&mut panes, x, 0);
        let clamped = panes.layout(full());
        assert_eq!(clamped.editor_inner.height, 5);
        drag(&mut panes, x, 39);
        let small = panes.layout(full());
        assert_eq!(small.term_inner.height, 4);
    }

    #[test]
    fn dragging_works_with_the_terminal_on_the_right() {
        let mut panes = Panes::new(Sizes {
            side: Side::Right,
            ..Sizes::default()
        });
        let areas = panes.layout(full());
        let left = areas.term.x;
        assert_eq!(press(&mut panes, left, 12), PaneEvent::Moved);
        drag(&mut panes, left + 20, 12);
        release(&mut panes, left + 20, 12);
        let after = panes.layout(full());
        assert_eq!(after.term.x, left + 20);
    }

    #[test]
    fn presses_away_from_borders_are_ignored() {
        let mut panes = Panes::new(Sizes::default());
        panes.layout(full());
        assert_eq!(press(&mut panes, 60, 12), PaneEvent::Ignored);
        assert_eq!(drag(&mut panes, 70, 12), PaneEvent::Ignored);
        assert_eq!(release(&mut panes, 70, 12), PaneEvent::Ignored);
    }

    #[test]
    fn toggling_the_side_keeps_separate_ratios() {
        let mut panes = Panes::new(Sizes::default());
        assert_eq!(panes.toggle_side(), Side::Right);
        assert_eq!(panes.sizes().split_right, DEFAULT_SPLIT_RIGHT);
        assert_eq!(panes.toggle_side(), Side::Bottom);
    }

    #[test]
    fn hidden_terminal_gives_the_editor_all_the_room() {
        let mut panes = Panes::new(Sizes {
            show_term: false,
            ..Sizes::default()
        });
        let areas = panes.layout(full());
        assert!(areas.term.is_empty() && areas.term_inner.is_empty());
        assert_eq!(areas.editor.x, areas.explorer.right());
        assert_eq!(areas.editor.height, areas.body.height);
        assert_eq!(areas.editor.right(), areas.body.right());
        assert_eq!(
            press(&mut panes, 60, areas.body.bottom() - 1),
            PaneEvent::Ignored
        );
    }

    #[test]
    fn hidden_explorer_lets_editor_and_terminal_span_the_width() {
        let mut panes = Panes::new(Sizes::default());
        assert!(!panes.toggle_explorer());
        let areas = panes.layout(full());
        assert!(areas.explorer.is_empty() && areas.explorer_inner.is_empty());
        assert_eq!(areas.editor.x, 0);
        assert_eq!(areas.term.width, 120);
        assert!(panes.toggle_explorer());
        assert!(!panes.layout(full()).explorer.is_empty());
    }

    #[test]
    fn zen_leaves_only_the_editor_and_restores_the_panes() {
        let mut panes = Panes::new(Sizes {
            show_term: false,
            ..Sizes::default()
        });
        assert!(panes.toggle_zen());
        let areas = panes.layout(full());
        assert!(areas.explorer.is_empty() && areas.term.is_empty());
        assert_eq!(areas.editor, areas.body);
        assert!(!panes.toggle_zen());
        assert!(panes.explorer_shown() && !panes.term_shown());
        let areas = panes.layout(full());
        assert!(!areas.explorer.is_empty() && areas.term.is_empty());
    }

    #[test]
    fn showing_a_pane_leaves_zen() {
        let mut panes = Panes::new(Sizes::default());
        panes.toggle_zen();
        panes.show_term();
        assert!(!panes.zen());
        let areas = panes.layout(full());
        assert!(areas.explorer.is_empty() && !areas.term.is_empty());
        panes.toggle_term();
        assert!(!panes.toggle_zen());
        assert!(panes.explorer_shown() && panes.term_shown());
    }
}
