//! Native event observation and capture during replay and confirmation.
use std::fmt::Write;

/// Generate narrow, positional writers. Fixed layouts allocate exactly one
/// byte array and one view per call. An event may be held during replay,
/// so the returned array must never alias the next event.
pub(super) fn writers() -> String {
    let mut out = String::new();
    macro_rules! emit {
        ($($tag:literal $kind:ident { $($field:ident : $wire:ident),+ })+) => {
            $( writer(&mut out, $tag, stringify!($kind),
                &[$((stringify!($field), stringify!($wire))),+]); )+
        };
    }
    wodget_dom_vocab::dom_event_payloads!(emit);
    out
}

fn writer(out: &mut String, tag: u8, name: &str, fields: &[(&str, &str)]) {
    let args = fields
        .iter()
        .map(|(field, _)| *field)
        .collect::<Vec<_>>()
        .join(",");
    let mut body = String::new();
    if fields
        .iter()
        .any(|(_, ty)| matches!(*ty, "str" | "optional_f64"))
    {
        for (field, ty) in fields {
            match *ty {
                "bool" => write!(
                    body,
                    include_str!("assets/events/boolean.mjs"),
                    field = field
                ),
                "optional_f64" => write!(
                    body,
                    include_str!("assets/events/optional.mjs"),
                    field = field
                ),
                "str" | "u8" | "u32" | "i32" | "f64" => write!(
                    body,
                    include_str!("assets/events/field.mjs"),
                    field = field,
                    ty = ty
                ),
                _ => unreachable!("unknown native event field"),
            }
            .unwrap();
        }
        write!(
            out,
            include_str!("assets/events/variable.mjs"),
            name = name,
            args = args,
            tag = tag,
            body = body
        )
        .unwrap();
        return;
    }
    // Byte zero is the actor DomEvent discriminant. The listener ID
    // occupies bytes 1..5 and the payload discriminant occupies byte 5.
    let mut pos = 6;
    for (field, ty) in fields {
        let (setter, width) = match *ty {
            "bool" | "u8" => ("setUint8", 1),
            "i32" => ("setInt32", 4),
            "u32" => ("setUint32", 4),
            "f64" => ("setFloat64", 8),
            _ => unreachable!("unknown fixed event field"),
        };
        write!(
            body,
            include_str!("assets/events/fixed_field.mjs"),
            setter = setter,
            pos = pos,
            field = field
        )
        .unwrap();
        pos += width;
    }
    write!(
        out,
        include_str!("assets/events/fixed.mjs"),
        name = name,
        args = args,
        pos = pos,
        tag = tag,
        body = body
    )
    .unwrap();
}

pub(super) const HYDRATION_EVENTS: &str = concat!(
    include_str!("assets/events/hydration_events.mjs"),
    include_str!("assets/events/release_views.mjs"),
    include_str!("assets/events/immediate_strict_events.mjs"),
);
pub(super) const STAGED_HYDRATION_EVENTS: &str = concat!(
    include_str!("assets/events/release_views.mjs"),
    include_str!("assets/staged_hydration/edits.mjs"),
);

pub(super) const CAPTURE: &str = concat!(
    include_str!("assets/events/capture.mjs"),
    include_str!("assets/events/immediate_event.mjs"),
);
pub(super) const STAGED_CAPTURE: &str = concat!(
    include_str!("assets/events/capture.mjs"),
    include_str!("assets/events/staged_event.mjs"),
);
