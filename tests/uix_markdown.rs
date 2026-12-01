use serde_json::Value;
use serde_json::json;
use std::collections::BTreeMap;
use wodget::values::documents::{self as doc, Error, Format, NoLinks, ParseOptions, WarningCode};

struct Links;
impl doc::LinkAdmission for Links {
    fn route_href(&self, name: &str, parameters: &BTreeMap<String, String>) -> Option<String> {
        self.allows_route(name, parameters)
            .then(|| "/records/r1".into())
    }
    fn route_target(&self, href: &str) -> Option<(String, BTreeMap<String, String>)> {
        (href == "/records/r1").then(|| {
            (
                "record".into(),
                BTreeMap::from([("id".into(), "r1".into())]),
            )
        })
    }
    fn allows_external(&self, href: &str) -> bool {
        href == "https://example.test/page"
    }
    fn allows_route(&self, name: &str, parameters: &BTreeMap<String, String>) -> bool {
        name == "record" && parameters == &BTreeMap::from([("id".into(), "r1".into())])
    }
}

#[test]
fn immutable_export_rechecks_links_without_markdown_readmission() {
    struct Counting(std::cell::Cell<usize>);
    impl doc::LinkAdmission for Counting {
        fn allows_external(&self, href: &str) -> bool {
            self.0.set(self.0.get() + 1);
            href == "https://example.test/page"
        }
        fn allows_route(&self, _: &str, _: &BTreeMap<String, String>) -> bool {
            false
        }
    }
    let document = doc::parse(
        "[Link](https://example.test/page)",
        Format::Markdown,
        ParseOptions::default(),
        &Links,
    )
    .unwrap()
    .document;
    let policy = Counting(std::cell::Cell::new(0));
    let text = doc::export(
        &document,
        Format::Markdown,
        ParseOptions::default(),
        &policy,
    )
    .unwrap();
    assert!(text.contains("Link"));
    assert_eq!(
        policy.0.get(),
        1,
        "one destination policy pass; no parser/admission pass"
    );
    assert_eq!(
        doc::export(&document, Format::Plain, ParseOptions::default(), &NoLinks),
        Err(Error::LinkRejected)
    );
}
fn texts(document: &doc::Document) -> Vec<String> {
    let wire: Value = serde_json::from_str(document.canonical()).unwrap();
    wire["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["content"]["value"]["text"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn markdown_round_two_boundary_regressions() {
    let source = "````~rust\n```\n````";
    roundtrip(source, false);
    let parsed = parse(source, Format::Markdown);
    let tree = doc::semantic(&parsed.document).unwrap();
    assert_eq!(tree["value"]["children"][0]["value"]["language"], "~rust");

    for (source, key) in [("![alt](a<b)", "a<b"), ("![alt](a`b) more `text`", "a`b")] {
        roundtrip(source, false);
        let parsed = parse(source, Format::Markdown);
        let tree = doc::semantic(&parsed.document).unwrap();
        let image = &tree["value"]["children"][0]["value"]["children"][0];
        assert_eq!(image["tag"], "image");
        assert_eq!(image["value"]["resource_key"], key);
    }

    for (source, warning) in [
        ("[](/denied)".to_owned(), WarningCode::LinkRejected),
        (
            format!("![]({})", "a".repeat(129)),
            WarningCode::ImageRejected,
        ),
    ] {
        let parsed =
            doc::parse(&source, Format::Markdown, ParseOptions::default(), &NoLinks).unwrap();
        assert_eq!(parsed.warnings.len(), 1);
        assert_eq!(parsed.warnings[0].code, warning);
        let tree = doc::semantic(&parsed.document).unwrap();
        assert_eq!(tree["value"]["children"][0]["value"]["children"], json!([]));
    }
    for source in ["a `x  \ny`", "a `x\\\ny`", "a `x\ny`"] {
        roundtrip(source, false);
        let parsed = parse(source, Format::Markdown);
        assert_eq!(texts(&parsed.document), ["a ", "x y"]);
    }
    for source in ["![alt](a<b) **bold**", "![alt](a`b) **bold** `text`"] {
        roundtrip(source, false);
        let parsed = parse(source, Format::Markdown);
        let wire: Value = serde_json::from_str(parsed.document.canonical()).unwrap();
        let bold = wire["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["content"]["value"]["text"] == "bold")
            .unwrap();
        assert_eq!(
            bold["content"]["value"]["marks"],
            json!([{"tag":"strong","value":null}])
        );
    }
    for source in [
        "a\n\n[](/denied)\n\nb",
        "> [](/denied)",
        "- [](/denied)",
        "| [](/denied) |\n| --- |",
        "[](/denied)\n\n[](/denied)",
    ] {
        roundtrip(source, false);
    }
}

#[test]
fn markdown_route_links_use_admitted_url_mapping() {
    let parsed = doc::parse(
        "[Record](/records/r1)",
        Format::Markdown,
        ParseOptions::default(),
        &Links,
    )
    .unwrap();
    assert!(parsed.document.canonical().contains("\"Route\""));
    let exported = doc::export(
        &parsed.document,
        Format::Markdown,
        ParseOptions::default(),
        &Links,
    )
    .unwrap();
    assert!(!exported.contains("document-wire"));
    assert!(
        doc::parse(&exported, Format::Markdown, ParseOptions::default(), &Links)
            .unwrap()
            .warnings
            .is_empty()
    );
    assert_eq!(
        doc::decode(parsed.document.canonical(), &NoLinks),
        Err(Error::LinkRejected)
    );
}

#[test]
fn markdown_link_labels_keep_literal_code_punctuation() {
    for (source, label) in [
        ("[`a](b`](https://example.test/page)", "a](b"),
        ("[`a[b`](https://example.test/page)", "a[b"),
    ] {
        let parsed = doc::parse(source, Format::Markdown, ParseOptions::default(), &Links).unwrap();
        assert!(parsed.warnings.is_empty());
        assert_eq!(texts(&parsed.document), [label]);
        let semantic = doc::semantic(&parsed.document).unwrap();
        let marks = semantic["value"]["children"][0]["value"]["children"][0]["value"]["marks"]
            .as_array()
            .unwrap();
        assert_eq!(marks.len(), 2);
        assert!(marks.iter().any(|m| m["tag"] == "code"));
        assert!(marks.iter().any(|m| m["tag"] == "link"));
        roundtrip(source, true);
    }
}

#[test]
fn markdown_tables_roundtrip_code_and_reference_pipes() {
    for source in [
        "| `a\\|b` |\n| --- |",
        "| [[ref:a\\|x]] |\n| --- |",
        "| `a\\\\\\|b` |\n| --- |",
        "| [[ref:a&#124;b\\|x&#124;y]] |\n| --- |",
    ] {
        roundtrip(source, true);
    }
    let table = parse("| `a\\\\\\|b` |\n| --- |", Format::Markdown);
    assert_eq!(texts(&table.document), ["a\\|b"]);
    let table = parse("| [[ref:a&#124;b\\|x&#124;y]] |\n| --- |", Format::Markdown);
    let wire: Value = serde_json::from_str(table.document.canonical()).unwrap();
    let reference = &wire["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["content"]["tag"] == "reference")
        .unwrap()["content"]["value"];
    assert_eq!(reference, &json!({"reference_key":"a|b","label":"x|y"}));
}

#[test]
fn markdown_list_start_and_long_code_stay_in_source_budget() {
    roundtrip("1000000. a\n1000000. b", true);
    let source = format!("~~~\n{}\n~~~", "`".repeat(350_000));
    let parsed = parse(&source, Format::Markdown);
    let exported = doc::export(
        &parsed.document,
        Format::Markdown,
        ParseOptions::default(),
        &NoLinks,
    )
    .unwrap();
    assert_eq!(exported, source);
    let many = format!("{}\n{}", "a".repeat(300_000), "x\n".repeat(4000));
    let parsed = parse(&many, Format::Plain);
    assert_eq!(parsed.document.node_count(), 8003);
    let exported = doc::export(
        &parsed.document,
        Format::Markdown,
        ParseOptions::default(),
        &NoLinks,
    )
    .unwrap();
    assert_eq!(
        doc::semantic(&parsed.document).unwrap(),
        doc::semantic(&parse(&exported, Format::Markdown).document).unwrap()
    );
}
fn roundtrip(source: &str, readable: bool) {
    let options = ParseOptions { references: true };
    let original = doc::parse(source, Format::Markdown, options, &Links).unwrap();
    let exported = doc::export(&original.document, Format::Markdown, options, &Links).unwrap();
    if readable {
        assert!(
            !exported.starts_with(":::document-wire-v1"),
            "unreadable export for {source:?}: {exported}"
        );
    }
    let imported = doc::parse(&exported, Format::Markdown, options, &Links).unwrap();
    assert!(
        imported.warnings.is_empty(),
        "{exported:?}: {:?}",
        imported.warnings
    );
    assert_eq!(
        doc::semantic(&original.document).unwrap(),
        doc::semantic(&imported.document).unwrap(),
        "{source:?}"
    );
}

fn parse(source: &str, format: Format) -> doc::ParseResult {
    doc::parse(source, format, ParseOptions { references: true }, &NoLinks).unwrap()
}
fn kinds(result: &doc::ParseResult) -> Vec<String> {
    let v: Value = serde_json::from_str(result.document.canonical()).unwrap();
    v["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["content"]["tag"].as_str().unwrap().into())
        .collect()
}
#[test]
fn markdown_blocks_use_validated_document_nodes() {
    let result = parse(
        "# Title\n\nA **bold** and *soft* ~~deleted~~ `code`.\n\n> Quote\n\n- First\n- Second\n\n1. Ordered\n\n- [x] Done\n\n```rust\nlet a = 1;\n```\n\n---\n\n| A | B |\n| --- | --- |\n| One | Two |",
        Format::Markdown,
    );
    let observed = kinds(&result);
    for kind in [
        "heading",
        "paragraph",
        "blockquote",
        "bullet_list",
        "ordered_list",
        "task_list",
        "code_block",
        "horizontal_rule",
        "table",
        "table_cell",
    ] {
        assert!(observed.iter().any(|k| k == kind), "missing {kind}");
    }
    assert!(result.warnings.is_empty());
    assert!(doc::decode(result.document.canonical(), &NoLinks).is_ok());
}
#[test]
fn markdown_html_and_rejected_links_are_inert_with_diagnostics() {
    let result = parse(
        "<script>alert(1)</script> [blocked](javascript:alert) ![image](key) [[ref:r|citation]]",
        Format::Markdown,
    );
    assert!(
        result
            .warnings
            .iter()
            .any(|w| w.code == WarningCode::RawHtml)
    );
    assert!(
        result
            .warnings
            .iter()
            .any(|w| w.code == WarningCode::LinkRejected)
    );
    assert!(!result.document.canonical().contains("javascript:alert"));
    assert!(kinds(&result).iter().any(|k| k == "image"));
    assert!(kinds(&result).iter().any(|k| k == "reference"));
}
#[test]
fn markdown_plain_format_and_reference_extension_are_explicit() {
    let source = "**raw**\r\n[[ref:r|label]]";
    let plain = parse(source, Format::Plain);
    assert!(plain.warnings.is_empty());
    assert!(!kinds(&plain).iter().any(|k| k == "reference"));
    assert!(plain.document.canonical().contains("**raw**"));
    let without = doc::parse(
        "[[ref:r|label]]",
        Format::Markdown,
        ParseOptions::default(),
        &NoLinks,
    )
    .unwrap();
    assert!(!kinds(&without).iter().any(|k| k == "reference"));
}
#[test]
fn markdown_source_and_document_limits_remain_distinct() {
    assert_eq!(
        doc::parse(
            &"x".repeat(doc::MAX_SOURCE_BYTES + 1),
            Format::Plain,
            ParseOptions::default(),
            &NoLinks
        )
        .unwrap_err(),
        Error::LimitExceeded
    );
    assert_eq!(
        doc::parse(
            &"x".repeat(doc::MAX_TEXT_BYTES + 1),
            Format::Plain,
            ParseOptions::default(),
            &NoLinks
        )
        .unwrap_err(),
        Error::LimitExceeded
    );
    // A large source can have a small document after syntactic whitespace.
    let source = format!("{}# Report", "\n".repeat(900 * 1024));
    let result = parse(&source, Format::Markdown);
    assert!(kinds(&result).iter().any(|k| k == "heading"));
}

#[test]
fn markdown_readable_exports_cover_supported_constructs() {
    for source in [
        "",
        "# Title",
        "A **bold** and *soft* ~~deleted~~ `code`.",
        "## 😀 Heading\n\nParagraph\ncontinued\\\nline",
        "> Quote\n>\n> - nested\n> - list",
        "- First\n  continuation\n- Second",
        "17. Seventeen\n18. Eighteen",
        "- [x] Done\n- [ ] Pending",
        "~~~rust\nlet a = `1`;\n~~~",
        "---",
        "| A | B |\n| --- | --- |\n| One | Two |",
        "[**approved**](https://example.test/page)",
        "![image](key)",
        "[[ref:r|citation]]",
        r"Literal \*stars\* and \[brackets\] \| bars",
        "``one ` tick``",
    ] {
        roundtrip(source, true);
    }
}

#[test]
fn markdown_warnings_use_original_scalar_coordinates() {
    let source =
        "😀 soft\r\ntext <b>\r> 😀 [x](blocked)\n- 😀 <i>\n\n| 😀 | a\\| <u> |\n| --- | --- |";
    let result = parse(source, Format::Markdown);
    let warnings: Vec<_> = result
        .warnings
        .iter()
        .map(|w| (w.code, w.line, w.column))
        .collect();
    assert_eq!(
        warnings,
        vec![
            (WarningCode::RawHtml, 2, 6),
            (WarningCode::LinkRejected, 3, 5),
            (WarningCode::RawHtml, 4, 5),
            (WarningCode::RawHtml, 6, 11),
        ]
    );
}

#[test]
fn markdown_warning_limit_preserves_first_source_positions_and_count() {
    let source = (0..80)
        .map(|_| "😀 <b> [x](blocked)")
        .collect::<Vec<_>>()
        .join("\n");
    let result = parse(&source, Format::Markdown);
    assert_eq!(result.warnings.len(), 64);
    assert_eq!(result.omitted_warnings, 96);
    assert_eq!((result.warnings[0].line, result.warnings[0].column), (1, 3));
    assert_eq!(
        (result.warnings[63].line, result.warnings[63].column),
        (32, 7)
    );
}

#[test]
fn markdown_escapes_are_literal_and_even_backslashes_do_not_break() {
    let source = "a\\\\\nb\n\nc\\\nd\n\ne  \nf";
    let result = parse(source, Format::Markdown);
    assert_eq!(texts(&result.document), ["a\\ b", "c", "d", "e", "f"]);
    assert_eq!(
        kinds(&result).iter().filter(|k| *k == "hard_break").count(),
        2
    );
    let literal = parse(r"\<script\> \[x\]\(url\) \*x\*", Format::Markdown);
    assert!(literal.warnings.is_empty());
    assert_eq!(texts(&literal.document), ["<script> [x](url) *x*"]);
}

#[test]
fn markdown_tables_escape_pipes_and_preserve_irregular_rows_literally() {
    let valid = parse(
        "| A\\|B | C |\n| --- | --- |\n| D\\\\ | E |",
        Format::Markdown,
    );
    assert!(valid.warnings.is_empty());
    assert_eq!(texts(&valid.document), ["A|B", "C", "D\\", "E"]);
    let invalid = parse("| **A** | B |\n| --- | --- |\n| C |", Format::Markdown);
    assert_eq!(invalid.warnings[0].code, WarningCode::TableIrregular);
    assert_eq!(
        texts(&invalid.document),
        ["| **A** | B |", "| --- | --- |", "| C |"]
    );
    assert!(!kinds(&invalid).iter().any(|k| k == "table"));
}

#[test]
fn markdown_html_unsupported_and_invalid_references_are_literal() {
    for (source, code) in [
        ("<b title='**x**'>", WarningCode::RawHtml),
        ("    **indented**", WarningCode::UnsupportedSyntax),
        ("[^note]: *text*", WarningCode::UnsupportedSyntax),
        (
            "[[ref:missing **separator**]]",
            WarningCode::ReferenceInvalid,
        ),
    ] {
        let result = parse(source, Format::Markdown);
        assert_eq!(result.warnings.len(), 1);
        assert_eq!(result.warnings[0].code, code);
        assert_eq!(texts(&result.document), [source]);
        let wire: Value = serde_json::from_str(result.document.canonical()).unwrap();
        assert!(
            wire["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|n| n["content"]["tag"] == "text")
                .all(|n| n["content"]["value"]["marks"] == json!([]))
        );
    }
}

#[test]
fn markdown_deep_blocks_flatten_and_unmatched_delimiters_are_bounded() {
    let result = parse(&format!("{}text", "> ".repeat(80)), Format::Markdown);
    assert_eq!(result.warnings.len(), 1);
    assert_eq!(result.warnings[0].code, WarningCode::DepthFlattened);
    assert!(texts(&result.document)[0].starts_with('>'));
    for token in ["[", "![", "[[ref:"] {
        let source = token.repeat(40_000);
        let result = parse(&source, Format::Markdown);
        assert_eq!(texts(&result.document), [source]);
    }
}

#[test]
fn markdown_admission_rejects_non_markdown_shapes_and_rechecks_links() {
    let source = "[[ref:r|citation]] ![alt](key) [link](https://example.test/page)";
    let parsed = doc::parse(
        source,
        Format::Markdown,
        ParseOptions { references: true },
        &Links,
    )
    .unwrap();
    let mut wire: Value = serde_json::from_str(parsed.document.canonical()).unwrap();
    let nodes = wire["nodes"].as_array_mut().unwrap();
    nodes
        .iter_mut()
        .find(|n| n["content"]["tag"] == "image")
        .unwrap()["content"]["value"]["caption"] = json!("Caption with 😀");
    assert!(doc::decode_wire(&wire.to_string(), &Links).is_ok());
    assert_eq!(
        doc::decode(&wire.to_string(), &Links),
        Err(Error::InvalidInput)
    );
    assert_eq!(
        doc::export(
            &parsed.document,
            Format::Markdown,
            ParseOptions::default(),
            &NoLinks
        ),
        Err(Error::LinkRejected)
    );
    let reserved = parse(":::document-wire-v1\n{}\n:::", Format::Markdown);
    assert_eq!(texts(&reserved.document), [":::document-wire-v1 {} :::"]);
}

#[test]
fn markdown_mixed_header_and_multi_paragraph_tables_reject_at_admission() {
    let parsed = parse("| A | B |\n| --- | --- |\n| C | D |", Format::Markdown);
    let mut wire: Value = serde_json::from_str(parsed.document.canonical()).unwrap();
    let nodes = wire["nodes"].as_array_mut().unwrap();
    let cell = nodes
        .iter_mut()
        .find(|n| n["content"]["tag"] == "table_cell")
        .unwrap();
    cell["content"]["value"]["children"]
        .as_array_mut()
        .unwrap()
        .push(json!("extra"));
    nodes.push(json!({"id":"extra","content":{"tag":"paragraph","value":{"children":[]}}}));
    assert!(doc::decode_wire(&wire.to_string(), &NoLinks).is_ok());
    assert_eq!(
        doc::decode(&wire.to_string(), &NoLinks),
        Err(Error::InvalidInput)
    );
    let mut mixed: Value = serde_json::from_str(parsed.document.canonical()).unwrap();
    mixed["nodes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|n| n["content"]["tag"] == "table_cell")
        .unwrap()["content"]["value"]["header"] = json!(false);
    assert!(doc::decode_wire(&mixed.to_string(), &NoLinks).is_ok());
    assert_eq!(
        doc::decode(&mixed.to_string(), &NoLinks),
        Err(Error::InvalidInput)
    );
}

#[test]
fn markdown_plain_export_is_explicitly_lossy() {
    let parsed = doc::parse(
        "**Bold** [link](https://example.test/page) [[ref:r|label]] ![alt](key)",
        Format::Markdown,
        ParseOptions { references: true },
        &Links,
    )
    .unwrap();
    assert_eq!(
        doc::export(
            &parsed.document,
            Format::Plain,
            ParseOptions::default(),
            &Links
        )
        .unwrap(),
        "Bold link label alt"
    );
}

#[test]
fn markdown_nested_emphasis_does_not_close_on_strong_delimiters() {
    let parsed = parse("*outer **inner** outer*", Format::Markdown);
    let wire: Value = serde_json::from_str(parsed.document.canonical()).unwrap();
    let spans: Vec<_> = wire["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["content"]["tag"] == "text")
        .map(|n| &n["content"]["value"])
        .collect();
    assert_eq!(spans.len(), 3);
    assert_eq!(
        spans[0],
        &json!({"text":"outer ","marks":[{"tag":"emphasis","value":null}]})
    );
    assert_eq!(
        spans[1],
        &json!({"text":"inner","marks":[{"tag":"strong","value":null},{"tag":"emphasis","value":null}]})
    );
    roundtrip("*outer **inner** outer*", true);
}

#[test]
fn markdown_literal_spans_do_not_close_enclosing_formatting() {
    for (delimiter, tag) in [("**", "strong"), ("*", "emphasis"), ("~~", "strike")] {
        let source = format!("{delimiter}outer `{delimiter}` outer{delimiter}");
        let parsed = parse(&source, Format::Markdown);
        let wire: Value = serde_json::from_str(parsed.document.canonical()).unwrap();
        let spans: Vec<_> = wire["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|n| n["content"]["tag"] == "text")
            .map(|n| &n["content"]["value"])
            .collect();
        assert_eq!(spans.len(), 3, "{source}");
        assert_eq!(
            spans[0],
            &json!({"text":"outer ","marks":[{"tag":tag,"value":null}]})
        );
        assert_eq!(
            spans[1],
            &json!({"text":delimiter,"marks":[{"tag":tag,"value":null},{"tag":"code","value":null}]})
        );
        assert_eq!(
            spans[2],
            &json!({"text":" outer","marks":[{"tag":tag,"value":null}]})
        );
        roundtrip(&source, true);
    }
    let parsed = parse("**outer <b title='**'> outer**", Format::Markdown);
    assert_eq!(texts(&parsed.document), ["outer <b title='**'> outer"]);
    assert_eq!(parsed.warnings[0].code, WarningCode::RawHtml);
}

#[test]
fn markdown_quoted_html_and_comments_are_entirely_literal() {
    for source in [
        "<b title='> **x**'>",
        "<b title=\"> **x**\">",
        "<!-- > **x** -->",
        "<![CDATA[ > **x** ]]>",
        "<? > **x** ?>",
        "<b title='> **unclosed**",
    ] {
        let parsed = parse(source, Format::Markdown);
        assert_eq!(texts(&parsed.document), [source]);
        let wire: Value = serde_json::from_str(parsed.document.canonical()).unwrap();
        assert!(
            wire["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|n| n["content"]["tag"] == "text")
                .all(|n| n["content"]["value"]["marks"] == json!([]))
        );
        assert_eq!(parsed.warnings.len(), 1);
        assert_eq!(parsed.warnings[0].code, WarningCode::RawHtml);
    }
    let parsed = parse("**outer <b title='> **'> outer**", Format::Markdown);
    assert_eq!(texts(&parsed.document), ["outer <b title='> **'> outer"]);
    let tree = doc::semantic(&parsed.document).unwrap();
    assert_eq!(
        tree["value"]["children"][0]["value"]["children"][0]["value"]["marks"],
        json!([{"tag":"strong","value":null}])
    );
}

#[test]
fn markdown_caption_payload_has_no_serialized_escape_hatch() {
    let parsed = parse("![a](key)", Format::Markdown);
    let mut wire: Value = serde_json::from_str(parsed.document.canonical()).unwrap();
    wire["nodes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|n| n["content"]["tag"] == "image")
        .unwrap()["content"]["value"]["caption"] = json!("\0".repeat(200_000));
    assert!(doc::decode_wire(&wire.to_string(), &NoLinks).is_ok());
    assert_eq!(
        doc::decode(&wire.to_string(), &NoLinks),
        Err(Error::InvalidInput)
    );
}

#[test]
fn markdown_character_references_preserve_literal_whitespace_without_markup() {
    for source in [
        "&#32;   **x**",
        "&#x1f600; &#42;literal&#42;",
        "\\&#32;",
        "&#9;\n\n&#32;",
        "&#10;",
        "&#13;",
        "&#1114112;",
        "&#55296;",
    ] {
        roundtrip(source, true);
    }
    let parsed = parse("&#x1f600; &#42;literal&#42;", Format::Markdown);
    assert_eq!(texts(&parsed.document), ["😀 *literal*"]);
    let parsed = parse("    **indented**", Format::Markdown);
    let text = doc::export(
        &parsed.document,
        Format::Markdown,
        ParseOptions::default(),
        &NoLinks,
    )
    .unwrap();
    assert!(text.starts_with("&#32;"));
    assert_eq!(
        texts(&parse(&text, Format::Markdown).document),
        ["    **indented**"]
    );
}

#[test]
fn markdown_editor_inline_values_survive_every_mark_combination() {
    for value in [
        "hello", " ", "  x  ", "*", "`", "``", "a\\", " a ", "a|b", "<x>", "😀", "&#32;",
    ] {
        for mask in 0..32 {
            let mut marks = vec![];
            for (bit, tag) in ["strong", "emphasis", "strike", "code", "link"]
                .into_iter()
                .enumerate()
            {
                if mask & (1 << bit) != 0 {
                    marks.push(json!({"tag":tag,"value":if tag=="link"{json!({"tag":"External","value":{"href":"https://example.test/page"}})}else{Value::Null}}));
                }
            }
            let raw = json!({"version":1,"root":"r","nodes":[
                {"id":"r","content":{"tag":"document","value":{"children":["p"]}}},
                {"id":"p","content":{"tag":"paragraph","value":{"children":["t"]}}},
                {"id":"t","content":{"tag":"text","value":{"text":value,"marks":marks}}}
            ]})
            .to_string();
            let document = doc::decode(&raw, &Links)
                .unwrap_or_else(|e| panic!("value {value:?}, mask {mask}: {e:?}"));
            let markdown = doc::export(
                &document,
                Format::Markdown,
                ParseOptions { references: true },
                &Links,
            )
            .unwrap();
            let restored = doc::parse(
                &markdown,
                Format::Markdown,
                ParseOptions { references: true },
                &Links,
            )
            .unwrap();
            assert_eq!(
                doc::semantic(&document).unwrap(),
                doc::semantic(&restored.document).unwrap(),
                "{markdown}"
            );
        }
    }
}
