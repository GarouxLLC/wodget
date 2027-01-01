//! Portable metadata and per-row action lookup. File identities never leave Rust.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(crate) struct Config {
    pub native: bool,
    pub file_field: String,
    pub label: String,
    pub multiple: bool,
    pub media: Vec<String>,
    pub max_files: u32,
    pub max_file: u32,
    pub max_bytes: u32,
    pub remove: Option<Removal>,
}
#[derive(Serialize, Deserialize)]
pub(crate) struct Removal {
    pub action: String,
    pub parameter: String,
    pub state: String,
    pub key: String,
    pub disabled: Option<author::Expr>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Selected {
    pub name: Option<String>,
    pub size: Option<u32>,
    pub media_type: Option<String>,
    pub selection_id: Option<String>,
    pub remove_enabled: bool,
}
impl From<&Row> for Selected {
    fn from(r: &Row) -> Self {
        Self {
            name: r.name.clone(),
            size: r.size,
            media_type: r.media_type.clone(),
            selection_id: r.selection_id.clone(),
            remove_enabled: false,
        }
    }
}

/// Strip path, control and directional override characters. A display name
/// never becomes a storage path, an identifier or an authority.
pub fn display_name(raw: &str) -> String {
    let leaf = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    let name: String = leaf
        .chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(256)
        .collect();
    let name = name.trim();
    if matches!(name, "" | "." | "..") || name.len() > 255 {
        "Selected file".into()
    } else {
        name.into()
    }
}
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Capacity {
    pub files: u32,
    pub bytes: u32,
    pub per_file: u32,
}

impl Session {
    /// Single-owner profile. The plan bounds the actor ceilings by the
    /// mount ceilings. Retiring files count until physical acknowledgement.
    pub fn capacity(&self) -> Capacity {
        let limits = &self.program.picker_ui;
        let used = self.usage();
        let bytes = limits.max_bytes.saturating_sub(used.bytes);
        let count = limits.max_files.saturating_sub(used.held);
        let files = count.min(bytes).min(if limits.multiple { 8 } else { 1 });
        Capacity {
            files,
            bytes,
            per_file: limits.max_file.min(bytes),
        }
    }

    pub(crate) fn picker_enabled(&self) -> Result<()> {
        // An upload owns its selection until settlement. A concurrent
        // picker deadline must never displace an outstanding network reply.
        if self.program.transport.is_some() && self.executing {
            return Err(Error::Busy);
        }
        if self.program.picker_ui.native && self.capacity().files == 0 {
            return Err(Error::Busy);
        }
        self.program.enabled(
            &self.program.disabled,
            &self.state,
            self.saved.as_ref().map(|s| s.action.as_str()),
        )
    }

    // The keyed list supplies order and membership. Only the broker's
    // original metadata and matching live file may back a control.
    fn projection(&self, c: Caller) -> Result<Vec<(File, Selected)>> {
        self.check(c)?;
        let ui = &self.program.picker_ui;
        let Some(removal) = &ui.remove else {
            return Ok(self.selected.clone());
        };
        let Some(Value::List(rows)) = self.state.get(&removal.state) else {
            return Err(Error::Stale);
        };
        let mut result = Vec::new();
        for (file, meta) in &self.selected {
            let Some(id) = &meta.selection_id else {
                continue;
            };
            let mut matches = rows.iter().enumerate().filter_map(|(index, row)| {
                let Value::Record(fields) = row else {
                    return None;
                };
                matches!(fields.get("selection_id"), Some(Value::Text(s)) if s == id)
                    .then_some((index, fields))
            });
            let Some((index, fields)) = matches.next() else {
                continue;
            };
            if matches.next().is_some()
                || !matches!(fields.get(&ui.file_field), Some(Value::File(f)) if f == file)
                || !self.core.live(c.owner, *file)
            {
                continue;
            }
            let locals = State::from([(removal.key.clone(), Value::Text(id.clone()))]);
            let mut row = meta.clone();
            // A local release keeps the last committed projection until
            // its ACK. Only a committed network await parks the controls.
            row.remove_enabled = !self
                .saved
                .as_ref()
                .is_some_and(|s| self.program.transport.is_some() && s.removal.is_none())
                && self.picker.is_none()
                && self
                    .program
                    .enabled_with_locals(
                        &removal.disabled,
                        &self.state,
                        &locals,
                        self.saved.as_ref().map(|s| s.action.as_str()),
                    )
                    .is_ok();
            result.push((index, *file, row));
        }
        result.sort_by_key(|r| r.0);
        Ok(result.into_iter().map(|(_, f, row)| (f, row)).collect())
    }

    pub fn selected(&self, c: Caller) -> Result<Vec<Selected>> {
        Ok(self
            .projection(c)?
            .into_iter()
            .map(|(_, row)| row)
            .collect())
    }

    pub fn remove(&mut self, c: Caller, now: Clock, id: &str) -> Result<Turn> {
        self.check(c)?;
        if !self.live || self.executing || self.pending.is_some() || self.picker.is_some() {
            return Err(Error::Busy);
        }
        let removal = self.program.picker_ui.remove.as_ref().ok_or(Error::Stale)?;
        let (file, row) = self
            .projection(c)?
            .into_iter()
            .find(|(_, r)| r.selection_id.as_deref() == Some(id))
            .ok_or(Error::Stale)?;
        if !row.remove_enabled {
            return Err(Error::Busy);
        }
        let name = removal.action.clone();
        let env = State::from([(removal.parameter.clone(), Value::Text(id.to_owned()))]);
        let d = self.apply(now, Event::Begin(&name))?;
        self.drive(now, d, Some((&name, env, Some(file))))
    }
}
