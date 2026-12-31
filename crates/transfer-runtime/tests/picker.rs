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
