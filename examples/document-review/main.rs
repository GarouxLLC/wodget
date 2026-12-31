//! Run with cargo run --locked --example document-review.
mod fixture;

fn main() -> std::io::Result<()> {
    let url = fixture::start(None)?;
    println!("Local document review at {url}/ (Ctrl+C to stop)");
    loop {
        std::thread::park();
    }
}
