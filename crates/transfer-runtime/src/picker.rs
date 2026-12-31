//! Portable metadata and per-row action lookup. File identities never leave Rust.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(crate) struct Config {
    pub native: bool,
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
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Selected {
    pub name: Option<String>,
    pub size: Option<u32>,
    pub media_type: Option<String>,
    pub selection_id: Option<String>,
}
impl From<&Row> for Selected {
    fn from(r: &Row) -> Self {
        Self {
            name: r.name.clone(),
            size: r.size,
            media_type: r.media_type.clone(),
            selection_id: r.selection_id.clone(),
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
impl Session {
    pub fn selected(&self, c: Caller) -> Result<Vec<Selected>> {
        self.check(c)?;
        Ok(self.selected.iter().map(|(_, r)| r.clone()).collect())
    }
    pub fn remove(&mut self, c: Caller, now: Clock, id: &str) -> Result<Turn> {
        self.check(c)?;
        if !self.live || self.executing || self.pending.is_some() {
            return Err(Error::Busy);
        }
        let removal = self.program.picker_ui.remove.as_ref().ok_or(Error::Stale)?;
        let (file, _) = self
            .selected
            .iter()
            .find(|(_, r)| r.selection_id.as_deref() == Some(id))
            .ok_or(Error::Stale)?;
        let file = *file;
        if !self.core.live(c.owner, file) {
            return Err(Error::Stale);
        }
        let Some(Value::List(rows)) = self.state.get(&removal.state) else {
            return Err(Error::Stale);
        };
        let mut matches = rows.iter().filter(|row| {
            let Value::Record(fields) = row else {
                return false;
            };
            matches!(fields.get("selection_id"), Some(Value::Text(s)) if s == id)
        });
        if !matches.next().is_some_and(|v| v.holds(file)) || matches.next().is_some() {
            return Err(Error::Stale);
        }
        let name = removal.action.clone();
        let env = State::from([(removal.parameter.clone(), Value::Text(id.to_owned()))]);
        let d = self.apply(now, Event::Begin(&name))?;
        self.drive(now, d, Some((&name, env, Some(file))))
    }
}
