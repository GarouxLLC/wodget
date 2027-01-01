//! One private exchange per active upload. Only an issued Request crosses
//! the host boundary. Reply decoding never constructs actor-side descriptors.
use super::*;
use serde_json::{Value as Json, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub(crate) struct Physical {
    pub file: File,
    pub bytes: u32,
    pub media: String,
    pub name: String,
}

#[derive(Serialize)]
pub(crate) struct Request {
    url: String,
    method: &'static str,
    credentials: &'static str,
    headers: BTreeMap<&'static str, String>,
    file: Option<usize>,
    metadata: Option<String>,
    limit: u32,
    discard: bool,
    statuses: Vec<u16>,
}

#[derive(Default)]
pub(crate) struct Exchange {
    index: usize,
    issued: Option<Ticket>,
    grant: Option<(Ticket, String)>,
    upload_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResultRecord {
    id: String,
}
// A derived struct also accepts a positional array. The protocol permits
// named objects only. Decode directly so duplicate fields stay visible.
fn object<'a, T: Deserialize<'a>>(text: &'a str) -> Option<T> {
    if !text.trim_start().starts_with('{') {
        return None;
    }
    serde_json::from_str(text).ok()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    version: u32,
    request_id: String,
    upload_id: String,
    method: String,
    url: String,
    headers: Headers,
    expected_bytes: u32,
    expires_at: String,
}
struct Headers {
    content_type: String,
    if_none_match: String,
}
impl<'de> Deserialize<'de> for Headers {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Names;
        impl<'de> serde::de::Visitor<'de> for Names {
            type Value = Headers;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("exact storage headers")
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut m: M,
            ) -> std::result::Result<Headers, M::Error> {
                use serde::de::Error;
                let (mut media, mut condition) = (None, None);
                while let Some(key) = m.next_key::<String>()? {
                    match key.to_ascii_lowercase().as_str() {
                        "content-type" if media.is_none() => media = Some(m.next_value()?),
                        "if-none-match" if condition.is_none() => condition = Some(m.next_value()?),
                        _ => return Err(M::Error::custom("unexpected or repeated header")),
                    }
                }
                Ok(Headers {
                    content_type: media.ok_or_else(|| M::Error::missing_field("content-type"))?,
                    if_none_match: condition
                        .ok_or_else(|| M::Error::missing_field("if-none-match"))?,
                })
            }
        }
        d.deserialize_map(Names)
    }
}

fn segment(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

// The origin and prefix are canonical compiler-checked HTTPS literals.
// Constrain the variable part to one staging key and an opaque ASCII query.
// The browser separately checks that its URL serializer agrees byte for byte.
fn staging_key<'a>(url: &'a str, route: &Route) -> Option<&'a str> {
    if url.len() > 8192 {
        return None;
    }
    let suffix = url.strip_prefix(&route.origin)?.strip_prefix(&route.path)?;
    let (key, query) = suffix.split_once('?')?;
    if !segment(key) || query.is_empty() {
        return None;
    }
    let mut bytes = query.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            for _ in 0..2 {
                if !bytes.next()?.is_ascii_hexdigit() {
                    return None;
                }
            }
        } else if !b.is_ascii_alphanumeric() && !b"-._~!$&()*+,;=:@/?".contains(&b) {
            return None;
        }
    }
    Some(key)
}

impl Grant {
    fn evidence<'a>(
        &'a self,
        ticket: Ticket,
        target: &Route,
        file: &Physical,
    ) -> Option<Evidence<'a>> {
        if self.version != 1
            || self.method != "PUT"
            || !segment(&self.upload_id)
            || self.headers.content_type != file.media
            || self.headers.if_none_match != "*"
            || self.expected_bytes != file.bytes
            || !self.expires_at.ends_with('Z')
            || self.expires_at.len() != 20
            || self.expires_at.as_bytes()[10] != b'T'
            || self.expires_at.as_bytes().get(17..19) == Some(b"60")
        {
            return None;
        }
        let expires = OffsetDateTime::parse(&self.expires_at, &Rfc3339).ok()?;
        Some(Evidence::Prepared(Descriptor {
            request_id: self.request_id.clone(),
            prepare: ticket,
            target: target.fingerprint,
            key: staging_key(&self.url, target)?,
            bytes: self.expected_bytes,
            expires_unix: expires.unix_timestamp().try_into().ok()?,
        }))
    }
}

fn component(out: &mut String, s: &str) {
    const HEX: &[u8] = b"0123456789ABCDEF";
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b))
        } else {
            out.push('%');
            out.push(char::from(HEX[(b >> 4) as usize]));
            out.push(char::from(HEX[(b & 15) as usize]));
        }
    }
}

fn application_url(route: &Route, args: &[u8], name: &str) -> Option<String> {
    let mut url = format!("{}{}", route.origin, route.path);
    let mut fields: BTreeMap<String, Json> = serde_json::from_slice(args).ok()?;
    if !fields.keys().eq(route.fields.iter()) {
        return None;
    }
    if route.send_name {
        fields.insert("name".into(), Json::String(name.into()));
    }
    for (i, (k, v)) in fields.into_iter().enumerate() {
        url.push(if i == 0 { '?' } else { '&' });
        component(&mut url, &k);
        url.push('=');
        match v {
            Json::String(text) => component(&mut url, &text),
            Json::Bool(_) | Json::Number(_) => component(&mut url, &v.to_string()),
            _ => return None,
        }
        if url.len() > 8192 {
            break;
        }
    }
    Some(url)
}

impl Exchange {
    fn request(&self, rt: &Session, t: Ticket, held: &[Physical]) -> Option<(Request, Authority)> {
        let plan = rt.program.transport.as_ref()?;
        let saved = rt.saved.as_ref()?;
        let slot = held.iter().position(|p| p.file == saved.file)?;
        let physical = &held[slot];
        if plan.local && rt.program.read.as_ref() == Some(&saved.operation) {
            if !saved.arguments.is_empty() || physical.bytes > 65536 {
                return None;
            }
            return Some((
                Request {
                    url: String::new(),
                    method: "READ",
                    credentials: "omit",
                    headers: BTreeMap::new(),
                    file: Some(slot),
                    metadata: None,
                    limit: physical.bytes,
                    discard: false,
                    statuses: vec![],
                },
                Authority {
                    request_bytes: 0,
                    plan: plan.digest,
                    step: plan.digest,
                    context: digest(&saved.arguments),
                },
            ));
        }
        let route = plan.routes.get(&saved.operation)?.get(self.index)?;
        let put = route.kind == Kind::Put;
        let file = matches!(route.kind, Kind::Direct | Kind::Put);
        let url = match route.kind {
            Kind::Direct | Kind::Prepare => {
                application_url(route, &saved.arguments, &physical.name)?
            }
            Kind::Put => self.grant.as_ref()?.1.clone(),
            Kind::Confirm => format!("{}{}", route.origin, route.path),
            _ => return None,
        };
        let mut headers = BTreeMap::new();
        headers.insert(
            "content-type",
            if file {
                physical.media.clone()
            } else {
                "application/json".into()
            },
        );
        if put {
            headers.insert("if-none-match", "*".into());
        }
        let metadata = match route.kind {
            Kind::Prepare => Some(
                json!({
                    "request_id":rt.core.request_id(t)?, "purpose":plan.purpose,
                    "size":physical.bytes, "media_type":physical.media,
                })
                .to_string(),
            ),
            Kind::Confirm => Some(
                json!({
                    "request_id":rt.core.request_id(t)?, "upload_id":self.upload_id.as_ref()?,
                })
                .to_string(),
            ),
            _ => None,
        };
        let request_bytes = metadata.as_ref().map_or(physical.bytes, |s| s.len() as u32);
        // The broker charges control messages for their approved route
        // arguments too. File steps always charge exactly the original bytes.
        let request_bytes = if route.kind == Kind::Prepare {
            request_bytes.checked_add(saved.arguments.len() as u32)?
        } else {
            request_bytes
        };
        let guard = Authority {
            request_bytes,
            plan: plan.digest,
            step: route.fingerprint,
            context: digest(&saved.arguments),
        };
        let request = Request {
            url,
            method: if put { "PUT" } else { "POST" },
            credentials: if route.same_origin {
                "same-origin"
            } else {
                "omit"
            },
            headers,
            file: file.then_some(slot),
            metadata,
            limit: route.response_limit,
            discard: put,
            statuses: route.statuses.clone(),
        };
        Some((request, guard))
    }

    pub fn dispatch(
        &mut self,
        rt: &mut Session,
        t: Ticket,
        now: Clock,
        held: &[Physical],
    ) -> Result<(Turn, Option<Request>)> {
        if self.issued.is_some() {
            return Err(Error::Busy);
        }
        let Some((request, guard)) = self.request(rt, t, held) else {
            return Ok((Turn::plain(rt.apply(now, Event::Fault(t))?), None));
        };
        if request.url.len() > 8192 {
            return Ok((Turn::plain(rt.apply(now, Event::RouteOverflow(t))?), None));
        }
        let reserved = rt.apply(now, Event::Reserve(t, guard))?;
        let Some(Observation::Reserved(ticket)) = reserved.observation else {
            return Ok((Turn::plain(reserved), None));
        };
        let issued = rt.apply(now, Event::Issue(ticket, guard))?;
        let Some(Command::Issue(ref command)) = issued.command else {
            return Ok((Turn::plain(issued), None));
        };
        if command.authority != guard
            || command.file != request.file.map(|i| held[i].file)
            || command.prepared != self.grant.as_ref().map(|g| g.0)
        {
            return Ok((
                Turn::plain(rt.apply(now, Event::Fault(command.ticket))?),
                None,
            ));
        }
        self.grant = None;
        self.issued = Some(command.ticket);
        Ok((Turn::plain(issued), Some(request)))
    }

    pub fn read_reply(
        &mut self,
        rt: &mut Session,
        t: Ticket,
        now: Clock,
        raw: &[u8],
        held: &[Physical],
    ) -> Result<Turn> {
        let saved = rt.saved.as_ref().ok_or(Error::Stale)?;
        if self.issued != Some(t)
            || !rt.program.transport.as_ref().is_some_and(|p| p.local)
            || rt.program.read.as_ref() != Some(&saved.operation)
        {
            return Err(Error::Stale);
        }
        let expected = held
            .iter()
            .find(|p| p.file == saved.file)
            .ok_or(Error::Stale)?
            .bytes;
        let text = crate::local::decode(raw, expected);
        let reply = match text {
            Some(value) => Reply::Success {
                status: 0,
                bytes: expected,
                evidence: Evidence::Text {
                    utf8: value.len() as u32,
                    utf16: value.encode_utf16().count() as u32,
                },
            },
            None => Reply::Malformed,
        };
        let delta = rt.apply(now, Event::Reply(t, reply))?;
        self.issued = None;
        if matches!(delta.observation, Some(Observation::Settling(_))) {
            rt.response = text.map(|value| Value::Text(value.to_owned()));
        }
        Ok(Turn::plain(delta))
    }

    pub fn reply(
        &mut self,
        rt: &mut Session,
        t: Ticket,
        now: Clock,
        status: u16,
        body: Option<String>,
        held: &[Physical],
    ) -> Result<Turn> {
        if self.issued != Some(t) {
            return Err(Error::Stale);
        }
        let saved = rt.saved.as_ref().ok_or(Error::Stale)?;
        let routes = rt
            .program
            .transport
            .as_ref()
            .and_then(|p| p.routes.get(&saved.operation))
            .ok_or(Error::Stale)?;
        let route = routes.get(self.index).ok_or(Error::Stale)?;
        let grant;
        let mut portable = None;
        let mut accepted = None;
        let reply = if let Some(text) = body.filter(|b| {
            b.len() <= route.response_limit as usize && route.statuses.contains(&status)
        }) {
            let bytes = text.len() as u32;
            let evidence = match route.kind {
                Kind::Direct | Kind::Confirm => {
                    portable = object::<ResultRecord>(&text).filter(|record| {
                        (1..=128).contains(&record.id.len())
                            && record.id.bytes().all(|b| b.is_ascii_graphic())
                    });
                    portable.as_ref().map(|_| Evidence::Portable)
                }
                Kind::Prepare => {
                    grant = object::<Grant>(&text);
                    let file = held
                        .iter()
                        .find(|h| h.file == saved.file)
                        .ok_or(Error::Stale)?;
                    let value = grant.as_ref().and_then(|g| g.evidence(t, &routes[1], file));
                    if value.is_some() {
                        accepted = grant.as_ref().map(|g| (g.upload_id.clone(), g.url.clone()))
                    }
                    value
                }
                Kind::Put if text.is_empty() => Some(Evidence::Stored),
                _ => None,
            };
            evidence.map_or(Reply::Malformed, |evidence| Reply::Success {
                status,
                bytes,
                evidence,
            })
        } else {
            Reply::Lost
        };
        let delta = rt.apply(now, Event::Reply(t, reply))?;
        self.issued = None;
        if matches!(delta.observation, Some(Observation::Ready(_))) {
            self.index += 1;
            if let Some((id, url)) = accepted {
                self.upload_id = Some(id);
                self.grant = Some((t, url));
            }
        } else if let Some(record) = portable
            && matches!(delta.observation, Some(Observation::Settling(_)))
        {
            rt.response = Some(Value::Record(State::from([(
                "id".into(),
                Value::Text(record.id),
            )])));
        }
        Ok(Turn::plain(delta))
    }
}
