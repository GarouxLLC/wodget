//! Provider-neutral contracts and codecs. Pure data/model APIs only.
//! Runtime registration and operator approval are separate admission boundaries.
pub mod abi;
pub mod admission;
pub mod authoring;
pub mod binding;
pub mod build;
pub mod codec;
pub mod contract;
pub mod doc_markdown;
mod fetch_effects;
pub mod fetch_profile;
pub mod files;
pub mod javascript;
mod local_query;
pub mod material;
pub mod plans;
mod plans_javascript;
mod relays;
pub mod sankey;
pub mod schema;
pub mod session;
pub mod source;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Encoding,
    Version,
    Schema,
    Budget,
    Value,
    Identity,
    Phase,
}

pub type Result<T> = std::result::Result<T, Error>;

/// Identity bytes must not depend on Cargo feature unification enabling
/// serde_json/preserve_order in a consuming application.
fn canonical<T: serde::Serialize>(value: &T) -> Result<Vec<u8>> {
    let mut value = serde_json::to_value(value).map_err(|_| Error::Encoding)?;
    value.sort_all_objects();
    serde_json::to_vec(&value).map_err(|_| Error::Encoding)
}

/// A document of another ABI is a version error. This reads the parsed tree
/// before typed decoding: a superseded document carries members the typed form
/// rejects as unknown, and would otherwise be reported as `Schema` without ever
/// reaching the version comparison. A missing or non-text `abi` is left to typed
/// decoding.
pub(crate) fn expect_abi(tree: &serde_json::Value) -> Result<()> {
    match tree.get("abi") {
        Some(serde_json::Value::String(abi)) if abi != contract::ABI => Err(Error::Version),
        _ => Ok(()),
    }
}

/// The same rule for a container version: another integer `schema_version`
/// is a version error before typed decoding.
pub(crate) fn expect_version(tree: &serde_json::Value, version: u32) -> Result<()> {
    match tree
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
    {
        Some(found) if found != u64::from(version) => Err(Error::Version),
        _ => Ok(()),
    }
}

pub(crate) fn parse_tree(raw: &str, nodes: usize, items: usize) -> Result<serde_json::Value> {
    crate::values::wire::parse_tagged(raw, nodes, items).map_err(|error| match error.as_str() {
        "wire work budget" | "wire list budget" => Error::Budget,
        _ => Error::Encoding,
    })
}

#[cfg(test)]
mod identity_tests {
    #[test]
    fn canonical_objects_are_recursively_sorted_including_array_members() {
        #[derive(serde::Serialize)]
        struct Object {
            z: u32,
            a: u32,
        }
        #[derive(serde::Serialize)]
        struct Envelope {
            z: Vec<Object>,
            a: Object,
        }
        let bytes = super::canonical(&Envelope {
            z: vec![Object { z: 1, a: 2 }],
            a: Object { z: 3, a: 4 },
        })
        .unwrap();
        assert_eq!(
            std::str::from_utf8(&bytes).unwrap(),
            r#"{"a":{"a":4,"z":3},"z":[{"a":2,"z":1}]}"#
        );
    }
}
