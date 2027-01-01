//! Authenticated, bounded loopback document origin. Only the preview may be framed.
use super::{
    APP, DOCS,
    ledger::Ledger,
    pdf,
    storage::MIME,
    tls::{Request, Response},
};
use std::ops::Range;

pub struct Access {
    pub cookie: String,
    pub parent: String,
    pub until: u64,
    pub allowed: bool,
    pub downloads: bool,
    pub blocked: std::collections::BTreeSet<String>,
    pub reads: usize,
    pub traces: Vec<(String, u16)>,
    window: u64,
    count: usize,
}
impl Access {
    pub fn new(cookie: String, now: u64) -> Self {
        Self {
            cookie,
            parent: "marsh".into(),
            until: now + 1800,
            allowed: true,
            downloads: true,
            blocked: Default::default(),
            reads: 0,
            traces: vec![],
            window: now,
            count: 0,
        }
    }
    pub fn authorized(&self, parent: &str, t: u64) -> bool {
        self.allowed && self.parent == parent && t < self.until
    }
    pub fn available(&self, revision: &str, db: &Ledger) -> bool {
        !self.blocked.contains(revision)
            && (matches!(revision, "R0" | "R1") || db.is_published(revision))
    }
    // The list shown in the application and the delivery route must use
    // the same rules, including the download-only and rendition fixtures.
    pub fn permits(&self, revision: &str, action: &str, db: &Ledger) -> bool {
        if self.blocked.contains(revision)
            || !matches!(action, "preview.pdf" | "view" | "download")
            || (action == "download" && !self.downloads)
        {
            return false;
        }
        match revision {
            "Original" => action == "download",
            "Text" | "Image" | "R0" => action != "preview.pdf",
            "Office" | "R1" => true,
            _ => db.is_published(revision),
        }
    }
    pub fn serve(&mut self, r: &Request, db: &Ledger, t: u64) -> Response {
        let response = self.resolve(r, db, t);
        if r.target.starts_with("/v1/documents/") && self.traces.len() < 512 {
            let route = if r.target.starts_with("/v1/documents/marsh/revisions/")
                && !r.target.contains('?')
                && r.target.len() < 190
                && r.target
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"/.-_".contains(&c))
            {
                r.target.clone()
            } else {
                String::from("invalid")
            };
            self.traces.push((route, response.0));
        }
        response
    }
    fn resolve(&mut self, r: &Request, db: &Ledger, now: u64) -> Response {
        let deny = || Response(403, "text/plain", headers(false), vec![]);
        if !matches!(r.method.as_str(), "HEAD" | "GET")
            || !self.authorized("marsh", now)
            || r.headers.get("host").map(String::as_str) != DOCS.strip_prefix("https://")
            || r.headers.get("cookie") != Some(&self.cookie)
            || !r.bytes.is_empty()
        {
            return deny();
        }
        let parts: Vec<_> = r.target.split('/').collect();
        let ["", "v1", "documents", "marsh", "revisions", rev, action] = parts.as_slice() else {
            return deny();
        };
        if !self.permits(rev, action, db) {
            return deny();
        }
        if now >= self.window + 60 {
            self.window = now;
            self.count = 0
        }
        self.count += 1;
        if self.count > 120 {
            return Response::status(429);
        }
        let preview = *action == "preview.pdf";
        let download = *action == "download";
        // Exact synthetic format allowlist. Original Office bytes are never served inline.
        let (bytes,mime,ext)=match *rev {
 "Text" if !preview=>(b"Synthetic field counts".to_vec(),"text/plain; charset=utf-8","txt"),
 "Image" if !preview=>(base64_simd::STANDARD.decode_to_vec("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap(),"image/png","png"),
 "Original"|"Office" if download=>(include_bytes!("survey.docx").to_vec(),"application/vnd.openxmlformats-officedocument.wordprocessingml.document","docx"),
 "Office"=>(pdf::survey("R1").into_bytes(),MIME,"pdf"),
 "R0" if !preview=>(pdf::survey("R0").into_bytes(),MIME,"pdf"),
 "R1"=>(pdf::survey("R1").into_bytes(),MIME,"pdf"),
 _=>{let Some(bytes)=db.published(rev) else{return deny()};(bytes,MIME,"pdf")}
 };
        self.reads += 1;
        let n = bytes.len();
        let etag = format!(
            "\"{rev}-{action}-{}\"",
            base64_simd::URL_SAFE_NO_PAD.encode_to_string(transfer_runtime::digest(&bytes))
        );
        let disposition = if download { "attachment" } else { "inline" };
        let mut extra = format!(
            "{}Accept-Ranges: bytes\r\nETag: {etag}\r\nContent-Disposition: {disposition}; filename=\"marsh-{rev}.{ext}\"\r\n",
            headers(preview)
        );
        if r.headers
            .get("if-none-match")
            .is_some_and(|s| s == &etag || s == "*")
        {
            Response(304, mime, extra, vec![])
        } else if r.method == "GET"
            && let Some(raw) = r.headers.get("range")
            && raw.starts_with("bytes=")
            && !raw.contains(',')
            && r.headers.get("if-range").is_none_or(|s| s == &etag)
        {
            if let Some(range) = interval(raw, n) {
                extra.push_str(&format!(
                    "Content-Range: bytes {}-{}/{n}\r\n",
                    range.start,
                    range.end - 1
                ));
                Response(206, mime, extra, bytes[range].to_vec())
            } else {
                extra.push_str(&format!("Content-Range: bytes */{n}\r\n"));
                Response(416, mime, extra, vec![])
            }
        } else {
            Response(200, mime, extra, bytes)
        }
    }
}
fn headers(preview: bool) -> String {
    let ancestors = if preview { APP } else { "'none'" };
    format!(
        "X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: frame-ancestors {ancestors}\r\n"
    )
}
fn interval(raw: &str, n: usize) -> Option<Range<usize>> {
    let (a, b) = raw.strip_prefix("bytes=")?.split_once('-')?;
    let num = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| s.parse::<usize>().ok())
            .flatten()
    };
    let range = if a.is_empty() {
        n.saturating_sub(num(b)?)..n
    } else {
        num(a)?..if b.is_empty() {
            n
        } else {
            num(b)?.saturating_add(1).min(n)
        }
    };
    (range.start < range.end).then_some(range)
}
