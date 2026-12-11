use crate::layout::{Side, Sizes};
use crate::projects::Json;

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub theme: String,
    pub sizes: Sizes,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: "original".to_string(),
            sizes: Sizes::default(),
        }
    }
}

impl Prefs {
    pub fn from_json(ui: Option<&Json>) -> Self {
        let mut prefs = Self::default();
        let Some(ui) = ui else { return prefs };
        if let Some(name) = ui.get("theme").and_then(Json::as_str) {
            prefs.theme = name.to_string();
        }
        let number = |key: &str| ui.get(key).and_then(Json::as_u16);
        let sizes = &mut prefs.sizes;
        sizes.explorer = number("explorer_width").unwrap_or(sizes.explorer);
        sizes.split_bottom = number("split").unwrap_or(sizes.split_bottom).min(1000);
        sizes.split_right = number("split_right").unwrap_or(sizes.split_right).min(1000);
        if let Some(side) = ui.get("terminal").and_then(Json::as_str) {
            sizes.side = Side::parse(side);
        }
        let flag = |key: &str| match ui.get(key) {
            Some(Json::Bool(value)) => Some(*value),
            _ => None,
        };
        sizes.show_explorer = flag("show_explorer").unwrap_or(sizes.show_explorer);
        sizes.show_term = flag("show_terminal").unwrap_or(sizes.show_term);
        prefs
    }

    pub fn fields(&self) -> Vec<(String, Json)> {
        let num = |value: u16| Json::Num(value.to_string());
        vec![
            ("theme".to_string(), Json::Str(self.theme.clone())),
            ("explorer_width".to_string(), num(self.sizes.explorer)),
            ("split".to_string(), num(self.sizes.split_bottom)),
            ("split_right".to_string(), num(self.sizes.split_right)),
            (
                "terminal".to_string(),
                Json::Str(self.sizes.side.name().to_string()),
            ),
            (
                "show_explorer".to_string(),
                Json::Bool(self.sizes.show_explorer),
            ),
            (
                "show_terminal".to_string(),
                Json::Bool(self.sizes.show_term),
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_ui_gives_defaults() {
        assert_eq!(Prefs::from_json(None), Prefs::default());
    }

    #[test]
    fn round_trips_through_json() {
        let prefs = Prefs {
            theme: "retro".into(),
            sizes: Sizes {
                explorer: 41,
                split_bottom: 280,
                split_right: 620,
                side: Side::Right,
                show_explorer: false,
                show_term: false,
            },
        };
        let json = Json::Obj(prefs.fields());
        let reparsed = Json::parse(&json.render());
        assert_eq!(Prefs::from_json(reparsed.as_ref()), prefs);
    }

    #[test]
    fn garbage_values_are_ignored() {
        let json = Json::parse(
            "{\"theme\": 5, \"explorer_width\": \"x\", \"split\": 99999, \"terminal\": \"???\", \"show_terminal\": 1}",
        );
        let prefs = Prefs::from_json(json.as_ref());
        assert_eq!(prefs.theme, "original");
        assert_eq!(prefs.sizes.explorer, Sizes::default().explorer);
        assert_eq!(prefs.sizes.split_bottom, Sizes::default().split_bottom);
        assert_eq!(prefs.sizes.side, Side::Bottom);
        assert!(prefs.sizes.show_term);
    }
}
