//! Private extension. Standard WIR readers reject the outer v14 image.
//! Its nested portable view remains ordinary WIR. Local values have no wire tag.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

pub const ABI: u32 = 1;
pub const SHELL: &str = include_str!("../assets/transfer.mjs");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Path {
    WebSes,
    WebStatic,
    Shared,
    Immediate,
    Staged,
}
impl Path {
    pub fn web(self) -> bool {
        matches!(self, Self::WebSes | Self::WebStatic)
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    schema: u32,
    feature: String,
    abi: u32,
    ir: u32,
    path: Path,
    module: Digest,
    shell: Digest,
    plan: Digest,
    renderer: Digest,
    actor: u32,
    actors: u32,
    slots: Vec<String>,
    binding: Binding,
}
pub fn digest(bytes: &[u8]) -> Digest {
    Sha256::digest(bytes).into()
}

/// Caller pins this entire image, the trusted shell and helper outside actor
/// control. An unsigned image cannot authenticate its own deployment.
pub struct Deployment {
    pub path: Path,
    pub actor: u32,
    pub slots: Vec<String>,
    pub neutral: bool,
    pub module: Digest,
}
#[cfg(not(target_arch = "wasm32"))]
impl Deployment {
    /// The compiler accepts the operator's exact report, never caller-built
    /// action or port tables. The separately supplied portable projection
    /// becomes part of the independently pinned deployment.
    pub fn reviewed_image(
        self,
        program: &wodget::ast::Program,
        policy: &str,
        plan: &str,
        approval: &str,
        renderer: &[u8],
    ) -> std::result::Result<(Pins, Vec<u8>), wodget::Diagnostic> {
        let binding =
            wodget::language::transfer::reviewed_binding(program, policy, plan, approval)?;
        let mut pins = Pins {
            path: self.path,
            image: [0; 32],
            module: self.module,
            shell: digest(SHELL.as_bytes()),
            plan: binding.plan,
            ir: if self.neutral { 63 } else { 62 },
        };
        let bad = |_| {
            wodget::Diagnostic::new(
                "TRANSFER_PAIRING",
                "invalid transfer view or owner binding",
                0,
                0,
            )
        };
        let image = self.package(binding, renderer).map_err(bad)?;
        pins.image = digest(&image);
        let decoded = pins.decode(&image).map_err(bad)?;
        if !pins.path.web() {
            crate::view::Renderer::load(&decoded.placement, decoded.renderer, 1).map_err(bad)?;
        }
        Ok((pins, image))
    }
    fn package(self, binding: Binding, renderer: &[u8]) -> Result<Vec<u8>> {
        let header = Header {
            schema: 2,
            feature: "transfer.local.v1".into(),
            abi: ABI,
            ir: if self.neutral { 63 } else { 62 },
            path: self.path,
            module: self.module,
            shell: digest(SHELL.as_bytes()),
            plan: binding.plan,
            renderer: digest(renderer),
            actor: self.actor,
            actors: self.slots.len() as u32,
            slots: self.slots,
            binding,
        };
        let mut bytes = prefix(self.path).to_vec();
        let encoded = serde_json::to_vec(&header).map_err(|_| Error::Pairing)?;
        if encoded.len() > MAX_HEADER || renderer.is_empty() || renderer.len() > MAX_VIEW {
            return Err(Error::Pairing);
        }
        bytes.extend((encoded.len() as u32).to_le_bytes());
        bytes.extend(encoded);
        bytes.extend(renderer);
        Ok(bytes)
    }
}

fn prefix(path: Path) -> &'static [u8; 8] {
    if path.web() {
        b"WTJS\x01\0\0\0"
    } else {
        b"WIR1\x0e\0\0\0"
    }
}
const MAX_HEADER: usize = 1024 * 1024;
const MAX_VIEW: usize = 16 * 1024 * 1024;
pub const MAX_IMAGE: usize = 12 + MAX_HEADER + MAX_VIEW;

#[derive(Clone, Copy)]
pub struct Pins {
    pub path: Path,
    pub image: Digest,
    pub module: Digest,
    pub shell: Digest,
    pub plan: Digest,
    pub ir: u32,
}
pub(crate) struct Decoded<'a> {
    pub placement: Placement,
    pub binding: Binding,
    pub renderer: &'a [u8],
}
pub(crate) struct Placement {
    pub path: Path,
    pub actor: u32,
    pub slots: Vec<String>,
}
impl Pins {
    pub(crate) fn decode(self, bytes: &[u8]) -> Result<Decoded<'_>> {
        if bytes.len() < 12
            || bytes.len() > MAX_IMAGE
            || !bytes.starts_with(prefix(self.path))
            || self.image != digest(bytes)
        {
            return Err(Error::Pairing);
        }
        let len = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        if len > MAX_HEADER || bytes.len() <= 12 + len {
            return Err(Error::Pairing);
        }
        let h: Header = serde_json::from_slice(&bytes[12..12 + len]).map_err(|_| Error::Pairing)?;
        let renderer = &bytes[12 + len..];
        if h.schema != 2
            || h.abi != ABI
            || h.feature != "transfer.local.v1"
            || h.ir != self.ir
            || !matches!(h.ir, 62 | 63)
            || h.path != self.path
            || h.module != self.module
            || h.shell != self.shell
            || h.shell != digest(SHELL.as_bytes())
            || h.plan != self.plan
            || h.binding.plan != self.plan
            || renderer.len() > MAX_VIEW
            || h.renderer != digest(renderer)
            || h.actors as usize != h.slots.len()
            || h.actors > 32
            || h.actor >= h.actors
            || h.slots[h.actor as usize] != h.binding.actor
            || h.slots
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != h.slots.len()
        {
            return Err(Error::Pairing);
        }
        Ok(Decoded {
            placement: Placement {
                path: h.path,
                actor: h.actor,
                slots: h.slots,
            },
            binding: h.binding,
            renderer,
        })
    }
}
