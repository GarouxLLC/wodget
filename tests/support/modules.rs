use std::collections::BTreeMap;
pub fn sources() -> BTreeMap<String, String> {
    [
        (
            "app.wodget",
            include_str!("../../examples/modules/app.wodget"),
        ),
        (
            "ui/index.wodget",
            include_str!("../../examples/modules/ui/index.wodget"),
        ),
        (
            "ui/models.wodget",
            include_str!("../../examples/modules/ui/models.wodget"),
        ),
        (
            "ui/card.wodget",
            include_str!("../../examples/modules/ui/card.wodget"),
        ),
        (
            "ui/counter.wodget",
            include_str!("../../examples/modules/ui/counter.wodget"),
        ),
        (
            "ui/theme.wodget",
            include_str!("../../examples/modules/ui/theme.wodget"),
        ),
    ]
    .into_iter()
    .map(|(p, s)| (p.into(), s.into()))
    .collect()
}
pub fn policy() -> wodget::check::Policy {
    serde_json::from_str(include_str!("../../examples/modules/policy.json")).unwrap()
}
