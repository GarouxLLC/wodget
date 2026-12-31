use super::*;

/// Configuration facts lowered from one independently approved review.
/// Zero disables a budget. Every enabled ceiling must fit the mount.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "binding-codec",
    derive(serde::Serialize, serde::Deserialize)
)]
#[cfg_attr(feature = "binding-codec", serde(deny_unknown_fields))]
pub struct Limits {
    pub files: u32,
    pub bytes: u32,
    pub read_bytes: u32,
    pub reads: u32,
    pub save_bytes: u32,
    pub urls: u32,
    pub controls: u32,
    pub bodies: u32,
    pub grants: u32,
    pub reservations: u32,
    pub dispatches: u32,
    pub attempted_bytes: u32,
}
impl Limits {
    pub(super) fn valid(self) -> bool {
        self.files <= 8
            && self.bytes <= 41_943_040
            && self.read_bytes <= 41_943_040
            && self.reads <= 8
            && self.save_bytes <= 10_485_760
            && self.urls <= 8
            && self.controls <= 8
            && self.bodies <= 3
            && self.grants <= 8
            && self.reservations <= 16
            && self.dispatches <= 64
            && self.attempted_bytes <= 83_886_080
    }
    fn fits(self, m: Self) -> bool {
        self.files <= m.files
            && self.bytes <= m.bytes
            && self.read_bytes <= m.read_bytes
            && self.reads <= m.reads
            && self.save_bytes <= m.save_bytes
            && self.urls <= m.urls
            && self.controls <= m.controls
            && self.bodies <= m.bodies
            && self.grants <= m.grants
            && self.reservations <= m.reservations
            && self.dispatches <= m.dispatches
            && self.attempted_bytes <= m.attempted_bytes
    }
}

#[cfg_attr(
    feature = "binding-codec",
    derive(serde::Serialize, serde::Deserialize)
)]
#[cfg_attr(feature = "binding-codec", serde(deny_unknown_fields))]
pub struct PickerRule {
    pub file_field: String,
    pub name: bool,
    pub size: bool,
    pub media: bool,
    pub operation: String,
    pub multiple: bool,
    pub media_types: Vec<String>,
    pub file_bytes: u32,
    pub timeout: u32,
    pub row_ids: bool,
}

#[cfg_attr(
    feature = "binding-codec",
    derive(serde::Serialize, serde::Deserialize)
)]
#[cfg_attr(feature = "binding-codec", serde(deny_unknown_fields))]
pub struct TextRule {
    pub operation: String,
    pub file_bytes: u32,
    pub max_bytes: u32,
    pub max_units: Option<u32>,
    pub timeout: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "binding-codec",
    derive(serde::Serialize, serde::Deserialize)
)]
#[cfg_attr(feature = "binding-codec", serde(deny_unknown_fields))]
pub enum Kind {
    Direct,
    Prepare,
    Put,
    Confirm,
    Query,
    Mutation,
    Read,
    Release,
}

impl Kind {
    pub(super) fn body(self) -> bool {
        matches!(self, Self::Direct | Self::Put)
    }
    pub(super) fn writes(self) -> bool {
        !matches!(self, Self::Query | Self::Read | Self::Release)
    }
    pub(super) fn file(self) -> bool {
        !matches!(self, Self::Query | Self::Mutation)
    }
    pub(super) fn account(self, u: &mut Usage) {
        match self {
            Self::Release => (),
            Self::Read => u.reads += 1,
            Self::Direct | Self::Put => u.bodies += 1,
            _ => u.controls += 1,
        }
    }
}

/// The fingerprint covers all approved route, header, disclosure, credential
/// and response rules. No caller can supply an alternate URL at issue.
#[cfg_attr(
    feature = "binding-codec",
    derive(serde::Serialize, serde::Deserialize)
)]
#[cfg_attr(feature = "binding-codec", serde(deny_unknown_fields))]
pub struct Step {
    pub kind: Kind,
    pub fingerprint: Digest,
    pub request_bytes: u32,
    pub response_bytes: u32,
    pub timeout: u32,
    pub statuses: Vec<u16>,
}
#[cfg_attr(
    feature = "binding-codec",
    derive(serde::Serialize, serde::Deserialize)
)]
#[cfg_attr(feature = "binding-codec", serde(deny_unknown_fields))]
pub struct Binding {
    pub actor: String,
    pub purpose: String,
    pub plan: Digest,
    pub mount: Limits,
    pub limits: Limits,
    pub picker: Option<PickerRule>,
    pub read: Option<TextRule>,
    pub save: Option<TextRule>,
    pub release: Option<String>,
    pub network: BTreeMap<String, Vec<Step>>,
    pub actions: BTreeMap<String, Vec<String>>,
    pub grant_seconds: u32,
    pub attempt_seconds: u32,
}

impl Binding {
    pub(super) fn valid(&self) -> bool {
        let text = |t: &TextRule| {
            !t.operation.is_empty()
                && t.max_bytes > 0
                && t.max_bytes <= t.file_bytes
                && t.max_units != Some(0)
                && (1..=120).contains(&t.timeout)
        };
        if self.actor.is_empty()
            || self.purpose.is_empty()
            || !self.limits.fits(self.mount)
            || self.network.len() > 32
            || self.actions.len() > 256
            || !(1..=120).contains(&self.attempt_seconds)
            || self.picker.as_ref().is_some_and(|p| {
                p.operation.is_empty()
                    || p.file_field.is_empty()
                    || p.media_types.is_empty()
                    || p.media_types.len() > 16
                    || p.file_bytes == 0
                    || p.file_bytes > self.limits.bytes
                    || !(1..=120).contains(&p.timeout)
            })
            || self.read.as_ref().is_some_and(|r| {
                !text(r)
                    || self
                        .picker
                        .as_ref()
                        .is_none_or(|p| r.file_bytes > p.file_bytes)
                    || r.file_bytes > self.limits.read_bytes
            })
            || self
                .save
                .as_ref()
                .is_some_and(|s| !text(s) || s.file_bytes > self.limits.save_bytes)
            || (self.release.is_some() && self.picker.is_none())
        {
            return false;
        }
        let mut ports = std::collections::BTreeSet::new();
        for n in self
            .network
            .keys()
            .chain(self.release.iter())
            .chain(self.picker.iter().map(|p| &p.operation))
            .chain(self.read.iter().map(|p| &p.operation))
            .chain(self.save.iter().map(|p| &p.operation))
        {
            if n.is_empty() || !ports.insert(n) {
                return false;
            }
        }
        self.network.values().all(|steps| {
            use Kind::*;
            if steps.len() > 3 {
                return false;
            }
            let kinds = steps.iter().map(|s| s.kind).collect::<Vec<_>>();
            let shape = match kinds.as_slice() {
                [Direct] => self.picker.is_some(),
                [Prepare, Put, Confirm] => {
                    self.picker.is_some() && (1..=300).contains(&self.grant_seconds)
                }
                [Query] | [Mutation] => true,
                _ => false,
            };
            shape
                && steps.iter().all(|s| {
                    (1..=120).contains(&s.timeout)
                        && s.request_bytes > 0
                        && (1..=32768).contains(&s.response_bytes)
                        && !s.statuses.is_empty()
                        && s.statuses.len() <= 3
                        && s.statuses
                            .iter()
                            .all(|v| matches!(v, 200 | 201) || *v == 204 && s.kind == Put)
                })
        })
    }
}
