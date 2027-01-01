use super::*;

/// The host supplies the gesture's monotone task serial and current activation
/// facts synchronously. No synthetic/hydration events enter this channel.
pub struct Gesture {
    pub serial: u64,
    pub trusted: bool,
    pub adopted: bool,
    pub active: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct File(pub(super) Ticket);
pub struct Candidate<'a> {
    pub bytes: u64,
    pub media_type: &'a str,
    pub display_name: &'a str,
}
pub enum PickResult<'a> {
    Files(&'a [Candidate<'a>]),
    Cancelled,
    Failed,
}
pub struct Row {
    pub file_field: String,
    pub name: Option<String>,
    pub size: Option<u32>,
    pub media_type: Option<String>,
    pub file: File,
    pub selection_id: Option<String>,
}
pub enum Selection {
    Candidate(Vec<Row>),
    Cancelled,
    Failed(Refusal),
}
pub(super) struct Picker {
    pub ticket: Ticket,
    pub until: u64,
    delivering: bool,
}
#[derive(PartialEq, Eq)]
pub(super) enum FileState {
    Candidate,
    Accepted,
    Retiring,
    Dropping,
}
pub(super) struct Held {
    pub state: FileState,
    pub bytes: u32,
}
pub(super) struct Export {
    pub until: u64,
    issued: bool,
}

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
        && !matches!(name, "." | "..")
}
pub fn save_name(name: &str) -> bool {
    if !safe_name(name) {
        return false;
    }
    let Some(base) = name.strip_suffix(".txt") else {
        return false;
    };
    let stem = base
        .split('.')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    !stem.is_empty()
        && !base.starts_with([' ', '.'])
        && !base.ends_with([' ', '.'])
        && base
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
        && !matches!(stem.as_str(), "AUX" | "NUL" | "PRN" | "CON")
        && !(stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
}

impl Broker {
    fn activate(&mut self, g: Gesture) -> Result<()> {
        if !g.trusted || !g.active || !g.adopted || g.serial <= self.gesture {
            return Err(Refusal::Denied);
        }
        self.gesture = g.serial;
        Ok(())
    }

    pub(super) fn pick(
        &mut self,
        owner: Owner,
        operation: &str,
        g: Gesture,
        multiple: bool,
    ) -> Result<Delta> {
        self.activate(g)?;
        let rule = self.actors[&owner]
            .binding
            .picker
            .as_ref()
            .ok_or(Refusal::Denied)?;
        if operation != rule.operation || rule.multiple != multiple {
            return Err(Refusal::Denied);
        }
        if self.picker.is_some() {
            return Err(Refusal::Busy);
        }
        let until = self.deadline(rule.timeout);
        let ticket = self.mint(owner)?;
        self.picker = Some(Picker {
            ticket,
            until,
            delivering: false,
        });
        Ok(Delta::command(Command::Open(ticket)))
    }

    // The host keeps ownership of every offered object until it receives a
    // Candidate delta. It discards any unaccepted envelope, including stale ones.
    pub(super) fn picked(&mut self, t: Ticket, result: PickResult<'_>) -> Result<Delta> {
        let Some(p) = &self.picker else {
            return Ok(Delta::default());
        };
        if p.ticket != t || p.delivering {
            return Ok(Delta::default());
        }
        let until = p.until;
        let offered = match result {
            PickResult::Files(files) if !files.is_empty() => files,
            PickResult::Failed => return Ok(self.end_pick(Selection::Failed(Refusal::Unavailable))),
            _ => return Ok(self.end_pick(Selection::Cancelled)),
        };
        let rule = self.actors[&t.owner]
            .binding
            .picker
            .as_ref()
            .expect("live picker");
        let ids = rule.row_ids;
        let (field, name, size, media) =
            (rule.file_field.clone(), rule.name, rule.size, rule.media);
        if offered.len() > 8 || (!rule.multiple && offered.len() != 1) {
            return Ok(self.end_pick(Selection::Failed(Refusal::Budget)));
        }
        let mut bytes = 0;
        for f in offered {
            if !safe_name(f.display_name)
                || f.media_type.len() > 127
                || !rule.media_types.iter().any(|m| m == f.media_type)
            {
                return Ok(self.end_pick(Selection::Failed(Refusal::Denied)));
            }
            if f.bytes == 0 || f.bytes > u64::from(rule.file_bytes) {
                return Ok(self.end_pick(Selection::Failed(Refusal::Budget)));
            }
            bytes += f.bytes;
        }
        if let Err(reason) = self.capacity(t.owner, |u, l| {
            u.held + offered.len() as u32 <= l.files
                && u64::from(u.bytes) + bytes <= u64::from(l.bytes)
        }) {
            return Ok(self.end_pick(Selection::Failed(reason)));
        }
        // Preflight all generations so a failed batch never publishes a prefix.
        if self.serial.checked_add(offered.len() as u64 + 1).is_none() {
            return Ok(self.end_pick(Selection::Failed(Refusal::Exhausted)));
        }
        let first = self.actors[&t.owner].rows;
        if ids {
            let Some(last) = first.checked_add(offered.len() as u64) else {
                return Ok(self.end_pick(Selection::Failed(Refusal::Exhausted)));
            };
            self.actors.get_mut(&t.owner).unwrap().rows = last;
        }
        let ticket = self.mint(t.owner)?;
        let mut rows = Vec::new();
        for (offset, f) in offered.iter().enumerate() {
            let id = self.mint(t.owner)?;
            let file = File(id);
            self.files.insert(
                file,
                Held {
                    state: FileState::Candidate,
                    bytes: f.bytes as u32,
                },
            );
            rows.push(Row {
                file_field: field.clone(),
                name: name.then(|| f.display_name.to_owned()),
                size: size.then_some(f.bytes as u32),
                media_type: media.then(|| f.media_type.to_owned()),
                file,
                selection_id: ids.then(|| {
                    format!(
                        "row-{}-{}",
                        t.owner.scope.public_namespace,
                        first + offset as u64 + 1
                    )
                }),
            });
        }
        self.picker = Some(Picker {
            ticket,
            until,
            delivering: true,
        });
        Ok(Delta::observe(Observation::Selection(
            ticket,
            Selection::Candidate(rows),
        )))
    }

    fn end_pick(&mut self, result: Selection) -> Delta {
        let t = self.picker.take().expect("single live picker").ticket;
        for h in self.files.values_mut() {
            if h.state == FileState::Candidate {
                h.state = FileState::Retiring
            }
        }
        Delta {
            command: Some(Command::RestoreFocus(t)),
            observation: Some(Observation::Selection(t, result)),
        }
    }

    pub(super) fn expire_picker(&mut self) -> Delta {
        let ticket = self.picker.as_ref().unwrap().ticket;
        let mut delta = self.end_pick(Selection::Failed(Refusal::Unavailable));
        if !self.actors[&ticket.owner].live {
            delta.command = Some(Command::ClosePicker(ticket));
            delta.observation = None;
        }
        delta
    }

    pub(super) fn dismiss(&mut self, t: Ticket) -> Delta {
        if self.picker.as_ref().is_some_and(|p| p.ticket == t) {
            self.end_pick(Selection::Cancelled)
        } else {
            Delta::default()
        }
    }

    pub(super) fn delivering(&self, t: Ticket) -> bool {
        self.picker
            .as_ref()
            .is_some_and(|p| p.ticket == t && p.delivering)
    }

    pub(super) fn deliver(&mut self, t: Ticket, frame: Frame, retained: &[File]) -> Result<Delta> {
        if !self.delivering(t) {
            return Ok(Delta::default());
        }
        if frame == Frame::Partial {
            return Ok(self.retire(t.owner));
        }
        if frame == Frame::Rejected
            || retained.len() > 8
            || retained.iter().enumerate().any(|(i, f)| {
                f.0.owner != t.owner
                    || retained[..i].contains(f)
                    || !self
                        .files
                        .get(f)
                        .is_some_and(|h| h.state == FileState::Candidate)
            })
        {
            return Ok(self.end_pick(Selection::Failed(Refusal::Protocol)));
        }
        let old: Vec<_> = self
            .files
            .iter()
            .filter(|(f, h)| f.0.owner == t.owner && h.state == FileState::Accepted)
            .map(|(f, _)| *f)
            .collect();
        for f in old {
            self.release(f)
        }
        for f in retained {
            self.files.get_mut(f).unwrap().state = FileState::Accepted
        }
        let mut delta = self.end_pick(Selection::Cancelled);
        delta.observation = Some(Observation::Published(t));
        Ok(delta)
    }

    pub(super) fn release(&mut self, file: File) {
        if let Some(h) = self.files.get_mut(&file)
            && h.state == FileState::Accepted
        {
            h.state = FileState::Retiring;
            for a in self.actions.values_mut() {
                a.invalidate(file)
            }
            for j in self.jobs.values_mut() {
                if j.file == Some(file) {
                    j.cancel()
                }
            }
        }
    }

    pub fn live(&self, owner: Owner, file: File) -> bool {
        file.0.owner == owner
            && self
                .files
                .get(&file)
                .is_some_and(|h| h.state == FileState::Accepted)
    }

    pub(super) fn dropped(&mut self, f: File) -> Delta {
        if self
            .files
            .get(&f)
            .is_some_and(|h| h.state == FileState::Dropping)
        {
            self.files.remove(&f);
        }
        Delta::default()
    }

    pub(super) fn save(
        &mut self,
        o: Owner,
        op: &str,
        g: Gesture,
        name: &str,
        text: &str,
    ) -> Result<Delta> {
        self.activate(g)?;
        let rule = self.actors[&o]
            .binding
            .save
            .as_ref()
            .ok_or(Refusal::Denied)?;
        if op != rule.operation || !save_name(name) {
            return Err(Refusal::Denied);
        }
        if text.len() > rule.max_bytes as usize
            || rule
                .max_units
                .is_some_and(|max| text.encode_utf16().count() > max as usize)
        {
            return Err(Refusal::Budget);
        }
        self.capacity(o, |u, l| u.urls < l.urls)?;
        let until = self.deadline(rule.timeout);
        let t = self.mint(o)?;
        self.saves.insert(
            t,
            Export {
                until,
                issued: false,
            },
        );
        Ok(Delta::command(Command::Save(t)))
    }
    pub(super) fn saved(&mut self, t: Ticket, issued: bool) -> Delta {
        if let Some(save) = self.saves.get_mut(&t)
            && !save.issued
        {
            if !issued {
                return self.expire_save(t);
            }
            save.issued = true;
            return Delta::observe(Observation::SaveResult(t, true));
        }
        Delta::default()
    }
    pub(super) fn consume(&mut self, t: Ticket) -> Delta {
        if self.saves.get(&t).is_some_and(|s| s.issued) {
            return self.expire_save(t);
        }
        Delta::default()
    }
    pub(super) fn expire_save(&mut self, t: Ticket) -> Delta {
        let s = self.saves.remove(&t).unwrap();
        Delta {
            command: Some(Command::RevokeUrl(t)),
            observation: (!s.issued && self.actors[&t.owner].live)
                .then_some(Observation::SaveResult(t, false)),
        }
    }
}
