//! Deterministic tests with an in-memory command recorder. No host IO.
use transfer_core::*;

fn clock(n: u64) -> Clock {
    Clock {
        monotonic: n,
        unix: Some(1000 + n),
    }
}
fn gesture(n: u64) -> Gesture {
    Gesture {
        serial: n,
        trusted: true,
        adopted: true,
        active: true,
    }
}
fn scope(n: u64) -> Scope {
    Scope {
        instance: n,
        generation: 1,
        session: 1,
        policy_revision: 1,
        public_namespace: 100 + n,
    }
}
fn candidate(bytes: u64) -> Candidate<'static> {
    Candidate {
        bytes,
        media_type: "text/plain",
        display_name: "note.txt",
    }
}
fn config(delegated: bool) -> Binding {
    let mount = Limits {
        files: 4,
        bytes: 40,
        read_bytes: 20,
        reads: 2,
        save_bytes: 10,
        urls: 2,
        controls: 2,
        bodies: 1,
        grants: 1,
        reservations: 1,
        dispatches: 2,
        attempted_bytes: 20,
    };
    let steps = if delegated {
        vec![Kind::Prepare, Kind::Put, Kind::Confirm]
    } else {
        vec![Kind::Direct]
    };
    let step = |kind| Step {
        kind,
        fingerprint: [kind as u8; 32],
        request_bytes: 256,
        response_bytes: 16,
        timeout: 10,
        statuses: vec![200],
    };
    Binding {
        actor: "main".into(),
        purpose: "notes".into(),
        plan: [9; 32],
        mount,
        limits: Limits {
            files: 2,
            bytes: 20,
            reads: 1,
            read_bytes: 10,
            urls: 1,
            ..mount
        },
        picker: Some(PickerRule {
            file_field: "file".into(),
            name: false,
            size: false,
            media: false,
            operation: "choose".into(),
            multiple: true,
            media_types: vec!["text/plain".into()],
            file_bytes: 10,
            timeout: 12,
            row_ids: true,
        }),
        release: Some("dispose".into()),
        read: Some(TextRule {
            file_bytes: 10,
            operation: "read".into(),
            max_bytes: 10,
            max_units: Some(6),
            timeout: 5,
        }),
        save: Some(TextRule {
            file_bytes: 10,
            operation: "save".into(),
            max_bytes: 10,
            max_units: Some(6),
            timeout: 10,
        }),
        network: [
            ("upload".into(), steps.into_iter().map(step).collect()),
            ("status".into(), vec![step(Kind::Query)]),
        ]
        .into(),
        actions: [
            ("send".into(), vec!["upload".into(), "status".into()]),
            ("remove".into(), vec!["dispose".into()]),
            ("load".into(), vec!["read".into()]),
        ]
        .into(),
        grant_seconds: 20,
        attempt_seconds: 60,
    }
}
fn auth(k: Kind) -> Authority {
    Authority {
        request_bytes: match k {
            Kind::Read => 0,
            Kind::Direct | Kind::Put => 10,
            _ => 128,
        },
        plan: [9; 32],
        context: [4; 32],
        step: if k == Kind::Read {
            [9; 32]
        } else {
            [k as u8; 32]
        },
    }
}
fn stage(t: Ticket, name: &str, file: Option<File>) -> Event<'_> {
    Event::Stage(
        t,
        Invocation {
            operation: name,
            file,
            context: [4; 32],
            argument_bytes: 0,
        },
    )
}
fn success(b: &Broker, t: Ticket, k: Kind) -> Event<'static> {
    let evidence = match k {
        Kind::Prepare => Evidence::Prepared(Descriptor {
            prepare: t,
            request_id: b.request_id(t).unwrap_or_default(),
            target: auth(Kind::Put).step,
            key: "stage_17",
            bytes: 10,
            expires_unix: 1010,
        }),
        Kind::Put => Evidence::Stored,
        Kind::Read => Evidence::Text { utf8: 10, utf16: 6 },
        _ => Evidence::Portable,
    };
    Event::Reply(
        t,
        Reply::Success {
            status: if k == Kind::Read { 0 } else { 200 },
            bytes: 10,
            evidence,
        },
    )
}
fn quiet(d: Delta) {
    assert!(d.command.is_none() && d.observation.is_none())
}
fn ticket(d: Delta) -> Ticket {
    match d.observation.unwrap() {
        Observation::Running(t)
        | Observation::AwaitingCommit(t)
        | Observation::Ready(t)
        | Observation::Reserved(t)
        | Observation::Settling(t)
        | Observation::Recovering(t) => t,
        _ => panic!("unexpected observation"),
    }
}
struct Test {
    broker: Broker,
    owner: Owner,
    time: Clock,
    serial: u64,
    requests: Vec<Kind>,
}
impl Test {
    fn new(delegated: bool) -> Self {
        Self::from_binding(config(delegated))
    }
    fn from_binding(c: Binding) -> Self {
        let mut broker = Broker::new(1, c.mount).unwrap();
        let owner = broker.bind(scope(1), c).unwrap();
        Self {
            broker,
            owner,
            time: clock(0),
            serial: 0,
            requests: vec![],
        }
    }
    fn send(&mut self, event: Event<'_>) -> Delta {
        self.broker.apply(self.time, self.owner, event).unwrap()
    }
    fn next(&mut self, event: Event<'_>) -> Ticket {
        ticket(self.send(event))
    }
    fn poll(&mut self) -> Delta {
        self.broker.poll(self.time).unwrap().unwrap()
    }
    fn open(&mut self) -> Ticket {
        self.serial += 1;
        let event = Event::Pick {
            operation: "choose",
            gesture: gesture(self.serial),
            multiple: true,
        };
        let Some(Command::Open(t)) = self.send(event).command else {
            panic!()
        };
        t
    }
    fn offer(&mut self, list: &[Candidate<'_>]) -> (Ticket, Vec<Row>) {
        let open = self.open();
        let Some(Observation::Selection(t, Selection::Candidate(rows))) = self
            .send(Event::Picked(open, PickResult::Files(list)))
            .observation
        else {
            panic!()
        };
        (t, rows)
    }
    fn file(&mut self) -> File {
        let (t, rows) = self.offer(&[candidate(10)]);
        let file = rows[0].file;
        assert!(!self.broker.live(self.owner, file));
        assert!(matches!(
            self.send(Event::Deliver(t, Frame::Accepted, &[file]))
                .observation,
            Some(Observation::Published(_))
        ));
        assert!(self.broker.live(self.owner, file));
        file
    }
    fn ready(&mut self, file: File) -> Ticket {
        let action = self.next(Event::Begin("send"));
        let frame = self.next(stage(action, "upload", Some(file)));
        let t = self.next(Event::Commit(frame, Frame::Accepted));
        quiet(self.send(Event::Commit(frame, Frame::Accepted)));
        t
    }
    fn refused(&mut self, run: Ticket, op: &str, f: File, reason: Refusal) {
        let before = self.broker.usage(None);
        let frame = self.next(stage(run, op, Some(f)));
        assert_eq!(self.broker.usage(None), before);
        let done = self.next(Event::Commit(frame, Frame::Accepted));
        quiet(self.send(Event::Commit(frame, Frame::Accepted)));
        assert_eq!(self.finish(done), Outcome::Failed(reason));
        quiet(self.send(Event::Resume(done)));
        assert_eq!(self.broker.usage(None), before);
    }
    fn issue(&mut self, t: Ticket, k: Kind) -> Ticket {
        let res = self.next(Event::Reserve(t, auth(k)));
        let Some(Command::Issue(cmd)) = self.send(Event::Issue(res, auth(k))).command else {
            panic!()
        };
        self.requests.push(cmd.kind);
        assert_eq!(cmd.kind, k);
        assert_eq!(cmd.prepared.is_some(), k == Kind::Put);
        assert_eq!(
            cmd.file.is_some(),
            matches!(k, Kind::Direct | Kind::Put | Kind::Read)
        );
        quiet(self.send(Event::Issue(res, auth(k))));
        cmd.ticket
    }
    fn resume(&mut self, t: Ticket) -> (Ticket, Outcome) {
        let Some(Observation::Resumed(run, outcome)) = self.send(Event::Resume(t)).observation
        else {
            panic!()
        };
        quiet(self.send(Event::Resume(t)));
        (run, outcome)
    }
    fn finish(&mut self, t: Ticket) -> Outcome {
        let (run, out) = self.resume(t);
        let end = self.next(Event::Finish(run));
        assert!(matches!(
            self.send(Event::Commit(end, Frame::Accepted)).observation,
            Some(Observation::Finished(_))
        ));
        out
    }
    fn drop_file(&mut self, file: File) {
        assert!(matches!(self.poll().command,Some(Command::Dispose(f)) if f==file));
        let charged = self.broker.usage(None).held;
        quiet(self.send(Event::Dropped(file)));
        quiet(self.send(Event::Dropped(file)));
        assert_eq!(self.broker.usage(None).held + 1, charged)
    }
}

#[test]
fn picker_permit_atomic_delivery_peak_and_generation() {
    let mut h = Test::new(false);
    let f = h.file();
    let other = h.broker.bind(scope(2), config(false)).unwrap();
    let t = h.open();
    let pick = |n| Event::Pick {
        operation: "choose",
        gesture: gesture(n),
        multiple: true,
    };
    assert!(matches!(
        h.broker.apply(h.time, other, pick(3)),
        Err(Refusal::Busy)
    ));
    assert!(h.broker.apply(h.time, other, Event::Dismiss(t)).is_err());
    let d = h.send(Event::Picked(
        t,
        PickResult::Files(&[candidate(10), candidate(1)]),
    ));
    assert!(matches!(
        d.observation,
        Some(Observation::Selection(
            _,
            Selection::Failed(Refusal::Budget)
        ))
    ));
    quiet(h.send(Event::Picked(t, PickResult::Cancelled)));
    assert!(h.broker.apply(h.time, h.owner, pick(3)).is_err());
    h.serial = 3;
    let (ticket, rows) = h.offer(&[candidate(10)]);
    assert_eq!(h.broker.usage(None).bytes, 20);
    let bad = rows[0].file;
    assert!(matches!(
        h.send(Event::Deliver(ticket, Frame::Accepted, &[bad, bad]))
            .observation,
        Some(Observation::Selection(_, Selection::Failed(_)))
    ));
    assert!(h.broker.live(h.owner, f));
    h.drop_file(bad);
    let (ticket, next) = h.offer(&[candidate(10)]);
    assert_ne!(rows[0].selection_id, next[0].selection_id);
    assert!(matches!(
        h.send(Event::Deliver(ticket, Frame::Rejected, &[]))
            .observation,
        Some(Observation::Selection(_, Selection::Failed(_)))
    ));
    h.drop_file(next[0].file);
    let new = h.file();
    assert!(new != f && !h.broker.live(other, new) && !h.broker.live(h.owner, f));
    h.drop_file(f);
    let t = h.open();
    h.time = clock(12);
    assert!(matches!(
        h.poll().observation,
        Some(Observation::Selection(_, Selection::Failed(_)))
    ));
    quiet(h.send(Event::Picked(t, PickResult::Files(&[candidate(1)]))));
    assert!(h.broker.live(h.owner, new));
    assert_eq!(h.broker.usage(None).dispatches, 0);
}

#[test]
fn single_use_order_replay_and_cumulative_body_budget() {
    for delegated in [false, true] {
        let mut h = Test::new(delegated);
        let file = h.file();
        let steps = if delegated {
            vec![Kind::Prepare, Kind::Put, Kind::Confirm]
        } else {
            vec![Kind::Direct]
        };
        for attempt in 1..=2 {
            let mut next = h.ready(file);
            for k in &steps {
                let issued = h.issue(next, *k);
                next = h.next(success(&h.broker, issued, *k));
                quiet(h.send(success(&h.broker, issued, *k)));
            }
            assert_eq!(h.finish(next), Outcome::Returned);
            assert!(!h.broker.pending(h.owner, "send"));
            let u = h.broker.usage(None);
            assert_eq!(
                (u.grants, u.reservations, u.bodies, u.controls),
                (0, 0, 0, 0)
            );
            assert_eq!((u.dispatches, u.attempted_bytes), (attempt, 10 * attempt));
        }
        assert_eq!(h.requests, steps.repeat(2));
        assert_eq!(h.broker.usage(None), h.broker.usage(Some(h.owner)));
        let t = h.next(Event::Begin("send"));
        h.refused(t, "upload", file, Refusal::Budget);
    }
}

#[test]
fn cancellation_loss_and_refusal_preserve_prior_evidence() {
    for steps in [
        vec![Kind::Direct],
        vec![Kind::Prepare, Kind::Put, Kind::Confirm],
    ] {
        for (index, kind) in steps.iter().copied().enumerate() {
            for stop in 0..7 {
                let mut h = Test::new(steps.len() > 1);
                let f = h.file();
                let mut t = h.ready(f);
                let public = h.broker.request_id(t);
                assert_eq!(public.is_some(), steps.len() > 1);
                for k in &steps[..index] {
                    let issued = h.issue(t, *k);
                    t = h.next(success(&h.broker, issued, *k));
                }
                let settled = match stop {
                    0 => h.next(Event::Cancel(t)),
                    1 => {
                        let r = h.next(Event::Reserve(t, auth(kind)));
                        h.next(Event::Cancel(r))
                    }
                    _ => {
                        let issued = h.issue(t, kind);
                        let done = match stop {
                            2 => h.next(Event::Cancel(issued)),
                            3 => h.next(Event::Reply(issued, Reply::Lost)),
                            4 => h.next(Event::Reply(issued, Reply::Malformed)),
                            5 => h.next(Event::Reply(issued, Reply::Rejected)),
                            _ => {
                                h.time = clock(10);
                                ticket(h.poll())
                            }
                        };
                        if matches!(stop, 2 | 6) {
                            assert!(
                                matches!(h.poll().command,Some(Command::Abort(x)) if x==issued)
                            );
                            quiet(h.send(Event::Aborted(issued)));
                            quiet(h.send(Event::Aborted(issued)));
                        }
                        quiet(h.send(success(&h.broker, issued, kind)));
                        done
                    }
                };
                let out = h.finish(settled);
                if let (Some(id), Outcome::Unknown(c)) = (public, out) {
                    assert_eq!(id, c.public_id())
                }
                assert_eq!(
                    matches!(out, Outcome::Unknown(_)),
                    index > 0 || stop >= 2 && stop != 5
                );
                if index == 0 && stop <= 1 {
                    assert_eq!(out, Outcome::Cancelled)
                }
                assert_eq!(h.requests.len(), index + usize::from(stop >= 2));
                let u = h.broker.usage(None);
                assert_eq!(
                    (u.bodies, u.controls, u.grants, u.reservations),
                    (0, 0, 0, 0)
                );
                assert_eq!(
                    u.dispatches,
                    u32::from(
                        h.requests
                            .iter()
                            .any(|k| matches!(k, Kind::Put | Kind::Direct))
                    )
                );
                let _ = h.next(Event::Begin("send"));
            }
        }
    }
}

#[test]
fn replace_while_issued_and_release_while_reserved() {
    let mut h = Test::new(false);
    let f = h.file();
    let ready = h.ready(f);
    let issued = h.issue(ready, Kind::Direct);
    let new = h.file();
    let settled = ticket(h.poll());
    assert!(matches!(h.poll().command,Some(Command::Abort(t)) if t==issued));
    assert!(h.broker.poll(h.time).unwrap().is_none());
    assert!(matches!(h.finish(settled), Outcome::Unknown(_)));
    let run = h.next(Event::Begin("send"));
    h.refused(run, "upload", new, Refusal::Budget);
    quiet(h.send(Event::Aborted(issued)));
    h.drop_file(f);
    let run = h.next(Event::Begin("send"));
    h.refused(run, "upload", f, Refusal::Unavailable);
    let run = h.next(Event::Begin("send"));
    let frame = h.next(stage(run, "upload", Some(new)));
    let ready = h.next(Event::Commit(frame, Frame::Accepted));
    let reserved = h.next(Event::Reserve(ready, auth(Kind::Direct)));
    let remove = h.next(Event::Begin("remove"));
    let frame = h.next(stage(remove, "dispose", Some(new)));
    let disposed = h.next(Event::Commit(frame, Frame::Accepted));
    let cancelled = ticket(h.poll());
    quiet(h.send(Event::Issue(reserved, auth(Kind::Direct))));
    assert_eq!(h.finish(disposed), Outcome::Returned);
    assert_eq!(h.finish(cancelled), Outcome::Cancelled);
    h.drop_file(new);
    assert_eq!(h.requests.len(), 1);
}

#[test]
fn malformed_preparation_never_grants_storage_access() {
    for defect in [
        "target", "echo", "size", "key", "expired", "lifetime", "ticket",
    ] {
        let mut h = Test::new(true);
        let f = h.file();
        let ready = h.ready(f);
        let issued = h.issue(ready, Kind::Prepare);
        let request = h.broker.request_id(issued).unwrap();
        let mut event = success(&h.broker, issued, Kind::Prepare);
        let Event::Reply(
            _,
            Reply::Success {
                evidence: Evidence::Prepared(d),
                ..
            },
        ) = &mut event
        else {
            panic!()
        };
        match defect {
            "target" => d.target = [0; 32],
            "echo" => d.request_id.push('x'),
            "size" => d.bytes += 1,
            "key" => d.key = "nested/key",
            "expired" => d.expires_unix = 1000,
            "lifetime" => d.expires_unix = 1021,
            "ticket" => d.prepare = ready,
            _ => unreachable!(),
        }
        let done = h.next(event);
        let Outcome::Unknown(id) = h.finish(done) else {
            panic!("{defect}")
        };
        assert_eq!(id.public_id(), request);
        assert_eq!(h.broker.usage(None).grants, 0);
        assert_eq!(h.requests, [Kind::Prepare]);
    }
}

#[test]
fn private_grant_expiry_and_revalidation() {
    for failure in 0..6 {
        let mut h = Test::new(true);
        let f = h.file();
        let ready = h.ready(f);
        let issued = h.issue(ready, Kind::Prepare);
        let ready = h.next(success(&h.broker, issued, Kind::Prepare));
        let reserved = h.next(Event::Reserve(ready, auth(Kind::Put)));
        let done = if failure <= 3 {
            h.time = match failure {
                0 => Clock {
                    monotonic: 1,
                    unix: Some(999),
                },
                1 => clock(10),
                2 => Clock {
                    monotonic: 1,
                    unix: Some(1010),
                },
                _ => Clock {
                    monotonic: 1,
                    unix: None,
                },
            };
            assert!(matches!(
                h.broker
                    .apply(h.time, h.owner, Event::Issue(reserved, auth(Kind::Put))),
                Err(Refusal::Drain)
            ));
            if failure != 1 {
                h.time = clock(2);
            }
            let expired = h.poll();
            assert!(matches!(expired.command,Some(Command::DiscardDescriptor(t)) if t==issued));
            ticket(expired)
        } else {
            let mut stale = auth(Kind::Put);
            if failure == 4 {
                stale.plan = [0; 32]
            } else {
                stale.context = [0; 32]
            }
            h.next(Event::Issue(reserved, stale))
        };
        assert!(matches!(h.finish(done), Outcome::Unknown(_)));
        let u = h.broker.usage(None);
        assert_eq!((u.grants, u.reservations, u.dispatches), (0, 0, 0));
        assert_eq!(h.requests, [Kind::Prepare]);
    }
}

#[test]
fn commit_failure_preserves_evidence_and_recovery_cannot_loop() {
    for after in [false, true] {
        let mut h = Test::new(false);
        let f = h.file();
        let mut run = h.next(Event::Begin("send"));
        if after {
            let frame = h.next(stage(run, "upload", Some(f)));
            let ready = h.next(Event::Commit(frame, Frame::Accepted));
            let issued = h.issue(ready, Kind::Direct);
            let returned = h.next(success(&h.broker, issued, Kind::Direct));
            run = h.resume(returned).0;
        }
        let frame = if after {
            h.next(stage(run, "status", None))
        } else {
            h.next(stage(run, "upload", Some(f)))
        };
        let failed = h.next(Event::Commit(frame, Frame::Rejected));
        quiet(h.send(Event::Commit(frame, Frame::Accepted)));
        let delta = h.send(Event::Recover(failed));
        assert!(!h.broker.pending(h.owner, "send"));
        assert!(matches!(
            h.broker.apply(h.time, h.owner, Event::Begin("send")),
            Err(Refusal::Busy)
        ));
        let Some(Observation::Recovery(render, last)) = delta.observation else {
            panic!()
        };
        assert_eq!(last == Some(Outcome::Returned), after);
        assert_eq!(h.requests.len(), usize::from(after));
        quiet(h.send(Event::Recover(failed)));
        if after {
            assert!(matches!(
                h.send(Event::Commit(render, Frame::Rejected)).command,
                Some(Command::Remount(_))
            ));
            assert!(
                h.broker
                    .apply(h.time, h.owner, Event::Begin("send"))
                    .is_err()
            );
        } else {
            assert!(matches!(
                h.send(Event::Commit(render, Frame::Accepted)).observation,
                Some(Observation::Finished(_))
            ));
            let _ = h.next(Event::Begin("send"));
        }
    }
}

#[test]
fn actor_and_mount_ledgers_and_teardown() {
    let mut h = Test::new(false);
    let first = h.owner;
    let f = h.file();
    let ready = h.ready(f);
    let issued = h.issue(ready, Kind::Direct);
    h.owner = h.broker.bind(scope(2), config(false)).unwrap();
    let second = h.owner;
    let g = h.file();
    let run = h.next(Event::Begin("send"));
    assert!(
        h.broker
            .apply(h.time, second, success(&h.broker, issued, Kind::Direct))
            .is_err()
    );
    assert!(
        h.broker
            .apply(h.time, second, stage(run, "upload", Some(f)))
            .is_err()
    );
    h.refused(run, "upload", g, Refusal::Budget);
    assert_eq!(h.broker.usage(Some(second)).bodies, 0);
    assert_eq!(h.broker.usage(Some(first)).bytes, 10);
    assert_eq!(h.broker.usage(None).bytes, 20);
    h.broker.close();
    assert!(
        h.broker
            .apply(h.time, first, success(&h.broker, issued, Kind::Direct))
            .is_err()
    );
    let mut unknown = 0;
    while let Some(d) = h.broker.poll(h.time).unwrap() {
        if let Some(Observation::Retired(_, Some(Outcome::Unknown(_)))) = d.observation {
            unknown += 1
        }
        match d.command {
            Some(Command::Dispose(file)) => quiet(
                h.broker
                    .apply(
                        h.time,
                        file_owner(file, f, first, second),
                        Event::Dropped(file),
                    )
                    .unwrap(),
            ),
            Some(Command::Abort(t)) => quiet(
                h.broker
                    .apply(h.time, t.owner(), Event::Aborted(t))
                    .unwrap(),
            ),
            None => (),
            _ => panic!("unexpected teardown command"),
        }
    }
    assert_eq!(unknown, 1);
    let u = h.broker.usage(None);
    assert_eq!(
        (u.held, u.bodies, u.dispatches, u.attempted_bytes),
        (0, 0, 1, 10)
    );
    assert!(h.broker.bind(scope(3), config(false)).is_err());
}
fn file_owner(file: File, first_file: File, first: Owner, second: Owner) -> Owner {
    if file == first_file { first } else { second }
}

#[test]
fn read_is_charged_once_and_save_needs_fresh_activation() {
    let mut h = Test::new(false);
    let f = h.file();
    let run = h.next(Event::Begin("load"));
    let frame = h.next(stage(run, "read", Some(f)));
    let ready = h.next(Event::Commit(frame, Frame::Accepted));
    let issued = h.issue(ready, Kind::Read);
    let done = h.next(success(&h.broker, issued, Kind::Read));
    assert_eq!(h.finish(done), Outcome::Returned);
    let run = h.next(Event::Begin("load"));
    h.refused(run, "read", f, Refusal::Budget);
    let save = |n, name| Event::Save {
        operation: "save",
        gesture: gesture(n),
        basename: name,
        text: "notes",
    };
    let long = format!("{}.txt", "a".repeat(1024));
    for (i, name) in ["../file.txt", "NUL.txt", "note.html", ".txt", &long]
        .iter()
        .enumerate()
    {
        assert!(
            h.broker
                .apply(h.time, h.owner, save(i as u64 + 2, name))
                .is_err()
        );
    }
    let Some(Command::Save(t)) = h.send(save(7, "notes.txt")).command else {
        panic!()
    };
    assert!(matches!(
        h.send(Event::SaveIssued(t, true)).observation,
        Some(Observation::SaveResult(_, true))
    ));
    quiet(h.send(Event::SaveIssued(t, true)));
    assert!(
        h.broker
            .apply(h.time, h.owner, save(8, "notes.txt"))
            .is_err()
    );
    h.time = clock(10);
    assert!(matches!(h.poll().command, Some(Command::RevokeUrl(_))));
    quiet(h.send(Event::Consumed(t)));
    assert!(
        h.broker
            .apply(h.time, h.owner, save(5, "notes.txt"))
            .is_err()
    );
    let u = h.broker.usage(None);
    assert_eq!((u.urls, u.read_bytes, u.dispatches), (0, 10, 0));
}

#[test]
fn confirm_limit_and_changed_encoded_size_leave_prior_write_uncertain() {
    for change_after_reserve in [false, true] {
        let mut plan = config(true);
        if !change_after_reserve {
            plan.network.get_mut("upload").unwrap()[2].request_bytes = 1;
        }
        let mut h = Test::from_binding(plan);
        let file = h.file();
        let mut t = h.ready(file);
        for kind in [Kind::Prepare, Kind::Put] {
            let issued = h.issue(t, kind);
            t = h.next(success(&h.broker, issued, kind));
        }
        let guard = auth(Kind::Confirm);
        let reserved = h.next(Event::Reserve(t, guard));
        let settled = if change_after_reserve {
            h.next(Event::Issue(
                reserved,
                Authority {
                    request_bytes: guard.request_bytes + 1,
                    ..guard
                },
            ))
        } else {
            reserved
        };
        assert!(matches!(h.finish(settled), Outcome::Unknown(_)));
        assert_eq!(h.requests, [Kind::Prepare, Kind::Put]);
    }
}

#[test]
fn one_upload_per_execution_even_if_cancelled_before_dispatch() {
    for delegated in [false, true] {
        let mut h = Test::new(delegated);
        let file = h.file();
        let ready = h.ready(file);
        let cancel = h.next(Event::Cancel(ready));
        let (run, out) = h.resume(cancel);
        assert_eq!(out, Outcome::Cancelled);
        assert!(matches!(
            h.broker
                .apply(h.time, h.owner, stage(run, "upload", Some(file))),
            Err(Refusal::Denied)
        ));
        let finish = h.next(Event::Finish(run));
        assert!(!h.broker.pending(h.owner, "send"));
        assert!(matches!(
            h.send(Event::Commit(finish, Frame::Accepted)).observation,
            Some(Observation::Finished(_))
        ));
        let _ = h.ready(file);
    }
}

#[test]
fn outstanding_disposal_is_not_reissued_or_forgotten_on_retirement() {
    for ack_first in [true, false] {
        let mut h = Test::new(false);
        let file = h.file();
        let remove = h.next(Event::Begin("remove"));
        let frame = h.next(stage(remove, "dispose", Some(file)));
        let disposed = h.next(Event::Commit(frame, Frame::Accepted));
        assert_eq!(h.finish(disposed), Outcome::Returned);
        assert!(matches!(h.poll().command,Some(Command::Dispose(f)) if f==file));
        let _ = h.send(Event::Retire);
        if ack_first {
            quiet(h.send(Event::Dropped(file)))
        }
        h.broker.close();
        h.broker.close();
        assert!(h.broker.poll(h.time).unwrap().is_none());
        quiet(h.send(Event::Dropped(file)));
        assert_eq!(h.broker.usage(None).held, 0);
    }
}

#[test]
fn provisional_release_and_cancelled_commit_cannot_publish_work() {
    let mut h = Test::new(false);
    let (deliver, rows) = h.offer(&[candidate(10)]);
    let f = rows[0].file;
    let remove = h.next(Event::Begin("remove"));
    assert!(matches!(
        h.broker
            .apply(h.time, h.owner, stage(remove, "dispose", Some(f))),
        Err(Refusal::Denied)
    ));
    let _ = h.send(Event::Deliver(deliver, Frame::Accepted, &[f]));
    let action = h.next(Event::Begin("send"));
    let frame = h.next(stage(action, "upload", Some(f)));
    let fault = h.next(Event::Cancel(frame));
    quiet(h.send(Event::Commit(frame, Frame::Accepted)));
    quiet(h.send(Event::Resume(fault)));
    assert_eq!(h.broker.usage(None).bodies, 0);
    assert!(matches!(
        h.send(Event::Recover(fault)).command,
        Some(Command::RenderRecovery(_))
    ));
    let frame = h.next(stage(remove, "dispose", Some(f)));
    let _ = h.send(Event::Commit(frame, Frame::Accepted));
    assert!(!h.broker.live(h.owner, f));
}

#[test]
fn partial_application_wins_over_expiry() {
    for time in [0, 1, 2] {
        for selection in [false, true] {
            let mut h = Test::new(false);
            let (frame, deadline) = if selection {
                (h.offer(&[candidate(10)]).0, 12)
            } else {
                let f = h.file();
                let run = h.next(Event::Begin("send"));
                (h.next(stage(run, "upload", Some(f))), 60)
            };
            h.time = clock(deadline - 1 + time);
            let event = if selection {
                Event::Deliver(frame, Frame::Partial, &[])
            } else {
                Event::Commit(frame, Frame::Partial)
            };
            assert!(matches!(h.send(event).command, Some(Command::Remount(_))));
            assert!(
                h.broker
                    .apply(h.time, h.owner, Event::Begin("send"))
                    .is_err()
            );
            assert!(h.requests.is_empty());
        }
    }
}

#[test]
fn unrelated_activity_does_not_change_public_ids() {
    let observe = |noise| {
        let mut h = Test::new(true);
        if noise {
            let first = h.owner;
            h.owner = h.broker.bind(scope(2), config(true)).unwrap();
            h.file();
            h.owner = first;
        }
        let (ticket, mut rows) = h.offer(&[candidate(10)]);
        let row = rows.pop().unwrap();
        let _ = h.send(Event::Deliver(ticket, Frame::Accepted, &[row.file]));
        if noise {
            let run = h.next(Event::Begin("load"));
            let frame = h.next(stage(run, "read", Some(row.file)));
            let committed = h.next(Event::Commit(frame, Frame::Accepted));
            let done = h.next(Event::Cancel(committed));
            assert_eq!(h.finish(done), Outcome::Cancelled);
        }
        let ready = h.ready(row.file);
        (
            row.selection_id.unwrap(),
            h.broker.request_id(ready).unwrap(),
        )
    };
    assert_eq!(observe(false), observe(true));
}

#[test]
fn prepare_clock_discontinuity_cannot_install_a_descriptor() {
    for wall in [None, Some(995)] {
        let mut h = Test::new(true);
        let f = h.file();
        let ready = h.ready(f);
        let issued = h.issue(ready, Kind::Prepare);
        h.time = Clock {
            monotonic: 1,
            unix: wall,
        };
        assert!(h.broker.poll(h.time).unwrap().is_none());
        h.time = clock(2);
        let done = h.next(success(&h.broker, issued, Kind::Prepare));
        assert!(matches!(h.finish(done), Outcome::Unknown(_)));
        assert_eq!(h.broker.usage(None).grants, 0);
        assert_eq!(h.requests, [Kind::Prepare]);
    }
}

#[test]
fn physical_and_decoded_read_limits_are_independent() {
    for (physical, decoded, units, expected) in [
        (10, 7, 6, Outcome::Returned),
        (9, 7, 6, Outcome::Failed(Refusal::Budget)),
        (10, 10, 6, Outcome::Failed(Refusal::Protocol)),
        (10, 7, 7, Outcome::Failed(Refusal::Protocol)),
    ] {
        let mut b = config(false);
        let read = b.read.as_mut().unwrap();
        read.file_bytes = physical;
        read.max_bytes = 7;
        let mut h = Test::from_binding(b);
        let f = h.file();
        let run = h.next(Event::Begin("load"));
        let frame = h.next(stage(run, "read", Some(f)));
        let next = h.next(Event::Commit(frame, Frame::Accepted));
        let done = if physical < 10 {
            next
        } else {
            let issued = h.issue(next, Kind::Read);
            h.next(Event::Reply(
                issued,
                Reply::Success {
                    status: 0,
                    bytes: 10,
                    evidence: Evidence::Text {
                        utf8: decoded,
                        utf16: units,
                    },
                },
            ))
        };
        assert_eq!(h.finish(done), expected);
        assert_eq!(
            h.broker.usage(None).read_bytes,
            if physical < 10 { 0 } else { 10 }
        );
    }
}
