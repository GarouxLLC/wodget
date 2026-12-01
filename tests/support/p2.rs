pub const SOURCE: &str = include_str!("../../examples/p2-company.wodget");
pub fn policy() -> wodget::check::Policy {
    serde_json::from_str(include_str!("../../examples/p2-company-policy.json")).unwrap()
}
