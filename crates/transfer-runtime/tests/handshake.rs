mod common;
use common::*;
use transfer_core::*;
use transfer_runtime::*;
fn clock() -> Clock {
    Clock {
        monotonic: 1,
        unix: Some(1000),
    }
}
fn scope() -> Scope {
    Scope {
        instance: 1,
        generation: 1,
        session: 2,
        policy_revision: 3,
        public_namespace: 4,
    }
}
fn install(path: Path, epoch: u64) -> (Session, Caller) {
    let (pins, image) = package(path, [1; 32]);
    Session::install(pins, &image, epoch, scope()).unwrap()
}
fn pick(serial: u64) -> Event<'static> {
    Event::Pick {
        operation: "choose_file",
        gesture: Gesture {
            serial,
            trusted: true,
            active: true,
            adopted: true,
        },
        multiple: false,
    }
}
fn candidate(s: &mut Session, c: Caller, serial: u64) -> Batch {
    let Some(Command::Open(t)) = s.turn(c, clock(), pick(serial), "").unwrap().delta.command else {
        panic!()
    };
    s.turn(
        c,
        clock(),
        Event::Picked(
            t,
            PickResult::Files(&[Candidate {
                bytes: 4,
                display_name: "file.pdf",
                media_type: "application/pdf",
            }]),
        ),
        "picked",
    )
    .unwrap()
    .batch
    .unwrap()
}
fn accepted(s: &mut Session, c: Caller, b: Batch, mask: u8) -> Delta {
    let d = s
        .finish(c, clock(), b.key, Frame::Accepted, b.count, mask)
        .unwrap();
    assert!(
        s.finish(c, clock(), b.key, Frame::Accepted, b.count, mask)
            .is_err()
    );
    d
}
fn mount(s: &mut Session, c: Caller) {
    assert!(s.turn(c, clock(), pick(1), "").is_err());
    let b = s.mount(c, clock()).unwrap();
    assert!(s.turn(c, clock(), pick(1), "").is_err());
    let _ = accepted(s, c, b, 0);
    assert!(s.adopted());
}
#[test]
fn deployment_requires_independent_approval() {
    let (source, policy, plan, approval) = fixture();
    let mut unapproved: serde_json::Value = serde_json::from_str(&approval).unwrap();
    unapproved["actions"] = serde_json::json!({});
    for path in ALL {
        let result = Deployment {
            path,
            actor: 0,
            slots: vec!["main".into()],
            module: [1; 32],
            neutral: false,
        }
        .reviewed_image(&source, policy, plan, &unapproved.to_string(), &view(path));
        assert!(result.is_err());
    }
}

#[test]
fn exact_pairing_omission_and_legacy_rejection() {
    for path in ALL {
        let (pins, image) = package(path, [1; 32]);
        for wrong in [
            Pins {
                module: [2; 32],
                ..pins
            },
            Pins {
                shell: [3; 32],
                ..pins
            },
            Pins {
                plan: [4; 32],
                ..pins
            },
            Pins { ir: 61, ..pins },
            Pins {
                path: if path == Path::Shared {
                    Path::WebSes
                } else {
                    Path::Shared
                },
                ..pins
            },
        ] {
            assert!(Session::install(wrong, &image, 1, scope()).is_err());
        }
        let mut mixed = image.clone();
        mixed[4] -= 1;
        assert!(
            Session::install(
                Pins {
                    image: digest(&mixed),
                    ..pins
                },
                &mixed,
                1,
                scope()
            )
            .is_err()
        );
        if !path.web() {
            let mut runtime = actor_wasm_runtime::Runtime::new();
            let n = runtime.set_input_bytes(&image).unwrap();
            assert!(runtime.load_program_from_input(n) < 0);
            let ordinary = view(path);
            let n = runtime.set_input_bytes(&ordinary).unwrap();
            assert_eq!(runtime.load_program_from_input(n), 1);
            assert_eq!(runtime.mount_ssr(), 0);
            let ssr = String::from_utf8_lossy(runtime.output());
            assert!(ssr.contains("Idle"));
            for forbidden in [
                "local::file",
                "upload_document",
                "choose_file",
                "request-",
                "file.pdf",
                "transfer.local",
                "type=file",
            ] {
                assert!(!ssr.contains(forbidden));
            }
            assert!(Session::install(pins, &ordinary, 1, scope()).is_err());
        }
    }
}
#[test]
fn commit_and_retirement_all_paths() {
    for path in ALL {
        let (mut s, c) = install(path, 1);
        let (mut other, foreign) = install(path, 2);
        mount(&mut s, c);
        mount(&mut other, foreign);
        let a = candidate(&mut s, c, 1);
        assert!(s.locals(c).unwrap().is_empty());
        assert!(
            s.finish(foreign, clock(), a.key, Frame::Accepted, a.count, 1)
                .is_err()
        );
        assert!(matches!(
            accepted(&mut s, c, a, 1).observation,
            Some(Observation::Published(_))
        ));
        let leaf = s.locals(c).unwrap()[0];
        assert_eq!(format!("{leaf:?}"), "<local>");
        assert!(other.resolve(foreign, leaf).is_err());
        let f = s.resolve(c, leaf).unwrap();
        let Some(Observation::Running(t)) = s
            .turn(c, clock(), Event::Begin("send"), "")
            .unwrap()
            .delta
            .observation
        else {
            panic!()
        };
        let staged = s
            .turn(
                c,
                clock(),
                Event::Stage(
                    t,
                    Invocation {
                        operation: "upload_document",
                        file: Some(f),
                        context: [8; 32],
                        argument_bytes: 1,
                    },
                ),
                "parked",
            )
            .unwrap();
        let b = staged.batch.unwrap();
        assert!(staged.delta.command.is_none());
        assert!(!String::from_utf8_lossy(&b.bytes).contains("file.pdf"));
        assert!(s.turn(c, clock(), Event::Cancel(t), "").is_err());
        let Some(Observation::Ready(t)) = accepted(&mut s, c, b, 0).observation else {
            panic!()
        };
        let (src, policy, plan, approval) = fixture();
        let plan =
            wodget::language::transfer::reviewed_binding(&src, policy, plan, &approval).unwrap();
        let auth = Authority {
            plan: plan.plan,
            step: plan.network["upload_document"][0].fingerprint,
            context: [8; 32],
            request_bytes: 4,
        };
        let Some(Observation::Reserved(t)) = s
            .turn(c, clock(), Event::Reserve(t, auth), "")
            .unwrap()
            .delta
            .observation
        else {
            panic!()
        };
        assert!(matches!(
            s.turn(c, clock(), Event::Issue(t, auth), "")
                .unwrap()
                .delta
                .command,
            Some(Command::Issue(_))
        ));
        assert!(
            s.turn(c, clock(), Event::Issue(t, auth), "")
                .unwrap()
                .delta
                .command
                .is_none()
        );
        let b = candidate(&mut s, c, 2);
        assert!(matches!(
            s.finish(c, clock(), b.key, Frame::Partial, 0, 0)
                .unwrap()
                .command,
            Some(Command::Remount(_))
        ));
        assert!(s.resolve(c, leaf).is_err());
        let mut unknown = 0;
        while let Some(d) = s.poll(clock()).unwrap() {
            if let Some(Observation::Retired(_, Some(Outcome::Unknown(_)))) = d.observation {
                unknown += 1;
            }
            match d.command {
                Some(Command::Dispose(f)) => {
                    s.acknowledge_cleanup(clock(), Event::Dropped(f)).unwrap()
                }
                Some(Command::Abort(t)) => {
                    s.acknowledge_cleanup(clock(), Event::Aborted(t)).unwrap()
                }
                _ => (),
            }
        }
        assert_eq!(unknown, 1);
    }
}
#[test]
fn rejected_candidate_does_not_publish() {
    for path in ALL {
        let (mut s, c) = install(path, 1);
        mount(&mut s, c);
        let a = candidate(&mut s, c, 1);
        let _ = accepted(&mut s, c, a, 1);
        let leaf = s.locals(c).unwrap()[0];
        let b = candidate(&mut s, c, 2);
        let d = s.finish(c, clock(), b.key, Frame::Rejected, 0, 0).unwrap();
        if path == Path::Staged {
            assert!(matches!(d.command, Some(Command::Remount(_))));
        } else {
            assert!(s.resolve(c, leaf).is_ok());
        }
    }
}

#[test]
fn missing_or_malformed_browser_ack_retires_without_a_release() {
    for path in ALL {
        for mode in 0..3 {
            let (mut s, c) = install(path, 4);
            mount(&mut s, c);
            let frame = candidate(&mut s, c, 1);
            let d = match mode {
                0 => s
                    .poll(Clock {
                        monotonic: s.deadline().unwrap(),
                        unix: None,
                    })
                    .unwrap()
                    .unwrap(),
                1 => s
                    .finish(c, clock(), frame.key, Frame::Accepted, frame.count + 1, 1)
                    .unwrap(),
                _ => s
                    .finish(c, clock(), frame.key, Frame::Accepted, frame.count, 2)
                    .unwrap(),
            };
            assert!(matches!(d.command, Some(Command::Remount(_))));
            assert!(!s.adopted());
            assert!(
                s.finish(c, clock(), frame.key, Frame::Accepted, frame.count, 1)
                    .is_err()
            );
        }
    }
}

#[test]
fn ordinary_artifacts_are_unchanged_by_pairing() {
    use wodget::{check, parser, web};
    let p = parser::parse(include_str!("common/projection.wodget")).unwrap();
    let policy=check::Policy::from_json(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"uses":[],"reads":[]}}}"#).unwrap();
    let checked = check::check(&p, &policy).unwrap();
    let baseline = web::emit(&checked);
    let wir = view(Path::Shared);
    for path in ALL {
        let _ = install(path, 1);
    }
    let after = web::emit(&checked);
    assert_eq!(baseline.files, after.files);
    assert!(after.binary_files.is_empty());
    assert!(
        !after
            .files
            .values()
            .any(|s| s.contains("installTransfer") || s.contains("transfer.local.v1"))
    );
    assert_eq!(wir, view(Path::Shared));
    println!(
        "Ordinary fixture web bytes {}, WIR bytes {}, additional transfer assets 0",
        after.files.values().map(String::len).sum::<usize>(),
        wir.len()
    );
}

#[test]
fn shared_program_cannot_select_a_sibling_actor() {
    use wodget::{check, parser, wasm::ir_encode};
    let src = include_str!("common/projection.wodget").replace(
        "actor main",
        r#"actor other {view {<p>Sibling</p>}} actor main"#,
    );
    let p = parser::parse(&src).unwrap();
    let policy=check::Policy::from_json(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"other":{"uses":[],"reads":[]},"main":{"uses":[],"reads":[]}}}"#).unwrap();
    let checked = check::check(&p, &policy).unwrap();
    for path in [Path::Shared, Path::Immediate, Path::Staged] {
        let wir = if path == Path::Shared {
            ir_encode::encode_checked(&checked).unwrap()
        } else {
            ir_encode::encode_actor_slice_default(&checked, Some(&policy), 1).unwrap()
        };
        for actor in [0, 1] {
            let spec = Deployment {
                path,
                actor,
                slots: vec!["other".into(), "main".into()],
                module: [1; 32],
                neutral: true,
            };
            let (src, policy, plan, approval) = fixture();
            let result = spec.reviewed_image(&src, policy, plan, &approval, &wir);
            if actor == 0 {
                assert!(result.is_err());
                continue;
            }
            let (pins, image) = result.unwrap();
            let (mut s, c) = Session::install(pins, &image, 5, scope()).unwrap();
            mount(&mut s, c);
            let b = candidate(&mut s, c, 1);
            let _ = accepted(&mut s, c, b, 1);
            assert_eq!(s.locals(c).unwrap().len(), 1);
        }
    }
}
