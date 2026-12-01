//! Reproducible table generation from pinned embedded inputs, without IO.
//! Jiff is used only as a TZif/POSIX transition parser. Its system/clock/timezone
//! discovery features are disabled; never call TimeZone::get or a system database.
use super::{Data, Error, Result, Tables, Transition, ZoneTable};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// Project-authored table mapping ISO 4217 3-letter currency codes to their
/// standard minor-unit decimal places (`None` where no minor unit applies).
const CURRENCIES: &[(&str, Option<u8>)] = &[
    ("AED", Some(2)),
    ("AFN", Some(2)),
    ("ALL", Some(2)),
    ("AMD", Some(2)),
    ("AOA", Some(2)),
    ("ARS", Some(2)),
    ("AUD", Some(2)),
    ("AWG", Some(2)),
    ("AZN", Some(2)),
    ("BAM", Some(2)),
    ("BBD", Some(2)),
    ("BDT", Some(2)),
    ("BHD", Some(3)),
    ("BIF", Some(0)),
    ("BMD", Some(2)),
    ("BND", Some(2)),
    ("BOB", Some(2)),
    ("BOV", Some(2)),
    ("BRL", Some(2)),
    ("BSD", Some(2)),
    ("BTN", Some(2)),
    ("BWP", Some(2)),
    ("BYN", Some(2)),
    ("BZD", Some(2)),
    ("CAD", Some(2)),
    ("CDF", Some(2)),
    ("CHE", Some(2)),
    ("CHF", Some(2)),
    ("CHW", Some(2)),
    ("CLF", Some(4)),
    ("CLP", Some(0)),
    ("CNY", Some(2)),
    ("COP", Some(2)),
    ("COU", Some(2)),
    ("CRC", Some(2)),
    ("CUP", Some(2)),
    ("CVE", Some(2)),
    ("CZK", Some(2)),
    ("DJF", Some(0)),
    ("DKK", Some(2)),
    ("DOP", Some(2)),
    ("DZD", Some(2)),
    ("EGP", Some(2)),
    ("ERN", Some(2)),
    ("ETB", Some(2)),
    ("EUR", Some(2)),
    ("FJD", Some(2)),
    ("FKP", Some(2)),
    ("GBP", Some(2)),
    ("GEL", Some(2)),
    ("GHS", Some(2)),
    ("GIP", Some(2)),
    ("GMD", Some(2)),
    ("GNF", Some(0)),
    ("GTQ", Some(2)),
    ("GYD", Some(2)),
    ("HKD", Some(2)),
    ("HNL", Some(2)),
    ("HTG", Some(2)),
    ("HUF", Some(2)),
    ("IDR", Some(2)),
    ("ILS", Some(2)),
    ("INR", Some(2)),
    ("IQD", Some(3)),
    ("IRR", Some(2)),
    ("ISK", Some(0)),
    ("JMD", Some(2)),
    ("JOD", Some(3)),
    ("JPY", Some(0)),
    ("KES", Some(2)),
    ("KGS", Some(2)),
    ("KHR", Some(2)),
    ("KMF", Some(0)),
    ("KPW", Some(2)),
    ("KRW", Some(0)),
    ("KWD", Some(3)),
    ("KYD", Some(2)),
    ("KZT", Some(2)),
    ("LAK", Some(2)),
    ("LBP", Some(2)),
    ("LKR", Some(2)),
    ("LRD", Some(2)),
    ("LSL", Some(2)),
    ("LYD", Some(3)),
    ("MAD", Some(2)),
    ("MDL", Some(2)),
    ("MGA", Some(2)),
    ("MKD", Some(2)),
    ("MMK", Some(2)),
    ("MNT", Some(2)),
    ("MOP", Some(2)),
    ("MRU", Some(2)),
    ("MUR", Some(2)),
    ("MVR", Some(2)),
    ("MWK", Some(2)),
    ("MXN", Some(2)),
    ("MXV", Some(2)),
    ("MYR", Some(2)),
    ("MZN", Some(2)),
    ("NAD", Some(2)),
    ("NGN", Some(2)),
    ("NIO", Some(2)),
    ("NOK", Some(2)),
    ("NPR", Some(2)),
    ("NZD", Some(2)),
    ("OMR", Some(3)),
    ("PAB", Some(2)),
    ("PEN", Some(2)),
    ("PGK", Some(2)),
    ("PHP", Some(2)),
    ("PKR", Some(2)),
    ("PLN", Some(2)),
    ("PYG", Some(0)),
    ("QAR", Some(2)),
    ("RON", Some(2)),
    ("RSD", Some(2)),
    ("RUB", Some(2)),
    ("RWF", Some(0)),
    ("SAR", Some(2)),
    ("SBD", Some(2)),
    ("SCR", Some(2)),
    ("SDG", Some(2)),
    ("SEK", Some(2)),
    ("SGD", Some(2)),
    ("SHP", Some(2)),
    ("SLE", Some(2)),
    ("SOS", Some(2)),
    ("SRD", Some(2)),
    ("SSP", Some(2)),
    ("STN", Some(2)),
    ("SVC", Some(2)),
    ("SYP", Some(2)),
    ("SZL", Some(2)),
    ("THB", Some(2)),
    ("TJS", Some(2)),
    ("TMT", Some(2)),
    ("TND", Some(3)),
    ("TOP", Some(2)),
    ("TRY", Some(2)),
    ("TTD", Some(2)),
    ("TWD", Some(2)),
    ("TZS", Some(2)),
    ("UAH", Some(2)),
    ("UGX", Some(0)),
    ("USD", Some(2)),
    ("USN", Some(2)),
    ("UYI", Some(0)),
    ("UYU", Some(2)),
    ("UYW", Some(4)),
    ("UZS", Some(2)),
    ("VED", Some(2)),
    ("VES", Some(2)),
    ("VND", Some(0)),
    ("VUV", Some(0)),
    ("WST", Some(2)),
    ("XAD", Some(2)),
    ("XAF", Some(0)),
    ("XAG", None),
    ("XAU", None),
    ("XBA", None),
    ("XBB", None),
    ("XBC", None),
    ("XBD", None),
    ("XCD", Some(2)),
    ("XCG", Some(2)),
    ("XDR", None),
    ("XOF", Some(0)),
    ("XPD", None),
    ("XPF", Some(0)),
    ("XPT", None),
    ("XSU", None),
    ("XTS", None),
    ("XUA", None),
    ("XXX", None),
    ("YER", Some(2)),
    ("ZAR", Some(2)),
    ("ZMW", Some(2)),
    ("ZWG", Some(2)),
];
pub const CURRENCY_VERSION: &str = "ISO-4217-2026-09-17";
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
