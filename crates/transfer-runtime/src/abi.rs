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
    runtime: Session,
    caller: Caller,
    // The browser mirrors this order. A transient disposal index never
    // identifies a file to an actor or authorizes any operation.
    held: Vec<File>,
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
        let mounting = matches!(input, Input::Mount);
        if self.dropping.is_some() && !matches!(input, Input::Dropped) {
            return Err(Error::Busy);
        }
        let phase = match input {
            Input::Recover => "recovery",
            Input::Resume => "resumed",
            _ => "retired",
        };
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
                rt.turn(
                    c,
                    now,
                    Event::Picked(
                        rt.picker.ok_or(Error::Stale)?,
                        PickResult::Files(&candidates),
                    ),
                )?
            }
            Input::Fail => rt.turn(
                c,
                now,
                Event::Picked(rt.picker.ok_or(Error::Stale)?, PickResult::Failed),
            )?,
            Input::Begin { action } => {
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
            Some(Command::Dispose(f)) => {
                if native {
                    if let Some(i) = self.held.iter().position(|v| *v == f) {
                        self.held.remove(i);
                        drop_index = Some(i);
                    }
                    self.dropping = Some(f);
                } else {
                    rt.acknowledge_cleanup(now, Event::Dropped(f))?;
                }
                "disposed"
            }
            Some(Command::Abort(t)) => {
                rt.acknowledge_cleanup(now, Event::Aborted(t))?;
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
                            self.held.extend(rows.into_iter().map(|r| r.file));
                        }
                        "candidate"
                    }
                    Selection::Failed(_) => "failed",
                    Selection::Cancelled => "cancelled",
                },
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
                        Observation::Ready(t) => (t, "ready"),
                        Observation::Settling(t) => {
                            if self.removing {
                                follow = Some("Resume");
                            }
                            (t, "settling")
                        }
                        Observation::Recovering(t) => {
                            if self.removing {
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
        }
        let config = (mounting && native).then(|| {
            let ui = &rt.program.picker_ui;
            json!({"label": ui.label, "multiple": ui.multiple, "media": ui.media,
                   "remove": ui.remove.is_some()})
        });
        let rows = if native && rt.adopted() {
            rt.selected(c)?
        } else {
            vec![]
        };
        let allowed = rt.adopted() && rt.picker_enabled().is_ok();
        serde_json::to_vec(&json!({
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
        runtime,
        caller,
        held: vec![],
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
pub extern "C" fn transfer_step(seconds: u64, predecessor: u64) -> i32 {
    let Ok(mut b) = BRIDGE.try_lock() else {
        return -1;
    };
    if b.buf.len() > 65536 {
        return -1;
    }
    let Ok(input) = serde_json::from_slice::<Input>(&b.buf) else {
        return -1;
    };
    let Some(host) = &mut b.host else { return -1 };
    match host.step(
        Clock {
            monotonic: seconds,
            unix: None,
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
