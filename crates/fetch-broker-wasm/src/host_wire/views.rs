//! Pure adapter operations. The browser retains canvas state, pointer
//! capture, live element identity and the actual origin of each image.
use super::*;
use crate::transport::{JsonVal as J, encode_json_string as quote};
use std::collections::BTreeSet;
#[cfg(any(not(feature = "candidate-core"), not(target_arch = "wasm32")))]
pub(crate) mod editor;

fn text<'a>(v: &'a J<'_>, key: &str) -> &'a str {
    v.get(key).and_then(J::text).unwrap_or("")
}
fn yes(v: &J<'_>, key: &str) -> bool {
    matches!(v.get(key), Some(J::Bool(true)))
}
fn number(v: &J<'_>, key: &str) -> Option<f64> {
    let J::Number(s) = v.get(key)? else {
        return None;
    };
    s.parse::<f64>().ok().filter(|n| n.is_finite())
}
fn raw<'a>(v: &'a J<'_>, key: &str) -> &'a str {
    v.get(key).and_then(J::raw_slice).unwrap_or("[]")
}
fn member(v: &J<'_>, key: &str, id: &str) -> bool {
    let mut found = false;
    v.get(key).is_some_and(|values| {
        values
            .each(|item| {
                found |= item.text() == Some(id);
                Ok::<_, ()>(())
            })
            .is_ok()
            && found
    })
}

fn invalid(code: &str, msg: &str) -> String {
    format!(r#"{{"error":{},"message":{}}}"#, quote(code), quote(msg))
}
fn scene(kind: &str, v: &J<'_>) -> Result<String, ()> {
    let (key, second, selected) = match kind {
        "point.scene" => ("points", None, "selected"),
        "board.scene" => ("nodes", Some("edges"), "selected_id"),
        "graph.scene" => ("nodes", Some("links"), "selected_id"),
        "map.scene" => ("markers", None, "selected_id"),
        _ => return Err(()),
    };
    let input = v.get("scene").unwrap_or(v);
    let mut active = None;
    let mut count = 0;
    let mut nodes = BTreeSet::new();
    let mut links = Vec::new();
    for field in std::iter::once(key).chain(second) {
        let mut ids = BTreeSet::new();
        let mut invalid_geometry = false;
        let Some(items) = input.get(field) else {
            continue;
        };
        if items
            .each(|item| {
                let id = item.get("id").and_then(J::text).ok_or(())?;
                if !ids.insert(id.to_owned()) {
                    return Err(());
                }
                if field == "links" {
                    let (a, b) = (text(&item, "source"), text(&item, "target"));
                    if a != b && nodes.contains(a) && nodes.contains(b) {
                        links.push(item.raw_slice().ok_or(())?);
                    }
                }
                if field == key {
                    if id == text(input, selected) {
                        active = Some(count);
                    }
                    count += 1;
                    if kind == "board.scene" {
                        invalid_geometry |= number(&item, "x").is_none()
                            || number(&item, "y").is_none()
                            || !number(&item, "w").is_some_and(|n| n > 0.)
                            || !number(&item, "h").is_some_and(|n| n > 0.);
                    }
                }
                Ok(())
            })
            .is_err()
        {
            return Ok(invalid(
                "DUPLICATE_KEY",
                &format!("duplicate or invalid {field} id"),
            ));
        }
        if field == "nodes" {
            nodes = ids;
        }
        if invalid_geometry {
            return Ok(invalid(
                "VALUE_REJECTED",
                "canvas_board received invalid node geometry",
            ));
        }
    }
    let active = active.unwrap_or(0);
    let result = match kind {
        "point.scene" => {
            let hover = number(v, "hoverIdx")
                .filter(|n| *n >= 0. && *n < f64::from(count))
                .unwrap_or(-1.) as i32;
            format!(
                r#"{{"active":{active},"hover":{hover},"scene":{}}}"#,
                input
                    .raw_slice()
                    .unwrap_or(r#"{"points":[],"selected":""}"#)
            )
        }
        "board.scene" => {
            let tool = match text(input, "tool") {
                "" => "select",
                t => t,
            };
            let seq = number(input, "command_seq").unwrap_or(0.);
            format!(
                r#"{{"active":{active},"scene":{{"nodes":{},"edges":{},"selected_id":{},"selected_edge_id":{},"tool":{},"snap_grid":{},"show_grid":{},"command":{},"command_seq":{seq}}}}}"#,
                raw(input, "nodes"),
                raw(input, "edges"),
                quote(text(input, "selected_id")),
                quote(text(input, "selected_edge_id")),
                quote(tool),
                yes(input, "snap_grid"),
                !matches!(input.get("show_grid"), Some(J::Bool(false))),
                quote(text(input, "command"))
            )
        }
        "map.scene" => map_scene(v, input)?,
        _ => format!(
            r#"{{"scene":{},"links":[{}]}}"#,
            input.raw_slice().ok_or(())?,
            links.join(",")
        ),
    };
    Ok(result)
}

fn point(v: &J<'_>) -> Result<String, ()> {
    let mut ids = Vec::new();
    v.get("points").ok_or(())?.each(|item| {
        ids.push(item.get("id").and_then(J::text).ok_or(())?.to_owned());
        Ok::<_, ()>(())
    })?;
    if ids.is_empty() {
        return Ok("null".into());
    }
    let i = (number(v, "idx").ok_or(())? as i64).rem_euclid(ids.len() as i64) as usize;
    Ok(format!(
        r#"{{"index":{i},"event":{{"id":{}}}}}"#,
        quote(&ids[i])
    ))
}

fn drag(v: &J<'_>, session: &HostSession) -> Result<String, ()> {
    let id = |key| v.get(key).and_then(J::uint);
    let (Some(actor), Some(src), Some(tgt)) = (id("actorIdx"), id("srcId"), id("tgtId")) else {
        return Ok("null".into());
    };
    if id("sourceActor") != Some(actor)
        || id("targetActor") != Some(actor)
        || !yes(v, "enabled")
        || !yes(v, "contained")
        || yes(v, "sameColumn")
        || session.binding(actor).is_none()
        || session.dom().get_node_in_actor(actor, src).is_none()
        || session.dom().get_node_in_actor(actor, tgt).is_none()
    {
        return Ok("null".into());
    }
    Ok(format!(
        r#"{{"srcId":{src},"tgtId":{tgt},"actorIdx":{actor}}}"#
    ))
}

fn action(kind: &str, v: &J<'_>) -> Result<String, ()> {
    let p = v.get("payload").unwrap_or(v);
    let op = text(p, "kind");
    let node = text(p, "node_id");
    let target = text(p, "target_id");
    let edge = text(p, "edge_id");
    let link = text(p, "link_id");
    let marker = text(p, "markerId");
    let allowed = match (kind, op) {
        ("board.action", "add_node" | "clear_selection") => true,
        (
            "board.action",
            "select" | "delete_node" | "edit_node_title" | "edit_node_body" | "move_node"
            | "resize_node",
        ) => member(v, "nodes", node),
        ("board.action", "select_edge" | "delete_edge" | "edit_edge_label") => {
            member(v, "edges", edge)
        }
        ("board.action", "connect") => {
            node != target && member(v, "nodes", node) && member(v, "nodes", target)
        }
        ("graph.action", "select_node" | "pin_node" | "unpin_node") => member(v, "nodes", node),
        ("graph.action", "select_link") => member(v, "links", link),
        ("map.action", "select_marker") => member(v, "markers", marker),
        ("graph.action" | "map.action", "clear") => true,
        _ => false,
    };
    if !allowed {
        return Ok("null".into());
    }
    let coord = |key| number(p, key).unwrap_or_default();
    let (mut x, mut y, w, h) = (coord("x"), coord("y"), coord("w"), coord("h"));
    let zoom = number(v, "zoom").unwrap_or(1.);
    let result = match kind {
        "board.action" => {
            if matches!(op, "move_node" | "resize_node") && (w <= 0. || h <= 0.) {
                return Ok("null".into());
            }
            if matches!(op, "add_node" | "move_node") {
                let step = if yes(v, "snap") { 20.0 } else { 1.0 };
                let snap = |n: f64| (n / step + 0.5).floor() * step;
                x = snap(x);
                y = snap(y);
            }
            format!(
                r#"{{"kind":{},"node_id":{},"target_id":{},"edge_id":{},"text_val":{},"x":{x},"y":{y},"w":{w},"h":{h},"zoom":{zoom}}}"#,
                quote(op),
                quote(node),
                quote(target),
                quote(edge),
                quote(text(p, "text_val"))
            )
        }
        "graph.action" => format!(
            r#"{{"kind":{},"node_id":{},"link_id":{},"x":{x},"y":{y},"pinned":{}}}"#,
            quote(op),
            quote(node),
            quote(link),
            yes(p, "pinned")
        ),
        "map.action" => format!(
            r#"{{"kind":{},"marker_id":{},"center_lat":{},"center_lon":{},"zoom":{zoom}}}"#,
            quote(op),
            quote(marker),
            coord("lat"),
            coord("lon")
        ),
        _ => return Err(()),
    };
    Ok(result)
}

const MAX_LAT: f64 = 85.05112878;
fn map_scene(v: &J<'_>, input: &J<'_>) -> Result<String, ()> {
    let cam = v.get("cam").ok_or(())?;
    let min = number(v, "minZoom").ok_or(())?;
    let max = number(v, "maxZoom").ok_or(())?;
    if min > max {
        return Err(());
    }
    let seq = number(input, "command_seq").unwrap_or_default();
    let command = if Some(seq) != number(v, "lastCmdSeq") {
        text(input, "command")
    } else {
        ""
    };
    let init = !yes(v, "initializedCam");
    let read = |field, prior, initial| {
        let old = if init {
            initial
        } else {
            number(cam, prior).unwrap_or(initial)
        };
        if init || command == "pan_to" {
            number(input, field).unwrap_or(old)
        } else {
            old
        }
    };
    let lat = read("center_lat", "lat", 20.).clamp(-MAX_LAT, MAX_LAT);
    let lon = (read("center_lon", "lon", 0.) + 180.).rem_euclid(360.) - 180.;
    let zoom = read("zoom", "zoom", 2.).clamp(min, max);
    Ok(format!(
        r#"{{"scene":{},"cam":{{"lat":{lat},"lon":{lon},"zoom":{zoom}}},"command":{},"seq":{seq}}}"#,
        input.raw_slice().ok_or(())?,
        quote(command)
    ))
}

fn settings(v: &J<'_>) -> Result<String, ()> {
    let origin = match text(v, "tile_origin") {
        "'self'" => "",
        s => s,
    };
    let path = match text(v, "tile_path_template") {
        "" => "/{z}/{x}/{y}.png",
        s => s,
    };
    if !path.starts_with('/')
        || path.starts_with("//")
        || path.contains("..")
        || path.len() > 256
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-{}".contains(&b))
        || !["{x}", "{y}", "{z}"]
            .iter()
            .all(|token| path.contains(token))
        || (!origin.is_empty()
            && !origin
                .strip_prefix("https://")
                .or_else(|| origin.strip_prefix("http://"))
                .is_some_and(|host| {
                    !host.is_empty()
                        && host
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
                }))
    {
        return Ok("null".into());
    }
    let min = number(v, "min_zoom").unwrap_or(1.).clamp(0., 20.) as u32;
    let max = number(v, "max_zoom")
        .unwrap_or(16.)
        .clamp(f64::from(min), 20.) as u32;
    Ok(format!(
        r#"{{"origin":{},"path":{},"minZoom":{min},"maxZoom":{max}}}"#,
        quote(origin),
        quote(path)
    ))
}
fn tile(v: &J<'_>) -> Result<String, ()> {
    let tiles = v.get("tiles").ok_or(())?;
    let min = tiles.get("minZoom").and_then(J::uint).ok_or(())?;
    let max = tiles.get("maxZoom").and_then(J::uint).ok_or(())?;
    if min > max || max > 20 {
        return Err(());
    }
    let z = (number(v, "z").ok_or(())?.round() as u32).clamp(min, max);
    let n = 1_i64 << z;
    let x = (number(v, "x").ok_or(())? as i64).rem_euclid(n);
    let y = (number(v, "y").ok_or(())? as i64).clamp(0, n - 1);
    let url = text(tiles, "origin").to_owned()
        + &text(tiles, "path")
            .replace("{z}", &z.to_string())
            .replace("{x}", &x.to_string())
            .replace("{y}", &y.to_string());
    Ok(format!(r#"{{"key":"{z}/{x}/{y}","url":{}}}"#, quote(&url)))
}

/// Each mount owns at most one in-flight generation for each adapter.
/// A failed generation can never complete its retry.
#[derive(Default)]
pub(crate) struct Adapters {
    attempts: std::collections::BTreeMap<String, (u32, bool)>,
}
impl Adapters {
    fn event(&mut self, event: &str, v: &J<'_>) -> Result<String, ()> {
        let key = text(v, "key");
        let feature = text(v, "feature");
        if event == "adapter.open" {
            if feature.is_empty() || !yes(v, "enabled") {
                return Ok(invalid("ADAPTER_UNDECLARED", "adapter is not enabled"));
            }
            let invalid_ref = || invalid("ADAPTER_MANIFEST_INVALID", "invalid adapter manifest");
            let Some(row) = v.get("ref") else {
                return Ok(invalid_ref());
            };
            let digest = text(row, "sha256");
            let size = row.get("bytes").and_then(J::uint);
            if text(row, "module").is_empty()
                || text(row, "feature") != feature
                || size.unwrap_or(0) == 0
                || digest.len() != 64
                || !digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Ok(invalid_ref());
            }
            if let Some(art @ J::Object(..)) = v.get("artifact")
                && (art.get("bytes").and_then(J::uint) != size || text(art, "sha256") != digest)
            {
                return Ok(invalid(
                    "ADAPTER_DIGEST_MISMATCH",
                    "manifest artifacts disagree",
                ));
            }
            if self.attempts.len() >= 6 && !self.attempts.contains_key(key) {
                return Err(());
            }
            let (generation, busy) = self.attempts.entry(key.to_owned()).or_default();
            if *busy {
                return Err(());
            }
            *busy = true;
            return Ok(format!(r#"{{"attempt":{generation}}}"#));
        }
        let Some((generation, busy)) = self.attempts.get_mut(key) else {
            return Err(());
        };
        if Some(*generation) != v.get("attempt").and_then(J::uint) || !*busy {
            return Ok("false".into());
        }
        match event {
            "adapter.loaded" => Ok("true".into()),
            "adapter.failed" => {
                *generation = generation.checked_add(1).ok_or(())?;
                *busy = false;
                let status = v.get("status").and_then(J::uint);
                Ok(quote(match status {
                    Some(400..) => "ADAPTER_LOAD_FAILED",
                    Some(_) => "ADAPTER_DIGEST_MISMATCH",
                    None => "",
                }))
            }
            _ => Err(()),
        }
    }
}

pub(super) fn decide(
    mut r: Reader<'_>,
    out: &mut Vec<u8>,
    session: &mut HostSession,
) -> Result<u16, i32> {
    let kind = r.text()?;
    let v = J::parse(r.text()?).map_err(|_| ERR_PROTOCOL)?;
    r.end()?;
    let result = match kind {
        op if op.starts_with("adapter.") => session.adapters.event(op, &v),
        #[cfg(any(not(feature = "candidate-core"), not(target_arch = "wasm32")))]
        op if op.starts_with("edit.") => session.editors.decide(op, &v),
        "drag.drop" => drag(&v, session),
        "point.choose" => point(&v),
        "board.scene" | "graph.scene" | "map.scene" | "point.scene" => scene(kind, &v),
        "board.action" | "graph.action" | "map.action" => action(kind, &v),
        "map.settings" => settings(&v),
        "map.tile" => tile(&v),
        _ => return Err(ERR_INVALID_TAG),
    }
    .map_err(|_| ERR_PROTOCOL)?;
    out.extend((result.len() as u32).to_le_bytes());
    out.extend(result.as_bytes());
    Ok(WORK)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retry_is_bound_to_current_generation() {
        let mut state = Adapters::default();
        let json = r#"{"key":"drag","feature":"has_drag","enabled":true,"ref":{"module":"drag.mjs","feature":"has_drag","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bytes":8}}"#;
        let valid = J::parse(json).unwrap();
        let old = J::parse(r#"{"key":"drag","attempt":0,"status":404}"#).unwrap();
        assert_eq!(
            state.event("adapter.open", &valid).unwrap(),
            r#"{"attempt":0}"#
        );
        assert!(state.event("adapter.open", &valid).is_err());
        assert_eq!(
            state.event("adapter.failed", &old).unwrap(),
            r#""ADAPTER_LOAD_FAILED""#
        );
        assert_eq!(
            state.event("adapter.open", &valid).unwrap(),
            r#"{"attempt":1}"#
        );
        assert_eq!(state.event("adapter.loaded", &old).unwrap(), "false");
    }
    #[test]
    fn graph_topology_and_actions() {
        let graph = J::parse(r#"{"nodes":[{"id":"a"},{"id":"b"}],"links":[{"id":"l","source":"a","target":"b"},{"id":"s","source":"a","target":"a"},{"id":"m","source":"a","target":"missing"}]}"#).unwrap();
        let result = scene("graph.scene", &graph).unwrap();
        assert_eq!(
            raw(&J::parse(&result).unwrap(), "links"),
            r#"[{"id":"l","source":"a","target":"b"}]"#
        );
        let event = J::parse(
            r#"{"nodes":["a"],"payload":{"kind":"connect","node_id":"a","target_id":"a"}}"#,
        )
        .unwrap();
        assert_eq!(action("board.action", &event).unwrap(), "null");
        let event = J::parse(r#"{"markers":["a"],"kind":"select_marker","markerId":"b"}"#).unwrap();
        assert_eq!(action("map.action", &event).unwrap(), "null");
    }
    #[test]
    fn tile_bounds_and_source() {
        assert_eq!(
            settings(&J::parse(r#"{"tile_path_template":"//{z}/{x}/{y}"}"#).unwrap()).unwrap(),
            "null"
        );
        let input=J::parse(r#"{"tiles":{"origin":"","path":"/{z}/{x}/{y}","minZoom":1,"maxZoom":3},"z":8,"x":-1,"y":9}"#).unwrap();
        assert_eq!(tile(&input).unwrap(), r#"{"key":"3/7/7","url":"/3/7/7"}"#);
    }
}
