mod delivery;
mod geometry;
mod input;
mod presentation;
mod registry;
mod scroll;
pub(super) fn emit() -> String {
    [
        crate::interaction::drag::model::emit(),
        crate::interaction::drag::policy::emit(),
        registry::SOURCE.into(),
        geometry::SOURCE.into(),
        scroll::SOURCE.into(),
        presentation::SOURCE.into(),
        delivery::SOURCE.into(),
        input::SOURCE.into(),
    ]
    .join("\n")
}
