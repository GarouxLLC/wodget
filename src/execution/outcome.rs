//! Deterministic classification of an unsuccessful host exchange. A successful,
//! validated domain reply is Returned, independently of its domain variant.
//! IO supplies evidence; cancellation is never evidence of rollback.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum Disposition {
    Failed,
    Unknown,
    Cancelled,
}
pub fn classify(mutation: bool, dispatched: bool, refused: bool, cancelled: bool) -> Disposition {
    use transfer_core::Disposition as Exchange;
    match transfer_core::classify(mutation, dispatched, refused, cancelled) {
        Exchange::Unknown => Disposition::Unknown,
        Exchange::Cancelled => Disposition::Cancelled,
        Exchange::Failed => Disposition::Failed,
    }
}
/// Runtime consumes the Rust decision table, not a second set of rules.
pub(crate) fn emit() -> String {
    let table: Vec<_> = (0..16)
        .map(|i| classify(i & 8 != 0, i & 4 != 0, i & 2 != 0, i & 1 != 0))
        .collect();
    format!(
        "const outcomeTable={};",
        serde_json::to_string(&table).unwrap()
    )
}
