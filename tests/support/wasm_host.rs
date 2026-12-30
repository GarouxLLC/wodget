//! The same temporary runtime directory feeds packaging and the local server.
//! A staged-only broker must be identified before the first export check.
use std::path::Path;
use wodget::wasm::RuntimeCatalog;

pub fn catalog(dir: &Path) -> Option<RuntimeCatalog> {
    std::env::var_os("WODGET_TEST_STAGED_HOST")?;
    let mut catalog = RuntimeCatalog::builtin();
    for entry in [
        catalog.actor.as_mut().unwrap(),
        catalog.broker.as_mut().unwrap(),
    ] {
        let bytes = std::fs::read(dir.join(&entry.filename)).unwrap();
        entry.bytes = bytes.len();
        entry.sha256 = super::sha256_hex(&bytes);
    }
    catalog.broker.as_mut().unwrap().host_abi_version = Some(1);
    Some(catalog)
}
