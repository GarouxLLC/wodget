use serde_json::{Value, json};
use wodget::{check::Policy, values::Scalar};
pub const SOURCE: &str = include_str!("../../examples/p1-values.wodget");
pub fn policy() -> Policy {
    serde_json::from_str(include_str!("../../examples/p1-values-policy.json")).unwrap()
}
pub fn cases() -> Vec<Value> {
    let mut cases = vec![];
    let mut add = |scalar: Scalar, input: &str, expected: Option<&str>| {
        cases.push(json!({"scalar":scalar,"input":input,"expected":expected}))
    };
    let money = Scalar::Decimal {
        precision: 18,
        scale: 2,
    };
    for (s, e) in [
        ("9999999999999999.99", Some("9999999999999999.99")),
        ("10000000000000000.00", None),
        ("-0.00", Some("0.00")),
        ("01.00", None),
        ("1.1", None),
        ("1e2", None),
        ("+1.00", None),
        ("-0.01", Some("-0.01")),
        ("1.000", None),
    ] {
        add(money.clone(), s, e);
    }
    let int = Scalar::Integer {
        bits: 64,
        signed: true,
    };
    add(
        Scalar::Decimal {
            precision: 38,
            scale: 1,
        },
        "-17014118346046923173168730371588410572.8",
        None,
    );
    for (s, e) in [
        ("9007199254740993", Some("9007199254740993")),
        ("9223372036854775807", Some("9223372036854775807")),
        ("-9223372036854775808", Some("-9223372036854775808")),
        ("9223372036854775808", None),
        ("-0", Some("0")),
        ("01", None),
        ("1.0", None),
        ("1e3", None),
    ] {
        add(int.clone(), s, e);
    }
    for (s, e) in [
        ("18446744073709551615", Some("18446744073709551615")),
        ("18446744073709551616", None),
        ("-1", None),
    ] {
        add(
            Scalar::Integer {
                bits: 64,
                signed: false,
            },
            s,
            e,
        );
    }
    for (s, e) in [
        ("2024-02-29", Some("2024-02-29")),
        ("2023-02-29", None),
        ("1900-02-29", None),
        ("2000-02-29", Some("2000-02-29")),
        ("0000-01-01", None),
        ("2026-13-01", None),
    ] {
        add(Scalar::Date, s, e);
    }
    for (s, e) in [
        (
            "2026-01-02T05:04:05+02:00",
            Some("2026-01-02T03:04:05.000Z"),
        ),
        ("2026-01-02T03:04:05.12Z", Some("2026-01-02T03:04:05.120Z")),
        (
            "2026-01-02T03:04:05.1234Z",
            Some("2026-01-02T03:04:05.1234Z"),
        ),
        (
            "2026-01-02T05:04:05.123456789+02:00",
            Some("2026-01-02T03:04:05.123456789Z"),
        ),
        ("2026-01-02T03:04:05.1234567890Z", None),
        (
            "2026-01-02T03:04:05.000100Z",
            Some("2026-01-02T03:04:05.0001Z"),
        ),
        ("2026-02-30T00:00:00Z", None),
        ("2026-01-01T24:00:00Z", None),
        ("2026-01-01T00:00:60Z", None),
        ("0001-01-01T00:00:00+00:01", None),
        ("9999-12-31T23:59:59-00:01", None),
        ("2026-01-01T00:00:00+24:00", None),
    ] {
        add(Scalar::Instant, s, e);
    }
    for (s, e) in [
        ("😀", Some("😀")),
        ("😀a", None),
        ("éé", Some("éé")),
        ("abc", None),
    ] {
        add(
            Scalar::Text {
                max_utf8_bytes: 4,
                max_utf16_units: Some(2),
            },
            s,
            e,
        );
    }
    add(
        Scalar::Uuid,
        "ABCDEFAB-1234-5678-90AB-ABCDEFABCDEF",
        Some("abcdefab-1234-5678-90ab-abcdefabcdef"),
    );
    add(Scalar::Uuid, "not-an-id", None);
    add(
        Scalar::Enum {
            values: vec!["new".into(), "lost".into()],
        },
        "new",
        Some("new"),
    );
    add(
        Scalar::Enum {
            values: vec!["new".into(), "lost".into()],
        },
        "Synthetic",
        None,
    );
    cases
}
