#[path = "support/uix_tabs.rs"]
mod fixture;
#[test]
fn tabs_compile_for_both_targets() {
    for static_mode in [false, true] {
        fixture::compile(fixture::SOURCE, static_mode).unwrap();
    }
}
#[test]
fn focus_authority_is_explicit() {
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
fn tab_slots_preserve_noninteractive_semantic_wrapper() {
    let source = fixture::SOURCE.replace("<small> synthetic</small>", "<button>Nested</button>");
    assert_eq!(
        fixture::compile(&source, false).err().unwrap().code,
        "UIX_CONTENT"
    );
}
