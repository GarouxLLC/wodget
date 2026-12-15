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
            let mut sp = pos;
            let count = read_varu32(bytes, &mut sp)?;
            for _ in 0..count {
                let module = read_name(bytes, &mut sp, sec_end)?;
                let name = read_name(bytes, &mut sp, sec_end)?;
                let kind = *bytes.get(sp).ok_or("truncated import desc")?;
                sp += 1;
                match kind {
                    0x00 => {
                        let _type_idx = read_varu32(bytes, &mut sp)?;
                    }
                    0x01 => {
                        // table: elemtype + limits
                        sp = sp.checked_add(1).ok_or("overflow")?;
                        skip_limits(bytes, &mut sp, sec_end)?;
                    }
                    0x02 => {
                        // memory: limits
                        skip_limits(bytes, &mut sp, sec_end)?;
                    }
                    0x03 => {
                        // global: valtype + mutability
                        sp = sp.checked_add(2).ok_or("overflow")?;
                    }
                    0x04 => {
                        // tag: attribute + typeidx
                        sp = sp.checked_add(1).ok_or("overflow")?;
                        let _ = read_varu32(bytes, &mut sp)?;
                    }
                    _ => return Err("unknown import kind"),
                }
                if sp > sec_end {
                    return Err("import section overrun");
                }
                imports.push(WasmImport { module, name });
            }
        } else if sec_id == 7 {
            // Export section
            let mut sp = pos;
            let count = read_varu32(bytes, &mut sp)?;
            for _ in 0..count {
                let name = read_name(bytes, &mut sp, sec_end)?;
                if sp >= sec_end {
                    return Err("truncated export desc");
                }
                sp += 1; // export kind
                let _idx = read_varu32(bytes, &mut sp)?;
                if sp > sec_end {
                    return Err("export section overrun");
                }
                exports.push(name);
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

fn read_name(bytes: &[u8], pos: &mut usize, limit: usize) -> Result<String, &'static str> {
    let len = read_varu32(bytes, pos)? as usize;
    let end = pos.checked_add(len).ok_or("name overflow")?;
    if end > limit {
        return Err("truncated wasm name");
    }
    let s = std::str::from_utf8(&bytes[*pos..end]).map_err(|_| "invalid utf8 in wasm name")?;
    *pos = end;
    Ok(s.to_owned())
}

fn skip_limits(bytes: &[u8], pos: &mut usize, limit: usize) -> Result<(), &'static str> {
    let flags = *bytes.get(*pos).ok_or("truncated limits")?;
    *pos += 1;
    let _min = read_varu32(bytes, pos)?;
    if (flags & 0x01) != 0 {
        let _max = read_varu32(bytes, pos)?;
    }
    if *pos > limit {
        return Err("limits overrun");
    }
    Ok(())
}
