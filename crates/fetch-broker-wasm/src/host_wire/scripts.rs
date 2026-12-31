//! Bind browser script observations to this held mount. No DOM or JSON policy
//! resides in the replay callback. Only validated rows can seed recovery.
use super::*;
use crate::transport::JsonVal as Json;
use std::collections::BTreeSet;

fn put(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend((bytes.len() as u32).to_le_bytes());
    out.extend(bytes);
}

fn refuse(out: &mut Vec<u8>, reason: &str) -> u16 {
    out.push(0);
    put(out, reason.as_bytes());
    REJECT
}

/// JS retains the control values. Return the ordered indices to supersede
/// and the input/change bits carried forward for this very control.
pub(super) fn edit_order(mut r: Reader<'_>, out: &mut Vec<u8>) -> Result<u16, i32> {
    let cid = r.text()?;
    let group = r.text()?;
    let scope = r.text()?;
    let mut flags = r.byte()?;
    let count = r.u32()?;
    if count > 1024 {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    let mut removed = Vec::new();
    for i in 0..count {
        let old = r.text()?;
        let name = r.text()?;
        let form = r.text()?;
        let bits = r.byte()?;
        if !cid.is_empty() && old == cid {
            flags |= bits;
            removed.push(i);
        } else if !group.is_empty() && name == group && scope == form {
            removed.push(i);
        }
    }
    r.end()?;
    if flags > 3 {
        return Err(ERR_PROTOCOL);
    }
    out.push(flags);
    out.extend((removed.len() as u32).to_le_bytes());
    for index in removed {
        out.extend(index.to_le_bytes())
    }
    Ok(WORK)
}

pub(super) fn index(
    session: &HostSession,
    mut r: Reader<'_>,
    out: &mut Vec<u8>,
) -> Result<u16, i32> {
    let prefix = r.text()?;
    let app = r.byte()? != 0;
    let mut other = BTreeSet::new();
    for _ in 0..r.u32()? {
        other.insert(r.text()?);
    }
    let mut seen = BTreeSet::new();
    let mut matches = Vec::new();
    for i in 0..r.u32()? {
        let explicit = r.byte()? != 0;
        let attr = r.text()?;
        let tag = r.text()?;
        if (explicit && attr != prefix) || (!explicit && !prefix.is_empty() && tag != prefix) {
            continue;
        }
        let digits = tag
            .strip_prefix('a')
            .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()));
        let Some(id) = digits.filter(|s| s.len() == 1 || !s.starts_with('0')) else {
            if !session.strict
                || (!explicit
                    && prefix.is_empty()
                    && !matches!(tag, "" | "true")
                    && digits.is_none()
                    && other.contains(tag))
            {
                continue;
            }
            let why = if digits.is_some() {
                "non-canonical per-actor replay tag"
            } else if tag == prefix || prefix.is_empty() && tag == "true" {
                "unexpected non-per-actor replay script"
            } else {
                "unknown replay tag"
            };
            return Ok(refuse(out, why));
        };
        if attr != prefix && (session.strict || !app) {
            continue;
        }
        let Some(actor) = id
            .parse::<u32>()
            .ok()
            .filter(|a| session.binding(*a).is_some())
        else {
            if session.strict {
                return Ok(refuse(out, "out-of-range per-actor replay script"));
            }
            continue;
        };
        if session.strict && !seen.insert(actor) {
            return Ok(refuse(out, "duplicate per-actor replay envelope"));
        }
        matches.push((actor, i));
    }
    r.end()?;
    out.extend((matches.len() as u32).to_le_bytes());
    for (actor, i) in matches {
        out.extend(actor.to_le_bytes());
        out.extend(i.to_le_bytes());
    }
    Ok(WORK)
}

#[derive(Debug)]
struct Invalid(&'static str, bool);
impl From<()> for Invalid {
    fn from(_: ()) -> Self {
        Self("invalid per-actor replay JSON", false)
    }
}
type Check<T = ()> = Result<T, Invalid>;
fn require(ok: bool, msg: &'static str) -> Check {
    if ok { Ok(()) } else { Err(Invalid(msg, false)) }
}
fn admit(ok: bool, msg: &'static str) -> Check {
    if ok { Ok(()) } else { Err(Invalid(msg, true)) }
}
fn keys(value: &Json<'_>, allowed: &[&str]) -> Check {
    let Json::Object(fields, _) = value else {
        return Err(Invalid("expected replay object", false));
    };
    require(
        fields
            .iter()
            .all(|(key, _)| allowed.contains(&key.as_str())),
        "unsupported field",
    )
}
fn positive(v: &Json<'_>) -> Option<u32> {
    v.uint().filter(|&n| n > 0)
}
fn field<'a>(row: &'a Json<'_>, key: &str) -> Check<&'a str> {
    row.get(key)
        .and_then(Json::text)
        .ok_or(Invalid("missing string field", false))
}
fn nonempty<'a>(row: &'a Json<'_>, key: &str) -> Check<&'a str> {
    let s = field(row, key)?;
    require(!s.is_empty(), "empty field")?;
    Ok(s)
}
fn effect(row: &Json<'_>, actor: u32, strict: bool) -> Check {
    if strict {
        keys(
            row,
            &[
                "effect_id",
                "actor",
                "op",
                "body",
                "kind",
                "variant",
                "payload",
                "code",
                "message",
            ],
        )?;
        nonempty(row, "op")?;
        field(row, "body")?;
        match field(row, "kind")? {
            "error" => {
                nonempty(row, "code")?;
                field(row, "message")?;
                require(
                    row.get("variant").is_none() && row.get("payload").is_none(),
                    "unexpected ok/tagged fields",
                )?;
            }
            kind @ ("ok" | "tagged") => {
                field(row, "payload")?;
                if kind == "tagged" {
                    nonempty(row, "variant")?;
                } else {
                    require(row.get("variant").is_none(), "unexpected variant")?;
                }
                require(
                    row.get("code").is_none() && row.get("message").is_none(),
                    "unexpected error fields",
                )?;
            }
            _ => return Err(Invalid("unsupported replay kind", false)),
        }
    }
    admit(
        !strict && row.get("actor").is_none()
            || row.get("actor").and_then(Json::uint) == Some(actor),
        "SSR_REPLAY_DENIED: actor mismatch",
    )?;
    admit(
        !strict && row.get("effect_id").is_none()
            || row.get("effect_id").and_then(positive).is_some(),
        "SSR_REPLAY_DENIED: invalid ID",
    )
}

#[derive(Default)]
struct Block {
    updates: Vec<u8>,
    entries: Vec<u8>,
    update_plan: Vec<u8>,
    entry_plan: Vec<u8>,
    counts: [u32; 2],
    snapshots: Vec<Vec<u8>>,
}
impl Block {
    fn seed(&mut self, store: &str, field: &str, seq: u32, value: &str) -> Check {
        require(self.snapshots.len() < MAX_DRAIN_ITEMS, "snapshot limit")?;
        let mut buf = Vec::new();
        put(&mut buf, store.as_bytes());
        put(&mut buf, field.as_bytes());
        buf.extend(seq.to_le_bytes());
        put(&mut buf, value.as_bytes());
        self.snapshots.push(buf);
        Ok(())
    }
    fn row(
        &mut self,
        row: Json<'_>,
        actor: u32,
        strict: bool,
        updates: bool,
        legacy: bool,
    ) -> Check {
        if !strict && !matches!(row, Json::Array(_) | Json::Object(..)) {
            return Ok(());
        }
        let store = row.get("kind").and_then(Json::text) == Some("store_update");
        let first = updates || legacy && store;
        let idx = usize::from(!first);
        admit(
            self.counts[0] + self.counts[1] < MAX_REPLAY_STEPS as u32,
            "SSR_REPLAY_DENIED: step limit",
        )?;
        self.counts[idx] += 1;
        if updates || store {
            if strict {
                keys(
                    &row,
                    &[
                        "kind",
                        "store",
                        "field",
                        "relay_seq",
                        "value_json",
                        "tx_id",
                        "relay_batch",
                    ],
                )?;
                require(store, "invalid store_update kind")?;
                nonempty(&row, "store")?;
                nonempty(&row, "field")?;
                for key in ["tx_id", "relay_batch"] {
                    require(
                        row.get(key).is_none_or(|v| positive(v).is_some()),
                        "invalid transaction identity",
                    )?;
                }
            }
            let seq = row
                .get("relay_seq")
                .and_then(positive)
                .ok_or(Invalid("invalid relay_seq", false))?;
            let value = field(&row, "value_json")?;
            if strict {
                Json::parse(value).map_err(|_| Invalid("malformed value_json", false))?;
            }
            self.seed(field(&row, "store")?, field(&row, "field")?, seq, value)?;
            let plan = if first {
                &mut self.update_plan
            } else {
                &mut self.entry_plan
            };
            plan.push(1);
            plan.extend(
                row.get("relay_batch")
                    .and_then(loose_uint)
                    .unwrap_or_default()
                    .to_le_bytes(),
            );
            if strict {
                plan.extend(
                    row.get("tx_id")
                        .and_then(positive)
                        .unwrap_or_default()
                        .to_le_bytes(),
                );
            }
        } else {
            effect(&row, actor, strict)?;
            self.entry_plan.push(0);
        }
        let list = if first {
            &mut self.updates
        } else {
            &mut self.entries
        };
        put(list, row.raw_slice().ok_or(())?.as_bytes());
        Ok(())
    }
    fn script(&mut self, raw: &str, actor: u32, name: &str, strict: bool) -> Check {
        if raw.trim().is_empty() {
            return require(!strict, "empty per-actor replay script");
        }
        let doc = Json::parse(raw)?;
        let legacy = matches!(doc, Json::Array(_));
        if strict {
            keys(
                &doc,
                &[
                    "schema_version",
                    "actor_idx",
                    "actor_name",
                    "entries",
                    "store_updates",
                    "store_revisions",
                ],
            )?;
            require(
                doc.get("schema_version").and_then(Json::uint) == Some(1),
                "unsupported per-actor replay schema_version",
            )?;
            require(
                doc.get("actor_name").is_none_or(|v| v.text() == Some(name)),
                "per-actor replay actor_name mismatch",
            )?;
        }
        require(
            !strict && doc.get("actor_idx").is_none()
                || doc.get("actor_idx").and_then(Json::uint) == Some(actor),
            "per-actor replay actor_idx mismatch",
        )?;
        if let Some(items @ Json::Array(_)) = doc.get("store_updates") {
            items.each(|row| self.row(row, actor, strict, true, false))?;
        } else {
            require(!strict, "missing store_updates array")?;
        }
        if let Some(Json::Object(fields, _)) = doc.get("store_revisions") {
            let mut seen = BTreeSet::new();
            for (key, v) in fields.iter().rev() {
                if !seen.insert(key) {
                    continue;
                }
                if strict {
                    require(
                        key.contains('.')
                            && key.encode_utf16().count() >= 3
                            && positive(v).is_some(),
                        "invalid store_revisions entry",
                    )?;
                }
                if let Some(seq) = loose_uint(v).filter(|n| *n > 0) {
                    self.seed("", key, seq, "")?;
                }
            }
        } else {
            require(!strict, "missing store_revisions object")?;
        }
        if let Some(items @ Json::Array(_)) = if legacy {
            Some(&doc)
        } else {
            doc.get("entries")
        } {
            items.each(|row| self.row(row, actor, strict, false, legacy))?;
        } else {
            require(!strict, "missing entries array")?;
        }
        Ok(())
    }
}
fn loose_uint(item: &Json<'_>) -> Option<u32> {
    match item {
        Json::String(s) => s.trim().parse().ok(),
        Json::Bool(b) => Some(u32::from(*b)),
        _ => item.uint(),
    }
}

pub(super) fn read(
    session: &HostSession,
    mut r: Reader<'_>,
    out: &mut Vec<u8>,
    relay: Option<(&mut Drain, &mut RelaySession)>,
) -> Result<u16, i32> {
    let owner = r.binding()?;
    if session.binding(owner.actor) != Some(owner) || session.pending() {
        return Ok(STALE);
    }
    let mut input = Reader(r.payload()?);
    let name = session
        .actor_names
        .get(owner.actor as usize)
        .ok_or(ERR_PROTOCOL)?;
    let n = input.u32()?;
    if session.strict && n > 1 {
        return Ok(refuse(out, "duplicate per-actor replay envelope"));
    }
    let mut block = Block::default();
    for _ in 0..n {
        if let Err(Invalid(reason, denied)) =
            block.script(input.text()?, owner.actor, name, session.strict)
        {
            out.push(u8::from(denied));
            put(out, reason.as_bytes());
            return Ok(REJECT);
        }
    }
    input.end()?;
    if !block.snapshots.is_empty() {
        let (drain, router) = relay.ok_or(ERR_PROTOCOL)?;
        for seed in block.snapshots {
            drain.seed(router, owner.actor as usize, &seed)?;
        }
    }
    let [first, second] = block.counts;
    let size = 8 + block.update_plan.len() + block.entry_plan.len();
    out.extend((size as u32).to_le_bytes());
    out.extend(first.to_le_bytes());
    out.extend(block.update_plan);
    out.extend(second.to_le_bytes());
    out.extend(block.entry_plan);
    out.extend((first + second).to_le_bytes());
    out.extend(block.updates);
    out.extend(block.entries);
    Ok(WORK)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supersede_only_the_control_or_its_scoped_group() {
        let mut request = Vec::new();
        let row = |out: &mut Vec<u8>, cid: &str, form: &str, flags| {
            for s in [cid, "group", form] {
                put(out, s.as_bytes())
            }
            out.push(flags)
        };
        row(&mut request, "a", "f", 1);
        request.extend(3u32.to_le_bytes());
        row(&mut request, "b", "f", 2);
        row(&mut request, "c", "other", 2);
        row(&mut request, "a", "f", 2);
        let mut out = Vec::new();
        assert_eq!(edit_order(Reader(&request), &mut out), Ok(WORK));
        assert_eq!(out, [3, 2, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0]);
    }

    #[test]
    fn reject_fractional_and_out_of_range_identities_without_rounding() {
        for (raw, n) in [
            ("1.00", 1),
            ("2e2", 200),
            ("30E-1", 3),
            ("-0", 0),
            ("4294967295", u32::MAX),
        ] {
            assert_eq!(Json::parse(raw).unwrap().uint(), Some(n));
        }
        for raw in [
            "-1",
            "1e-300",
            "0.5",
            "4294967296",
            "4294967295.000000001",
            "1e999999999",
        ] {
            assert_eq!(Json::parse(raw).unwrap().uint(), None);
        }
    }

    #[test]
    fn strict_schema_and_snapshot_order_precede_planning() {
        let doc = r#"{"schema_version":1,"actor_idx":0,"actor_name":"alpha",
            "store_updates":[{"kind":"store_update","store":"s","field":"f","relay_seq":1,"value_json":"null","relay_batch":5,"tx_id":6}],
            "store_revisions":{"s.f":2},
            "entries":[{"kind":"ok","actor":0,"effect_id":1,"op":"load","body":"","payload":"{}"}]}"#;
        let mut b = Block::default();
        b.script(doc, 0, "alpha", true).unwrap();
        assert_eq!(b.counts, [1, 1]);
        assert_eq!(b.snapshots.len(), 2);
        assert_eq!(b.update_plan, [1, 5, 0, 0, 0, 6, 0, 0, 0]);
        assert_eq!(b.entry_plan, [0]);
        for (from, to) in [
            ("alpha", "beta"),
            ("schema_version", "version"),
            ("null", "{"),
            ("s.f", "f"),
            ("relay_seq", "seq"),
            ("tx_id", "unknown"),
            ("ok", "tagged"),
            (r#""actor":0"#, r#""actor":1"#),
            (r#""effect_id":1"#, r#""effect_id":0"#),
            (r#""payload":"{}""#, r#""payload":"{}","message":"x""#),
        ] {
            assert!(
                Block::default()
                    .script(&doc.replace(from, to), 0, "alpha", true)
                    .is_err(),
                "{from}"
            );
        }
    }

    #[test]
    fn loose_legacy_arrays_partition_store_rows_without_changing_effect_order() {
        let mut b = Block::default();
        b.script(r#"[null,{"op":"a"},{"kind":"store_update","store":"s","field":"f","relay_seq":1,"value_json":"4"},{"op":"b"}]"#,0,"a",false).unwrap();
        assert_eq!(b.counts, [1, 2]);
        assert_eq!(b.entry_plan, [0, 0]);
        let mut rows = Reader(&b.entries);
        assert_eq!(rows.text().unwrap(), r#"{"op":"a"}"#);
        assert_eq!(rows.text().unwrap(), r#"{"op":"b"}"#);
        rows.end().unwrap();
    }
}
