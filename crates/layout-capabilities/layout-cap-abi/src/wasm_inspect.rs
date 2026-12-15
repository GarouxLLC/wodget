//! Minimal pure-Rust WebAssembly binary section inspector for verifying
//! zero-import confinement and required ABI v1 exports in tests.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WasmImport {
    pub module: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WasmSummary {
    pub imports: Vec<WasmImport>,
    pub exports: Vec<String>,
}

/// Parses a WebAssembly binary's Import (section 2) and Export (section 7)
/// sections with zero external dependencies.
pub fn inspect_wasm_binary(bytes: &[u8]) -> Result<WasmSummary, &'static str> {
    if bytes.len() < 8 || &bytes[..4] != b"\0asm" || &bytes[4..8] != b"\x01\x00\x00\x00" {
        return Err("invalid wasm header");
    }
    let mut pos = 8usize;
    let mut imports = Vec::new();
    let mut exports = Vec::new();

    while pos < bytes.len() {
        let sec_id = bytes[pos];
        pos += 1;
        let sec_len = read_varu32(bytes, &mut pos)? as usize;
        let sec_end = pos.checked_add(sec_len).ok_or("section overflow")?;
        if sec_end > bytes.len() {
            return Err("truncated wasm section");
        }
        if sec_id == 2 {
            // Import section
            let sec = &bytes[pos..sec_end];
            let mut sp = 0usize;
            let count = read_varu32(sec, &mut sp)?;
            for _ in 0..count {
                let module = read_name(sec, &mut sp)?;
                let name = read_name(sec, &mut sp)?;
                let kind = *sec.get(sp).ok_or("truncated import desc")?;
                sp += 1;
                match kind {
                    0x00 => {
                        let _type_idx = read_varu32(sec, &mut sp)?;
                    }
                    0x01 => {
                        // table: elemtype + limits
                        if sp >= sec.len() {
                            return Err("truncated table import");
                        }
                        sp += 1;
                        skip_limits(sec, &mut sp)?;
                    }
                    0x02 => {
                        // memory: limits
                        skip_limits(sec, &mut sp)?;
                    }
                    0x03 => {
                        // global: valtype + mutability
                        let next = sp.checked_add(2).ok_or("overflow")?;
                        if next > sec.len() {
                            return Err("truncated global import");
                        }
                        sp = next;
                    }
                    0x04 => {
                        // tag: attribute + typeidx
                        if sp >= sec.len() {
                            return Err("truncated tag import");
                        }
                        sp += 1;
                        let _ = read_varu32(sec, &mut sp)?;
                    }
                    _ => return Err("unknown import kind"),
                }
                imports.push(WasmImport { module, name });
            }
            if sp != sec_len {
                return Err("import section trailing bytes");
            }
        } else if sec_id == 7 {
            // Export section
            let sec = &bytes[pos..sec_end];
            let mut sp = 0usize;
            let count = read_varu32(sec, &mut sp)?;
            for _ in 0..count {
                let name = read_name(sec, &mut sp)?;
                if sp >= sec.len() {
                    return Err("truncated export desc");
                }
                sp += 1; // export kind
                let _idx = read_varu32(sec, &mut sp)?;
                exports.push(name);
            }
            if sp != sec_len {
                return Err("export section trailing bytes");
            }
        }
        pos = sec_end;
    }

    Ok(WasmSummary { imports, exports })
}

fn read_varu32(bytes: &[u8], pos: &mut usize) -> Result<u32, &'static str> {
    let mut result: u32 = 0;
    let mut shift: u32 = 0;
    loop {
        let b = *bytes.get(*pos).ok_or("unexpected EOF in varu32")?;
        *pos += 1;
        let low = u32::from(b & 0x7f);
        if shift >= 32 || (shift == 28 && low > 0x0f) {
            return Err("varu32 overflow");
        }
        result |= low << shift;
        if (b & 0x80) == 0 {
            return Ok(result);
        }
        shift += 7;
    }
}

fn read_name(bytes: &[u8], pos: &mut usize) -> Result<String, &'static str> {
    let len = read_varu32(bytes, pos)? as usize;
    let end = pos.checked_add(len).ok_or("name overflow")?;
    let slice = bytes.get(*pos..end).ok_or("truncated wasm name")?;
    let s = std::str::from_utf8(slice).map_err(|_| "invalid utf8 in wasm name")?;
    *pos = end;
    Ok(s.to_owned())
}

fn skip_limits(bytes: &[u8], pos: &mut usize) -> Result<(), &'static str> {
    let flags = *bytes.get(*pos).ok_or("truncated limits")?;
    *pos += 1;
    let _min = read_varu32(bytes, pos)?;
    if (flags & 0x01) != 0 {
        let _max = read_varu32(bytes, pos)?;
    }
    Ok(())
}
