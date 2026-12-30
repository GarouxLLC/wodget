pub mod a11y;
pub(crate) mod a11y_contrast;
pub(crate) mod a11y_keyboard;
pub(crate) mod a11y_names;
pub mod dependencies;
pub mod inventory;

/// Selector-observable inputs supplied by the target's checked style profile.
#[derive(Default)]
pub(crate) struct StyleDependencies {
    pub attributes: std::collections::BTreeSet<String>,
    pub sibling_membership: bool,
}

/// Closed backend effects, independent of author-selected operation names.
#[derive(Default)]
pub(crate) struct DocumentEffects {
    pub reader_links: bool,
    pub images: bool,
}
