//! Capability identity and public import declarations. The browser must
//! still authenticate the actual binary before instantiation.
use super::*;
use crate::transport::{JsonVal as J, encode_json_string as quote};
use std::collections::BTreeSet;
fn text<'a>(row: &'a J<'_>, key: &str) -> &'a str {
    row.get(key).and_then(J::text).unwrap_or("")
}
fn list(row: &J<'_>, key: &str) -> Result<Vec<String>, ()> {
    let mut result = Vec::new();
    if let Some(items @ J::Array(_)) = row.get(key) {
        items.each(|item| {
            result.push(item.text().ok_or(())?.to_owned());
            Ok::<_, ()>(())
        })?;
    }
    Ok(result)
}
fn error(label: &str, reason: &str) -> String {
    format!(r#"{{"error":"{label}","reason":"{reason}"}}"#)
}
fn resolve(v: &J<'_>) -> Result<String, ()> {
    let binding = text(v, "binding");
    let op = text(v, "op");
    let key = if binding.is_empty() { op } else { binding };
    let mut found = None;
    if let Some(items @ J::Array(_)) = v.get("approved") {
        items.each(|row| {
            if found.is_some() {
                return Ok::<_, ()>(());
            }
            let matches = |name: &str| !name.is_empty() && (name == binding || name == key);
            if matches(text(&row, "binding"))
                || list(&row, "operations")?
                    .iter()
                    .any(|name| matches(name) || !op.is_empty() && name == op)
            {
                found = Some(row)
            }
            Ok(())
        })?;
    }
    let row = found.as_ref().unwrap_or(&J::Null);
    let trust = text(row, "trust");
    let pinned = text(row, "source_digest").to_ascii_lowercase();
    let mut digest = text(v, "digest").to_ascii_lowercase();
    if trust == "confined_wasm" && pinned.is_empty() {
        return Ok(error(
            "CAP_DIGEST_MISMATCH",
            "missing required manifest source_digest pin for confined_wasm",
        ));
    }
    if !pinned.is_empty() {
        if !digest.is_empty() && digest != pinned {
            return Ok(error(
                "CAP_DIGEST_MISMATCH",
                "injection expectedDigest conflicts with manifest pin",
            ));
        }
        digest = pinned;
    }
    let manifest = list(row, "allowed_imports")?;
    let imports = if matches!(v.get("imports"), Some(J::Array(_))) {
        let supplied = list(v, "imports")?;
        if trust == "confined_wasm" || !manifest.is_empty() {
            let aliases =
                |s: &String| [s.clone(), s.replacen(':', ".", 1), s.replacen('.', ":", 1)];
            let allowed = manifest.iter().flat_map(aliases).collect::<BTreeSet<_>>();
            if supplied
                .iter()
                .any(|s| !aliases(s).iter().any(|name| allowed.contains(name)))
            {
                return Ok(error(
                    "CAP_FORBIDDEN_IMPORT",
                    "injection allowedImports exceeds manifest pin",
                ));
            }
        }
        supplied
    } else if trust == "confined_wasm" || !manifest.is_empty() {
        manifest
    } else {
        list(v, "defaults")?
    };
    let scope = match text(row, "binding") {
        "" => key,
        value => value,
    };
    let confined = found.is_none()
        || trust == "confined_wasm"
        || trust == "direct_broker" && !digest.is_empty();
    let imports = imports
        .iter()
        .map(|s| quote(s))
        .collect::<Vec<_>>()
        .join(",");
    let identity = format!("[{},{},[{imports}]]", quote(scope), quote(&digest));
    Ok(format!(
        r#"{{"cacheKey":{},"allowedImports":[{imports}],"expectedDigest":{},"hasManifestCap":{},"isConfinedWasm":{confined}}}"#,
        quote(&identity),
        quote(&digest),
        found.is_some()
    ))
}
pub(super) fn pin(mut r: Reader<'_>, out: &mut Vec<u8>) -> Result<u16, i32> {
    let doc = J::parse(r.text()?).map_err(|_| ERR_PROTOCOL)?;
    r.end()?;
    let result = resolve(&doc).map_err(|_| ERR_PROTOCOL)?;
    out.extend((result.len() as u32).to_le_bytes());
    out.extend(result.as_bytes());
    Ok(WORK)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn import_aliases_keep_manifest_authority() {
        let raw = r#"{"binding":"b","approved":[{"binding":"b","trust":"confined_wasm","source_digest":"abc","allowed_imports":["x:y"]}],"imports":["x.y"]}"#;
        let value = resolve(&J::parse(raw).unwrap()).unwrap();
        assert_eq!(text(&J::parse(&value).unwrap(), "expectedDigest"), "abc");
        for bad in [raw.replace("x.y", "x.z"), raw.replace("abc", "")] {
            let denied = resolve(&J::parse(&bad).unwrap()).unwrap();
            assert!(!text(&J::parse(&denied).unwrap(), "error").is_empty());
        }
    }
}
