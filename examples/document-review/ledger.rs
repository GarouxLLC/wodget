//! Single-writer, single synthetic tenant / editor / marsh / review ledger.
//! The caller holds the service lock and authenticates before every operation.
//! Only public facts are journaled. Staging descriptors never enter the journal.
use super::storage::nonce;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::PathBuf,
};
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Pending,
    Stored,
    Closing,
    Attached,
    Cancelled,
    Expired,
    Rejected,
}
use Phase::*;
#[derive(Clone, Serialize, Deserialize)]
pub struct Row {
    pub request: String,
    pub upload: String,
    pub revision: u64,
    pub phase: Phase,
    pub deadline: u64,
    pub size: usize,
    pub document: String,
    pub successor: Option<String>,
    predecessor: Option<(String, u64)>,
    reason: Option<Phase>,
}
impl Row {
    pub fn public(&self) -> Value {
        let retry = match self.phase {
            Pending | Stored | Closing => "wait",
            Cancelled | Expired | Rejected if self.successor.is_none() => "fenced_retry",
            _ => "never",
        };
        json!({"request":self.request,"upload":self.upload,"revision":self.revision,"phase":self.phase,"retry":retry,"document":self.document})
    }
    fn advance(&mut self, phase: Phase) {
        self.phase = phase;
        self.revision += 1;
    }
}
#[derive(Default, Clone, Serialize, Deserialize)]
struct State {
    rows: Vec<Row>,
    reviews: BTreeMap<String, Value>,
    sequence: u64,
}
pub struct Ledger {
    dir: PathBuf,
    state: State,
    snapshots: BTreeMap<String, (u64, Vec<Value>)>,
}
impl Ledger {
    pub fn open(dir: PathBuf) -> Self {
        fs::create_dir_all(&dir).unwrap();
        let path = fs::read_dir(&dir)
            .unwrap()
            .map(|f| f.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "journal"))
            .max();
        let state = path
            .map(|p| serde_json::from_slice(&fs::read(p).unwrap()).expect("corrupt local ledger"))
            .unwrap_or_default();
        Self {
            dir,
            state,
            snapshots: BTreeMap::new(),
        }
    }
    // Publish a complete snapshot by rename. A crash before rename leaves the old state.
    fn persist(&mut self, mut next: State) -> Option<()> {
        next.sequence += 1;
        let temp = self.dir.join("writing.tmp");
        let mut f = File::create(&temp).ok()?;
        f.write_all(&serde_json::to_vec(&next).ok()?).ok()?;
        f.sync_all().ok()?;
        drop(f);
        fs::rename(
            temp,
            self.dir.join(format!("{:020}.journal", next.sequence)),
        )
        .ok()?;
        self.state = next;
        Some(())
    }
    pub fn rows(&self) -> &[Row] {
        &self.state.rows
    }
    pub fn row(&self, request: &str) -> Option<&Row> {
        self.rows().iter().find(|r| r.request == request)
    }
    pub fn prepare(
        &mut self,
        request: &str,
        size: usize,
        now: u64,
        prior: Option<(String, u64)>,
    ) -> Option<Row> {
        if let Some(r) = self.row(request) {
            return (r.predecessor == prior
                && r.size == size
                && r.phase == Pending
                && now < r.deadline)
                .then(|| r.clone());
        }
        if self.rows().len() >= 64
            || !(1..=65536).contains(&size)
            || self
                .rows()
                .iter()
                .filter(|r| matches!(r.phase, Pending | Stored | Closing))
                .count()
                >= 4
        {
            return None;
        }
        let mut next = self.state.clone();
        if let Some((id, version)) = &prior {
            let old = next.rows.iter_mut().find(|r| r.request == *id)?;
            if old.revision != *version || old.public()["retry"] != "fenced_retry" {
                return None;
            }
            old.successor = Some(request.to_owned());
            old.revision += 1;
        }
        let row = Row {
            request: request.into(),
            upload: nonce(),
            revision: 1,
            phase: Pending,
            deadline: now + 90,
            size,
            document: String::new(),
            successor: None,
            predecessor: prior,
            reason: None,
        };
        next.rows.push(row.clone());
        self.persist(next)?;
        Some(row)
    }
    pub fn close(&mut self, id: &str, reason: Phase) -> Option<()> {
        if !matches!(reason, Cancelled | Expired | Rejected) {
            return None;
        }
        let mut next = self.state.clone();
        let r = next.rows.iter_mut().find(|r| r.request == id)?;
        if matches!(r.phase, Pending | Stored) {
            r.advance(Closing);
            r.reason = Some(reason);
            self.persist(next)?;
        }
        Some(())
    }
    pub fn sweep(&mut self, now: u64) -> Option<()> {
        let mut next = self.state.clone();
        let mut changed = false;
        for row in &mut next.rows {
            if row.phase == Closing {
                row.advance(row.reason?);
                changed = true;
            } else if matches!(row.phase, Pending | Stored) && now >= row.deadline {
                row.reason = Some(Expired);
                row.advance(Closing);
                changed = true;
            }
        }
        if changed {
            self.persist(next)?;
        }
        Some(())
    }
    // Content admission for this reference deployment is an exact binary allowlist.
    pub fn stage(&mut self, id: &str, bytes: &[u8], now: u64) -> Option<()> {
        let mut next = self.state.clone();
        let row = next
            .rows
            .iter_mut()
            .find(|r| r.request == id && r.phase == Pending && now < r.deadline)?;
        if bytes.len() != row.size || bytes != super::sample() {
            return self.close(id, Rejected);
        }
        let mut file = File::options()
            .create_new(true)
            .write(true)
            .open(self.dir.join(&row.upload))
            .ok()?;
        file.write_all(bytes).ok()?;
        file.sync_all().ok()?;
        row.advance(Stored);
        self.persist(next)
    }
    pub fn confirm(&mut self, id: &str, upload: &str, now: u64) -> Option<Row> {
        let mut next = self.state.clone();
        let index = next
            .rows
            .iter()
            .position(|r| r.request == id && r.upload == upload)?;
        if next.rows[index].phase == Attached {
            return Some(next.rows[index].clone());
        }
        let number = next.rows.iter().filter(|r| r.phase == Attached).count() + 2;
        let row = &mut next.rows[index];
        if row.phase != Stored || now >= row.deadline || self.verified(row).is_none() {
            return None;
        }
        row.document = format!("R{number}");
        row.advance(Attached);
        let result = row.clone();
        self.persist(next)?;
        Some(result)
    }
    fn verified(&self, r: &Row) -> Option<Vec<u8>> {
        let bytes = fs::read(self.dir.join(&r.upload)).ok()?;
        (bytes.len() == r.size && bytes == super::sample()).then_some(bytes)
    }
    pub fn is_published(&self, revision: &str) -> bool {
        self.rows()
            .iter()
            .any(|r| r.phase == Attached && r.document == revision)
    }
    pub fn published(&self, revision: &str) -> Option<Vec<u8>> {
        self.verified(
            self.rows()
                .iter()
                .find(|r| r.phase == Attached && r.document == revision)?,
        )
    }
    pub fn clean(&self) {
        for row in self
            .rows()
            .iter()
            .filter(|r| matches!(r.phase, Cancelled | Expired | Rejected))
        {
            let _ = fs::remove_file(self.dir.join(&row.upload));
        }
    }
    pub fn invalidate_cursors(&mut self) {
        self.snapshots.clear();
    }
    pub fn page(&mut self, query: &Value, now: u64) -> Option<Value> {
        let request = query["request"].as_str()?;
        let upload = query["upload"].as_str()?;
        let cursor = query["cursor"].as_str()?;
        if query["parent"] != "marsh"
            || [request, upload, cursor]
                .iter()
                .filter(|s| !s.is_empty())
                .count()
                > 1
        {
            return None;
        }
        self.snapshots.retain(|_, (until, _)| *until > now);
        let mut rows: Vec<_> = if cursor.is_empty() {
            self.rows()
                .iter()
                .rev()
                .filter(|r| {
                    (request.is_empty() || r.request == request)
                        && (upload.is_empty() || r.upload == upload)
                })
                .map(Row::public)
                .collect()
        } else {
            self.snapshots.remove(cursor)?.1
        };
        let mut next = String::new();
        if rows.len() > 2 {
            if self.snapshots.len() >= 16 {
                return None;
            }
            next = nonce();
            self.snapshots
                .insert(next.clone(), (now + 60, rows.split_off(2)));
        }
        Some(json!({"entries":rows,"cursor":next,"ticket":""}))
    }
    pub fn review(&mut self, input: &Value, approve: bool) -> Option<Value> {
        let revision = input["revision"].as_str()?;
        let head = self
            .rows()
            .iter()
            .filter(|r| r.phase == Attached)
            .max_by_key(|r| r.document[1..].parse::<u64>().unwrap())
            .map_or("R1", |r| &r.document);
        if input["parent"] != "marsh"
            || revision != head
            || !["reviewer", "notes"].iter().all(|k| {
                input[k]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty() && s.len() <= 2048)
            })
        {
            return Some(
                json!({"ok":false,"message":"Check the current revision and review fields."}),
            );
        }
        let mut next = self.state.clone();
        if next
            .reviews
            .get(revision)
            .is_some_and(|r| r["approved"] == true)
        {
            return Some(json!({"ok":false,"message":"This revision has already been approved."}));
        }
        next.reviews.insert(
            revision.to_string(),
            json!({"review":input,"approved":approve}),
        );
        self.persist(next)?;
        Some(json!({"ok":true,"message":if approve{"Approval recorded"}else{"Review saved"}}))
    }
}
