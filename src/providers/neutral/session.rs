//! Host-owned continuity data. Provider instances receive only the admitted
//! Boolean status facet, never principal, tenant or credential material.
use super::{Error, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    Paused,
    Retired,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub principal: String,
    // Nullable, but not omittable: the host snapshot has four exact fields.
    #[serde(deserialize_with = "Option::<String>::deserialize")]
    pub tenant: Option<String>,
    pub generation: String,
    pub status: Status,
}

impl Snapshot {
    pub fn validate(&self) -> Result<()> {
        for value in [
            Some(&self.principal),
            self.tenant.as_ref(),
            Some(&self.generation),
        ]
        .into_iter()
        .flatten()
        {
            if value.is_empty()
                || value.len() > crate::limits::provider_session_text_bytes()
                || value.chars().any(char::is_control)
            {
                return Err(Error::Value);
            }
        }
        Ok(())
    }

    /// Any identity, generation or status replacement requires a fresh mount.
    /// A notification cannot relabel existing actors or provider instances.
    pub fn continues(&self, next: &Self) -> bool {
        self.validate().is_ok()
            && next.validate().is_ok()
            && self.status == Status::Active
            && self == next
    }
}
