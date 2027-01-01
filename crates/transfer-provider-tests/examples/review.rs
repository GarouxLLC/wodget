//! Local-only service. Run via cargo run --example document-review.
#[path = "../../../examples/document-review/bundle.rs"]
mod bundle;
#[path = "../../../examples/document-review/delivery.rs"]
mod delivery;
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../../tests/support/browser_driver.rs"]
mod driver;
#[path = "../../../examples/document-review/ledger.rs"]
mod ledger;
#[path = "../../../examples/document-review/pdf.rs"]
mod pdf;
#[path = "../tests/support/storage.rs"]
mod storage;
#[path = "../tests/support/tls.rs"]
mod tls;
const APP: &str = "https://review.wodget.test";
const DOCS: &str = "https://documents.wodget.test";
fn sample() -> Vec<u8> {
    let mut bytes = pdf::survey("R2").into_bytes();
    bytes[10..14].copy_from_slice(&[255, 254, 128, 129]);
    bytes
}
#[path = "../../../examples/document-review/service.rs"]
mod service;
fn main() {
    let dir = std::env::current_dir()
        .unwrap()
        .join("test-output/document-review");
    let mut site = if std::env::args().nth(1).as_deref() == Some("--handoff") {
        let web = transfer_runtime::Path::WebSes;
        service::Site::with_review(
            dir.join("ledger"),
            web,
            true,
            true,
            bundle::handoff(web, true),
        )
    } else {
        service::Site::start(
            dir.join("ledger"),
            transfer_runtime::Path::WebSes,
            true,
            true,
        )
    };
    let profile = std::env::temp_dir().join(storage::nonce());
    println!("Local synthetic review. Close the dedicated browser window to stop.");
    site.launch(&profile, false).wait().unwrap();
    site.finish();
}
#[cfg(test)]
#[path = "../../../examples/document-review/acceptance.rs"]
mod acceptance;
#[cfg(test)]
#[path = "../../../examples/document-review/journey.rs"]
mod journey;
#[cfg(test)]
#[path = "../../../examples/document-review/qualification.rs"]
mod qualification;
