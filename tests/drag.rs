#[path = "support/drag.rs"]
mod fixture;
use wodget::compile;
#[test]
fn drag_admission_checks_surface_sources_and_closed_payloads() {
    compile(fixture::SOURCE, &fixture::policy()).unwrap();
    for (from, to, code) in [
        ("on:drop={dropped(event)}", "", "DOM_DRAG"),
        ("data-drag-scope=\"true\"", "", "DOM_DRAG"),
        (
            "data-drag-source={source}",
            "data-drag-source={12}",
            "UIX_ATTRIBUTE_TYPE",
        ),
        (
            "data-drag-disabled={disabled}",
            "data-drag-disabled={source}",
            "UIX_ATTRIBUTE_TYPE",
        ),
        ("value.source", "value.clientX", "UNKNOWN_FIELD"),
        (
            "<button class=\"source\"",
            "<button type=\"submit\" class=\"source\"",
            "DOM_DRAG",
        ),
        (
            "data-drop-target=\"two\"",
            "data-drop-target=\"\"",
            "DOM_ATTRIBUTE",
        ),
    ] {
        assert_eq!(
            compile(&fixture::SOURCE.replace(from, to), &fixture::policy())
                .err()
                .unwrap()
                .code,
            code,
            "{from}"
        );
    }
    assert_eq!(
        wodget::check::check_profile(
            &wodget::parser::parse(
                &fixture::SOURCE.replace("data-drag-source={source}", "data-drag-source={12}")
            )
            .unwrap(),
            &fixture::policy(),
            wodget::web::profile::Profile::Legacy,
        )
        .err()
        .unwrap()
        .code,
        "TYPE"
    );
}
