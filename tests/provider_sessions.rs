use wodget::providers::neutral::session::{Snapshot, Status};

fn active() -> Snapshot {
    Snapshot {
        principal: "synthetic-alice".into(),
        tenant: Some("synthetic-team".into()),
        generation: "generation-1".into(),
        status: Status::Active,
    }
}

#[test]
fn session_continuity_requires_exact_active_identity_and_generation() {
    let before = active();
    assert!(before.continues(&before));
    for next in [
        Snapshot {
            principal: "synthetic-bob".into(),
            ..before.clone()
        },
        Snapshot {
            tenant: None,
            ..before.clone()
        },
        Snapshot {
            generation: "generation-2".into(),
            ..before.clone()
        },
        Snapshot {
            status: Status::Paused,
            ..before.clone()
        },
        Snapshot {
            status: Status::Retired,
            ..before.clone()
        },
    ] {
        assert!(!before.continues(&next));
        assert!(!next.continues(&before));
    }
}

#[test]
fn session_identity_is_bounded_scalar_text_without_controls() {
    for invalid in [
        "".into(),
        "\0".into(),
        "\u{85}".into(),
        "x".repeat(4097),
        "😀".repeat(1025),
    ] {
        assert!(
            Snapshot {
                generation: invalid,
                ..active()
            }
            .validate()
            .is_err()
        );
    }
    assert!(
        Snapshot {
            generation: "😀".repeat(1024),
            ..active()
        }
        .validate()
        .is_ok()
    );
    let mut raw = serde_json::to_value(active()).unwrap();
    raw.as_object_mut().unwrap().remove("tenant");
    assert!(serde_json::from_value::<Snapshot>(raw.clone()).is_err());
    raw["tenant"] = serde_json::Value::Null;
    assert!(
        serde_json::from_value::<Snapshot>(raw.clone())
            .unwrap()
            .tenant
            .is_none()
    );
    raw["credential"] = "not-admitted".into();
    assert!(serde_json::from_value::<Snapshot>(raw).is_err());
}
