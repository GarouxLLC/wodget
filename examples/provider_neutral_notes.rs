//! Run with a built compiler path, owned output directory, delivery, trust, session.
#[path = "provider-neutral/driver.rs"]
mod driver;
#[path = "provider-neutral/fixture.rs"]
mod fixture;
#[path = "provider-neutral/service.rs"]
mod service;
use std::{io, net::TcpListener, path::Path};
use wodget::providers::neutral::abi::{Delivery, Trust};

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [compiler, workspace, delivery, trust, session] = args.as_slice() else {
        return Err(io::Error::other(
            "usage: provider_neutral_notes COMPILER OUT runtime|bundled trusted_host|confined_adapter anonymous|session",
        ));
    };
    let delivery = match delivery.as_str() {
        "runtime" => Delivery::Runtime,
        "bundled" => Delivery::Bundled,
        _ => return Err(io::Error::other("invalid delivery")),
    };
    let trust = match trust.as_str() {
        "trusted_host" => Trust::TrustedHost,
        "confined_adapter" => Trust::ConfinedAdapter,
        _ => return Err(io::Error::other("invalid trust")),
    };
    let session = match session.as_str() {
        "anonymous" => false,
        "session" => true,
        _ => return Err(io::Error::other("invalid session mode")),
    };
    let api = TcpListener::bind(("127.0.0.1", 0))?;
    let origin = format!("http://{}", api.local_addr()?);
    let fixture = fixture::Fixture::new(&origin, delivery, trust);
    println!(
        "Preparing fixed synthetic operator approval for {origin}; no production policy is generated."
    );
    let mut artifacts = driver::compile(Path::new(compiler), Path::new(workspace), &fixture)?;
    driver::install_host(&mut artifacts, &fixture, &origin, session);
    let site = Path::new(workspace).join("site");
    artifacts.write_to(&site)?;
    let service = service::Service::start(api)?;
    let web = TcpListener::bind(("127.0.0.1", 0))?;
    println!(
        "Portable notes: http://{}/ (Ctrl+C to stop)",
        web.local_addr()?
    );
    println!(
        "{} synthetic requests so far; inputs, CLI bundle and hosted site retained in {}",
        service.requests().len(),
        workspace
    );
    wodget::server::serve_listener(site, web)
}
