#[path = "support/fold_join.rs"]
mod fixture;
#[path = "support/flow_contract.rs"]
mod flow;

use wodget::{check, parser, web};

#[test]
fn all_pure_math_builtins_typecheck_and_emit_guarded_js() {
    let source = r#"app "MathBuiltins" {
      layout workspace;
      fn polar_x(r:number, deg:number) -> number = r * cos(deg * pi() / 180);
      actor main {
        state x:number = 2;
        state y:number = 3;
        derive a:number = abs(-x);
        derive b:number = floor(x + 0.7);
        derive c:number = ceil(x + 0.2);
        derive d:number = min(x, y);
        derive e:number = max(x, y);
        derive f:number = clamp(x, 0, 10);
        derive g:number = sqrt(x);
        derive h:number = pow(x, y);
        derive i:number = log(x);
        derive j:number = log10(x);
        derive k:number = exp(x);
        derive l:number = sin(x);
        derive m:number = cos(x);
        derive n:number = tan(x);
        derive o:number = atan2(y, x);
        derive p:number = pi();
        derive q:number = polar_x(10, 60);
        derive r:number = round(x + 0.5);
        view {
          <p>{a + b + c + d + e + f + g + h + i + j + k + l + m + n + o + p + q + r}</p>
        }
      }
    }"#;
    let out = fixture::output(source);
    let js = &out.files["app.js"];
    assert!(js.contains("const $math="));
    assert!(js.contains("MATH_DOMAIN"));
    assert!(js.contains("3.141592653589793"));
    assert!(js.contains("Math.round("));
    for name in [
        "abs", "floor", "ceil", "min", "max", "clamp", "sqrt", "pow", "log", "log10", "exp", "sin",
        "cos", "tan", "atan2",
    ] {
        assert!(
            js.contains(&format!("$math('{name}'")),
            "missing emitted call for {name}"
        );
    }
    // Verify emitted app.js parses cleanly with oxc_parser.
    let alloc = oxc_allocator::Allocator::default();
    let parsed_js = oxc_parser::Parser::new(&alloc, js, oxc_span::SourceType::cjs()).parse();
    assert!(
        parsed_js.errors.is_empty(),
        "emitted app.js parse errors: {:?}",
        parsed_js.errors
    );

    // Programs that only use round() (or no math builtins) do not emit $math.
    let round_only = fixture::program("round(1.5)", "number");
    let round_out = fixture::output(&round_only);
    assert!(round_out.files["app.js"].contains("Math.round("));
    assert!(!round_out.files["app.js"].contains("const $math="));
}

#[test]
fn math_builtins_reject_wrong_arity_types_and_shadowing() {
    for expr in [
        "abs()",
        "abs(1, 2)",
        "abs(\"1\")",
        "floor(true)",
        "ceil(nums)",
        "min(1)",
        "min(1, \"2\")",
        "max(1, 2, 3)",
        "clamp(1, 2)",
        "clamp(1, 2, \"3\")",
        "sqrt()",
        "sqrt(\"4\")",
        "pow(2)",
        "log(true)",
        "log10(1, 2)",
        "exp(\"1\")",
        "sin()",
        "cos(1, 2)",
        "tan(false)",
        "atan2(1)",
        "atan2(1, \"0\")",
        "pi(1)",
    ] {
        let src = fixture::program(expr, "number");
        let parsed = parser::parse(&src).unwrap();
        let err =
            check::check_profile(&parsed, &fixture::policy(&src), web::profile::Profile::Uix1)
                .err()
                .unwrap_or_else(|| panic!("expected TYPE error for {expr}"));
        assert_eq!(err.code, "TYPE", "{expr}: {err}");
    }

    for name in [
        "abs", "floor", "ceil", "min", "max", "clamp", "sqrt", "pow", "log", "log10", "exp", "sin",
        "cos", "tan", "atan2", "pi",
    ] {
        let src = format!(
            r#"app "Reserved"{{layout workspace;fn {name}(x:number)->number=x;actor main{{view{{<p>Hi</p>}}}}}}"#
        );
        let parsed = parser::parse(&src).unwrap();
        let err =
            check::check_profile(&parsed, &fixture::policy(&src), web::profile::Profile::Uix1)
                .err()
                .unwrap_or_else(|| panic!("expected FUNCTION error for reserved {name}"));
        assert_eq!(err.code, "FUNCTION", "{name}: {err}");
    }
}

#[test]
fn math_builtins_emit_domain_traps_for_invalid_runtime_inputs() {
    for (expr, op) in [
        ("sqrt(-1)", "sqrt"),
        ("log(0)", "log"),
        ("log(-2)", "log"),
        ("log10(0)", "log10"),
        ("clamp(1, 5, 2)", "clamp"),
        ("pow(1000000, 60)", "pow"),
        ("exp(1000)", "exp"),
    ] {
        let out = fixture::output(&fixture::program(expr, "number"));
        let js = &out.files["app.js"];
        assert!(js.contains("MATH_DOMAIN"), "{expr}");
        assert!(js.contains(&format!("$math('{op}'")), "{expr}");
        assert!(js.contains("Number.isFinite"), "{expr}");
        // Verify domain guard clauses are present in the emitted helper.
        assert!(js.contains("case'clamp':if(a[1]>a[2])f();"));
        assert!(js.contains("case'sqrt':if(a[0]<0)f();"));
        assert!(js.contains("case'log':if(a[0]<=0)f();"));
        assert!(js.contains("case'log10':if(a[0]<=0)f();"));
    }
}

#[test]
fn math_builtins_conservatively_propagate_flow_dependencies() {
    for expr in [
        "abs(secret)",
        "floor(secret)",
        "ceil(secret)",
        "min(secret, 10)",
        "max(0, secret)",
        "clamp(secret, 0, 10)",
        "clamp(5, secret, 10)",
        "clamp(5, 0, secret)",
        "sqrt(secret)",
        "pow(secret, 2)",
        "pow(2, secret)",
        "log(secret)",
        "log10(secret)",
        "exp(secret)",
        "sin(secret)",
        "cos(secret)",
        "tan(secret)",
        "atan2(secret, 1)",
        "atan2(1, secret)",
    ] {
        let source = format!(
            r#"app "MathFlow"{{layout workspace;data out{{value:text="";}}capability send writes out.value;actor main{{uses send;state secret:number=1;action go(){{invoke send(text({expr}));}}view{{<input type="number" input="secret" bind:value={{secret}}><button on:click={{go()}}>Go</button>}}}}}}"#
        );
        let policy: check::Policy = serde_json::from_value(serde_json::json!({
            "schema_version": 3,
            "data": {"out": {"fields": {"value": "text"}}},
            "capabilities": {"send": {"store": "out", "field": "value"}},
            "actors": {"main": {"reads": [], "uses": ["send"]}}
        }))
        .unwrap();
        let contract = flow::contract(
            vec![
                flow::input("source", "actor:main/secret"),
                flow::argument("sink", "send", serde_json::json!([])),
            ],
            &[("denied", "source", "sink")],
        );
        flow::violated(
            &parser::parse(&source).unwrap(),
            &policy,
            web::profile::Profile::Uix1,
            &contract,
        );
        let safe = source.replace(expr, "pi()");
        flow::passed(
            &parser::parse(&safe).unwrap(),
            &policy,
            web::profile::Profile::Uix1,
            &contract,
        );
    }
}
