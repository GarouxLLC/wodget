use actor_wasm_runtime::{
    ir_bin::{
        Actor, ERR_INVALID_TAG, ERR_LIMIT_EXCEEDED, Expr, MAX_TOTAL_ZONE_TRANSITIONS, Program,
        TypeSpec, WIR_CONV_VERSION, WIR_MAGIC, WIR_PROFILE_VERSION, WIR_VERSION, ZoneTable,
        ZoneTransition, decode_program,
        encode::{encode_program, encode_program_v3, encode_program_v4, encode_program_v5},
    },
    value::{
        MAX_SCALAR_JSON_DEPTH, MAX_TEXT_BYTES, MAX_WIRE_JSON_BYTES, MAX_WIRE_JSON_DEPTH,
        MAX_WIRE_LIST_ITEMS, ScalarSpec, Value, ValueProfile,
    },
    vm::Vm,
};

const TEST_ZONE_START_UTC: i64 = -2_208_988_800; // 1900-01-01T00:00:00Z
const TEST_ZONE_END_UTC: i64 = 4_133_980_800; // 2101-01-01T00:00:00Z

fn base_actor() -> Actor {
    Actor {
        name: "ConvActor".to_owned(),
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

fn default_scalars() -> Vec<(String, ScalarSpec)> {
    vec![
        (
            "Int8".to_owned(),
            ScalarSpec::Integer {
                bits: 8,
                signed: true,
            },
        ),
        (
            "UInt8".to_owned(),
            ScalarSpec::Integer {
                bits: 8,
                signed: false,
            },
        ),
        (
            "Int32".to_owned(),
            ScalarSpec::Integer {
                bits: 32,
                signed: true,
            },
        ),
        (
            "Int64".to_owned(),
            ScalarSpec::Integer {
                bits: 64,
                signed: true,
            },
        ),
        (
            "UInt64".to_owned(),
            ScalarSpec::Integer {
                bits: 64,
                signed: false,
            },
        ),
        (
            "Money".to_owned(),
            ScalarSpec::Decimal {
                precision: 10,
                scale: 2,
            },
        ),
        (
            "SmallDec".to_owned(),
            ScalarSpec::Decimal {
                precision: 5,
                scale: 2,
            },
        ),
        (
            "Tenth".to_owned(),
            ScalarSpec::Decimal {
                precision: 6,
                scale: 1,
            },
        ),
        (
            "WideDec".to_owned(),
            ScalarSpec::Decimal {
                precision: 12,
                scale: 4,
            },
        ),
        (
            "ZeroDec".to_owned(),
            ScalarSpec::Decimal {
                precision: 6,
                scale: 0,
            },
        ),
        ("Date".to_owned(), ScalarSpec::Date),
        ("Instant".to_owned(), ScalarSpec::Instant),
        ("Json".to_owned(), ScalarSpec::Json),
        (
            "Rounding".to_owned(),
            ScalarSpec::Enum {
                values: vec![
                    "half_even".to_owned(),
                    "half_up".to_owned(),
                    "down".to_owned(),
                    "exact".to_owned(),
                ],
            },
        ),
    ]
}

fn make_vm(profile: ValueProfile, type_table: Vec<TypeSpec>, zone_tables: Vec<ZoneTable>) -> Vm {
    Vm::new(Program {
        value_profile: profile,
        scalars: default_scalars(),
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![base_actor()],
        style_params: vec![],
        type_table,
        zone_tables,
        capabilities: vec![],
        store_field_types: vec![],
    })
}

fn eval_call(vm: &mut Vm, name: &str, args: Vec<Value>) -> Result<Value, String> {
    let expr = Expr::Call {
        name: name.to_owned(),
        args: args.into_iter().map(Expr::Literal).collect(),
    };
    vm.eval_expr_fresh(0, &expr, &[], None, "")
}

#[test]
fn result_budgets_count_options_record_values_and_utf8_bytes() {
    let types = vec![
        TypeSpec::Option(Box::new(TypeSpec::Record(vec![(
            "name".into(),
            TypeSpec::Text,
        )]))),
        TypeSpec::List(Box::new(TypeSpec::Text)),
    ];
    let rows = Value::list(vec![Value::record(vec![(
        "name".into(),
        Value::Text("é".into()),
    )])]);
    let mut vm = make_vm(ValueProfile::Bounded, types.clone(), vec![]);
    let args = vec![rows.clone(), Value::Num(0.0)];
    assert!(eval_call(&mut vm, "$result:3:2:2:2:0:item_at", args.clone()).is_ok());
    for name in [
        "$result:2:2:2:2:0:item_at",
        "$result:3:1:2:2:0:item_at",
        "$result:3:2:1:2:0:item_at",
        "$result:3:2:2:2:9:item_at",
        "$result:3:2:2",
    ] {
        assert_eq!(
            eval_call(&mut vm, name, args.clone()).unwrap_err(),
            "VALUE_REJECTED",
            "{name}"
        );
    }
    assert_eq!(
        eval_call(
            &mut vm,
            "$result:1:1:1:1:0:item_at",
            vec![rows, Value::Num(1.0)]
        )
        .unwrap(),
        Value::Null
    );
    let text = vec![Value::Text("éé".into()), Value::Text(String::new())];
    assert_eq!(
        eval_call(&mut vm, "$result:3:3:1:1:1:split", text).unwrap_err(),
        "VALUE_REJECTED"
    );
    let mut complete = make_vm(ValueProfile::Complete, types, vec![]);
    assert!(eval_call(&mut complete, "$result:1:1:1:2:0:item_at", args.clone()).is_ok());
    assert_eq!(
        eval_call(&mut complete, "$result:1:1:1:1:0:item_at", args).unwrap_err(),
        "VALUE_REJECTED"
    );
}

#[test]
fn collection_overrides_reject_malformed_bounds_and_arguments() {
    let mut vm = make_vm(ValueProfile::Complete, vec![], vec![]);
    let xs = Value::list(vec![Value::Num(1.0)]);
    for name in [
        "$bounds:take",
        "$bounds:take:0",
        "$bounds:take:1:2",
        "$bounds:take:4294967296",
        "$bounds:item_at:2000",
    ] {
        assert_eq!(
            eval_call(&mut vm, name, vec![xs.clone(), Value::Num(1.0)]).unwrap_err(),
            "VALUE_REJECTED",
            "{name}"
        );
    }
    for n in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, 0.5, 3.0] {
        assert_eq!(
            eval_call(&mut vm, "$bounds:drop:2", vec![xs.clone(), Value::Num(n)]).unwrap_err(),
            "VALUE_REJECTED"
        );
    }
    assert_eq!(
        eval_call(
            &mut vm,
            "$bounds:substring:10",
            vec![Value::Text("abc".into()), Value::Num(1.0), Value::Num(1.0)]
        )
        .unwrap_err(),
        "VALUE_REJECTED"
    );
}

#[test]
fn wir_backwards_compatibility_and_v9_roundtrip() {
    // 1. Bounded program without type_table/zone_tables emits exact WIR v7.
    let prog_v7 = Program {
        value_profile: ValueProfile::Bounded,
        scalars: default_scalars(),
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![base_actor()],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };
    let bytes_v7 = encode_program(&prog_v7);
    assert_eq!(&bytes_v7[..4], &WIR_MAGIC);
    assert_eq!(
        u32::from_le_bytes(bytes_v7[4..8].try_into().unwrap()),
        WIR_VERSION
    );
    let dec_v7 = decode_program(&bytes_v7).expect("decode v7");
    assert_eq!(dec_v7, prog_v7);

    // 2. Complete program without type_table/zone_tables emits exact WIR v8.
    let mut prog_v8 = prog_v7.clone();
    prog_v8.value_profile = ValueProfile::Complete;
    let bytes_v8 = encode_program(&prog_v8);
    assert_eq!(
        u32::from_le_bytes(bytes_v8[4..8].try_into().unwrap()),
        WIR_PROFILE_VERSION
    );
    assert_eq!(bytes_v8[8], 1);
    let dec_v8 = decode_program(&bytes_v8).expect("decode v8");
    assert_eq!(dec_v8, prog_v8);

    // 3. Legacy v3 / v4 / v5 decoding remains intact.
    for legacy_bytes in [
        encode_program_v3(&prog_v7),
        encode_program_v4(&prog_v7),
        encode_program_v5(&prog_v7),
    ] {
        let dec = decode_program(&legacy_bytes).expect("decode legacy WIR");
        assert!(dec.type_table.is_empty());
        assert!(dec.zone_tables.is_empty());
        assert_eq!(dec.value_profile, ValueProfile::Bounded);
    }

    // 4. Program with type_table + zone_tables emits WIR v9 and round-trips (Bounded & Complete).
    let type_table = vec![
        TypeSpec::Record(vec![
            ("id".to_owned(), TypeSpec::Scalar("Int64".to_owned())),
            ("tags".to_owned(), TypeSpec::List(Box::new(TypeSpec::Text))),
        ]),
        TypeSpec::Union(vec![
            ("Ok".to_owned(), TypeSpec::Number),
            ("Err".to_owned(), TypeSpec::Null),
        ]),
    ];
    let zone_tables = vec![ZoneTable {
        name: "America/New_York".to_owned(),
        start_utc: TEST_ZONE_START_UTC,
        end_utc: TEST_ZONE_END_UTC,
        initial_offset: -18_000,
        transitions: vec![
            ZoneTransition {
                at: 1_710_054_000,
                offset: -14_400,
            },
            ZoneTransition {
                at: 1_730_613_600,
                offset: -18_000,
            },
        ],
    }];

    for profile in [ValueProfile::Bounded, ValueProfile::Complete] {
        let prog_v9 = Program {
            value_profile: profile,
            scalars: default_scalars(),
            operations: vec![],
            data_stores: vec![],
            functions: vec![],
            actors: vec![base_actor()],
            style_params: vec![],
            type_table: type_table.clone(),
            zone_tables: zone_tables.clone(),
            capabilities: vec![],
            store_field_types: vec![],
        };
        let bytes_v9 = encode_program(&prog_v9);
        assert_eq!(
            u32::from_le_bytes(bytes_v9[4..8].try_into().unwrap()),
            WIR_CONV_VERSION
        );
        assert_eq!(bytes_v9[8], u8::from(profile == ValueProfile::Complete));
        let dec_v9 = decode_program(&bytes_v9).expect("decode v9");
        assert_eq!(dec_v9, prog_v9);
    }

    // 5. Invalid v9 zone tables (bad offset, bad range, or non-monotonic timestamps) are rejected cleanly.
    let bad_offset = Program {
        zone_tables: vec![ZoneTable {
            name: "Bad/Offset".to_owned(),
            start_utc: TEST_ZONE_START_UTC,
            end_utc: TEST_ZONE_END_UTC,
            initial_offset: 90_000,
            transitions: vec![],
        }],
        ..prog_v7.clone()
    };
    assert_eq!(
        decode_program(&encode_program(&bad_offset)),
        Err(ERR_INVALID_TAG)
    );

    let bad_range = Program {
        zone_tables: vec![ZoneTable {
            name: "Bad/Range".to_owned(),
            start_utc: 100,
            end_utc: 100,
            initial_offset: 0,
            transitions: vec![],
        }],
        ..prog_v7.clone()
    };
    assert_eq!(
        decode_program(&encode_program(&bad_range)),
        Err(ERR_INVALID_TAG)
    );

    let bad_order = Program {
        zone_tables: vec![ZoneTable {
            name: "Bad/Order".to_owned(),
            start_utc: TEST_ZONE_START_UTC,
            end_utc: TEST_ZONE_END_UTC,
            initial_offset: 0,
            transitions: vec![
                ZoneTransition {
                    at: 100,
                    offset: 3600,
                },
                ZoneTransition { at: 100, offset: 0 },
            ],
        }],
        ..prog_v7
    };
    assert_eq!(
        decode_program(&encode_program(&bad_order)),
        Err(ERR_INVALID_TAG)
    );
}

#[test]
fn tier1_number_bool_and_trunc_conversions() {
    let mut vm = make_vm(ValueProfile::Bounded, vec![], vec![]);

    // $parse_number
    assert_eq!(
        eval_call(&mut vm, "$parse_number", vec![Value::Text("0".into())]),
        Ok(Value::Num(0.0))
    );
    let neg_zero = eval_call(&mut vm, "$parse_number", vec![Value::Text("-0".into())]).unwrap();
    assert_eq!(neg_zero, Value::Num(0.0));
    assert!(neg_zero.as_num().unwrap().is_sign_positive());
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_number",
            vec![Value::Text("-123.45e-2".into())]
        ),
        Ok(Value::Num(-1.2345))
    );
    assert_eq!(
        eval_call(&mut vm, "$parse_number", vec![Value::Text("1E+3".into())]),
        Ok(Value::Num(1000.0))
    );
    for bad in [
        "",
        " 1",
        "1 ",
        "+1",
        "01",
        "-01",
        ".5",
        "1.",
        "1e",
        "1e+",
        "NaN",
        "Infinity",
        "-Infinity",
        "1e400",
        "12abc",
    ] {
        assert_eq!(
            eval_call(&mut vm, "$parse_number", vec![Value::Text(bad.into())]),
            Ok(Value::Null),
            "$parse_number should reject {bad:?}"
        );
    }

    // $parse_bool
    assert_eq!(
        eval_call(&mut vm, "$parse_bool", vec![Value::Text("true".into())]),
        Ok(Value::Bool(true))
    );
    assert_eq!(
        eval_call(&mut vm, "$parse_bool", vec![Value::Text("false".into())]),
        Ok(Value::Bool(false))
    );
    for bad in ["TRUE", "False", "1", "0", " true", ""] {
        assert_eq!(
            eval_call(&mut vm, "$parse_bool", vec![Value::Text(bad.into())]),
            Ok(Value::Null)
        );
    }

    // $to_number & $approx_number
    let n0 = eval_call(&mut vm, "$to_number", vec![Value::Num(-0.0)]).unwrap();
    assert!(n0.as_num().unwrap().is_sign_positive());
    assert_eq!(
        eval_call(&mut vm, "$to_number", vec![Value::Text("-42".into())]),
        Ok(Value::Num(-42.0))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$approx_number",
            vec![Value::Text("9223372036854775807".into())]
        ),
        Ok(Value::Num(9_223_372_036_854_775_808.0))
    );
    let approx_z = eval_call(&mut vm, "$approx_number", vec![Value::Text("-0.00".into())]).unwrap();
    assert_eq!(approx_z, Value::Num(0.0));
    assert!(approx_z.as_num().unwrap().is_sign_positive());

    // $exact_number
    assert_eq!(
        eval_call(
            &mut vm,
            "$exact_number",
            vec![Value::Text("9007199254740991".into())]
        ),
        Ok(Value::Num(9_007_199_254_740_991.0))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$exact_number",
            vec![Value::Text("-9007199254740991".into())]
        ),
        Ok(Value::Num(-9_007_199_254_740_991.0))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$exact_number",
            vec![Value::Text("9007199254740992".into())]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$exact_number",
            vec![Value::Text("-9007199254740992".into())]
        ),
        Ok(Value::Null)
    );
    // Exact dyadic rationals vs non-dyadic decimals
    assert_eq!(
        eval_call(&mut vm, "$exact_number", vec![Value::Text("0.5".into())]),
        Ok(Value::Num(0.5))
    );
    assert_eq!(
        eval_call(&mut vm, "$exact_number", vec![Value::Text("0.25".into())]),
        Ok(Value::Num(0.25))
    );
    assert_eq!(
        eval_call(&mut vm, "$exact_number", vec![Value::Text("-0.125".into())]),
        Ok(Value::Num(-0.125))
    );
    let exact_neg_zero =
        eval_call(&mut vm, "$exact_number", vec![Value::Text("-0.00".into())]).unwrap();
    assert_eq!(exact_neg_zero, Value::Num(0.0));
    assert!(exact_neg_zero.as_num().unwrap().is_sign_positive());
    assert_eq!(
        eval_call(&mut vm, "$exact_number", vec![Value::Text("0.1".into())]),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(&mut vm, "$exact_number", vec![Value::Text("0.30".into())]),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$exact_number",
            vec![Value::Text("9007199254740993.0".into())]
        ),
        Ok(Value::Null)
    );

    // trunc
    assert_eq!(
        eval_call(&mut vm, "trunc", vec![Value::Num(3.9)]),
        Ok(Value::Num(3.0))
    );
    assert_eq!(
        eval_call(&mut vm, "trunc", vec![Value::Num(-3.9)]),
        Ok(Value::Num(-3.0))
    );
    let tz = eval_call(&mut vm, "trunc", vec![Value::Num(-0.5)]).unwrap();
    assert_eq!(tz, Value::Num(0.0));
    assert!(tz.as_num().unwrap().is_sign_positive());
}

#[test]
fn tier1_integer_and_decimal_scalar_conversions() {
    let mut vm = make_vm(ValueProfile::Bounded, vec![], vec![]);

    // $from_number:<Scalar>
    assert_eq!(
        eval_call(&mut vm, "$from_number:Int8", vec![Value::Num(-128.0)]),
        Ok(Value::Text("-128".into()))
    );
    assert_eq!(
        eval_call(&mut vm, "$from_number:Int8", vec![Value::Num(128.0)]),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(&mut vm, "$from_number:Int8", vec![Value::Num(1.5)]),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(&mut vm, "$from_number:UInt8", vec![Value::Num(-0.0)]),
        Ok(Value::Text("0".into()))
    );
    assert_eq!(
        eval_call(&mut vm, "$from_number:UInt8", vec![Value::Num(-1.0)]),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$from_number:Int64",
            vec![Value::Num(9_007_199_254_740_991.0)]
        ),
        Ok(Value::Text("9007199254740991".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$from_number:Int64",
            vec![Value::Num(9_007_199_254_740_992.0)]
        ),
        Ok(Value::Null)
    );

    // $conv_int:<Scalar>
    assert_eq!(
        eval_call(&mut vm, "$conv_int:Int8", vec![Value::Text("127".into())]),
        Ok(Value::Text("127".into()))
    );
    assert_eq!(
        eval_call(&mut vm, "$conv_int:Int8", vec![Value::Text("128".into())]),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(&mut vm, "$conv_int:UInt8", vec![Value::Text("-1".into())]),
        Ok(Value::Null)
    );

    // $int_to_dec:<Scalar>
    assert_eq!(
        eval_call(
            &mut vm,
            "$int_to_dec:SmallDec",
            vec![Value::Text("999".into())]
        ),
        Ok(Value::Text("999.00".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$int_to_dec:SmallDec",
            vec![Value::Text("1000".into())]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$int_to_dec:Money",
            vec![Value::Text("-42".into())]
        ),
        Ok(Value::Text("-42.00".into()))
    );
    assert_eq!(
        eval_call(&mut vm, "$int_to_dec:Money", vec![Value::Text("0".into())]),
        Ok(Value::Text("0.00".into()))
    );

    // $widen_dec:<Scalar>
    assert_eq!(
        eval_call(
            &mut vm,
            "$widen_dec:WideDec",
            vec![Value::Text("12.34".into())]
        ),
        Ok(Value::Text("12.3400".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$widen_dec:WideDec",
            vec![Value::Text("-0.00".into())]
        ),
        Ok(Value::Text("0.0000".into()))
    );

    // $dec_from_number:<Scalar> with all 4 rounding modes
    // 0.1 in IEEE-754 is 0.10000000000000000555...
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_from_number:Money",
            vec![Value::Num(0.1), Value::Text("half_even".into())]
        ),
        Ok(Value::Text("0.10".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_from_number:Money",
            vec![Value::Num(0.1), Value::Text("exact".into())]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_from_number:Money",
            vec![Value::Num(0.25), Value::Text("exact".into())]
        ),
        Ok(Value::Text("0.25".into()))
    );
    // Exact half-way binary values: 1.25 = 5/4, 1.75 = 7/4
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_from_number:Tenth",
            vec![Value::Num(1.25), Value::Text("half_even".into())]
        ),
        Ok(Value::Text("1.2".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_from_number:Tenth",
            vec![Value::Num(1.25), Value::Text("half_up".into())]
        ),
        Ok(Value::Text("1.3".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_from_number:Tenth",
            vec![Value::Num(1.25), Value::Text("down".into())]
        ),
        Ok(Value::Text("1.2".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_from_number:Tenth",
            vec![Value::Num(1.75), Value::Text("half_even".into())]
        ),
        Ok(Value::Text("1.8".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_from_number:Tenth",
            vec![Value::Num(-1.25), Value::Text("half_up".into())]
        ),
        Ok(Value::Text("-1.3".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_from_number:Money",
            vec![Value::Num(-0.004), Value::Text("half_even".into())]
        ),
        Ok(Value::Text("0.00".into()))
    );
    // Subnormal f64
    let subnormal = f64::from_bits(1);
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_from_number:Money",
            vec![Value::Num(subnormal), Value::Text("half_even".into())]
        ),
        Ok(Value::Text("0.00".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_from_number:Money",
            vec![Value::Num(subnormal), Value::Text("exact".into())]
        ),
        Ok(Value::Null)
    );

    // $dec_rescale:<Scalar>
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_rescale:Tenth",
            vec![Value::Text("1.25".into()), Value::Text("half_even".into())]
        ),
        Ok(Value::Text("1.2".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_rescale:Tenth",
            vec![Value::Text("1.35".into()), Value::Text("half_even".into())]
        ),
        Ok(Value::Text("1.4".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_rescale:Tenth",
            vec![Value::Text("1.25".into()), Value::Text("half_up".into())]
        ),
        Ok(Value::Text("1.3".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_rescale:Tenth",
            vec![Value::Text("1.25".into()), Value::Text("down".into())]
        ),
        Ok(Value::Text("1.2".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_rescale:Tenth",
            vec![Value::Text("1.25".into()), Value::Text("exact".into())]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_rescale:Tenth",
            vec![Value::Text("1.20".into()), Value::Text("exact".into())]
        ),
        Ok(Value::Text("1.2".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$dec_rescale:SmallDec",
            vec![Value::Text("999.999".into()), Value::Text("half_up".into())]
        ),
        Ok(Value::Null) // 1000.00 exceeds precision 5
    );

    // $int_from_dec:<Scalar>
    assert_eq!(
        eval_call(
            &mut vm,
            "$int_from_dec:Int8",
            vec![Value::Text("2.50".into()), Value::Text("half_even".into())]
        ),
        Ok(Value::Text("2".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$int_from_dec:Int8",
            vec![Value::Text("3.50".into()), Value::Text("half_even".into())]
        ),
        Ok(Value::Text("4".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$int_from_dec:Int8",
            vec![Value::Text("-2.50".into()), Value::Text("half_up".into())]
        ),
        Ok(Value::Text("-3".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$int_from_dec:Int8",
            vec![Value::Text("127.60".into()), Value::Text("half_up".into())]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$int_from_dec:Int8",
            vec![Value::Text("127.00".into()), Value::Text("exact".into())]
        ),
        Ok(Value::Text("127".into()))
    );
}

#[test]
fn tier2_parsing_formatting_and_text_conversions() {
    let mut vm = make_vm(ValueProfile::Bounded, vec![], vec![]);

    // $parse_int:<Scalar>
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_int:Int8",
            vec![Value::Text("  +0042 \t\n".into())]
        ),
        Ok(Value::Text("42".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_int:Int8",
            vec![Value::Text(" -000 ".into())]
        ),
        Ok(Value::Text("0".into()))
    );
    assert_eq!(
        eval_call(&mut vm, "$parse_int:Int8", vec![Value::Text("-128".into())]),
        Ok(Value::Text("-128".into()))
    );
    assert_eq!(
        eval_call(&mut vm, "$parse_int:Int8", vec![Value::Text("128".into())]),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_int:Int8",
            vec![Value::Text("\u{00A0}42".into())]
        ),
        Ok(Value::Null)
    );

    // $parse_dec:<Scalar>
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_dec:Money",
            vec![Value::Text(" +0012.3 ".into())]
        ),
        Ok(Value::Text("12.30".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_dec:Money",
            vec![Value::Text("-0.0".into())]
        ),
        Ok(Value::Text("0.00".into()))
    );
    assert_eq!(
        eval_call(&mut vm, "$parse_dec:Money", vec![Value::Text("42".into())]),
        Ok(Value::Text("42.00".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_dec:Money",
            vec![Value::Text("1.234".into())]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(&mut vm, "$parse_dec:Money", vec![Value::Text("1.".into())]),
        Ok(Value::Null)
    );

    // $parse_dec_rounded:<Scalar>
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_dec_rounded:Money",
            vec![
                Value::Text("  1.255  ".into()),
                Value::Text("half_even".into())
            ]
        ),
        Ok(Value::Text("1.26".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_dec_rounded:Money",
            vec![Value::Text("1.245".into()), Value::Text("half_even".into())]
        ),
        Ok(Value::Text("1.24".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_dec_rounded:Money",
            vec![Value::Text("1.245".into()), Value::Text("half_up".into())]
        ),
        Ok(Value::Text("1.25".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_dec_rounded:Money",
            vec![
                Value::Text("-0.001".into()),
                Value::Text("half_even".into())
            ]
        ),
        Ok(Value::Text("0.00".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_dec_rounded:Money",
            vec![
                Value::Text("1".repeat(4097)),
                Value::Text("half_even".into())
            ]
        ),
        Ok(Value::Null)
    );

    // $to_fixed
    assert_eq!(
        eval_call(&mut vm, "$to_fixed", vec![Value::Num(0.1), Value::Num(2.0)]),
        Ok(Value::Text("0.10".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$to_fixed",
            vec![Value::Num(1.25), Value::Num(1.0)]
        ),
        Ok(Value::Text("1.2".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$to_fixed",
            vec![Value::Num(1.75), Value::Num(1.0)]
        ),
        Ok(Value::Text("1.8".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$to_fixed",
            vec![Value::Num(-0.0), Value::Num(2.0)]
        ),
        Ok(Value::Text("0.00".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$to_fixed",
            vec![Value::Num(42.0), Value::Num(0.0)]
        ),
        Ok(Value::Text("42".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$to_fixed",
            vec![Value::Num(1.0), Value::Num(21.0)]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$to_fixed",
            vec![Value::Num(1.0), Value::Num(-1.0)]
        ),
        Ok(Value::Null)
    );

    // format_number
    let fmt = |min_f: f64, max_f: f64, rounding: &str, grouping: &str| {
        Value::record(vec![
            ("min_fraction".into(), Value::Num(min_f)),
            ("max_fraction".into(), Value::Num(max_f)),
            ("rounding".into(), Value::Text(rounding.into())),
            ("grouping".into(), Value::Text(grouping.into())),
        ])
    };
    assert_eq!(
        eval_call(
            &mut vm,
            "format_number",
            vec![
                Value::Num(1_234_567.89),
                fmt(2.0, 2.0, "half_even", "grouped")
            ]
        ),
        Ok(Value::Text("1,234,567.89".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "format_number",
            vec![Value::Num(1234.5), fmt(0.0, 4.0, "half_even", "grouped")]
        ),
        Ok(Value::Text("1,234.5".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "format_number",
            vec![Value::Num(0.1), fmt(2.0, 2.0, "half_even", "plain")]
        ),
        Ok(Value::Text("0.10".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "format_number",
            vec![Value::Num(0.25), fmt(2.0, 2.0, "exact", "plain")]
        ),
        Ok(Value::Text("0.25".into()))
    );
    assert!(
        eval_call(
            &mut vm,
            "format_number",
            vec![Value::Num(0.1), fmt(2.0, 2.0, "exact", "plain")]
        )
        .is_err()
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "format_number",
            vec![Value::Num(-0.001), fmt(2.0, 2.0, "half_even", "plain")]
        ),
        Ok(Value::Text("0.00".into()))
    );

    // $try_text
    assert_eq!(
        eval_call(&mut vm, "$try_text", vec![Value::Text("a".repeat(4096))]),
        Ok(Value::Text("a".repeat(4096)))
    );
    assert_eq!(
        eval_call(&mut vm, "$try_text", vec![Value::Text("a".repeat(4097))]),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(&mut vm, "$try_text", vec![Value::Num(42.0)]),
        Ok(Value::Text("42".into()))
    );
}

#[test]
fn tier2_calendar_and_timezone_conversions() {
    // Construct synthetic zone tables covering:
    // 1. America/New_York: 2024-03-10T07:00:00Z -> -04:00, 2024-11-03T06:00:00Z -> -05:00
    // 2. Test/MidnightDST:
    //    - Spring-forward gap right at 2025-03-01 00:00:00 local:
    //      at UTC 2025-03-01T03:00:00Z (1740798000), offset jumps from -03:00 (-10800) to -02:00 (-7200).
    //      So local 2025-03-01 00:00:00 is skipped!
    //    - Fall-back overlap right at 2025-11-01 00:00:00 local:
    //      at UTC 2025-11-01T03:00:00Z (1761966000), offset drops from -02:00 (-7200) to -03:00 (-10800).
    //      So local 2025-11-01 00:00:00 occurs at BOTH 2025-11-01T02:00:00.000Z (-02:00) AND 2025-11-01T03:00:00.000Z (-03:00).
    //      Must pick EARLIER UTC instant: 2025-11-01T02:00:00.000Z!
    let zones = vec![
        ZoneTable {
            name: "America/New_York".to_owned(),
            start_utc: TEST_ZONE_START_UTC,
            end_utc: TEST_ZONE_END_UTC,
            initial_offset: -18_000,
            transitions: vec![
                ZoneTransition {
                    at: 1_710_054_000, // 2024-03-10T07:00:00Z
                    offset: -14_400,
                },
                ZoneTransition {
                    at: 1_730_613_600, // 2024-11-03T06:00:00Z
                    offset: -18_000,
                },
            ],
        },
        ZoneTable {
            name: "Test/MidnightDST".to_owned(),
            start_utc: TEST_ZONE_START_UTC,
            end_utc: TEST_ZONE_END_UTC,
            initial_offset: -10_800,
            transitions: vec![
                ZoneTransition {
                    at: 1_740_798_000, // 2025-03-01T03:00:00Z
                    offset: -7_200,
                },
                ZoneTransition {
                    at: 1_761_966_000, // 2025-11-01T03:00:00Z
                    offset: -10_800,
                },
            ],
        },
    ];
    let mut vm = make_vm(ValueProfile::Bounded, vec![], zones);

    // $epoch_ms & $from_epoch_ms
    assert_eq!(
        eval_call(
            &mut vm,
            "$epoch_ms",
            vec![Value::Text("1970-01-01T00:00:00.000Z".into())]
        ),
        Ok(Value::Num(0.0))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$epoch_ms",
            vec![Value::Text("1969-12-31T23:59:59.999Z".into())]
        ),
        Ok(Value::Num(-1.0))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$epoch_ms",
            vec![Value::Text("0001-01-01T00:00:00.000Z".into())]
        ),
        Ok(Value::Num(-62_135_596_800_000.0))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$epoch_ms",
            vec![Value::Text("9999-12-31T23:59:59.999Z".into())]
        ),
        Ok(Value::Num(253_402_300_799_999.0))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$epoch_ms",
            vec![Value::Text("1970-01-01T00:00:00.123999Z".into())]
        ),
        Ok(Value::Num(123.0))
    );

    assert_eq!(
        eval_call(&mut vm, "$from_epoch_ms:Instant", vec![Value::Num(0.0)]),
        Ok(Value::Text("1970-01-01T00:00:00.000Z".into()))
    );
    assert_eq!(
        eval_call(&mut vm, "$from_epoch_ms:Instant", vec![Value::Num(-1.0)]),
        Ok(Value::Text("1969-12-31T23:59:59.999Z".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$from_epoch_ms:Instant",
            vec![Value::Num(-62_135_596_800_000.0)]
        ),
        Ok(Value::Text("0001-01-01T00:00:00.000Z".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$from_epoch_ms:Instant",
            vec![Value::Num(-62_135_596_800_001.0)]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$from_epoch_ms:Instant",
            vec![Value::Num(253_402_300_799_999.0)]
        ),
        Ok(Value::Text("9999-12-31T23:59:59.999Z".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$from_epoch_ms:Instant",
            vec![Value::Num(253_402_300_800_000.0)]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$from_epoch_ms:Instant",
            vec![Value::Text("86400001".into())]
        ),
        Ok(Value::Text("1970-01-02T00:00:00.001Z".into()))
    );

    // $date_utc & $instant_utc
    assert_eq!(
        eval_call(
            &mut vm,
            "$date_utc:Date",
            vec![Value::Text("2024-02-29T23:59:59.000Z".into())]
        ),
        Ok(Value::Text("2024-02-29".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$instant_utc:Instant",
            vec![Value::Text("2024-02-29".into())]
        ),
        Ok(Value::Text("2024-02-29T00:00:00.000Z".into()))
    );

    // $date_zone: UTC, fixed offset, and named TZ
    assert_eq!(
        eval_call(
            &mut vm,
            "$date_zone:Date",
            vec![
                Value::Text("2024-07-01T03:30:00.000Z".into()),
                Value::Text("America/New_York".into())
            ]
        ),
        Ok(Value::Text("2024-06-30".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$date_zone:Date",
            vec![
                Value::Text("2024-07-01T04:00:00.000Z".into()),
                Value::Text("America/New_York".into())
            ]
        ),
        Ok(Value::Text("2024-07-01".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$date_zone:Date",
            vec![
                Value::Text("2024-01-15T04:30:00.000Z".into()),
                Value::Text("America/New_York".into())
            ]
        ),
        Ok(Value::Text("2024-01-14".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$date_zone:Date",
            vec![
                Value::Text("2024-01-15T20:00:00.000Z".into()),
                Value::Text("+05:30".into())
            ]
        ),
        Ok(Value::Text("2024-01-16".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$date_zone:Date",
            vec![
                Value::Text("2024-01-15T20:00:00.000Z".into()),
                Value::Text("utc".into())
            ]
        ),
        Ok(Value::Text("2024-01-15".into()))
    );
    // "UTC" and "Etc/UTC" are not fixed-offset aliases (matching calendar.rs).
    for non_alias in ["UTC", "Etc/UTC"] {
        assert_eq!(
            eval_call(
                &mut vm,
                "$date_zone:Date",
                vec![
                    Value::Text("2024-01-15T20:00:00.000Z".into()),
                    Value::Text(non_alias.into())
                ]
            ),
            Ok(Value::Null)
        );
    }

    // $instant_zone: normal, spring-forward gap -> Null, fall-back overlap -> earlier UTC!
    assert_eq!(
        eval_call(
            &mut vm,
            "$instant_zone:Instant",
            vec![
                Value::Text("2024-07-01".into()),
                Value::Text("America/New_York".into())
            ]
        ),
        Ok(Value::Text("2024-07-01T04:00:00.000Z".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$instant_zone:Instant",
            vec![
                Value::Text("2024-01-15".into()),
                Value::Text("America/New_York".into())
            ]
        ),
        Ok(Value::Text("2024-01-15T05:00:00.000Z".into()))
    );
    // Spring-forward midnight gap -> Null
    assert_eq!(
        eval_call(
            &mut vm,
            "$instant_zone:Instant",
            vec![
                Value::Text("2025-03-01".into()),
                Value::Text("Test/MidnightDST".into())
            ]
        ),
        Ok(Value::Null)
    );
    // Fall-back midnight overlap -> earlier UTC instant (02:00Z, not 03:00Z)
    assert_eq!(
        eval_call(
            &mut vm,
            "$instant_zone:Instant",
            vec![
                Value::Text("2025-11-01".into()),
                Value::Text("Test/MidnightDST".into())
            ]
        ),
        Ok(Value::Text("2025-11-01T02:00:00.000Z".into()))
    );

    // $date_parts & $date_from_parts
    let parts_1970 = eval_call(
        &mut vm,
        "$date_parts",
        vec![Value::Text("1970-01-01".into())],
    )
    .unwrap();
    assert_eq!(parts_1970.get_field("year"), Some(&Value::Num(1970.0)));
    assert_eq!(parts_1970.get_field("month"), Some(&Value::Num(1.0)));
    assert_eq!(parts_1970.get_field("day"), Some(&Value::Num(1.0)));
    assert_eq!(parts_1970.get_field("weekday"), Some(&Value::Num(4.0))); // Thursday

    let parts_0001 = eval_call(
        &mut vm,
        "$date_parts",
        vec![Value::Text("0001-01-01".into())],
    )
    .unwrap();
    assert_eq!(parts_0001.get_field("weekday"), Some(&Value::Num(1.0))); // Monday

    assert_eq!(
        eval_call(
            &mut vm,
            "$date_from_parts:Date",
            vec![Value::Num(2024.0), Value::Num(2.0), Value::Num(29.0)]
        ),
        Ok(Value::Text("2024-02-29".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$date_from_parts:Date",
            vec![Value::Num(2023.0), Value::Num(2.0), Value::Num(29.0)]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$date_from_parts:Date",
            vec![Value::Num(1900.0), Value::Num(2.0), Value::Num(29.0)]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$date_from_parts:Date",
            vec![Value::Num(2000.0), Value::Num(2.0), Value::Num(29.0)]
        ),
        Ok(Value::Text("2000-02-29".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$date_from_parts:Date",
            vec![Value::Num(0.0), Value::Num(1.0), Value::Num(1.0)]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$date_from_parts:Date",
            vec![Value::Num(10000.0), Value::Num(1.0), Value::Num(1.0)]
        ),
        Ok(Value::Null)
    );

    // format_instant honors zone_tables
    assert_eq!(
        eval_call(
            &mut vm,
            "format_instant",
            vec![
                Value::Text("2024-07-01T03:30:00.000Z".into()),
                Value::Text("America/New_York".into()),
                Value::Text("iso".into()),
                Value::Text("h24".into()),
            ]
        ),
        Ok(Value::Text("2024-06-30, 23:30".into()))
    );
}

#[test]
fn tier3_radix_code_points_and_typed_json() {
    let payload_schema = TypeSpec::Record(vec![
        ("id".to_owned(), TypeSpec::Scalar("Int64".to_owned())),
        ("amount".to_owned(), TypeSpec::Scalar("Money".to_owned())),
        (
            "note".to_owned(),
            TypeSpec::Option(Box::new(TypeSpec::Text)),
        ),
        ("tags".to_owned(), TypeSpec::List(Box::new(TypeSpec::Text))),
        (
            "status".to_owned(),
            TypeSpec::Union(vec![
                ("Active".to_owned(), TypeSpec::Null),
                ("Failed".to_owned(), TypeSpec::Text),
            ]),
        ),
    ]);
    let list_schema = TypeSpec::List(Box::new(TypeSpec::Number));
    let mut vm = make_vm(
        ValueProfile::Bounded,
        vec![payload_schema.clone(), list_schema.clone()],
        vec![],
    );

    // $parse_radix:<Scalar>
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_radix:UInt8",
            vec![Value::Text("ff".into()), Value::Num(16.0)]
        ),
        Ok(Value::Text("255".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_radix:UInt8",
            vec![Value::Text("FF".into()), Value::Num(16.0)]
        ),
        Ok(Value::Text("255".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_radix:UInt8",
            vec![Value::Text("100".into()), Value::Num(16.0)]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_radix:Int32",
            vec![Value::Text("-101010".into()), Value::Num(2.0)]
        ),
        Ok(Value::Text("-42".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_radix:Int64",
            vec![Value::Text("-8000000000000000".into()), Value::Num(16.0)]
        ),
        Ok(Value::Text("-9223372036854775808".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse_radix:UInt64",
            vec![Value::Text("ffffffffffffffff".into()), Value::Num(16.0)]
        ),
        Ok(Value::Text("18446744073709551615".into()))
    );
    // Reject prefixes, whitespace, bad radix
    for (s, r) in [
        ("0xff", 16.0),
        ("0b10", 2.0),
        ("+10", 10.0),
        (" 10", 10.0),
        ("10", 3.0),
        ("10", 16.5),
        ("8", 8.0),
    ] {
        assert_eq!(
            eval_call(
                &mut vm,
                "$parse_radix:Int32",
                vec![Value::Text(s.into()), Value::Num(r)]
            ),
            Ok(Value::Null)
        );
    }

    // $format_radix
    assert_eq!(
        eval_call(
            &mut vm,
            "$format_radix",
            vec![Value::Text("-255".into()), Value::Num(16.0)]
        ),
        Ok(Value::Text("-ff".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$format_radix",
            vec![Value::Text("18446744073709551615".into()), Value::Num(16.0)]
        ),
        Ok(Value::Text("ffffffffffffffff".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$format_radix",
            vec![Value::Num(42.0), Value::Num(2.0)]
        ),
        Ok(Value::Text("101010".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$format_radix",
            vec![Value::Num(-0.0), Value::Num(16.0)]
        ),
        Ok(Value::Text("0".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$format_radix",
            vec![Value::Num(9_007_199_254_740_992.0), Value::Num(16.0)]
        ),
        Ok(Value::Null)
    );

    // $code_point_at & $from_code_point
    let emoji = "A\u{1F600}B";
    assert_eq!(
        eval_call(
            &mut vm,
            "$code_point_at",
            vec![Value::Text(emoji.into()), Value::Num(0.0)]
        ),
        Ok(Value::Num(65.0))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$code_point_at",
            vec![Value::Text(emoji.into()), Value::Num(1.0)]
        ),
        Ok(Value::Num(f64::from(0x1F600u32)))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$code_point_at",
            vec![Value::Text(emoji.into()), Value::Num(2.0)]
        ),
        Ok(Value::Num(66.0))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$code_point_at",
            vec![Value::Text(emoji.into()), Value::Num(3.0)]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$code_point_at",
            vec![Value::Text(emoji.into()), Value::Num(-1.0)]
        ),
        Ok(Value::Null)
    );

    assert_eq!(
        eval_call(&mut vm, "$from_code_point", vec![Value::Num(65.0)]),
        Ok(Value::Text("A".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$from_code_point",
            vec![Value::Num(f64::from(0x1F600u32))]
        ),
        Ok(Value::Text("\u{1F600}".into()))
    );
    // Reject surrogates & out-of-range
    for bad in [
        f64::from(0xD800u32),
        f64::from(0xDFFFu32),
        -1.0,
        f64::from(0x110000u32),
        65.5,
    ] {
        assert_eq!(
            eval_call(&mut vm, "$from_code_point", vec![Value::Num(bad)]),
            Ok(Value::Null)
        );
    }

    // $encode_json:<idx>:<Scalar> and $decode_json:<idx> round-trip with 64-bit integer
    let val = Value::record(vec![
        ("id".into(), Value::Text("9223372036854775807".into())),
        ("amount".into(), Value::Text("19.95".into())),
        ("note".into(), Value::Null),
        (
            "tags".into(),
            Value::list(vec![Value::Text("a".into()), Value::Text("b".into())]),
        ),
        ("status".into(), Value::variant("Active", Value::Null)),
    ]);
    let encoded = eval_call(&mut vm, "$encode_json:0:Json", vec![val.clone()]).unwrap();
    let raw_json = encoded.as_str().expect("encoded json string");
    assert_eq!(
        raw_json,
        r#"{"id":9223372036854775807,"amount":"19.95","note":null,"tags":["a","b"],"status":{"tag":"Active","value":null}}"#
    );
    let decoded = eval_call(&mut vm, "$decode_json:0", vec![encoded]).unwrap();
    assert!(decoded.structural_eq(&val));

    // $decode_json returns Value::Null (never traps) on malformed / schema-mismatched / duplicate keys / quoted integer strings
    for bad_json in [
        "{not json",
        r#"{"id":"1","amount":"19.95","note":null,"tags":[],"status":{"tag":"Active","value":null}}"#,
        r#"{"id":9223372036854775808,"amount":"19.95","note":null,"tags":[],"status":{"tag":"Active","value":null}}"#,
        r#"{"id":1,"id":2,"amount":"19.95","note":null,"tags":[],"status":{"tag":"Active","value":null}}"#,
        r#"{"id":1,"amount":"19.95","note":null,"tags":[],"status":{"tag":"Unknown","value":null}}"#,
    ] {
        assert_eq!(
            eval_call(
                &mut vm,
                "$decode_json:0",
                vec![Value::Text(bad_json.into())]
            ),
            Ok(Value::Null)
        );
    }

    // $encode_json / $decode_json enforce wire-JSON budgets (1000 items, 4096B text,
    // depth 32, 20k nodes) under BOTH ValueProfile::Bounded and ValueProfile::Complete.
    let at_limit = Value::list(vec![Value::Num(1.0); MAX_WIRE_LIST_ITEMS]);
    let over_limit = Value::list(vec![Value::Num(1.0); MAX_WIRE_LIST_ITEMS + 1]);
    for profile in [ValueProfile::Bounded, ValueProfile::Complete] {
        let mut pvm = make_vm(
            profile,
            vec![payload_schema.clone(), list_schema.clone()],
            vec![],
        );
        let enc_ok = eval_call(&mut pvm, "$encode_json:1:Json", vec![at_limit.clone()]).unwrap();
        assert!(enc_ok.as_str().is_some());
        let dec_ok = eval_call(&mut pvm, "$decode_json:1", vec![enc_ok]).unwrap();
        assert_eq!(dec_ok.as_list().unwrap().len(), MAX_WIRE_LIST_ITEMS);

        assert_eq!(
            eval_call(&mut pvm, "$encode_json:1:Json", vec![over_limit.clone()]),
            Ok(Value::Null)
        );
        let raw_over = format!("[{}]", vec!["1"; MAX_WIRE_LIST_ITEMS + 1].join(","));
        assert_eq!(
            eval_call(&mut pvm, "$decode_json:1", vec![Value::Text(raw_over)]),
            Ok(Value::Null)
        );
    }
}

#[test]
fn review_remediation_regressions() {
    // 1. P0 #2: $parse:<missing_scalar> fails closed (Value::Null), never Value::Text.
    let mut vm = make_vm(ValueProfile::Bounded, vec![], vec![]);
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse:Rounding",
            vec![Value::Text("half_even".into())]
        ),
        Ok(Value::Text("half_even".into()))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse:Rounding",
            vec![Value::Text("bogus".into())]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$parse:MissingScalar",
            vec![Value::Text("anything".into())]
        ),
        Ok(Value::Null)
    );

    // 2. P0 #3: WIR Decoder rejects invalid ScalarSpec bounds & excessive aggregate transitions.
    let base_prog = Program {
        value_profile: ValueProfile::Bounded,
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![base_actor()],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };
    let bad_scalars = [
        ScalarSpec::Decimal {
            precision: 0,
            scale: 65_535,
        },
        ScalarSpec::Decimal {
            precision: 1001,
            scale: 2,
        },
        ScalarSpec::Decimal {
            precision: 5,
            scale: 6,
        },
        ScalarSpec::Integer {
            bits: 24,
            signed: true,
        },
        ScalarSpec::Integer {
            bits: 128,
            signed: false,
        },
        ScalarSpec::Text {
            max_utf8_bytes: 0,
            max_utf16_units: None,
        },
        ScalarSpec::Text {
            max_utf8_bytes: 10_000_001,
            max_utf16_units: None,
        },
        ScalarSpec::Text {
            max_utf8_bytes: 64,
            max_utf16_units: Some(0),
        },
        ScalarSpec::Text {
            max_utf8_bytes: 64,
            max_utf16_units: Some(10_000_001),
        },
    ];
    for spec in bad_scalars {
        let prog = Program {
            scalars: vec![("Bad".to_owned(), spec.clone())],
            ..base_prog.clone()
        };
        assert_eq!(
            decode_program(&encode_program(&prog)),
            Err(ERR_INVALID_TAG),
            "expected decode rejection for {spec:?}"
        );
    }

    // Cross-zone aggregate transition cap (> 262_144 total transitions across zones -> ERR_LIMIT_EXCEEDED).
    let per_zone = 30_000usize;
    let zones_needed = (MAX_TOTAL_ZONE_TRANSITIONS / per_zone) + 1; // 9 * 30_000 = 270_000 > 262_144
    let many_transitions: Vec<ZoneTransition> = (0..per_zone)
        .map(|i| ZoneTransition {
            at: (i as i64) * 10,
            offset: 0,
        })
        .collect();
    let oversized_zones: Vec<ZoneTable> = (0..zones_needed)
        .map(|i| ZoneTable {
            name: format!("Test/Z{i}"),
            start_utc: TEST_ZONE_START_UTC,
            end_utc: TEST_ZONE_END_UTC,
            initial_offset: 0,
            transitions: many_transitions.clone(),
        })
        .collect();
    let prog_many_trans = Program {
        zone_tables: oversized_zones,
        ..base_prog
    };
    assert_eq!(
        decode_program(&encode_program(&prog_many_trans)),
        Err(ERR_LIMIT_EXCEEDED)
    );

    // 3. P0 #4: format_date & format_time never panic on multi-byte UTF-8 inputs.
    for non_ascii in [
        "éééééééééé",
        "🚀2024-01-01T12:00:00Z",
        "日本語のテスト文字列です1234567890",
    ] {
        let d = eval_call(
            &mut vm,
            "format_date",
            vec![Value::Text(non_ascii.into()), Value::Text("iso".into())],
        );
        assert_eq!(d, Ok(Value::Text(non_ascii.into())));
        let t = eval_call(
            &mut vm,
            "format_time",
            vec![
                Value::Text(non_ascii.into()),
                Value::Text("utc".into()),
                Value::Text("h24".into()),
            ],
        );
        assert_eq!(t, Err("invalid_input".to_owned()));
    }

    // 4. P0 #1 & P1 #10: IANA zone_start_utc..zone_end_utc clamping vs fixed-offset 0001..9999.
    let ny_zones = vec![ZoneTable {
        name: "America/New_York".to_owned(),
        start_utc: TEST_ZONE_START_UTC,
        end_utc: TEST_ZONE_END_UTC,
        initial_offset: -18_000,
        transitions: vec![],
    }];
    let mut tz_vm = make_vm(ValueProfile::Bounded, vec![], ny_zones);
    // Out-of-bounds IANA -> Null
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "$date_zone:Date",
            vec![
                Value::Text("1899-12-31T23:59:59.000Z".into()),
                Value::Text("America/New_York".into())
            ]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "$date_zone:Date",
            vec![
                Value::Text("2101-01-01T00:00:00.000Z".into()),
                Value::Text("America/New_York".into())
            ]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "$instant_zone:Instant",
            vec![
                Value::Text("1899-12-31".into()),
                Value::Text("America/New_York".into())
            ]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "$instant_zone:Instant",
            vec![
                Value::Text("2101-01-01".into()),
                Value::Text("America/New_York".into())
            ]
        ),
        Ok(Value::Null)
    );
    // Fixed offsets work across 0001..=9999 and return Null on year 0000 / 10000 overflow
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "$date_zone:Date",
            vec![
                Value::Text("1850-06-15T00:30:00.000Z".into()),
                Value::Text("-01:00".into())
            ]
        ),
        Ok(Value::Text("1850-06-14".into()))
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "$instant_zone:Instant",
            vec![
                Value::Text("2500-01-01".into()),
                Value::Text("+05:30".into())
            ]
        ),
        Ok(Value::Text("2499-12-31T18:30:00.000Z".into()))
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "$date_zone:Date",
            vec![
                Value::Text("0001-01-01T00:30:00.000Z".into()),
                Value::Text("-01:00".into())
            ]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "$date_zone:Date",
            vec![
                Value::Text("9999-12-31T23:30:00.000Z".into()),
                Value::Text("+01:00".into())
            ]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "$instant_zone:Instant",
            vec![
                Value::Text("0001-01-01".into()),
                Value::Text("+01:00".into())
            ]
        ),
        Ok(Value::Null)
    );

    // 5. P1 #8: Wire-JSON budgets for plain Text (4096B), depth (32), and ScalarSpec::Json (depth 256, 2MB).
    let deep_type = |depth: usize| {
        let mut ty = TypeSpec::Number;
        for _ in 0..depth {
            ty = TypeSpec::List(Box::new(ty));
        }
        ty
    };
    let mut json_vm = make_vm(
        ValueProfile::Complete,
        vec![
            TypeSpec::Text,
            deep_type(MAX_WIRE_JSON_DEPTH),
            deep_type(MAX_WIRE_JSON_DEPTH + 1),
            TypeSpec::Scalar("Json".to_owned()),
        ],
        vec![],
    );
    // Plain Text <= 4096 passes, 4097 fails (even under Complete)
    let ok_text = "a".repeat(MAX_TEXT_BYTES);
    let bad_text = "a".repeat(MAX_TEXT_BYTES + 1);
    assert_eq!(
        eval_call(
            &mut json_vm,
            "$decode_json:0",
            vec![Value::Text(format!(r#""{ok_text}""#))]
        ),
        Ok(Value::Text(ok_text.clone()))
    );
    assert_eq!(
        eval_call(
            &mut json_vm,
            "$decode_json:0",
            vec![Value::Text(format!(r#""{bad_text}""#))]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut json_vm,
            "$encode_json:0:Json",
            vec![Value::Text(bad_text)]
        ),
        Ok(Value::Null)
    );
    // Depth 32 passes, depth 33 fails
    let d32 = format!(
        "{}1{}",
        "[".repeat(MAX_WIRE_JSON_DEPTH),
        "]".repeat(MAX_WIRE_JSON_DEPTH)
    );
    let d33 = format!(
        "{}1{}",
        "[".repeat(MAX_WIRE_JSON_DEPTH + 1),
        "]".repeat(MAX_WIRE_JSON_DEPTH + 1)
    );
    assert_ne!(
        eval_call(&mut json_vm, "$decode_json:1", vec![Value::Text(d32)]),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(&mut json_vm, "$decode_json:2", vec![Value::Text(d33)]),
        Ok(Value::Null)
    );
    // ScalarSpec::Json accepts depth 256 and rejects depth 257 and > 2_000_000 bytes
    let j256 = format!(
        "{}0{}",
        "[".repeat(MAX_SCALAR_JSON_DEPTH),
        "]".repeat(MAX_SCALAR_JSON_DEPTH)
    );
    let j257 = format!(
        "{}0{}",
        "[".repeat(MAX_SCALAR_JSON_DEPTH + 1),
        "]".repeat(MAX_SCALAR_JSON_DEPTH + 1)
    );
    assert_eq!(
        eval_call(&mut json_vm, "$parse:Json", vec![Value::Text(j256.clone())]),
        Ok(Value::Text(j256))
    );
    assert_eq!(
        eval_call(&mut json_vm, "$parse:Json", vec![Value::Text(j257)]),
        Ok(Value::Null)
    );
    // Under ValueProfile::Complete, ScalarSpec::Json lifts the byte cap (matching Rust/JS)
    // while Bounded keeps the 2_000_000-byte cap and decode_json/encode_json stay bounded.
    let j_too_big = format!(r#""{}""#, "x".repeat(MAX_WIRE_JSON_BYTES));
    assert_eq!(
        eval_call(
            &mut json_vm,
            "$parse:Json",
            vec![Value::Text(j_too_big.clone())]
        ),
        Ok(Value::Text(j_too_big.clone()))
    );
    let mut bounded_json_vm = make_vm(ValueProfile::Bounded, vec![], vec![]);
    assert_eq!(
        eval_call(
            &mut bounded_json_vm,
            "$parse:Json",
            vec![Value::Text(j_too_big)]
        ),
        Ok(Value::Null)
    );

    // 6. P1 #9: Instant +02:00 / Z canonicalization & wide Decimal (precision: 50) "-0.00" -> "0.00".
    let mut wide_scalars = default_scalars();
    wide_scalars.push((
        "HugeDec".to_owned(),
        ScalarSpec::Decimal {
            precision: 50,
            scale: 2,
        },
    ));
    wide_scalars.push((
        "HugeDec0".to_owned(),
        ScalarSpec::Decimal {
            precision: 50,
            scale: 0,
        },
    ));
    let mut norm_vm = Vm::new(Program {
        value_profile: ValueProfile::Bounded,
        scalars: wide_scalars,
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![base_actor()],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    });
    assert_eq!(
        eval_call(
            &mut norm_vm,
            "$parse:Instant",
            vec![Value::Text("2024-07-01T05:30:00+02:00".into())]
        ),
        Ok(Value::Text("2024-07-01T03:30:00.000Z".into()))
    );
    assert_eq!(
        eval_call(
            &mut norm_vm,
            "$parse:Instant",
            vec![Value::Text("2024-07-01T03:30:00Z".into())]
        ),
        Ok(Value::Text("2024-07-01T03:30:00.000Z".into()))
    );
    assert_eq!(
        eval_call(
            &mut norm_vm,
            "$parse:Instant",
            vec![Value::Text("2024-07-01T03:30:00.5Z".into())]
        ),
        Ok(Value::Text("2024-07-01T03:30:00.500Z".into()))
    );
    assert_eq!(
        eval_call(
            &mut norm_vm,
            "$parse:Instant",
            vec![Value::Text("2024-07-01T03:30:00.123400Z".into())]
        ),
        Ok(Value::Text("2024-07-01T03:30:00.1234Z".into()))
    );
    assert_eq!(
        eval_call(
            &mut norm_vm,
            "$parse:Instant",
            vec![Value::Text("0001-01-01T00:00:00+02:00".into())]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut norm_vm,
            "$parse:Instant",
            vec![Value::Text("9999-12-31T23:59:59-01:00".into())]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut norm_vm,
            "$parse:HugeDec",
            vec![Value::Text("-0.00".into())]
        ),
        Ok(Value::Text("0.00".into()))
    );
    assert_eq!(
        eval_call(
            &mut norm_vm,
            "$parse:HugeDec0",
            vec![Value::Text("-0".into())]
        ),
        Ok(Value::Text("0".into()))
    );

    // 7. P2 #13 & #14: exact_number at 2^53 for integer-valued decimals & $try_text finiteness.
    assert_eq!(
        eval_call(
            &mut vm,
            "$exact_number",
            vec![Value::Text("9007199254740991.0".into())]
        ),
        Ok(Value::Num(9_007_199_254_740_991.0))
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$exact_number",
            vec![Value::Text("9007199254740992.0".into())]
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        eval_call(
            &mut vm,
            "$exact_number",
            vec![Value::Text("-9007199254740992.00".into())]
        ),
        Ok(Value::Null)
    );
    for non_finite in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            eval_call(&mut vm, "$try_text", vec![Value::Num(non_finite)]),
            Ok(Value::Null)
        );
    }

    // 8. Round 4 P1 #3: JSON union encoding charges the serialized `"tag"` string node so
    // encode never emits JSON that decode rejects on node budget.
    let unit_union = TypeSpec::Union(vec![("Unit".to_owned(), TypeSpec::Null)]);
    let nested_unions = TypeSpec::List(Box::new(TypeSpec::List(Box::new(unit_union))));
    let patch_type = TypeSpec::Patch(vec![
        ("a".to_owned(), TypeSpec::Text),
        ("z".to_owned(), TypeSpec::Text),
    ]);
    let mut union_vm = make_vm(
        ValueProfile::Complete,
        vec![nested_unions, patch_type],
        vec![],
    );
    let make_union_val = || {
        Value::record(vec![
            ("tag".to_owned(), Value::Text("Unit".to_owned())),
            ("value".to_owned(), Value::Null),
        ])
    };
    let make_batch = |lists: usize, per_list: usize| {
        Value::list(
            (0..lists)
                .map(|_| Value::list((0..per_list).map(|_| make_union_val()).collect()))
                .collect(),
        )
    };
    // 7 * 1000 unit unions => 1 + 7 + 7000*3 = 21_008 JSON nodes (> 20_000) => must fail closed!
    assert_eq!(
        eval_call(
            &mut union_vm,
            "$encode_json:0:Json",
            vec![make_batch(7, 1000)]
        ),
        Ok(Value::Null)
    );
    // 6 * 1000 unit unions => 1 + 6 + 6000*3 = 18_007 JSON nodes (<= 20_000) => encodes and decodes!
    let encoded_6k = eval_call(
        &mut union_vm,
        "$encode_json:0:Json",
        vec![make_batch(6, 1000)],
    )
    .expect("encode 6k unions");
    assert!(matches!(encoded_6k, Value::Text(_)));
    let decoded_6k =
        eval_call(&mut union_vm, "$decode_json:0", vec![encoded_6k]).expect("decode 6k unions");
    assert!(matches!(decoded_6k, Value::List(ref l) if l.len() == 6));

    // 9. Round 4 P2 #5: ECMA-262 Number::toString parity & sorted Patch JSON serialization.
    for (num, expected) in [
        (0.0000001_f64, "1e-7"),
        (0.000001_f64, "0.000001"),
        (1e20_f64, "100000000000000000000"),
        (1e21_f64, "1e+21"),
        (-0.0000001_f64, "-1e-7"),
        (1.5e-7_f64, "1.5e-7"),
        (1.5e21_f64, "1.5e+21"),
        (5e-324_f64, "5e-324"),
        (-0.0_f64, "0"),
    ] {
        assert_eq!(
            eval_call(&mut vm, "$try_text", vec![Value::Num(num)]),
            Ok(Value::Text(expected.to_owned())),
            "try_text({num:?}) must match JS String(n)"
        );
    }
    let unsorted_patch = Value::record(vec![
        ("z".to_owned(), Value::Text("x".to_owned())),
        ("a".to_owned(), Value::Text("y".to_owned())),
    ]);
    assert_eq!(
        eval_call(&mut union_vm, "$encode_json:1:Json", vec![unsorted_patch]),
        Ok(Value::Text(r#"{"a":"y","z":"x"}"#.to_owned()))
    );

    // 10. Round 4 P2 #6: format_time and format_instant reject failed timezone lookup
    // instead of silently falling back to UTC clock fields.
    let mut tz_vm = make_vm(
        ValueProfile::Bounded,
        vec![],
        vec![ZoneTable {
            name: "America/New_York".to_owned(),
            start_utc: TEST_ZONE_START_UTC,
            end_utc: TEST_ZONE_END_UTC,
            initial_offset: -18_000,
            transitions: vec![],
        }],
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "format_time",
            vec![
                Value::Text("2101-01-01T00:00:00.000Z".into()),
                Value::Text("America/New_York".into()),
                Value::Text("h24".into()),
            ]
        ),
        Err("invalid_input".to_owned())
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "format_instant",
            vec![
                Value::Text("2101-01-01T00:00:00.000Z".into()),
                Value::Text("America/New_York".into()),
                Value::Text("iso".into()),
                Value::Text("h24".into()),
            ]
        ),
        Err("invalid_input".to_owned())
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "format_time",
            vec![
                Value::Text("2025-01-01T00:00:00.000Z".into()),
                Value::Text("No/Such_Zone".into()),
                Value::Text("h24".into()),
            ]
        ),
        Err("invalid_input".to_owned())
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "format_time",
            vec![
                Value::Text("2025-01-01T00:00:00.000Z".into()),
                Value::Text("utc".into()),
                Value::Text("h24".into()),
            ]
        ),
        Ok(Value::Text("00:00".into()))
    );

    // 11. Round 5 P1 #1: WIR v9 TypeSpec::Ref shared-DAG encode/decode round-trip + OOB/cycle rejection.
    let ref_type_table = vec![
        TypeSpec::Record(vec![
            ("a".to_owned(), TypeSpec::Ref(1)),
            ("b".to_owned(), TypeSpec::Ref(1)),
        ]),
        TypeSpec::Record(vec![("leaf".to_owned(), TypeSpec::Text)]),
    ];
    let mut ref_vm = make_vm(ValueProfile::Bounded, ref_type_table.clone(), vec![]);
    let dag_json = r#"{"a":{"leaf":"hi"},"b":{"leaf":"there"}}"#;
    let decoded_dag = eval_call(
        &mut ref_vm,
        "$decode_json:0",
        vec![Value::Text(dag_json.into())],
    )
    .expect("decode TypeSpec::Ref DAG");
    assert_eq!(
        eval_call(&mut ref_vm, "$encode_json:0:Json", vec![decoded_dag]),
        Ok(Value::Text(dag_json.into()))
    );
    // Reject OOB and cyclic TypeSpec::Ref at WIR decode time.
    let oob_wir = encode_program(&Program {
        value_profile: ValueProfile::Bounded,
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![],
        style_params: vec![],
        type_table: vec![TypeSpec::List(Box::new(TypeSpec::Ref(99)))],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    });
    assert!(decode_program(&oob_wir).is_err());
    let cyclic_wir = encode_program(&Program {
        value_profile: ValueProfile::Bounded,
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![],
        style_params: vec![],
        type_table: vec![TypeSpec::Ref(0)],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    });
    assert!(decode_program(&cyclic_wir).is_err());

    // 12. Round 5 P2 #2: Separate typed-value vs. serialized-JSON node budgets allow
    //     6,000 optional unit-union values (18,007 typed nodes, 18,007 JSON nodes) to
    //     decode and re-encode identically.
    let opt_unit_union = TypeSpec::Option(Box::new(TypeSpec::Union(vec![(
        "Unit".to_owned(),
        TypeSpec::Null,
    )])));
    let nested_opt_unions = TypeSpec::List(Box::new(TypeSpec::List(Box::new(opt_unit_union))));
    let mut opt_union_vm = make_vm(ValueProfile::Bounded, vec![nested_opt_unions], vec![]);
    let opt_6k_val = make_batch(6, 1000);
    let opt_6k_json = eval_call(&mut opt_union_vm, "$encode_json:0:Json", vec![opt_6k_val])
        .expect("encode 6k optional unit unions");
    let Value::Text(opt_6k_str) = opt_6k_json else {
        panic!("expected encoded JSON text for 6k optional unit unions, got {opt_6k_json:?}");
    };
    let opt_6k_dec = eval_call(
        &mut opt_union_vm,
        "$decode_json:0",
        vec![Value::Text(opt_6k_str.clone())],
    )
    .expect("decode 6k optional unit unions");
    assert_eq!(
        eval_call(&mut opt_union_vm, "$encode_json:0:Json", vec![opt_6k_dec]),
        Ok(Value::Text(opt_6k_str))
    );

    // 13. Round 5 P2 #3: ECMA-262 round-half-to-even tie-breaking on equidistant midpoints.
    let mut num_vm = make_vm(ValueProfile::Bounded, vec![TypeSpec::Number], vec![]);
    for (num_src, expected) in [
        ("1000000000000000.25", "1000000000000000.2"),
        ("-1000000000000000.25", "-1000000000000000.2"),
        ("1000000000000000.75", "1000000000000000.8"),
    ] {
        let num: f64 = num_src.parse().unwrap();
        assert_eq!(
            eval_call(&mut num_vm, "$try_text", vec![Value::Num(num)]),
            Ok(Value::Text(expected.to_owned()))
        );
        assert_eq!(
            eval_call(&mut num_vm, "$encode_json:0:Json", vec![Value::Num(num)]),
            Ok(Value::Text(expected.to_owned()))
        );
    }

    // 14. Round 5 P2 #4: UTC formatting window [1900, 2101) & format_relative_day/elapsed/plural.
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "format_time",
            vec![
                Value::Text("2101-01-01T00:00:00.000Z".into()),
                Value::Text("utc".into()),
                Value::Text("h24".into()),
            ]
        ),
        Err("invalid_input".to_owned())
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "format_time",
            vec![
                Value::Text("1899-12-31T23:59:59.000Z".into()),
                Value::Text("utc".into()),
                Value::Text("h24".into()),
            ]
        ),
        Err("invalid_input".to_owned())
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "format_relative_day",
            vec![
                Value::Text("2025-06-15T12:00:00.000Z".into()),
                Value::Text("2025-06-15T12:00:00.000Z".into()),
                Value::Text("utc".into()),
            ]
        ),
        Ok(Value::Text("today".into()))
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "format_relative_day",
            vec![
                Value::Text("2025-06-14T12:00:00.000Z".into()),
                Value::Text("2025-06-15T12:00:00.000Z".into()),
                Value::Text("utc".into()),
            ]
        ),
        Ok(Value::Text("yesterday".into()))
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "format_relative_day",
            vec![
                Value::Text("2025-06-16T12:00:00.000Z".into()),
                Value::Text("2025-06-15T12:00:00.000Z".into()),
                Value::Text("utc".into()),
            ]
        ),
        Ok(Value::Text("tomorrow".into()))
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "format_elapsed",
            vec![
                Value::Text("2025-06-15T12:05:00.000Z".into()),
                Value::Text("2025-06-15T12:00:00.000Z".into()),
                Value::Text("long".into()),
            ]
        ),
        Ok(Value::Text("in 5 minutes".into()))
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "plural",
            vec![
                Value::Text("1".into()),
                Value::Text("item".into()),
                Value::Text("items".into()),
            ]
        ),
        Ok(Value::Text("item".into()))
    );
    assert_eq!(
        eval_call(
            &mut tz_vm,
            "plural",
            vec![
                Value::Text("2".into()),
                Value::Text("item".into()),
                Value::Text("items".into()),
            ]
        ),
        Ok(Value::Text("items".into()))
    );

    // 15. Round 6 P2 #2: Public table-aware JSON/value validation APIs resolve TypeSpec::Ref.
    let standalone_table = vec![
        TypeSpec::Record(vec![
            ("a".to_owned(), TypeSpec::Ref(1)),
            ("b".to_owned(), TypeSpec::Ref(1)),
        ]),
        TypeSpec::Record(vec![("leaf".to_owned(), TypeSpec::Text)]),
        TypeSpec::Union(vec![("Wrap".to_owned(), TypeSpec::Ref(0))]),
    ];
    let parsed_standalone = actor_wasm_runtime::value::parse_and_validate_json_with_types(
        dag_json,
        &TypeSpec::Ref(0),
        &[],
        &standalone_table,
    )
    .expect("parse_and_validate_json_with_types resolves shared TypeSpec::Ref");
    assert_eq!(
        actor_wasm_runtime::value::validate_value_with_types(
            &parsed_standalone,
            &TypeSpec::Ref(0),
            &[],
            &standalone_table,
        ),
        Ok(parsed_standalone.clone())
    );
    let tagged_standalone = actor_wasm_runtime::value::parse_and_validate_tagged_json_with_types(
        "Wrap",
        dag_json,
        &TypeSpec::Ref(2),
        &[],
        &standalone_table,
    )
    .expect("parse_and_validate_tagged_json_with_types resolves shared TypeSpec::Ref");
    assert_eq!(
        tagged_standalone,
        Value::variant("Wrap".to_owned(), parsed_standalone)
    );

    // 16. Round 6 P3 #3: Indirect recursive schemas rejected at decode time, and 32 vs 33
    //     consecutive TypeSpec::Ref hops agree identically between decoder and runtime.
    let indirect_list_cycle = encode_program(&Program {
        value_profile: ValueProfile::Bounded,
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![],
        style_params: vec![],
        type_table: vec![TypeSpec::List(Box::new(TypeSpec::Ref(0)))],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    });
    assert!(decode_program(&indirect_list_cycle).is_err());

    let indirect_record_cycle = encode_program(&Program {
        value_profile: ValueProfile::Bounded,
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![],
        style_params: vec![],
        type_table: vec![
            TypeSpec::Record(vec![(
                "next".to_owned(),
                TypeSpec::Option(Box::new(TypeSpec::Ref(1))),
            )]),
            TypeSpec::Record(vec![("back".to_owned(), TypeSpec::Ref(0))]),
        ],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    });
    assert!(decode_program(&indirect_record_cycle).is_err());

    // Chain of exactly 32 consecutive Ref hops (0 -> 1 -> ... -> 31 -> 32(Text)): accepted by BOTH.
    let mut chain_32: Vec<TypeSpec> = (1..=32).map(TypeSpec::Ref).collect();
    chain_32.push(TypeSpec::Text);
    let wir_32 = encode_program(&Program {
        value_profile: ValueProfile::Bounded,
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![],
        style_params: vec![],
        type_table: chain_32.clone(),
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    });
    assert!(decode_program(&wir_32).is_ok());
    assert_eq!(
        actor_wasm_runtime::value::parse_and_validate_json_with_types(
            r#""ok""#,
            &chain_32[0],
            &[],
            &chain_32,
        ),
        Ok(Value::Text("ok".to_owned()))
    );

    // Chain of 33 consecutive Ref hops (0 -> 1 -> ... -> 32 -> 33(Text)): rejected by BOTH.
    let mut chain_33: Vec<TypeSpec> = (1..=33).map(TypeSpec::Ref).collect();
    chain_33.push(TypeSpec::Text);
    let wir_33 = encode_program(&Program {
        value_profile: ValueProfile::Bounded,
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![],
        style_params: vec![],
        type_table: chain_33.clone(),
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    });
    assert!(decode_program(&wir_33).is_err());
    assert!(
        actor_wasm_runtime::value::parse_and_validate_json_with_types(
            r#""ok""#,
            &chain_33[0],
            &[],
            &chain_33,
        )
        .is_err()
    );

    // 17. Round 7 P3 #2: TypeSpec::Ref validation must be strictly independent of
    //     `type_table` entry ordering, even for deep acyclic chains (> MAX_AST_DEPTH = 128).
    let depth = 160u32;
    let mut forward_chain: Vec<TypeSpec> = (1..=depth)
        .map(|next| TypeSpec::List(Box::new(TypeSpec::Ref(next))))
        .collect();
    forward_chain.push(TypeSpec::Text);

    let mut reverse_chain: Vec<TypeSpec> = Vec::with_capacity((depth + 1) as usize);
    reverse_chain.push(TypeSpec::Text);
    for prev in 0..depth {
        reverse_chain.push(TypeSpec::List(Box::new(TypeSpec::Ref(prev))));
    }

    for (label, table, root_idx) in [
        ("forward", &forward_chain, 0u32),
        ("reverse", &reverse_chain, depth),
    ] {
        let wir = encode_program(&Program {
            value_profile: ValueProfile::Bounded,
            scalars: vec![],
            operations: vec![actor_wasm_runtime::ir_bin::OperationSpec {
                name: "q".to_owned(),
                kind: 0,
                invalidates: vec![],
                output_type: Some(TypeSpec::Ref(root_idx)),
                item_type: None,
            }],
            data_stores: vec![],
            functions: vec![],
            actors: vec![],
            style_params: vec![],
            type_table: table.clone(),
            zone_tables: vec![],
            capabilities: vec![],
            store_field_types: vec![],
        });
        assert!(
            decode_program(&wir).is_ok(),
            "deep acyclic type_table must decode in {label} order"
        );
        let parsed = actor_wasm_runtime::value::parse_and_validate_json_with_types(
            "[]",
            &TypeSpec::Ref(root_idx),
            &[],
            table,
        )
        .unwrap_or_else(|e| panic!("public JSON validator failed in {label} order: {e}"));
        assert_eq!(parsed, Value::List(vec![].into()));
        assert_eq!(
            actor_wasm_runtime::value::validate_value_with_types(
                &parsed,
                &TypeSpec::Ref(root_idx),
                &[],
                table,
            ),
            Ok(Value::List(vec![].into()))
        );
    }

    // A cycle of length > MAX_AST_DEPTH must still be rejected in both table orders.
    let mut forward_cycle = forward_chain;
    forward_cycle[depth as usize] = TypeSpec::List(Box::new(TypeSpec::Ref(0)));
    let mut reverse_cycle = reverse_chain;
    reverse_cycle[0] = TypeSpec::List(Box::new(TypeSpec::Ref(depth)));
    for (label, table) in [("forward", forward_cycle), ("reverse", reverse_cycle)] {
        let wir = encode_program(&Program {
            value_profile: ValueProfile::Bounded,
            scalars: vec![],
            operations: vec![],
            data_stores: vec![],
            functions: vec![],
            actors: vec![],
            style_params: vec![],
            type_table: table,
            zone_tables: vec![],
            capabilities: vec![],
            store_field_types: vec![],
        });
        assert!(
            decode_program(&wir).is_err(),
            "deep cyclic type_table must be rejected in {label} order"
        );
    }
}
