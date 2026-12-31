#[path = "support/fold_join.rs"]
mod fixture;
#[path = "support/flow_contract.rs"]
mod flow;

use serde_json::json;
use wodget::{
    check::Policy,
    ide::{IdeEngine, WorkspaceSnapshot},
    language::formatter,
    parser, wasm,
    web::profile::Profile,
};

fn app(expression: &str, ty: &str) -> String {
    format!(
        r#"app "Sales" {{ layout workspace;
      record Deal {{ id: number; name: text; tag: option<text>; }}
      record Group {{ key: text; items: list<Deal>; }}
      fn let(s:text)->text=s;
      fn with(s:text)->text=s;
      actor main {{
        state rows:list<Deal>=[{{id:1,name:"A",tag:"old"}}];
        state row:Deal={{id:2,name:"B",tag:null}};
        derive result:{ty}={expression};
        view {{<p>Deals</p>}}
      }}
    }}"#
    )
}

fn both(src: &str, p: &Policy) {
    let formatted = formatter::format(src).unwrap();
    assert_eq!(formatter::format(&formatted).unwrap(), formatted);
    let parsed = parser::parse(&formatted).unwrap();
    for profile in [Profile::Legacy, Profile::Uix1] {
        let checked = wodget::check::check_profile(&parsed, p, profile).unwrap();
        wodget::web::emit(&checked);
        wasm::emit(&checked).unwrap();
    }
}

#[test]
fn nominal_updates_and_lexical_scope() {
    for (expr, ty) in [
        (
            "let next = row with { name: let(with(row.name)), tag: null } in next.name",
            "text",
        ),
        (
            "let g = group_by::<Group>(rows,r=>r.name) in flat_map(g, bucket=>bucket.items)",
            "list<Deal>",
        ),
        (
            "map_option(item_at(rows,0),r=>r with {id: 3})",
            "option<Deal>",
        ),
        ("filter_map(rows, r=>r.tag)", "list<text>"),
        ("let x = row.id in let y = x+1 in y*x", "number"),
        ("group_by(rows,r=>r.name)", "list<Group>"),
        ("row with { id: 3 } with { name: \"C\" }", "Deal"),
        ("let x = row in map(rows,r=>r with {id:x.id})", "list<Deal>"),
    ] {
        let src = app(expr, ty);
        both(&src, &fixture::policy(&src));
    }
}

#[test]
fn checked_diagnostics_for_bindings_results_and_keys() {
    let policy = fixture::policy(&app("row", "Deal"));
    for (expr, code) in [
        ("row with { bad: 1 }", "UNKNOWN_FIELD"),
        ("row with { id: 1, id: 2 }", "DUPLICATE"),
        ("row with { id: true }", "TYPE"),
        ("row.name with { id: 1 }", "TYPE"),
        ("patch Deal {id: 1} with {id: 2}", "TYPE"),
        ("let x = 1 in let x = 2 in x", "DUPLICATE"),
        ("let row = 1 in row", "DUPLICATE"),
        ("let x = null in x", "TYPE"),
        ("let x = [] in x", "TYPE"),
        ("map_option(row.tag,t=>row.tag)", "TYPE"),
        ("and_then(row.tag,t=>t)", "TYPE"),
        ("flat_map(rows,d=>d.name)", "TYPE"),
        ("filter_map(rows,d=>d.id)", "TYPE"),
        ("group_by::<Group>(rows,d=>d.id)", "TYPE"),
        ("group_by(rows,d=>d)", "TYPE"),
        ("add_months(row.name,1)", "TYPE"),
        ("checked_sub(row.id,row.id)", "TYPE"),
        ("replace(row.name,0,row.name)", "TYPE"),
    ] {
        let src = app(expr, "number");
        let err = wodget::compile(&src, &policy).err().unwrap();
        assert_eq!(err.code, code, "{expr}: {err}");
        assert_eq!(err.line, 9, "{expr}: {err}");
        let key = match expr {
            "row with { bad: 1 }" => Some("bad"),
            "row with { id: 1, id: 2 }" => Some("id: 2"),
            "let row = 1 in row" => Some("row ="),
            _ => None,
        };
        if let Some(key) = key {
            assert_eq!(
                err.column,
                src.lines().nth(8).unwrap().find(key).unwrap() + 1,
                "{expr}"
            );
        }
    }
}

#[test]
fn copy_base_survives_component_substitution() {
    let src = app("row","Deal")
        .replace("actor main",r#"component Preview {prop deal:Deal;
          view {<p>{let updated = deal with { name:"Sold" } in updated.name + text(updated.id)}</p>}}
          actor main"#)
        .replace("<p>Deals</p>","<Preview deal={row}></Preview>");
    both(&src, &fixture::policy(&src));
}

#[test]
fn modules_formatting_and_editor_follow_the_binder() {
    let src = app(
        "let chosen = row with { name: \"C\" } in chosen.name",
        "text",
    );
    let mut s = WorkspaceSnapshot::new();
    s.set_file("app.wodget", &src).unwrap();
    s.set_entry("app.wodget").unwrap();
    let mut ide = IdeEngine::new(s);
    let line = src.lines().nth(8).unwrap();
    let def = ide.goto_definition("app.wodget", 9, line.rfind("chosen").unwrap() + 1);
    assert_eq!(def.len(), 1, "{def:?}");
    assert_eq!(def[0].span.start_col, line.find("chosen").unwrap() + 1);
    for col in [line.find("name:").unwrap(), line.rfind("name").unwrap()] {
        let def = ide.goto_definition("app.wodget", 9, col + 1);
        assert_eq!(def.len(), 1, "{def:?}");
        assert_eq!(def[0].span.start_line, 2);
    }
    let library = r#"module { export record R {id:number;} export fn bump(r:R)->R=let k=r.id+1 in r with {id:k}; }"#;
    let entry = r#"app "Module" {import {R,bump} from "./ops.wodget"; layout workspace;
      actor main {state r:R={id:1};derive result:R=bump(r);view{<p>{result.id}</p>}}}"#;
    let files = [
        ("app.wodget".into(), entry.into()),
        ("ops.wodget".into(), library.into()),
    ]
    .into();
    let linked = wodget::modules::link("app.wodget", &files).unwrap();
    let policy=Policy::from_json(r#"{"schema_version":3,"actors":{"main":{"reads":[],"uses":[]}},"capabilities":{},"data":{}}"#).unwrap();
    let checked = linked.check(&policy).unwrap();
    wasm::emit(&checked).unwrap();
}

#[test]
fn grouping_is_scoped_to_visible_types() {
    let policy=Policy::from_json(r#"{"schema_version":3,"actors":{"main":{"reads":[],"uses":[]}},"capabilities":{},"data":{}}"#).unwrap();
    let library = r#"module {
        record Hidden { key:number;items:list<number>; }
        export fn count(xs:list<number>)->number=length(group_by(xs,x=>x));
    }"#;
    for (declaration, accepted) in [
        ("", false),
        ("record Bucket { key:number;items:list<number>; }", true),
        (
            "record B {key:number;items:list<number>;} record C {key:number;items:list<number>;}",
            false,
        ),
    ] {
        let entry = format!(
            r#"app "Scoped" {{import {{count}} from "./ops.wodget"; layout workspace;
          {declaration}
          actor main {{state xs:list<number>=[1];derive result:number=count(xs)+length(group_by(xs,x=>x));view{{<p>{{result}}</p>}}}}}}"#
        );
        let files = [
            ("app.wodget".into(), entry),
            ("ops.wodget".into(), library.into()),
        ]
        .into();
        let linked = wodget::modules::link("app.wodget", &files).unwrap();
        let checked = linked.check(&policy);
        if accepted {
            wasm::emit(&checked.unwrap()).unwrap();
        } else {
            let err = checked.err().unwrap();
            assert_eq!(err.code, "TYPE");
            assert!(err.message.contains("group_by"), "{err}");
        }
    }
}

#[test]
fn callback_collisions_agree_across_linking_modes() {
    let policy=Policy::from_json(r#"{"schema_version":3,"actors":{"main":{"reads":[],"uses":[]}},"capabilities":{},"data":{}}"#).unwrap();
    for (name, expr) in [
        ("filter_map", "filter_map(xs,x=>number(text(x)))"),
        ("map_indexed", "map_indexed(xs,(x,i)=>x+i)"),
    ] {
        for (decl, allowed) in [
            (format!("record {name} {{id:number;}}"), true),
            (format!("fn {name}(n:number)->number=n;"), false),
            (format!("type {name}=date;"), false),
        ] {
            for import in ["", r#"import {id} from "./ops.wodget";"#] {
                let entry = format!(
                    r#"app "Callbacks" {{{import}layout workspace;{decl}
                    actor main {{state xs:list<number>=[1];derive result:number=length({expr});view{{<p>{{result}}</p>}}}}}}"#
                );
                let files = [
                    ("app.wodget".into(), entry),
                    (
                        "ops.wodget".into(),
                        "module {export fn id(x:number)->number=x;}".into(),
                    ),
                ]
                .into();
                let result = wodget::modules::link("app.wodget", &files)
                    .and_then(|linked| linked.check(&policy).map(|_| ()));
                if allowed {
                    result.unwrap();
                } else {
                    let err = result.unwrap_err();
                    assert!(
                        err.message.contains("inline callback"),
                        "{decl} {import}: {err}"
                    );
                }
            }
        }
    }
}

#[test]
fn editor_tracks_group_names_and_inferred_members() {
    for call in ["group_by::<Bucket>", "group_by"] {
        let src = format!(
            r#"app "Groups" {{layout workspace;
            record Bucket {{key:number;items:list<number>;}}
            record Other {{key:text;items:list<number>;}}
            actor main {{state xs:list<number>=[1];
            derive result:number=fold({call}(xs,x=>x),0,(acc,g)=>acc+length(g.items));
            view{{<p>{{result}}</p>}}}}}}"#
        );
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", &src).unwrap();
        snap.set_entry("app.wodget").unwrap();
        let mut ide = IdeEngine::new(snap);
        let line = src.lines().nth(4).unwrap();
        for token in ["items", "Bucket"] {
            if let Some(at) = line.find(token) {
                let def = ide.goto_definition("app.wodget", 5, at + 1);
                assert_eq!(def.len(), 1, "{token} in {call}: {def:?}");
                assert_eq!(def[0].span.start_line, 2);
                assert_eq!(
                    def[0].span.start_col,
                    src.lines().nth(1).unwrap().find(token).unwrap() + 1
                );
            }
        }
    }
}

#[test]
fn field_and_cardinality_flows_survive_lowering() {
    let policy:Policy=serde_json::from_value(json!({"schema_version":3,"data":{"shared":{"fields":{"value":"number"}}},"capabilities":{"publish":{"store":"shared","field":"value"}},"actors":{"main":{"reads":[],"uses":["publish"]}}})).unwrap();
    let contract = flow::contract(
        vec![
            flow::input("secret", "actor:main/secret"),
            flow::argument("out", "publish", json!([])),
        ],
        &[("no_secret", "secret", "out")],
    );
    for (expr, violates) in [
        ("let x = secret in length(x)", true),
        (
            r#"value_or(map_option(if yes then Pair {a:secret,b:"fixed"} else null,p=>length(p.a)),0)"#,
            true,
        ),
        (
            r#"value_or(map_option(if yes then Pair {a:secret,b:"fixed"} else null,p=>length(p.b)),0)"#,
            false,
        ),
        (
            r#"value_or(map_option(Holder {v:Pair {a:secret,b:"fixed"}}.v,p=>length(p.a)),0)"#,
            true,
        ),
        (
            r#"value_or(map_option(Holder {v:Pair {a:secret,b:"fixed"}}.v,p=>length(p.b)),0)"#,
            false,
        ),
        (
            r#"value_or(and_then(if yes then Pair {a:secret,b:"1"} else null,p=>number(p.a)),0)"#,
            true,
        ),
        (
            r#"value_or(and_then(if yes then Pair {a:secret,b:"1"} else null,p=>number(p.b)),0)"#,
            false,
        ),
        (
            r#"fold(filter_map([1],x=>if yes then Pair {a:secret,b:"fixed"} else null),0,(acc,p)=>acc+length(p.a))"#,
            true,
        ),
        (
            r#"fold(filter_map([1],x=>if yes then Pair {a:secret,b:"fixed"} else null),0,(acc,p)=>acc+length(p.b))"#,
            false,
        ),
        (
            r#"length(filter_map([1],x=>if secret=="" then Pair {a:"a",b:"b"} else null))"#,
            true,
        ),
        ("(Pair {a:secret,b:\"public\"} with {b:\"new\"}).a", true),
        ("(Pair {a:secret,b:\"public\"} with {a:\"new\"}).a", false),
        ("(Pair {a:secret,b:\"public\"} with {a:\"new\"}).b", false),
        ("length(filter_map([1],x=>number(secret)))", true),
        (
            "length(flat_map([1],x=>if secret==\"\" then [1] else [1,2]))",
            true,
        ),
        (
            "length(group_by::<Grouped>([1,2],x=>if x==1 then secret else \"k\"))",
            true,
        ),
        (
            "if has_value(map_option(number(secret),x=>1)) then 1 else 0",
            true,
        ),
        (
            "if has_value(and_then(item_at([1],0),x=>number(secret))) then 1 else 0",
            true,
        ),
        ("length(filter_map([1],x=>number(\"0\")))", false),
        ("length(group_by::<Grouped>([1,2],x=>\"k\"))", false),
        ("length(replace(\"abc\",\"a\",secret))", true),
    ] {
        let number = if expr.starts_with("(Pair") {
            format!("length({expr})")
        } else {
            expr.to_owned()
        };
        let src = format!(
            r#"app "Flow" {{layout workspace;
        record Pair {{a:text;b:text;}} record Grouped {{key:text;items:list<number>;}}
        data shared {{value:number=0;}} capability publish writes shared.value;
        record Holder {{v:option<Pair>;}}
        actor main {{uses publish;state secret:text="";state yes:bool=true;action send(){{invoke publish({number});}}
        view{{<input type="text" input="secret" bind:value={{secret}}><button on:click={{send()}}>Send</button>}}}}}}"#
        );
        let program = parser::parse(&src).unwrap();
        if violates {
            flow::violated(&program, &policy, Profile::Legacy, &contract);
        } else {
            flow::passed(&program, &policy, Profile::Legacy, &contract);
        }
    }
}

#[test]
fn invoice_and_crm_compile() {
    let src = include_str!("../fixtures/language/functional/app.wodget");
    both(
        src,
        &Policy::from_json(include_str!("../fixtures/language/functional/policy.json")).unwrap(),
    );
    let crm = include_str!("../examples/crm-board/app.wodget");
    let policy = Policy::from_json(include_str!("../examples/crm-board/policy.json")).unwrap();
    wasm::compile_wasm(crm, &policy, Profile::Uix1, &Default::default()).unwrap();
}

// Test-only F3 trials. Compare stable one-pass alternatives to the two
// queries on the actual Sales desk rows. No new language surface.
fn trial(rows: &[(&str, &str)]) -> (usize, usize) {
    use std::collections::BTreeMap;
    let mut index = BTreeMap::new();
    let mut open = vec![];
    let mut won = vec![];
    for (i, (id, stage)) in rows.iter().enumerate() {
        if *stage == "Open" {
            open.push(i)
        } else {
            won.push(i)
        }
        index.entry(id).or_insert(i);
    }
    for (is_open, part) in [(true, open), (false, won)] {
        let filtered: Vec<_> = rows
            .iter()
            .enumerate()
            .filter_map(|(i, (_, s))| ((*s == "Open") == is_open).then_some(i))
            .collect();
        assert_eq!(part, filtered);
    }
    let mut comparisons = 0;
    for (id, _) in rows {
        let first = rows.iter().position(|(key, _)| {
            comparisons += 1;
            key == id
        });
        assert_eq!(index.get(id).copied(), first);
    }
    (index.len(), comparisons)
}

#[test]
fn sales_partition_and_first_match_index_trials() {
    use wodget::ast::Value;
    let program = parser::parse(include_str!("../fixtures/language/workflows/app.wodget")).unwrap();
    let deals = program.actors[0]
        .state
        .iter()
        .find(|s| s.field.name == "deals")
        .unwrap();
    let Value::List(items) = &deals.field.initial else {
        panic!()
    };
    let mut rows: Vec<_> = items
        .iter()
        .map(|item| {
            let Value::Object(fields) = item else {
                panic!()
            };
            let (Value::Text(id), Value::Text(stage)) = (&fields["id"], &fields["stage"]) else {
                panic!()
            };
            (id.as_str(), stage.as_str())
        })
        .collect();
    assert_eq!(trial(&rows), (3, 6));
    rows.push(("a", "Won"));
    assert_eq!(trial(&rows), (3, 7));
}

#[test]
fn synthetic_bulk_lookup_trial() {
    let keys: Vec<_> = (0..1000).map(|i| i.to_string()).collect();
    let rows: Vec<_> = keys.iter().map(|key| (key.as_str(), "Open")).collect();
    assert_eq!(trial(&rows), (1000, 500500));
}
