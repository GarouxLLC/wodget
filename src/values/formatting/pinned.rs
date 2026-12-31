//! Reproducible table generation from pinned embedded inputs, without IO.
//! Jiff is used only as a TZif/POSIX transition parser. Its system/clock/timezone
//! discovery features are disabled; never call TimeZone::get or a system database.
use super::{Data, Error, Result, Tables, Transition, ZoneTable};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

use wodget_dom_vocab::currency::CURRENCIES;
pub use wodget_dom_vocab::currency::CURRENCY_VERSION;
pub const TZDB_VERSION: &str = "2026e";
pub const START: i64 = -2208988800; // 1900-01-01T00:00:00Z inclusive
pub const END: i64 = 4133980800; // 2101-01-01T00:00:00Z exclusive
pub(super) const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
pub(super) const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

#[derive(Clone, Debug, Serialize)]
pub struct Artifact {
    pub schema_version: u32,
    pub profile: &'static str,
    pub locale: &'static str,
    pub tzdb_version: &'static str,
    pub currency_version: &'static str,
    pub source_hashes: BTreeMap<String, String>,
    pub months: [&'static str; 12],
    pub weekdays: [&'static str; 7],
    pub decimal_separator: &'static str,
    pub grouping_separator: &'static str,
    pub minus_sign: &'static str,
    pub tables: Tables,
}
impl Artifact {
    pub fn zone_valid(&self, zone: &str) -> bool {
        super::calendar::fixed_offset(zone).is_some() || self.tables.zones.contains_key(zone)
    }
    pub fn data(&self) -> Result<Data> {
        Data::new(self.tables.clone())
    }
    pub fn json(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|_| Error::InvalidInput)
    }
    pub fn digest(&self) -> Result<String> {
        Ok(hash(self.json()?.as_bytes()))
    }
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn currencies() -> Result<BTreeMap<String, Option<u8>>> {
    let mut result = BTreeMap::new();
    for &(code, digits) in CURRENCIES {
        if code.len() != 3 || !code.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(Error::InvalidInput);
        }
        if result.insert(code.to_owned(), digits).is_some() {
            return Err(Error::InvalidInput);
        }
    }
    if result.is_empty() {
        return Err(Error::InvalidInput);
    }
    Ok(result)
}
/// Only explicitly selected, exact-spelling IANA names enter the output. The
/// empty list is the default; utc and fixed offsets need no named-zone table.
pub fn generate(names: &[String]) -> Result<Artifact> {
    if names.len() > crate::limits::formatting_zones()
        || names
            .iter()
            .any(|name| name.len() > crate::limits::formatting_name_bytes())
        || names.iter().collect::<BTreeSet<_>>().len() != names.len()
        || jiff_tzdb::VERSION != Some(TZDB_VERSION)
    {
        return Err(Error::InvalidInput);
    }
    let start = jiff::Timestamp::from_second(START).map_err(|_| Error::InvalidInput)?;
    let currencies = currencies()?;
    let currency_bytes = serde_json::to_vec(&currencies).map_err(|_| Error::InvalidInput)?;
    let mut zones = BTreeMap::new();
    let mut source_hashes = BTreeMap::from([(
        format!("currencies/{CURRENCY_VERSION}"),
        hash(&currency_bytes),
    )]);
    for name in names {
        let (canonical, bytes) = jiff_tzdb::get(name)
            .filter(|(canonical, _)| canonical == name)
            .ok_or(Error::InvalidInput)?;
        let zone = jiff::tz::TimeZone::tzif(canonical, bytes).map_err(|_| Error::InvalidInput)?;
        let mut transitions = vec![];
        for transition in zone.following(start) {
            let at = transition.timestamp().as_second();
            if at >= END {
                break;
            }
            if transitions.len() >= crate::limits::formatting_transitions() {
                return Err(Error::TooLarge);
            }
            transitions.push(Transition {
                at,
                offset: transition.offset().seconds(),
            });
        }
        zones.insert(
            name.clone(),
            ZoneTable {
                initial_offset: zone.to_offset(start).seconds(),
                transitions,
            },
        );
        source_hashes.insert(format!("tzdb/{TZDB_VERSION}/{name}"), hash(bytes));
    }
    let tables = Tables {
        version: format!("UIX-13.v1/en-US/{CURRENCY_VERSION}/tzdb-{TZDB_VERSION}"),
        currencies,
        zones,
        start: START,
        end: END,
    };
    Data::new(tables.clone())?;
    Ok(Artifact {
        schema_version: 1,
        profile: "UIX-13.v1",
        locale: "en-US",
        tzdb_version: TZDB_VERSION,
        currency_version: CURRENCY_VERSION,
        source_hashes,
        months: MONTHS,
        weekdays: WEEKDAYS,
        decimal_separator: ".",
        grouping_separator: ",",
        minus_sign: "-",
        tables,
    })
}
