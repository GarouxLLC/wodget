use serde_json::{Value, json};
use std::collections::BTreeMap;
use wodget::values::documents::{self as doc, Error, LinkAdmission, NoLinks};

fn node(id: &str, kind: &str, payload: Value) -> Value {
    json!({"id":id,"content":{"tag":kind,"value":payload}})
}
fn children(id: &str, kind: &str, children: &[&str]) -> Value {
    node(id, kind, json!({"children":children}))
}
fn text(id: &str, value: &str, marks: Value) -> Value {
    node(id, "text", json!({"text":value,"marks":marks}))
}
fn wire(nodes: Vec<Value>) -> Value {
    json!({"version":1,"root":"root","nodes":nodes})
}
fn simple(value: &str) -> Value {
    wire(vec![
        children("root", "document", &["p"]),
        children("p", "paragraph", &["t"]),
        text("t", value, json!([])),
    ])
}
fn decode(v: &Value) -> Result<doc::WireDocument, Error> {
    doc::decode_wire(&v.to_string(), &NoLinks)
}

#[test]
fn document_empty_normalizes_and_is_idempotent() {
    let d = decode(&wire(vec![children("root", "document", &[])])).unwrap();
    let v: Value = serde_json::from_str(d.canonical()).unwrap();
    assert_eq!(v["nodes"][1], children("_n0", "paragraph", &[]));
    assert_eq!(d.node_count(), 2);
    let again = doc::decode_wire(d.canonical(), &NoLinks).unwrap();
    assert_eq!(d, again);
    assert_eq!(d.canonical(), again.canonical());
    assert_eq!(d.accounting_bytes(), again.accounting_bytes());
}

#[test]
fn document_preorder_marks_and_adjacent_text_normalize() {
    let marks = json!([{"tag":"code","value":null},{"tag":"strong","value":null}]);
    let d = decode(&wire(vec![
        text("b", "😀", marks.clone()),
        children("root", "document", &["p"]),
        text("a", "first", marks),
        children("p", "paragraph", &["a", "b"]),
    ]))
    .unwrap();
    let v: Value = serde_json::from_str(d.canonical()).unwrap();
    assert_eq!(
        v["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["root", "p", "a"]
    );
    assert_eq!(v["nodes"][2]["content"]["value"]["text"], "first😀");
    assert_eq!(
        v["nodes"][2]["content"]["value"]["marks"][0]["tag"],
        "strong"
    );
    assert_eq!(v["nodes"][1]["content"]["value"]["children"], json!(["a"]));
    assert_eq!(d, doc::decode_wire(d.canonical(), &NoLinks).unwrap());
}

#[test]
fn document_rejects_unknown_fields_missing_payloads_and_duplicate_json_keys() {
    for (pointer, value) in [
        ("/extra", json!(true)),
        ("/nodes/0/extra", json!(0)),
        ("/nodes/1/content/value/onclick", json!("bad")),
        (
            "/nodes/2/content/value/marks",
            json!([{"tag":"strong","value":null,"class":"bad"}]),
        ),
        ("/nodes/2/content", json!({"tag":"hard_break"})),
        ("/nodes/2/content", json!({"tag":"hard_break","value":{}})),
    ] {
        let mut v = simple("hello");
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        v.pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert(key.into(), value);
        assert_eq!(decode(&v).unwrap_err(), Error::InvalidInput, "{pointer}");
    }
    assert_eq!(
        doc::decode_wire(
            "{\"version\":1,\"version\":1,\"root\":\"r\",\"nodes\":[]}",
            &NoLinks
        )
        .unwrap_err(),
        Error::InvalidInput
    );
    assert_eq!(
        doc::decode_wire(
            "{\"version\":1,\"root\":\"\\ud800\",\"nodes\":[]}",
            &NoLinks
        )
        .unwrap_err(),
        Error::InvalidInput
    );
}

#[test]
fn document_rejects_cycles_orphans_duplicate_ids_and_edges() {
    let cases = [
        wire(vec![
            children("root", "document", &["p", "p"]),
            children("p", "paragraph", &[]),
        ]),
        wire(vec![
            children("root", "document", &["p"]),
            children("p", "paragraph", &[]),
            children("orphan", "paragraph", &[]),
        ]),
        wire(vec![
            children("root", "document", &["p"]),
            children("p", "paragraph", &[]),
            children("p", "paragraph", &[]),
        ]),
        wire(vec![children("root", "document", &["missing"])]),
        wire(vec![
            children("root", "document", &[]),
            children("a", "blockquote", &["b"]),
            children("b", "blockquote", &["a"]),
        ]),
        wire(vec![
            children("root", "document", &["a"]),
            children("a", "blockquote", &["b"]),
            children("b", "blockquote", &["a"]),
        ]),
        wire(vec![children("root", "paragraph", &[])]),
    ];
    for v in cases {
        assert_eq!(decode(&v).unwrap_err(), Error::InvalidInput, "{v}");
    }
}

#[test]
fn document_child_matrix_is_closed() {
    for kind in [
        "text",
        "list_item",
        "table_row",
        "table_cell",
        "task_item",
        "hard_break",
        "document",
    ] {
        let payload = match kind {
            "text" => json!({"text":"x","marks":[]}),
            "hard_break" => Value::Null,
            "table_cell" => json!({"children":["p"],"header":false}),
            "task_item" => json!({"children":["p"],"checked":false}),
            _ => json!({"children":["p"]}),
        };
        let v = wire(vec![
            children("root", "document", &["bad"]),
            node("bad", kind, payload),
            children("p", "paragraph", &[]),
        ]);
        assert!(decode(&v).is_err(), "{kind}");
    }
    for kind in [
        "bullet_list",
        "ordered_list",
        "task_list",
        "list_item",
        "task_item",
        "table",
        "table_row",
        "table_cell",
    ] {
        let payload = match kind {
            "ordered_list" => json!({"children":[],"start":1}),
            "task_item" => json!({"children":[],"checked":false}),
            "table_cell" => json!({"children":[],"header":false}),
            _ => json!({"children":[]}),
        };
        assert!(
            decode(&wire(vec![
                children("root", "document", &["empty"]),
                node("empty", kind, payload)
            ]))
            .is_err(),
            "{kind}"
        );
    }
}

#[test]
fn document_admits_all_block_inline_variants() {
    let v = wire(vec![
        children(
            "root",
            "document",
            &[
                "heading", "quote", "bullets", "ordered", "tasks", "code", "hr", "table",
            ],
        ),
        node(
            "heading",
            "heading",
            json!({"level":6,"children":["text","br","image","ref"]}),
        ),
        text("text", "a", json!([])),
        node("br", "hard_break", Value::Null),
        node(
            "image",
            "image",
            json!({"resource_key":"logo","alt":"Logo","caption":null}),
        ),
        node(
            "ref",
            "reference",
            json!({"reference_key":"ref","label":"Citation"}),
        ),
        children("quote", "blockquote", &["p1"]),
        children("p1", "paragraph", &[]),
        children("bullets", "bullet_list", &["li1"]),
        children("li1", "list_item", &["p2"]),
        children("p2", "paragraph", &[]),
        node(
            "ordered",
            "ordered_list",
            json!({"start":1000000,"children":["li2"]}),
        ),
        children("li2", "list_item", &["p3"]),
        children("p3", "paragraph", &[]),
        children("tasks", "task_list", &["task"]),
        node(
            "task",
            "task_item",
            json!({"checked":true,"children":["p4"]}),
        ),
        children("p4", "paragraph", &[]),
        node(
            "code",
            "code_block",
            json!({"text":"<script>inert</script>","language":"html"}),
        ),
        node("hr", "horizontal_rule", Value::Null),
        children("table", "table", &["row"]),
        children("row", "table_row", &["cell"]),
        node(
            "cell",
            "table_cell",
            json!({"header":true,"children":["p5"]}),
        ),
        children("p5", "paragraph", &[]),
    ]);
    assert!(decode(&v).is_ok());
}

#[test]
fn document_checks_exact_text_and_depth_boundaries() {
    assert!(decode(&simple(&"x".repeat(doc::MAX_TEXT_BYTES))).is_ok());
    assert_eq!(
        decode(&simple(&"x".repeat(doc::MAX_TEXT_BYTES + 1))).unwrap_err(),
        Error::LimitExceeded
    );
    for depth in [32, 33] {
        let mut nodes = vec![children("root", "document", &["q1"])];
        for i in 1..depth {
            nodes.push(if i == depth - 1 {
                children(&format!("q{i}"), "paragraph", &[])
            } else {
                children(&format!("q{i}"), "blockquote", &[&format!("q{}", i + 1)])
            });
        }
        assert_eq!(decode(&wire(nodes)).is_ok(), depth == 32);
    }
}

#[test]
fn document_large_flat_tree_preserves_special_limits() {
    for count in [10_000, 10_001] {
        let ids: Vec<_> = (1..count).map(|i| format!("p{i}")).collect();
        let mut nodes = vec![node("root", "document", json!({"children":ids}))];
        nodes.extend(ids.iter().map(|id| children(id, "paragraph", &[])));
        let result = decode(&wire(nodes));
        if count == 10_000 {
            assert_eq!(result.unwrap().node_count(), count);
        } else {
            assert_eq!(result.unwrap_err(), Error::LimitExceeded);
        }
    }
    let raw = " ".repeat(doc::MAX_WIRE_BYTES + 1);
    assert_eq!(
        doc::decode_wire(&raw, &NoLinks).unwrap_err(),
        Error::LimitExceeded
    );
}

struct Links;
impl LinkAdmission for Links {
    fn allows_external(&self, href: &str) -> bool {
        href == "https://example.test/approved"
    }
    fn allows_route(&self, name: &str, p: &BTreeMap<String, String>) -> bool {
        name == "item"
            && p == &BTreeMap::from([("a".into(), "one".into()), ("b".into(), "two".into())])
    }
}
#[test]
fn document_links_require_explicit_full_target_admission() {
    for href in [
        "javascript:alert(1)",
        "https://example.test/other",
        "https://example.test/approved",
    ] {
        let mut v = simple("link");
        v["nodes"][2]["content"]["value"]["marks"] =
            json!([{"tag":"link","value":{"tag":"External","value":{"href":href}}}]);
        assert_eq!(decode(&v).unwrap_err(), Error::LinkRejected);
        assert_eq!(
            doc::decode_wire(&v.to_string(), &Links).is_ok(),
            href.ends_with("/approved")
        );
    }
    let marks = json!([{"tag":"link","value":{"tag":"Route","value":{"name":"item","parameters":[{"name":"b","value":"two"},{"name":"a","value":"one"}]}}}]);
    let v = wire(vec![
        children("root", "document", &["p"]),
        children("p", "paragraph", &["a", "b"]),
        text("a", "1", marks.clone()),
        text("b", "2", marks),
    ]);
    let d = doc::decode_wire(&v.to_string(), &Links).unwrap();
    let again = doc::decode_wire(d.canonical(), &Links).unwrap();
    assert_eq!(d.canonical(), again.canonical());
    assert_eq!(d.accounting_bytes(), again.accounting_bytes());
    let value: Value = serde_json::from_str(d.canonical()).unwrap();
    assert_eq!(
        value["nodes"][2]["content"]["value"]["marks"][0]["value"]["value"]["parameters"][0]["name"],
        "a"
    );
}

#[test]
fn document_duplicate_marks_and_parameters_reject() {
    let mut v = simple("link");
    for marks in [
        json!([{"tag":"strong","value":null},{"tag":"strong","value":null}]),
        json!([{"tag":"link","value":{"tag":"Route","value":{"name":"item","parameters":[{"name":"a","value":"one"},{"name":"a","value":"one"}]}}}]),
    ] {
        v["nodes"][2]["content"]["value"]["marks"] = marks;
        assert_eq!(
            doc::decode_wire(&v.to_string(), &Links).unwrap_err(),
            Error::InvalidInput
        );
    }
}

#[test]
fn document_text_special_codec_checks_utf8_bytes_and_surrogates() {
    let s = "😀".repeat(doc::MAX_SOURCE_BYTES / 4);
    assert_eq!(doc::decode_text(&json!(s).to_string()).unwrap(), s);
    assert_eq!(
        doc::decode_text(&json!(format!("{s}x")).to_string()).unwrap_err(),
        Error::LimitExceeded
    );
    assert_eq!(
        doc::decode_text(r#""\ud800""#).unwrap_err(),
        Error::InvalidInput
    );
    assert_eq!(doc::decode_text("null").unwrap_err(), Error::InvalidInput);
}

#[test]
fn document_table_width_and_shape_reject() {
    let v = wire(vec![
        children("root", "document", &["t"]),
        children("t", "table", &["r1", "r2"]),
        children("r1", "table_row", &["c1"]),
        children("r2", "table_row", &["c2", "c3"]),
        node(
            "c1",
            "table_cell",
            json!({"header":false,"children":["p1"]}),
        ),
        node(
            "c2",
            "table_cell",
            json!({"header":false,"children":["p2"]}),
        ),
        node(
            "c3",
            "table_cell",
            json!({"header":false,"children":["p3"]}),
        ),
        children("p1", "paragraph", &[]),
        children("p2", "paragraph", &[]),
        children("p3", "paragraph", &[]),
    ]);
    assert_eq!(decode(&v).unwrap_err(), Error::InvalidInput);
}

#[test]
fn document_media_reference_count_boundary() {
    for count in [1000, 1001] {
        let ids: Vec<_> = (0..count).map(|i| format!("i{i}")).collect();
        let mut nodes = vec![
            children("root", "document", &["p"]),
            node("p", "paragraph", json!({"children":ids})),
        ];
        nodes.extend(ids.iter().enumerate().map(|(i, id)| {
            if i % 2 == 0 {
                node(
                    id,
                    "image",
                    json!({"resource_key":"k","alt":"a","caption":null}),
                )
            } else {
                node(id, "reference", json!({"reference_key":"k","label":"r"}))
            }
        }));
        assert_eq!(decode(&wire(nodes)).is_ok(), count == 1000);
    }
}

fn tables(count: usize, rows: usize, columns: usize) -> Value {
    let mut nodes = vec![];
    let mut roots = vec![];
    for t in 0..count {
        let table = format!("t{t}");
        roots.push(table.clone());
        let mut row_ids = vec![];
        for r in 0..rows {
            let row = format!("{table}r{r}");
            row_ids.push(row.clone());
            let mut cells = vec![];
            for c in 0..columns {
                let cell = format!("{row}c{c}");
                cells.push(cell.clone());
                let p = format!("{cell}p");
                nodes.push(node(
                    &cell,
                    "table_cell",
                    json!({"header":r==0,"children":[p]}),
                ));
                nodes.push(children(&p, "paragraph", &[]));
            }
            nodes.push(node(&row, "table_row", json!({"children":cells})));
        }
        nodes.push(node(&table, "table", json!({"children":row_ids})));
    }
    nodes.push(node("root", "document", json!({"children":roots})));
    wire(nodes)
}

#[test]
fn document_table_count_rows_and_columns_boundaries() {
    assert!(decode(&tables(32, 1, 1)).is_ok());
    assert_eq!(decode(&tables(33, 1, 1)).unwrap_err(), Error::LimitExceeded);
    assert!(decode(&tables(1, 100, 32)).is_ok());
    assert_eq!(
        decode(&tables(1, 101, 1)).unwrap_err(),
        Error::LimitExceeded
    );
    assert_eq!(decode(&tables(1, 1, 33)).unwrap_err(), Error::LimitExceeded);
}

#[test]
fn document_scalar_ranges_ids_and_keys_are_checked() {
    for (kind, good, payload) in [
        (
            "heading",
            json!({"level":1,"children":[]}),
            json!({"level":0,"children":[]}),
        ),
        (
            "heading",
            json!({"level":6,"children":[]}),
            json!({"level":7,"children":[]}),
        ),
        (
            "ordered_list",
            json!({"start":1000000,"children":["li"]}),
            json!({"start":1000001,"children":["li"]}),
        ),
        (
            "image",
            json!({"resource_key":"x".repeat(128),"alt":"","caption":null}),
            json!({"resource_key":"x".repeat(129),"alt":"","caption":null}),
        ),
        (
            "reference",
            json!({"reference_key":"k","label":"x".repeat(512)}),
            json!({"reference_key":"k","label":"x".repeat(513)}),
        ),
        (
            "code_block",
            json!({"text":"x","language":"x".repeat(32)}),
            json!({"text":"x","language":"x".repeat(33)}),
        ),
    ] {
        let mut nodes = vec![node("target", kind, good)];
        if matches!(kind, "image" | "reference") {
            nodes.extend([
                children("root", "document", &["p"]),
                children("p", "paragraph", &["target"]),
            ]);
        } else {
            nodes.push(children("root", "document", &["target"]));
            if kind == "ordered_list" {
                nodes.extend([
                    children("li", "list_item", &["p"]),
                    children("p", "paragraph", &[]),
                ]);
            }
        }
        let mut v = wire(nodes);
        assert!(decode(&v).is_ok(), "valid {kind}");
        v["nodes"][0]["content"]["value"] = payload;
        assert!(decode(&v).is_err(), "{kind}");
    }
    let mut v = simple("x");
    v["nodes"][2]["id"] = json!("a".repeat(65));
    assert_eq!(decode(&v).unwrap_err(), Error::LimitExceeded);
    let v = json!({"version":1,"root":"_n0","nodes":[children("_n0","document",&[])]});
    let d = decode(&v).unwrap();
    assert!(d.canonical().contains("\"id\":\"_n1\""));
}

#[test]
fn document_empty_blockquote_and_integral_json_spellings() {
    assert!(
        decode(&wire(vec![
            children("root", "document", &["q"]),
            children("q", "blockquote", &[])
        ]))
        .is_ok()
    );
    for number in [
        "1",
        "1.0",
        "1e0",
        "0.1e1",
        "1000e-3",
        "0.000001e6",
        "1.00000000000000000000000000",
    ] {
        let v = wire(vec![
            children("root", "document", &["heading", "list"]),
            node("heading", "heading", json!({"level":1,"children":[]})),
            node("list", "ordered_list", json!({"start":1,"children":["li"]})),
            children("li", "list_item", &["p"]),
            children("p", "paragraph", &[]),
        ]);
        let raw = v
            .to_string()
            .replace("\"version\":1", &format!("\"version\":{number}"))
            .replace("\"level\":1", &format!("\"level\":{number}"))
            .replace("\"start\":1", &format!("\"start\":{number}"));
        let normalized = doc::decode_wire(&raw, &NoLinks).unwrap();
        assert_eq!(
            normalized.canonical(),
            decode(&v).unwrap().canonical(),
            "{number}"
        );
    }
    for number in [
        "0",
        "-1",
        "1.000000000000000000001",
        "0.9999999999999999999999",
        "1e99999999999999999999",
        "1e-99999999999999999",
    ] {
        let raw = wire(vec![children("root", "document", &[])])
            .to_string()
            .replace("\"version\":1", &format!("\"version\":{number}"));
        assert_eq!(
            doc::decode_wire(&raw, &NoLinks).unwrap_err(),
            Error::InvalidInput,
            "{number}"
        );
    }
}

#[test]
fn document_empty_media_keys_remain_inert_values() {
    let v = wire(vec![
        children("root", "document", &["p"]),
        children("p", "paragraph", &["image", "reference"]),
        node(
            "image",
            "image",
            json!({"resource_key":"","alt":"Unavailable image","caption":null}),
        ),
        node(
            "reference",
            "reference",
            json!({"reference_key":"","label":"Unresolved reference"}),
        ),
    ]);
    let d = decode(&v).unwrap();
    assert_eq!(d.canonical(), v.to_string());
    assert_eq!(d.node_count(), 4);
    assert_eq!(doc::decode_wire(d.canonical(), &NoLinks).unwrap(), d);
}

#[test]
fn document_accounting_is_independently_calculated() {
    let d = decode(&simple("😀")).unwrap();
    assert_eq!(d.accounting_bytes(), 4 * 2 + 256 * 3 + 64 * 2);
    let href = "https://example.test/approved";
    let marks = json!([{"tag":"link","value":{"tag":"External","value":{"href":href}}}]);
    let v = wire(vec![
        children("root", "document", &["p"]),
        children("p", "paragraph", &["a", "b"]),
        text("a", "😀", marks.clone()),
        text("b", "😀", marks),
    ]);
    let d = doc::decode_wire(&v.to_string(), &Links).unwrap();
    assert_eq!(
        d.accounting_bytes(),
        4 * (4 + href.len()) + 256 * 3 + 64 * 2
    );
    let d = decode(&simple(&"\0".repeat(1000))).unwrap();
    assert!(d.canonical().len() > 4 * 1000 + 256 * 3 + 64 * 2);
    assert_eq!(d.accounting_bytes(), d.canonical().len());
}

#[test]
fn document_aggregate_text_includes_all_payload_fields() {
    let href = "https://example.test/approved";
    let marks = json!([{"tag":"link","value":{"tag":"External","value":{"href":href}}}]);
    let fixed = "image-key".len()
        + "alt".len()
        + "caption".len()
        + "ref-key".len()
        + "label".len()
        + "code".len()
        + "lang".len()
        + href.len();
    for extra in [0, 1] {
        let v = wire(vec![
            children("root", "document", &["p", "code"]),
            children("p", "paragraph", &["text", "image", "reference"]),
            text(
                "text",
                &"x".repeat(doc::MAX_TEXT_BYTES - fixed + extra),
                marks.clone(),
            ),
            node(
                "image",
                "image",
                json!({"resource_key":"image-key","alt":"alt","caption":"caption"}),
            ),
            node(
                "reference",
                "reference",
                json!({"reference_key":"ref-key","label":"label"}),
            ),
            node(
                "code",
                "code_block",
                json!({"text":"code","language":"lang"}),
            ),
        ]);
        assert_eq!(doc::decode_wire(&v.to_string(), &Links).is_ok(), extra == 0);
    }
}

#[test]
fn document_exact_canonical_frame_boundary() {
    let ids: Vec<_> = (0..9998).map(|i| format!("t{i:063}")).collect();
    let mut nodes = vec![
        children("root", "document", &["p"]),
        node("p", "paragraph", json!({"children":ids})),
    ];
    nodes.extend(ids.iter().enumerate().map(|(i, id)| {
        text(
            id,
            "",
            if i % 2 == 0 {
                json!([])
            } else {
                json!([{"tag":"strong","value":null}])
            },
        )
    }));
    let mut v = wire(nodes);
    let mut remaining = doc::MAX_WIRE_BYTES - v.to_string().len();
    let mut bytes = 0;
    for n in v["nodes"].as_array_mut().unwrap().iter_mut().skip(2) {
        let controls = (remaining / 6).min(39);
        remaining -= controls * 6;
        let ascii = if remaining < 6 { remaining } else { 0 };
        remaining -= ascii;
        n["content"]["value"]["text"] =
            json!(format!("{}{}", "\0".repeat(controls), "x".repeat(ascii)));
        bytes += controls + ascii;
    }
    assert_eq!(remaining, 0);
    assert!(bytes <= doc::MAX_TEXT_BYTES);
    let raw = v.to_string();
    assert_eq!(raw.len(), doc::MAX_WIRE_BYTES);
    let d = doc::decode_wire(&raw, &NoLinks).unwrap();
    assert_eq!(d.canonical().len(), doc::MAX_WIRE_BYTES);
    if let Value::String(s) = &mut v["nodes"][2]["content"]["value"]["text"] {
        s.push('x');
    }
    assert_eq!(v.to_string().len(), doc::MAX_WIRE_BYTES + 1);
    assert_eq!(decode(&v).unwrap_err(), Error::LimitExceeded);
}

fn branch(id: &str, kind: &str, child: &str) -> Value {
    let mut payload = json!({"children":[child]});
    match kind {
        "heading" => payload["level"] = json!(1),
        "ordered_list" => payload["start"] = json!(1),
        "task_item" => payload["checked"] = json!(false),
        "table_cell" => payload["header"] = json!(false),
        _ => (),
    }
    node(id, kind, payload)
}
fn minimal(kind: &str, id: &str) -> Vec<Value> {
    let required = match kind {
        "bullet_list" | "ordered_list" => Some("list_item"),
        "task_list" => Some("task_item"),
        "list_item" | "task_item" | "table_cell" => Some("paragraph"),
        "table" => Some("table_row"),
        "table_row" => Some("table_cell"),
        _ => None,
    };
    if let Some(required) = required {
        let child = format!("{id}x");
        let mut result = vec![branch(id, kind, &child)];
        result.extend(minimal(required, &child));
        return result;
    }
    vec![match kind {
        "document" | "paragraph" | "blockquote" => children(id, kind, &[]),
        "heading" => node(id, kind, json!({"level":1,"children":[]})),
        "code_block" => node(id, kind, json!({"text":"code","language":null})),
        "text" => text(id, "x", json!([])),
        "image" => node(
            id,
            kind,
            json!({"resource_key":"k","alt":"alt","caption":null}),
        ),
        "reference" => node(id, kind, json!({"reference_key":"k","label":"label"})),
        "hard_break" | "horizontal_rule" => node(id, kind, Value::Null),
        _ => unreachable!(),
    }]
}

#[test]
fn document_full_child_matrix_uses_otherwise_valid_subtrees() {
    let blocks = [
        "paragraph",
        "heading",
        "blockquote",
        "bullet_list",
        "ordered_list",
        "task_list",
        "code_block",
        "horizontal_rule",
        "table",
    ];
    let inline = ["text", "hard_break", "image", "reference"];
    let all = [
        "document",
        "paragraph",
        "heading",
        "blockquote",
        "bullet_list",
        "ordered_list",
        "task_list",
        "list_item",
        "task_item",
        "code_block",
        "horizontal_rule",
        "table",
        "table_row",
        "table_cell",
        "text",
        "hard_break",
        "image",
        "reference",
    ];
    let rows: [(&str, &[&str]); 12] = [
        ("document", &blocks),
        ("blockquote", &blocks),
        ("list_item", &blocks),
        ("task_item", &blocks),
        ("paragraph", &inline),
        ("heading", &inline),
        ("bullet_list", &["list_item"]),
        ("ordered_list", &["list_item"]),
        ("task_list", &["task_item"]),
        ("table", &["table_row"]),
        ("table_row", &["table_cell"]),
        ("table_cell", &["paragraph"]),
    ];
    for (parent, allowed) in rows {
        for child in all {
            let ancestors: Vec<&str> = match parent {
                "document" => vec![],
                "list_item" => vec!["document", "bullet_list"],
                "task_item" => vec!["document", "task_list"],
                "table_row" => vec!["document", "table"],
                "table_cell" => vec!["document", "table", "table_row"],
                _ => vec!["document"],
            };
            let mut nodes = vec![];
            for (i, kind) in ancestors.iter().enumerate() {
                let id = if i == 0 {
                    "root".into()
                } else {
                    format!("a{i}")
                };
                nodes.push(branch(&id, kind, &format!("a{}", i + 1)));
            }
            let parent_id = if ancestors.is_empty() {
                "root".into()
            } else {
                format!("a{}", ancestors.len())
            };
            nodes.push(branch(&parent_id, parent, "c"));
            nodes.extend(minimal(child, "c"));
            assert_eq!(
                decode(&wire(nodes)).is_ok(),
                allowed.contains(&child),
                "{parent} -> {child}"
            );
        }
    }
}

#[test]
fn document_many_adjacent_text_nodes_merge_without_changing_charge() {
    let ids: Vec<_> = (0..9998).map(|i| format!("t{i}")).collect();
    let mut nodes = vec![
        children("root", "document", &["p"]),
        node("p", "paragraph", json!({"children":ids})),
    ];
    nodes.extend(ids.iter().map(|id| text(id, "😀", json!([]))));
    let d = decode(&wire(nodes)).unwrap();
    assert_eq!(d.node_count(), 3);
    let again = doc::decode_wire(d.canonical(), &NoLinks).unwrap();
    assert_eq!(d.canonical(), again.canonical());
    assert_eq!(d.accounting_bytes(), again.accounting_bytes());
}

#[test]
fn document_special_codec_does_not_expand_ordinary_wire_limits() {
    use wodget::{ast::Type, values::wire};
    let p = wodget::parser::parse(include_str!("../examples/p1-values.wodget")).unwrap();
    assert!(wire::decode(&p, &Type::Text, &json!("x".repeat(4096)).to_string()).is_ok());
    assert!(wire::decode(&p, &Type::Text, &json!("x".repeat(4097)).to_string()).is_err());
    assert!(
        wire::decode(
            &p,
            &Type::List(Box::new(Type::Number)),
            &json!(vec![0; 1000]).to_string()
        )
        .is_ok()
    );
    assert!(
        wire::decode(
            &p,
            &Type::List(Box::new(Type::Number)),
            &json!(vec![0; 1001]).to_string()
        )
        .is_err()
    );
    assert!(wire::decode(&p, &Type::Text, &" ".repeat(wire::MAX_BYTES + 1)).is_err());
}
