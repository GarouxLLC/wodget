//! F2 lab. Each trial recognizes one narrow form at a pure function RHS.
//! This is deliberately outside the compiler and editor grammar.
#[path = "support/fold_join.rs"]
mod fixture;

use wodget::{
    Diagnostic,
    ast::Record,
    language::formatter,
    lexer::{Kind, Token, lex},
    parser, wasm,
    web::profile::Profile,
};

struct Rewrite {
    expression: String,
    helper: String,
}

fn reject(t: &Token, message: &str) -> Diagnostic {
    Diagnostic::new("TRIAL", message, t.line, t.column)
        .at_span(wodget::ast::Span::parsed(t.line, t.column, t.start, t.end))
}

fn trial(rhs: &str, record: &Record) -> Result<Rewrite, Diagnostic> {
    // Preserve offsets and distinguish pipeline separators from quoted text.
    let tokens = lex(&rhs.replace("|>", "||"))?;
    let fields = |t: &Token| &rhs[t.start..t.end];
    let t = &tokens[..tokens.len() - 1];
    let words: Vec<_> = t.iter().map(fields).collect();
    let mut helper = String::new();
    let expression = match words.as_slice() {
        [_, "with", "{", first, ":", _, ",", second, ..] if first == second => {
            return Err(reject(&t[7], "duplicate replacement"));
        }
        [base, "with", "{", field, ":", value, "}"] => {
            if *base != "row" {
                return Err(reject(&t[0], "expected a record parameter"));
            }
            if !record.fields.iter().any(|f| f.name == *field) {
                return Err(reject(&t[3], "unknown field"));
            }
            let assignments = record
                .fields
                .iter()
                .map(|f| {
                    let key = &f.name;
                    if key == *field {
                        format!("{key}: {value}")
                    } else {
                        format!("{key}: {base}.{key}")
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("{} {{ {assignments} }}", record.name)
        }
        ["let", "(", ..] => rhs.to_owned(),
        ["let", local, "=", ..] => {
            if !matches!(t[1].kind, Kind::Ident(_))
                || matches!(*local, "row" | "rows" | "raw" | "trialBound")
            {
                return Err(reject(&t[1], "binding shadows a parameter or helper"));
            }
            let i = words
                .iter()
                .position(|w| *w == "in")
                .ok_or_else(|| reject(&t[0], "expected in"))?;
            // In this trial the only inferred RHS types are the text builtins.
            if !matches!(words.get(3), Some(&"lower_ascii" | &"text")) || i <= 3 || i + 1 >= t.len()
            {
                return Err(reject(&t[2], "expected a text initializer and body"));
            }
            let init = rhs[t[3].start..t[i].start].trim();
            let body = rhs[t[i + 1].start..].trim();
            // A closed helper enforces single evaluation. Outer variables cannot
            // leak into the body through a closure or implicit environment.
            helper = format!("fn trialBound({local}:text)->text = {body};");
            format!("trialBound({init})")
        }
        ["map", "(", xs, ",", function, ")"] => {
            if !matches!(t[4].kind, Kind::Ident(_)) || *function == "trialItem" {
                return Err(reject(&t[4], "expected unary function"));
            }
            format!("map({xs}, trialItem => {function}(trialItem))")
        }
        [
            "match",
            "(",
            value,
            ")",
            "{",
            "Some",
            "(",
            "{",
            field,
            "}",
            ")",
            "=",
            ">",
            use_name,
            ";",
            "None",
            "=",
            ">",
            fallback,
            ";",
            "}",
        ] => {
            if field != use_name || !record.fields.iter().any(|f| f.name == *field) {
                return Err(reject(&t[8], "expected one projected field"));
            }
            format!("match ({value}) {{ Some(trialRow) => trialRow.{field}; None => {fallback}; }}")
        }
        _ => {
            let mut parts = words.split(|word| *word == "|>");
            let mut result = parts.next().unwrap().join("");
            if result.is_empty() || !words.contains(&"|>") {
                return Err(reject(&tokens[0], "unsupported trial form"));
            }
            for call in parts {
                match call {
                    [f, "(", ")"] => result = format!("{f}({result})"),
                    [f, "(", arg, ")"] => result = format!("{f}({result}, {arg})"),
                    _ => return Err(reject(&tokens[0], "expected a call after |>")),
                }
            }
            result
        }
    };
    Ok(Rewrite { expression, helper })
}

// Take the actual schema (including the ten CRM fields) from each application.
fn schema(crm: bool) -> String {
    let source = if crm {
        include_str!("../examples/crm-board/app.wodget")
    } else {
        include_str!("../fixtures/language/workflows/app.wodget")
    };
    source
        .lines()
        .filter(|line| {
            line.trim_start()
                .starts_with(if crm { "record Card{" } else { "record Deal {" })
                || (crm && line.trim_start().starts_with("type SmallText="))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn five_independent_trials_on_both_sales_schemas() {
    for crm in [false, true] {
        let declarations = schema(crm);
        let base = format!("app \"Trials\" {{ layout workspace; {declarations}");
        let actor = "actor main { view { <p>Sales</p> } } }";
        let p = parser::parse(&format!("{base} {actor}")).unwrap();
        let record = &p.records[0];
        let ty = &record.name;
        let (inputs, update, display, pipe, project, projection_type) = if crm {
            (
                "row:Card,to:Stage",
                "row with { stage: to }",
                "let label = lower_ascii(row.created_by) in if label == \"\" then \"Unknown owner\" else label",
                "text(row.id) |> lower_ascii() |> contains(\"a\")",
                "match (found) { Some({ created_by }) => created_by; None => \"\"; }",
                "created_by",
            )
        } else {
            (
                "row:Deal",
                "row with { stage: \"Won\" }",
                "let label = lower_ascii(row.name) in if label == \"\" then \"Unnamed\" else label",
                "row.name |> lower_ascii() |> contains(\"a\")",
                "match (found) { Some({ name }) => name; None => \"\"; }",
                "name",
            )
        };
        let label = if crm { "text(row.id)" } else { "row.name" };
        let cases = [
            (format!("copy({inputs})->{ty}"), update),
            (format!("display(row:{ty})->text"), display),
            (
                format!("labels(rows:list<{ty}>)->list<text>"),
                "map(rows, labelOf)",
            ),
            (format!("search(row:{ty})->bool"), pipe),
            (format!("owner(found:option<{ty}>)->text"), project),
        ];
        let mut app = format!("{base} fn labelOf(row:{ty})->text={label};");
        for (signature, rhs) in cases {
            let Rewrite { expression, helper } = trial(rhs, record).unwrap();
            match signature.split_once('(').unwrap().0 {
                "copy" => {
                    assert_eq!(expression.matches("row.").count(), record.fields.len() - 1);
                    assert!(!expression.contains("row.stage"));
                }
                "display" => {
                    assert_eq!(expression.matches("row.").count(), 1);
                    assert!(helper.contains("if label ==") && helper.contains("else label"));
                }
                "labels" => assert_eq!(expression, "map(rows, trialItem => labelOf(trialItem))"),
                "search" => {
                    assert_eq!(expression, format!("contains(lower_ascii({label}), \"a\")"))
                }
                "owner" => assert!(expression.contains(&format!("trialRow.{projection_type}"))),
                _ => unreachable!(),
            }
            app.push_str(&format!(" {helper} fn {signature} = {expression};"));
        }
        app.push_str(actor);
        let formatted = formatter::format(&app).unwrap();
        assert_eq!(formatter::format(&formatted).unwrap(), formatted);
        fixture::output(&formatted);
        wasm::compile_wasm(
            &formatted,
            &fixture::policy(&formatted),
            Profile::Uix1,
            &wasm::WasmEmitOptions::default(),
        )
        .unwrap();
    }
}
#[test]
fn local_call_compatibility_and_rejections() {
    let source = format!(
        "app \"Legacy\" {{ layout workspace; {} fn let(x:text)->text=x; actor main {{view{{<p>{{let(\"ok\")}}</p>}}}} }}",
        schema(false)
    );
    let p = parser::parse(&source).unwrap();
    fixture::output(&source);
    let r = &p.records[0];
    assert_eq!(trial("let(x)", r).unwrap().expression, "let(x)");
    for (case, col) in [
        ("row with { nope: x }", 12),
        ("let row = text(x) in row", 5),
        ("row with { id: x, id: y }", 19),
        ("row |> labelOf", 1),
    ] {
        assert_eq!(trial(case, r).err().unwrap().column, col);
    }
}
