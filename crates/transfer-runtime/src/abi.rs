//! One private helper instance per installed owner. The embedding keeps the
//! exports, frame numbers, slot table and buffer out of actor compartments.
//! No generic JSON decoding of local values. The native picker mirrors an ordered, private File table.
use super::*;
use serde::Deserialize;
use serde_json::json;
use std::sync::Mutex;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Init {
    path: Path,
    image: Digest,
    module: Digest,
    shell: Digest,
    plan: Digest,
    ir: u32,
    program: Digest,
    csp: Digest,
    epoch: u64,
    instance: u64,
    generation: u64,
    session: u64,
    revision: u64,
    namespace: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InputRow {
    bytes: u64,
    name: String,
    media: String,
}
#[derive(Deserialize)]
#[serde(tag = "op", deny_unknown_fields)]
enum Input {
    Mount,

    Pick {
        serial: u64,
        active: bool,
        trusted: bool,
    },
    Offer {
        rows: Vec<InputRow>,
    },
    Fail,
    Dismiss,
    Remove {
        id: String,
    },
    Dropped,
    Upload {
        action: String,
    },
    Dispatch,
    #[serde(skip)]
    ReadReply(Vec<u8>),
    Save {
        serial: u64,
        trusted: bool,
        active: bool,
    },
    SaveIssued {
        serial: u64,
        requested: bool,
    },
    NetworkReply {
        status: u16,
        body: Option<String>,
    },
    Aborted,
    Begin {
        action: String,
    },
    Cancel,
    Resume,
    Recover,
    Ack {
        key: u64,
        applied: u32,
        result: u8,
    },
    Poll,
    Close,
}
struct Host {
    exports: local::Exports,
    runtime: Session,
    caller: Caller,
    // The browser mirrors this order. A transient disposal index never
    // identifies a file to an actor or authorizes any operation.
    held: Vec<transport::Physical>,
    exchange: Option<transport::Exchange>,
    aborting: Option<Ticket>,
    dropping: Option<File>,
    action: Option<Ticket>,
    removing: bool,
    cursor: u64,
    pending: Option<Key>,
}
fn evidence(o: Outcome) -> serde_json::Value {
    match o {
        Outcome::Returned => json!({"tag":"Returned"}),
        Outcome::Failed(reason) => json!({"tag":"Failed","reason":format!("{reason:?}")}),
        Outcome::Cancelled => json!({"tag":"Cancelled"}),
        Outcome::Unknown(id) => json!({"tag":"Unknown","id":id.public_id()}),
    }
}
impl Host {
    fn step(&mut self, now: Clock, input: Input, predecessor: u64) -> Result<Vec<u8>> {
        let c = self.caller;
        let rt = &mut self.runtime;
        let action = || {
            self.action
                .filter(|_| predecessor == self.cursor)
                .ok_or(Error::Stale)
        };
        let native = rt.program.picker_ui.native;
        let dropped = matches!(input, Input::Dropped);
        let accepted = matches!(input, Input::Ack { result: 1, .. });
        let mounting = matches!(input, Input::Mount);
        if self.dropping.is_some() && !matches!(input, Input::Dropped) {
            return Err(Error::Busy);
        }
        let phase = match input {
            Input::Save { .. } | Input::SaveIssued { .. } => "save",
            Input::Recover => "recovery",
            Input::Resume => "resumed",
            _ => "retired",
        };
        let mut offered = None;
        let mut dispatch = None;
        let mut export = None;
        let mut revoke = None;
        let mut abort = false;
        let turn = match input {
            Input::Mount => Turn {
                batch: Some(rt.mount(c, now)?),
                ..Turn::plain(Delta::default())
            },
            Input::Ack {
                key,
                applied,
                result,
            } => {
                let key = self
                    .pending
                    .take_if(|k| k.serial == key)
                    .ok_or(Error::Stale)?;
                let frame = match result {
                    1 => Frame::Accepted,
                    0 => Frame::Rejected,
                    _ => Frame::Partial,
                };
                Turn::plain(rt.finish(c, now, key, frame, applied)?)
            }
            Input::Poll => rt
                .poll(now)?
                .unwrap_or_else(|| Turn::plain(Delta::default())),
            Input::Close => {
                rt.close();
                Turn::plain(Delta::default())
            }
            Input::Pick {
                serial,
                trusted,
                active,
            } => rt.choose(
                c,
                now,
                Gesture {
                    serial,
                    trusted,
                    active,
                    adopted: rt.adopted(),
                },
            )?,
            Input::Dropped => {
                let f = self.dropping.take().ok_or(Error::Stale)?;
                rt.acknowledge_cleanup(now, Event::Dropped(f))?;
                Turn::plain(Delta::default())
            }
            Input::Dismiss => rt.turn(c, now, Event::Dismiss(rt.picker.ok_or(Error::Stale)?))?,
            Input::Remove { id } => {
                let next = rt.remove(c, now, &id)?;
                self.removing = true;
                next
            }
            Input::Offer { mut rows } => {
                if native {
                    for row in rows.iter_mut().take(8) {
                        row.name = display_name(&row.name);
                    }
                }
                let candidates = rows
                    .iter()
                    .take(9)
                    .map(|v| Candidate {
                        bytes: v.bytes,
                        display_name: &v.name,
                        media_type: &v.media,
                    })
                    .collect::<Vec<_>>();
                let turn = rt.turn(
                    c,
                    now,
                    Event::Picked(
                        rt.picker.ok_or(Error::Stale)?,
                        PickResult::Files(&candidates),
                    ),
                )?;
                offered = Some(rows);
                turn
            }
            Input::Fail => rt.turn(
                c,
                now,
                Event::Picked(rt.picker.ok_or(Error::Stale)?, PickResult::Failed),
            )?,
            Input::Save {
                serial,
                trusted,
                active,
            } => {
                let gesture = Gesture {
                    serial,
                    trusted,
                    active,
                    adopted: rt.adopted(),
                };
                let (turn, request) = self.exports.begin(rt, now, gesture)?;
                export = request;
                turn
            }
            Input::SaveIssued { serial, requested } => {
                self.exports.finish(rt, now, serial, requested)?
            }
            Input::Upload { action } => {
                if self.action.is_some()
                    || rt.picker.is_some()
                    || !rt
                        .program
                        .transport
                        .as_ref()
                        .is_some_and(|p| p.buttons.contains_key(&action))
                {
                    return Err(Error::Busy);
                }
                let turn = rt.turn(c, now, Event::Begin(&action))?;
                self.exchange = Some(transport::Exchange::default());
                turn
            }
            Input::Dispatch | Input::ReadReply(_) | Input::NetworkReply { .. } => {
                if self.pending.is_some() || rt.saved.is_none() {
                    return Err(Error::Stale);
                }
                let exchange = self.exchange.as_mut().ok_or(Error::Stale)?;
                let ticket = action()?;
                let result = if let Input::ReadReply(bytes) = input {
                    exchange.read_reply(rt, ticket, now, &bytes, &self.held)
                } else if let Input::NetworkReply { status, body } = input {
                    exchange.reply(rt, ticket, now, status, body, &self.held)
                } else {
                    exchange
                        .dispatch(rt, ticket, now, &self.held)
                        .map(|(turn, request)| {
                            dispatch = request;
                            turn
                        })
                };
                // A grant or job can expire between two synchronous calls.
                // Process that expiry instead of retrying the old effect.
                match result {
                    Err(Error::Refused(Refusal::Drain)) => rt.poll(now)?.ok_or(Error::Stale)?,
                    other => other?,
                }
            }
            Input::Aborted => {
                rt.acknowledge_cleanup(
                    now,
                    Event::Aborted(self.aborting.take().ok_or(Error::Stale)?),
                )?;
                Turn::plain(Delta::default())
            }
            Input::Begin { action } => {
                if rt.program.transport.is_some() {
                    return Err(Error::Stale);
                }
                if self.action.is_some() {
                    return Err(Error::Busy);
                }
                rt.turn(c, now, Event::Begin(&action))?
            }
            Input::Cancel => rt.turn(c, now, Event::Cancel(action()?))?,
            Input::Resume => rt.turn(c, now, Event::Resume(action()?))?,
            Input::Recover => rt.turn(c, now, Event::Recover(action()?))?,
        };
        let Turn {
            delta,
            batch,
            mut settled,
        } = turn;
        let mut cursor = None;
        let mut drop_index = None;
        let mut admitted = 0;
        let mut follow = None;
        let mut status = match delta.command {
            Some(Command::Open(_)) => "open",
            Some(Command::Issue(command)) => {
                if dispatch.is_none() {
                    return Err(Error::Stale);
                }
                self.action = Some(command.ticket);
                self.cursor = self.cursor.checked_add(1).ok_or(Error::Closed)?;
                cursor = Some(self.cursor.to_string());
                "issued"
            }
            Some(Command::DiscardDescriptor(_)) => {
                self.exchange = None;
                "discarded"
            }
            Some(Command::Dispose(f)) => {
                if native {
                    if let Some(i) = self.held.iter().position(|v| v.file == f) {
                        self.held.remove(i);
                        drop_index = Some(i);
                    }
                    self.dropping = Some(f);
                } else {
                    rt.acknowledge_cleanup(now, Event::Dropped(f))?;
                }
                "disposed"
            }
            Some(Command::RevokeUrl(t)) => {
                revoke = Some(self.exports.revoke(t)?);
                "revoked"
            }
            Some(Command::Abort(t)) => {
                if rt.program.transport.is_some() {
                    self.aborting = Some(t);
                    abort = true;
                } else {
                    rt.acknowledge_cleanup(now, Event::Aborted(t))?;
                }
                "aborted"
            }
            Some(Command::Remount(_) | Command::ClosePicker(_)) => "retired",
            Some(Command::RenderRecovery(_) | Command::RestoreFocus(_)) | None => "quiet",
            _ => return Err(Error::Closed),
        };
        if let Some(obs) = delta.observation {
            status = match obs {
                Observation::Selection(_, out) => match out {
                    Selection::Candidate(rows) => {
                        if native {
                            admitted = rows.len();
                            let facts = offered.ok_or(Error::Stale)?;
                            if facts.len() != admitted {
                                return Err(Error::Stale);
                            }
                            self.held
                                .extend(rows.into_iter().zip(facts).map(|(row, f)| {
                                    transport::Physical {
                                        file: row.file,
                                        bytes: f.bytes as u32,
                                        media: f.media,
                                        name: f.name,
                                    }
                                }));
                        }
                        "candidate"
                    }
                    Selection::Failed(_) => "failed",
                    Selection::Cancelled => "cancelled",
                },
                // A missing acknowledgement says nothing about whether a
                // browser issued a download. Still deliver the revocation.
                Observation::SaveResult(_, false) => "save-unacknowledged",
                Observation::Published(_) => "published",
                Observation::Finished(_) => {
                    self.action = None;
                    "finished"
                }
                Observation::Retired(_, last) => {
                    self.action = None;
                    settled = last;
                    "retired"
                }
                o => {
                    let (t, label) = match o {
                        Observation::AwaitingCommit(t) => (t, "awaiting"),
                        Observation::Ready(t) => {
                            if self.exchange.is_some() {
                                follow = Some("Dispatch")
                            }
                            (t, "ready")
                        }
                        Observation::Settling(t) => {
                            if self.removing || rt.program.transport.is_some() {
                                follow = Some("Resume");
                            }
                            (t, "settling")
                        }
                        Observation::Recovering(t) => {
                            if self.removing || rt.program.transport.is_some() {
                                follow = Some("Recover");
                            }
                            (t, "recovering")
                        }
                        Observation::Recovery(t, last) => {
                            settled = last;
                            (t, "recovery")
                        }
                        _ => return Err(Error::Stale),
                    };
                    self.action = Some(t);
                    self.cursor = self.cursor.checked_add(1).ok_or(Error::Closed)?;
                    cursor = Some(self.cursor.to_string());
                    label
                }
            };
        }
        // A failed continuation can enter recovery without ever proposing
        // a frame. The broker retains the result for recovery or retirement.
        if batch.is_none()
            && (status == "recovering" || rt.closed && matches!(phase, "resumed" | "recovery"))
        {
            settled = None;
        }
        let frame = batch.map(|b| {
            self.pending = Some(b.key);
            json!({
                "key": b.key.serial,
                "count": b.count,
                "bytes": b.bytes,
                "status": if rt.view.is_none() { Some(b.text) } else { None }
            })
        });
        if self.action.is_none() || rt.closed {
            self.removing = false;
            self.exchange = None;
        }
        let config = (mounting && native).then(|| {
            let ui = &rt.program.picker_ui;
            json!({"label": ui.label, "multiple": ui.multiple, "media": ui.media,
                   "uploads":rt.program.transport.as_ref().map(|p|&p.buttons),
                   "remove": ui.remove.is_some(),
                   "local":rt.program.transport.as_ref().is_some_and(|p|p.local),
                   "save": if rt.program.transport.as_ref().is_some_and(|p|p.local){rt.program.save.as_ref().map(|s|s.label.as_str())}else{None}})
        });
        let rows = if native && rt.adopted() {
            rt.selected(c)?
        } else {
            vec![]
        };
        let uploads = rt.program.transport.as_ref().map(|plan| {
            plan.buttons
                .keys()
                .filter(|name| {
                    rt.adopted()
                        && !rt.executing
                        && rt.picker.is_none()
                        && rt
                            .program
                            .enabled(&rt.program.clicks[*name], &rt.state, None)
                            .is_ok()
                })
                .collect::<Vec<_>>()
        });
        let allowed = rt.adopted() && !rt.program.picker.is_empty() && rt.picker_enabled().is_ok();
        let can_save = rt.adopted()
            && !rt.executing
            && rt.picker.is_none()
            && rt.program.save.as_ref().is_some_and(|button| {
                rt.program
                    .enabled(&button.disabled, &rt.state, None)
                    .is_ok()
            });
        let cleanup = dropped.then(|| {
            let u = rt.usage();
            json!({"held":u.held, "idle":([u.held,u.bytes,u.reads,u.urls,u.controls,u.bodies,u.grants,u.reservations].iter().all(|n|*n==0))})
        });
        let announcement = (accepted && rt.adopted())
            .then(|| {
                rt.program
                    .announcement(&rt.state, rt.saved.as_ref().map(|s| s.action.as_str()))
            })
            .flatten();
        serde_json::to_vec(&json!({
            "cleanup":cleanup,"announcement":announcement,
            "export":export,"revoke":revoke,"canSave":can_save,"dispatch": dispatch, "abort":abort, "uploads":uploads,
            "follow": follow, "capacity": rt.capacity(),
            "config": config, "selected": rows, "enabled": allowed,
            "dropIndex": drop_index, "admitted": admitted, "heldBytes": rt.usage().bytes,
            "status": status, "frame": frame, "cursor": cursor, "deadline": rt.deadline(),
            "live": rt.adopted(), "closed": rt.closed,
            "evidence": settled.map(evidence), "phase": phase
        }))
        .map_err(|_| Error::Closed)
    }
}
struct Bridge {
    buf: Vec<u8>,
    host: Option<Host>,
}
static BRIDGE: Mutex<Bridge> = Mutex::new(Bridge {
    buf: Vec::new(),
    host: None,
});
#[unsafe(no_mangle)]
pub extern "C" fn transfer_version() -> u32 {
    ABI
}
#[unsafe(no_mangle)]
pub extern "C" fn transfer_buffer(len: usize) -> *mut u8 {
    let Ok(mut b) = BRIDGE.try_lock() else {
        return std::ptr::null_mut();
    };
    if len > MAX_IMAGE + 4096 {
        return std::ptr::null_mut();
    }
    if len > 0 {
        b.buf.resize(len, 0);
    }
    b.buf.as_mut_ptr()
}
#[unsafe(no_mangle)]
pub extern "C" fn transfer_install(split: usize) -> i32 {
    let Ok(mut b) = BRIDGE.try_lock() else {
        return -1;
    };
    if b.host.is_some() || split > 4096 || split >= b.buf.len() {
        return -1;
    }
    let Ok(i) = serde_json::from_slice::<Init>(&b.buf[..split]) else {
        return -1;
    };
    let pins = Pins {
        path: i.path,
        image: i.image,
        module: i.module,
        shell: i.shell,
        plan: i.plan,
        ir: i.ir,
        program: i.program,
        csp: i.csp,
    };
    let scope = Scope {
        instance: i.instance,
        generation: i.generation,
        session: i.session,
        policy_revision: i.revision,
        public_namespace: i.namespace,
    };
    let Ok((runtime, caller)) = Session::install(pins, &b.buf[split..], i.epoch, scope) else {
        return -1;
    };
    b.host = Some(Host {
        exports: local::Exports::default(),
        runtime,
        caller,
        held: vec![],
        exchange: None,
        aborting: None,
        dropping: None,
        action: None,
        removing: false,
        pending: None,
        cursor: 0,
    });
    b.buf.clear();
    0
}
#[unsafe(no_mangle)]
pub extern "C" fn transfer_step(seconds: u64, predecessor: u64, unix: u64) -> i32 {
    let Ok(mut b) = BRIDGE.try_lock() else {
        return -1;
    };
    // Bounded UTF-8 replies may expand when escaped in the private envelope.
    if b.buf.len() > 6 * 32768 + 1024 {
        return -1;
    }
    // A raw read reply is a bounded private frame. Zero cannot begin
    // a JSON command. No byte array or file slot enters the author IR.
    let input = if let Some(raw) = b.buf.strip_prefix(&[0]) {
        if raw.len() > 65536 {
            return -1;
        }
        Input::ReadReply(raw.to_vec())
    } else if let Ok(input) = serde_json::from_slice::<Input>(&b.buf) {
        input
    } else {
        return -1;
    };
    let Some(host) = &mut b.host else { return -1 };
    match host.step(
        Clock {
            monotonic: seconds,
            unix: (unix != 0).then_some(unix),
        },
        input,
        predecessor,
    ) {
        Ok(bytes) => {
            b.buf = bytes;
            b.buf.len() as i32
        }
        Err(_) => -1,
    }
}

#[cfg(test)]
#[path = "transport_tests.rs"]
mod transport_tests;
