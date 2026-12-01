//! Experimental provider-neutral mounted target. It consumes only a checker-issued
//! wrapper. Host registry admission occurs before actor surfaces or factories.
use crate::providers::neutral::{
    abi::{Delivery, Trust},
    material::CheckedMaterial,
};
use crate::{
    Diagnostic,
    artifacts::Artifacts,
    providers::{Transport, neutral::admission::ProviderChecked},
};
use std::collections::BTreeMap;

/// Compiler-owned resource delivery; this does not change asset identity or policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetDelivery {
    #[default]
    Files,
    Inline,
}

pub fn emit(checked: &ProviderChecked<'_>) -> Result<Artifacts, Diagnostic> {
    emit_with_materials(checked, &BTreeMap::new())
}

/// Explicit bundled snapshots are matched to already approved source identities.
/// Runtime-supplied bindings have no bundled bytes and cannot be overridden here.
pub fn emit_with_materials(
    checked: &ProviderChecked<'_>,
    materials: &BTreeMap<String, CheckedMaterial>,
) -> Result<Artifacts, Diagnostic> {
    emit_with_materials_at(checked, materials, &super::ApplicationBase::default())
}

/// The trusted deployment location uses the same grammar as the standalone target.
pub fn emit_with_materials_at(
    checked: &ProviderChecked<'_>,
    materials: &BTreeMap<String, CheckedMaterial>,
    base: &super::ApplicationBase,
) -> Result<Artifacts, Diagnostic> {
    emit_with_materials_and_delivery_at(checked, materials, base, AssetDelivery::Files)
}

/// Inline delivery derives resource URLs only from the admitted asset snapshots.
pub fn emit_with_materials_and_delivery_at(
    checked: &ProviderChecked<'_>,
    materials: &BTreeMap<String, CheckedMaterial>,
    base: &super::ApplicationBase,
    delivery: AssetDelivery,
) -> Result<Artifacts, Diagnostic> {
    emit_with_profile_and_delivery_at(checked, materials, false, base, delivery)
}

/// Shared-document admission: rejects `print_page` when the mounted root does not
/// own the complete document.
pub(crate) fn admit_shared_document(checked: &crate::check::Checked<'_>) -> Result<(), Diagnostic> {
    if checked
        .deployment
        .operations
        .values()
        .any(|binding| binding.adapter.as_deref() == Some("print_page"))
    {
        return Err(Diagnostic::new(
            "SHARED_DOCUMENT_PROFILE",
            "print_page requires ownership of the complete printed document; shared-document mounts need an explicit host print contract",
            0,
            0,
        ));
    }
    Ok(())
}

/// Static embedded execution admission: requires shared-document admission and
/// `trusted_host` providers only (no dynamic evaluation / confined adapters).
pub(crate) fn admit_static(checked: &crate::check::Checked<'_>) -> Result<(), Diagnostic> {
    admit_shared_document(checked)?;
    let approved = checked.neutral.as_ref().expect("PN checked wrapper");
    if approved
        .bindings
        .values()
        .any(|b| b.manifest().trust != Trust::TrustedHost)
    {
        return Err(Diagnostic::new(
            "PN_STATIC_PROFILE",
            "embed_static supports trusted_host providers only; confined_adapter needs its own execution profile",
            0,
            0,
        ));
    }
    Ok(())
}

pub fn emit_shared_document(checked: &ProviderChecked<'_>) -> Result<Artifacts, Diagnostic> {
    emit_shared_document_with_materials(checked, &BTreeMap::new())
}

pub fn emit_shared_document_with_materials(
    checked: &ProviderChecked<'_>,
    materials: &BTreeMap<String, CheckedMaterial>,
) -> Result<Artifacts, Diagnostic> {
    emit_shared_document_with_materials_and_delivery_at(
        checked,
        materials,
        &super::ApplicationBase::default(),
        AssetDelivery::Files,
    )
}

pub fn emit_shared_document_with_materials_and_delivery_at(
    checked: &ProviderChecked<'_>,
    materials: &BTreeMap<String, CheckedMaterial>,
    base: &super::ApplicationBase,
    delivery: AssetDelivery,
) -> Result<Artifacts, Diagnostic> {
    admit_shared_document(&checked.checked)?;
    emit_with_materials_and_delivery_at(checked, materials, base, delivery)
}

pub fn emit_static_with_materials(
    checked: &ProviderChecked<'_>,
    materials: &BTreeMap<String, CheckedMaterial>,
) -> Result<Artifacts, Diagnostic> {
    emit_static_with_materials_and_delivery_at(
        checked,
        materials,
        &super::ApplicationBase::default(),
        AssetDelivery::Files,
    )
}

pub fn emit_static_with_materials_and_delivery_at(
    checked: &ProviderChecked<'_>,
    materials: &BTreeMap<String, CheckedMaterial>,
    base: &super::ApplicationBase,
    delivery: AssetDelivery,
) -> Result<Artifacts, Diagnostic> {
    admit_static(&checked.checked)?;
    emit_with_profile_and_delivery_at(checked, materials, true, base, delivery)
}

pub(crate) fn emit_with_profile_and_delivery_at(
    checked: &ProviderChecked<'_>,
    materials: &BTreeMap<String, CheckedMaterial>,
    static_execution: bool,
    base: &super::ApplicationBase,
    delivery: AssetDelivery,
) -> Result<Artifacts, Diagnostic> {
    checked
        .checked
        .limits
        .run(|| emit_scoped(checked, materials, static_execution, base, delivery))
}
fn emit_scoped(
    checked: &ProviderChecked<'_>,
    materials: &BTreeMap<String, CheckedMaterial>,
    static_execution: bool,
    base: &super::ApplicationBase,
    delivery: AssetDelivery,
) -> Result<Artifacts, Diagnostic> {
    let core = &checked.checked;
    if static_execution {
        admit_static(core)?;
    }
    let approved = core.neutral.as_ref().expect("PN checked wrapper");
    let error = |message| Diagnostic::new("PN_MATERIAL", message, 0, 0);
    let mut inventory = BTreeMap::new();
    let mut entries = Vec::new();
    let mut bytes = 0usize;
    let mut payloads = BTreeMap::new();
    for (id, binding) in &approved.bindings {
        let manifest = binding.manifest();
        if manifest.delivery != Delivery::Bundled {
            continue;
        }
        let material = materials
            .get(id)
            .ok_or_else(|| error("missing bundled provider material"))?;
        if manifest.source_digest.as_deref() != Some(material.inventory().source_sha256.as_str()) {
            return Err(error(
                "provider source differs from independent approved identity",
            ));
        }
        bytes = bytes.saturating_add(material.bytes());
        if bytes > crate::limits::provider_material_bytes() {
            return Err(error("aggregate bundled provider material exceeds 128 MiB"));
        }
        crate::providers::neutral::source::validate(material.source()).map_err(|_| {
            error(
                "provider must be one self-contained JavaScript factory expression without imports",
            )
        })?;
        let digest = &material.inventory().source_sha256;
        payloads.insert(
            format!("providers/{digest}.js"),
            material.source().to_string(),
        );
        for (name, text) in material.licenses() {
            let hash = &material.inventory().licenses[name].sha256;
            payloads.insert(format!("licenses/providers/{hash}.txt"), text.clone());
        }
        inventory.insert(id.clone(), material.inventory());
        let body = if manifest.trust == Trust::TrustedHost {
            format!("factory:()=>({}\n)", material.source())
        } else {
            format!(
                "source:{}",
                serde_json::to_string(material.source()).unwrap()
            )
        };
        entries.push(format!(
            "[{}]:Object.freeze({{source_digest:{},{body}}})",
            serde_json::to_string(id).unwrap(),
            serde_json::to_string(digest).unwrap()
        ));
    }
    if inventory.len() != materials.len() {
        return Err(error(
            "bundled material includes an unused or runtime binding",
        ));
    }
    let loader = format!("const pnBundled=Object.freeze({{{}}});", entries.join(","));
    // Legacy transports/session adapters retain their own target contracts.
    // An independent host binds semantic identity/logout operations through PN
    // and publishes continuity changes through environment.session.
    if core.deployment.operations.values().any(|b| {
        !matches!(b.transport, Transport::Neutral | Transport::Host)
            || matches!(b.adapter.as_deref(), Some("session_info" | "session_end"))
    }) {
        return Err(Diagnostic::new(
            "PN_TARGET",
            "provider-neutral mounts require neutral or closed browser bindings; legacy session adapters require their original target",
            0,
            0,
        ));
    }
    let mut out = checked.inspection_artifacts();
    if let Some(host_contract) = core.program.host_contract {
        out.files.insert(
            "features.json".into(),
            serde_json::to_string_pretty(&core.features).expect("checked features"),
        );
        out.files.insert(
            "presentation.profile.json".into(),
            serde_json::json!({
                "schema_version":2,"profile":"trusted-document-v1",
                "scope":"document","host_contract":host_contract.name(),
                "asset_delivery":delivery
            })
            .to_string(),
        );
    }
    let routes = super::navigation::plans(core);
    for plan in &routes {
        plan.validate_module_entry()?;
    }
    if !routes.is_empty() {
        out.files.insert(
            "routes.json".into(),
            serde_json::to_string_pretty(&routes).expect("checked routes"),
        );
    }
    let metadata = &out.files["capabilities.bindings.json"];
    let asset_urls = (delivery == AssetDelivery::Inline).then(|| super::assets::inline_urls(core));
    let js = format!(
        "{loader}\n{}",
        super::javascript::emit_embedded(
            core,
            metadata,
            static_execution,
            base,
            asset_urls.as_ref()
        )
    );
    out.files.insert("app.mjs".into(), js);
    out.files.insert(
        "application.json".into(),
        serde_json::json!({
            "schema_version":1,"base":base.as_str()
        })
        .to_string(),
    );
    if static_execution {
        out.files.insert("execution.profile.json".into(), serde_json::json!({
            "schema_version":1,"profile":"pn2.embed.static.v1","abi":"pn2","codec":"pn_value1",
            "actor_execution":"static","trust":["trusted_host"],"delivery":["runtime","bundled"],
            "dynamic_evaluation":false,"host_admission":"authenticate_profile_and_bundle_before_mount"
        }).to_string());
    }
    out.files.extend(payloads);
    out.files.insert(
        "providers.inventory.json".into(),
        serde_json::to_string_pretty(&serde_json::json!({"schema_version":1,"bindings":inventory}))
            .unwrap(),
    );
    // The inspection document of `inspection_artifacts`, with the runtime and
    // mounting members of a compiled bundle; the contract members are kept.
    out.files.insert(
        "capabilities.compatibility.json".into(),
        checked.compatibility(true),
    );
    out.files.insert(
        "app.css".into(),
        match &asset_urls {
            Some(urls) => super::css::emit_inline_assets(core, urls),
            None => super::css::emit(core, ""),
        },
    );
    out.files.insert(
        "ses.js".into(),
        include_str!("../../../vendor/ses-2.3.0.umd.min.js").into(),
    );
    out.files.insert(
        "licenses/ses.txt".into(),
        include_str!("../../../vendor/SES-LICENSE").into(),
    );
    super::formatting::artifacts(core, &mut out.files);
    if !core.assets.manifest.assets.is_empty() {
        core.assets.clone().insert_into(&mut out)?;
    }
    // Material limits and output limits are separate: no successful emitter
    // result may contain more distinct files than the artifact writer admits.
    crate::providers::neutral::fetch_profile::emit(core, static_execution, &mut out)?;
    out.manifest()?;
    Ok(out)
}
