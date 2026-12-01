//! Pure experimental build selection. No file acquisition, provider execution,
//! authority generation, network resolution or dynamic operation registration.
use super::{Error, Result, abi::Delivery, admission::ProviderChecked, material};
use crate::{Diagnostic, artifacts::Artifacts};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Target {
    Embed,
    SharedDocument,
    EmbedStatic,
}

/// Version of the build plan. Version 1 could carry the removed
/// `flow_enforcement` member and is rejected, never defaulted.
pub const SCHEMA_VERSION: u32 = 3;

/// Explicit application runtime choice. Provider contracts never select it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ValueProfile {
    #[default]
    Bounded,
    Complete,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    schema_version: u32,
    target: Target,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    value_profile: Option<ValueProfile>,
    #[serde(default = "root_base")]
    application_base: String,
    #[serde(default)]
    asset_delivery: crate::web::embed::AssetDelivery,
    pub(crate) materials: BTreeMap<String, material::SourceRequest>,
}

fn root_base() -> String {
    "/".into()
}

impl Plan {
    /// Close delivery before admission; the checked value retains it through emission.
    pub fn admit<'a>(
        &self,
        program: &crate::ast::Program,
        policy: &'a crate::check::Policy,
        profile: crate::web::profile::Profile,
        inputs: &super::admission::Inputs,
        approval: &crate::boundary::admission::Policy,
    ) -> std::result::Result<ProviderChecked<'a>, Diagnostic> {
        self.validate()
            .map_err(|_| Diagnostic::new("PN_BUILD", "invalid build plan", 0, 0))?;
        let mut checked = super::admission::check_with_delivery(
            program,
            policy,
            profile,
            inputs,
            approval,
            self.asset_delivery,
        )?;
        checked
            .checked
            .neutral
            .as_mut()
            .expect("PN checked wrapper")
            .value_profile = self.value_profile.unwrap_or_default();
        self.check(&checked)?;
        Ok(checked)
    }
    pub fn parse(raw: &str) -> Result<Self> {
        if raw.len() > crate::limits::provider_package_bytes() {
            return Err(Error::Budget);
        }
        let tree = super::parse_tree(
            raw,
            crate::limits::provider_metadata_nodes(),
            crate::limits::provider_schema_work(),
        )?;
        // A version 1 plan is a version error whether or not it carries the
        // removed `flow_enforcement` member, decided before typed decoding.
        if tree["schema_version"] != 2 && tree["schema_version"] != SCHEMA_VERSION {
            return Err(Error::Version);
        }
        if tree["schema_version"] == 2 && tree.get("value_profile").is_some() {
            return Err(Error::Version);
        }
        let plan: Self = serde_json::from_value(tree).map_err(|_| Error::Schema)?;
        plan.validate()?;
        Ok(plan)
    }

    fn validate(&self) -> Result<()> {
        if !matches!(self.schema_version, 2 | 3)
            || (self.schema_version == 3) != self.value_profile.is_some()
        {
            return Err(Error::Version);
        }
        crate::web::ApplicationBase::parse(&self.application_base).map_err(|_| Error::Value)?;
        if self.materials.len() > crate::limits::provider_declarations() {
            return Err(Error::Budget);
        }
        Ok(())
    }

    pub fn check(&self, checked: &ProviderChecked<'_>) -> std::result::Result<(), Diagnostic> {
        let error = |message| Diagnostic::new("PN_BUILD", message, 0, 0);
        self.validate()
            .map_err(|_| error("invalid build plan version, application base or budget"))?;
        let approved = checked
            .checked
            .neutral
            .as_ref()
            .expect("PN checked wrapper");
        if approved.value_profile != self.value_profile.unwrap_or_default() {
            return Err(error(
                "build value profile differs from admitted application profile",
            ));
        }
        let expected: BTreeSet<_> = approved
            .bindings
            .iter()
            .filter(|(_, binding)| binding.manifest().delivery == Delivery::Bundled)
            .map(|(id, _)| id)
            .collect();
        let actual: BTreeSet<_> = self.materials.keys().collect();
        if expected != actual {
            return Err(error(
                "build material IDs must exactly match selected bundled bindings",
            ));
        }
        if matches!(self.target, Target::EmbedStatic) {
            crate::web::embed::admit_static(&checked.checked)?;
        }
        if matches!(self.target, Target::SharedDocument) {
            crate::web::embed::admit_shared_document(&checked.checked)?;
        }
        Ok(())
    }

    pub fn emit(
        &self,
        checked: &ProviderChecked<'_>,
        materials: &BTreeMap<String, material::CheckedMaterial>,
    ) -> std::result::Result<Artifacts, Diagnostic> {
        self.check(checked)?;
        let base = crate::web::ApplicationBase::parse(&self.application_base)?;
        match self.target {
            Target::EmbedStatic => crate::web::embed::emit_static_with_materials_and_delivery_at(
                checked,
                materials,
                &base,
                self.asset_delivery,
            ),
            Target::Embed => crate::web::embed::emit_with_materials_and_delivery_at(
                checked,
                materials,
                &base,
                self.asset_delivery,
            ),
            Target::SharedDocument => {
                crate::web::embed::emit_shared_document_with_materials_and_delivery_at(
                    checked,
                    materials,
                    &base,
                    self.asset_delivery,
                )
            }
        }
    }
}

#[cfg(test)]
mod value_profile_tests {
    use super::Plan;
    #[test]
    fn complete_values_require_an_explicit_versioned_build_profile() {
        assert!(
            Plan::parse(
                r#"{"schema_version":3,"target":"embed","materials":{},"value_profile":"complete"}"#
            )
            .is_ok()
        );
        assert!(
            Plan::parse(
                r#"{"schema_version":3,"target":"embed","materials":{},"value_profile":"bounded"}"#
            )
            .is_ok()
        );
        assert!(Plan::parse(r#"{"schema_version":3,"target":"embed","materials":{}}"#).is_err());
        assert!(
            Plan::parse(
                r#"{"schema_version":2,"target":"embed","materials":{},"value_profile":"complete"}"#
            )
            .is_err()
        );
        assert!(
            Plan::parse(
                r#"{"schema_version":2,"target":"embed","materials":{},"value_profile":null}"#
            )
            .is_err()
        );
        let legacy =
            Plan::parse(r#"{"schema_version":2,"target":"embed","materials":{}}"#).unwrap();
        let encoded = serde_json::to_string(&legacy).unwrap();
        assert!(!encoded.contains("value_profile"));
        assert!(Plan::parse(&encoded).is_ok());
    }
}
