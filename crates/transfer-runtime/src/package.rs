//! Private extension. Standard WIR readers reject the outer v14 image.
//! Its nested portable view remains ordinary WIR. Local values have no wire tag.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

pub const ABI: u32 = 7;
pub const LOADER: &str = include_str!("../assets/bootstrap.mjs");
pub(crate) const PROJECTION: &str = include_str!("../assets/projection.js");
pub fn csp(path: Path) -> &'static str {
    if path == Path::WebSes {
        include_str!("../assets/ses.csp").trim()
    } else {
        include_str!("../assets/static.csp").trim()
    }
}
pub const SHELL: &str = concat!(
    include_str!("../assets/picker.mjs"),
    "\n",
    include_str!("../assets/transfer.mjs")
);
pub const TRANSPORT_SHELL: &str = concat!(
    include_str!("../assets/transport.mjs"),
    "\n",
    include_str!("../assets/picker.mjs"),
    "\n",
    include_str!("../assets/transfer.mjs")
);
pub const LOCAL_SHELL: &str = concat!(
    include_str!("../assets/local.mjs"),
    "\n",
    include_str!("../assets/picker.mjs"),
    "\n",
    include_str!("../assets/transfer.mjs")
);
pub const COMBINED_SHELL: &str = concat!(
    include_str!("../assets/transport.mjs"),
    "\n",
    include_str!("../assets/local.mjs"),
    "\n",
    include_str!("../assets/picker.mjs"),
    "\n",
    include_str!("../assets/transfer.mjs")
);
fn shell_for(program: &author::Program) -> &'static str {
    if program
        .transport
        .as_ref()
        .is_some_and(|p| p.local && p.has_network())
    {
        COMBINED_SHELL
    } else if program.transport.as_ref().is_some_and(|p| p.local) {
        LOCAL_SHELL
    } else if program.transport.is_some() {
        TRANSPORT_SHELL
    } else {
        SHELL
    }
}
fn policy_for(path: Path, program: &author::Program) -> String {
    let base = csp(path);
    if let Some(plan) = &program.transport
        && plan.has_network()
    {
        plan.extend_csp(base)
    } else {
        base.to_owned()
    }
}
pub const PICKER_CSS: &str = include_str!("../assets/picker.css");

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
    program: author::Program,
    csp: Digest,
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
    pub module: Digest,
}
#[cfg(not(target_arch = "wasm32"))]
enum Mode {
    Simulation,
    Selection,
    Transport,
    Local,
    Combined,
}

#[cfg(not(target_arch = "wasm32"))]
impl Deployment {
    /// Lower the resolved actions and view from this exact approval.
    pub fn reviewed_image(
        self,
        program: &wodget::ast::Program,
        policy: &str,
        plan: &str,
        approval: &str,
    ) -> std::result::Result<(Pins, Vec<u8>), wodget::Diagnostic> {
        self.compile(program, policy, plan, approval, Mode::Selection)
    }
    /// Explicit opt-in to the reviewed network steps. Selection-only
    /// packages and simulation packages never inherit this authority.
    pub fn reviewed_transport(
        self,
        program: &wodget::ast::Program,
        policy: &str,
        plan: &str,
        approval: &str,
    ) -> std::result::Result<(Pins, Vec<u8>), wodget::Diagnostic> {
        self.compile(program, policy, plan, approval, Mode::Transport)
    }
    /// Opt in only to approved local text operations. No network transport.
    pub fn reviewed_local(
        self,
        program: &wodget::ast::Program,
        policy: &str,
        plan: &str,
        approval: &str,
    ) -> std::result::Result<(Pins, Vec<u8>), wodget::Diagnostic> {
        self.compile(program, policy, plan, approval, Mode::Local)
    }
    /// Explicit composition only. Both local grants and a network binding are required.
    pub fn reviewed_combined(
        self,
        program: &wodget::ast::Program,
        policy: &str,
        plan: &str,
        approval: &str,
    ) -> std::result::Result<(Pins, Vec<u8>), wodget::Diagnostic> {
        self.compile(program, policy, plan, approval, Mode::Combined)
    }
    /// Separate, pinned test deployment. It cannot open native inputs.
    pub fn reviewed_simulation(
        self,
        program: &wodget::ast::Program,
        policy: &str,
        plan: &str,
        approval: &str,
    ) -> std::result::Result<(Pins, Vec<u8>), wodget::Diagnostic> {
        self.compile(program, policy, plan, approval, Mode::Simulation)
    }
    fn compile(
        self,
        program: &wodget::ast::Program,
        policy: &str,
        plan: &str,
        approval: &str,
        mode: Mode,
    ) -> std::result::Result<(Pins, Vec<u8>), wodget::Diagnostic> {
        let reviewed =
            wodget::language::transfer::reviewed_program(program, policy, plan, approval)?;
        let bad = |_| {
            wodget::Diagnostic::new(
                "TRANSFER_PAIRING",
                "invalid transfer view or owner binding",
                0,
                0,
            )
        };
        let mut code = lower::compile(program, &reviewed).map_err(bad)?;
        code.picker_ui.native = !matches!(mode, Mode::Simulation);
        if matches!(mode, Mode::Combined | Mode::Local)
            && (matches!(mode, Mode::Local) != reviewed.binding.network.is_empty())
        {
            return Err(bad(Error::Pairing));
        }
        if matches!(mode, Mode::Transport | Mode::Local | Mode::Combined) {
            code.transport = Some(
                transport::Plan::compile(
                    program,
                    &reviewed,
                    &code,
                    matches!(mode, Mode::Local | Mode::Combined),
                )
                .map_err(bad)?,
            );
        }
        let renderer = lower::renderer(&self).map_err(bad)?;
        let binding = reviewed.binding;
        let mut pins = Pins {
            path: self.path,
            image: [0; 32],
            module: self.module,
            shell: digest(shell_for(&code).as_bytes()),
            plan: binding.plan,
            ir: code.schema,
            program: code_digest(&code).map_err(bad)?,
            csp: digest(policy_for(self.path, &code).as_bytes()),
        };
        let image = self.package(binding, code, &renderer).map_err(bad)?;
        pins.image = digest(&image);
        let decoded = pins.decode(&image).map_err(bad)?;
        if !pins.path.web() {
            crate::view::Renderer::load(&decoded.placement, decoded.renderer, 1).map_err(bad)?;
        }
        Ok((pins, image))
    }
    fn package(
        self,
        binding: Binding,
        program: author::Program,
        renderer: &[u8],
    ) -> Result<Vec<u8>> {
        let header = Header {
            schema: 3,
            feature: "transfer.local.v1".into(),
            abi: ABI,
            ir: program.schema,
            csp: digest(policy_for(self.path, &program).as_bytes()),
            path: self.path,
            module: self.module,
            shell: digest(shell_for(&program).as_bytes()),
            program,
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
        b"WTJS\x02\0\0\0"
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
    pub program: Digest,
    pub csp: Digest,
}
pub(crate) struct Decoded<'a> {
    pub placement: Placement,
    pub binding: Binding,
    pub program: author::Program,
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
        if h.schema != 3
            || h.abi != ABI
            || h.feature != "transfer.local.v1"
            || h.ir != self.ir
            || h.ir != 62
            || h.ir != h.program.schema
            || self.program != code_digest(&h.program)?
            || self.csp != h.csp
            || self.csp != digest(policy_for(self.path, &h.program).as_bytes())
            || (self.path.web() && renderer != PROJECTION.as_bytes())
            || h.path != self.path
            || h.module != self.module
            || h.shell != self.shell
            || h.shell != digest(shell_for(&h.program).as_bytes())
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
            program: h.program,
            renderer,
        })
    }
}

fn code_digest(p: &author::Program) -> Result<Digest> {
    Ok(digest(&serde_json::to_vec(p).map_err(|_| Error::Pairing)?))
}
impl Pins {
    /// Emit these exact assets with the paired image, before any script.
    pub fn assets(self, image: &[u8]) -> Result<(&'static str, String)> {
        let decoded = self.decode(image)?;
        Ok((
            shell_for(&decoded.program),
            policy_for(self.path, &decoded.program),
        ))
    }
    /// Empty-root, text-only SSR for the exact paired application.
    pub fn ssr(self, image: &[u8]) -> Result<String> {
        let d = self.decode(image)?;
        if !self.path.web() {
            view::Renderer::load(&d.placement, d.renderer, 1)?;
        }
        let text = d.program.project(&d.program.init()?, None)?;
        Ok(include_str!("../assets/ssr.html").trim().replace(
            "CONTENT",
            &text
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;"),
        ))
    }
}
