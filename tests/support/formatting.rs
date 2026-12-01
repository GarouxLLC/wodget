use wodget::{artifacts::Artifacts, check, parser, web};
pub const SOURCE: &str = include_str!("../../examples/uix-formatting.wodget");
pub const EXPECTED: [(&str, &str); 11] = [
    ("integer", "12,345"),
    ("decimal", "1,234.50"),
    ("currency", "$1,234.50"),
    ("percent", "123450%"),
    ("bytes", "1.5 KiB"),
    ("date", "Oct 30, 2026"),
    ("time", "3:05:09 PM"),
    ("instant", "Oct 30, 2026, 3:05 PM"),
    ("elapsed", "5 min ago"),
    ("relative", "today"),
    ("plural", "items"),
];
pub fn policy() -> check::Policy {
    serde_json::from_str(include_str!("../../examples/uix-formatting-policy.json")).unwrap()
}
pub fn compile(source: &str, static_mode: bool) -> Result<Artifacts, wodget::Diagnostic> {
    let program = parser::parse(source)?;
    let policy = policy();
    let checked = check::check_profile(&program, &policy, web::profile::Profile::Uix1)?;
    if static_mode {
        web::static_execution::emit(&checked, None)
    } else {
        Ok(web::emit(&checked))
    }
}
pub fn constant_source() -> String {
    let mut source = SOURCE.to_owned();
    // Change reads only: declarations/actions still exercise dynamic type checking.
    for (name, expression) in [
        ("amount", "Amount::literal(\"1234.50\")"),
        ("count", "Count::literal(\"12345\")"),
        ("bytes", "Count::literal(\"1536\")"),
        ("day", "Day::literal(\"2026-10-30\")"),
        ("instant", "Moment::literal(\"2026-10-30T15:05:09.000Z\")"),
        ("now", "Moment::literal(\"2026-10-30T15:10:09.000Z\")"),
        ("zone", "Zone::literal(\"utc\")"),
        ("currency", "CurrencyCode::literal(\"USD\")"),
    ] {
        source = source
            .replace(&format!("({name},"), &format!("({expression},"))
            .replace(&format!(",{name},"), &format!(",{expression},"))
            .replace(&format!(",{name})"), &format!(",{expression})"));
    }
    source.replace("max_fraction:max_fraction", "max_fraction:2")
}
