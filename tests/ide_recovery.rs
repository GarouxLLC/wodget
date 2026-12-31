use std::collections::BTreeMap;
use wodget::ast::{Span, Type};
use wodget::check::{self, ActorPolicy, CapPolicy, DataPolicy, Policy};
use wodget::language::source::{ByteRange, ScalarPosition, SourceFile, Utf16Position, Utf16Range};
use wodget::modules;
use wodget::parser::{self, MAX_RECOVERY_DIAGNOSTICS};
use wodget::web::profile::Profile;

#[test]
fn recovering_lexer_and_parser_preserve_tokens_and_nested_styles() {
    let source = r#"
app "Styles" {
  layout workspace;
  tokens { --gap: 8px; }
  component Card {
    scoped style { .card { padding: var(--gap); } }
    view { <p class="card">Card</p> }
  }
  actor main {
    isolated_style;
    style { .panel { margin: 0px; } }
    scoped style { .label { padding: var(--gap); } }
    view { <p class="label">Label</p> }
  }
}
"#;
    parser::parse(source).expect("valid style declarations");
    // Force the IDE's fallback lexer as well as the recovering parser.
    let broken = source.replace("layout workspace;", "layout workspace; ~");
    let (program, diagnostics) = parser::parse_recovering(&broken);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
    assert_eq!(diagnostics[0].code, "LEX_CHARACTER");
    let program = program.unwrap();
    assert_eq!(program.tokens.len(), 1);
    assert!(program.components[0].styles[0].scope_token_requested);
    assert!(program.actors[0].isolated_style);
    assert_eq!(program.actors[0].styles.len(), 2);
    assert!(program.actors[0].styles[1].scope_token_requested);
    assert!(!program.actors[0].view.is_empty());
}

fn base_policy() -> Policy {
    Policy {
        formatting: None,
        document: None,
        scalars: BTreeMap::new(),
        unions: BTreeMap::new(),
        schema_version: check::POLICY_SCHEMA_VERSION,
        data: BTreeMap::from([(
            "shared".into(),
            DataPolicy {
                fields: BTreeMap::from([("count".into(), Type::Number)]),
            },
        )]),
        capabilities: BTreeMap::from([(
            "set_count".into(),
            CapPolicy {
                store: "shared".into(),
                field: "count".into(),
            },
        )]),
        actors: BTreeMap::from([(
            "main".into(),
            ActorPolicy {
                reads: vec!["shared".into()],
                uses: vec!["set_count".into()],
            },
        )]),
        operations: BTreeMap::new(),
        records: BTreeMap::new(),
        providers: BTreeMap::new(),
    }
}

#[test]
fn parser_recovering_reports_five_plus_syntax_errors_and_preserves_partial_ast() {
    let source = r#"app "Broken Syntax Corpus" {
        layout workspace;

        // Error 1: lex error (unexpected character)
        @

        // Valid record before errors
        record GoodBefore {
            id: number;
            title: text;
        }

        // Error 2: broken record field, followed by valid field
        record PartialRecord {
            bad_field : ;
            ok_field: text;
        }

        // Error 3: broken data field, followed by valid field
        data store_a {
            broken: number = ;
            healthy: bool = true;
        }

        // Error 4: broken function syntax
        fn broken_fn(x: number) -> = x + 1;

        // Valid function preserved after errors
        fn add_one(x: number) -> number = x + 1;

        // Error 5 & 6: actor with broken state, broken action statement, and broken template tag/expression
        actor BrokenActor {
            state broken_state: number = ;
            state valid_count: number = 0;

            action update_both() {
                set valid_count = ;
                set valid_count = valid_count + 1;
            }

            view {
                <div>
                    <p class={1 + }>first</p>
                    <span>unclosed
                    <p>tail</p>
                </div>
            }
        }

        // Error 7: component missing view, still retained in partial AST
        component MissingViewCard {
            prop label: text;
        }

        // Valid actor at the end proves full-file recovery
        actor HealthyTail {
            state name: text = "ok";
            view {
                <section>{name}</section>
            }
        }
    }"#;

    let (program, diagnostics) = parser::parse_recovering(source);
    assert!(
        diagnostics.len() >= 6,
        "expected >= 6 syntax/lex diagnostics in one pass, got {}: {diagnostics:#?}",
        diagnostics.len()
    );
    assert!(
        diagnostics.iter().any(|d| d.code == "LEX_CHARACTER"),
        "expected LEX_CHARACTER diagnostic in {diagnostics:#?}"
    );
    for d in &diagnostics {
        assert!(d.line >= 1, "diagnostic missing line: {d:?}");
        assert!(d.column >= 1, "diagnostic missing column: {d:?}");
        assert!(d.range.is_some(), "diagnostic missing byte range: {d:?}");
    }

    let program = program.expect("recovering parser should still return partial AST");
    assert_eq!(program.title, "Broken Syntax Corpus");
    assert!(
        program.records.iter().any(|r| r.name == "GoodBefore"),
        "missing GoodBefore record"
    );
    let partial_record = program
        .records
        .iter()
        .find(|r| r.name == "PartialRecord")
        .expect("PartialRecord should be retained");
    assert!(
        partial_record.fields.iter().any(|f| f.name == "ok_field"),
        "valid field after broken field in PartialRecord should be retained"
    );
    let store_a = program
        .data
        .iter()
        .find(|d| d.name == "store_a")
        .expect("store_a should be retained");
    assert!(
        store_a.fields.iter().any(|f| f.name == "healthy"),
        "valid field after broken field in store_a should be retained"
    );
    assert!(
        program.functions.iter().any(|f| f.name == "add_one"),
        "valid function add_one after broken function should be retained"
    );
    let broken_actor = program
        .actors
        .iter()
        .find(|a| a.name == "BrokenActor")
        .expect("BrokenActor should be retained");
    assert!(
        broken_actor
            .state
            .iter()
            .any(|s| s.field.name == "valid_count"),
        "valid state inside BrokenActor should be retained"
    );
    assert_eq!(
        broken_actor.actions.len(),
        1,
        "action inside BrokenActor should be retained"
    );
    assert_eq!(
        broken_actor.actions[0].body.len(),
        1,
        "valid statement after broken statement in action should be retained"
    );
    assert!(
        !broken_actor.view.is_empty(),
        "recovered template nodes inside BrokenActor should be retained"
    );
    assert!(
        program
            .components
            .iter()
            .any(|c| c.name == "MissingViewCard"),
        "component missing view should still be retained in partial AST"
    );
    assert!(
        program.actors.iter().any(|a| a.name == "HealthyTail"),
        "valid HealthyTail actor at end of file should be retained"
    );

    // Determinism check
    let (_, diagnostics_again) = parser::parse_recovering(source);
    assert_eq!(diagnostics, diagnostics_again);
}

#[test]
fn parser_unit_recovering_handles_broken_module_and_diagnostic_cap() {
    let broken_module = r#"module {
        export record Good { id: number; }
        record Bad { x: ; y: text; }
        export fn bad_fn(a: ) -> text = "x";
        export fn ok_fn(a: text) -> text = a;
    }"#;
    let (unit, diags) = parser::parse_unit_recovering(broken_module);
    assert!(
        diags.len() >= 2,
        "expected >= 2 diagnostics, got {diags:#?}"
    );
    let unit = unit.expect("module should recover partial Unit");
    assert!(unit.library);
    assert!(unit.program.records.iter().any(|r| r.name == "Good"));
    assert!(unit.program.functions.iter().any(|f| f.name == "ok_fn"));

    // Pathological input with 350+ errors must be deterministically capped <= MAX_RECOVERY_DIAGNOSTICS
    let mut pathological = String::from("app \"Cap\" {\nlayout workspace;\n");
    for i in 0..350 {
        pathological.push_str(&format!("record R{i} {{ bad: ; }}\n"));
    }
    pathological.push_str("actor ok { view { <div>hi</div> } }\n}\n");
    let (prog, cap_diags) = parser::parse_recovering(&pathological);
    assert!(prog.is_some());
    assert!(
        cap_diags.len() <= MAX_RECOVERY_DIAGNOSTICS,
        "diagnostics must be capped at {MAX_RECOVERY_DIAGNOSTICS}, got {}",
        cap_diags.len()
    );
    assert_eq!(cap_diags.len(), MAX_RECOVERY_DIAGNOSTICS);
}

#[test]
fn checker_recovering_reports_five_plus_semantic_policy_dom_errors_in_one_pass() {
    let source = r#"app "Semantic Multi-Error" {
        layout workspace;

        // Error 1: unapproved data compartment
        data rogue_store {
            val: number = 1;
        }

        // Error 2: approved data store with wrong initializer type
        data shared {
            count: number = "not_a_number";
        }

        // Error 3: unapproved capability
        capability rogue_cap writes shared.count;

        capability set_count writes shared.count;

        // Error 4: function return type mismatch
        fn bad_ret(x: number) -> text = x + 1;

        // Approved actor with multiple independent semantic & DOM errors
        actor main {
            reads shared, rogue_store;
            uses set_count, rogue_cap;

            state count: number = 0;
            state label: text = "hello";

            // Error 5: derived type mismatch
            derive wrong_derive: bool = count + 1;

            // Error 6: unresolved identifier in chain (must NOT cascade on .foo.bar or + 1)
            derive missing_chain: number = nonexistent_var.foo.bar + 1;

            // Error 7 & 8: two independent statement errors in the same action
            action broken_action() {
                set no_such_state = 42;
                set count = "wrong_type";
            }

            // Error 9, 10, 11: disallowed DOM tag, unknown action, invalid dynamic attr type
            view {
                <div>
                    <script>alert</script>
                    <button on:click={does_not_exist()}>Click</button>
                    <p title={count}>{label}</p>
                </div>
            }
        }

        // Error 12: unapproved actor whose internal body is STILL checked (Error 13: bad DOM tag)
        actor rogue_actor {
            state x: number = "bad_init";
            view {
                <iframe src="https://example.com"></iframe>
            }
        }
    }"#;

    let program = parser::parse(source).expect("test corpus must parse cleanly");
    let policy = base_policy();
    let result = check::check_profile_recovering(&program, &policy, Profile::Uix1);

    assert!(result.checked.is_none());
    assert!(
        result.diagnostics.len() >= 10,
        "expected >= 10 independent diagnostics in one pass, got {}: {:#?}",
        result.diagnostics.len(),
        result.diagnostics
    );

    let codes: Vec<&str> = result.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(
        codes.contains(&"DATA_AUTHORITY"),
        "missing DATA_AUTHORITY in {codes:?}"
    );
    assert!(
        codes.contains(&"CAP_AUTHORITY"),
        "missing CAP_AUTHORITY in {codes:?}"
    );
    assert!(
        codes.contains(&"ACTOR_AUTHORITY"),
        "missing ACTOR_AUTHORITY in {codes:?}"
    );
    assert!(
        codes.contains(&"READ_DENIED"),
        "missing READ_DENIED in {codes:?}"
    );
    assert!(
        codes.contains(&"CAP_DENIED"),
        "missing CAP_DENIED in {codes:?}"
    );
    assert!(
        codes.contains(&"UNKNOWN_STATE"),
        "missing UNKNOWN_STATE in {codes:?}"
    );
    assert!(
        codes.contains(&"UNKNOWN_ACTION"),
        "missing UNKNOWN_ACTION in {codes:?}"
    );
    assert!(codes.contains(&"DOM_TAG"), "missing DOM_TAG in {codes:?}");
    assert!(
        codes.contains(&"TYPE") || codes.contains(&"UIX_ATTRIBUTE_TYPE"),
        "missing type error in {codes:?}"
    );

    // Every diagnostic has valid source span info
    for d in &result.diagnostics {
        assert!(d.line >= 1, "diagnostic missing line: {d:?}");
        assert!(d.column >= 1, "diagnostic missing column: {d:?}");
    }

    // Partial symbol metadata is retained for IDE hover/completion even with errors
    assert!(result.symbols.actors.contains_key("main"));
    assert!(result.symbols.actors.contains_key("rogue_actor"));
    assert_eq!(
        result.symbols.actors["main"].state.get("count"),
        Some(&Type::Number)
    );
    assert!(result.symbols.functions.contains_key("bad_ret"));

    // Deterministic ordering across runs
    let result2 = check::check_profile_recovering(&program, &policy, Profile::Uix1);
    assert_eq!(result.diagnostics, result2.diagnostics);
}

#[test]
fn checker_recovering_suppresses_cascading_noise_after_unresolved_identifier() {
    let source = r#"app "Cascade Suppression" {
        layout workspace;
        actor main {
            state x: number = 1;
            derive d: number = unknown_ident.nested.deeper + 1;
            view {
                <div>{d}</div>
            }
        }
    }"#;

    let program = parser::parse(source).unwrap();
    let policy = Policy {
        formatting: None,
        document: None,
        scalars: BTreeMap::new(),
        unions: BTreeMap::new(),
        schema_version: check::POLICY_SCHEMA_VERSION,
        data: BTreeMap::new(),
        capabilities: BTreeMap::new(),
        actors: BTreeMap::from([(
            "main".into(),
            ActorPolicy {
                reads: vec![],
                uses: vec![],
            },
        )]),
        operations: BTreeMap::new(),
        records: BTreeMap::new(),
        providers: BTreeMap::new(),
    };

    let result = check::check_profile_recovering(&program, &policy, Profile::Uix1);
    assert!(result.checked.is_none());
    assert_eq!(
        result.diagnostics.len(),
        1,
        "expected exactly 1 diagnostic with zero cascading noise, got: {:#?}",
        result.diagnostics
    );
    assert_eq!(result.diagnostics[0].code, "UNKNOWN_STATE");
}

#[test]
fn modules_link_recovering_collects_errors_across_multiple_files() {
    let mut sources = BTreeMap::new();
    sources.insert(
        "app.wodget".into(),
        r#"app "MultiFile" {
            import { GoodRec, MissingExport } from "./a.wodget";
            import { helper } from "./b.wodget";
            import { ghost } from "./missing.wodget";
            layout workspace;
            actor main {
                state label: text = "ok";
                view { <div>{label}</div> }
            }
        }"#
        .into(),
    );
    sources.insert(
        "a.wodget".into(),
        r#"module {
            export record GoodRec { id: number; }
            record BrokenA { bad: ; }
        }"#
        .into(),
    );
    sources.insert(
        "b.wodget".into(),
        r#"module {
            export fn helper(x: number) -> number = x + 1;
            fn broken_b(y: ) -> text = "hi";
        }"#
        .into(),
    );

    let (linked, diagnostics) = modules::link_recovering("app.wodget", &sources);
    assert!(
        linked.is_some(),
        "entry app is valid enough to produce a partial LinkedProgram"
    );
    assert!(
        diagnostics.len() >= 4,
        "expected diagnostics across app.wodget, a.wodget, b.wodget, and missing.wodget; got {diagnostics:#?}"
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d.source.as_deref() == Some("a.wodget") && d.code == "PARSE"),
        "expected parse diagnostic from a.wodget in {diagnostics:#?}"
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d.source.as_deref() == Some("b.wodget") && d.code == "PARSE"),
        "expected parse diagnostic from b.wodget in {diagnostics:#?}"
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d.source.as_deref() == Some("app.wodget") && d.code == "MODULE_EXPORT"),
        "expected MODULE_EXPORT diagnostic in app.wodget in {diagnostics:#?}"
    );
    assert!(
        diagnostics.iter().any(|d| d.code == "MODULE_NOT_FOUND"),
        "expected MODULE_NOT_FOUND diagnostic in {diagnostics:#?}"
    );
}

#[test]
fn multibyte_utf8_utf16_position_and_span_conversion_accuracy() {
    let source = "app \"Hello 😀世界\" {\n  layout workspace;\n  actor main {\n    state s: text = \"𝄞é\";\n    view { <div>{s}</div> }\n  }\n}\n";
    let file = SourceFile::new("app.wodget".into(), source);

    // Line 0: `app "Hello 😀世界" {`
    // 'a'(0) 'p'(1) 'p'(2) ' '(3) '"'(4) 'H'(5) 'e'(6) 'l'(7) 'l'(8) 'o'(9) ' '(10)
    // '😀'(bytes 11..15, UTF-16 cols 11..13)
    // '世'(bytes 15..18, UTF-16 col 13..14)
    // '界'(bytes 18..21, UTF-16 col 14..15)
    assert_eq!(
        file.utf16_position(11),
        Some(Utf16Position {
            line: 0,
            character: 11
        })
    );
    assert_eq!(
        file.utf16_position(15),
        Some(Utf16Position {
            line: 0,
            character: 13
        })
    );
    assert_eq!(
        file.utf16_position(18),
        Some(Utf16Position {
            line: 0,
            character: 14
        })
    );
    assert_eq!(
        file.utf16_position(21),
        Some(Utf16Position {
            line: 0,
            character: 15
        })
    );

    // Round-trip every char boundary in the entire file
    for (offset, _) in source.char_indices() {
        let pos = file.utf16_position(offset).expect("char boundary valid");
        assert_eq!(file.offset_from_utf16_position(pos), Some(offset));
        let scalar = file.utf16_to_scalar(pos).expect("utf16->scalar valid");
        assert_eq!(file.scalar_to_utf16(scalar), Some(pos));
    }

    // Surrogate interior rejected strictly, clamped safely
    assert_eq!(
        file.offset_from_utf16_position(Utf16Position {
            line: 0,
            character: 12
        }),
        None
    );
    assert_eq!(
        file.offset_from_utf16_clamped(Utf16Position {
            line: 0,
            character: 12
        }),
        11
    );

    // Range conversion on actual parsed AST span after surrogate characters
    let program = parser::parse(source).unwrap();
    let state_span: Span = program.actors[0].state[0].field.span;
    let utf16_range = file
        .utf16_range_for_span(state_span)
        .expect("state span converts to UTF-16 range");
    let back = file
        .byte_range_from_utf16(utf16_range)
        .expect("UTF-16 range converts back to byte range");
    assert_eq!(Some(back), state_span.range);
    assert_eq!(
        file.utf16_range(ByteRange { start: 11, end: 21 }),
        Some(Utf16Range {
            start: Utf16Position {
                line: 0,
                character: 11
            },
            end: Utf16Position {
                line: 0,
                character: 15
            },
        })
    );
    assert_eq!(
        file.scalar_to_utf16(ScalarPosition {
            line: 1,
            column: 13
        }),
        Some(Utf16Position {
            line: 0,
            character: 13
        })
    );
}

#[test]
fn existing_fail_fast_parse_check_and_link_behavior_is_unchanged() {
    let valid = r#"app "Valid" {
        layout workspace;
        data shared { count: number = 0; }
        capability set_count writes shared.count;
        actor main {
            reads shared;
            uses set_count;
            action inc() {
                invoke set_count(shared.count + 1);
            }
            view {
                <button on:click={inc()}>{shared.count}</button>
            }
        }
    }"#;
    let policy = base_policy();

    // Fail-fast parse & check succeed
    let program = parser::parse(valid).expect("valid app parses");
    let checked = check::check_profile(&program, &policy, Profile::Uix1).expect("valid app checks");
    assert!(checked.warnings.is_empty());

    // Recovering mode also returns clean Ok/Some with zero diagnostics
    let (rec_prog, parse_diags) = parser::parse_recovering(valid);
    assert!(parse_diags.is_empty());
    let rec_prog = rec_prog.unwrap();
    let rec_check = check::check_profile_recovering(&rec_prog, &policy, Profile::Uix1);
    assert!(rec_check.diagnostics.is_empty());
    assert!(rec_check.checked.is_some());

    // Fail-fast parse still fails on first error
    let broken_syntax = r#"app "Bad" { record A { x: ; } record B { y: ; } }"#;
    assert_eq!(parser::parse(broken_syntax).unwrap_err().code, "PARSE");

    // Fail-fast check_profile still fails fast on first error
    let broken_sem = r#"app "BadSem" {
        layout workspace;
        actor main {
            state x: number = "bad";
            view { <script>x</script> }
        }
    }"#;
    let broken_prog = parser::parse(broken_sem).unwrap();
    let err = check::check_profile(&broken_prog, &policy, Profile::Uix1)
        .err()
        .expect("fail-fast check_profile must return Err");
    assert_eq!(err.code, "TYPE");

    // Fail-fast modules::link still returns Err on missing module
    let mut sources = BTreeMap::new();
    sources.insert(
        "app.wodget".into(),
        r#"app "Missing" { import { X } from "./nope.wodget"; layout workspace; actor main { view { <div>hi</div> } } }"#
            .into(),
    );
    assert_eq!(
        modules::link("app.wodget", &sources).err().unwrap().code,
        "MODULE_NOT_FOUND"
    );
}
