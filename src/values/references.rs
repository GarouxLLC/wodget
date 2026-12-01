//! Reference type descriptors shared by checking and deterministic attachment plans.
//! Descriptors serialize; live reference handles never do.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Element,
    Focusable,
    Labelable,
    TextInput,
    ScrollContainer,
    Popup,
    Option,
    GridCell,
    Editor,
    Reader,
}
impl Kind {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "element" => Self::Element,
            "focusable" => Self::Focusable,
            "labelable" => Self::Labelable,
            "text_input" => Self::TextInput,
            "scroll_container" => Self::ScrollContainer,
            "popup" => Self::Popup,
            "option" => Self::Option,
            "grid_cell" => Self::GridCell,
            "editor" => Self::Editor,
            "reader" => Self::Reader,
            _ => return None,
        })
    }
    /// Only static weakening; dynamic focusability is a separate host observation.
    pub fn admits(self, expected: Self) -> bool {
        self == expected
            || expected == Self::Element
            || self == Self::TextInput && matches!(expected, Self::Focusable | Self::Labelable)
    }
}
