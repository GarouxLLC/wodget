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

fn install(path: Path, src: &str) -> (Session, Caller) {
    let (p, i) = package(path, [1; 32], src);
    let (mut s, c) = Session::install(p, &i, 1, scope()).unwrap();
    let b = s.mount(c, clock()).unwrap();
    let _ = accepted(&mut s, c, b);
    assert!(s.adopted());
    (s, c)
}
fn accepted(s: &mut Session, c: Caller, b: Batch) -> Delta {
    let d = s
        .finish(c, clock(), b.key, Frame::Accepted, b.count)
        .unwrap();
    assert!(
        s.finish(c, clock(), b.key, Frame::Accepted, b.count)
            .is_err()
    );
    d
}
fn pick(s: &mut Session, c: Caller, serial: u64) -> Ticket {
    let Some(Command::Open(t)) = s
        .choose(
            c,
            clock(),
            Gesture {
                serial,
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
    t
}
fn offer(s: &mut Session, c: Caller, n: u64, result: PickResult<'_>) -> Batch {
    let t = pick(s, c, n);
    s.turn(c, clock(), Event::Picked(t, result))
        .unwrap()
        .batch
        .unwrap()
}
fn candidate(name: &str) -> Candidate<'_> {
    Candidate {
        bytes: 4,
        display_name: name,
        media_type: if name.ends_with("pdf") {
            "application/pdf"
        } else {
            "text/plain"
        },
    }
}
fn select(s: &mut Session, c: Caller, n: u64, name: &str) {
    let b = offer(s, c, n, PickResult::Files(&[candidate(name)]));
    assert!(matches!(
        accepted(s, c, b).observation,
        Some(Observation::Published(_))
    ));
}
fn begin(s: &mut Session, c: Caller, action: &str) -> Observation {
    let t = s.turn(c, clock(), Event::Begin(action)).unwrap();
    assert!(t.delta.command.is_none());
    accepted(s, c, t.batch.unwrap()).observation.unwrap()
}
fn resume(s: &mut Session, c: Caller, t: Ticket) -> Outcome {
    let r = s.turn(c, clock(), Event::Resume(t)).unwrap();
    assert!(matches!(
        accepted(s, c, r.batch.unwrap()).observation,
        Some(Observation::Finished(_))
    ));
    r.settled.unwrap()
}
#[test]
fn examples() {
    for path in ALL {
        for (src, name) in [(UPLOAD, "paper.pdf"), (LOCAL, "note.txt")] {
            let (mut s, c) = install(path, src);
            select(&mut s, c, 1, name);
            let upload = src == UPLOAD;
            assert_eq!(
                s.text(c).unwrap(),
                if upload {
                    "paper.pdf\nReady"
                } else {
                    "Select local notes\n"
                }
            );
            let Observation::Ready(t) =
                begin(&mut s, c, if upload { "send" } else { "read_first" })
            else {
                panic!()
            };
            let Some(Observation::Settling(t)) = s
                .turn(c, clock(), Event::Cancel(t))
                .unwrap()
                .delta
                .observation
            else {
                panic!()
            };
            assert_eq!(resume(&mut s, c, t), Outcome::Cancelled);
            assert_eq!(
                s.text(c).unwrap(),
                if upload {
                    "paper.pdf\nUpload cancelled"
                } else {
                    "Cancelled\n"
                }
            );
        }
    }
}

fn drain(s: &mut Session) -> (Vec<Outcome>, usize) {
    let mut evidence = vec![];
    let mut disposed = 0;
    while let Some(turn) = s.poll(clock()).unwrap() {
        assert!(turn.batch.is_none());
        if let Some(Observation::Retired(_, Some(out))) = turn.delta.observation {
            evidence.push(out);
        }
        match turn.delta.command {
            Some(Command::Dispose(f)) => {
                disposed += 1;
                s.acknowledge_cleanup(clock(), Event::Dropped(f)).unwrap();
            }
            Some(Command::Abort(t)) => s.acknowledge_cleanup(clock(), Event::Aborted(t)).unwrap(),
            _ => (),
        }
    }
    (evidence, disposed)
}
#[test]
fn author_controls_ownership_arguments_and_continuation() {
    for path in ALL {
        let changed = UPLOAD
            .replace("Ready", "Accepted")
            .replace("document-17", "document-21")
            .replace("Upload cancelled", "Stopped");
        let (mut s, c) = install(path, &changed);
        select(&mut s, c, 1, "choice.pdf");
        assert_eq!(s.text(c).unwrap(), "choice.pdf\nAccepted");
        let Observation::Ready(t) = begin(&mut s, c, "send") else {
            panic!()
        };
        let v = s.invocation(c).unwrap();
        assert_eq!(v.context, digest(br#"{"document_id":"document-21"}"#));
        assert_eq!(v.operation, "upload_document");
        assert!(v.file == Some(s.resolve(c, s.locals(c).unwrap()[0]).unwrap()));
        assert!(s.turn(c, clock(), Event::Finish(t)).is_err());
        let Some(Observation::Settling(t)) = s
            .turn(c, clock(), Event::Cancel(t))
            .unwrap()
            .delta
            .observation
        else {
            panic!()
        };
        assert_eq!(resume(&mut s, c, t), Outcome::Cancelled);
        assert_eq!(s.text(c).unwrap(), "choice.pdf\nStopped");
        let (mut s, c) = install(
            path,
            &UPLOAD.replace("set selection=item;", "set selection=null;"),
        );
        select(&mut s, c, 1, "choice.pdf");
        assert!(s.locals(c).unwrap().is_empty());
        assert!(s.turn(c, clock(), Event::Begin("send")).is_err());
        assert_eq!(drain(&mut s).1, 1);
    }
}
#[test]
fn typed_picker_failures_preserve_roots_and_timeout_is_transactional() {
    for path in ALL {
        let (mut s, c) = install(path, UPLOAD);
        select(&mut s, c, 1, "a.pdf");
        let f = s.locals(c).unwrap()[0];
        let invalid = [candidate("bad.txt")];
        let large = std::array::from_fn::<_, 9, _>(|_| candidate("a.pdf"));
        for (i, result) in [
            PickResult::Files(&[]),
            PickResult::Cancelled,
            PickResult::Failed,
            PickResult::Files(&invalid),
            PickResult::Files(&large),
        ]
        .into_iter()
        .enumerate()
        {
            let before = s.text(c).unwrap();
            let b = offer(&mut s, c, 2 + i as u64, result);
            assert_eq!(s.text(c).unwrap(), before);
            let _ = accepted(&mut s, c, b);
            assert!(s.resolve(c, f).is_ok());
            assert_eq!(
                s.text(c).unwrap(),
                if i < 2 {
                    "a.pdf\nSelection cancelled"
                } else {
                    "a.pdf\nSelection failed"
                }
            );
        }
        select(&mut s, c, 7, "b.pdf");
        assert!(s.resolve(c, f).is_err());
        assert_eq!(drain(&mut s).1, 1);
        let _ = pick(&mut s, c, 8);
        let now = Clock {
            monotonic: s.deadline().unwrap(),
            unix: Some(1090),
        };
        let batch = s.poll(now).unwrap().unwrap().batch.unwrap();
        assert_eq!(s.text(c).unwrap(), "b.pdf\nReady");
        let _ = s
            .finish(c, now, batch.key, Frame::Accepted, batch.count)
            .unwrap();
        assert_eq!(s.text(c).unwrap(), "b.pdf\nSelection failed");
    }
}
#[test]
fn stale_alias_read_and_release_do_not_strand_current_file() {
    for path in ALL {
        let (mut s, c) = install(path, &aliases());
        select(&mut s, c, 1, "a.txt");
        let stale = s.locals(c).unwrap()[0];
        assert_eq!(format!("{stale:?}"), "<local>");
        select(&mut s, c, 2, "b.txt");
        assert!(s.resolve(c, stale).is_err());
        assert_eq!(drain(&mut s).1, 1);
        let Observation::Settling(t) = begin(&mut s, c, "previous") else {
            panic!()
        };
        assert_eq!(resume(&mut s, c, t), Outcome::Failed(Refusal::Unavailable));
        let Observation::Settling(t) = begin(&mut s, c, "discard") else {
            panic!()
        };
        assert_eq!(resume(&mut s, c, t), Outcome::Returned);
        assert!(matches!(
            begin(&mut s, c, "read_first"),
            Observation::Ready(_)
        ));
        s.close();
        assert_eq!(drain(&mut s).1, 1);
        assert_eq!(s.usage().held, 0);
    }
}
fn issue(s: &mut Session, c: Caller, src: &str) -> Ticket {
    let (source, policy, plan, approval) = fixture(src);
    let binding =
        wodget::language::transfer::reviewed_binding(&source, policy, &plan, &approval).unwrap();
    let upload = src == UPLOAD;
    let Observation::Ready(t) = begin(s, c, if upload { "send" } else { "read_first" }) else {
        panic!()
    };
    let auth = Authority {
        plan: binding.plan,
        context: s.invocation(c).unwrap().context,
        step: if upload {
            binding.network["upload_document"][0].fingerprint
        } else {
            binding.plan
        },
        request_bytes: if upload { 4 } else { 0 },
    };
    let Some(Observation::Reserved(t)) = s
        .turn(c, clock(), Event::Reserve(t, auth))
        .unwrap()
        .delta
        .observation
    else {
        panic!()
    };
    let Some(Command::Issue(dispatch)) = s
        .turn(c, clock(), Event::Issue(t, auth))
        .unwrap()
        .delta
        .command
    else {
        panic!()
    };
    assert!(
        s.turn(c, clock(), Event::Issue(t, auth))
            .unwrap()
            .delta
            .command
            .is_none()
    );
    dispatch.ticket
}
#[test]
fn returned_payload_reaches_checked_tail_only_after_ack() {
    for path in ALL {
        for src in [UPLOAD, LOCAL] {
            let upload = src == UPLOAD;
            let (mut s, c) = install(path, src);
            select(&mut s, c, 1, if upload { "a.pdf" } else { "a.txt" });
            let t = issue(&mut s, c, src);
            let d = if upload {
                s.reply(c, clock(), t, 200, Response::UploadId("receipt"))
            } else {
                s.reply(c, clock(), t, 0, Response::Read("body"))
            }
            .unwrap();
            let Some(Observation::Settling(k)) = d.delta.observation else {
                panic!()
            };
            let before = s.text(c).unwrap();
            let r = s.turn(c, clock(), Event::Resume(k)).unwrap();
            assert_eq!(r.settled, Some(Outcome::Returned));
            assert_eq!(s.text(c).unwrap(), before);
            let _ = accepted(&mut s, c, r.batch.unwrap());
            assert_eq!(
                s.text(c).unwrap(),
                if upload {
                    "a.pdf\nreceipt"
                } else {
                    "Select local notes\nbody"
                }
            );
        }
    }
}
#[test]
fn unknown_correlation_survives_failed_final_and_recovery() {
    for path in ALL {
        let (mut s, c) = install(path, UPLOAD);
        select(&mut s, c, 1, "a.pdf");
        let issued = issue(&mut s, c, UPLOAD);
        let Some(Observation::Settling(t)) = s
            .turn(c, clock(), Event::Reply(issued, Reply::Lost))
            .unwrap()
            .delta
            .observation
        else {
            panic!()
        };
        let r = s.turn(c, clock(), Event::Resume(t)).unwrap();
        let Some(Outcome::Unknown(id)) = r.settled else {
            panic!()
        };
        assert_eq!(id.public_id(), "request-4-0-1");
        let b = r.batch.unwrap();
        let d = s.finish(c, clock(), b.key, Frame::Rejected, 0).unwrap();
        if path != Path::Staged {
            let Some(Observation::Recovering(t)) = d.observation else {
                panic!()
            };
            let recovery = s.turn(c, clock(), Event::Recover(t)).unwrap();
            assert_eq!(recovery.settled, Some(Outcome::Unknown(id)));
            let b = recovery.batch.unwrap();
            let _ = s.finish(c, clock(), b.key, Frame::Rejected, 0).unwrap();
        }
        assert!(!s.adopted());
        assert_eq!(drain(&mut s), (vec![Outcome::Unknown(id)], 1));
        assert_eq!(drain(&mut s), (vec![], 0));
    }
}
#[test]
fn no_frame_rejection_releases_budget_before_next_offer() {
    let (mut s, c) = install(Path::Immediate, &oversize());
    select(&mut s, c, 1, "a.pdf");
    let t = pick(&mut s, c, 2);
    let name = format!("{}.pdf", "a".repeat(251));
    let d = s
        .turn(
            c,
            clock(),
            Event::Picked(t, PickResult::Files(&[candidate(&name)])),
        )
        .unwrap();
    assert!(d.batch.is_none());
    assert!(matches!(
        d.delta.observation,
        Some(Observation::Selection(
            _,
            Selection::Failed(Refusal::Protocol)
        ))
    ));
    assert_eq!(drain(&mut s).1, 1);
    select(&mut s, c, 3, "c.pdf");
    assert_eq!(drain(&mut s).1, 1);
    assert_eq!(s.usage().held, 1);
}
#[test]
fn paired_ssr_approval_versions_and_owner_are_exact() {
    let (src, policy, plan, approval) = fixture(UPLOAD);
    for path in ALL {
        let deployment = |actor| Deployment {
            actor,
            path,
            slots: vec!["other".into(), "main".into()],
            module: [1; 32],
        };
        assert!(
            deployment(1)
                .reviewed_image(&src, policy, &plan, "{}")
                .is_err()
        );
        assert!(
            deployment(0)
                .reviewed_image(&src, policy, &plan, &approval)
                .is_err()
        );
        let (pins, image) = deployment(1)
            .reviewed_image(&src, policy, &plan, &approval)
            .unwrap();
        assert_eq!(pins.ir, 62);
        assert_eq!(
            pins.ssr(&image).unwrap(),
            "<p>No file selected\nChoose a file</p>"
        );
        let (mut s, c) = Session::install(pins, &image, 5, scope()).unwrap();
        let replay = || Gesture {
            serial: 1,
            trusted: false,
            active: true,
            adopted: true,
        };
        assert!(s.choose(c, clock(), replay()).is_err());
        let b = s.mount(c, clock()).unwrap();
        assert!(s.choose(c, clock(), replay()).is_err());
        let _ = accepted(&mut s, c, b);
        assert!(s.choose(c, clock(), replay()).is_err());
        assert!(s.locals(c).unwrap().is_empty());
        select(&mut s, c, 2, "fresh.pdf");
        let (different, _) = package(path, [1; 32], &UPLOAD.replace("Ready", "Accepted"));
        for wrong in [
            Pins {
                module: [2; 32],
                ..pins
            },
            Pins {
                image: [2; 32],
                ..pins
            },
            Pins {
                plan: [2; 32],
                ..pins
            },
            Pins {
                shell: [2; 32],
                ..pins
            },
            Pins {
                csp: [2; 32],
                ..pins
            },
            Pins {
                program: different.program,
                ..pins
            },
            Pins { ir: 63, ..pins },
            Pins {
                path: if path == Path::WebSes {
                    Path::Immediate
                } else {
                    Path::WebSes
                },
                ..pins
            },
        ] {
            assert!(Session::install(wrong, &image, 1, scope()).is_err());
            assert!(wrong.ssr(&image).is_err());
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
        }
    }
}
#[test]
fn wrong_owner_failed_and_missing_ack_do_not_publish() {
    for path in ALL {
        let (p, i) = package(path, [1; 32], UPLOAD);
        let (_, foreign) = Session::install(p, &i, 2, scope()).unwrap();
        for mode in 0..4 {
            let (mut s, c) = install(path, UPLOAD);
            select(&mut s, c, 1, "a.pdf");
            let root = s.locals(c).unwrap()[0];
            let b = offer(&mut s, c, 2, PickResult::Files(&[candidate("b.pdf")]));
            assert!(
                s.finish(foreign, clock(), b.key, Frame::Accepted, b.count)
                    .is_err()
            );
            let d = match mode {
                0 => {
                    s.poll(Clock {
                        monotonic: s.deadline().unwrap(),
                        unix: None,
                    })
                    .unwrap()
                    .unwrap()
                    .delta
                }
                1 => s
                    .finish(c, clock(), b.key, Frame::Accepted, b.count + 1)
                    .unwrap(),
                2 => s.finish(c, clock(), b.key, Frame::Partial, 0).unwrap(),
                _ => s.finish(c, clock(), b.key, Frame::Rejected, 0).unwrap(),
            };
            if mode == 3 && path != Path::Staged {
                assert!(s.resolve(c, root).is_ok());
                assert_eq!(s.text(c).unwrap(), "a.pdf\nReady");
            } else {
                assert!(matches!(d.command, Some(Command::Remount(_))));
                assert!(!s.adopted());
            }
            assert!(
                s.finish(c, clock(), b.key, Frame::Accepted, b.count)
                    .is_err()
            );
        }
    }
}

#[test]
fn recovering_action_owns_slot_until_recovery_ack() {
    for path in [Path::WebStatic, Path::WebSes, Path::Shared, Path::Immediate] {
        let (mut s, c) = install(path, LOCAL);
        select(&mut s, c, 1, "a.txt");
        let b = s
            .turn(c, clock(), Event::Begin("discard"))
            .unwrap()
            .batch
            .unwrap();
        let Some(Observation::Recovering(t)) = s
            .finish(c, clock(), b.key, Frame::Rejected, 0)
            .unwrap()
            .observation
        else {
            panic!()
        };
        assert!(matches!(
            s.turn(c, clock(), Event::Begin("read_first")),
            Err(Error::Busy)
        ));
        let b = s
            .turn(c, clock(), Event::Recover(t))
            .unwrap()
            .batch
            .unwrap();
        let _ = accepted(&mut s, c, b);
        assert!(matches!(
            begin(&mut s, c, "read_first"),
            Observation::Ready(_)
        ));
    }
}
#[test]
fn failure_payloads_are_language_values() {
    let src = UPLOAD
        .replace(
            "set message=\"Selection failed\";",
            "set message=text(problem.code);",
        )
        .replace(
            "set message=\"Upload refused\";",
            "set message=text(problem.retry);",
        );
    for path in ALL {
        let (mut s, c) = install(path, &src);
        let b = offer(&mut s, c, 1, PickResult::Files(&[candidate("invalid.txt")]));
        let _ = accepted(&mut s, c, b);
        assert_eq!(s.text(c).unwrap(), "No file selected\ndenied");
        select(&mut s, c, 2, "ok.pdf");
        let Observation::Ready(t) = begin(&mut s, c, "send") else {
            panic!()
        };
        let auth = Authority {
            plan: [0; 32],
            step: [0; 32],
            context: [0; 32],
            request_bytes: 0,
        };
        let Some(Observation::Settling(t)) = s
            .turn(c, clock(), Event::Reserve(t, auth))
            .unwrap()
            .delta
            .observation
        else {
            panic!()
        };
        assert_eq!(resume(&mut s, c, t), Outcome::Failed(Refusal::Denied));
        assert_eq!(s.text(c).unwrap(), "ok.pdf\nnever");
    }
}

#[test]
fn deadlines_due_together_commit_picker_notice_then_settle_read() {
    for path in ALL {
        let src = LOCAL.replacen(
            "set message=\"Cancelled\";",
            "set message=if read_first.pending then \"Reading\" else \"Idle\";",
            1,
        );
        let (mut s, c) = install(path, &src);
        select(&mut s, c, 1, "a.txt");
        assert!(matches!(
            begin(&mut s, c, "read_first"),
            Observation::Ready(_)
        ));
        let b = offer(&mut s, c, 2, PickResult::Cancelled);
        let _ = accepted(&mut s, c, b);
        assert_eq!(s.text(c).unwrap(), "Reading\n");
        let _ = pick(&mut s, c, 3);
        let now = Clock {
            monotonic: 100,
            unix: Some(1099),
        };
        let b = s.poll(now).unwrap().unwrap().batch.unwrap();
        let _ = s.finish(c, now, b.key, Frame::Accepted, b.count).unwrap();
        assert_eq!(s.text(c).unwrap(), "Selection failed\n");
        let Some(Observation::Settling(t)) = s.poll(now).unwrap().unwrap().delta.observation else {
            panic!()
        };
        let r = s.turn(c, now, Event::Resume(t)).unwrap();
        assert!(matches!(r.settled, Some(Outcome::Failed(_))));
        let b = r.batch.unwrap();
        let _ = s.finish(c, now, b.key, Frame::Accepted, b.count).unwrap();
        assert_eq!(s.text(c).unwrap(), "Read failed\n");
    }
}
#[test]
fn malformed_current_reply_settles_without_waiting_for_timeout() {
    let oversized = "a".repeat(65537);
    for src in [LOCAL, UPLOAD] {
        for wrong_type in [false, true] {
            let upload = src == UPLOAD;
            let (mut s, c) = install(Path::Immediate, src);
            select(&mut s, c, 1, if upload { "a.pdf" } else { "a.txt" });
            let stale = pick(&mut s, c, 2);
            let b = s
                .turn(c, clock(), Event::Dismiss(stale))
                .unwrap()
                .batch
                .unwrap();
            let _ = accepted(&mut s, c, b);
            let t = issue(&mut s, c, src);
            let response = || match (upload, wrong_type) {
                (true, false) => Response::UploadId(&oversized),
                (false, false) => Response::Read(&oversized),
                (true, true) => Response::Read("body"),
                (false, true) => Response::UploadId("id"),
            };
            let usage = s.usage();
            assert!(
                s.reply(c, clock(), stale, 200, response())
                    .unwrap()
                    .delta
                    .observation
                    .is_none()
            );
            assert_eq!(s.usage(), usage);
            let Some(Observation::Settling(t)) = s
                .reply(c, clock(), t, 200, response())
                .unwrap()
                .delta
                .observation
            else {
                panic!()
            };
            let outcome = resume(&mut s, c, t);
            if upload {
                assert!(matches!(outcome, Outcome::Unknown(_)));
            } else {
                assert_eq!(outcome, Outcome::Failed(Refusal::Protocol));
            }
            assert_eq!((s.usage().reads, s.usage().bodies), (0, 0));
            assert!(matches!(
                begin(&mut s, c, if upload { "send" } else { "read_first" }),
                Observation::Ready(_)
            ));
        }
    }
}
#[test]
fn oversized_initial_projection_never_packages_or_reaches_ssr() {
    let src = UPLOAD.replace("Choose a file", &"a".repeat(1024)).replace(
        "<p role=\"status\">{message}</p>",
        &"<p>{message}</p>".repeat(257),
    );
    let (src, policy, plan, approval) = fixture(&src);
    for path in ALL {
        let spec = Deployment {
            actor: 0,
            path,
            slots: vec!["main".into()],
            module: [1; 32],
        };
        assert!(spec.reviewed_image(&src, policy, &plan, &approval).is_err());
    }
}
