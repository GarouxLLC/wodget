//! L2 author workflows and L3–L4 language conformance. See docs/language-conformance.md.
#[path = "support/language_browser.rs"]
mod browser;
#[path = "support/chromium.rs"]
mod chromium;
use actor_wasm_runtime::{
    ir_bin::{Expr, decode_program},
    vm::Vm,
};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
};
use wodget::{
    check::Policy,
    wasm::{ValueProfile, WasmBundle, WasmEmitOptions, compile_wasm},
    web::profile::Profile,
};

const WORKFLOW: &str = include_str!("../../../fixtures/language/workflows/app.wodget");
const SALES_POLICY: &str = include_str!("../../../fixtures/language/workflows/policy.json");
const TEMPLATE: &str = include_str!("../../../fixtures/language/bounds/app.wodget.in");
const POLICY: &str = include_str!("../../../fixtures/language/bounds/policy.json");
const CASES: &str = include_str!("../../../fixtures/language/bounds/cases.json");
const DIFFERENCES: &str =
    include_str!("../../../fixtures/language/bounds/known-vm-differences.json");

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Value(Value),
    Error(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    id: String,
    expr: String,
    #[serde(rename = "type")]
    ty: String,
    reads: BTreeSet<String>,
    limit: String,
    expect: Outcome,
    raised: Option<Outcome>,
    complete: Option<Outcome>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Gate {
    Baseline,
    Strict,
    Release,
}

impl Gate {
    fn selected() -> Self {
        let mode = env::var("WODGET_CONFORMANCE_MODE").unwrap_or_default();
        let legacy = env::var_os("WODGET_STRICT_CONFORMANCE").is_some();
        match (mode.as_str(), legacy) {
            ("" | "baseline", false) => Self::Baseline,
            ("", true) | ("strict", _) => Self::Strict,
            ("release", _) => Self::Release,
            _ => panic!("invalid or conflicting conformance settings: {mode:?}"),
        }
    }

    fn exceptions(
        self,
        cases: &[Case],
        inventory: &str,
    ) -> Result<BTreeMap<String, Outcome>, String> {
        if self == Self::Strict {
            return Ok(BTreeMap::new());
        }
        let differences: BTreeMap<String, Outcome> =
            serde_json::from_str(inventory).map_err(|e| e.to_string())?;
        if self == Self::Release && !differences.is_empty() {
            return Err(format!(
                "release requires an empty VM exception inventory: {:?}",
                differences.keys()
            ));
        }
        for (id, actual) in &differences {
            let case = cases
                .iter()
                .find(|c| c.id == *id)
                .ok_or_else(|| format!("orphaned VM exception {id}"))?;
            if case.expect == *actual {
                return Err(format!("redundant VM exception {id}"));
            }
        }
        Ok(differences)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Settings {
    Default,
    Raised,
    Complete,
    Reduced,
    ShortText,
}

const SETTINGS: [Settings; 4] = [
    Settings::Default,
    Settings::Raised,
    Settings::Complete,
    Settings::Reduced,
];

impl Settings {
    fn limits(self) -> wodget::limits::CompilerLimits {
        let mut limits = wodget::limits::CompilerLimits::default();
        if self == Self::Raised {
            limits.set("list_items", 1001).unwrap();
            limits.set("text_bytes", 4097).unwrap();
            limits.set("named_text_bytes", 400001).unwrap();
        } else if self == Self::ShortText {
            limits.set("text_bytes", 16).unwrap();
        } else if self == Self::Reduced {
            limits.set("value_nodes", 32).unwrap();
            limits.set("value_depth", 1).unwrap();
            limits.set("value_bytes", 128).unwrap();
        }
        limits
    }
}

fn cases(settings: Settings) -> Vec<Case> {
    if settings == Settings::Reduced {
        return serde_json::from_str(include_str!(
            "../../../fixtures/language/bounds/reduced.json"
        ))
        .unwrap();
    }
    let mut cases: Vec<Case> = serde_json::from_str(CASES).unwrap();
    cases.extend(
        serde_json::from_str::<Vec<Case>>(include_str!(
            "../../../fixtures/language/bounds/functional.json"
        ))
        .unwrap(),
    );
    for case in &mut cases {
        let expected = match settings {
            Settings::Default => None,
            Settings::Raised => case.raised.take(),
            Settings::Complete => case.complete.take(),
            Settings::Reduced | Settings::ShortText => unreachable!(),
        };
        if let Some(outcome) = expected {
            case.expect = outcome;
        }
    }
    let ids: BTreeSet<_> = cases.iter().map(|c| &c.id).collect();
    assert!(!cases.is_empty());
    assert_eq!(ids.len(), cases.len());
    cases
}

// Accumulate failures across targets so one disagreement cannot mask another.
fn compare(
    target: &str,
    cases: &[Case],
    actual: Vec<Outcome>,
    exceptions: &BTreeMap<String, Outcome>,
) -> Vec<String> {
    assert_eq!(cases.len(), actual.len());
    let mut failed = Vec::new();
    for (case, got) in cases.iter().zip(actual) {
        let expected = exceptions.get(&case.id).unwrap_or(&case.expect);
        if got != *expected {
            failed.push(format!(
                "{target} {} ({}) expected {expected:?}, got {got:?}",
                case.id, case.limit
            ));
        } else if got != case.expect {
            eprintln!(
                "{target} {} known difference: proposed {:?}, got {got:?}",
                case.id, case.expect
            );
        }
    }
    failed
}

#[test]
fn acceptance_modes_separate_repairs_from_baseline_drift() {
    let row = &[Case {
        id: "example".into(),
        expr: "".into(),
        ty: "number".into(),
        reads: BTreeSet::new(),
        limit: "example".into(),
        expect: Outcome::Error("VALUE_REJECTED".into()),
        raised: None,
        complete: None,
    }];
    let known = r#"{"example":{"value":1001}}"#;
    let old = || vec![Outcome::Value(serde_json::json!(1001))];
    let repaired = || vec![Outcome::Error("VALUE_REJECTED".into())];
    let baseline = Gate::Baseline.exceptions(row, known).unwrap();
    assert!(compare("VM", row, old(), &baseline).is_empty());
    assert!(!compare("VM", row, repaired(), &baseline).is_empty());
    let strict = Gate::Strict.exceptions(row, known).unwrap();
    assert!(!compare("VM", row, old(), &strict).is_empty());
    assert!(compare("VM", row, repaired(), &strict).is_empty());
    assert!(Gate::Release.exceptions(row, known).is_err());
    let release = Gate::Release.exceptions(row, "{}").unwrap();
    assert!(compare("VM", row, repaired(), &release).is_empty());
    assert!(!compare("VM", row, old(), &release).is_empty());
}

// Keep failures independent. Native probes evaluate one typed derive at a time.
// A real app runs each expression only when its own button is pressed.
fn bounds_app(cases: &[Case], native: bool, settings: Settings) -> String {
    let mut declarations = String::new();
    let mut buttons = String::new();
    for case in cases {
        let Case { id, expr, ty, .. } = case;
        if native {
            declarations.push_str(&format!("derive {id}: {ty} = {expr};\n"));
        } else {
            let display = match ty.as_str() {
                "option<number>" => {
                    format!(r#"match ({expr}) {{ Some(v) => text(v); None => "null"; }}"#)
                }
                "number" | "bool" => format!("text({expr})"),
                "text" => expr.clone(),
                _ => panic!("unknown type {ty}"),
            };
            declarations.push_str(&format!(
                r#"action run_{id}() {{ set result = "{id}=" + {display}; }}"#
            ));
            buttons.push_str(&format!(
                r#"<button class="{id}" on:click={{run_{id}()}}>{id}</button>"#
            ));
        }
    }
    let template = if settings == Settings::Reduced {
        // Keep every initial state within the small budget. Only the
        // expression under test should be able to trigger a rejection.
        TEMPLATE
            .lines()
            .filter(|line| {
                !line.contains('@') || line.contains("@DECLARATIONS@") || line.contains("@BUTTONS@")
            })
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        TEMPLATE.to_owned()
    };
    template
        .replace("@NESTED@", "state rows: list<list<number>> = [[],[3,1],[],[3]]; state no_rows: list<list<number>> = [];")
        .replace("@SOURCE@", &"a".repeat(1001))
        .replace("@LARGE@", &"a".repeat(8193))
        .replace("@WIDE@", &"😀".repeat(1025))
        .replace("@WIRE_AT@", &format!("[{}]", vec!["1"; 1000].join(",")))
        .replace("@WIRE_OVER@", &format!("[{}]", vec!["1"; 1001].join(",")))
        .replace("@DECLARATIONS@", &declarations)
        .replace("@BUTTONS@", &buttons)
}

#[derive(Debug, Clone, Copy)]
enum Mode {
    Shared,
    Immediate,
    Staged,
}
const MODES: [Mode; 3] = [Mode::Shared, Mode::Immediate, Mode::Staged];

fn wasm(source: &str, policy: &str, mode: Mode, ssr: bool, settings: Settings) -> WasmBundle {
    settings
        .limits()
        .run(|| {
            compile_wasm(
                source,
                &Policy::from_json(policy).unwrap(),
                Profile::Uix1,
                &WasmEmitOptions {
                    enable_ssr: ssr,
                    value_profile: (settings == Settings::Complete)
                        .then_some(ValueProfile::Complete),
                    per_actor_isolation: !matches!(mode, Mode::Shared),
                    staged_isolation: matches!(mode, Mode::Staged),
                    ..Default::default()
                },
            )
        })
        .unwrap_or_else(|e| panic!("{mode:?}: {e}"))
}

fn web(source: &str, policy: &str, settings: Settings) -> BTreeMap<String, String> {
    settings.limits().run(|| {
        let parsed = wodget::parser::parse(source).unwrap();
        let policy = Policy::from_json(policy).unwrap();
        if settings == Settings::Complete {
            use wodget::providers::neutral::{admission::Inputs, build::Plan};
            let inputs = Inputs::parse(
                r#"{"schema_version":1,"contracts":{},"bindings":{}}"#,
            ).unwrap();
            let approval = serde_json::from_str(
                r#"{"schema_version":2,"bindings":{},"actors":{}}"#,
            ).unwrap();
            let plan = Plan::parse(
                r#"{"schema_version":3,"target":"embed","materials":{},"value_profile":"complete"}"#,
            ).unwrap();
            let checked = plan.admit(&parsed, &policy, Profile::Uix1, &inputs, &approval).unwrap();
            return wodget::web::emit(checked.checked()).files;
        }
        let checked = wodget::check::check_profile(&parsed, &policy, Profile::Uix1).unwrap();
        wodget::web::emit(&checked).files
    })
}

// The first cases are unconditional, pure state reads. Refuse to silently
// ignore new control flow, other input sources or unfamiliar instructions.
fn reads(expr: &Expr, names: &mut BTreeSet<String>) {
    match expr {
        Expr::Literal(_) | Expr::SrcLocal { .. } => (),
        Expr::Unary { val, .. } | Expr::Field { base: val, .. } => reads(val, names),
        Expr::Record(fields) => {
            for (_, value) in fields {
                reads(value, names)
            }
        }
        Expr::If { cond, yes, no } => {
            reads(cond, names);
            reads(yes, names);
            reads(no, names)
        }
        Expr::Let { bindings, body } => {
            for (_, value) in bindings {
                reads(value, names)
            }
            reads(body, names)
        }
        Expr::Match { value, arms, .. } => {
            reads(value, names);
            for arm in arms {
                reads(&arm.body, names)
            }
        }
        Expr::Transform { items, body, .. } => {
            reads(items, names);
            reads(body, names);
        }
        Expr::PairTransform {
            items, other, body, ..
        } => {
            reads(items, names);
            if let Some(other) = other {
                reads(other, names);
            }
            reads(body, names);
        }
        Expr::Fold {
            items,
            initial,
            body,
            ..
        } => {
            reads(items, names);
            reads(initial, names);
            reads(body, names);
        }
        Expr::SrcState { name, .. } => {
            names.insert(name.clone());
        }
        Expr::Binary { lhs, rhs, .. } => {
            reads(lhs, names);
            reads(rhs, names);
        }
        Expr::Length(e) => reads(e, names),
        Expr::List(items) => {
            for item in items {
                reads(item, names);
            }
        }
        Expr::Call { args, .. } => {
            for arg in args {
                reads(arg, names);
            }
        }
        _ => panic!("unexpected probe instruction {expr:?}"),
    }
}

#[test]
fn typed_collection_bounds() {
    let mut failures = Vec::new();
    for settings in SETTINGS {
        let cases = cases(settings);
        let exceptions = Gate::selected().exceptions(&cases, DIFFERENCES).unwrap();
        let app = bounds_app(&cases, true, settings);
        for mode in MODES {
            let bundle = wasm(&app, POLICY, mode, false, settings);
            let bytes = bundle
                .app_wir
                .as_ref()
                .unwrap_or_else(|| &bundle.binary_files["actor-0.wir"]);
            let program = decode_program(bytes).unwrap();
            let expressions = program.actors[0].derived.clone();
            assert_eq!(expressions.len(), cases.len());
            let mut vm = Vm::new(program);
            let mut actual = Vec::new();
            for case in &cases {
                let (_, expr) = expressions.iter().find(|(id, _)| id == &case.id).unwrap();
                let mut names = BTreeSet::new();
                reads(expr, &mut names);
                assert_eq!(names, case.reads, "{}", case.id);
                actual.push(match vm.eval_expr_fresh(0, expr, &[], None, "") {
                    Ok(v) => Outcome::Value(serde_json::from_str(&v.to_json_string()).unwrap()),
                    Err(e) => Outcome::Error(e),
                });
            }
            failures.extend(compare(
                &format!("native {mode:?} {settings:?}"),
                &cases,
                actual,
                &exceptions,
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn acceptance_programs_compile() {
    let program = wodget::parser::parse(WORKFLOW).unwrap();
    let policy = Policy::from_json(SALES_POLICY).unwrap();
    wodget::check::check_profile_with_options(
        &program,
        &policy,
        Profile::Uix1,
        wodget::check::CheckOptions {
            require_wcag_aa: true,
            ..Default::default()
        },
    )
    .unwrap();
    for (source, policy) in [
        (WORKFLOW, SALES_POLICY),
        (
            bounds_app(&cases(Settings::Default), false, Settings::Default).as_str(),
            POLICY,
        ),
    ] {
        assert!(web(source, policy, Settings::Default).contains_key("index.html"));
        for mode in MODES {
            for ssr in [false, true] {
                let bundle = wasm(source, policy, mode, ssr, Settings::Default);
                assert!(bundle.index_html.is_some());
            }
        }
    }
}
