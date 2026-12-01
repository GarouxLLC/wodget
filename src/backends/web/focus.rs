//! Checked local focus-service signature. Effects live in focus_runtime.
use super::service_contracts as schema;
use crate::{Diagnostic, ast::*, providers::Binding, values::references::Kind};
use std::collections::BTreeMap;

pub(super) const STATUSES: &[&str] = &[
    "focused",
    "not_mounted",
    "not_focusable",
    "blocked_by_modal",
];

pub(super) fn admit(p: &Program, op: &Operation, binding: &Binding) -> Result<Binding, Diagnostic> {
    if !p.native_profile {
        return Err(Diagnostic::new(
            "UIX_PROFILE",
            "focus requires web-uix-1",
            1,
            1,
        ));
    }
    let input = BTreeMap::from([
        ("target".into(), Type::ElementRef(Kind::Focusable)),
        ("prevent_scroll".into(), Type::Bool),
    ]);
    if binding.transport != crate::providers::Transport::Host
        || binding.adapter.as_deref() != Some("focus")
        || !binding.path.is_empty()
        || binding.configuration.is_some()
        || op.kind != OperationKind::Mutation
        || schema::fields(p, &op.input) != Some(input)
        || !schema::result(p, &op.output, |ty| schema::enumeration(p, ty, STATUSES))
    {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "focus requires {target:element_ref<focusable>, prevent_scroll:bool} -> Ok(FocusStatus) | Error(ServiceError), with the closed UIX service enums and 512-byte message type",
            1,
            1,
        ));
    }
    Ok(binding.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Program, Binding) {
        let mut p = crate::parser::parse(r#"app "Focus" {
          type ResultCode=enum {values:["focused","not_mounted","not_focusable","blocked_by_modal"];};
          type ErrorCode=enum {values:["denied","unsupported","invalid_input","stale_owner","stale_handle","limit_exceeded","busy","io_failure","activation_required","unknown_completion"];};
          type Retry=enum {values:["never","explicit","reconcile"];};
          type Message=text {max_utf8_bytes:512;};
          record Problem {code:ErrorCode;retry:Retry;message:Message;}
          record Input {target:element_ref<focusable>;prevent_scroll:bool;}
          union Reply {Ok(ResultCode);Error(Problem);}
          capability focus_input mutation(Input)->Reply;
          actor main {view {<p>Pending</p>}}
        }"#).unwrap();
        p.native_profile = true;
        let b = Binding {
            transport: crate::providers::Transport::Host,
            adapter: Some("focus".into()),
            path: String::new(),
            configuration: None,
        };
        (p, b)
    }

    #[test]
    fn focus_accepts_only_the_closed_local_mutation_contract() {
        let (p, b) = fixture();
        assert!(admit(&p, &p.operations[0], &b).is_ok());
        let mut legacy = p.clone();
        legacy.native_profile = false;
        assert_eq!(
            admit(&legacy, &legacy.operations[0], &b).unwrap_err().code,
            "UIX_PROFILE"
        );
        for transport in [
            crate::providers::Transport::Json,
            crate::providers::Transport::Wire,
        ] {
            let mut binding = b.clone();
            binding.transport = transport;
            assert!(admit(&p, &p.operations[0], &binding).is_err());
        }
        for kind in [
            OperationKind::View,
            OperationKind::Query,
            OperationKind::Stream,
        ] {
            let mut op = p.operations[0].clone();
            op.kind = kind;
            assert!(admit(&p, &op, &b).is_err());
        }
        for ty in [
            Type::Text,
            Type::ElementRef(Kind::Element),
            Type::ElementRef(Kind::TextInput),
        ] {
            let mut bad = p.clone();
            bad.records
                .iter_mut()
                .find(|r| r.name == "Input")
                .unwrap()
                .fields[0]
                .ty = ty;
            assert!(admit(&bad, &bad.operations[0], &b).is_err());
        }
        let mut configured = b.clone();
        configured.configuration = Some(serde_json::json!({"selector":"body"}));
        assert!(admit(&p, &p.operations[0], &configured).is_err());
    }

    #[test]
    fn focus_rejects_widened_results_errors_and_unbounded_messages() {
        let (p, b) = fixture();
        for name in ["ResultCode", "ErrorCode", "Retry"] {
            let mut bad = p.clone();
            let crate::values::Scalar::Enum { values } = bad.scalars.get_mut(name).unwrap() else {
                unreachable!()
            };
            values.push("unknown".into());
            assert!(admit(&bad, &bad.operations[0], &b).is_err());
        }
        let mut bad = p.clone();
        bad.scalars.insert(
            "Message".into(),
            crate::values::Scalar::Text {
                max_utf8_bytes: 4096,
                max_utf16_units: None,
            },
        );
        assert!(admit(&bad, &bad.operations[0], &b).is_err());
        let mut bad = p.clone();
        bad.unions[0].variants.push(("Cancelled".into(), None));
        assert!(admit(&bad, &bad.operations[0], &b).is_err());
        let mut bad = p.clone();
        bad.records[0].fields[0].ty = Type::Text;
        assert!(admit(&bad, &bad.operations[0], &b).is_err());
    }
}
