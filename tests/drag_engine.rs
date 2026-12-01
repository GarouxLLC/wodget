#[path = "support/drag_engine.rs"]
mod fixture;
use wodget::compile;

#[test]
fn uix_drag_keeps_actor_local_sibling_styles_admissible() {
    use wodget::{check, parser, web};
    // Presentation isolation must not narrow legitimate actor-local selectors.
    let source = fixture::SOURCE.replace(
        "style {",
        "style {.preview ~ div{height:91px;background:#ff0000;}.source + p{color:#f0a020;}.surface ~ div{display:none;}",
    );
    let program = parser::parse(&source).unwrap();
    let policy = fixture::policy();
    let checked = check::check_profile(&program, &policy, web::profile::Profile::Uix1).unwrap();
    let out = web::emit(&checked);
    let css = &out.files["app.css"];
    assert!(css.contains(".preview ~ div"));
    assert!(css.contains(".source + p"));
    assert!(css.contains(".surface ~ div"));
}

#[test]
fn typed_drag_checks_payload_and_policy() {
    let p = fixture::policy();
    let out = compile(fixture::SOURCE, &p).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 38);
    assert_eq!(ir["actors"][0]["interactions"][0]["source"], "text");
    for (from, to) in [
        ("source text;", "source number;"),
        ("target text;", "target bool;"),
        ("keyboard linear-horizontal;", "keyboard untrusted;"),
        ("drop dropped;", "drop missing;"),
        ("drag:value={payload}", "drag:value={false}"),
        ("drag:surface={transfer}", "drag:surface={unknown}"),
        (
            "accept(item,destination)=allow && item!=destination",
            "accept(item,destination)=1",
        ),
    ] {
        assert!(
            compile(&fixture::SOURCE.replace(from, to), &p).is_err(),
            "{from}"
        );
    }
}

#[test]
fn typed_drag_respects_slot_lexical_scope_and_insert_signature() {
    let wrapped=fixture::SOURCE.replace("actor main {","component Wrapper {slot children;view {<section><slot></slot></section>}} actor main {").replace("{#if visible}<div","{#if visible}<Wrapper><div").replace("</div>{/if}","</div></Wrapper>{/if}");
    compile(&wrapped, &fixture::policy()).unwrap();
    let insert = fixture::SOURCE
        .replace("placement container;", "placement insert;")
        .replace(
            "destination:text){",
            "destination:text,position:InsertPlacement){",
        );
    compile(&insert, &fixture::policy()).unwrap();
    for (from, to) in [
        ("drag:key={\"stable-key\"}", "drag:key={1}"),
        ("drag:label={label}", "drag:label={false}"),
        ("drag:surface={transfer}", "class=\"unowned\""),
        ("position:InsertPlacement", "position:text"),
        (
            "<button class=\"source\"",
            "<button type=\"submit\" class=\"source\"",
        ),
    ] {
        assert!(
            compile(&insert.replace(from, to), &fixture::policy()).is_err(),
            "{from}"
        );
    }
}
