use actor_wasm_runtime::{
    actor_capabilities_flags, actor_dispose, actor_hydrate, actor_hydrate_prepare, actor_input_ptr,
    actor_load_program, actor_mount_ssr, actor_output_len, actor_output_ptr, actor_set_ssr_context,
    ir_bin::{
        Action, Actor, BIND_ELEMENT, BIND_EMPTY_TEXT, BIND_SVG, BIND_TEXT, BinaryOp,
        CAP_DOC_ENGINE, CAP_HYDRATE, CAP_ISOLATED_BIND, CAP_NEEDS_WIR, CAP_SSR_HTML, CONC_DROP,
        ERR_BAD_MAGIC, ERR_INVALID_TAG, ERR_TRAILING_BYTES, ERR_TRUNCATED, ERR_UNINITIALIZED,
        EffectIntent, EventBinding, EventInput, EventPayload, Expr, FieldBinding, LIFE_ACTOR, Node,
        OP_QUERY, OperationSpec, PatchOp, Program, PropValue, Resource, SsrActorExternalOp,
        SsrChunk, SsrContext, SsrRouteOp, Stmt, StyleParam, TelemetryStats, TypeSpec,
        decode_response_frame, decode_ssr_context, decode_ssr_frame, decode_ssr_frame_with_profile,
        encode::{
            encode_deliver_error, encode_deliver_response, encode_deliver_tagged_response,
            encode_event_input, encode_program, encode_response_frame, encode_ssr_context,
            encode_ssr_frame,
        },
    },
    runtime::Runtime,
    ssr::{format_route_url, is_void_element, join_base_path, validate_external_url},
    value::{Value, ValueProfile},
};
use std::collections::BTreeMap;

fn lit_str(s: &str) -> Expr {
    Expr::Literal(Value::Text(s.to_owned()))
}

fn lit_num(n: f64) -> Expr {
    Expr::Literal(Value::Num(n))
}

fn lit_bool(b: bool) -> Expr {
    Expr::Literal(Value::Bool(b))
}

fn state_expr(index: u32, name: &str) -> Expr {
    Expr::SrcState {
        scope: None,
        index,
        name: name.to_owned(),
    }
}

fn empty_actor(name: &str) -> Actor {
    Actor {
        name: name.to_owned(),
        reads: vec![],
        uses: vec![],
        state: vec![],
        scope_fields: vec![],
        derived: vec![],
        resources: vec![],
        resource_order: vec![],
        interactions: vec![],
        actions: vec![],
        view: vec![],
        headless: false,
        surfaces: vec![],
    }
}

fn elem(tag: &str, children: Vec<Node>) -> Node {
    Node::Element {
        tag: tag.to_owned(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children,
    }
}

fn load_runtime(program: &Program, ctx: Option<&SsrContext>) -> Runtime {
    let mut rt = Runtime::new();
    if let Some(c) = ctx {
        let encoded = encode_ssr_context(c);
        let len = rt.set_input_bytes(&encoded).expect("set ssr ctx input");
        assert_eq!(rt.set_ssr_context_from_input(len), 0);
    }
    let bytes = encode_program(program);
    let len = rt.set_input_bytes(&bytes).expect("set program input");
    assert_eq!(rt.load_program_from_input(len), program.actors.len() as i32);
    rt
}

// Minimal deterministic HTML5 fragment parser used as a browser-DOM oracle to
// verify that every `OP_BIND_NODE` `child_index` and `kind` matches the exact
// parsed `childNodes` produced from `SSR-HTML-v1`.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ParsedDom {
    Element {
        tag: String,
        children: Vec<ParsedDom>,
    },
    Text(String),
    Comment(String),
}

fn decode_html_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("&amp;") {
            out.push('&');
            rest = after;
        } else if let Some(after) = rest.strip_prefix("&lt;") {
            out.push('<');
            rest = after;
        } else if let Some(after) = rest.strip_prefix("&gt;") {
            out.push('>');
            rest = after;
        } else if let Some(after) = rest.strip_prefix("&#13;") {
            out.push('\r');
            rest = after;
        } else if let Some(after) = rest.strip_prefix("&quot;") {
            out.push('"');
            rest = after;
        } else if let Some(after) = rest.strip_prefix("&#39;") {
            out.push('\'');
            rest = after;
        } else {
            let ch = rest.chars().next().unwrap();
            out.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    out
}

fn parse_html_fragment(html: &str) -> Vec<ParsedDom> {
    let mut pos = 0usize;
    parse_html_children(html, &mut pos, None)
}

fn parse_html_children(html: &str, pos: &mut usize, stop_tag: Option<&str>) -> Vec<ParsedDom> {
    let bytes = html.as_bytes();
    let mut out = Vec::new();
    let mut strip_first_pre_lf = stop_tag.is_some_and(|t| t.eq_ignore_ascii_case("pre"));
    while *pos < bytes.len() {
        if html[*pos..].starts_with("<!--") {
            strip_first_pre_lf = false;
            let start = *pos + 4;
            let end_rel = html[start..]
                .find("-->")
                .expect("unclosed HTML comment in SSR output");
            let body = html[start..start + end_rel].to_owned();
            *pos = start + end_rel + 3;
            out.push(ParsedDom::Comment(body));
            continue;
        }
        if html[*pos..].starts_with("</") {
            let start = *pos + 2;
            let end_rel = html[start..]
                .find('>')
                .expect("unclosed closing tag in SSR output");
            let close_tag = html[start..start + end_rel].trim();
            assert!(
                stop_tag.is_some_and(|st| st.eq_ignore_ascii_case(close_tag)),
                "mismatched closing tag </{close_tag}> while expecting </{stop_tag:?}>"
            );
            *pos = start + end_rel + 1;
            return out;
        }
        if bytes[*pos] == b'<' {
            strip_first_pre_lf = false;
            let start = *pos + 1;
            let mut cursor = start;
            while cursor < bytes.len() && !matches!(bytes[cursor], b' ' | b'>' | b'/' | b'\t') {
                cursor += 1;
            }
            let tag = html[start..cursor].to_owned();
            // Advance past attributes (respecting double-quoted strings).
            let mut in_quote = false;
            while cursor < bytes.len() {
                let b = bytes[cursor];
                if b == b'"' {
                    in_quote = !in_quote;
                } else if b == b'>' && !in_quote {
                    cursor += 1;
                    break;
                }
                cursor += 1;
            }
            *pos = cursor;
            let children = if is_void_element(&tag) {
                Vec::new()
            } else if tag.eq_ignore_ascii_case("textarea") {
                // HTML5 RCDATA: scan raw until case-insensitive `</textarea>`,
                // strip at most one leading LF, and decode entities.
                let close_marker = "</textarea>";
                let lower_tail = html[*pos..].to_ascii_lowercase();
                let end_rel = lower_tail
                    .find(close_marker)
                    .expect("unclosed <textarea> in SSR output");
                let mut raw = &html[*pos..*pos + end_rel];
                *pos += end_rel + close_marker.len();
                if let Some(stripped) = raw.strip_prefix('\n') {
                    raw = stripped;
                }
                let decoded = decode_html_text(raw);
                if decoded.is_empty() {
                    Vec::new()
                } else {
                    vec![ParsedDom::Text(decoded)]
                }
            } else {
                parse_html_children(html, pos, Some(&tag))
            };
            out.push(ParsedDom::Element { tag, children });
            continue;
        }
        // Text run until next `<`.
        let start = *pos;
        while *pos < bytes.len() && bytes[*pos] != b'<' {
            *pos += 1;
        }
        let mut raw = &html[start..*pos];
        if strip_first_pre_lf {
            strip_first_pre_lf = false;
            if let Some(stripped) = raw.strip_prefix('\n') {
                raw = stripped;
            }
        }
        out.push(ParsedDom::Text(decode_html_text(raw)));
    }
    assert!(
        stop_tag.is_none(),
        "EOF reached before closing tag </{stop_tag:?}>"
    );
    out
}

/// Simulates `dom-shell.mjs` `OP_BIND_ROOT` and `OP_BIND_NODE` cursor binding
/// against the parsed SSR DOM tree, asserting 1:1 structural parity!
fn verify_hydration_binds_against_html(actor_htmls: &[(u32, &str, &str)], patches: &[PatchOp]) {
    // Store each node's children in a flat node table keyed by node_id.
    let mut dom_tree: BTreeMap<u32, ParsedDom> = BTreeMap::new();
    let mut root_lookup: BTreeMap<u32, (&str, Vec<ParsedDom>)> = BTreeMap::new();
    for &(actor_idx, name, html) in actor_htmls {
        root_lookup.insert(actor_idx, (name, parse_html_fragment(html)));
    }

    for patch in patches {
        match patch {
            PatchOp::BindRoot {
                root_id,
                actor_idx,
                actor_name,
                expected_child_count,
            } => {
                let (expected_name, children) = root_lookup
                    .get(actor_idx)
                    .unwrap_or_else(|| panic!("missing root for actor_idx={actor_idx}"));
                assert_eq!(actor_name, expected_name);
                assert_eq!(
                    children.len(),
                    *expected_child_count as usize,
                    "root child count mismatch for actor_idx={actor_idx} ({actor_name})"
                );
                dom_tree.insert(
                    *root_id,
                    ParsedDom::Element {
                        tag: "div".to_owned(),
                        children: children.clone(),
                    },
                );
            }
            PatchOp::BindNode {
                node_id,
                parent_id,
                child_index,
                kind,
                tag,
                expected_child_count,
            } => {
                let parent = dom_tree
                    .get_mut(parent_id)
                    .unwrap_or_else(|| panic!("missing parent_id={parent_id}"));
                let ParsedDom::Element { children, .. } = parent else {
                    panic!("parent_id={parent_id} is not an Element");
                };
                let idx = *child_index as usize;
                let children_len = children.len();
                let child = children.get_mut(idx).unwrap_or_else(|| {
                    panic!(
                        "child_index={idx} out of bounds (len={children_len}) for parent_id={parent_id}, kind={kind}, tag={tag}",
                    )
                });
                match *kind {
                    BIND_EMPTY_TEXT => {
                        assert!(tag.is_empty());
                        assert_eq!(*expected_child_count, 0);
                        assert_eq!(
                            child,
                            &ParsedDom::Comment("wte".to_owned()),
                            "expected <!--wte--> at parent={parent_id}[{idx}]"
                        );
                        *child = ParsedDom::Text(String::new());
                        let bound = child.clone();
                        dom_tree.insert(*node_id, bound);
                    }
                    BIND_TEXT => {
                        assert_eq!(*expected_child_count, 0);
                        match child {
                            ParsedDom::Text(actual) => {
                                assert_eq!(
                                    actual, tag,
                                    "text node value mismatch at parent={parent_id}[{idx}]"
                                );
                            }
                            other => {
                                panic!(
                                    "expected Text node at parent={parent_id}[{idx}], got {other:?}"
                                );
                            }
                        }
                        let bound = child.clone();
                        dom_tree.insert(*node_id, bound);
                    }
                    BIND_ELEMENT | BIND_SVG => {
                        match child {
                            ParsedDom::Element {
                                tag: dom_tag,
                                children: dom_children,
                            } => {
                                assert!(
                                    dom_tag.eq_ignore_ascii_case(tag),
                                    "tag mismatch at parent={parent_id}[{idx}]: expected {tag}, got {dom_tag}"
                                );
                                if *expected_child_count != u32::MAX {
                                    assert_eq!(
                                        dom_children.len(),
                                        *expected_child_count as usize,
                                        "child count mismatch for <{tag}> at parent={parent_id}[{idx}]"
                                    );
                                }
                            }
                            other => {
                                panic!(
                                    "expected Element <{tag}> at parent={parent_id}[{idx}], got {other:?}"
                                );
                            }
                        }
                        let bound = child.clone();
                        dom_tree.insert(*node_id, bound);
                    }
                    other => panic!("unexpected bind kind {other}"),
                }
            }
            PatchOp::CreateElement { .. }
            | PatchOp::CreateText { .. }
            | PatchOp::InsertChild { .. }
            | PatchOp::MountRoot { .. }
            | PatchOp::MountSlotRoot { .. } => {
                panic!("hydration frame must not emit DOM creation/insertion op: {patch:?}");
            }
            _ => {}
        }
    }
}

#[test]
fn capabilities_and_wire_codecs_roundtrip_and_reject_malformed() {
    let base_caps = CAP_NEEDS_WIR | CAP_SSR_HTML | CAP_HYDRATE | CAP_ISOLATED_BIND;
    #[cfg(feature = "doc-engine")]
    {
        assert_eq!(actor_capabilities_flags(), base_caps | CAP_DOC_ENGINE);
        assert_eq!(actor_capabilities_flags(), 0b11111);
    }
    #[cfg(not(feature = "doc-engine"))]
    {
        let _ = CAP_DOC_ENGINE;
        assert_eq!(actor_capabilities_flags(), base_caps);
        assert_eq!(actor_capabilities_flags(), 0b10111);
    }

    // SsrContext roundtrip.
    let ctx = SsrContext {
        base_path: "/app/".to_owned(),
        profile: "web-uix-1".to_owned(),
        assets: vec![
            ("logo".to_owned(), "assets/logo.svg".to_owned()),
            ("hero".to_owned(), "./img/hero.png".to_owned()),
        ],
        route_ops: vec![SsrRouteOp {
            op_name: "nav".to_owned(),
            cfg_json: r#"{"routes":{"Detail":{"path":"/items/:id","query":{"tab":"tab"}}}}"#
                .to_owned(),
        }],
        actor_external_ops: vec![
            vec![SsrActorExternalOp {
                op_name: "open_docs".to_owned(),
                allowed_hosts: vec!["docs.example.com".to_owned()],
            }],
            vec![],
        ],
        actor_route_ops: Vec::new(),
    };
    let encoded_ctx = encode_ssr_context(&ctx);
    assert_eq!(decode_ssr_context(&encoded_ctx), Ok(ctx.clone()));
    assert_eq!(
        decode_ssr_context(&encoded_ctx[..encoded_ctx.len() - 1]),
        Err(ERR_TRUNCATED)
    );
    let mut trailing_ctx = encoded_ctx.clone();
    trailing_ctx.push(0);
    assert_eq!(decode_ssr_context(&trailing_ctx), Err(ERR_TRAILING_BYTES));

    // WSRM roundtrip.
    let chunks = vec![
        SsrChunk {
            actor_idx: 0,
            slot_id: "a0".to_owned(),
            actor_name: "shell".to_owned(),
            html: "<p>Hello</p>".to_owned(),
        },
        SsrChunk {
            actor_idx: 1,
            slot_id: "a1".to_owned(),
            actor_name: "sidebar".to_owned(),
            html: "<!--wte-->".to_owned(),
        },
    ];
    let effects = vec![
        EffectIntent::Fetch {
            effect_id: 1,
            actor_idx: 0,
            op_kind: OP_QUERY,
            operation: "items.list".to_owned(),
            body_json: "{}".to_owned(),
        },
        EffectIntent::Cancel { effect_id: 2 },
        EffectIntent::Timer {
            effect_id: 3,
            delay_ms: 250,
        },
    ];
    let telemetry = TelemetryStats {
        vdom_nodes_live: 12,
        patches_emitted: 0,
        effects_emitted: 3,
        active_effects: 1,
        actions_total: 2,
        renders_total: 4,
        state_commits_total: 5,
    };
    let encoded_wsrm = encode_ssr_frame(&chunks, &effects, telemetry);
    let decoded_wsrm = decode_ssr_frame(&encoded_wsrm).expect("decode WSRM");
    assert_eq!(decoded_wsrm.chunks, chunks);
    assert_eq!(decoded_wsrm.effects, effects);
    assert_eq!(decoded_wsrm.telemetry, telemetry);
    assert_eq!(
        decode_ssr_frame(b"WFRM\x00\x00\x00\x00"),
        Err(ERR_BAD_MAGIC)
    );
    assert_eq!(
        decode_ssr_frame(&encoded_wsrm[..encoded_wsrm.len() - 4]),
        Err(ERR_TRUNCATED)
    );
    let mut trailing_wsrm = encoded_wsrm.clone();
    trailing_wsrm.push(1);
    assert_eq!(decode_ssr_frame(&trailing_wsrm), Err(ERR_TRAILING_BYTES));

    // OP_BIND_ROOT / OP_BIND_NODE roundtrip & invalid kind rejection.
    let bind_patches = vec![
        PatchOp::BindRoot {
            root_id: 1,
            actor_idx: 0,
            actor_name: "main".to_owned(),
            expected_child_count: 1,
        },
        PatchOp::BindNode {
            node_id: 1024,
            parent_id: 1,
            child_index: 0,
            kind: BIND_ELEMENT,
            tag: "div".to_owned(),
            expected_child_count: 3,
        },
        PatchOp::BindNode {
            node_id: 1025,
            parent_id: 1024,
            child_index: 0,
            kind: BIND_SVG,
            tag: "svg".to_owned(),
            expected_child_count: 0,
        },
        PatchOp::BindNode {
            node_id: 1026,
            parent_id: 1024,
            child_index: 1,
            kind: BIND_TEXT,
            tag: "hello".to_owned(),
            expected_child_count: 0,
        },
        PatchOp::BindNode {
            node_id: 1027,
            parent_id: 1024,
            child_index: 2,
            kind: BIND_EMPTY_TEXT,
            tag: String::new(),
            expected_child_count: 0,
        },
    ];
    let encoded_wfrm = encode_response_frame(&bind_patches, &[], telemetry);
    let decoded_wfrm = decode_response_frame(&encoded_wfrm).expect("decode WFRM with bind ops");
    assert_eq!(decoded_wfrm.patches, bind_patches);

    let bad_bind = vec![PatchOp::BindNode {
        node_id: 1024,
        parent_id: 1,
        child_index: 0,
        kind: 9,
        tag: "div".to_owned(),
        expected_child_count: 0,
    }];
    let encoded_bad = encode_response_frame(&bad_bind, &[], telemetry);
    assert_eq!(decode_response_frame(&encoded_bad), Err(ERR_INVALID_TAG));
}

#[test]
fn ssr_html_escaping_void_svg_controls_and_markers() {
    let mut actor = empty_actor("controls");
    actor.view = vec![
        // Escaping in text & attributes.
        Node::Element {
            tag: "p".to_owned(),
            attributes: vec![("title".to_owned(), r#"a&b <"quoted"> 'single'"#.to_owned())],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![Node::Text {
                value: lit_str("<script>alert('xss') & done</script>"),
            }],
        },
        // Adjacent non-empty text, empty text, and text across Fragment/If boundaries.
        Node::Element {
            tag: "div".to_owned(),
            attributes: vec![("class".to_owned(), "markers".to_owned())],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![
                Node::Text { value: lit_str("") },
                Node::Text {
                    value: lit_str("Hello"),
                },
                Node::Fragment {
                    children: vec![Node::Text {
                        value: lit_str("World"),
                    }],
                },
                Node::If {
                    condition: lit_bool(true),
                    yes: vec![
                        Node::Text {
                            value: lit_str("!"),
                        },
                        Node::Text { value: lit_str("") },
                    ],
                    no: vec![],
                },
                elem("br", vec![]),
                Node::Text {
                    value: lit_str("After"),
                },
            ],
        },
        // SVG preservation (exact tag & attr case, normal close tags).
        Node::Element {
            tag: "svg".to_owned(),
            attributes: vec![
                ("viewBox".to_owned(), "0 0 24 24".to_owned()),
                ("preserveAspectRatio".to_owned(), "xMidYMid meet".to_owned()),
            ],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![
                Node::Element {
                    tag: "linearGradient".to_owned(),
                    attributes: vec![("id".to_owned(), "grad".to_owned())],
                    binding: None,
                    events: vec![],
                    dynamic: vec![],
                    children: vec![],
                },
                Node::Element {
                    tag: "path".to_owned(),
                    attributes: vec![("d".to_owned(), "M0 0 L10 10".to_owned())],
                    binding: None,
                    events: vec![],
                    dynamic: vec![],
                    children: vec![],
                },
            ],
        },
        // Form under web-uix-1 -> novalidate; buttons -> default type="button" vs explicit submit.
        Node::Element {
            tag: "form".to_owned(),
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![
                Node::Element {
                    tag: "input".to_owned(),
                    attributes: vec![
                        ("type".to_owned(), "text".to_owned()),
                        (
                            "native:range".to_owned(),
                            r#"{"min":"0","step":"1","scale":0,"last":10}"#.to_owned(),
                        ),
                    ],
                    binding: None,
                    events: vec![],
                    dynamic: vec![
                        ("value".to_owned(), lit_str("a\"b<c")),
                        ("disabled".to_owned(), lit_bool(true)),
                        ("readonly".to_owned(), lit_bool(true)),
                        ("required".to_owned(), lit_bool(true)),
                        ("hidden".to_owned(), lit_bool(false)),
                    ],
                    children: vec![],
                },
                Node::Element {
                    tag: "textarea".to_owned(),
                    attributes: vec![],
                    binding: None,
                    events: vec![],
                    dynamic: vec![("value".to_owned(), lit_str("line1 <tag> & line2"))],
                    children: vec![],
                },
                // Single select
                Node::Element {
                    tag: "select".to_owned(),
                    attributes: vec![("name".to_owned(), "single".to_owned())],
                    binding: None,
                    events: vec![],
                    dynamic: vec![("value".to_owned(), lit_str("b"))],
                    children: vec![
                        Node::Element {
                            tag: "option".to_owned(),
                            attributes: vec![("value".to_owned(), "a".to_owned())],
                            binding: None,
                            events: vec![],
                            dynamic: vec![],
                            children: vec![Node::Text {
                                value: lit_str("Alpha"),
                            }],
                        },
                        Node::Element {
                            tag: "option".to_owned(),
                            attributes: vec![("value".to_owned(), "b".to_owned())],
                            binding: None,
                            events: vec![],
                            dynamic: vec![],
                            children: vec![Node::Text {
                                value: lit_str("Beta"),
                            }],
                        },
                    ],
                },
                // Multi select with JSON array value
                Node::Element {
                    tag: "select".to_owned(),
                    attributes: vec![
                        ("name".to_owned(), "multi".to_owned()),
                        ("multiple".to_owned(), "true".to_owned()),
                    ],
                    binding: None,
                    events: vec![],
                    dynamic: vec![("value".to_owned(), lit_str(r#"["x","z"]"#))],
                    children: vec![
                        Node::Element {
                            tag: "option".to_owned(),
                            attributes: vec![("value".to_owned(), "x".to_owned())],
                            binding: None,
                            events: vec![],
                            dynamic: vec![],
                            children: vec![Node::Text {
                                value: lit_str("X"),
                            }],
                        },
                        Node::Element {
                            tag: "option".to_owned(),
                            attributes: vec![("value".to_owned(), "y".to_owned())],
                            binding: None,
                            events: vec![],
                            dynamic: vec![],
                            children: vec![Node::Text {
                                value: lit_str("Y"),
                            }],
                        },
                        Node::Element {
                            tag: "option".to_owned(),
                            attributes: vec![("value".to_owned(), "z".to_owned())],
                            binding: None,
                            events: vec![],
                            dynamic: vec![],
                            children: vec![Node::Text {
                                value: lit_str("Z"),
                            }],
                        },
                    ],
                },
                // Details open prop
                Node::Element {
                    tag: "details".to_owned(),
                    attributes: vec![],
                    binding: None,
                    events: vec![],
                    dynamic: vec![("open".to_owned(), lit_bool(true))],
                    children: vec![elem(
                        "summary",
                        vec![Node::Text {
                            value: lit_str("More"),
                        }],
                    )],
                },
                elem(
                    "button",
                    vec![Node::Text {
                        value: lit_str("Click"),
                    }],
                ),
                Node::Element {
                    tag: "button".to_owned(),
                    attributes: vec![("type".to_owned(), "submit".to_owned())],
                    binding: None,
                    events: vec![],
                    dynamic: vec![],
                    children: vec![Node::Text {
                        value: lit_str("Save"),
                    }],
                },
            ],
        },
    ];

    let program = Program {
        actors: vec![actor],
        ..Program::default()
    };
    let ctx = SsrContext {
        base_path: "/".to_owned(),
        profile: "web-uix-1".to_owned(),
        ..SsrContext::default()
    };
    let mut rt = load_runtime(&program, Some(&ctx));
    assert_eq!(rt.mount_ssr(), 0);
    let frame = decode_ssr_frame(rt.output()).expect("decode WSRM");
    assert_eq!(frame.chunks.len(), 1);
    let html = &frame.chunks[0].html;

    // Escaping
    assert!(html.contains(
        r#"<p title="a&amp;b &lt;&quot;quoted&quot;&gt; &#39;single&#39;">&lt;script&gt;alert('xss') &amp; done&lt;/script&gt;</p>"#
    ));
    // Adjacent & empty text markers + void <br>
    assert!(html.contains(
        r#"<div class="markers"><!--wte-->Hello<!--wt-->World<!--wt-->!<!--wte--><br>After</div>"#
    ));
    // SVG exact tags/attrs and closing tags
    assert!(html.contains(r#"<svg preserveAspectRatio="xMidYMid meet" viewBox="0 0 24 24">"#));
    assert!(html.contains("</linearGradient>"));
    assert!(html.contains(r#"<path d="M0 0 L10 10"></path></svg>"#));
    // Form novalidate under web-uix-1
    assert!(html.contains("<form novalidate>"));
    // Input void element, deterministic control identity, escaped value, boolean props, no native:* attr, no </input>
    assert!(
        html.contains(
            r#"<input type="text" data-wodget-cid="a0/n3/n0|t=text" value="a&quot;b&lt;c" disabled readonly required>"#
        ),
        "html={html}"
    );
    assert!(!html.contains("native:range"));
    assert!(!html.contains("</input>"));
    assert!(!html.contains(" hidden"));
    // Textarea body instead of value attribute (with deterministic control identity)
    assert!(
        html.contains(
            r#"<textarea data-wodget-cid="a0/n3/n1">line1 &lt;tag&gt; &amp; line2</textarea>"#
        ),
        "html={html}"
    );
    // Select single & multiple option selection
    assert!(
        html.contains(
            r#"<option value="a">Alpha</option><option value="b" selected>Beta</option>"#
        )
    );
    assert!(
        html.contains(
            r#"<select multiple name="multi" data-wodget-cid="a0/n3/n3"><option value="x" selected>X</option><option value="y">Y</option><option value="z" selected>Z</option></select>"#
        ),
        "html={html}"
    );
    // Details open
    assert!(html.contains("<details open><summary>More</summary></details>"));
    // Buttons
    assert!(html.contains(r#"<button type="button">Click</button>"#));
    assert!(html.contains(r#"<button type="submit">Save</button>"#));

    // Verify client hydration binds 1:1 to this exact HTML!
    let mut client_rt = load_runtime(&program, None);
    assert_eq!(client_rt.hydrate(), 0);
    let hyd_frame = decode_response_frame(client_rt.output()).expect("decode hydrate frame");
    verify_hydration_binds_against_html(&[(0, "controls", html)], &hyd_frame.patches);
    // `native:range` must be re-emitted on hydrate so range plan initializes.
    assert!(hyd_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetAttr { name, .. } if name == "native:range"
    )));
    // `<select>` SetProp(Value) must be emitted on hydrate.
    assert!(hyd_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetProp { prop: PropValue::Value(v), .. } if v == "b"
    )));
}

#[test]
fn ssr_assets_routes_external_fail_closed_and_csp_style_omission() {
    assert_eq!(join_base_path("/", "assets/logo.svg"), "/assets/logo.svg");
    assert_eq!(
        join_base_path("/sub/", "./assets/logo.svg"),
        "/sub/assets/logo.svg"
    );
    assert_eq!(
        join_base_path("/sub", "/assets/logo.svg"),
        "/sub/assets/logo.svg"
    );

    // Route formatting parity (both object & array route specs)
    let obj_cfg = r#"{"routes":{"Item":{"path":"/items/:id","query":{"tab":"tab","q":{"field":"search","kind":"text"}}}}}"#;
    let route_arg = r#"{"tag":"Item","value":{"id":"a/b 1","tab":"info","search":"hello world"}}"#;
    assert_eq!(
        format_route_url("/portal/", obj_cfg, route_arg).as_deref(),
        Some("/portal/items/a%2Fb%201?tab=info&q=hello+world")
    );
    let arr_cfg = r#"{"routes":[{"tag":"Doc","payload":true,"segments":[{"literal":"docs"},{"field":"slug"}],"query":{"v":"ver"}}]}"#;
    let arr_arg = r#"{"tag":"Doc","value":{"slug":"intro","ver":2}}"#;
    assert_eq!(
        format_route_url("/", arr_cfg, arr_arg).as_deref(),
        Some("/docs/intro?v=2")
    );

    // External URL validator negative controls
    let hosts = vec!["docs.example.com".to_owned()];
    assert_eq!(
        validate_external_url("https://docs.example.com/guide?a=1#top", &hosts).as_deref(),
        Some("https://docs.example.com/guide?a=1#top")
    );
    assert_eq!(
        validate_external_url("https://DOCS.EXAMPLE.COM", &hosts).as_deref(),
        Some("https://docs.example.com/")
    );
    assert_eq!(
        validate_external_url("http://docs.example.com/guide", &hosts),
        None
    );
    assert_eq!(validate_external_url("javascript:alert(1)", &hosts), None);
    assert_eq!(
        validate_external_url("https://evil.example.com/guide", &hosts),
        None
    );
    assert_eq!(
        validate_external_url("https://user:pass@docs.example.com/", &hosts),
        None
    );
    assert_eq!(
        validate_external_url("https://docs.example.com:443/guide", &hosts),
        None
    );
    assert_eq!(
        validate_external_url("https://docs.example.com/a\\b", &hosts),
        None
    );
    assert_eq!(
        validate_external_url("https://docs.example.com/a b", &hosts),
        None
    );
    let oversized = format!("https://docs.example.com/{}", "a".repeat(65_536));
    assert_eq!(validate_external_url(&oversized, &hosts), None);

    // End-to-end actor SSR + hydration check for assets, routes, external links, and CSP style.
    let mut actor0 = empty_actor("main");
    actor0.view = vec![Node::Element {
        tag: "div".to_owned(),
        attributes: vec![("class".to_owned(), "pane".to_owned())],
        binding: None,
        events: vec![],
        dynamic: vec![("style:--pane-width".to_owned(), lit_num(320.0))],
        children: vec![
            Node::Element {
                tag: "img".to_owned(),
                attributes: vec![
                    ("src".to_owned(), "brand_logo".to_owned()),
                    ("alt".to_owned(), "Brand".to_owned()),
                ],
                binding: None,
                events: vec![],
                dynamic: vec![],
                children: vec![],
            },
            Node::Element {
                tag: "a".to_owned(),
                attributes: vec![],
                binding: None,
                events: vec![],
                dynamic: vec![(
                    "route:nav".to_owned(),
                    Expr::Literal(Value::record(vec![
                        ("tag".to_owned(), Value::Text("Item".to_owned())),
                        (
                            "value".to_owned(),
                            Value::record(vec![
                                ("id".to_owned(), Value::Text("42".to_owned())),
                                ("tab".to_owned(), Value::Text("overview".to_owned())),
                            ]),
                        ),
                    ])),
                )],
                children: vec![Node::Text {
                    value: lit_str("View item"),
                }],
            },
            Node::Element {
                tag: "a".to_owned(),
                attributes: vec![],
                binding: None,
                events: vec![],
                dynamic: vec![(
                    "external:open_docs".to_owned(),
                    lit_str("https://docs.example.com/start"),
                )],
                children: vec![Node::Text {
                    value: lit_str("Docs"),
                }],
            },
            Node::Element {
                tag: "a".to_owned(),
                attributes: vec![],
                binding: None,
                events: vec![],
                dynamic: vec![(
                    "external:open_docs".to_owned(),
                    lit_str("https://evil.attacker.test/phish"),
                )],
                children: vec![Node::Text {
                    value: lit_str("Blocked"),
                }],
            },
        ],
    }];

    // Actor 1 tries to use `external:open_docs` without an entry in `actor_external_ops[1]`.
    let mut actor1 = empty_actor("untrusted");
    actor1.view = vec![Node::Element {
        tag: "a".to_owned(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![(
            "external:open_docs".to_owned(),
            lit_str("https://docs.example.com/start"),
        )],
        children: vec![Node::Text {
            value: lit_str("DeniedForActor1"),
        }],
    }];

    let program = Program {
        actors: vec![actor0, actor1],
        style_params: vec![StyleParam {
            name: "--pane-width".to_owned(),
            unit: "px".to_owned(),
            min: 100.0,
            max: 800.0,
        }],
        ..Program::default()
    };

    let ctx = SsrContext {
        base_path: "/portal/".to_owned(),
        profile: "web-legacy".to_owned(),
        assets: vec![("brand_logo".to_owned(), "assets/brand.svg".to_owned())],
        route_ops: vec![SsrRouteOp {
            op_name: "nav".to_owned(),
            cfg_json: obj_cfg.to_owned(),
        }],
        actor_external_ops: vec![
            vec![SsrActorExternalOp {
                op_name: "open_docs".to_owned(),
                allowed_hosts: vec!["docs.example.com".to_owned()],
            }],
            vec![],
        ],
        actor_route_ops: Vec::new(),
    };

    let mut ssr_rt = load_runtime(&program, Some(&ctx));
    assert_eq!(ssr_rt.mount_ssr(), 0);
    let ssr_frame = decode_ssr_frame(ssr_rt.output()).expect("decode WSRM");
    assert_eq!(ssr_frame.chunks.len(), 2);

    let html0 = &ssr_frame.chunks[0].html;
    let html1 = &ssr_frame.chunks[1].html;

    // Strict CSP: zero `style="..."` anywhere in SSR HTML!
    assert!(
        !html0.contains("style="),
        "SSR HTML must omit inline style: {html0}"
    );
    // Asset img src resolved with base_path
    assert!(html0.contains(r#"<img alt="Brand" src="/portal/assets/brand.svg">"#));
    // Route link formatted canonically
    assert!(html0.contains(r#"href="/portal/items/42?tab=overview""#));
    // Approved external link kept
    assert!(html0.contains(
        r#"<a data-external-op="open_docs" href="https://docs.example.com/start">Docs</a>"#
    ));
    // Unapproved external host stripped (href omitted!)
    assert!(html0.contains(r#"<a data-external-op="open_docs">Blocked</a>"#));
    // Actor 1 lacks approval for open_docs -> href omitted!
    assert_eq!(
        html1,
        r#"<a data-external-op="open_docs">DeniedForActor1</a>"#
    );

    // Hydration emits CSSOM SetAttr("style", "--pane-width:320px") + route/external hooks!
    let mut client_rt = load_runtime(&program, None);
    assert_eq!(client_rt.hydrate(), 0);
    let hyd = decode_response_frame(client_rt.output()).expect("decode hydrate WFRM");
    verify_hydration_binds_against_html(
        &[(0, "main", html0), (1, "untrusted", html1)],
        &hyd.patches,
    );
    assert!(hyd.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetAttr { name, value, .. } if name == "style" && value == "--pane-width:320px"
    )));
    assert!(hyd.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetAttr { name, .. } if name == "data-route-op"
    )));
    assert!(hyd.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetAttr { name, .. } if name == "data-external-op"
    )));
    assert!(hyd.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetAttr { name, value, .. } if name == "href" && value == "https://docs.example.com/start"
    )));
}

#[test]
fn two_phase_ssr_streaming_and_hydration_replay_with_live_event_diff() {
    // Actor 0 has a resource query `items` + a counter state + an increment button.
    // Actor 1 is static so we can verify dirty SSR only re-renders actor 0!
    let mut actor0 = empty_actor("feed");
    actor0.state.push(("clicks".to_owned(), Value::Num(0.0)));
    actor0.resources.push(Resource {
        name: "items".to_owned(),
        operation: "api.items".to_owned(),
        op_kind: OP_QUERY,
        query: None,
        argument: Expr::Record(vec![]),
        when: None,
        watch: None,
        ready: None,
        family: None,
        cursor: None,
        cache: None,
        data_parents: vec![],
    });
    actor0.resource_order.push("items".to_owned());
    actor0.actions.push(Action {
        name: "inc".to_owned(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["clicks".to_owned()],
            value: Expr::Binary {
                op: BinaryOp::Add,
                lhs: Box::new(state_expr(0, "clicks")),
                rhs: Box::new(lit_num(1.0)),
            },
        }],
    });
    actor0.view = vec![Node::Element {
        tag: "section".to_owned(),
        attributes: vec![("class".to_owned(), "feed".to_owned())],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children: vec![
            Node::If {
                condition: Expr::Binary {
                    op: BinaryOp::Eq,
                    lhs: Box::new(Expr::SrcResource {
                        name: "items".to_owned(),
                        member: "status".to_owned(),
                    }),
                    rhs: Box::new(lit_str("ready")),
                },
                yes: vec![Node::Element {
                    tag: "ul".to_owned(),
                    attributes: vec![],
                    binding: None,
                    events: vec![],
                    dynamic: vec![],
                    children: vec![Node::Each {
                        items: Expr::SrcResource {
                            name: "items".to_owned(),
                            member: "data".to_owned(),
                        },
                        name: "row".to_owned(),
                        key: Expr::SrcLocal {
                            name: "row".to_owned(),
                        },
                        children: vec![elem(
                            "li",
                            vec![Node::Text {
                                value: Expr::SrcLocal {
                                    name: "row".to_owned(),
                                },
                            }],
                        )],
                    }],
                }],
                no: vec![elem(
                    "p",
                    vec![Node::Text {
                        value: lit_str("Loading..."),
                    }],
                )],
            },
            Node::Element {
                tag: "button".to_owned(),
                attributes: vec![],
                binding: None,
                events: vec![(
                    "click".to_owned(),
                    EventBinding {
                        action: "inc".to_owned(),
                        arguments: vec![],
                        policy: None,
                        activation: None,
                    },
                )],
                dynamic: vec![],
                children: vec![
                    Node::Text {
                        value: lit_str("Clicks: "),
                    },
                    Node::Text {
                        value: state_expr(0, "clicks"),
                    },
                ],
            },
        ],
    }];

    let mut actor1 = empty_actor("header");
    actor1.view = vec![elem(
        "h1",
        vec![Node::Text {
            value: lit_str("Wodget SSR"),
        }],
    )];

    let program = Program {
        operations: vec![OperationSpec {
            name: "api.items".to_owned(),
            kind: OP_QUERY,
            invalidates: vec![],
            output_type: Some(TypeSpec::List(Box::new(TypeSpec::Text))),
            item_type: None,
        }],
        actors: vec![actor0, actor1],
        ..Program::default()
    };

    // ---- Server side: SSR mount + streaming dirty update ----
    let mut server_rt = load_runtime(&program, None);
    assert_eq!(server_rt.mount_ssr(), 0);
    let chunk1 = decode_ssr_frame(server_rt.output()).expect("decode chunk 1 WSRM");
    assert_eq!(chunk1.chunks.len(), 2);
    assert_eq!(chunk1.chunks[0].slot_id, "a0");
    assert_eq!(chunk1.chunks[0].actor_name, "feed");
    assert!(chunk1.chunks[0].html.contains("<p>Loading...</p>"));
    assert_eq!(chunk1.chunks[1].slot_id, "a1");
    assert_eq!(chunk1.chunks[1].html, "<h1>Wodget SSR</h1>");
    assert_eq!(chunk1.effects.len(), 1);
    let EffectIntent::Fetch {
        effect_id: srv_eff_id,
        operation,
        ..
    } = &chunk1.effects[0]
    else {
        panic!("expected Fetch effect");
    };
    assert_eq!(operation, "api.items");

    // Deliver query response on server -> emits WSRM with ONLY dirty actor 0!
    let resp_payload = r#"["alpha","beta"]"#;
    let deliv_bytes = encode_deliver_response(*srv_eff_id, resp_payload);
    let len = server_rt.set_input_bytes(&deliv_bytes).unwrap();
    assert_eq!(server_rt.deliver_response_from_input(len), 0);
    let chunk2 = decode_ssr_frame(server_rt.output()).expect("decode chunk 2 WSRM");
    assert_eq!(
        chunk2.chunks.len(),
        1,
        "only dirty actor 0 should re-render"
    );
    assert_eq!(chunk2.chunks[0].actor_idx, 0);
    assert_eq!(chunk2.chunks[0].slot_id, "a0");
    let final_a0_html = &chunk2.chunks[0].html;
    let final_a1_html = &chunk1.chunks[1].html;
    assert_eq!(
        final_a0_html,
        r#"<section class="feed"><ul><li>alpha</li><li>beta</li></ul><button type="button">Clicks: <!--wt-->0</button></section>"#
    );

    // ---- Client side: Two-phase hydrate_prepare -> replay -> hydrate ----
    let mut client_rt = load_runtime(&program, None);

    // Delivering before hydrate_prepare or mount must still fail with ERR_UNINITIALIZED.
    let early_bytes = encode_deliver_response(1, resp_payload);
    let early_len = client_rt.set_input_bytes(&early_bytes).unwrap();
    assert_eq!(
        client_rt.deliver_response_from_input(early_len),
        ERR_UNINITIALIZED
    );

    // Phase 1: hydrate_prepare -> 0 patches + initial Fetch effect.
    assert_eq!(client_rt.hydrate_prepare(), 0);
    let prep_frame = decode_response_frame(client_rt.output()).expect("decode prepare WFRM");
    assert!(prep_frame.patches.is_empty());
    assert_eq!(prep_frame.effects.len(), 1);
    let EffectIntent::Fetch {
        effect_id: cli_eff_id,
        ..
    } = &prep_frame.effects[0]
    else {
        panic!("expected client Fetch effect");
    };

    // Replay response during hydrating phase -> succeeds, 0 patches!
    let replay_bytes = encode_deliver_response(*cli_eff_id, resp_payload);
    let replay_len = client_rt.set_input_bytes(&replay_bytes).unwrap();
    assert_eq!(client_rt.deliver_response_from_input(replay_len), 0);
    let replay_frame = decode_response_frame(client_rt.output()).expect("decode replay WFRM");
    assert!(replay_frame.patches.is_empty());

    // Phase 2: hydrate -> emits bind-only ops matching final SSR HTML 1:1!
    assert_eq!(client_rt.hydrate(), 0);
    let hyd_frame = decode_response_frame(client_rt.output()).expect("decode hydrate WFRM");
    verify_hydration_binds_against_html(
        &[(0, "feed", final_a0_html), (1, "header", final_a1_html)],
        &hyd_frame.patches,
    );

    // Extract the hydrated click listener_id on the `<button>` and the bound text node for `0`.
    let click_listener_id = hyd_frame
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SetEventListener {
                event_name,
                listener_id,
                ..
            } if event_name == "click" => Some(*listener_id),
            _ => None,
        })
        .expect("hydrated button click listener");

    // Dispatch click event -> live VDOM diffs cleanly against bound node_id!
    let click_ev = encode_event_input(&EventInput::DomEvent {
        listener_id: click_listener_id,
        payload: EventPayload::None { mods: 0 },
    });
    let ev_len = client_rt.set_input_bytes(&click_ev).unwrap();
    assert!(client_rt.dispatch_event_from_input(ev_len) >= 0);
    let diff_frame = decode_response_frame(client_rt.output()).expect("decode post-hydrate diff");
    assert!(
        diff_frame
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "1")),
        "expected SetText(\"1\") after clicking hydrated button, got {:?}",
        diff_frame.patches
    );
}

#[test]
fn ssr_mode_error_tagged_and_cancel_deliveries_emit_wsrm() {
    let mut actor = empty_actor("status");
    actor.resources.push(Resource {
        name: "res".to_owned(),
        operation: "api.check".to_owned(),
        op_kind: OP_QUERY,
        query: None,
        argument: Expr::Record(vec![]),
        when: None,
        watch: None,
        ready: None,
        family: None,
        cursor: None,
        cache: None,
        data_parents: vec![],
    });
    actor.resource_order.push("res".to_owned());
    actor.view = vec![elem(
        "span",
        vec![Node::Text {
            value: Expr::SrcResource {
                name: "res".to_owned(),
                member: "status".to_owned(),
            },
        }],
    )];

    let program = Program {
        operations: vec![OperationSpec {
            name: "api.check".to_owned(),
            kind: OP_QUERY,
            invalidates: vec![],
            output_type: Some(TypeSpec::Union(vec![("Ok".to_owned(), TypeSpec::Text)])),
            item_type: None,
        }],
        actors: vec![actor],
        ..Program::default()
    };

    // 1) Error delivery in SSR mode -> WSRM
    let mut rt_err = load_runtime(&program, None);
    assert_eq!(rt_err.mount_ssr(), 0);
    let f1 = decode_ssr_frame(rt_err.output()).unwrap();
    let EffectIntent::Fetch { effect_id, .. } = f1.effects[0] else {
        panic!("expected fetch");
    };
    let err_bytes = encode_deliver_error(effect_id, "timeout", "deadline");
    let len = rt_err.set_input_bytes(&err_bytes).unwrap();
    assert_eq!(rt_err.deliver_error_from_input(len), 0);
    let f2 = decode_ssr_frame(rt_err.output()).expect("error delivery in SSR emits WSRM");
    assert_eq!(f2.chunks.len(), 1);
    assert_eq!(f2.chunks[0].html, "<span>error</span>");

    // 2) Tagged response delivery in SSR mode -> WSRM
    let mut rt_tag = load_runtime(&program, None);
    assert_eq!(rt_tag.mount_ssr(), 0);
    let f1 = decode_ssr_frame(rt_tag.output()).unwrap();
    let EffectIntent::Fetch { effect_id, .. } = f1.effects[0] else {
        panic!("expected fetch");
    };
    let tag_bytes = encode_deliver_tagged_response(effect_id, "Ok", r#""done""#);
    let len = rt_tag.set_input_bytes(&tag_bytes).unwrap();
    assert_eq!(rt_tag.deliver_tagged_response_from_input(len), 0);
    let f2 = decode_ssr_frame(rt_tag.output()).expect("tagged delivery in SSR emits WSRM");
    assert_eq!(f2.chunks.len(), 1);
    assert_eq!(f2.chunks[0].html, "<span>ready</span>");

    // 3) Cancel effect in SSR mode -> WSRM
    let mut rt_cancel = load_runtime(&program, None);
    assert_eq!(rt_cancel.mount_ssr(), 0);
    let f1 = decode_ssr_frame(rt_cancel.output()).unwrap();
    let EffectIntent::Fetch { effect_id, .. } = f1.effects[0] else {
        panic!("expected fetch");
    };
    assert_eq!(rt_cancel.cancel_effect(effect_id), 0);
    let f2 = decode_ssr_frame(rt_cancel.output()).expect("cancel in SSR emits WSRM");
    assert_eq!(f2.chunks.len(), 1);
    assert_eq!(f2.chunks[0].html, "<span>cancelled</span>");
}

#[test]
fn hydrate_binds_field_binding_and_drag_and_dialog_and_host() {
    let mut actor = empty_actor("rich");
    actor
        .state
        .push(("name".to_owned(), Value::Text("Ada".to_owned())));
    actor.view = vec![
        Node::Element {
            tag: "input".to_owned(),
            attributes: vec![("type".to_owned(), "text".to_owned())],
            binding: Some(FieldBinding {
                property: "value".to_owned(),
                path: vec!["name".to_owned()],
                value: state_expr(0, "name"),
            }),
            events: vec![],
            dynamic: vec![],
            children: vec![],
        },
        Node::Element {
            tag: "div".to_owned(),
            attributes: vec![("drag:source".to_owned(), "reorder".to_owned())],
            binding: None,
            events: vec![],
            dynamic: vec![("drag:key".to_owned(), lit_str("card-1"))],
            children: vec![Node::Text {
                value: lit_str("Card 1"),
            }],
        },
        Node::Element {
            tag: "dialog".to_owned(),
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![("open".to_owned(), lit_bool(true))],
            children: vec![elem(
                "p",
                vec![Node::Text {
                    value: lit_str("Modal"),
                }],
            )],
        },
        Node::Host {
            operation: "ui.chart".to_owned(),
            argument: Expr::Record(vec![("n".to_owned(), lit_num(5.0))]),
            event: Box::new(EventBinding {
                action: "noop".to_owned(),
                arguments: vec![],
                policy: None,
                activation: None,
            }),
            reference: None,
            attributes: vec![("class".to_owned(), "host-box".to_owned())],
        },
    ];
    let program = Program {
        actors: vec![actor],
        ..Program::default()
    };

    let mut ssr_rt = load_runtime(&program, None);
    assert_eq!(ssr_rt.mount_ssr(), 0);
    let ssr_frame = decode_ssr_frame(ssr_rt.output()).unwrap();
    let html = &ssr_frame.chunks[0].html;
    assert!(
        html.contains(r#"<input type="text" data-wodget-cid="a0/n0|t=text" value="Ada">"#),
        "html={html}"
    );
    assert!(html.contains(
        r#"<div data-drag-key="card-1" data-drag-source="reorder" draggable="true">Card 1</div>"#
    ));
    // Dialog open is synced via SyncDialog (showModal) on hydrate, NOT static HTML `open`.
    assert!(html.contains("<dialog><p>Modal</p></dialog>"));
    assert!(html.contains(r#"<div class="host-box" data-host="ui.chart"></div>"#));

    let mut client_rt = load_runtime(&program, None);
    assert_eq!(client_rt.hydrate(), 0);
    let hyd = decode_response_frame(client_rt.output()).unwrap();
    verify_hydration_binds_against_html(&[(0, "rich", html)], &hyd.patches);
    assert!(hyd.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetAttr { name, value, .. } if name == "data-drag-source" && value == "reorder"
    )));
    assert!(hyd.patches.iter().any(|p| matches!(
        p,
        PatchOp::SyncDialog {
            open: true,
            modal: true,
            ..
        }
    )));
    assert!(hyd.patches.iter().any(|p| matches!(
        p,
        PatchOp::SyncHost { operation, .. } if operation == "ui.chart"
    )));
    assert!(hyd.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetEventListener { event_name, .. } if event_name == "input"
    )));
}

#[test]
fn ssr_optgroup_comma_multiselect_and_legacy_form() {
    let mut actor = empty_actor("forms");
    actor.view = vec![Node::Element {
        tag: "form".to_owned(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children: vec![Node::Element {
            tag: "select".to_owned(),
            attributes: vec![("multiple".to_owned(), "multiple".to_owned())],
            binding: None,
            events: vec![],
            dynamic: vec![("value".to_owned(), lit_str("One,Three"))],
            children: vec![Node::Element {
                tag: "optgroup".to_owned(),
                attributes: vec![("label".to_owned(), "Nums".to_owned())],
                binding: None,
                events: vec![],
                dynamic: vec![],
                children: vec![
                    elem(
                        "option",
                        vec![Node::Text {
                            value: lit_str("One"),
                        }],
                    ),
                    elem(
                        "option",
                        vec![Node::Text {
                            value: lit_str("Two"),
                        }],
                    ),
                    elem(
                        "option",
                        vec![Node::Text {
                            value: lit_str("Three"),
                        }],
                    ),
                ],
            }],
        }],
    }];
    let program = Program {
        actors: vec![actor],
        ..Program::default()
    };
    let ctx = SsrContext {
        base_path: "/".to_owned(),
        profile: "web-legacy".to_owned(),
        ..SsrContext::default()
    };
    let mut rt = load_runtime(&program, Some(&ctx));
    assert_eq!(rt.mount_ssr(), 0);
    let frame = decode_ssr_frame(rt.output()).unwrap();
    assert_eq!(
        frame.chunks[0].html,
        r#"<form><select multiple data-wodget-cid="a0/n0/n0"><optgroup label="Nums"><option selected>One</option><option>Two</option><option selected>Three</option></optgroup></select></form>"#
    );
}

#[test]
fn c_abi_ssr_and_hydrate_exports_smoke() {
    let required_caps = CAP_NEEDS_WIR | CAP_SSR_HTML | CAP_HYDRATE | CAP_ISOLATED_BIND;
    assert_eq!(actor_capabilities_flags() & required_caps, required_caps);
    let mut actor = empty_actor("cabi");
    actor.view = vec![elem(
        "div",
        vec![Node::Text {
            value: lit_str("hi"),
        }],
    )];
    let program = Program {
        actors: vec![actor],
        ..Program::default()
    };
    let wir = encode_program(&program);
    let ctx = encode_ssr_context(&SsrContext {
        base_path: "/".to_owned(),
        profile: "web-uix-1".to_owned(),
        ..SsrContext::default()
    });

    // Helper to copy bytes into WASM linear input buffer.
    let write_input = |bytes: &[u8]| -> u32 {
        let len = u32::try_from(bytes.len()).unwrap();
        let ptr = actor_input_ptr(len) as *mut u8;
        assert!(!ptr.is_null());
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        }
        len
    };
    let read_output = || -> Vec<u8> {
        let ptr = actor_output_ptr() as *const u8;
        let len = actor_output_len() as usize;
        if len == 0 {
            return Vec::new();
        }
        unsafe { std::slice::from_raw_parts(ptr, len).to_vec() }
    };

    assert_eq!(actor_dispose(), 0);
    let ctx_len = write_input(&ctx);
    assert_eq!(actor_set_ssr_context(ctx_len), 0);
    let wir_len = write_input(&wir);
    assert_eq!(actor_load_program(wir_len), 1);
    assert_eq!(actor_mount_ssr(), 0);
    let ssr_frame = decode_ssr_frame(&read_output()).expect("decode C-ABI WSRM");
    assert_eq!(ssr_frame.chunks.len(), 1);
    assert_eq!(ssr_frame.chunks[0].html, "<div>hi</div>");

    // Reload for two-phase hydration via C-ABI.
    let wir_len = write_input(&wir);
    assert_eq!(actor_load_program(wir_len), 1);
    assert_eq!(actor_hydrate_prepare(), 0);
    let prep = decode_response_frame(&read_output()).expect("decode C-ABI hydrate_prepare");
    assert!(prep.patches.is_empty());
    assert_eq!(actor_hydrate(), 0);
    let hyd = decode_response_frame(&read_output()).expect("decode C-ABI hydrate");
    verify_hydration_binds_against_html(&[(0, "cabi", &ssr_frame.chunks[0].html)], &hyd.patches);
    assert_eq!(actor_dispose(), 0);
}

#[test]
fn on_observe_parity_across_mount_ssr_hydrate_prepare_replay_and_hydrate() {
    // Actor has:
    // - initial `on:observe` on root `<section>` that calls `boot()` once,
    //   setting `booted = true` and `boot_count += 1` (which unblocks resource `items` via `when: booted`).
    // - once `items` is ready, an `<If>` branch mounts a child `<div on:observe={mark_loaded()}>`
    //   that increments `loaded_obs += 1` and changes displayed text!
    let mut actor = empty_actor("obs_actor");
    actor.state.push(("booted".to_owned(), Value::Bool(false)));
    actor.state.push(("boot_count".to_owned(), Value::Num(0.0)));
    actor.state.push(("loaded_obs".to_owned(), Value::Num(0.0)));
    actor.resources.push(Resource {
        name: "items".to_owned(),
        operation: "api.items".to_owned(),
        op_kind: OP_QUERY,
        query: None,
        argument: Expr::Record(vec![]),
        when: Some(state_expr(0, "booted")),
        watch: None,
        ready: None,
        family: None,
        cursor: None,
        cache: None,
        data_parents: vec![],
    });
    actor.resource_order.push("items".to_owned());
    actor.actions.push(Action {
        name: "boot".to_owned(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![
            Stmt::Set {
                scope: None,
                path: vec!["booted".to_owned()],
                value: lit_bool(true),
            },
            Stmt::Set {
                scope: None,
                path: vec!["boot_count".to_owned()],
                value: Expr::Binary {
                    op: BinaryOp::Add,
                    lhs: Box::new(state_expr(1, "boot_count")),
                    rhs: Box::new(lit_num(1.0)),
                },
            },
        ],
    });
    actor.actions.push(Action {
        name: "mark_loaded".to_owned(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["loaded_obs".to_owned()],
            value: Expr::Binary {
                op: BinaryOp::Add,
                lhs: Box::new(state_expr(2, "loaded_obs")),
                rhs: Box::new(lit_num(1.0)),
            },
        }],
    });
    actor.view = vec![Node::Element {
        tag: "section".to_owned(),
        attributes: vec![],
        binding: None,
        events: vec![(
            "observe".to_owned(),
            EventBinding {
                action: "boot".to_owned(),
                arguments: vec![],
                policy: None,
                activation: None,
            },
        )],
        dynamic: vec![],
        children: vec![
            elem(
                "p",
                vec![
                    Node::Text {
                        value: lit_str("boot:"),
                    },
                    Node::Text {
                        value: state_expr(1, "boot_count"),
                    },
                ],
            ),
            Node::If {
                condition: Expr::Binary {
                    op: BinaryOp::Eq,
                    lhs: Box::new(Expr::SrcResource {
                        name: "items".to_owned(),
                        member: "status".to_owned(),
                    }),
                    rhs: Box::new(lit_str("ready")),
                },
                yes: vec![Node::Element {
                    tag: "div".to_owned(),
                    attributes: vec![],
                    binding: None,
                    events: vec![(
                        "observe".to_owned(),
                        EventBinding {
                            action: "mark_loaded".to_owned(),
                            arguments: vec![],
                            policy: None,
                            activation: None,
                        },
                    )],
                    dynamic: vec![],
                    children: vec![
                        Node::Text {
                            value: lit_str("loaded:"),
                        },
                        Node::Text {
                            value: state_expr(2, "loaded_obs"),
                        },
                    ],
                }],
                no: vec![elem(
                    "span",
                    vec![Node::Text {
                        value: lit_str("waiting"),
                    }],
                )],
            },
        ],
    }];

    let program = Program {
        operations: vec![OperationSpec {
            name: "api.items".to_owned(),
            kind: OP_QUERY,
            invalidates: vec![],
            output_type: Some(TypeSpec::Text),
            item_type: None,
        }],
        actors: vec![actor],
        ..Program::default()
    };

    // Server: mount_ssr runs initial on:observe -> sets booted=true -> flushes api.items!
    let mut srv = load_runtime(&program, None);
    assert_eq!(srv.mount_ssr(), 0);
    let srv_f1 = decode_ssr_frame(srv.output()).unwrap();
    assert_eq!(
        srv_f1.chunks[0].html,
        "<section><p>boot:<!--wt-->1</p><span>waiting</span></section>"
    );
    assert_eq!(srv_f1.effects.len(), 1);
    let EffectIntent::Fetch {
        effect_id: srv_ef, ..
    } = srv_f1.effects[0]
    else {
        panic!("expected fetch after initial on:observe");
    };

    // Deliver api.items -> reveals <div on:observe={mark_loaded()}> -> loaded_obs becomes 1!
    let deliv = encode_deliver_response(srv_ef, r#""ok""#);
    let len = srv.set_input_bytes(&deliv).unwrap();
    assert_eq!(srv.deliver_response_from_input(len), 0);
    let srv_f2 = decode_ssr_frame(srv.output()).unwrap();
    let final_html = &srv_f2.chunks[0].html;
    assert_eq!(
        final_html,
        "<section><p>boot:<!--wt-->1</p><div>loaded:<!--wt-->1</div></section>"
    );

    // Client: hydrate_prepare MUST run initial on:observe and emit api.items!
    let mut cli = load_runtime(&program, None);
    assert_eq!(cli.hydrate_prepare(), 0);
    let prep = decode_response_frame(cli.output()).unwrap();
    assert!(prep.patches.is_empty());
    assert_eq!(prep.telemetry.vdom_nodes_live, 0);
    assert_eq!(prep.effects.len(), 1);
    let EffectIntent::Fetch {
        effect_id: cli_ef,
        operation,
        ..
    } = &prep.effects[0]
    else {
        panic!("expected api.items fetch during hydrate_prepare");
    };
    assert_eq!(operation, "api.items");

    // Replay api.items during hydrating -> triggers mark_loaded once, 0 patches!
    let cli_deliv = encode_deliver_response(*cli_ef, r#""ok""#);
    let len = cli.set_input_bytes(&cli_deliv).unwrap();
    assert_eq!(cli.deliver_response_from_input(len), 0);
    let replay_f = decode_response_frame(cli.output()).unwrap();
    assert!(replay_f.patches.is_empty());

    // Final hydrate -> binds 1:1 to final_html WITHOUT double-firing boot() or mark_loaded()!
    assert_eq!(cli.hydrate(), 0);
    let hyd = decode_response_frame(cli.output()).unwrap();
    verify_hydration_binds_against_html(&[(0, "obs_actor", final_html)], &hyd.patches);
    assert!(hyd.effects.is_empty());

    // Direct hydrate() without hydrate_prepare() also settles initial on:observe before binding!
    let mut cli_direct = load_runtime(&program, None);
    assert_eq!(cli_direct.hydrate(), 0);
    let hyd_direct = decode_response_frame(cli_direct.output()).unwrap();
    verify_hydration_binds_against_html(
        &[(0, "obs_actor", &srv_f1.chunks[0].html)],
        &hyd_direct.patches,
    );
    assert_eq!(hyd_direct.effects.len(), 1);
}

#[test]
fn textarea_rcdata_pre_leading_newline_and_nul_text_hydration_parity() {
    let mut actor = empty_actor("rcdata");
    actor.actions.push(Action {
        name: "noop".to_owned(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![],
    });
    actor.view = vec![
        // Empty textarea via children (MUST NOT emit <!--wte-->!)
        elem("textarea", vec![Node::Text { value: lit_str("") }]),
        // Adjacent text children inside textarea (MUST NOT emit <!--wt-->!)
        elem(
            "textarea",
            vec![
                Node::Text {
                    value: lit_str("hello "),
                },
                Node::Text {
                    value: lit_str("world"),
                },
            ],
        ),
        // Textarea with leading \r\n, NUL, and closing tag text + listener + value prop
        Node::Element {
            tag: "TEXTAREA".to_owned(),
            attributes: vec![],
            binding: None,
            events: vec![(
                "input".to_owned(),
                EventBinding {
                    action: "noop".to_owned(),
                    arguments: vec![],
                    policy: None,
                    activation: None,
                },
            )],
            dynamic: vec![("value".to_owned(), lit_str("\r\nline1\0</textarea>"))],
            children: vec![],
        },
        // <pre> starting with \n (emits extra leading \n)
        elem(
            "pre",
            vec![Node::Fragment {
                children: vec![
                    Node::Text {
                        value: lit_str("\nfirst"),
                    },
                    Node::Text {
                        value: lit_str("second"),
                    },
                ],
            }],
        ),
        // <pre> starting with \r\n (emits extra leading \n + &#13;\n)
        elem(
            "pre",
            vec![Node::Text {
                value: lit_str("\r\ncrlf"),
            }],
        ),
        // <pre> where first child is empty text -> <!--wte--> prevents HTML5 LF strip
        elem(
            "pre",
            vec![
                Node::Text { value: lit_str("") },
                Node::Text {
                    value: lit_str("\nafter_empty"),
                },
            ],
        ),
        // Single-NUL text node must normalize to U+FFFD in both SSR and BIND_TEXT!
        elem(
            "div",
            vec![
                Node::Text {
                    value: lit_str("\0"),
                },
                Node::Text {
                    value: lit_str("a\0b"),
                },
            ],
        ),
    ];
    let program = Program {
        actors: vec![actor],
        ..Program::default()
    };

    let mut srv = load_runtime(&program, None);
    assert_eq!(srv.mount_ssr(), 0);
    let ssr = decode_ssr_frame(srv.output()).unwrap();
    let html = &ssr.chunks[0].html;

    assert!(
        html.contains(r#"<textarea data-wodget-cid="a0/n0"></textarea>"#),
        "html={html}"
    );
    assert!(
        html.contains(r#"<textarea data-wodget-cid="a0/n1">hello world</textarea>"#),
        "html={html}"
    );
    assert!(
        html.contains(
            "<TEXTAREA data-wodget-cid=\"a0/n2\">\n&#13;\nline1\u{FFFD}&lt;/textarea&gt;</TEXTAREA>"
        ),
        "html={html}"
    );
    assert!(
        html.contains("<pre>\n\nfirst<!--wt-->second</pre>"),
        "html={html}"
    );
    assert!(html.contains("<pre>\n&#13;\ncrlf</pre>"), "html={html}");
    assert!(
        html.contains("<pre><!--wte-->\nafter_empty</pre>"),
        "html={html}"
    );
    assert!(
        html.contains("<div>\u{FFFD}<!--wt-->a\u{FFFD}b</div>"),
        "html={html}"
    );

    let mut cli = load_runtime(&program, None);
    assert_eq!(cli.hydrate(), 0);
    let hyd = decode_response_frame(cli.output()).unwrap();
    verify_hydration_binds_against_html(&[(0, "rcdata", html)], &hyd.patches);

    // Every non-SVG <textarea> has expected_child_count == u32::MAX
    let ta_binds: Vec<_> = hyd
        .patches
        .iter()
        .filter(|p| {
            matches!(
                p,
                PatchOp::BindNode {
                    kind: BIND_ELEMENT,
                    tag,
                    expected_child_count,
                    ..
                } if tag.eq_ignore_ascii_case("textarea") && *expected_child_count == u32::MAX
            )
        })
        .collect();
    assert_eq!(ta_binds.len(), 3);
    // Controlled <TEXTAREA> emits SetProp(Value) AND attaches its input listener.
    assert!(hyd.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetProp {
            prop: PropValue::Value(v),
            ..
        } if v == "\r\nline1\0</textarea>"
    )));
    assert!(hyd.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetEventListener { event_name, .. } if event_name == "input"
    )));
    // U+0000 text nodes bind with exact U+FFFD expected text.
    assert!(hyd.patches.iter().any(|p| matches!(
        p,
        PatchOp::BindNode {
            kind: BIND_TEXT,
            tag,
            expected_child_count: 0,
            ..
        } if tag == "\u{FFFD}"
    )));
}

#[test]
fn ssr_rejects_dangerous_tags_and_attrs_and_supports_case_insensitive_html() {
    for bad_tag in [
        "script",
        "SCRIPT",
        "style",
        "iframe",
        "xmp",
        "noembed",
        "noframes",
        "noscript",
        "title",
        "object",
        "embed",
        "base",
        "meta",
        "link",
        "div onclick=1",
        "1bad",
        "",
    ] {
        let mut actor = empty_actor("bad_tag");
        actor.view = vec![elem(bad_tag, vec![])];
        let program = Program {
            actors: vec![actor],
            ..Program::default()
        };
        let mut rt = load_runtime(&program, None);
        assert_eq!(
            rt.mount_ssr(),
            actor_wasm_runtime::ir_bin::ERR_RUNTIME,
            "tag `{bad_tag}` must fail closed in SSR"
        );
        assert_eq!(rt.last_error(), Some("SSR_INVALID_TAG"));
    }

    for bad_attr in [
        "onclick", "ONERROR", "onLoad", "bad attr", "a=b", "1bad", "",
    ] {
        let mut actor = empty_actor("bad_attr");
        actor.view = vec![Node::Element {
            tag: "div".to_owned(),
            attributes: vec![(bad_attr.to_owned(), "x".to_owned())],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![],
        }];
        let program = Program {
            actors: vec![actor],
            ..Program::default()
        };
        let mut rt = load_runtime(&program, None);
        assert_eq!(
            rt.mount_ssr(),
            actor_wasm_runtime::ir_bin::ERR_RUNTIME,
            "attr `{bad_attr}` must fail closed in SSR"
        );
        assert_eq!(rt.last_error(), Some("SSR_INVALID_ATTR"));
    }

    // Dynamic `STYLE:color` / `Style:--x` case-insensitive rejection in vdom.rs
    for bad_dyn in ["STYLE:color", "Style:--w", "STYLE"] {
        let mut actor = empty_actor("bad_style");
        actor.view = vec![Node::Element {
            tag: "div".to_owned(),
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![(bad_dyn.to_owned(), lit_str("red"))],
            children: vec![],
        }];
        let program = Program {
            actors: vec![actor],
            ..Program::default()
        };
        let mut rt = load_runtime(&program, None);
        assert_eq!(rt.mount(), actor_wasm_runtime::ir_bin::ERR_RUNTIME);
        assert_eq!(rt.last_error(), Some("VALUE_REJECTED"));
    }
}

#[test]
fn popover_manual_select_ordering_option_ws_and_img_src_hydration() {
    let mut actor = empty_actor("ui");
    actor.actions.push(Action {
        name: "on_img".to_owned(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![],
    });
    actor.view = vec![
        // Closed popover -> MUST emit popover="manual" in SSR HTML!
        Node::Element {
            tag: "div".to_owned(),
            attributes: vec![("class".to_owned(), "tip".to_owned())],
            binding: None,
            events: vec![],
            dynamic: vec![("popover".to_owned(), lit_bool(false))],
            children: vec![Node::Text {
                value: lit_str("Closed tip"),
            }],
        },
        // <img> with asset symbol src and load listener -> SetAttr("src") emitted AFTER SetEventListener!
        Node::Element {
            tag: "img".to_owned(),
            attributes: vec![("src".to_owned(), "hero_img".to_owned())],
            binding: None,
            events: vec![(
                "load".to_owned(),
                EventBinding {
                    action: "on_img".to_owned(),
                    arguments: vec![],
                    policy: None,
                    activation: None,
                },
            )],
            dynamic: vec![],
            children: vec![],
        },
        // <select> with <option> without explicit `value` containing collapsible whitespace
        Node::Element {
            tag: "select".to_owned(),
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![("value".to_owned(), lit_str("Two Words"))],
            children: vec![
                elem(
                    "option",
                    vec![Node::Text {
                        value: lit_str("  One  "),
                    }],
                ),
                elem(
                    "option",
                    vec![Node::Text {
                        value: lit_str(" \n\t Two   \r\n Words \t "),
                    }],
                ),
            ],
        },
    ];
    let program = Program {
        actors: vec![actor],
        ..Program::default()
    };
    let ctx = SsrContext {
        base_path: "/app".to_owned(),
        profile: "web-uix-1".to_owned(),
        assets: vec![("hero_img".to_owned(), "img/hero.png".to_owned())],
        ..SsrContext::default()
    };

    let mut srv = load_runtime(&program, Some(&ctx));
    assert_eq!(srv.mount_ssr(), 0);
    let ssr = decode_ssr_frame(srv.output()).unwrap();
    let html = &ssr.chunks[0].html;

    assert!(
        html.contains(r#"<div class="tip" popover="manual">Closed tip</div>"#),
        "html={html}"
    );
    assert!(
        html.contains(r#"<img src="/app/img/hero.png">"#),
        "html={html}"
    );
    assert!(
        html.contains(
            "<option>  One  </option><option selected> \n\t Two   &#13;\n Words \t </option>"
        ),
        "html={html}"
    );

    let mut cli = load_runtime(&program, None);
    assert_eq!(cli.hydrate(), 0);
    let hyd = decode_response_frame(cli.output()).unwrap();
    verify_hydration_binds_against_html(&[(0, "ui", html)], &hyd.patches);

    // <img> SetAttr("src", "hero_img") must appear AFTER SetEventListener("load")!
    let load_pos = hyd
        .patches
        .iter()
        .position(|p| {
            matches!(
                p,
                PatchOp::SetEventListener { event_name, .. } if event_name == "load"
            )
        })
        .expect("img load listener");
    let src_pos = hyd
        .patches
        .iter()
        .position(|p| {
            matches!(
                p,
                PatchOp::SetAttr { name, value, .. } if name == "src" && value == "hero_img"
            )
        })
        .expect("img src re-emission");
    assert!(
        src_pos > load_pos,
        "SetAttr(src) must follow SetEventListener(load)"
    );

    // <select> SetProp(Value) must appear AFTER all <option> BindNodes!
    let last_opt_pos = hyd
        .patches
        .iter()
        .rposition(|p| matches!(p, PatchOp::BindNode { tag, .. } if tag == "option"))
        .expect("option bind node");
    let select_val_pos = hyd
        .patches
        .iter()
        .position(|p| {
            matches!(
                p,
                PatchOp::SetProp {
                    prop: PropValue::Value(v),
                    ..
                } if v == "Two Words"
            )
        })
        .expect("select SetProp(Value)");
    assert!(
        select_val_pos > last_opt_pos,
        "SetProp(Value) on <select> must follow <option> BindNodes"
    );
}

#[test]
fn runtime_lifecycle_guards_and_ssr_codec_limits_and_url_parity() {
    use actor_wasm_runtime::ir_bin::{ERR_LIMIT_EXCEEDED, MAX_INPUT_BYTES, MAX_STR_BYTES};

    // Route URL parity: missing routes / null route -> base, duplicate query keys -> last wins.
    assert_eq!(
        format_route_url("/sub/", r#"{}"#, r#"{"tag":"Home"}"#).as_deref(),
        Some("/sub/")
    );
    assert_eq!(
        format_route_url("/sub/", r#"{"routes":{}}"#, "null").as_deref(),
        Some("/sub/")
    );
    assert_eq!(
        format_route_url(
            "/",
            r#"{"routes":{"Home":{"path":"/","query":{"q":"a","q":"b"}}}}"#,
            r#"{"tag":"Home","value":{"a":"first","b":"second"}}"#
        )
        .as_deref(),
        Some("/?q=second")
    );

    // External URL parity: lowercase allowed_hosts only, reject non-ASCII / unsafe chars in rest.
    let upper_hosts = vec!["DOCS.EXAMPLE.COM".to_owned()];
    assert_eq!(
        validate_external_url("https://docs.example.com/guide", &upper_hosts),
        None
    );
    let lower_hosts = vec!["docs.example.com".to_owned()];
    assert_eq!(
        validate_external_url("https://docs.example.com/caf\u{00e9}", &lower_hosts),
        None
    );
    assert_eq!(
        validate_external_url("https://docs.example.com/<script>", &lower_hosts),
        None
    );
    assert_eq!(
        validate_external_url("https://docs.example.com/\"quote\"", &lower_hosts),
        None
    );

    // Runtime lifecycle guards:
    // 1. dispatch_event rejected in ssr_mode with ERR_INVALID_TAG.
    // 2. set_dom_prefix rejected during hydrating with ERR_INVALID_TAG.
    // 3. dispose() clears ssr_context and dom_prefix.
    let mut actor = empty_actor("guard");
    actor.view = vec![Node::Element {
        tag: "img".to_owned(),
        attributes: vec![
            ("id".to_owned(), "hero".to_owned()),
            ("src".to_owned(), "logo".to_owned()),
        ],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children: vec![],
    }];
    let program = Program {
        actors: vec![actor],
        ..Program::default()
    };
    let ctx = SsrContext {
        base_path: "/x".to_owned(),
        profile: "web-uix-1".to_owned(),
        assets: vec![("logo".to_owned(), "logo.png".to_owned())],
        ..SsrContext::default()
    };
    let mut rt = load_runtime(&program, Some(&ctx));
    assert_eq!(rt.set_dom_prefix("pref"), 0);
    assert_eq!(rt.mount_ssr(), 0);
    let f1 = decode_ssr_frame(rt.output()).unwrap();
    assert!(f1.chunks[0].html.contains(r#"id="pref-w-0--hero""#));
    assert!(f1.chunks[0].html.contains(r#"src="/x/logo.png""#));

    let ev = encode_event_input(&EventInput::DomEvent {
        listener_id: 1,
        payload: EventPayload::None { mods: 0 },
    });
    let len = rt.set_input_bytes(&ev).unwrap();
    assert_eq!(rt.dispatch_event_from_input(len), ERR_INVALID_TAG);

    // dispose() clears ssr_context & dom_prefix!
    assert_eq!(rt.dispose(), 0);
    let wir = encode_program(&program);
    let wlen = rt.set_input_bytes(&wir).unwrap();
    assert_eq!(rt.load_program_from_input(wlen), 1);
    assert_eq!(rt.mount_ssr(), 0);
    let f2 = decode_ssr_frame(rt.output()).unwrap();
    assert!(
        f2.chunks[0].html.contains(r#"id="w-0--hero""#),
        "dom_prefix must be cleared by dispose(): {}",
        f2.chunks[0].html
    );
    assert!(
        f2.chunks[0].html.contains(r#"src="logo""#),
        "ssr_context must be cleared by dispose(): {}",
        f2.chunks[0].html
    );

    // set_dom_prefix rejected during hydrating phase (after hydrate_prepare).
    let mut rt_h = load_runtime(&program, None);
    assert_eq!(rt_h.hydrate_prepare(), 0);
    assert_eq!(rt_h.set_dom_prefix("late"), ERR_INVALID_TAG);

    // SSR frame / context byte limits:
    // - SsrChunk.html > MAX_STR_BYTES (4 MiB) succeeds under Bounded up to MAX_INPUT_BYTES (16 MiB).
    let big_html = "a".repeat(MAX_STR_BYTES + 1024);
    let big_frame = encode_ssr_frame(
        &[SsrChunk {
            actor_idx: 0,
            slot_id: "a0".to_owned(),
            actor_name: "big".to_owned(),
            html: big_html.clone(),
        }],
        &[],
        TelemetryStats::default(),
    );
    let dec_big = decode_ssr_frame(&big_frame).expect("decode >4MiB HTML chunk");
    assert_eq!(dec_big.chunks[0].html.len(), big_html.len());

    // - Oversized (> MAX_INPUT_BYTES) rejected by decode_ssr_context and decode_ssr_frame,
    //   but accepted by decode_ssr_frame_with_profile(..., ValueProfile::Complete).
    let huge_html = "b".repeat(MAX_INPUT_BYTES + 64);
    let huge_frame = encode_ssr_frame(
        &[SsrChunk {
            actor_idx: 0,
            slot_id: "a0".to_owned(),
            actor_name: "huge".to_owned(),
            html: huge_html.clone(),
        }],
        &[],
        TelemetryStats::default(),
    );
    assert_eq!(decode_ssr_frame(&huge_frame), Err(ERR_LIMIT_EXCEEDED));
    let dec_huge = decode_ssr_frame_with_profile(&huge_frame, ValueProfile::Complete)
        .expect("Complete profile allows >16MiB SSR frame");
    assert_eq!(dec_huge.chunks[0].html.len(), huge_html.len());

    let huge_ctx = vec![0u8; MAX_INPUT_BYTES + 1];
    assert_eq!(decode_ssr_context(&huge_ctx), Err(ERR_LIMIT_EXCEEDED));
}
