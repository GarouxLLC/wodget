//! Comprehensive integration, backwards-compatibility, flow-contract soundness,
//! and cross-runtime (Rust / Classic JS / WASM WIR) parity test suite for
//! Wodget Option C Tier 1–3 deterministic type conversions.
//!
//! Test evidence only (C1 boundary): verifies deterministic compiler admission,
//! IR schema/WIR version gating, flow-contract dependency preservation, and
//! emitted Classic JS + WASM WIR artifacts.

#[path = "support/flow_contract.rs"]
mod contracts;

use contracts::{argument, contract, passed, result, status, violated};
use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_span::SourceType;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;
use wodget::{
    ast::{Program, Type, Value},
    check::{
        ActorPolicy, CapPolicy, DataPolicy, OperationPolicy, POLICY_SCHEMA_VERSION, Policy,
        check_profile,
    },
    flow_contract::RuleStatus,
    ir::{CONVERSION_SCHEMA_VERSION, SCHEMA_VERSION},
    language::formatter::format as format_source,
    modules, parser,
    providers::{Binding, Transport},
    values::{
        Scalar, convert,
        formatting::{DecimalFormat, Grouping, Rounding, Tables, Transition, ZoneTable},
    },
    wasm::{
        WIR_MAGIC, WIR_VERSION, WasmEmitOptions, compile_wasm,
        ir_encode::{WIR_CONV_VERSION, WIR_PROFILE_VERSION},
    },
    web::{self, profile::Profile},
};

fn empty_policy(program: &Program) -> Policy {
    let mut actors = BTreeMap::new();
    for actor in &program.actors {
        actors.insert(
            actor.name.clone(),
            ActorPolicy {
                reads: actor.reads.clone(),
                uses: actor.uses.clone(),
            },
        );
    }
    let mut data = BTreeMap::new();
    for store in &program.data {
        let fields = store
            .fields
            .iter()
            .map(|f| (f.name.clone(), f.ty.clone()))
            .collect();
        data.insert(store.name.clone(), DataPolicy { fields });
    }
    let mut capabilities = BTreeMap::new();
    let mut operations = BTreeMap::new();
    let mut providers = BTreeMap::new();
    for cap in &program.capabilities {
        capabilities.insert(
            cap.name.clone(),
            CapPolicy {
                store: cap.store.clone(),
                field: cap.field.clone(),
            },
        );
    }
    for op in &program.operations {
        let binding_name = format!("bind_{}", op.name);
        operations.insert(
            op.name.clone(),
            OperationPolicy {
                invalidates: op.invalidates.clone(),
                kind: op.kind,
                input: op.input.clone(),
                output: op.output.clone(),
                binding: binding_name.clone(),
            },
        );
        providers.insert(
            binding_name,
            Binding {
                transport: Transport::Json,
                path: format!("/api/{}", op.name),
                adapter: None,
                configuration: None,
            },
        );
    }
    let records = program
        .records
        .iter()
        .map(|r| {
            (
                r.name.clone(),
                r.fields
                    .iter()
                    .map(|f| (f.name.clone(), f.ty.clone()))
                    .collect(),
            )
        })
        .collect();
    let unions = program
        .unions
        .iter()
        .map(|u| (u.name.clone(), u.variants.iter().cloned().collect()))
        .collect();
    Policy {
        formatting: None,
        scalars: program.scalars.clone(),
        unions,
        schema_version: POLICY_SCHEMA_VERSION,
        data,
        capabilities,
        actors,
        operations,
        records,
        providers,
    }
}

fn uix_zone_policy(program: &Program, zones: &[&str]) -> Policy {
    let mut pol = empty_policy(program);
    pol.formatting = Some(wodget::language::formatting::Policy {
        locale: "en-US".into(),
        zones: zones.iter().map(|z| (*z).to_owned()).collect(),
    });
    pol
}

fn ir_schema_version(artifacts: &wodget::artifacts::Artifacts) -> u32 {
    let ir: Json = serde_json::from_str(&artifacts.files["ir.json"]).expect("ir.json");
    ir["schema_version"].as_u64().expect("ir.schema_version") as u32
}

fn parse_js_clean(source: &str) {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::mjs()).parse();
    assert!(
        parsed.errors.is_empty(),
        "emitted JavaScript had {} parse errors: {:?}",
        parsed.errors.len(),
        parsed.errors
    );
}

fn extract_program_config(app_js: &str) -> Json {
    let marker = "const program = ";
    let start = app_js
        .find(marker)
        .expect("emitted app.js must contain `const program = `")
        + marker.len();
    let rest = &app_js[start..];
    let mut depth = 0usize;
    let mut in_str = false;
    let mut esc = false;
    let mut end = None;
    for (i, ch) in rest.char_indices() {
        if in_str {
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(i + 1);
                    break;
                }
            }
            _ => {}
        }
    }
    let slice = &rest[..end.expect("closing brace for program config")];
    serde_json::from_str(slice).expect("program config JSON")
}

fn read_wir_section1_scalars(wir: &[u8]) -> (u32, Vec<String>, Vec<String>) {
    assert!(wir.len() >= 12, "WIR too small");
    assert_eq!(&wir[..4], WIR_MAGIC, "bad WIR magic");
    let version = u32::from_le_bytes(wir[4..8].try_into().unwrap());
    let mut pos = 8;
    if version == WIR_PROFILE_VERSION || version == WIR_CONV_VERSION {
        pos += 1;
    }
    let read_u32 = |p: &mut usize| -> u32 {
        let v = u32::from_le_bytes(wir[*p..*p + 4].try_into().unwrap());
        *p += 4;
        v
    };
    let read_u8 = |p: &mut usize| -> u8 {
        let v = wir[*p];
        *p += 1;
        v
    };
    let str_count = read_u32(&mut pos) as usize;
    let mut strings = Vec::with_capacity(str_count);
    for _ in 0..str_count {
        let len = read_u32(&mut pos) as usize;
        let s = std::str::from_utf8(&wir[pos..pos + len])
            .expect("UTF-8 string table entry")
            .to_owned();
        pos += len;
        strings.push(s);
    }
    let scalar_count = read_u32(&mut pos) as usize;
    let mut scalars = Vec::with_capacity(scalar_count);
    for _ in 0..scalar_count {
        let name_idx = read_u32(&mut pos) as usize;
        scalars.push(strings[name_idx].clone());
        match read_u8(&mut pos) {
            0 | 4 | 5 | 6 => {}
            1 => {
                let _ = read_u32(&mut pos);
                if read_u8(&mut pos) != 0 {
                    let _ = read_u32(&mut pos);
                }
            }
            2 => pos += 2,
            3 => pos += 4,
            7 => {
                let n = read_u32(&mut pos) as usize;
                pos += n * 4;
            }
            other => panic!("unexpected WIR scalar tag {other}"),
        }
    }
    (version, strings, scalars)
}

fn read_wir_header(wir: &[u8]) -> (u32, Option<u8>, Vec<String>) {
    assert!(wir.len() >= 12, "WIR too small");
    assert_eq!(&wir[..4], WIR_MAGIC, "bad WIR magic");
    let version = u32::from_le_bytes(wir[4..8].try_into().unwrap());
    let mut pos = 8;
    let profile_byte = if version >= WIR_PROFILE_VERSION {
        let b = wir[pos];
        pos += 1;
        Some(b)
    } else {
        None
    };
    let count = u32::from_le_bytes(wir[pos..pos + 4].try_into().unwrap()) as usize;
    pos += 4;
    let mut strings = Vec::with_capacity(count);
    for _ in 0..count {
        let len = u32::from_le_bytes(wir[pos..pos + 4].try_into().unwrap()) as usize;
        pos += 4;
        let s = std::str::from_utf8(&wir[pos..pos + len])
            .expect("UTF-8 string table entry")
            .to_owned();
        pos += len;
        strings.push(s);
    }
    (version, profile_byte, strings)
}

/// Core shared scalar declarations used across Tier 1–3 tests.
const CORE_SCALARS: &str = r#"
    type Int16 = integer { bits: 16; signed: true; };
    type Int32 = integer { bits: 32; signed: true; };
    type U32 = integer { bits: 32; signed: false; };
    type Int64 = integer { bits: 64; signed: true; };
    type Dec0 = decimal { precision: 12; scale: 0; };
    type Money = decimal { precision: 10; scale: 2; };
    type SmallDec = decimal { precision: 6; scale: 2; };
    type Dec4 = decimal { precision: 14; scale: 4; };
    type NoteBody = text { max_utf8_bytes: 16384; };
    type Day = date;
    type Moment = instant;
    type Payload = json;
"#;

// ============================================================================
// 1. Tier 1–3 End-to-End Compiler Admission & Negative Tests
// ============================================================================

#[test]
fn tier1_to_3_conversions_admit_in_both_legacy_and_uix1_profiles() {
    let source = format!(
        r#"app "AllConversions" {{
            layout workspace;
            {CORE_SCALARS}
            record Item {{
                id: Int64;
                amount: Money;
                tag: option<text>;
            }}
            union Status {{
                Ok(Int32);
                Empty;
            }}
            actor main {{
                state s_text: text = "42.5";
                state s_bool: text = "true";
                state s_num: number = 12.75;
                state s_i16: Int16 = "120";
                state s_i32: Int32 = "42";
                state s_u32: U32 = "7";
                state s_i64: Int64 = "9007199254740993";
                state s_dec0: Dec0 = "12345";
                state s_money: Money = "19.95";
                state s_dec4: Dec4 = "19.9555";
                state s_note: NoteBody = "hello world";
                state s_day: Day = "2024-02-29";
                state s_moment: Moment = "2024-02-29T12:34:56.789Z";
                state s_json: Payload = "{{}}";

                // Tier 1: native <-> external scalars
                derive parsed_num: option<number> = number(s_text);
                derive parsed_bool: option<bool> = bool(s_bool);
                derive trunc_num: number = trunc(s_num);
                derive i32_num: number = number(s_i32);
                derive u32_num: number = number(s_u32);
                derive dec0_num: number = number(s_dec0);
                derive i64_exact: option<number> = exact_number(s_i64);
                derive i64_approx: number = approx_number(s_i64);
                derive money_exact: option<number> = exact_number(s_money);
                derive money_approx: number = approx_number(s_money);
                derive num_to_i32: option<Int32> = Int32(s_num);
                derive num_to_money: option<Money> = Money::from_number(s_num, Rounding::literal("half_even"));

                // Infallible widenings (non-option!)
                derive wide_i64: Int64 = Int64(s_i32);
                derive wide_money_from_i16: Money = Money(s_i16);
                derive wide_dec4: Dec4 = Dec4(s_money);

                // Fallible narrowings (option!)
                derive narrow_i32: option<Int32> = Int32(s_i64);
                derive narrow_u32: option<U32> = U32(s_i32);
                derive narrow_small_dec: option<SmallDec> = SmallDec(s_i32);
                derive rescaled_money: option<Money> = Money::rescale(s_dec4, Rounding::literal("half_up"));
                derive dec_to_i32: option<Int32> = Int32::from_decimal(s_money, Rounding::literal("down"));

                // Tier 2: lenient parsing, fixed formatting, bounded text, calendar UTC
                derive lenient_i32: option<Int32> = Int32::parse(" +0042 ");
                derive lenient_money: option<Money> = Money::parse(" 19.5 ");
                derive rounded_money: option<Money> = Money::parse_rounded(" 19.995 ", Rounding::literal("half_even"));
                derive fixed_str: option<text> = to_fixed(s_num, 2);
                derive safe_note_text: option<text> = try_text(s_note);
                derive safe_num_text: option<text> = try_text(s_num);
                derive safe_bool_text: option<text> = try_text(true);
                derive ms: number = epoch_ms(s_moment);
                derive moment_from_num: option<Moment> = Moment::from_epoch_ms(ms);
                derive moment_from_i64: option<Moment> = Moment::from_epoch_ms(s_i64);
                derive day_utc: Day = Day::from_instant_utc(s_moment);
                derive moment_utc: Moment = Moment::from_date_utc(s_day);
                derive parts: DateParts = date_parts(s_day);
                derive part_year: number = parts.year;
                derive rebuilt_day: option<Day> = Day::from_parts(parts.year, parts.month, parts.day);

                // Tier 3: radix, code points, typed JSON codec
                derive hex_i32: option<Int32> = Int32::parse_radix("ff", 16);
                derive bin_from_num: option<text> = format_radix(42, 2);
                derive hex_from_i64: option<text> = format_radix(s_i64, 16);
                derive cp: option<number> = code_point_at(s_note, 0);
                derive from_cp: option<text> = from_code_point(65);
                derive item_val: Item = Item {{ id: s_i64, amount: s_money, tag: "ok" }};
                derive encoded_item: option<Payload> = Payload::encode(item_val);
                derive decoded_item: option<Item> = decode_json::<Item>(s_json);
                derive encoded_status: option<Payload> = Payload::encode(Status::Ok(s_i32));
                derive decoded_status: option<Status> = decode_json::<Status>(s_json);
                derive encoded_rounding: option<Payload> = Payload::encode(Rounding::literal("half_even"));
                derive decoded_rounding: option<Rounding> = decode_json::<Rounding>(s_json);
                derive encoded_parts: option<Payload> = Payload::encode(parts);
                derive decoded_parts: option<DateParts> = decode_json::<DateParts>(s_json);

                view {{
                    <p>{{text(part_year)}} {{text(i32_num)}} {{text(wide_i64)}}</p>
                    <p>{{text(has_value(parsed_num))}} {{text(has_value(decoded_item))}} {{text(has_value(encoded_item))}}</p>
                }}
            }}
        }}"#
    );

    let program = parser::parse(&source).expect("parse Tier 1-3 program");
    let policy = empty_policy(&program);

    for profile in [Profile::Legacy, Profile::Uix1] {
        let checked = check_profile(&program, &policy, profile)
            .unwrap_or_else(|e| panic!("profile {profile:?} failed: {e}"));
        let artifacts = web::emit(&checked);
        assert_eq!(
            ir_schema_version(&artifacts),
            CONVERSION_SCHEMA_VERSION,
            "conversion program must bump IR schema to {CONVERSION_SCHEMA_VERSION} in {profile:?}"
        );
        let app_js = artifacts.files.get("app.js").expect("app.js");
        parse_js_clean(app_js);
        let cfg = extract_program_config(app_js);
        let scalars = cfg["scalars"].as_object().expect("scalars map");
        for expected_scalar in [
            "Int16", "Int32", "U32", "Int64", "Dec0", "Money", "SmallDec", "Dec4", "NoteBody",
            "Day", "Moment", "Payload", "Rounding",
        ] {
            assert!(
                scalars.contains_key(expected_scalar),
                "missing scalar {expected_scalar} in {profile:?}"
            );
        }
        let records = cfg["records"].as_object().expect("records map");
        assert!(records.contains_key("DateParts"));
        assert!(records.contains_key("Item"));
    }
}

#[test]
fn number_rejects_lossy_int64_and_decimal_with_helpful_diagnostics() {
    for (expr, label) in [
        ("number(s_i64)", "Int64"),
        ("number(s_money)", "Money"),
        ("number(s_big_dec0)", "precision>15 Dec0"),
    ] {
        let source = format!(
            r#"app "LossyNumber" {{
                layout workspace;
                type Int64 = integer {{ bits: 64; signed: true; }};
                type Money = decimal {{ precision: 10; scale: 2; }};
                type BigDec0 = decimal {{ precision: 16; scale: 0; }};
                actor main {{
                    state s_i64: Int64 = "1";
                    state s_money: Money = "1.00";
                    state s_big_dec0: BigDec0 = "1";
                    derive x: number = {expr};
                    view {{ <p>{{text(x)}}</p> }}
                }}
            }}"#
        );
        let program = parser::parse(&source).unwrap();
        let policy = empty_policy(&program);
        for profile in [Profile::Legacy, Profile::Uix1] {
            let err = check_profile(&program, &policy, profile)
                .err()
                .unwrap_or_else(|| panic!("{label} must fail in {profile:?}"));
            assert_eq!(err.code, "TYPE", "{label}: {err}");
            assert!(
                err.message.contains("exact_number") && err.message.contains("approx_number"),
                "{label} diagnostic should guide to exact_number/approx_number: {}",
                err.message
            );
        }
    }

    // Decimal narrowing without ::rescale must also fail with guidance.
    let narrow_dec = r#"app "NarrowDec" {
        layout workspace;
        type Money = decimal { precision: 10; scale: 2; };
        type Dec4 = decimal { precision: 14; scale: 4; };
        actor main {
            state d: Dec4 = "1.2345";
            derive m: option<Money> = Money(d);
            view { <p>{text(has_value(m))}</p> }
        }
    }"#;
    let program = parser::parse(narrow_dec).unwrap();
    let policy = empty_policy(&program);
    let err = check_profile(&program, &policy, Profile::Legacy)
        .err()
        .expect("narrowing decimal must fail");
    assert_eq!(err.code, "TYPE");
    assert!(
        err.message.contains("rescale"),
        "expected rescale guidance: {}",
        err.message
    );
}

#[test]
fn json_codec_rejects_non_wire_types() {
    let base_types = r#"
        type Payload = json;
        record Item { title: text; }
        record InnerDoc { d: document; }
        record OuterDoc { inner: InnerDoc; }
        union OuterDocUnion { Wrapped(InnerDoc); Empty; }
        record InnerRef { r: element_ref<focusable>; }
        record OuterRef { inner: InnerRef; }
        union OuterRefUnion { Wrapped(InnerRef); Empty; }
        record InnerAsset { a: asset<image>; }
        record OuterAsset { inner: InnerAsset; }
        union OuterAssetUnion { Wrapped(InnerAsset); Empty; }
        record WithZone { z: Zone; }
        record WithCurrency { c: CurrencyCode; }
    "#;
    let legacy_base_types = r#"
        type Payload = json;
        record Item { title: text; }
    "#;

    // 1. decode_json::<T> rejects non-Wire and option types.
    //    Bind to `bool = has_value(decode_json::<T>(raw))` so rejection happens inside
    //    `decode_json::<T>` rather than on an outer `derive` type annotation.
    let bad_decode_cases: &[(&str, &str, Profile, bool)] = &[
        ("anchor", "Anchor", Profile::Uix1, false),
        ("element_ref<focusable>", "ElementRef", Profile::Uix1, true),
        ("asset<image>", "Asset", Profile::Uix1, true),
        ("document", "Document", Profile::Uix1, true),
        ("document_value", "DocumentValue", Profile::Uix1, true),
        ("doc_text", "DocText", Profile::Uix1, true),
        ("Zone", "Zone", Profile::Uix1, true),
        ("CurrencyCode", "CurrencyCode", Profile::Uix1, true),
        ("WithZone", "RecordWithZone", Profile::Uix1, true),
        ("WithCurrency", "RecordWithCurrency", Profile::Uix1, true),
        (
            "OuterDoc",
            "TransitiveRecordWithDocument",
            Profile::Uix1,
            true,
        ),
        (
            "OuterDocUnion",
            "TransitiveUnionWithDocument",
            Profile::Uix1,
            true,
        ),
        (
            "OuterRef",
            "TransitiveRecordWithElementRef",
            Profile::Uix1,
            true,
        ),
        (
            "OuterRefUnion",
            "TransitiveUnionWithElementRef",
            Profile::Uix1,
            true,
        ),
        (
            "OuterAsset",
            "TransitiveRecordWithAsset",
            Profile::Uix1,
            true,
        ),
        (
            "OuterAssetUnion",
            "TransitiveUnionWithAsset",
            Profile::Uix1,
            true,
        ),
        ("form<Item>", "Form", Profile::Legacy, true),
        ("outcome<number>", "Outcome", Profile::Legacy, true),
        ("snapshot<number>", "Snapshot", Profile::Legacy, true),
        ("query_entry<number>", "QueryEntry", Profile::Legacy, true),
        ("submission<Item>", "Submission", Profile::Legacy, true),
        ("issue<Item>", "Issue", Profile::Legacy, true),
        ("option<text>", "top-level option", Profile::Legacy, true),
        (
            "option<option<text>>",
            "nested option",
            Profile::Legacy,
            false,
        ),
        (
            "list<option<option<text>>>",
            "list of nested option",
            Profile::Legacy,
            false,
        ),
    ];

    for (ty_syntax, label, profile, expect_wire_msg) in bad_decode_cases {
        let decls = if *profile == Profile::Uix1 {
            base_types
        } else {
            legacy_base_types
        };
        let source = format!(
            r#"app "BadDecode" {{
                layout workspace;
                {decls}
                actor main {{
                    state raw: Payload = "{{}}";
                    derive bad: bool = has_value(decode_json::<{ty_syntax}>(raw));
                    view {{ <p>{{text(bad)}}</p> }}
                }}
            }}"#
        );
        let program = parser::parse(&source).unwrap_or_else(|e| panic!("parse {label}: {e}"));
        let policy = empty_policy(&program);
        let err = check_profile(&program, &policy, *profile)
            .err()
            .unwrap_or_else(|| panic!("decode_json::<{ty_syntax}> ({label}) must fail"));
        assert_eq!(
            err.code, "TYPE",
            "unexpected error code for decode_json::<{ty_syntax}> ({label}): {err}"
        );
        if *expect_wire_msg {
            assert!(
                err.message.contains("Wire"),
                "decode_json::<{ty_syntax}> ({label}) should fail on Wire check, got: {}",
                err.message
            );
        }
    }

    // 2. Payload::encode rejects non-Wire values (direct, transitive records/unions,
    //    UIX-13 table-validated scalars, and runtime wrapper types).
    let bad_encode_programs: &[(&str, &str, Profile, &str)] = &[
        (
            "Form",
            r#"app "BadEncodeForm" {
                layout workspace;
                type Payload = json;
                record Item { title: text; }
                actor main {
                    form f: Item = { title: "a" };
                    derive bad: option<Payload> = Payload::encode(f);
                    view { <p>{text(has_value(bad))}</p> }
                }
            }"#,
            Profile::Legacy,
            "encode requires a Wire value type",
        ),
        (
            "Flags",
            r#"app "BadEncodeFlags" {
                layout workspace;
                type Payload = json;
                record Item { title: text; }
                actor main {
                    form f: Item = { title: "a" };
                    derive bad: option<Payload> = Payload::encode(f.dirty_fields);
                    view { <p>{text(has_value(bad))}</p> }
                }
            }"#,
            Profile::Legacy,
            "encode requires a Wire value type",
        ),
        (
            "Submission",
            r#"app "BadEncodeSubmission" {
                layout workspace;
                type Payload = json;
                record Item { title: text; }
                fn enc(s: submission<Item>) -> option<Payload> = Payload::encode(s);
                actor main {
                    view { <p>ok</p> }
                }
            }"#,
            Profile::Legacy,
            "encode requires a Wire value type",
        ),
        (
            "Issue",
            r#"app "BadEncodeIssue" {
                layout workspace;
                type Payload = json;
                record Item { title: text; }
                fn enc(i: issue<Item>) -> option<Payload> = Payload::encode(i);
                actor main {
                    view { <p>ok</p> }
                }
            }"#,
            Profile::Legacy,
            "encode requires a Wire value type",
        ),
        (
            "Outcome",
            r#"app "BadEncodeOutcome" {
                layout workspace;
                type Payload = json;
                fn enc(o: outcome<number>) -> option<Payload> = Payload::encode(o);
                actor main {
                    view { <p>ok</p> }
                }
            }"#,
            Profile::Legacy,
            "encode requires a Wire value type",
        ),
        (
            "Snapshot",
            r#"app "BadEncodeSnapshot" {
                layout workspace;
                type Payload = json;
                fn enc(s: snapshot<number>) -> option<Payload> = Payload::encode(s);
                actor main {
                    view { <p>ok</p> }
                }
            }"#,
            Profile::Legacy,
            "encode requires a Wire value type",
        ),
        (
            "QueryEntry",
            r#"app "BadEncodeQueryEntry" {
                layout workspace;
                type Payload = json;
                fn enc(q: query_entry<number>) -> option<Payload> = Payload::encode(q);
                actor main {
                    view { <p>ok</p> }
                }
            }"#,
            Profile::Legacy,
            "encode requires a Wire value type",
        ),
        (
            "Zone",
            r#"app "BadEncodeZone" {
                layout workspace;
                type Payload = json;
                actor main {
                    state z: Zone = "utc";
                    derive bad: option<Payload> = Payload::encode(z);
                    view { <p>{text(has_value(bad))}</p> }
                }
            }"#,
            Profile::Uix1,
            "encode requires a Wire value type",
        ),
        (
            "RecordWithZone",
            r#"app "BadEncodeRecordWithZone" {
                layout workspace;
                type Payload = json;
                record WithZone { z: Zone; }
                actor main {
                    state w: WithZone = { z: "utc" };
                    derive bad: option<Payload> = Payload::encode(w);
                    view { <p>{text(has_value(bad))}</p> }
                }
            }"#,
            Profile::Uix1,
            "encode requires a Wire value type",
        ),
        (
            "CurrencyCode",
            r#"app "BadEncodeCurrency" {
                layout workspace;
                type Payload = json;
                actor main {
                    state c: CurrencyCode = "USD";
                    derive bad: option<Payload> = Payload::encode(c);
                    view { <p>{text(has_value(bad))}</p> }
                }
            }"#,
            Profile::Uix1,
            "encode requires a Wire value type",
        ),
        (
            "RecordWithCurrency",
            r#"app "BadEncodeRecordWithCurrency" {
                layout workspace;
                type Payload = json;
                record WithCurrency { c: CurrencyCode; }
                actor main {
                    state w: WithCurrency = { c: "USD" };
                    derive bad: option<Payload> = Payload::encode(w);
                    view { <p>{text(has_value(bad))}</p> }
                }
            }"#,
            Profile::Uix1,
            "encode requires a Wire value type",
        ),
        (
            "ElementRef",
            r#"app "BadEncodeRef" {
                layout workspace;
                type Payload = json;
                actor main {
                    ref btn: element_ref<focusable>;
                    derive bad: option<Payload> = Payload::encode(btn);
                    view { <button ref={btn}>ok</button><p>{text(has_value(bad))}</p> }
                }
            }"#,
            Profile::Uix1,
            "encode requires a Wire value type",
        ),
        (
            "TransitiveRecordWithElementRef",
            r#"app "BadEncodeTransitiveRef" {
                layout workspace;
                type Payload = json;
                record InnerRef { r: element_ref<focusable>; }
                record OuterRef { inner: InnerRef; }
                actor main {
                    ref btn: element_ref<focusable>;
                    derive bad: option<Payload> = Payload::encode(OuterRef { inner: InnerRef { r: btn } });
                    view { <button ref={btn}>ok</button><p>{text(has_value(bad))}</p> }
                }
            }"#,
            Profile::Uix1,
            "encode requires a Wire value type",
        ),
        (
            "TransitiveUnionWithElementRef",
            r#"app "BadEncodeTransitiveRefUnion" {
                layout workspace;
                type Payload = json;
                record InnerRef { r: element_ref<focusable>; }
                union OuterRefUnion { Wrapped(InnerRef); Empty; }
                actor main {
                    ref btn: element_ref<focusable>;
                    derive bad: option<Payload> = Payload::encode(OuterRefUnion::Wrapped(InnerRef { r: btn }));
                    view { <button ref={btn}>ok</button><p>{text(has_value(bad))}</p> }
                }
            }"#,
            Profile::Uix1,
            "encode requires a Wire value type",
        ),
        (
            "Anchor",
            r#"app "BadEncodeAnchor" {
                layout workspace;
                type Payload = json;
                actor main {
                    ref ed: element_ref<editor>;
                    derive bad: option<Payload> = Payload::encode(selection_anchor(ed));
                    view { <p>{text(has_value(bad))}</p> }
                }
            }"#,
            Profile::Uix1,
            "anchor",
        ),
        (
            "Asset",
            r#"app "BadEncodeAsset" {
                layout workspace;
                type Payload = json;
                component BadAsset {
                    prop logo: asset<image>;
                    view { <p>{text(has_value(Payload::encode(logo)))}</p> }
                }
                actor main {
                    view { <p>ok</p> }
                }
            }"#,
            Profile::Uix1,
            "encode requires a Wire value type",
        ),
        (
            "TransitiveRecordWithAsset",
            r#"app "BadEncodeTransitiveAsset" {
                layout workspace;
                type Payload = json;
                record InnerAsset { a: asset<image>; }
                record OuterAsset { inner: InnerAsset; }
                fn enc(w: OuterAsset) -> option<Payload> = Payload::encode(w);
                actor main {
                    view { <p>ok</p> }
                }
            }"#,
            Profile::Uix1,
            "encode requires a Wire value type",
        ),
        (
            "TransitiveUnionWithAsset",
            r#"app "BadEncodeTransitiveAssetUnion" {
                layout workspace;
                type Payload = json;
                record InnerAsset { a: asset<image>; }
                union OuterAssetUnion { Wrapped(InnerAsset); Empty; }
                fn enc(w: OuterAssetUnion) -> option<Payload> = Payload::encode(w);
                actor main {
                    view { <p>ok</p> }
                }
            }"#,
            Profile::Uix1,
            "encode requires a Wire value type",
        ),
        (
            "Document",
            r#"app "BadEncodeDoc" {
                layout workspace;
                type Payload = json;
                actor main {
                    state d: option<document> = null;
                    derive bad: option<Payload> = match (d) { Some(doc) => Payload::encode(doc); None => null; };
                    view { <p>{text(has_value(bad))}</p> }
                }
            }"#,
            Profile::Uix1,
            "encode requires a Wire value type",
        ),
        (
            "TransitiveRecordWithDocument",
            r#"app "BadEncodeTransitiveDoc" {
                layout workspace;
                type Payload = json;
                record InnerDoc { d: document; }
                record OuterDoc { inner: InnerDoc; }
                fn enc(w: OuterDoc) -> option<Payload> = Payload::encode(w);
                actor main {
                    view { <p>ok</p> }
                }
            }"#,
            Profile::Uix1,
            "encode requires a Wire value type",
        ),
        (
            "TransitiveUnionWithDocument",
            r#"app "BadEncodeTransitiveDocUnion" {
                layout workspace;
                type Payload = json;
                record InnerDoc { d: document; }
                union OuterDocUnion { Wrapped(InnerDoc); Empty; }
                fn enc(w: OuterDocUnion) -> option<Payload> = Payload::encode(w);
                actor main {
                    view { <p>ok</p> }
                }
            }"#,
            Profile::Uix1,
            "encode requires a Wire value type",
        ),
        (
            "DocumentValue",
            r#"app "BadEncodeDocVal" {
                layout workspace;
                type Payload = json;
                actor main {
                    state d: option<document> = null;
                    derive bad: option<Payload> = match (d) { Some(doc) => Payload::encode(document_value(doc)); None => null; };
                    view { <p>{text(has_value(bad))}</p> }
                }
            }"#,
            Profile::Uix1,
            "encode requires a Wire value type",
        ),
        (
            "DocText",
            r#"app "BadEncodeDocText" {
                layout workspace;
                type Payload = json;
                actor main {
                    state d: option<doc_text> = null;
                    derive bad: option<Payload> = match (d) { Some(dt) => Payload::encode(dt); None => null; };
                    view { <p>{text(has_value(bad))}</p> }
                }
            }"#,
            Profile::Uix1,
            "encode requires a Wire value type",
        ),
    ];

    for (label, src, profile, expected_msg) in bad_encode_programs {
        let program = parser::parse(src).unwrap_or_else(|e| panic!("parse {label}: {e}"));
        let policy = empty_policy(&program);
        let err = check_profile(&program, &policy, *profile)
            .err()
            .unwrap_or_else(|| panic!("Payload::encode({label}) must fail"));
        assert_eq!(
            err.code, "TYPE",
            "unexpected error code for Payload::encode({label}): {err}"
        );
        assert!(
            err.message.contains(expected_msg),
            "Payload::encode({label}) expected message containing `{expected_msg}`, got: {}",
            err.message
        );
    }

    // 3. Generic constraint checks on decode_json::<T> and Payload::encode:
    //    - `T: Value` is too weak for `decode_json::<T>`
    //    - `T: Wire` instantiated with `document` is rejected for both decode_json and Payload::encode
    //    - `T: Wire` instantiated with `option<number>` is rejected for decode_json
    //    - `T: Wire` instantiated with `outcome<number>` is rejected for Payload::encode
    let bad_generic_programs: &[(&str, &str, &[&str], &str)] = &[
        (
            "GenericValueBound",
            r#"app "BadGenericValue" {
                layout workspace;
                type Payload = json;
                fn bad<T: Value>(j: Payload) -> option<T> = decode_json::<T>(j);
                actor main {
                    state raw: Payload = "{}";
                    derive ok: bool = has_value(bad::<text>(raw));
                    view { <p>{text(ok)}</p> }
                }
            }"#,
            &["TYPE"],
            "decode_json target type must be a non-option Wire type",
        ),
        (
            "GenericWireInstantiatedWithDocument",
            r#"app "BadGenericWireDoc" {
                layout workspace;
                type Payload = json;
                fn g<T: Wire>(j: Payload) -> option<T> = decode_json::<T>(j);
                actor main {
                    state raw: Payload = "{}";
                    derive ok: bool = has_value(g::<document>(raw));
                    view { <p>{text(ok)}</p> }
                }
            }"#,
            &["TYPE"],
            "decode_json target type must be a non-option Wire type",
        ),
        (
            "GenericWireInstantiatedWithOption",
            r#"app "BadGenericWireOption" {
                layout workspace;
                type Payload = json;
                fn g<T: Wire>(j: Payload) -> option<T> = decode_json::<T>(j);
                actor main {
                    state raw: Payload = "null";
                    derive ok: bool = has_value(g::<option<number>>(raw));
                    view { <p>{text(ok)}</p> }
                }
            }"#,
            &["GENERIC", "TYPE", "OPTION_NESTING"],
            "option",
        ),
        (
            "GenericWireHasValueInstantiatedWithOption",
            r#"app "BadGenericWireOptionInner" {
                layout workspace;
                type Payload = json;
                fn g<T: Wire>(j: Payload) -> bool = has_value(decode_json::<T>(j));
                actor main {
                    state raw: Payload = "null";
                    derive ok: bool = g::<option<number>>(raw);
                    view { <p>{text(ok)}</p> }
                }
            }"#,
            &["TYPE"],
            "decode_json target type must be a non-option Wire type",
        ),
        (
            "GenericWireEncodeInstantiatedWithDocument",
            r#"app "BadGenericEncodeDoc" {
                layout workspace;
                type Payload = json;
                fn g<T: Wire>(v: T) -> option<Payload> = Payload::encode(v);
                actor main {
                    state d: option<document> = null;
                    derive ok: bool = match (d) {
                        Some(doc) => has_value(g::<document>(doc));
                        None => false;
                    };
                    view { <p>{text(ok)}</p> }
                }
            }"#,
            &["TYPE"],
            "Payload::encode requires a Wire value type",
        ),
        (
            "GenericWireEncodeInstantiatedWithOutcome",
            r#"app "BadGenericEncodeOutcome" {
                layout workspace;
                type Payload = json;
                fn g<T: Wire>(v: T) -> option<Payload> = Payload::encode(v);
                fn use_g(o: outcome<number>) -> option<Payload> = g::<outcome<number>>(o);
                actor main {
                    view { <p>ok</p> }
                }
            }"#,
            &["TYPE"],
            "Payload::encode requires a Wire value type",
        ),
    ];

    for (label, src, allowed_codes, expected_msg) in bad_generic_programs {
        let program = parser::parse(src).unwrap_or_else(|e| panic!("parse {label}: {e}"));
        let policy = empty_policy(&program);
        let err = check_profile(&program, &policy, Profile::Uix1)
            .err()
            .unwrap_or_else(|| panic!("{label} must fail"));
        assert!(
            allowed_codes.contains(&err.code.as_str()),
            "unexpected error code for {label}: {err} (expected one of {allowed_codes:?})"
        );
        assert!(
            err.message.contains(expected_msg),
            "{label} expected message containing `{expected_msg}`, got: {}",
            err.message
        );
    }

    // 4. Payload::encode DOES accept top-level option<text>, while decode_json rejects option<text>.
    let ok_opt_encode = r#"app "OkOptEncode" {
        layout workspace;
        type Payload = json;
        actor main {
            state maybe: option<text> = null;
            derive enc: option<Payload> = Payload::encode(maybe);
            view { <p>{text(has_value(enc))}</p> }
        }
    }"#;
    let program = parser::parse(ok_opt_encode).unwrap();
    let policy = empty_policy(&program);
    check_profile(&program, &policy, Profile::Legacy).expect("Payload::encode(option<text>) ok");
}

#[test]
fn uix1_only_zone_and_format_number_gating() {
    let zone_date = r#"app "ZoneDate" {
        layout workspace;
        type Day = date;
        type Moment = instant;
        actor main {
            state ts: Moment = "2024-07-01T03:30:00.000Z";
            derive d: option<Day> = Day::from_instant(ts, Zone::literal("America/New_York"));
            view { <p>{text(has_value(d))}</p> }
        }
    }"#;
    let zone_instant = r#"app "ZoneInstant" {
        layout workspace;
        type Day = date;
        type Moment = instant;
        actor main {
            state d: Day = "2024-07-01";
            derive ts: option<Moment> = Moment::from_date(d, Zone::literal("America/New_York"));
            view { <p>{text(has_value(ts))}</p> }
        }
    }"#;
    let fmt_number = r#"app "FormatNumber" {
        layout workspace;
        actor main {
            state n: number = 1234.567;
            derive out: text = format_number(n, DecimalFormat {
                min_fraction: 2,
                max_fraction: 2,
                rounding: Rounding::literal("half_even"),
                grouping: Grouping::literal("grouped")
            });
            view { <p>{out}</p> }
        }
    }"#;

    for (label, src) in [
        ("Date::from_instant", zone_date),
        ("Instant::from_date", zone_instant),
        ("format_number", fmt_number),
    ] {
        let program = parser::parse(src).unwrap();
        let legacy_policy = empty_policy(&program);
        let legacy_err = check_profile(&program, &legacy_policy, Profile::Legacy)
            .err()
            .unwrap_or_else(|| panic!("{label} must fail in web-legacy"));
        assert!(
            matches!(
                legacy_err.code.as_str(),
                "UIX_PROFILE" | "UIX_FORMAT" | "UNKNOWN_TYPE"
            ),
            "{label} in web-legacy: {legacy_err}"
        );

        let uix_policy = uix_zone_policy(&program, &["America/New_York"]);
        let checked = check_profile(&program, &uix_policy, Profile::Uix1)
            .unwrap_or_else(|e| panic!("{label} must pass in web-uix-1: {e}"));
        let js = web::emit(&checked);
        assert_eq!(ir_schema_version(&js), CONVERSION_SCHEMA_VERSION);
        parse_js_clean(js.files.get("app.js").unwrap());
    }

    // Calling format_number directly in web-legacy without UIX-13 types explicitly returns UIX_FORMAT.
    let fmt_number_direct = r#"app "FormatNumberDirect" {
        layout workspace;
        actor main {
            state n: number = 1.5;
            derive out: text = format_number(n, n);
            view { <p>{out}</p> }
        }
    }"#;
    let p_direct = parser::parse(fmt_number_direct).unwrap();
    let pol_direct = empty_policy(&p_direct);
    let err_direct = check_profile(&p_direct, &pol_direct, Profile::Legacy)
        .err()
        .expect("format_number must fail in web-legacy");
    assert_eq!(err_direct.code, "UIX_FORMAT");

    // Date::from_instant returns option<Date>, so binding directly to non-option Day fails with TYPE.
    let non_opt_zone_date = r#"app "ZoneDateNonOpt" {
        layout workspace;
        type Day = date;
        type Moment = instant;
        actor main {
            state ts: Moment = "2024-07-01T03:30:00.000Z";
            derive d: Day = Day::from_instant(ts, Zone::literal("America/New_York"));
            view { <p>{text(d)}</p> }
        }
    }"#;
    let p_non_opt = parser::parse(non_opt_zone_date).unwrap();
    let pol_non_opt = uix_zone_policy(&p_non_opt, &["America/New_York"]);
    let err_non_opt = check_profile(&p_non_opt, &pol_non_opt, Profile::Uix1)
        .err()
        .expect("Day::from_instant must return option<Day>, not Day");
    assert_eq!(err_non_opt.code, "TYPE");
}

#[test]
fn module_linking_generic_specialization_and_formatter_roundtrip() {
    // 1. Module linking + renaming + runtime schema retention
    let mut files: BTreeMap<String, String> = BTreeMap::new();
    files.insert(
        "types.wodget".into(),
        r#"module {
            type Int32 = integer { bits: 32; signed: true; };
            type Money = decimal { precision: 10; scale: 2; };
            type Payload = json;
            record LineItem {
                qty: Int32;
                price: Money;
            }
            export { Int32, Money, Payload, LineItem };
        }"#
        .into(),
    );
    files.insert(
        "app.wodget".into(),
        r#"app "ModuleConv" {
            layout workspace;
            import { Int32, Money, Payload, LineItem } from "./types.wodget";

            fn wrap_json<T: Wire>(v: T) -> option<Payload> = Payload::encode(v);
            fn unwrap_json<T: Wire>(raw: Payload) -> option<T> = decode_json::<T>(raw);

            actor main {
                state raw: Payload = "{}";
                state n: number = 3.5;
                derive q: option<Int32> = Int32::parse("5");
                derive p: option<Money> = Money::from_number(n, Rounding::literal("half_even"));
                derive item: LineItem = LineItem {
                    qty: value_or(q, Int32::literal("0")),
                    price: value_or(p, Money::literal("0.00"))
                };
                derive enc: option<Payload> = wrap_json::<LineItem>(item);
                derive dec: option<LineItem> = unwrap_json::<LineItem>(value_or(enc, raw));
                derive qty_num: number = number(value_or(dec, item).qty);
                view { <p>{text(qty_num)}</p> }
            }
        }"#
        .into(),
    );

    // 1a. Module linking + renaming works in both web-legacy and web-uix-1
    let mut legacy_files = BTreeMap::new();
    legacy_files.insert("types.wodget".into(), files["types.wodget"].clone());
    legacy_files.insert(
        "app.wodget".into(),
        r#"app "ModuleConvLegacy" {
            layout workspace;
            import { Int32, Money, Payload, LineItem } from "./types.wodget";
            actor main {
                state raw: Payload = "{}";
                state n: number = 3.5;
                derive q: option<Int32> = Int32::parse("5");
                derive p: option<Money> = Money::from_number(n, Rounding::literal("half_even"));
                derive item: LineItem = LineItem {
                    qty: value_or(q, Int32::literal("0")),
                    price: value_or(p, Money::literal("0.00"))
                };
                derive enc: option<Payload> = Payload::encode(item);
                derive dec: option<LineItem> = decode_json::<LineItem>(value_or(enc, raw));
                derive qty_num: number = number(value_or(dec, item).qty);
                view { <p>{text(qty_num)}</p> }
            }
        }"#
        .into(),
    );
    let linked_legacy = modules::link("app.wodget", &legacy_files).expect("legacy module link");
    let legacy_policy = empty_policy(&linked_legacy.program);
    for profile in [Profile::Legacy, Profile::Uix1] {
        let checked = check_profile(&linked_legacy.program, &legacy_policy, profile)
            .unwrap_or_else(|e| panic!("module check failed in {profile:?}: {e}"));
        let js_artifacts = web::emit(&checked);
        assert_eq!(ir_schema_version(&js_artifacts), CONVERSION_SCHEMA_VERSION);
        let app_js = js_artifacts.files.get("app.js").unwrap();
        parse_js_clean(app_js);
        let cfg = extract_program_config(app_js);
        let scalars = cfg["scalars"].as_object().unwrap();
        assert!(scalars.contains_key("M$types.wodget::Int32"));
        assert!(scalars.contains_key("M$types.wodget::Money"));
        assert!(scalars.contains_key("M$types.wodget::Payload"));
        assert!(scalars.contains_key("Rounding"));

        let wasm_bundle = wodget::wasm::emit(&checked).expect("WASM emit for linked module");
        let slice0 = wasm_bundle
            .binary_files
            .get("actor-0.wir")
            .expect("per-actor slice actor-0.wir");
        let (ver, _, strings) = read_wir_header(slice0);
        assert_eq!(ver, wodget::wasm::ir_encode::WIR_STORE_SCHEMA_VERSION);
        assert!(strings.iter().any(|s| s.starts_with("$decode_json:")));
        assert!(strings.iter().any(|s| s.starts_with("$encode_json:")));
    }

    // 1b. Generic specialization (`fn wrap_json<T: Wire>`, `fn unwrap_json<T: Wire>`) in web-uix-1
    let linked = modules::link("app.wodget", &files).expect("generic module link");
    let policy = empty_policy(&linked.program);
    let checked = check_profile(&linked.program, &policy, Profile::Uix1)
        .expect("module+generic check in web-uix-1");
    let js_artifacts = web::emit(&checked);
    assert_eq!(ir_schema_version(&js_artifacts), CONVERSION_SCHEMA_VERSION);
    let app_js = js_artifacts.files.get("app.js").unwrap();
    parse_js_clean(app_js);
    let wasm_bundle = wodget::wasm::emit(&checked).expect("WASM emit for generic module");
    let slice0 = wasm_bundle
        .binary_files
        .get("actor-0.wir")
        .expect("per-actor slice actor-0.wir");
    let (ver, _, strings) = read_wir_header(slice0);
    assert_eq!(ver, wodget::wasm::ir_encode::WIR_STORE_SCHEMA_VERSION);
    assert!(strings.iter().any(|s| s.starts_with("$decode_json:")));
    assert!(strings.iter().any(|s| s.starts_with("$encode_json:")));

    // 2. Formatter round-trip for Scalar::op(a, b) and decode_json::<T>(j)
    let raw_src = r#"app "FmtConv" { layout workspace; type Int32 = integer { bits: 32; signed: true; }; type Money = decimal { precision: 10; scale: 2; }; type Day = date; type Payload = json; record Item { n: number; } actor main { state x: number = 1.25; state raw: Payload = "{}"; derive m: option<Money> = Money::from_number(x, Rounding::literal("half_even")); derive d: option<Day> = Day::from_parts(2024, 2, 29); derive h: option<Int32> = Int32::parse_radix("ff", 16); derive dec: option<Item> = decode_json::<Item>(raw); derive enc: option<Payload> = Payload::encode(Item { n: x }); view { <p>{text(has_value(dec))}</p> } } }"#;
    let formatted = format_source(raw_src).expect("format_source");
    for expected in [
        r#"Money::from_number(x, Rounding::literal("half_even"))"#,
        "Day::from_parts(2024, 2, 29)",
        r#"Int32::parse_radix("ff", 16)"#,
        "decode_json::<Item>(raw)",
        "Payload::encode(Item {",
    ] {
        assert!(
            formatted.contains(expected),
            "formatted source missing `{expected}`:\n{formatted}"
        );
    }
    assert_eq!(
        formatted,
        format_source(&formatted).expect("second format pass"),
        "formatter must be a fixed point"
    );
    let reparsed = parser::parse(&formatted).expect("reparse formatted source");
    let pol = empty_policy(&reparsed);
    check_profile(&reparsed, &pol, Profile::Legacy).expect("recheck formatted source");
}

// ============================================================================
// 2. Strict Backwards Compatibility Tests
// ============================================================================

#[test]
fn backwards_compat_ir_schema_and_wir_version_gating() {
    // A. Legacy app with NO new conversions keeps SCHEMA_VERSION (< 58) and WIR v7!
    let plain_app = r#"app "PlainLegacy" {
        layout workspace;
        type Int32 = integer { bits: 32; signed: true; };
        actor main {
            state count: number = 1;
            state id: Int32 = "42";
            derive doubled: number = count + count;
            derive label: text = text(id);
            view { <p>{label} {text(doubled)}</p> }
        }
    }"#;
    let p_plain = parser::parse(plain_app).unwrap();
    let pol_plain = empty_policy(&p_plain);
    let checked_plain = check_profile(&p_plain, &pol_plain, Profile::Legacy).unwrap();
    let plain_schema = ir_schema_version(&web::emit(&checked_plain));
    assert_eq!(plain_schema, SCHEMA_VERSION);
    assert!(plain_schema < CONVERSION_SCHEMA_VERSION);
    let shared_opts = WasmEmitOptions {
        per_actor_isolation: false,
        ..WasmEmitOptions::default()
    };
    let bundle_plain = compile_wasm(plain_app, &pol_plain, Profile::Legacy, &shared_opts).unwrap();
    let (ver_plain, _, _) = read_wir_header(bundle_plain.app_wir.as_deref().unwrap());
    assert_eq!(ver_plain, WIR_VERSION, "plain app must stay WIR v7");

    // B. App using Tier 1-2 conversions WITHOUT JSON or TZ zone tables bumps IR to 58,
    //    but keeps WIR v7 (NOT v9)!
    let tier12_no_v9 = r#"app "Tier12NoV9" {
        layout workspace;
        type Int32 = integer { bits: 32; signed: true; };
        type Money = decimal { precision: 10; scale: 2; };
        type Day = date;
        actor main {
            state i: Int32 = "42";
            state d: Day = "2024-02-29";
            derive n: number = number(i);
            derive t: number = trunc(n + 0.7);
            derive m: option<Money> = Money::from_number(t, Rounding::literal("half_even"));
            derive dp: DateParts = date_parts(d);
            view { <p>{text(dp.year)} {text(has_value(m))}</p> }
        }
    }"#;
    let p_t12 = parser::parse(tier12_no_v9).unwrap();
    let pol_t12 = empty_policy(&p_t12);
    let checked_t12 = check_profile(&p_t12, &pol_t12, Profile::Legacy).unwrap();
    assert_eq!(
        ir_schema_version(&web::emit(&checked_t12)),
        CONVERSION_SCHEMA_VERSION
    );
    let bundle_t12 = compile_wasm(tier12_no_v9, &pol_t12, Profile::Legacy, &shared_opts).unwrap();
    let (ver_t12, _, _) = read_wir_header(bundle_t12.app_wir.as_deref().unwrap());
    assert_eq!(
        ver_t12, WIR_VERSION,
        "conversions without type_table or zone_tables must stay WIR v7"
    );

    // C. App using decode_json bumps IR to 58 AND WIR to v9 (type_table required)!
    let json_v9 = r#"app "JsonV9" {
        layout workspace;
        type Payload = json;
        record Boxed { n: number; }
        actor main {
            state raw: Payload = "{}";
            derive b: option<Boxed> = decode_json::<Boxed>(raw);
            view { <p>{text(has_value(b))}</p> }
        }
    }"#;
    let p_jv9 = parser::parse(json_v9).unwrap();
    let pol_jv9 = empty_policy(&p_jv9);
    let checked_jv9 = check_profile(&p_jv9, &pol_jv9, Profile::Legacy).unwrap();
    assert_eq!(
        ir_schema_version(&web::emit(&checked_jv9)),
        CONVERSION_SCHEMA_VERSION
    );
    let bundle_jv9 = compile_wasm(json_v9, &pol_jv9, Profile::Legacy, &shared_opts).unwrap();
    let (ver_jv9, _, _) = read_wir_header(bundle_jv9.app_wir.as_deref().unwrap());
    assert_eq!(ver_jv9, WIR_CONV_VERSION, "decode_json must emit WIR v9");

    // D. App using Day::from_instant with configured IANA zone bumps IR to 58 AND WIR to v9!
    let tz_v9 = r#"app "TzV9" {
        layout workspace;
        type Day = date;
        type Moment = instant;
        actor main {
            state ts: Moment = "2024-07-01T03:30:00.000Z";
            derive d: option<Day> = Day::from_instant(ts, Zone::literal("America/New_York"));
            view { <p>{text(has_value(d))}</p> }
        }
    }"#;
    let p_tz = parser::parse(tz_v9).unwrap();
    let pol_tz = uix_zone_policy(&p_tz, &["America/New_York"]);
    let checked_tz = check_profile(&p_tz, &pol_tz, Profile::Uix1).unwrap();
    assert_eq!(
        ir_schema_version(&web::emit(&checked_tz)),
        CONVERSION_SCHEMA_VERSION
    );
    let bundle_tz = compile_wasm(tz_v9, &pol_tz, Profile::Uix1, &shared_opts).unwrap();
    let (ver_tz, _, strings_tz) = read_wir_header(bundle_tz.app_wir.as_deref().unwrap());
    assert_eq!(
        ver_tz, WIR_CONV_VERSION,
        "zone-aware date/instant conversion with zone tables must emit WIR v9"
    );
    assert!(strings_tz.iter().any(|s| s == "America/New_York"));
}

#[test]
fn user_defined_functions_keep_precedence_over_all_fallback_builtins() {
    let source = r#"app "UserShadowFns" {
        layout workspace;
        fn trunc(x: text) -> text = x;
        fn try_text(x: number) -> number = x + 1;
        fn epoch_ms(x: number) -> number = x + 2;
        fn date_parts(x: number) -> number = x + 3;
        fn to_fixed(x: number) -> number = x + 4;
        fn exact_number(x: text) -> text = x;
        fn approx_number(x: text) -> text = x;
        fn format_radix(x: text) -> text = x;
        fn code_point_at(x: number) -> number = x + 5;
        fn from_code_point(x: text) -> text = x;
        fn decode_json(x: text) -> text = x;
        fn format_number(x: text) -> text = x;

        actor main {
            state s: text = "hi";
            state n: number = 10;
            derive a: text = trunc(s);
            derive b: number = try_text(n);
            derive c: number = epoch_ms(n);
            derive d: number = date_parts(n);
            derive e: number = to_fixed(n);
            derive f: text = exact_number(s);
            derive g: text = approx_number(s);
            derive h: text = format_radix(s);
            derive i: number = code_point_at(n);
            derive j: text = from_code_point(s);
            derive k: text = decode_json(s);
            derive l: text = format_number(s);
            view {
                <p>{a} {f} {g} {h} {j} {k} {l}</p>
                <p>{text(b + c + d + e + i)}</p>
            }
        }
    }"#;

    let program = parser::parse(source).expect("parse user-shadowed functions");
    let policy = empty_policy(&program);
    for profile in [Profile::Legacy, Profile::Uix1] {
        let checked = check_profile(&program, &policy, profile)
            .unwrap_or_else(|e| panic!("user function shadowing failed in {profile:?}: {e}"));
        let artifacts = web::emit(&checked);
        let schema_v = ir_schema_version(&artifacts);
        assert!(
            schema_v < CONVERSION_SCHEMA_VERSION,
            "user-defined functions shadowing fallback builtins must not bump to schema 58 (got {schema_v})"
        );
        parse_js_clean(artifacts.files.get("app.js").unwrap());
    }
}

#[test]
fn legacy_user_defined_rounding_and_date_parts_types_still_compile() {
    // 1. User-defined record `Rounding` and record `DateParts` in web-legacy
    let user_records = r#"app "UserTypes" {
        layout workspace;
        record Rounding { label: text; digits: number; }
        record DateParts { custom: text; }
        actor main {
            state r: Rounding = { label: "bankers", digits: 2 };
            state dp: DateParts = { custom: "2024" };
            view { <p>{r.label} {dp.custom}</p> }
        }
    }"#;
    let p1 = parser::parse(user_records).unwrap();
    let pol1 = empty_policy(&p1);
    let c1 = check_profile(&p1, &pol1, Profile::Legacy).expect("user Rounding/DateParts records");
    let a1 = web::emit(&c1);
    assert!(ir_schema_version(&a1) < CONVERSION_SCHEMA_VERSION);
    parse_js_clean(a1.files.get("app.js").unwrap());

    // 2. User-defined enum scalar `Rounding` and union `DateParts` in web-legacy
    let user_scalar_and_union = r#"app "UserScalarUnion" {
        layout workspace;
        type Rounding = enum { values: ["floor", "ceil"]; };
        union DateParts { Year(number); Unknown; }
        actor main {
            state r: Rounding = "floor";
            derive dp: DateParts = DateParts::Year(2026);
            view { <p>{text(r)}</p> }
        }
    }"#;
    let p2 = parser::parse(user_scalar_and_union).unwrap();
    let pol2 = empty_policy(&p2);
    let c2 =
        check_profile(&p2, &pol2, Profile::Legacy).expect("user Rounding scalar & DateParts union");
    let a2 = web::emit(&c2);
    assert!(ir_schema_version(&a2) < CONVERSION_SCHEMA_VERSION);
    parse_js_clean(a2.files.get("app.js").unwrap());

    // 3. Calling `date_parts(d)` when `DateParts` is shadowed produces a clear TYPE error.
    let shadowed_date_parts_call = r#"app "ShadowDatePartsCall" {
        layout workspace;
        type Day = date;
        record DateParts { custom: text; }
        actor main {
            state d: Day = "2024-02-29";
            derive p: DateParts = date_parts(d);
            view { <p>{p.custom}</p> }
        }
    }"#;
    let p3 = parser::parse(shadowed_date_parts_call).unwrap();
    let pol3 = empty_policy(&p3);
    let err = check_profile(&p3, &pol3, Profile::Legacy)
        .err()
        .expect("date_parts with shadowed DateParts must fail");
    assert_eq!(err.code, "TYPE");
    assert!(
        err.message.contains("DateParts"),
        "expected DateParts diagnostic: {}",
        err.message
    );
}

// ============================================================================
// 3. Flow-Contract Soundness Tests (ALL 10+ Cases + Paired Non-Tautological Controls!)
// ============================================================================

fn flow_app(secret_type: &str, expr_to_sink: &str, sink_type: &str) -> String {
    format!(
        r#"app "FlowConv" {{
            layout workspace;
            {CORE_SCALARS}
            record Empty {{}}
            record SecretBox {{
                pub_val: text;
                sec: {secret_type};
            }}
            capability read_secret mutation(Empty) -> SecretBox;
            capability send_sink mutation({sink_type}) -> text;
            actor main {{
                uses read_secret, send_sink;
                state out: text = "";
                action go() {{
                    let secret = await read_secret(Empty {{}});
                    let reply = await send_sink({expr_to_sink});
                    set out = reply;
                }}
                view {{
                    <button on:click={{go()}}>Go</button>
                    <p>{{out}}</p>
                }}
            }}
        }}"#
    )
}

fn forbid_secret_to_sink() -> String {
    contract(
        vec![
            result("src", "read_secret", json!(["sec"])),
            argument("sink", "send_sink", json!([])),
        ],
        &[("no_leak", "src", "sink")],
    )
}

fn assert_flow_case_with_control(
    label: &str,
    profile: Profile,
    secret_type: &str,
    leak_expr: &str,
    control_expr: &str,
    sink_type: &str,
    contract_json: &str,
) {
    let leak_src = flow_app(secret_type, leak_expr, sink_type);
    let leak_program =
        parser::parse(&leak_src).unwrap_or_else(|e| panic!("parse {label} (leak): {e}"));
    let leak_policy = empty_policy(&leak_program);
    let leak_report = violated(&leak_program, &leak_policy, profile, contract_json);
    assert_eq!(
        status(&leak_report, "no_leak"),
        RuleStatus::Violated,
        "{label} must detect FLOW_CONTRACT_VIOLATION"
    );

    let ctrl_src = flow_app(secret_type, control_expr, sink_type);
    let ctrl_program =
        parser::parse(&ctrl_src).unwrap_or_else(|e| panic!("parse {label} (control): {e}"));
    let ctrl_policy = empty_policy(&ctrl_program);
    let ctrl_report = passed(&ctrl_program, &ctrl_policy, profile, contract_json);
    assert_eq!(
        status(&ctrl_report, "no_leak"),
        RuleStatus::Passed,
        "{label} control (passing public/constant arg to send_sink) must report Passed (proving violation is NOT from await pc taint)"
    );
}

#[test]
fn flow_contract_soundness_all_conversion_channels_and_controls() {
    let rule = forbid_secret_to_sink();

    // 1. secret.sec: Int32 -> number(secret.sec) -> sink: VIOLATION DETECTED (control: Passed)
    assert_flow_case_with_control(
        "int32 -> number",
        Profile::Legacy,
        "Int32",
        "number(secret.sec)",
        "value_or(number(secret.pub_val), 0)",
        "number",
        &rule,
    );

    // 2. secret.sec: text -> has_value(number(secret.sec)) -> sink: VIOLATION DETECTED (option presence channel!)
    assert_flow_case_with_control(
        "text -> has_value(number(secret.sec))",
        Profile::Legacy,
        "text",
        "has_value(number(secret.sec))",
        "has_value(number(secret.pub_val))",
        "bool",
        &rule,
    );

    // 3. secret.sec: text -> match (bool(secret.sec)) { Some(_) => "a"; None => "b"; } -> sink: VIOLATION DETECTED
    assert_flow_case_with_control(
        "text -> match bool(secret.sec) validity control channel",
        Profile::Legacy,
        "text",
        r#"match (bool(secret.sec)) { Some(v) => "a"; None => "b"; }"#,
        "secret.pub_val",
        "text",
        &rule,
    );

    // 4. secret.sec: Money -> approx_number -> trunc -> to_fixed(..., 0) -> sink: VIOLATION DETECTED (lossy chain)
    assert_flow_case_with_control(
        "Money -> approx_number -> trunc -> to_fixed",
        Profile::Legacy,
        "Money",
        r#"value_or(to_fixed(trunc(approx_number(secret.sec)), 0), "0")"#,
        "secret.pub_val",
        "text",
        &rule,
    );

    // 5. secret.sec: Int64 -> Int32(secret.sec) -> value_or(..., zero) -> sink: VIOLATION DETECTED (range-narrowing presence)
    assert_flow_case_with_control(
        "Int64 -> Int32(secret.sec) -> value_or",
        Profile::Legacy,
        "Int64",
        r#"value_or(Int32(secret.sec), Int32::literal("0"))"#,
        r#"value_or(Int32::parse(secret.pub_val), Int32::literal("0"))"#,
        "Int32",
        &rule,
    );

    // 6. SecretBox { pub_val: text, sec: text } -> Payload::encode(secret) -> decode_json::<SecretBox>(j) -> .pub_val -> sink:
    //    VIOLATION DETECTED (cross-field conservative JSON roundtrip!), while secret.pub_val directly is Passed!
    assert_flow_case_with_control(
        "JSON encode/decode cross-field taint",
        Profile::Legacy,
        "text",
        r#"value_or(decode_json::<SecretBox>(value_or(Payload::encode(secret), Payload::literal("{}"))), SecretBox { pub_val: "", sec: "" }).pub_val"#,
        "secret.pub_val",
        "text",
        &rule,
    );

    // 7. secret.sec: Moment -> epoch_ms -> Moment::from_epoch_ms -> Day::from_instant_utc -> date_parts(...).year -> sink:
    //    VIOLATION DETECTED
    assert_flow_case_with_control(
        "Moment -> epoch_ms -> from_epoch_ms -> from_instant_utc -> date_parts.year",
        Profile::Legacy,
        "Moment",
        r#"date_parts(Day::from_instant_utc(value_or(Moment::from_epoch_ms(epoch_ms(secret.sec)), Moment::literal("1970-01-01T00:00:00.000Z")))).year"#,
        "value_or(number(secret.pub_val), 0)",
        "number",
        &rule,
    );

    // 8. secret.sec: NoteBody -> has_value(try_text(secret.sec)) -> sink: VIOLATION DETECTED (4096B narrowing presence)
    assert_flow_case_with_control(
        "NoteBody -> has_value(try_text(secret.sec))",
        Profile::Legacy,
        "NoteBody",
        "has_value(try_text(secret.sec))",
        "has_value(number(secret.pub_val))",
        "bool",
        &rule,
    );

    // 9a. Auxiliary argument taint: to_fixed(1.234, secret.sec) -> sink: VIOLATION DETECTED
    assert_flow_case_with_control(
        "aux arg: to_fixed(1.234, secret_digits)",
        Profile::Legacy,
        "number",
        r#"value_or(to_fixed(1.234, secret.sec), "")"#,
        "secret.pub_val",
        "text",
        &rule,
    );

    // 9b. Auxiliary argument taint: format_radix(42, secret.sec) -> sink: VIOLATION DETECTED
    assert_flow_case_with_control(
        "aux arg: format_radix(42, secret_radix)",
        Profile::Legacy,
        "number",
        r#"value_or(format_radix(42, secret.sec), "")"#,
        "secret.pub_val",
        "text",
        &rule,
    );

    // 9c. Auxiliary argument taint: code_point_at("abc", secret.sec) -> sink: VIOLATION DETECTED
    assert_flow_case_with_control(
        "aux arg: code_point_at(\"abc\", secret_idx)",
        Profile::Legacy,
        "number",
        r#"value_or(code_point_at("abc", secret.sec), 0)"#,
        "value_or(number(secret.pub_val), 0)",
        "number",
        &rule,
    );

    // 9d. Auxiliary argument taint: Money::from_number(1.234, secret.sec) -> sink: VIOLATION DETECTED
    assert_flow_case_with_control(
        "aux arg: Money::from_number(1.234, secret_rounding)",
        Profile::Legacy,
        "Rounding",
        r#"value_or(Money::from_number(1.234, secret.sec), Money::literal("0.00"))"#,
        r#"value_or(Money::parse(secret.pub_val), Money::literal("0.00"))"#,
        "Money",
        &rule,
    );

    // 10. Negative (no-false-positive) control test:
    //     converting ONLY secret.pub_val when secret.sec is secret MUST stay ALLOWED,
    //     while converting secret.sec in the exact same flow_app reports Violated!
    assert_flow_case_with_control(
        "public sibling conversion vs secret conversion",
        Profile::Legacy,
        "text",
        "trunc(value_or(number(secret.sec), 0))",
        "trunc(value_or(number(secret.pub_val), 0))",
        "number",
        &rule,
    );

    // 11. Zone-aware Date::from_instant presence channel (web-uix-1):
    //     has_value(Day::from_instant(secret.sec, Zone::literal("utc"))) -> sink: VIOLATION DETECTED
    assert_flow_case_with_control(
        "Moment -> has_value(Day::from_instant(secret.sec, utc))",
        Profile::Uix1,
        "Moment",
        r#"has_value(Day::from_instant(secret.sec, Zone::literal("utc")))"#,
        r#"has_value(Day::from_instant(Moment::literal("2024-07-01T00:00:00.000Z"), Zone::literal("utc")))"#,
        "bool",
        &rule,
    );
}

// ============================================================================
// 4. Cross-Runtime Parity Tests (Rust + Classic JS + WASM WIR v9)
// ============================================================================

#[test]
fn cross_runtime_comprehensive_app_js_and_wasm_parity() {
    let source = format!(
        r#"app "ParityShowcase" {{
            layout workspace;
            {CORE_SCALARS}
            record Order {{
                id: Int64;
                qty: Int32;
                total: Money;
                note: option<text>;
            }}
            union OutcomeTag {{
                Accepted(Int32);
                Rejected(text);
            }}
            actor main {{
                state raw_text: text = "123.45";
                state raw_bool: text = "false";
                state n: number = 1234.567;
                state i32_v: Int32 = "42";
                state i64_v: Int64 = "9007199254740993";
                state money_v: Money = "19.95";
                state dec4_v: Dec4 = "19.9555";
                state note_v: NoteBody = "A😀B";
                state day_v: Day = "2024-07-01";
                state moment_v: Moment = "2024-07-01T03:30:00.000Z";
                state raw_json: Payload = "{{}}";

                derive d_num: option<number> = number(raw_text);
                derive d_bool: option<bool> = bool(raw_bool);
                derive d_trunc: number = trunc(n);
                derive d_i32_num: number = number(i32_v);
                derive d_exact: option<number> = exact_number(i64_v);
                derive d_approx: number = approx_number(i64_v);
                derive d_money_n: option<Money> = Money::from_number(n, Rounding::literal("half_even"));
                derive d_rescale: option<Money> = Money::rescale(dec4_v, Rounding::literal("half_up"));
                derive d_int_dec: option<Int32> = Int32::from_decimal(money_v, Rounding::literal("down"));
                derive d_lenient_i: option<Int32> = Int32::parse(" +007 ");
                derive d_lenient_m: option<Money> = Money::parse(" 1.5 ");
                derive d_round_m: option<Money> = Money::parse_rounded(" 1.555 ", Rounding::literal("half_even"));
                derive d_fixed: option<text> = to_fixed(n, 2);
                derive d_fmt: text = format_number(n, DecimalFormat {{
                    min_fraction: 2,
                    max_fraction: 2,
                    rounding: Rounding::literal("half_even"),
                    grouping: Grouping::literal("grouped")
                }});
                derive d_try_txt: option<text> = try_text(note_v);
                derive d_epoch: number = epoch_ms(moment_v);
                derive d_from_epoch: option<Moment> = Moment::from_epoch_ms(d_epoch);
                derive d_day_utc: Day = Day::from_instant_utc(moment_v);
                derive d_day_ny: option<Day> = Day::from_instant(moment_v, Zone::literal("America/New_York"));
                derive d_inst_utc: Moment = Moment::from_date_utc(day_v);
                derive d_inst_ny: option<Moment> = Moment::from_date(day_v, Zone::literal("America/New_York"));
                derive d_parts: DateParts = date_parts(value_or(d_day_ny, day_v));
                derive d_from_parts: option<Day> = Day::from_parts(d_parts.year, d_parts.month, d_parts.day);
                derive d_radix_p: option<Int32> = Int32::parse_radix("-ff", 16);
                derive d_radix_f: option<text> = format_radix(i64_v, 16);
                derive d_cp: option<number> = code_point_at(note_v, 1);
                derive d_from_cp: option<text> = from_code_point(value_or(d_cp, 65));
                derive order: Order = Order {{ id: i64_v, qty: i32_v, total: money_v, note: "ok" }};
                derive enc_order: option<Payload> = Payload::encode(order);
                derive dec_order: option<Order> = decode_json::<Order>(value_or(enc_order, raw_json));
                derive enc_tag: option<Payload> = Payload::encode(OutcomeTag::Accepted(i32_v));
                derive dec_tag: option<OutcomeTag> = decode_json::<OutcomeTag>(value_or(enc_tag, raw_json));
                derive enc_parts: option<Payload> = Payload::encode(d_parts);
                derive dec_parts: option<DateParts> = decode_json::<DateParts>(value_or(enc_parts, raw_json));
                derive enc_rounding: option<Payload> = Payload::encode(Rounding::literal("half_even"));
                derive dec_rounding: option<Rounding> = decode_json::<Rounding>(value_or(enc_rounding, raw_json));

                view {{
                    <p>{{d_fmt}} {{text(has_value(d_day_ny))}} {{text(d_parts.year)}}</p>
                    <p>{{text(has_value(dec_order))}} {{text(has_value(dec_tag))}} {{text(has_value(dec_parts))}} {{text(has_value(dec_rounding))}}</p>
                }}
            }}
        }}"#
    );

    let program = parser::parse(&source).expect("parse parity app");
    let policy = uix_zone_policy(&program, &["America/New_York"]);
    let checked = check_profile(&program, &policy, Profile::Uix1).expect("check parity app");

    // 1. Classic JS emission + oxc_parser validation + schema & helper verification
    let js_artifacts = web::emit(&checked);
    assert_eq!(ir_schema_version(&js_artifacts), CONVERSION_SCHEMA_VERSION);
    let app_js = js_artifacts.files.get("app.js").expect("app.js");
    parse_js_clean(app_js);
    for helper in [
        "function convertValue(",
        "function decodeJson(",
        "function encodeJson(",
        "function formatNumberValue(",
        "function formatInstantZone(",
        "api.convert(",
        "api.decodeJson(",
        "api.encodeJson(",
        "api.format(",
    ] {
        assert!(app_js.contains(helper), "app.js missing `{helper}`");
    }
    let cfg = extract_program_config(app_js);
    for sc in [
        "Int32", "Int64", "Money", "Dec4", "NoteBody", "Day", "Moment", "Payload", "Rounding",
        "Zone",
    ] {
        assert!(
            cfg["scalars"].as_object().unwrap().contains_key(sc),
            "Classic JS config missing scalar {sc}"
        );
    }
    for rec in ["Order", "DateParts", "DecimalFormat"] {
        assert!(
            cfg["records"].as_object().unwrap().contains_key(rec),
            "Classic JS config missing record {rec}"
        );
    }
    assert!(
        cfg["unions"]
            .as_object()
            .unwrap()
            .contains_key("OutcomeTag")
    );

    // 2. WASM bundle emission + WIR v9 binary header & string table verification
    let wasm_bundle = compile_wasm(
        &source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile_wasm parity app");
    assert!(wasm_bundle.dom_shell_mjs.len() > 100);
    let (wir_ver, _, strings) = read_wir_header(wasm_bundle.app_wir.as_deref().unwrap());
    assert_eq!(wir_ver, WIR_CONV_VERSION, "expected WIR v9");
    for expected_op in [
        "$parse_number",
        "$parse_bool",
        "trunc",
        "$to_number",
        "$exact_number",
        "$approx_number",
        "$dec_from_number:Money",
        "$dec_rescale:Money",
        "$int_from_dec:Int32",
        "$parse_int:Int32",
        "$parse_dec:Money",
        "$parse_dec_rounded:Money",
        "$to_fixed",
        "format_number",
        "$try_text",
        "$epoch_ms",
        "$from_epoch_ms:Moment",
        "$date_utc:Day",
        "$date_zone:Day",
        "$instant_utc:Moment",
        "$instant_zone:Moment",
        "$date_parts",
        "$date_from_parts:Day",
        "$parse_radix:Int32",
        "$format_radix",
        "$code_point_at",
        "$from_code_point",
        "America/New_York",
        "Rounding",
    ] {
        assert!(
            strings.iter().any(|s| s == expected_op),
            "WIR string table missing `{expected_op}`"
        );
    }
    assert!(strings.iter().any(|s| s.starts_with("$decode_json:")));
    assert!(strings.iter().any(|s| s.starts_with("$encode_json:")));
}

#[test]
fn pure_rust_conversion_engine_edge_case_parity() {
    // Tier 1 exact binary64 / rounding / safe integer bounds
    assert_eq!(convert::parse_number("-0"), Some(0.0));
    assert!(!convert::parse_number("-0").unwrap().is_sign_negative());
    assert_eq!(convert::parse_number(" 1"), None);
    assert_eq!(convert::parse_number("+1"), None);
    assert_eq!(convert::parse_number("01"), None);
    assert_eq!(convert::parse_bool("true"), Some(true));
    assert_eq!(convert::parse_bool("false"), Some(false));
    assert_eq!(convert::parse_bool("TRUE"), None);
    assert_eq!(convert::trunc(-0.5), Some(0.0));
    assert!(!convert::trunc(-0.5).unwrap().is_sign_negative());

    assert_eq!(
        convert::exact_number("9007199254740991"),
        Some(9_007_199_254_740_991.0)
    );
    assert_eq!(
        convert::exact_number("9007199254740991.0"),
        Some(9_007_199_254_740_991.0)
    );
    assert_eq!(convert::exact_number("9007199254740992"), None);
    assert_eq!(convert::exact_number("9007199254740992.0"), None);
    assert_eq!(convert::exact_number("-9007199254740992.00"), None);
    assert_eq!(convert::exact_number("0.50"), Some(0.5));
    assert_eq!(convert::exact_number("0.10"), None);
    assert_eq!(convert::approx_number("0.10"), Some(0.1));

    assert_eq!(
        convert::int_from_number(9_007_199_254_740_991.0, 64, true),
        Some("9007199254740991".into())
    );
    assert_eq!(
        convert::int_from_number(9_007_199_254_740_992.0, 64, true),
        None
    );
    // 0.1 in binary64 is 0.10000000000000000555...
    assert_eq!(convert::dec_from_number(0.1, 10, 2, Rounding::Exact), None);
    assert_eq!(
        convert::dec_from_number(0.1, 10, 2, Rounding::HalfEven),
        Some("0.10".into())
    );
    assert_eq!(
        convert::dec_from_number(2.5, 10, 0, Rounding::HalfEven),
        Some("2".into())
    );
    assert_eq!(
        convert::dec_from_number(2.5, 10, 0, Rounding::HalfUp),
        Some("3".into())
    );
    assert_eq!(
        convert::dec_from_number(-2.5, 10, 0, Rounding::Down),
        Some("-2".into())
    );

    // Tier 2 lenient parsing, to_fixed, format_number, calendar + DST gap/overlap
    assert_eq!(
        convert::parse_int_lenient(" +0042\n", 32, true),
        Some("42".into())
    );
    assert_eq!(
        convert::parse_int_lenient("-000", 32, false),
        Some("0".into())
    );
    assert_eq!(
        convert::parse_dec_lenient(" 12.5 ", 10, 2),
        Some("12.50".into())
    );
    assert_eq!(convert::parse_dec_lenient("12.555", 10, 2), None);
    assert_eq!(
        convert::parse_dec_rounded("12.555", 10, 2, Rounding::HalfEven),
        Some("12.56".into())
    );
    assert_eq!(convert::to_fixed(-0.001, 2.0), Some("0.00".into()));
    assert_eq!(
        convert::format_number(
            1234.5,
            DecimalFormat {
                min_fraction: 2,
                max_fraction: 2,
                rounding: Rounding::HalfEven,
                grouping: Grouping::Grouped,
            }
        ),
        Ok("1,234.50".into())
    );
    assert_eq!(
        convert::try_text(&"a".repeat(4096)).map(|s| s.len()),
        Some(4096)
    );
    assert_eq!(convert::try_text(&"a".repeat(4097)), None);

    assert_eq!(convert::epoch_ms("1970-01-01T00:00:00.000Z"), Some(0.0));
    assert_eq!(convert::epoch_ms("1969-12-31T23:59:59.999Z"), Some(-1.0));
    assert_eq!(
        convert::instant_from_epoch_ms(-1),
        Some("1969-12-31T23:59:59.999Z".into())
    );
    assert_eq!(convert::date_parts("1970-01-01"), Some((1970, 1, 1, 4)));
    assert_eq!(
        convert::date_from_parts(2024.0, 2.0, 29.0),
        Some("2024-02-29".into())
    );
    assert_eq!(convert::date_from_parts(2023.0, 2.0, 29.0), None);

    // Midnight DST gap & overlap test matching WASM & JS semantics
    let tables = Tables {
        version: "test".into(),
        start: -2_208_988_800,
        end: 4_102_444_800,
        currencies: BTreeMap::new(),
        zones: BTreeMap::from([(
            "Test/MidnightDST".into(),
            ZoneTable {
                initial_offset: -10_800,
                transitions: vec![
                    Transition {
                        at: 1_740_798_000, // 2025-03-01T03:00:00Z (-03:00 -> -02:00: local midnight skipped)
                        offset: -7_200,
                    },
                    Transition {
                        at: 1_761_966_000, // 2025-11-01T03:00:00Z (-02:00 -> -03:00: local midnight repeated)
                        offset: -10_800,
                    },
                ],
            },
        )]),
    };
    assert_eq!(
        convert::instant_from_date_zone("2025-03-01", "Test/MidnightDST", &tables),
        None,
        "spring-forward midnight gap must return None"
    );
    assert_eq!(
        convert::instant_from_date_zone("2025-11-01", "Test/MidnightDST", &tables),
        Some("2025-11-01T02:00:00.000Z".into()),
        "fall-back midnight overlap must choose earlier UTC instant"
    );

    // Date::from_instant option/fixed-zone parity (P0 #1 & P2 #13):
    // fixed_zone_offset accepts only "utc" and "[+-]HH:MM", rejecting "UTC" and "Etc/UTC",
    // and returns None when shifting crosses 0001..=9999 year bounds.
    assert_eq!(
        convert::date_from_instant_zone("2024-03-10T01:00:00.000Z", "utc", &tables),
        Some("2024-03-10".into())
    );
    assert_eq!(
        convert::date_from_instant_zone("2024-03-10T01:00:00.000Z", "-02:00", &tables),
        Some("2024-03-09".into())
    );
    assert_eq!(
        convert::date_from_instant_zone("2024-03-10T23:00:00.000Z", "+02:00", &tables),
        Some("2024-03-11".into())
    );
    assert_eq!(
        convert::date_from_instant_zone("2024-03-10T01:00:00.000Z", "UTC", &tables),
        None
    );
    assert_eq!(
        convert::date_from_instant_zone("2024-03-10T01:00:00.000Z", "Etc/UTC", &tables),
        None
    );
    assert_eq!(
        convert::instant_from_date_zone("2024-03-10", "utc", &tables),
        Some("2024-03-10T00:00:00.000Z".into())
    );
    assert_eq!(
        convert::instant_from_date_zone("2024-03-10", "-02:00", &tables),
        Some("2024-03-10T02:00:00.000Z".into())
    );
    assert_eq!(
        convert::instant_from_date_zone("2024-03-10", "UTC", &tables),
        None
    );
    assert_eq!(
        convert::instant_from_date_zone("2024-03-10", "Etc/UTC", &tables),
        None
    );
    assert_eq!(
        convert::date_from_instant_zone("0001-01-01T00:00:00.000Z", "-01:00", &tables),
        None
    );
    assert_eq!(
        convert::date_from_instant_zone("9999-12-31T23:00:00.000Z", "+02:00", &tables),
        None
    );

    // Tier 3 radix, code points, and strict JSON integer token validation
    assert_eq!(
        convert::parse_radix("-8000000000000000", 16.0, 64, true),
        Some("-9223372036854775808".into())
    );
    assert_eq!(convert::format_radix_int("-255", 16.0), Some("-ff".into()));
    assert_eq!(
        convert::code_point_at("A\u{1F600}B", 1.0),
        Some(0x1F600 as f64)
    );
    assert_eq!(convert::from_code_point(0xD800 as f64), None);
    assert_eq!(
        convert::from_code_point(0x1F600 as f64),
        Some("\u{1F600}".into())
    );

    // Strict JSON integer decoding rejects quoted strings ("42") matching JS and WASM $decode_json
    let p = parser::parse(
        r#"app "JsonCheck" {
            layout workspace;
            type Int64 = integer { bits: 64; signed: true; };
            type Payload = json;
            actor main { view { <p>ok</p> } }
        }"#,
    )
    .unwrap();
    let i64_ty = Type::Record("Int64".into());
    assert!(matches!(
        convert::decode_json(&p, &i64_ty, "9223372036854775807"),
        Some(Value::Text(ref s)) if s == "9223372036854775807"
    ));
    assert!(convert::decode_json(&p, &i64_ty, "\"9223372036854775807\"").is_none());
    assert_eq!(
        convert::encode_json(
            &p,
            &i64_ty,
            &Value::Text("9223372036854775807".into()),
            &Scalar::Json
        ),
        Some("9223372036854775807".into())
    );
}

#[test]
fn wir_encodes_date_parts_canonical_field_order_and_builtin_rounding_scalar() {
    let source = r#"app "WirParityFix" {
        layout workspace;
        type Day = date;
        type Payload = json;
        actor main {
            state d: Day = "2024-02-29";
            state raw: Payload = "{}";
            derive parts: DateParts = date_parts(d);
            derive enc_parts: option<Payload> = Payload::encode(parts);
            derive dec_round: option<Rounding> = decode_json::<Rounding>(raw);
            view { <p>{text(has_value(enc_parts))} {text(has_value(dec_round))}</p> }
        }
    }"#;
    let program = parser::parse(source).unwrap();
    let policy = empty_policy(&program);
    let bundle = compile_wasm(
        source,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile_wasm with DateParts + Rounding in web-legacy");
    let (ver, _, strings) = read_wir_header(bundle.app_wir.as_deref().unwrap());
    assert_eq!(ver, WIR_CONV_VERSION);
    assert!(
        strings.iter().any(|s| s == "Rounding"),
        "WIR must retain fallback Rounding scalar when used in decode_json"
    );
    assert!(
        strings.iter().any(|s| s == "half_even"),
        "WIR must encode Rounding enum members"
    );

    // Verify DateParts field order in WIR string table reflects canonical alphabetical order
    // (day, month, weekday, year) matching Rust wire::encode and Classic JS wireEncode.
    let pos_day = strings.iter().position(|s| s == "day").expect("day");
    let pos_month = strings.iter().position(|s| s == "month").expect("month");
    let pos_weekday = strings
        .iter()
        .position(|s| s == "weekday")
        .expect("weekday");
    let pos_year = strings.iter().position(|s| s == "year").expect("year");
    assert!(
        pos_day < pos_month && pos_month < pos_weekday && pos_weekday < pos_year,
        "DateParts WIR fields must be canonical alphabetical (day < month < weekday < year), got {:?}",
        (pos_day, pos_month, pos_weekday, pos_year)
    );
}

// ============================================================================
// 5. Review Remediation Regression Tests (P0 #2, P1 #7, P2 #15)
// ============================================================================

#[test]
fn decode_json_retains_formatting_and_image_event_schemas_in_uix1() {
    // P1 #7a: web-uix-1 app using ONLY decode_json::<DecimalFormat>(raw) (no other formatting calls)
    let fmt_only_src = r#"app "DecodeDecimalFormatOnly" {
        layout workspace;
        type Payload = json;
        actor main {
            state raw: Payload = "{}";
            derive parsed: option<DecimalFormat> = decode_json::<DecimalFormat>(raw);
            view { <p>{text(has_value(parsed))}</p> }
        }
    }"#;
    let fmt_program = parser::parse(fmt_only_src).expect("parse DecimalFormat-only app");
    let fmt_policy = empty_policy(&fmt_program);
    let fmt_checked = check_profile(&fmt_program, &fmt_policy, Profile::Uix1)
        .expect("decode_json::<DecimalFormat> alone must compile cleanly in web-uix-1");
    let fmt_artifacts = web::emit(&fmt_checked);
    assert_eq!(ir_schema_version(&fmt_artifacts), CONVERSION_SCHEMA_VERSION);
    let fmt_js = fmt_artifacts.files.get("app.js").expect("app.js");
    parse_js_clean(fmt_js);
    let fmt_cfg = extract_program_config(fmt_js);
    assert!(
        fmt_cfg["records"]
            .as_object()
            .expect("records map")
            .contains_key("DecimalFormat"),
        "emitted JS program metadata must retain DecimalFormat record schema"
    );
    let fmt_scalars = fmt_cfg["scalars"].as_object().expect("scalars map");
    assert!(
        fmt_scalars.contains_key("Rounding"),
        "emitted JS program metadata must retain Rounding scalar schema"
    );
    assert!(
        fmt_scalars.contains_key("Grouping"),
        "emitted JS program metadata must retain Grouping scalar schema"
    );
    assert!(
        fmt_cfg["unions"]
            .as_object()
            .expect("unions map")
            .contains_key("FractionRule"),
        "emitted JS program metadata must retain FractionRule union schema"
    );

    // P1 #7b: web-uix-1 app using ONLY decode_json::<ImageEvent>(raw) (no asset declarations)
    let img_only_src = r#"app "DecodeImageEventOnly" {
        layout workspace;
        type Payload = json;
        actor main {
            state raw: Payload = "{}";
            derive parsed: option<ImageEvent> = decode_json::<ImageEvent>(raw);
            view { <p>{text(has_value(parsed))}</p> }
        }
    }"#;
    let img_program = parser::parse(img_only_src).expect("parse ImageEvent-only app");
    let img_policy = empty_policy(&img_program);
    let img_checked = check_profile(&img_program, &img_policy, Profile::Uix1)
        .expect("decode_json::<ImageEvent> alone must compile cleanly in web-uix-1");
    let img_artifacts = web::emit(&img_checked);
    assert_eq!(ir_schema_version(&img_artifacts), CONVERSION_SCHEMA_VERSION);
    let img_js = img_artifacts.files.get("app.js").expect("app.js");
    parse_js_clean(img_js);
    let img_cfg = extract_program_config(img_js);
    assert!(
        img_cfg["records"]
            .as_object()
            .expect("records map")
            .contains_key("ImageEvent"),
        "emitted JS program metadata must retain ImageEvent record schema"
    );
}

#[test]
fn wir_section1_retains_fallback_rounding_scalar_on_parse_call() {
    // P0 #2: App calling Rounding("bogus") (without decode_json) compiles through compile_wasm
    // with Rounding present in WIR section 1 `scalars`.
    let source = r#"app "ParseFallbackRounding" {
        layout workspace;
        actor main {
            derive r: option<Rounding> = Rounding("bogus");
            view { <p>{text(has_value(r))}</p> }
        }
    }"#;
    let program = parser::parse(source).expect("parse Rounding(\"bogus\") app");
    let policy = empty_policy(&program);
    for profile in [Profile::Legacy, Profile::Uix1] {
        let bundle = compile_wasm(
            source,
            &policy,
            profile,
            &WasmEmitOptions {
                per_actor_isolation: false,
                ..WasmEmitOptions::default()
            },
        )
        .unwrap_or_else(|e| panic!("compile_wasm Rounding(\"bogus\") in {profile:?}: {e}"));
        let (_, _, section1_scalars) =
            read_wir_section1_scalars(bundle.app_wir.as_deref().unwrap());
        assert!(
            section1_scalars.iter().any(|s| s == "Rounding"),
            "WIR section 1 scalars must include Rounding for Rounding(\"bogus\") in {profile:?}; got {section1_scalars:?}"
        );
    }
}

#[test]
fn zero_arg_scalar_associated_calls_emit_type_diagnostic() {
    // P2 #15: 0-arg Money::from_number() fails with diagnostic code "TYPE" (not "SCALAR_LITERAL"),
    // whereas 0-arg Money::literal() still reports "SCALAR_LITERAL".
    let zero_arg_from_num = r#"app "ZeroArgFromNum" {
        layout workspace;
        type Money = decimal { precision: 10; scale: 2; };
        actor main {
            derive m: option<Money> = Money::from_number();
            view { <p>{text(has_value(m))}</p> }
        }
    }"#;
    let p1 = parser::parse(zero_arg_from_num).expect("parse Money::from_number()");
    let pol1 = empty_policy(&p1);
    let err1 = check_profile(&p1, &pol1, Profile::Legacy)
        .err()
        .expect("0-arg Money::from_number() must fail");
    assert_eq!(
        err1.code, "TYPE",
        "0-arg Money::from_number() must emit TYPE, got: {err1}"
    );

    let zero_arg_lit = r#"app "ZeroArgLit" {
        layout workspace;
        type Money = decimal { precision: 10; scale: 2; };
        actor main {
            derive m: Money = Money::literal();
            view { <p>{text(m)}</p> }
        }
    }"#;
    let p2 = parser::parse(zero_arg_lit).expect("parse Money::literal()");
    let pol2 = empty_policy(&p2);
    let err2 = check_profile(&p2, &pol2, Profile::Legacy)
        .err()
        .expect("0-arg Money::literal() must fail");
    assert_eq!(
        err2.code, "SCALAR_LITERAL",
        "0-arg Money::literal() must still emit SCALAR_LITERAL, got: {err2}"
    );
}

#[test]
fn approx_number_gates_wide_decimals_at_precision_minus_scale_308() {
    for (precision, scale, label) in [
        (400, 0, "precision=400 scale=0"),
        (309, 0, "precision=309 scale=0"),
        (311, 2, "precision=311 scale=2"),
    ] {
        let src = format!(
            r#"app "WideApproxReject" {{
                layout workspace;
                type Wide = decimal {{ precision: {precision}; scale: {scale}; }};
                actor main {{
                    state x: Wide = "{init}";
                    derive n: number = approx_number(x);
                    view {{ <p>{{text(n)}}</p> }}
                }}
            }}"#,
            init = if scale == 0 { "1" } else { "1.00" }
        );
        let program = parser::parse(&src).unwrap_or_else(|e| panic!("parse {label}: {e}"));
        let policy = empty_policy(&program);
        for profile in [Profile::Legacy, Profile::Uix1] {
            let err = check_profile(&program, &policy, profile)
                .err()
                .unwrap_or_else(|| panic!("approx_number({label}) must fail in {profile:?}"));
            assert_eq!(err.code, "TYPE", "{label} in {profile:?}: {err}");
            assert!(
                err.message.contains("308"),
                "{label} diagnostic should mention precision - scale <= 308, got: {}",
                err.message
            );
        }
    }

    for (precision, scale, init, label) in [
        (308, 0, "1", "precision=308 scale=0"),
        (310, 2, "1.00", "precision=310 scale=2"),
    ] {
        let src = format!(
            r#"app "WideApproxAccept" {{
                layout workspace;
                type Wide = decimal {{ precision: {precision}; scale: {scale}; }};
                actor main {{
                    state x: Wide = "{init}";
                    derive n: number = approx_number(x);
                    view {{ <p>{{text(n)}}</p> }}
                }}
            }}"#
        );
        let program = parser::parse(&src).unwrap_or_else(|e| panic!("parse {label}: {e}"));
        let policy = empty_policy(&program);
        for profile in [Profile::Legacy, Profile::Uix1] {
            let checked = check_profile(&program, &policy, profile).unwrap_or_else(|e| {
                panic!("approx_number({label}) must succeed in {profile:?}: {e}")
            });
            let artifacts = web::emit(&checked);
            parse_js_clean(artifacts.files.get("app.js").expect("app.js"));
        }
    }
}

#[test]
fn parse_dec_rounded_handles_long_fractional_tails_in_linear_time() {
    let zeros_4000 = format!("1.{}", "0".repeat(4000));
    for rounding in [
        Rounding::HalfEven,
        Rounding::HalfUp,
        Rounding::Down,
        Rounding::Exact,
    ] {
        assert_eq!(
            convert::parse_dec_rounded(&zeros_4000, 10, 2, rounding),
            Some("1.00".into()),
            "1.000... (4000 zeros) with {rounding:?}"
        );
    }

    let tie_even = format!("1.005{}", "0".repeat(4000));
    assert_eq!(
        convert::parse_dec_rounded(&tie_even, 10, 2, Rounding::HalfEven),
        Some("1.00".into())
    );
    assert_eq!(
        convert::parse_dec_rounded(&tie_even, 10, 2, Rounding::HalfUp),
        Some("1.01".into())
    );
    assert_eq!(
        convert::parse_dec_rounded(&tie_even, 10, 2, Rounding::Down),
        Some("1.00".into())
    );
    assert_eq!(
        convert::parse_dec_rounded(&tie_even, 10, 2, Rounding::Exact),
        None
    );

    let tie_odd = format!("1.015{}", "0".repeat(4000));
    assert_eq!(
        convert::parse_dec_rounded(&tie_odd, 10, 2, Rounding::HalfEven),
        Some("1.02".into())
    );
    assert_eq!(
        convert::parse_dec_rounded(&tie_odd, 10, 2, Rounding::HalfUp),
        Some("1.02".into())
    );
    assert_eq!(
        convert::parse_dec_rounded(&tie_odd, 10, 2, Rounding::Down),
        Some("1.01".into())
    );
    assert_eq!(
        convert::parse_dec_rounded(&tie_odd, 10, 2, Rounding::Exact),
        None
    );

    let above_tie = format!("1.005{}1", "0".repeat(3999));
    assert_eq!(
        convert::parse_dec_rounded(&above_tie, 10, 2, Rounding::HalfEven),
        Some("1.01".into())
    );
    assert_eq!(
        convert::parse_dec_rounded(&above_tie, 10, 2, Rounding::HalfUp),
        Some("1.01".into())
    );
    assert_eq!(
        convert::parse_dec_rounded(&above_tie, 10, 2, Rounding::Down),
        Some("1.00".into())
    );
    assert_eq!(
        convert::parse_dec_rounded(&above_tie, 10, 2, Rounding::Exact),
        None
    );

    // > 65535 fractional digits: rejected under default 4096-byte text_bytes,
    // and succeeds in O(n) without u16 overflow when text_bytes is raised.
    let zeros_66000 = format!("1.{}", "0".repeat(66_000));
    assert_eq!(
        convert::parse_dec_rounded(&zeros_66000, 10, 2, Rounding::HalfEven),
        None
    );
    let mut raised = wodget::limits::CompilerLimits::default();
    raised
        .set("text_bytes", 70_000u64)
        .expect("raise text_bytes");
    raised.run(|| {
        assert_eq!(
            convert::parse_dec_rounded(&zeros_66000, 10, 2, Rounding::HalfEven),
            Some("1.00".into())
        );
        let tie_66000 = format!("1.005{}", "0".repeat(66_000));
        assert_eq!(
            convert::parse_dec_rounded(&tie_66000, 10, 2, Rounding::HalfEven),
            Some("1.00".into())
        );
        assert_eq!(
            convert::parse_dec_rounded(&tie_66000, 10, 2, Rounding::HalfUp),
            Some("1.01".into())
        );
        assert_eq!(
            convert::parse_dec_rounded(&tie_66000, 10, 2, Rounding::Down),
            Some("1.00".into())
        );
        assert_eq!(
            convert::parse_dec_rounded(&tie_66000, 10, 2, Rounding::Exact),
            None
        );
    });
}

#[test]
fn emitted_js_json_codecs_enforce_bounded_mode_independent_of_complete_values() {
    let source = r#"app "BoundedJsonCodecs" {
        layout workspace;
        type Payload = json;
        record Item { label: text; }
        actor main {
            state raw: Payload = "{}";
            derive dec: option<Item> = decode_json::<Item>(raw);
            derive enc: option<Payload> = Payload::encode(Item { label: "ok" });
            view { <p>{text(has_value(dec))} {text(has_value(enc))}</p> }
        }
    }"#;
    let program = parser::parse(source).expect("parse BoundedJsonCodecs");
    let policy = empty_policy(&program);
    let checked = check_profile(&program, &policy, Profile::Legacy).expect("check");
    let artifacts = web::emit(&checked);
    let app_js = artifacts.files.get("app.js").expect("app.js");
    parse_js_clean(app_js);
    assert!(
        app_js.contains("function convTyped(v,t,depth=0,budget={n:0}){"),
        "conversion runtime must emit bounded convTyped helper"
    );
    assert!(
        app_js.contains("function convWireDecode(v,t,depth=0,budget={n:0}){"),
        "conversion runtime must emit bounded convWireDecode helper"
    );
    assert!(
        app_js.contains("function convWireEncode(v,t){\n v=convTyped(v,t);"),
        "conversion runtime must emit bounded convWireEncode helper"
    );
    assert!(
        app_js.contains("if(t.record&&program.unions[t.record]){if(depth+1>"),
        "convWireEncode must charge serialized union tag string node and depth"
    );
    assert!(
        app_js.contains("if(t.patch)return '{'+Object.keys(v).sort()"),
        "convWireEncode must emit patch keys in sorted order"
    );
    assert!(
        app_js.contains("function decodeJson(raw,t){try{return convTyped(convWireDecode(wireParse(raw),t),t);}catch{return null;}}"),
        "decodeJson() must enforce bounded wire budgets regardless of completeValues"
    );
    assert!(
        app_js.contains("function encodeJson(v,t,alias){try{const raw=convWireEncode(v,t);return scalarParse(alias,raw);}catch{return null;}}"),
        "encodeJson() must enforce bounded wire budgets regardless of completeValues"
    );

    // An app that does NOT use conversions must omit all conversion runtime helpers.
    let plain_src = r#"app "NoConversions" {
        layout workspace;
        actor main {
            state label: text = "hello";
            view { <p>{label}</p> }
        }
    }"#;
    let plain_prog = parser::parse(plain_src).expect("parse NoConversions");
    let plain_policy = empty_policy(&plain_prog);
    let plain_checked = check_profile(&plain_prog, &plain_policy, Profile::Legacy).expect("check");
    let plain_js = web::emit(&plain_checked).files.remove("app.js").unwrap();
    assert!(!plain_js.contains("function convertValue("));
    assert!(!plain_js.contains("function convTyped("));
    assert!(!plain_js.contains("decodeJson:(raw,type)=>"));
}

#[test]
fn named_scalar_constructors_keep_precedence_over_fallback_builtins() {
    let legacy_src = r#"app "ScalarPrecedence" {
        layout workspace;
        type try_text = integer { bits: 32; signed: true; };
        type format_number = integer { bits: 32; signed: true; };
        type to_fixed = integer { bits: 32; signed: true; };
        actor main {
            derive a: option<try_text> = try_text("7");
            derive b: option<format_number> = format_number("42");
            derive c: option<to_fixed> = to_fixed("9");
            view { <p>{text(has_value(a))} {text(has_value(b))} {text(has_value(c))}</p> }
        }
    }"#;
    let program = parser::parse(legacy_src).expect("parse ScalarPrecedence");
    let policy = empty_policy(&program);
    for profile in [Profile::Legacy, Profile::Uix1] {
        let checked = check_profile(&program, &policy, profile)
            .unwrap_or_else(|e| panic!("ScalarPrecedence must compile in {profile:?}: {e}"));
        let artifacts = web::emit(&checked);
        let ir: Json = serde_json::from_str(&artifacts.files["ir.json"]).expect("ir.json");
        let derived = ir["actors"][0]["derived"].as_array().expect("derived");
        assert_eq!(
            derived[0]["value"]["ty"],
            serde_json::json!({"option": {"record": "try_text"}})
        );
        assert_eq!(derived[0]["value"]["kind"]["Call"][0], "$parse:try_text");
        assert_eq!(
            derived[1]["value"]["ty"],
            serde_json::json!({"option": {"record": "format_number"}})
        );
        assert_eq!(
            derived[1]["value"]["kind"]["Call"][0],
            "$parse:format_number"
        );
        assert_eq!(
            derived[2]["value"]["ty"],
            serde_json::json!({"option": {"record": "to_fixed"}})
        );
        assert_eq!(derived[2]["value"]["kind"]["Call"][0], "$parse:to_fixed");
    }
}

#[test]
fn wasm_schema_traversal_is_linear_and_shared_dags_encode_by_reference() {
    // 15-level x 5-ref shared DAG record hierarchy (would expand 5^15 = 30.5B times without memoization/refs)
    let mut records = String::from("record L0 { leaf: text; }\n");
    for level in 1..=15 {
        let prev = level - 1;
        records.push_str(&format!(
            "record L{level} {{ a: L{prev}; b: L{prev}; c: L{prev}; d: L{prev}; e: L{prev}; }}\n"
        ));
    }

    // 1) 6-level x 5-ref shared-DAG query (no conversions) must compile cleanly in compact WIR.
    let mut records6 = String::from("record L0 { leaf: text; }\n");
    for level in 1..=6 {
        let prev = level - 1;
        records6.push_str(&format!(
            "record L{level} {{ a: L{prev}; b: L{prev}; c: L{prev}; d: L{prev}; e: L{prev}; }}\n"
        ));
    }
    let dag_query = format!(
        r#"app "SharedDagQuery6" {{
            layout workspace;
            {records6}
            capability fetch_dag query(text) -> L6;
            actor main {{
                uses fetch_dag;
                resource dag: L6 = fetch_dag("1");
                view {{ <p>{{text(has_value(dag.data))}}</p> }}
            }}
        }}"#
    );
    let prog_q6 = parser::parse(&dag_query).expect("parse SharedDagQuery6");
    let dag_query_pol = empty_policy(&prog_q6);
    let bundle_q6 = compile_wasm(
        &dag_query,
        &dag_query_pol,
        Profile::Legacy,
        &WasmEmitOptions::default(),
    )
    .expect("6-level shared-DAG query must compile cleanly via TypeSpec::Ref");
    assert!(
        bundle_q6.total_wir_bytes() < 4096,
        "shared-DAG query should encode compactly via TypeSpec::Ref, got {} bytes",
        bundle_q6.total_wir_bytes()
    );

    // 2) 15-level x 5-ref app with no conversions referencing L15 must encode WIR swiftly.
    let no_conv = format!(
        r#"app "SharedDagNoConv" {{
            layout workspace;
            {records}
            actor main {{
                state item: option<L15> = null;
                derive ok: bool = has_value(item);
                view {{ <p>{{text(ok)}}</p> }}
            }}
        }}"#
    );
    let prog1 = parser::parse(&no_conv).expect("parse SharedDagNoConv");
    let pol1 = empty_policy(&prog1);
    let bundle1 = compile_wasm(
        &no_conv,
        &pol1,
        Profile::Legacy,
        &WasmEmitOptions::default(),
    )
    .expect("SharedDagNoConv WIR encode must succeed linearly");
    assert!(bundle1.total_wir_bytes() > 0);

    // 3) 15-level x 5-ref app calling decode_json::<L15> must also compile compactly via
    //    WIR v9 TypeSpec::Ref rather than expanding 5^15 nodes or hitting an arbitrary cap.
    let with_conv = format!(
        r#"app "SharedDagDecode" {{
            layout workspace;
            type Payload = json;
            {records}
            actor main {{
                state raw: Payload = "{{}}";
                derive parsed: option<L15> = decode_json::<L15>(raw);
                view {{ <p>{{text(has_value(parsed))}}</p> }}
            }}
        }}"#
    );
    let prog2 = parser::parse(&with_conv).expect("parse SharedDagDecode");
    let pol2 = empty_policy(&prog2);
    let bundle2 = compile_wasm(
        &with_conv,
        &pol2,
        Profile::Legacy,
        &WasmEmitOptions::default(),
    )
    .expect("15-level shared-DAG decode_json must compile compactly via TypeSpec::Ref");
    assert!(
        bundle2.total_wir_bytes() < 4096,
        "15-level shared-DAG decode_json should encode compactly via TypeSpec::Ref, got {} bytes",
        bundle2.total_wir_bytes()
    );
}

#[test]
fn legacy_query_unsorted_record_preserves_wir_v7_declaration_field_order() {
    let source = r#"app "LegacyQueryFieldOrder" {
        layout workspace;
        record ZFirst { z: text; a: text; }
        capability get_z query(text) -> ZFirst;
        actor main {
            uses get_z;
            resource item: ZFirst = get_z("1");
            view { <p>{text(has_value(item.data))}</p> }
        }
    }"#;
    let prog = parser::parse(source).expect("parse LegacyQueryFieldOrder");
    let policy = empty_policy(&prog);
    let bundle = compile_wasm(
        source,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile_wasm LegacyQueryFieldOrder");
    let wir = bundle.app_wir.as_deref().unwrap();
    let (ver, _, strings) = read_wir_header(wir);
    assert_eq!(ver, 7, "legacy query without conversions must stay WIR v7");
    let idx_z = strings.iter().position(|s| s == "z").expect("z in WIR") as u32;
    let idx_a = strings.iter().position(|s| s == "a").expect("a in WIR") as u32;
    // Legacy inline Record(9), len(2), str_idx("z"), Text(5), str_idx("a"), Text(5).
    let mut legacy_rec_bytes = Vec::new();
    legacy_rec_bytes.push(9u8);
    legacy_rec_bytes.extend_from_slice(&2u32.to_le_bytes());
    legacy_rec_bytes.extend_from_slice(&idx_z.to_le_bytes());
    legacy_rec_bytes.push(5u8);
    legacy_rec_bytes.extend_from_slice(&idx_a.to_le_bytes());
    legacy_rec_bytes.push(5u8);
    assert!(
        wir.windows(legacy_rec_bytes.len())
            .any(|w| w == legacy_rec_bytes.as_slice()),
        "legacy WIR v7 query output_type must preserve declaration field order (z before a)"
    );
}

#[test]
fn shared_unit_variant_unions_switch_to_type_refs_and_stay_compact() {
    // Reproduce 1,100 unit-variant union referenced across a shared record hierarchy:
    // unit variants MUST count toward the inline node budget so WIR switches to TypeSpec::Ref
    // and stays tiny (well under the 16 MiB runtime input limit).
    let variants_1100: String = (0..1100).map(|i| format!("V{i}; ")).collect();
    let src_1100 = format!(
        r#"app "SharedUnitUnion1100" {{
            layout workspace;
            union BigEnum {{ {variants_1100} }}
            record R1 {{ a: BigEnum; b: BigEnum; c: BigEnum; d: BigEnum; e: BigEnum; }}
            record R2 {{ a: R1; b: R1; c: R1; d: R1; e: R1; }}
            record R3 {{ a: R2; b: R2; c: R2; d: R2; e: R2; }}
            capability fetch_big query(text) -> R3;
            actor main {{
                uses fetch_big;
                resource r: R3 = fetch_big("1");
                view {{ <p>{{text(has_value(r.data))}}</p> }}
            }}
        }}"#
    );
    let prog_1100 = parser::parse(&src_1100).expect("parse SharedUnitUnion1100");
    let pol_1100 = empty_policy(&prog_1100);
    let bundle_1100 = compile_wasm(
        &src_1100,
        &pol_1100,
        Profile::Legacy,
        &WasmEmitOptions::default(),
    )
    .expect("compile_wasm SharedUnitUnion1100");
    assert!(
        bundle_1100.total_wir_bytes() < 65_536,
        "shared 1100-variant union must encode via TypeSpec::Ref (< 64 KiB), got {} bytes",
        bundle_1100.total_wir_bytes()
    );

    // Also verify smaller 8-variant union across a deeper shared DAG encodes compactly (< 4 KiB).
    let src_8 = r#"app "SharedUnitUnion8" {
        layout workspace;
        union SmallEnum { A; B; C; D; E; F; G; H; }
        record R1 { a: SmallEnum; b: SmallEnum; c: SmallEnum; d: SmallEnum; e: SmallEnum; }
        record R2 { a: R1; b: R1; c: R1; d: R1; e: R1; }
        record R3 { a: R2; b: R2; c: R2; d: R2; e: R2; }
        record R4 { a: R3; b: R3; c: R3; d: R3; e: R3; }
        record R5 { a: R4; b: R4; c: R4; d: R4; e: R4; }
        capability fetch_small query(text) -> R5;
        actor main {
            uses fetch_small;
            resource r: R5 = fetch_small("1");
            view { <p>{text(has_value(r.data))}</p> }
        }
    }"#;
    let prog_8 = parser::parse(src_8).expect("parse SharedUnitUnion8");
    let pol_8 = empty_policy(&prog_8);
    let bundle_8 = compile_wasm(src_8, &pol_8, Profile::Legacy, &WasmEmitOptions::default())
        .expect("compile_wasm SharedUnitUnion8");
    assert!(
        bundle_8.total_wir_bytes() < 4096,
        "shared 8-variant union must encode via TypeSpec::Ref (< 4 KiB), got {} bytes",
        bundle_8.total_wir_bytes()
    );
}

#[test]
fn wir_record_fields_are_sorted_to_match_classic_js_json_order() {
    let source = r#"app "RecordFieldOrder" {
        layout workspace;
        type Payload = json;
        record ZFirst { z: text; a: text; }
        actor main {
            derive enc: option<Payload> = Payload::encode(ZFirst { z: "x", a: "y" });
            view { <p>{text(has_value(enc))}</p> }
        }
    }"#;
    let program = parser::parse(source).expect("parse RecordFieldOrder");
    let policy = empty_policy(&program);
    let checked = check_profile(&program, &policy, Profile::Legacy).expect("check");
    let bundle = compile_wasm(
        source,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile_wasm RecordFieldOrder");
    let app_js = web::emit(&checked).files.remove("app.js").unwrap();
    parse_js_clean(&app_js);
    assert!(
        app_js.contains(r#""ZFirst":{"a":"text","z":"text"}"#),
        "Classic JS runtime schema emits sorted ZFirst fields"
    );
    let wir = bundle.app_wir.as_deref().unwrap();
    let (ver, _, strings) = read_wir_header(wir);
    assert_eq!(ver, WIR_CONV_VERSION);
    let idx_a = strings.iter().position(|s| s == "a").expect("a in WIR") as u32;
    let idx_z = strings.iter().position(|s| s == "z").expect("z in WIR") as u32;
    // The type_table encodes Record(9), len(2u32), str_idx("a"), Text(5), str_idx("z"), Text(5).
    let mut expected_rec_bytes = Vec::new();
    expected_rec_bytes.push(9u8);
    expected_rec_bytes.extend_from_slice(&2u32.to_le_bytes());
    expected_rec_bytes.extend_from_slice(&idx_a.to_le_bytes());
    expected_rec_bytes.push(5u8);
    expected_rec_bytes.extend_from_slice(&idx_z.to_le_bytes());
    expected_rec_bytes.push(5u8);
    assert!(
        wir.windows(expected_rec_bytes.len())
            .any(|w| w == expected_rec_bytes.as_slice()),
        "WIR TypeSpec for ZFirst must emit fields in sorted order (a before z)"
    );
}

#[test]
fn repeated_operation_schemas_deduplicate_across_program() {
    // Reproduce 600 queries across 10 actors sharing an 11-level binary record DAG:
    // each single operation is ~2,047 inline nodes (< 4,096), so a per-operation counter
    // alone would emit > 16 MiB and fail to load in the WASM runtime. With aggregate
    // operation schema budgeting, all 600 queries share TypeSpec::Ref entries and stay tiny.
    let build_source = |levels: usize, actors: usize, queries_per_actor: usize| -> String {
        let mut src = String::from("app \"ManyOpsSharedSchema\" {\n  layout workspace;\n");
        src.push_str("  record L0 { leaf: text; }\n");
        for lvl in 1..levels {
            let prev = lvl - 1;
            src.push_str(&format!("  record L{lvl} {{ a: L{prev}; b: L{prev}; }}\n"));
        }
        let top = format!("L{}", levels - 1);
        let total = actors * queries_per_actor;
        for q in 0..total {
            src.push_str(&format!("  capability q{q} query(text) -> {top};\n"));
        }
        for a in 0..actors {
            let actor_name = if a == 0 {
                "main".to_owned()
            } else {
                format!("worker{a}")
            };
            src.push_str(&format!("  actor {actor_name} {{\n"));
            let start = a * queries_per_actor;
            let end = start + queries_per_actor;
            for q in start..end {
                src.push_str(&format!("    uses q{q};\n"));
            }
            for q in start..end {
                src.push_str(&format!("    resource r{q}: {top} = q{q}(\"1\");\n"));
            }
            src.push_str("    view { <p>");
            for q in start..end {
                src.push_str(&format!("{{text(has_value(r{q}.data))}}"));
            }
            src.push_str("</p> }\n  }\n");
        }
        src.push_str("}\n");
        src
    };

    let shared_opts = WasmEmitOptions {
        per_actor_isolation: false,
        ..WasmEmitOptions::default()
    };
    // 11 levels × 600 queries (10 actors × 60 queries): triggers aggregate deduplication.
    let src_11 = build_source(11, 10, 60);
    let prog_11 = parser::parse(&src_11).expect("parse 11-level 600-query app");
    let pol_11 = empty_policy(&prog_11);
    let bundle_11 = compile_wasm(&src_11, &pol_11, Profile::Legacy, &shared_opts)
        .expect("compile_wasm 11-level 600-query app");
    let wir_11 = bundle_11.app_wir.as_deref().unwrap();
    let (ver_11, _, _) = read_wir_header(wir_11);
    assert_eq!(
        ver_11, WIR_CONV_VERSION,
        "aggregate-deduplicated operations must emit WIR v9"
    );
    assert!(
        wir_11.len() < 262_144,
        "600 queries sharing 11-level schema must stay compact (< 256 KiB), got {} bytes",
        wir_11.len()
    );

    // 12 levels × 600 queries: comparable compact size (no size cliff between 11 and 12).
    let src_12 = build_source(12, 10, 60);
    let prog_12 = parser::parse(&src_12).expect("parse 12-level 600-query app");
    let pol_12 = empty_policy(&prog_12);
    let bundle_12 = compile_wasm(&src_12, &pol_12, Profile::Legacy, &shared_opts)
        .expect("compile_wasm 12-level 600-query app");
    let wir_12 = bundle_12.app_wir.as_deref().unwrap();
    assert!(
        wir_12.len() < 262_144,
        "600 queries sharing 12-level schema must stay compact (< 256 KiB), got {} bytes",
        wir_12.len()
    );

    // Small app with 4 queries sharing a 3-level schema fits inline -> stays legacy WIR v7.
    let src_small = build_source(3, 1, 4);
    let prog_small = parser::parse(&src_small).expect("parse small shared-schema app");
    let pol_small = empty_policy(&prog_small);
    let bundle_small = compile_wasm(&src_small, &pol_small, Profile::Legacy, &shared_opts)
        .expect("compile_wasm small shared-schema app");
    let (ver_small, _, _) = read_wir_header(bundle_small.app_wir.as_deref().unwrap());
    assert_eq!(
        ver_small, WIR_VERSION,
        "small app fitting within aggregate inline budget must preserve legacy WIR v7"
    );
}
