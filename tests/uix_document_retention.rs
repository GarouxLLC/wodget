use wodget::values::documents::{self as doc, retention::*};

#[test]
fn document_text_is_immutable_shared_and_charged_without_widening_text() {
    for text in ["", "abc", "😀", "\0\u{8}\t\n\r\u{c}\\\"", "é"]
        .into_iter()
        .map(str::to_owned)
        .chain([
            "x".repeat(doc::MAX_SOURCE_BYTES),
            "\0".repeat(doc::MAX_SOURCE_BYTES),
        ])
    {
        let encoded = serde_json::to_string(&text).unwrap();
        let value = doc::DocText::decode(&encoded).unwrap();
        assert_eq!(value.as_str(), text);
        assert_eq!(
            value.accounting_bytes(),
            encoded.len().max(4 * text.encode_utf16().count())
        );
        let clone = value.clone();
        assert_eq!(value.as_str().as_ptr(), clone.as_str().as_ptr());
    }
    assert_eq!(
        doc::DocText::new(&"x".repeat(doc::MAX_SOURCE_BYTES + 1)),
        Err(doc::Error::LimitExceeded)
    );
    assert_eq!(
        doc::DocText::decode(r#""\ud800""#),
        Err(doc::Error::InvalidInput)
    );
}

fn admitted(ledger: &mut Ledger, actor: Actor, bytes: usize, kind: Kind) -> (Root, Backing) {
    let root = ledger.reserve(actor, bytes, kind).unwrap();
    let backing = ledger.admit(actor, root, bytes, kind).unwrap();
    (root, backing)
}

#[test]
fn roots_share_storage_and_replace_without_releasing_live_aliases() {
    let mut ledger = Ledger::new().unwrap();
    let actor = ledger.actor().unwrap();
    let (temporary, backing) = admitted(&mut ledger, actor, 100_000, Kind::Document);
    let state = ledger.retain(actor, &[backing, backing]).unwrap();
    let event = ledger.retain(actor, &[backing]).unwrap();
    assert_eq!(
        ledger.usage(actor).unwrap(),
        Usage {
            bytes: 100_000,
            documents: 1,
            roots: 3
        }
    );
    assert!(ledger.release(actor, temporary).unwrap().is_empty());
    assert!(ledger.replace(actor, state, &[backing]).unwrap().is_empty());
    assert!(ledger.release(actor, event).unwrap().is_empty());
    assert_eq!(ledger.replace(actor, state, &[]).unwrap(), vec![backing]);
    assert_eq!(ledger.session_bytes(), 0);
    assert_eq!(ledger.retain(actor, &[backing]), Err(Error::Retired));
    assert!(ledger.release(actor, state).unwrap().is_empty());
}

#[test]
fn ownership_and_session_generation_cannot_be_bypassed() {
    let mut first = Ledger::new().unwrap();
    let a = first.actor().unwrap();
    let b = first.actor().unwrap();
    let (root, value) = admitted(&mut first, a, 20, Kind::Text);
    assert_eq!(first.retain(b, &[value]), Err(Error::Owner));
    assert_eq!(first.release(b, root), Err(Error::Owner));
    let mut second = Ledger::new().unwrap();
    let c = second.actor().unwrap();
    let (other, _) = admitted(&mut second, c, 20, Kind::Text);
    assert_ne!(root, other);
    assert_eq!(second.retain(c, &[value]), Err(Error::Retired));
    assert_eq!(second.release(c, root), Err(Error::Retired));
    assert_eq!(first.retire(a).unwrap(), vec![value]);
    let replacement = first.actor().unwrap();
    assert_ne!(a, replacement);
    assert_eq!(first.retain(a, &[]), Err(Error::Retired));
    assert_eq!(first.retain(replacement, &[value]), Err(Error::Retired));
}

#[test]
fn reservations_count_before_admission_and_fail_atomically() {
    let mut ledger = Ledger::new().unwrap();
    let a = ledger.actor().unwrap();
    let (state, backing) = admitted(&mut ledger, a, ACTOR_BYTES - 1000, Kind::Document);
    assert_eq!(ledger.reserve(a, 1001, Kind::Text), Err(Error::Limit));
    let temporary = ledger.reserve(a, 1000, Kind::Text).unwrap();
    let before = ledger.usage(a).unwrap();
    assert_eq!(
        ledger.admit(a, temporary, 1001, Kind::Text),
        Err(Error::InvalidReservation)
    );
    assert_eq!(
        ledger.admit(a, temporary, 20, Kind::Document),
        Err(Error::InvalidReservation)
    );
    assert_eq!(ledger.usage(a).unwrap(), before);
    let text = ledger.admit(a, temporary, 100, Kind::Text).unwrap();
    assert_eq!(ledger.session_bytes(), ACTOR_BYTES - 900);
    assert_eq!(ledger.replace(a, state, &[text]).unwrap(), vec![backing]);
    assert_eq!(ledger.session_bytes(), 100);
    assert_eq!(
        ledger.admit(a, temporary, 0, Kind::Text),
        Err(Error::InvalidReservation)
    );
    ledger.release(a, temporary).unwrap();
    assert_eq!(ledger.release(a, state).unwrap(), vec![text]);
    assert_eq!(ledger.session_bytes(), 0);
}

#[test]
fn rejected_root_replacement_preserves_all_previous_values() {
    let mut ledger = Ledger::new().unwrap();
    let a = ledger.actor().unwrap();
    let b = ledger.actor().unwrap();
    let (root, value) = admitted(&mut ledger, a, 40, Kind::Document);
    let (_, foreign) = admitted(&mut ledger, b, 60, Kind::Document);
    let before = ledger.usage(a).unwrap();
    assert_eq!(
        ledger.replace(a, root, &[value, foreign]),
        Err(Error::Owner)
    );
    assert_eq!(
        ledger.replace(a, root, &vec![value; ROOT_ALIASES + 1]),
        Err(Error::Limit)
    );
    assert_eq!(ledger.usage(a).unwrap(), before);
    assert_eq!(ledger.release(a, root).unwrap(), vec![value]);
    assert_eq!(ledger.session_bytes(), 60);
}

#[test]
fn aggregate_limits_count_document_slots_and_text_bytes_across_actors() {
    let mut ledger = Ledger::new().unwrap();
    let a = ledger.actor().unwrap();
    let b = ledger.actor().unwrap();
    let c = ledger.actor().unwrap();
    let mut reservations = vec![];
    for _ in 0..ACTOR_DOCUMENTS {
        reservations.push(ledger.reserve(a, 1, Kind::Document).unwrap());
    }
    assert_eq!(ledger.reserve(a, 0, Kind::Document), Err(Error::Limit));
    let text = ledger
        .reserve(a, ACTOR_BYTES - ACTOR_DOCUMENTS, Kind::Text)
        .unwrap();
    ledger.reserve(b, ACTOR_BYTES, Kind::Text).unwrap();
    assert_eq!(ledger.session_bytes(), SESSION_BYTES);
    assert_eq!(ledger.reserve(c, 1, Kind::Text), Err(Error::Limit));
    ledger.release(a, text).unwrap();
    ledger.reserve(c, 100, Kind::Text).unwrap();
    ledger.retire(b).unwrap();
    assert_eq!(ledger.session_bytes(), ACTOR_DOCUMENTS + 100);
    ledger.retire(a).unwrap();
    ledger.retire(c).unwrap();
    assert_eq!(ledger.session_bytes(), 0);
}

#[test]
fn practical_many_root_aliases_and_document_clones_share_backing() {
    let document = doc::parse(
        "hello",
        doc::Format::Plain,
        doc::ParseOptions::default(),
        &doc::NoLinks,
    )
    .unwrap()
    .document;
    let clone = document.clone();
    assert_eq!(document.canonical().as_ptr(), clone.canonical().as_ptr());
    let mut ledger = Ledger::new().unwrap();
    let actor = ledger.actor().unwrap();
    let (initial, value) = admitted(
        &mut ledger,
        actor,
        document.accounting_bytes(),
        Kind::Document,
    );
    let roots: Vec<_> = (1..ACTOR_ROOTS)
        .map(|_| ledger.retain(actor, &[value]).unwrap())
        .collect();
    assert_eq!(ledger.retain(actor, &[value]), Err(Error::Limit));
    assert_eq!(
        ledger.usage(actor).unwrap().bytes,
        document.accounting_bytes()
    );
    for root in roots {
        assert!(ledger.release(actor, root).unwrap().is_empty());
    }
    assert_eq!(ledger.release(actor, initial).unwrap(), vec![value]);
}
