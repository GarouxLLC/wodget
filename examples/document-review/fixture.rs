//! Loopback-only fixture for this exact Wodget program. No user paths, bytes or targets.
#[path = "pdf.rs"]
mod pdf;

use serde_json::json;
use std::{
    collections::BTreeMap,
    io::{self, BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::Duration,
};
use wodget::{check, parser, web};

pub fn app() -> wodget::artifacts::Artifacts {
    let program = parser::parse(include_str!("app.wodget")).unwrap();
    let policy: check::Policy = serde_json::from_str(include_str!("policy.json")).unwrap();
    let checked = check::check_profile(&program, &policy, web::profile::Profile::Uix1).unwrap();
    web::emit_with_chrome(
        &checked,
        &web::Chrome {
            after_app: include_str!("fixture.html").trim().into(),
            css: include_str!("fixture.css").trim().into(),
            ..Default::default()
        },
    )
}

struct Response {
    mime: &'static str,
    headers: String,
    body: String,
}
type Routes = BTreeMap<String, Response>;

fn serve(listener: TcpListener, routes: Routes) {
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = respond(stream, &routes);
        }
    });
}

fn respond(mut stream: TcpStream, routes: &Routes) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut request = Vec::new();
    let mut reader = BufReader::new(&stream);
    while request.len() < 8192 && !request.ends_with(b"\r\n\r\n") {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            return Ok(());
        }
        request.extend_from_slice(buf);
        let len = buf.len();
        reader.consume(len);
    }
    let text = String::from_utf8_lossy(&request);
    let route = text
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("GET "))
        .and_then(|line| line.strip_suffix(" HTTP/1.1"))
        .and_then(|path| routes.get(path));
    let Some(response) = route else {
        return stream.write_all(
            b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        );
    };
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n{}\r\n{}",
        response.mime,
        response.body.len(),
        response.headers,
        response.body
    )
}

pub fn start(test_script: Option<&str>) -> io::Result<String> {
    let site = TcpListener::bind(("127.0.0.1", 0))?;
    let docs = TcpListener::bind(("127.0.0.1", 0))?;
    let parent = format!("http://{}", site.local_addr()?);
    let origin = format!("http://{}", docs.local_addr()?);
    let mut documents = Routes::new();
    let mut slots = json!({});
    for revision in ["R0", "R1", "R2"] {
        let path = format!("/v1/documents/marsh/revisions/{revision}");
        let pdf = pdf::survey(revision);
        let mut links = json!({});
        for (kind, endpoint, disposition) in [
            ("preview", "preview.pdf", "inline"),
            ("view", "view", "inline"),
            ("download", "download", "attachment"),
        ] {
            if revision == "R0" && kind == "preview" {
                continue;
            }
            let ancestors = if kind == "preview" { &parent } else { "'none'" };
            let route = format!("{path}/{endpoint}");
            links[kind] = json!(format!("{origin}{route}"));
            documents.insert(route, Response {
                mime: "application/pdf",
                headers: format!("Content-Security-Policy: frame-ancestors {ancestors}\r\nContent-Disposition: {disposition}; filename=\"marsh-{revision}.pdf\"\r\n"),
                body: pdf.clone(),
            });
        }
        links["title"] = json!(format!("Salt marsh survey, revision {revision}"));
        slots[format!("observe_{}", revision.to_lowercase())] = links;
    }
    let mut out = app().files;
    let html = out.get_mut("index.html").unwrap();
    // Add the one loopback document origin to this fixture envelope only.
    assert_eq!(html.matches("object-src 'none'").count(), 1);
    *html = html.replace(
        "object-src 'none'",
        &format!("object-src 'none'; frame-src {origin}"),
    );
    if let Some(script) = test_script {
        html.push_str(include_str!("journey.html").trim());
        out.insert("journey.mjs".into(), script.into());
    }
    out.insert(
        "fixture.mjs".into(),
        include_str!("fixture.mjs").replace("__FIXTURE_ROUTES__", &slots.to_string()),
    );
    let mut routes = Routes::new();
    for (path, body) in out {
        let mime = match path.as_str() {
            "index.html" => "text/html; charset=utf-8",
            "app.css" => "text/css",
            "ses.js" | "app.js" | "fixture.mjs" | "journey.mjs" => "text/javascript",
            _ => continue,
        };
        let path = if path == "index.html" {
            "/".into()
        } else {
            format!("/{path}")
        };
        routes.insert(
            path,
            Response {
                mime,
                headers: "Content-Security-Policy: frame-ancestors 'none'\r\n".into(),
                body,
            },
        );
    }
    serve(docs, documents);
    serve(site, routes);
    Ok(parent)
}
