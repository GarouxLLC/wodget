//! Versioned target negotiation. Feature metadata is produced only after checking.
use crate::{Diagnostic, check::err};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    #[default]
    #[serde(rename = "web-legacy")]
    Legacy,
    #[serde(rename = "web-uix-1")]
    Uix1,
}

impl Profile {
    pub fn parse(value: &str) -> Result<Self, Diagnostic> {
        match value {
            "web-legacy" => Ok(Self::Legacy),
            "web-uix-1" => Ok(Self::Uix1),
            _ => Err(err(
                "UIX_PROFILE",
                "unknown target profile; select web-legacy or web-uix-1",
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Features {
    pub schema_version: u32,
    pub profile: Profile,
    pub required_features: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formatting: Option<FormattingMetadata>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormattingMetadata {
    pub locale: String,
    pub data_version: String,
    pub data_sha256: String,
}

impl Features {
    pub(crate) fn checked(
        profile: Profile,
        event_policies: bool,
        defaults: bool,
        slots: bool,
        outputs: bool,
        references: bool,
        assets: bool,
    ) -> Self {
        let mut required_features = vec![];
        if profile == Profile::Uix1 {
            required_features.push("UIX-01.core".into());
            if event_policies {
                required_features.push("UIX-02.events".into());
            }
            if references {
                required_features.push("UIX-02.refs".into());
            }
            if assets {
                required_features.push("UIX-04.v1".into());
            }
            if defaults {
                required_features.push("UIX-05.defaults".into());
            }
            if outputs {
                required_features.push("UIX-05.outputs".into());
            }
            if slots {
                required_features.push("UIX-05.slots".into());
            }
            required_features.push("UIX-14.v1".into());
        }
        Self {
            formatting: None,
            schema_version: 1,
            profile,
            required_features,
        }
    }

    pub fn validate(&self) -> Result<(), Diagnostic> {
        let mut core = self.clone();
        if core
            .required_features
            .iter()
            .any(|f| f == "UIX-14.graphics")
        {
            if !core.required_features.windows(2).all(|p| p[0] < p[1]) {
                return Err(err("UIX_PROFILE", "invalid graphics feature metadata"));
            }
            core.required_features.retain(|f| f != "UIX-14.graphics");
        }
        for feature in [
            "UIX-02.trusted-document-host",
            "UIX-02.pointer-boundary",
            "UIX-02.refs.host",
            "UIX-02.refs.anchors",
            "UIX-07.editor.anchors",
            "UIX-02.text-key",
            "UIX-02.value-refusal",
            "UIX-14.motion",
            "UIX-06.countdown",
            "UIX-07.values",
            "UIX-07.reader",
            "UIX-07.reader.v2",
            "UIX-07.editor",
        ] {
            if core.required_features.iter().any(|f| f == feature) {
                if core.profile != Profile::Uix1
                    || !core.required_features.windows(2).all(|p| p[0] < p[1])
                {
                    return Err(err("UIX_PROFILE", "invalid native interaction metadata"));
                }
                core.required_features.retain(|f| f != feature);
            }
        }
        if core.required_features.iter().any(|f| f == "UIX-05.observe") {
            if core.profile != Profile::Uix1
                || !core.required_features.windows(2).all(|p| p[0] < p[1])
            {
                return Err(err("UIX_PROFILE", "invalid observation metadata"));
            }
            core.required_features.retain(|f| f != "UIX-05.observe");
        }
        if core
            .required_features
            .iter()
            .any(|f| f == "UIX-02.key-time")
        {
            if core.profile != Profile::Uix1
                || !core.required_features.windows(2).all(|p| p[0] < p[1])
            {
                return Err(err("UIX_PROFILE", "invalid key timing metadata"));
            }
            core.required_features.retain(|f| f != "UIX-02.key-time");
        }
        if core
            .required_features
            .iter()
            .any(|f| f == "UIX-05.generics")
        {
            if core.profile != Profile::Uix1
                || !core.required_features.windows(2).all(|p| p[0] < p[1])
            {
                return Err(err("UIX_PROFILE", "invalid generic composition metadata"));
            }
            core.required_features.retain(|f| f != "UIX-05.generics");
        }
        if core
            .required_features
            .iter()
            .any(|f| f == "UIX-06.activation")
        {
            if core.profile != Profile::Uix1
                || !core
                    .required_features
                    .windows(2)
                    .all(|pair| pair[0] < pair[1])
            {
                return Err(err("UIX_PROFILE", "invalid activation service metadata"));
            }
            core.required_features.retain(|f| f != "UIX-06.activation");
        }
        if core.required_features.iter().any(|f| f == "UIX-06.scroll") {
            if core.profile != Profile::Uix1
                || !core
                    .required_features
                    .windows(2)
                    .all(|pair| pair[0] < pair[1])
            {
                return Err(err("UIX_PROFILE", "invalid interaction service metadata"));
            }
            core.required_features.retain(|f| f != "UIX-06.scroll");
        }
        if let Some(metadata) = core.formatting.take() {
            let count = core
                .required_features
                .iter()
                .filter(|f| *f == "UIX-13.v1")
                .count();
            if core.profile != Profile::Uix1
                || count != 1
                || metadata.locale != "en-US"
                || metadata.data_version
                    != format!(
                        "UIX-13.v1/en-US/{}/tzdb-{}",
                        crate::values::formatting::pinned::CURRENCY_VERSION,
                        crate::values::formatting::pinned::TZDB_VERSION
                    )
                || metadata.data_sha256.len() != 64
                || !metadata
                    .data_sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                || !core
                    .required_features
                    .windows(2)
                    .all(|pair| pair[0] < pair[1])
            {
                return Err(err("UIX_PROFILE", "invalid formatting metadata"));
            }
            core.required_features
                .retain(|feature| feature != "UIX-13.v1");
        }
        if ![false, true].into_iter().any(|events| {
            [false, true].into_iter().any(|defaults| {
                [false, true].into_iter().any(|slots| {
                    [false, true].into_iter().any(|outputs| {
                        [false, true].into_iter().any(|references| {
                            [false, true].into_iter().any(|assets| {
                                core == Self::checked(
                                    self.profile,
                                    events,
                                    defaults,
                                    slots,
                                    outputs,
                                    references,
                                    assets,
                                )
                            })
                        })
                    })
                })
            })
        }) {
            return Err(err(
                "UIX_PROFILE",
                "unsupported feature manifest; rebuild with a compatible target compiler",
            ));
        }
        Ok(())
    }
    pub(crate) fn with_formatting(
        mut self,
        artifact: Option<&crate::values::formatting::pinned::Artifact>,
    ) -> Self {
        if let Some(artifact) = artifact {
            self.required_features.push("UIX-13.v1".into());
            self.required_features.sort();
            self.formatting = Some(FormattingMetadata {
                locale: artifact.locale.into(),
                data_version: artifact.tables.version.clone(),
                data_sha256: artifact.digest().expect("checked formatting data"),
            });
        }
        self
    }

    pub(crate) fn with_scroll(mut self, scroll: bool) -> Self {
        if scroll {
            self.required_features.push("UIX-06.scroll".into());
            self.required_features.sort();
        }
        self
    }
    /// The program declares `browser host contract trusted_document_observers`.
    pub(crate) fn with_trusted_document_host(mut self, present: bool) -> Self {
        if present {
            self.required_features
                .push("UIX-02.trusted-document-host".into());
            self.required_features.sort();
        }
        self
    }
    pub(crate) fn with_activation(mut self, activation: bool) -> Self {
        if activation {
            self.required_features.push("UIX-06.activation".into());
            self.required_features.sort();
        }
        self
    }
    pub(crate) fn with_generics(mut self, generics: bool) -> Self {
        if generics {
            self.required_features.push("UIX-05.generics".into());
            self.required_features.sort();
        }
        self
    }
    pub(crate) fn with_key_time(mut self, present: bool) -> Self {
        if present {
            self.required_features.push("UIX-02.key-time".into());
            self.required_features.sort();
        }
        self
    }
    pub(crate) fn with_text_key(mut self, present: bool) -> Self {
        if present {
            self.required_features.push("UIX-02.text-key".into());
            self.required_features.sort();
        }
        self
    }
    pub(crate) fn with_observers(mut self, present: bool) -> Self {
        if present {
            self.required_features.push("UIX-05.observe".into());
            self.required_features.sort();
        }
        self
    }
    pub(crate) fn with_pointer_boundaries(mut self, present: bool) -> Self {
        if present {
            self.required_features
                .push("UIX-02.pointer-boundary".into());
            self.required_features.sort();
        }
        self
    }
    pub(crate) fn with_countdown(mut self, present: bool) -> Self {
        if present {
            self.required_features.push("UIX-06.countdown".into());
            self.required_features.sort();
        }
        self
    }
    pub(crate) fn with_documents(mut self, present: bool) -> Self {
        if present {
            self.required_features.push("UIX-07.values".into());
            self.required_features.sort();
        }
        self
    }
    pub(crate) fn with_document_reader(mut self, present: bool) -> Self {
        if present {
            self.required_features.push("UIX-07.reader".into());
            self.required_features.sort();
        }
        self
    }
    pub(crate) fn with_motion_and_refusal(mut self, motion: bool, refusal: bool) -> Self {
        if motion {
            self.required_features.push("UIX-14.motion".into());
        }
        if refusal {
            self.required_features.push("UIX-02.value-refusal".into());
        }
        self.required_features.sort();
        self
    }
    pub(crate) fn with_editor_anchors(mut self, present: bool) -> Self {
        if present {
            self.required_features.push("UIX-07.editor.anchors".into());
            self.required_features.sort();
        }
        self
    }
    pub(crate) fn with_anchors(mut self, present: bool) -> Self {
        if present {
            self.required_features.push("UIX-02.refs.anchors".into());
            self.required_features.sort();
        }
        self
    }

    pub(crate) fn with_graphics(mut self, present: bool) -> Self {
        if present {
            self.required_features.push("UIX-14.graphics".into());
            self.required_features.sort();
        }
        self
    }

    /// Extend only opted-in emitted bundles; unrelated programs stay byte-stable.
    pub(crate) fn extension_runtime(&self, source: String) -> String {
        let features = ["UIX-14.motion", "UIX-02.value-refusal", "UIX-14.graphics"]
            .into_iter()
            .filter(|feature| self.required_features.iter().any(|f| f == feature))
            .map(|feature| format!("'{feature}'"))
            .collect::<Vec<_>>();
        if features.is_empty() {
            return source;
        }
        let source = if self.profile == Profile::Legacy
            && self
                .required_features
                .iter()
                .any(|f| f == "UIX-14.graphics")
        {
            let anchor = "features.required_features.length!==0";
            assert_eq!(
                source.matches(anchor).count(),
                1,
                "legacy feature bootstrap hook changed"
            );
            source.replacen(anchor, "(features.required_features.length!==1||features.required_features[0]!=='UIX-14.graphics')", 1)
        } else {
            source
        };
        let anchor = "const supportedFeatures=[";
        assert_eq!(
            source.matches(anchor).count(),
            1,
            "feature bootstrap hook changed"
        );
        source.replacen(anchor, &format!("{anchor}{},", features.join(",")), 1)
    }

    pub(crate) fn with_document_interaction(mut self, present: bool) -> Self {
        if present {
            self.required_features.push("UIX-07.reader.v2".into());
            self.required_features.sort();
        }
        self
    }
    pub(crate) fn with_document_editor(mut self, present: bool) -> Self {
        if present {
            self.required_features.push("UIX-07.editor".into());
            self.required_features.sort();
        }
        self
    }
    pub(crate) fn with_host_references(mut self, present: bool) -> Self {
        if present {
            self.required_features.push("UIX-02.refs.host".into());
            self.required_features.sort();
        }
        self
    }
}
