#[path = "support/uix_notices.rs"]
mod fixture;
#[test]
fn notices_compile_for_both_targets() {
    for static_mode in [false, true] {
        fixture::compile(fixture::SOURCE, static_mode).unwrap();
    }
}
#[test]
fn notice_timers_require_explicit_actor_authority() {
    let mut policy = fixture::policy();
    policy.actors.get_mut("main").unwrap().uses.clear();
    assert_eq!(
        fixture::compile_policy(fixture::SOURCE, false, &policy)
            .err()
            .unwrap()
            .code,
        "CAP_DENIED"
    );
}
#[test]
fn notice_inputs_and_receipts_remain_typed() {
    let codes: Vec<_> = [
        ("completion={completion}", "completion={true}"),
        ("max_visible={maximum}", "max_visible={true}"),
        ("types={text, text}", "types={number, text}"),
    ]
    .iter()
    .map(|(old, new)| {
        let source = fixture::SOURCE.replace(old, new);
        assert_ne!(source, fixture::SOURCE);
        fixture::compile(&source, false).err().unwrap().code
    })
    .collect();
    assert_eq!(codes, ["COMPONENT", "COMPONENT", "COMPONENT"]);
}
#[test]
fn notice_module_formatting_preserves_contracts() {
    for source in [
        fixture::SOURCE,
        include_str!("../libraries/ui/notices.wodget"),
    ] {
        let formatted = wodget::language::formatter::format(source).unwrap();
        assert_eq!(
            formatted,
            wodget::language::formatter::format(&formatted).unwrap()
        );
    }
    fixture::compile(
        &wodget::language::formatter::format(fixture::SOURCE).unwrap(),
        false,
    )
    .unwrap();
}
