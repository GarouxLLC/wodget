use transfer_core::*;
use transfer_runtime::*;
use wodget::{language::transfer, parser};
const SOURCE: &str = include_str!("../../../docs/t2-selection.wodget.txt");
const POLICY: &str = include_str!("../../../docs/t2-selection.policy.json");
const PLAN: &str = include_str!("../../../docs/t2-selection.plan.json");

fn now() -> Clock {
    Clock {
        monotonic: 1,
        unix: None,
    }
}
fn finish(s: &mut Session, c: Caller, b: Batch) -> Delta {
    s.finish(c, now(), b.key, Frame::Accepted, b.count).unwrap()
}
fn setup(path: Path) -> (Session, Caller) {
    setup_with(
        path,
        SOURCE,
        include_str!("../../../docs/t2-selection.fixture.json"),
    )
}
fn setup_with(path: Path, source: &str, approval: &str) -> (Session, Caller) {
    let src = parser::parse(source).unwrap();
    let r = transfer::reviewed_program(&src, POLICY, PLAN, approval).unwrap();
    assert!(r.binding.network.is_empty() && r.binding.picker.unwrap().row_ids);
    let (pins, image) = Deployment {
        path,
        module: [1; 32],
        actor: 0,
        slots: vec!["main".into()],
    }
    .reviewed_image(&src, POLICY, PLAN, approval)
    .unwrap();
    assert_eq!(pins.ssr(&image).unwrap(), "<p>No files selected</p>");
    let (mut s, c) = Session::install(
        pins,
        &image,
        1,
        Scope {
            instance: 1,
            generation: 1,
            session: 2,
            policy_revision: 3,
            public_namespace: 4,
        },
    )
    .unwrap();
    let b = s.mount(c, now()).unwrap();
    let _ = finish(&mut s, c, b);
    (s, c)
}
fn offer(s: &mut Session, c: Caller, n: u64, sizes: &[u64]) -> Batch {
    let Some(Command::Open(t)) = s
        .choose(
            c,
            now(),
            Gesture {
                serial: n,
                trusted: true,
                active: true,
                adopted: true,
            },
        )
        .unwrap()
        .delta
        .command
    else {
        panic!()
    };
    let files = sizes
        .iter()
        .map(|size| Candidate {
            display_name: "same.txt",
            bytes: *size,
            media_type: "text/plain",
        })
        .collect::<Vec<_>>();
    s.turn(c, now(), Event::Picked(t, PickResult::Files(&files)))
        .unwrap()
        .batch
        .unwrap()
}
fn drain(s: &mut Session) -> usize {
    let mut count = 0;
    while let Some(turn) = s.poll(now()).unwrap() {
        let Some(Command::Dispose(f)) = turn.delta.command else {
            panic!()
        };
        let before = s.usage().held;
        s.acknowledge_cleanup(now(), Event::Dropped(f)).unwrap();
        assert_eq!(s.usage().held, before - 1);
        count += 1;
    }
    count
}
#[test]
fn ordered_rows_require_live_identity_and_exact_commit() {
    for path in [
        Path::WebSes,
        Path::WebStatic,
        Path::Shared,
        Path::Immediate,
        Path::Staged,
    ] {
        let (mut s, c) = setup(path);
        let b = offer(&mut s, c, 1, &[12, 13]);
        assert!(s.selected(c).unwrap().is_empty());
        let _ = finish(&mut s, c, b);
        let old = s.selected(c).unwrap();
        let id = old[1].selection_id.as_ref().unwrap();
        assert_ne!(old[0].selection_id, old[1].selection_id);
        assert!(s.remove(c, now(), "same.txt").is_err());
        assert!(s.turn(c, now(), Event::Begin("remove")).is_err());
        let frame = s.remove(c, now(), id).unwrap().batch.unwrap();
        assert_eq!(s.selected(c).unwrap(), old);
        let Some(Observation::Settling(t)) = finish(&mut s, c, frame).observation else {
            panic!()
        };
        let turn = s.turn(c, now(), Event::Resume(t)).unwrap();
        assert_eq!(turn.settled, Some(Outcome::Returned));
        let _ = finish(&mut s, c, turn.batch.unwrap());
        assert_eq!(s.text(c).unwrap(), "File removed");
        assert_eq!(s.selected(c).unwrap(), old[..1]);
        assert!(s.remove(c, now(), id).is_err());
        assert_eq!(drain(&mut s), 1);
        let b = offer(&mut s, c, 2, &[12]);
        let _ = finish(&mut s, c, b);
        assert!(
            s.remove(c, now(), old[0].selection_id.as_ref().unwrap())
                .is_err()
        );
        assert_eq!(drain(&mut s), 1);
        s.close();
        assert_eq!(drain(&mut s), 1);
        assert_eq!(s.usage().bytes, 0);
    }
}
#[test]
fn exact_and_over_limits_preserve_previous_set() {
    let (mut s, c) = setup(Path::Immediate);
    let b = offer(&mut s, c, 1, &[65536]);
    let _ = finish(&mut s, c, b);
    let old = s.selected(c).unwrap();
    for (i, sizes) in [&[0][..], &[65537], &[65536, 1], &[1, 1, 1, 1], &[]]
        .into_iter()
        .enumerate()
    {
        let b = offer(&mut s, c, i as u64 + 2, sizes);
        let _ = finish(&mut s, c, b);
        assert_eq!(s.selected(c).unwrap(), old);
        assert_eq!(s.usage().bytes, 65536);
    }
    let b = offer(&mut s, c, 7, &[65536]);
    assert_eq!(s.usage().bytes, 131072);
    let _ = s.finish(c, now(), b.key, Frame::Rejected, 0).unwrap();
    assert_eq!(drain(&mut s), 1);
    assert_eq!(s.selected(c).unwrap(), old);
    let b = offer(&mut s, c, 8, &[65536]);
    let _ = finish(&mut s, c, b);
    assert_eq!(drain(&mut s), 1);
    assert_ne!(s.selected(c).unwrap(), old);
}
#[test]
fn metadata_is_a_bounded_basename() {
    assert_eq!(
        display_name("C:\\private\\folder/file\u{0000}\u{202e}.txt"),
        "file.txt"
    );
    assert_eq!(display_name("<b>literal</b>"), "b>");
    assert_eq!(display_name("  <note>.txt "), "<note>.txt");
    for bad in ["../..", "   ", "\n", &"λ".repeat(128)] {
        assert_eq!(display_name(bad), "Selected file");
    }
    assert_eq!(display_name(&"a".repeat(255)).len(), 255);
}
#[test]
fn explicit_selection_schema_only() {
    let p = parser::parse(SOURCE).unwrap();
    for wrong in [
        POLICY.replace("\"size\": \"number\"", "\"size\": \"text\""),
        POLICY.replace("\"multiple\": true", "\"multiple\": false"),
        POLICY.replace("\"selection_id\": \"text\"", "\"path\": \"text\""),
    ] {
        assert!(transfer::requirements(&p, &wrong, PLAN).is_err());
    }
}

#[test]
fn release_cannot_redirect_a_click_to_the_other_row() {
    // Even a separately admitted program that selects the wrong file
    // cannot use the release authority for the clicked row on another.
    let source = SOURCE.replace("row.selection_id==id", "row.selection_id!=id");
    let src = parser::parse(&source).unwrap();
    let requirements = transfer::requirements(&src, POLICY, PLAN).unwrap();
    let fixture = serde_json::to_string(&requirements).unwrap();
    let (mut s, c) = setup_with(Path::WebStatic, &source, &fixture);
    let b = offer(&mut s, c, 1, &[12, 13]);
    let _ = finish(&mut s, c, b);
    let rows = s.selected(c).unwrap();
    let turn = s
        .remove(c, now(), rows[0].selection_id.as_ref().unwrap())
        .unwrap();
    assert!(turn.batch.is_none());
    assert_eq!(s.selected(c).unwrap(), rows);
    assert_eq!(s.usage().held, 2);
}
#[test]
fn simulation_and_native_images_are_not_interchangeable() {
    let src = parser::parse(SOURCE).unwrap();
    let approval = include_str!("../../../docs/t2-selection.fixture.json");
    let deployment = || Deployment {
        path: Path::WebStatic,
        module: [1; 32],
        actor: 0,
        slots: vec!["main".into()],
    };
    let (native, image) = deployment()
        .reviewed_image(&src, POLICY, PLAN, approval)
        .unwrap();
    let (sim, simulated) = deployment()
        .reviewed_simulation(&src, POLICY, PLAN, approval)
        .unwrap();
    assert_ne!(native.program, sim.program);
    assert!(native.ssr(&simulated).is_err());
    assert!(sim.ssr(&image).is_err());
}

fn variant(source: &str) -> (Session, Caller) {
    let ast = parser::parse(source).unwrap();
    let fixture =
        serde_json::to_string(&transfer::requirements(&ast, POLICY, PLAN).unwrap()).unwrap();
    setup_with(Path::WebStatic, source, &fixture)
}
fn gesture(serial: u64) -> Gesture {
    Gesture {
        serial,
        trusted: true,
        active: true,
        adopted: true,
    }
}

#[test]
fn repeated_release_site_cannot_hide_behind_the_same_permission() {
    let source = SOURCE.replace(
        "set rows=filter",
        r#"match(find(rows, r=>r.selection_id!=id)) {
        None=>{ set message="No other file"; }
        Some(other)=>{
            await settled second=release_note(other.file);
            match(second) {
                Returned(ok)=>{set message="Removed";}
                Failed(e)=>{set message="Failed";}
                Cancelled=>{set message="Cancelled";}
                Unknown(receipt2)=>{set message="Check";}
            }
        }
    }
    set rows=filter"#,
    );
    let ast = parser::parse(&source).unwrap();
    let approval = include_str!("../../../docs/t2-selection.fixture.json");
    // The operation set alone is identical. The executable subset must
    // reject the second invocation, even under this matching report.
    transfer::reviewed_program(&ast, POLICY, PLAN, approval).unwrap();
    let d = Deployment {
        path: Path::WebStatic,
        module: [1; 32],
        actor: 0,
        slots: vec!["main".into()],
    };
    let error = d
        .reviewed_image(&ast, POLICY, PLAN, approval)
        .err()
        .unwrap();
    assert_eq!(error.code, "TRANSFER_PAIRING");
}

#[test]
fn static_dynamic_and_keyed_guards_apply_to_actual_invocations() {
    for flag in [r#""true""#, "{true}"] {
        let (mut s, c) = variant(&SOURCE.replace(
            " activate:click",
            &format!(" disabled={flag} activate:click"),
        ));
        assert!(matches!(s.choose(c, now(), gesture(1)), Err(Error::Busy)));
        let (mut s, c) = variant(&SOURCE.replace(
            " on:click={remove",
            &format!(" disabled={flag} on:click={{remove"),
        ));
        let b = offer(&mut s, c, 1, &[4]);
        let _ = finish(&mut s, c, b);
        let row = s.selected(c).unwrap().pop().unwrap();
        assert!(!row.remove_enabled);
        assert!(matches!(
            s.remove(c, now(), &row.selection_id.unwrap()),
            Err(Error::Busy)
        ));
        assert_eq!(s.usage().held, 1);
    }
    let (mut s, c) = variant(
        &SOURCE
            .replace(" activate:click", r#" disabled="false" activate:click"#)
            .replace(
                " on:click={remove",
                r#" disabled={id=="row-4-1"} on:click={remove"#,
            ),
    );
    let b = offer(&mut s, c, 1, &[4, 4]);
    let _ = finish(&mut s, c, b);
    let rows = s.selected(c).unwrap();
    assert!(!rows[0].remove_enabled && rows[1].remove_enabled);
    assert!(
        s.remove(c, now(), rows[0].selection_id.as_ref().unwrap())
            .is_err()
    );
    assert!(
        s.remove(c, now(), rows[1].selection_id.as_ref().unwrap())
            .unwrap()
            .batch
            .is_some()
    );
}

#[test]
fn row_projection_follows_committed_state_even_without_replacement() {
    for (arm, sizes) in [("Cancelled", &[][..]), ("Failed(problem)", &[0][..])] {
        let source = SOURCE.replace(
            &format!("{arm}=>{{ set message="),
            &format!("{arm}=>{{ set rows=[]; set message="),
        );
        let (mut s, c) = variant(&source);
        let b = offer(&mut s, c, 1, &[12, 13]);
        let _ = finish(&mut s, c, b);
        let rows = s.selected(c).unwrap();
        let b = offer(&mut s, c, 2, sizes);
        let _ = s.finish(c, now(), b.key, Frame::Rejected, 0).unwrap();
        assert_eq!(rows, s.selected(c).unwrap());
        let b = offer(&mut s, c, 3, sizes);
        let _ = finish(&mut s, c, b);
        assert!(s.selected(c).unwrap().is_empty());
        assert!(
            s.remove(c, now(), rows[0].selection_id.as_ref().unwrap())
                .is_err()
        );
        // Changing a list never grants release. The old generation stays
        // charged until committed replacement or teardown.
        assert_eq!(s.usage().held, 2);
        let b = offer(&mut s, c, 4, &[1]);
        let _ = finish(&mut s, c, b);
        assert_eq!(drain(&mut s), 2);
        assert_eq!(s.selected(c).unwrap().len(), 1);
    }
    let source = SOURCE
        .replace("state rows:", "state empty:list<Row>=[]; state rows:")
        .replace("map(rows,", "map(empty,");
    let (mut s, c) = variant(&source);
    let b = offer(&mut s, c, 1, &[12, 13]);
    let _ = finish(&mut s, c, b);
    assert!(s.selected(c).unwrap().is_empty());
}

#[test]
fn pending_replacement_disables_removal_until_dismissal_or_expiry() {
    for expiry in [false, true] {
        let (mut s, c) = setup(Path::WebStatic);
        let b = offer(&mut s, c, 1, &[12, 13]);
        let _ = finish(&mut s, c, b);
        let rows = s.selected(c).unwrap();
        let Some(Command::Open(ticket)) = s.choose(c, now(), gesture(2)).unwrap().delta.command
        else {
            panic!()
        };
        assert!(s.selected(c).unwrap().iter().all(|row| !row.remove_enabled));
        assert!(matches!(
            s.remove(c, now(), rows[0].selection_id.as_ref().unwrap()),
            Err(Error::Busy)
        ));
        let mut time = now();
        let turn = if expiry {
            time.monotonic = s.deadline().unwrap();
            s.poll(time).unwrap().unwrap()
        } else {
            s.turn(c, time, Event::Dismiss(ticket)).unwrap()
        };
        let b = turn.batch.unwrap();
        let _ = s.finish(c, time, b.key, Frame::Accepted, b.count).unwrap();
        assert_eq!(s.selected(c).unwrap(), rows);
    }
}

#[test]
fn remaining_capacity_counts_retiring_files_and_peak_bytes() {
    for sizes in [&[65536, 65536][..], &[1, 1, 1, 1][..]] {
        let (mut s, c) = setup(Path::Shared);
        let b = offer(&mut s, c, 1, sizes);
        let _ = finish(&mut s, c, b);
        assert_eq!(s.capacity().files, 0);
        assert!(matches!(s.choose(c, now(), gesture(2)), Err(Error::Busy)));
        let id = s.selected(c).unwrap()[0].selection_id.clone().unwrap();
        let b = s.remove(c, now(), &id).unwrap().batch.unwrap();
        let Some(Observation::Settling(ticket)) = finish(&mut s, c, b).observation else {
            panic!()
        };
        let b = s
            .turn(c, now(), Event::Resume(ticket))
            .unwrap()
            .batch
            .unwrap();
        let _ = finish(&mut s, c, b);
        assert_eq!(s.capacity().files, 0);
        assert_eq!(drain(&mut s), 1);
        assert_eq!(s.capacity().files, 5 - sizes.len() as u32);
        assert_eq!(
            s.capacity().bytes,
            131072 - sizes[1..].iter().sum::<u64>() as u32
        );
    }
    let (mut s, c) = setup(Path::WebStatic);
    let b = offer(&mut s, c, 1, &[65536, 65535]);
    let _ = finish(&mut s, c, b);
    assert_eq!(
        s.capacity(),
        Capacity {
            files: 1,
            bytes: 1,
            per_file: 1
        }
    );
}
