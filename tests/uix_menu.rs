#[path = "support/uix_menu.rs"]
mod fixture;
#[test]
fn menu_compiles_for_both_targets() {
    for static_mode in [false, true] {
        fixture::compile(fixture::SOURCE, static_mode).unwrap();
    }
}
#[test]
fn menu_opening_handshake_is_optional_and_typed() {
    for static_mode in [false, true] {
        fixture::compile(&fixture::refusal_source(), static_mode).unwrap();
        fixture::compile(
            &fixture::SOURCE.replace("open={open}", "open={open} opening={true}"),
            static_mode,
        )
        .unwrap();
    }
    assert!(
        fixture::compile(
            &fixture::SOURCE.replace("open={open}", "open={open} opening={1}"),
            false,
        )
        .is_err()
    );
}
#[test]
fn menu_slot_cannot_replace_semantics() {
    assert_eq!(
        fixture::compile(
            &fixture::SOURCE.replace("<small> synthetic</small>", "<button>Nested</button>"),
            false
        )
        .err()
        .unwrap()
        .code,
        "UIX_CONTENT"
    );
}
#[test]
fn menu_has_no_implicit_focus_grant() {
    let mut policy = fixture::policy();
    policy.actors.get_mut("main").unwrap().uses.clear();
    assert!(fixture::compile_policy(fixture::SOURCE, false, &policy).is_err());
}
