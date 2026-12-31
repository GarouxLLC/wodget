//! One private helper instance per installed owner. The embedding keeps the
//! exports, frame numbers, slot table and buffer out of actor compartments.
//! No generic JSON decoding of local values. T2/T3 supply physical IO adapters.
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
        port: String,
        multiple: bool,
        serial: u64,
        active: bool,
        trusted: bool,
    },
    Offer {
        rows: Vec<InputRow>,
        projection: String,
    },
    Begin {
        action: String,
    },
    Stage {
        port: String,
        context: Digest,
        bytes: u32,
        slot: Option<(u64, usize)>,
        projection: String,
    },
    Cancel,
    Resume,
    Recover {
        projection: String,
    },
    Finish {
        projection: String,
    },
    Ack {
        key: u64,
        applied: u32,
        result: u8,
        retained: u8,
    },
    Poll,
    Close,
}
struct Host {
    runtime: Session,
    caller: Caller,
    picker: Option<Ticket>,
    action: Option<Ticket>,
    cursor: u64,
    pending: Option<Key>,
    generation: u64,
    selection: bool,
    // Frozen for a published generation. Removing a root cannot renumber
    // the remaining wrappers. These aliases hold no physical objects.
    slots: Vec<Local>,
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
        let mut cursor = None;
        let mut batch = None;
        let mut projected = None;
        let mut status = "quiet";
        let mut rows = vec![];
        let mut delta = match input {
            Input::Mount => {
                batch = Some(rt.mount(c, now)?);
                Delta::default()
            }
            Input::Ack {
                key,
                applied,
                result,
                retained,
            } => {
                let k = self
                    .pending
                    .take_if(|k| k.serial == key)
                    .ok_or(Error::Stale)?;
                let frame = match result {
                    1 => Frame::Accepted,
                    0 => Frame::Rejected,
                    _ => Frame::Partial,
                };
                let d = rt.finish(c, now, k, frame, applied, retained)?;
                if self.selection && matches!(d.observation, Some(Observation::Published(_))) {
                    self.generation = key;
                    self.slots = rt.locals(c)?.to_vec();
                }
                self.selection = false;
                d
            }
            Input::Poll => rt.poll(now)?.unwrap_or_default(),
            Input::Close => {
                rt.close();
                Delta::default()
            }
            other => {
                let candidates;
                let (event, projection) = match &other {
                    Input::Pick {
                        port,
                        serial,
                        multiple,
                        trusted,
                        active,
                    } => (
                        Event::Pick {
                            operation: port,
                            multiple: *multiple,
                            gesture: Gesture {
                                serial: *serial,
                                trusted: *trusted,
                                active: *active,
                                adopted: rt.adopted(),
                            },
                        },
                        "",
                    ),
                    Input::Offer { rows, projection } => {
                        if rows.len() > 8 {
                            return Err(Error::Stale);
                        }
                        candidates = rows
                            .iter()
                            .map(|v| Candidate {
                                bytes: v.bytes,
                                display_name: &v.name,
                                media_type: &v.media,
                            })
                            .collect::<Vec<_>>();
                        (
                            Event::Picked(
                                self.picker.ok_or(Error::Stale)?,
                                PickResult::Files(&candidates),
                            ),
                            projection.as_str(),
                        )
                    }
                    Input::Begin { action } => (Event::Begin(action), ""),
                    Input::Stage {
                        port,
                        context,
                        bytes,
                        slot,
                        projection,
                    } => {
                        let file = match slot {
                            None => None,
                            Some((g, i)) if *g == self.generation => {
                                let Local::File(f) = *self.slots.get(*i).ok_or(Error::Stale)?;
                                Some(f)
                            }
                            _ => return Err(Error::Stale),
                        };
                        (
                            Event::Stage(
                                action()?,
                                Invocation {
                                    operation: port,
                                    file,
                                    argument_bytes: *bytes,
                                    context: *context,
                                },
                            ),
                            projection.as_str(),
                        )
                    }
                    Input::Cancel => (Event::Cancel(action()?), ""),
                    Input::Resume => (Event::Resume(action()?), ""),
                    Input::Finish { projection } => (Event::Finish(action()?), projection.as_str()),
                    Input::Recover { projection } => {
                        (Event::Recover(action()?), projection.as_str())
                    }
                    _ => unreachable!(),
                };
                if matches!(event, Event::Begin(_)) && self.action.is_some() {
                    return Err(Error::Busy);
                }
                let turn = rt.turn(c, now, event, projection)?;
                batch = turn.batch;
                turn.delta
            }
        };
        match delta.command.take() {
            Some(Command::Open(t)) => {
                self.picker = Some(t);
                status = "open";
            }
            Some(Command::Dispose(f)) => {
                // Handshake-only helper owns no physical File objects.
                rt.acknowledge_cleanup(now, Event::Dropped(f))?;
                status = "disposed";
            }
            Some(Command::Remount(_) | Command::ClosePicker(_)) => status = "retired",
            Some(Command::RenderRecovery(_) | Command::RestoreFocus(_)) | None => (),
            _ => return Err(Error::Closed),
        }
        if let Some(o) = delta.observation {
            match o {
                Observation::Selection(_, result) => {
                    self.picker = None;
                    if let Selection::Candidate(v) = result {
                        rows = v
                            .into_iter()
                            .map(|r| {
                                let mut metadata = serde_json::Map::new();
                                if let Some(id) = r.selection_id {
                                    metadata.insert("selection_id".into(), json!(id));
                                }
                                if let Some(name) = r.name {
                                    metadata.insert("name".into(), json!(name));
                                }
                                if let Some(media) = r.media_type {
                                    metadata.insert("media_type".into(), json!(media));
                                }
                                if let Some(size) = r.size {
                                    metadata.insert("size".into(), json!(size));
                                }
                                json!({"field":r.file_field,"metadata":metadata})
                            })
                            .collect();
                        self.selection = true;
                    } else {
                        status = "refused";
                    }
                }
                Observation::Published(_) => status = "published",
                Observation::Finished(_) => {
                    self.action = None;
                    status = "finished";
                }
                Observation::Retired(..) => {
                    self.action = None;
                    status = "retired";
                }
                _ => {
                    let (ticket, label) = match o {
                        Observation::Running(t) => (t, "running"),
                        Observation::AwaitingCommit(t) => (t, "awaiting"),
                        Observation::Ready(t) => (t, "ready"),
                        Observation::Settling(t) => (t, "settling"),
                        Observation::Resumed(t, out) => {
                            projected = Some(match out {
                                Outcome::Returned => "Returned",
                                Outcome::Cancelled => "Cancelled",
                                Outcome::Failed(_) => "Failed",
                                Outcome::Unknown(_) => "Unknown",
                            });
                            (t, "resumed")
                        }
                        Observation::Recovering(t) => (t, "recovering"),
                        Observation::Recovery(t, _) => (t, "recovery"),
                        _ => return Err(Error::Stale),
                    };
                    self.action = Some(ticket);
                    self.cursor = self.cursor.checked_add(1).ok_or(Error::Closed)?;
                    cursor = Some(self.cursor.to_string());
                    status = label;
                }
            }
        }
        if !rt.adopted() {
            self.slots.clear();
        }
        let frame = batch.map(|b| {
            self.pending = Some(b.key);
            json!({"key":b.key.serial,"count":b.count,"bytes":b.bytes})
        });
        serde_json::to_vec(
            &json!({"frame":frame,"status":status,"rows":rows,"outcome":projected,
          "cursor":cursor,"deadline":rt.deadline(),"live":rt.adopted()}),
        )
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
        picker: None,
        action: None,
        pending: None,
        generation: 0,
        cursor: 0,
        selection: false,
        slots: Vec::new(),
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
