//! Live closed DOM vocabulary introspection backed directly by `wodget-dom-vocab`.

use crate::ide::types::IdeError;
use serde::{Deserialize, Serialize};
use wodget_dom_vocab::{
    AttrContext, DOM_VOCAB_ABI_VERSION, HTML_VOID_ELEMENTS, LEGACY_TAGS, MAX_ATTR_NAME_BYTES,
    MAX_ATTR_VALUE_BYTES, MAX_CID_BYTES, MAX_INPUT_VALUE_ATTR_BYTES, MAX_TAG_NAME_BYTES, SVG_TAGS,
    UIX1_EXTRA_HTML_TAGS, URL_ATTRS, VocabError, is_allowed_attr_name_for_tag,
    is_allowed_html_tag_ci, is_allowed_tag, is_html_void_element, is_svg_tag, is_svg_void_tag,
    validate_attr,
};

/// Validation context mapped from MCP/LSP queries to [`wodget_dom_vocab::AttrContext`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DomVocabContext {
    #[default]
    Template,
    Wfrm,
    SsrAdopt,
    SsrSerialize,
}

impl DomVocabContext {
    pub fn parse(raw: &str) -> Result<Self, IdeError> {
        match raw {
            "template" | "compiler_static" => Ok(Self::Template),
            "wfrm" | "wfrm_patch" => Ok(Self::Wfrm),
            "ssr_adopt" => Ok(Self::SsrAdopt),
            "ssr_serialize" => Ok(Self::SsrSerialize),
            _ => Err(IdeError::new(
                "INVALID_DOM_CONTEXT",
                format!(
                    "unknown DOM vocab context `{raw}`; expected template, wfrm, ssr_adopt, or ssr_serialize"
                ),
            )),
        }
    }

    pub const fn to_attr_context(self) -> AttrContext {
        match self {
            Self::Template => AttrContext::CompilerStatic,
            Self::Wfrm => AttrContext::WfrmPatch,
            Self::SsrAdopt => AttrContext::SsrAdopt,
            Self::SsrSerialize => AttrContext::SsrSerialize,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttrValidationOutcome {
    pub name: String,
    pub allowed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub is_url_attr: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UrlAttrRules {
    pub url_attributes: Vec<String>,
    pub allowed_schemes: Vec<String>,
    pub relative_urls_allowed: bool,
    pub max_value_bytes: usize,
    pub max_input_value_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReservedAttrRules {
    pub blocked_prefixes_and_names: Vec<String>,
    pub controlled_cid_attr: String,
    pub controlled_cid_allowed_in_context: bool,
    pub max_cid_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleAttrRules {
    pub allowed_in_context: bool,
    pub custom_properties_only: bool,
    pub max_declarations: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomVocabReport {
    pub dom_vocab_abi_version: u32,
    pub context: DomVocabContext,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub void_element: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_attributes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attr_validation: Option<AttrValidationOutcome>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub html_tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub svg_tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub void_elements: Vec<String>,
    pub limits: DomVocabLimits,
    pub url_rules: UrlAttrRules,
    pub reserved_data_wodget_rules: ReservedAttrRules,
    pub style_rules: StyleAttrRules,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomVocabLimits {
    pub max_tag_name_bytes: usize,
    pub max_attr_name_bytes: usize,
    pub max_attr_value_bytes: usize,
    pub max_input_value_attr_bytes: usize,
}

const CANDIDATE_HTML_ATTRS: &[&str] = &[
    "id",
    "class",
    "title",
    "role",
    "tabindex",
    "hidden",
    "inert",
    "spellcheck",
    "draggable",
    "popover",
    "focus-on-mount",
    "scroll-key",
    "scroll-root",
    "behavior-scope",
    "anchor",
    "href",
    "target",
    "rel",
    "download",
    "src",
    "alt",
    "width",
    "height",
    "loading",
    "decoding",
    "type",
    "name",
    "value",
    "placeholder",
    "disabled",
    "checked",
    "readonly",
    "required",
    "autofocus",
    "autocomplete",
    "min",
    "max",
    "step",
    "minlength",
    "maxlength",
    "inputmode",
    "enterkeyhint",
    "indeterminate",
    "group",
    "option",
    "list",
    "pattern",
    "size",
    "multiple",
    "rows",
    "cols",
    "wrap",
    "selected",
    "label",
    "novalidate",
    "for",
    "open",
    "closedby",
    "low",
    "high",
    "optimum",
    "colspan",
    "rowspan",
    "headers",
    "scope",
    "abbr",
    "start",
    "reversed",
    "datetime",
    "style",
    "native:range",
    "data-wodget-cid",
];

const CANDIDATE_SVG_ATTRS: &[&str] = &[
    "id",
    "class",
    "title",
    "role",
    "tabindex",
    "fill",
    "stroke",
    "stroke-width",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-dasharray",
    "stroke-dashoffset",
    "opacity",
    "fill-opacity",
    "stroke-opacity",
    "clip-path",
    "pointer-events",
    "width",
    "height",
    "x",
    "y",
    "x1",
    "x2",
    "y1",
    "y2",
    "cx",
    "cy",
    "r",
    "d",
    "points",
    "transform",
    "marker-start",
    "marker-mid",
    "marker-end",
    "viewBox",
    "preserveAspectRatio",
    "rx",
    "ry",
    "dx",
    "dy",
    "dominant-baseline",
    "text-anchor",
    "fx",
    "fy",
    "gradientUnits",
    "clipPathUnits",
    "offset",
    "stop-color",
    "stop-opacity",
    "refX",
    "refY",
    "markerWidth",
    "markerHeight",
    "markerUnits",
    "orient",
    "style",
];

/// Returns all closed HTML tags admitted in `web-uix-1` (excluding SVG tags).
pub fn all_html_tags() -> Vec<String> {
    let mut tags: Vec<String> = LEGACY_TAGS
        .iter()
        .copied()
        .filter(|t| !is_svg_tag(t))
        .chain(UIX1_EXTRA_HTML_TAGS.iter().copied())
        .map(str::to_owned)
        .collect();
    tags.sort();
    tags.dedup();
    tags
}

/// Returns all closed SVG tags.
pub fn all_svg_tags() -> Vec<String> {
    SVG_TAGS.iter().map(|t| (*t).to_owned()).collect()
}

/// Enumerates exact allowed non-wildcard attributes for `tag` in `ctx` by probing
/// `wodget_dom_vocab::is_allowed_attr_name_for_tag` directly.
pub fn allowed_attrs_for_tag(tag: &str, ctx: DomVocabContext) -> Vec<String> {
    let attr_ctx = ctx.to_attr_context();
    let is_svg = is_svg_tag(tag);
    if !is_allowed_tag(tag, is_svg) {
        return Vec::new();
    }
    let pool = if is_svg {
        CANDIDATE_SVG_ATTRS
    } else {
        CANDIDATE_HTML_ATTRS
    };
    pool.iter()
        .copied()
        .filter(|name| is_allowed_attr_name_for_tag(tag, is_svg, name, attr_ctx))
        .map(str::to_owned)
        .collect()
}

/// Queries the live closed DOM vocabulary directly from `wodget-dom-vocab`.
pub fn query_dom_vocab(
    tag: Option<&str>,
    attr: Option<&str>,
    value: Option<&str>,
    context: DomVocabContext,
) -> DomVocabReport {
    let attr_ctx = context.to_attr_context();
    let url_rules = UrlAttrRules {
        url_attributes: URL_ATTRS.iter().map(|s| (*s).to_owned()).collect(),
        allowed_schemes: vec!["http".into(), "https".into()],
        relative_urls_allowed: true,
        max_value_bytes: MAX_ATTR_VALUE_BYTES,
        max_input_value_bytes: MAX_INPUT_VALUE_ATTR_BYTES,
    };
    let reserved_data_wodget_rules = ReservedAttrRules {
        blocked_prefixes_and_names: vec![
            "data-wodget".into(),
            "data-wodget-*".into(),
            "data-actor-root".into(),
            "data-compartment".into(),
            "data-ifc-actor".into(),
        ],
        controlled_cid_attr: "data-wodget-cid".into(),
        controlled_cid_allowed_in_context: matches!(
            attr_ctx,
            AttrContext::WfrmPatch | AttrContext::SsrAdopt
        ),
        max_cid_bytes: MAX_CID_BYTES,
    };
    let style_rules = StyleAttrRules {
        allowed_in_context: matches!(attr_ctx, AttrContext::WfrmPatch),
        custom_properties_only: true,
        max_declarations: 64,
    };
    let limits = DomVocabLimits {
        max_tag_name_bytes: MAX_TAG_NAME_BYTES,
        max_attr_name_bytes: MAX_ATTR_NAME_BYTES,
        max_attr_value_bytes: MAX_ATTR_VALUE_BYTES,
        max_input_value_attr_bytes: MAX_INPUT_VALUE_ATTR_BYTES,
    };

    let Some(raw_tag) = tag else {
        let attr_validation = attr.map(|name| {
            let probe_val = value.unwrap_or("sample");
            let res = validate_attr("div", false, name, probe_val, attr_ctx);
            AttrValidationOutcome {
                name: name.to_owned(),
                allowed: res.is_ok(),
                error: res.err().map(vocab_error_name),
                is_url_attr: wodget_dom_vocab::is_url_attr(name),
            }
        });
        return DomVocabReport {
            dom_vocab_abi_version: DOM_VOCAB_ABI_VERSION,
            context,
            tag: None,
            allowed: None,
            namespace: None,
            void_element: None,
            allowed_attributes: Vec::new(),
            attr_validation,
            html_tags: all_html_tags(),
            svg_tags: all_svg_tags(),
            void_elements: HTML_VOID_ELEMENTS.iter().map(|s| (*s).to_owned()).collect(),
            limits,
            url_rules,
            reserved_data_wodget_rules,
            style_rules,
        };
    };

    let is_svg = is_svg_tag(raw_tag);
    let is_html = !is_svg && is_allowed_html_tag_ci(raw_tag);
    let allowed = is_svg || is_html;
    let namespace = if is_svg {
        "svg"
    } else if is_html {
        "html"
    } else {
        "disallowed"
    };
    let void_element = if is_svg {
        is_svg_void_tag(raw_tag)
    } else {
        is_html_void_element(raw_tag)
    };
    let allowed_attributes = if allowed {
        allowed_attrs_for_tag(raw_tag, context)
    } else {
        Vec::new()
    };
    let attr_validation = attr.map(|name| {
        let probe_val = value.unwrap_or_else(|| {
            if name.eq_ignore_ascii_case("style") {
                "--gap:8px"
            } else if name == "data-wodget-cid" {
                "a0/0"
            } else {
                "sample"
            }
        });
        let res = validate_attr(raw_tag, is_svg, name, probe_val, attr_ctx);
        AttrValidationOutcome {
            name: name.to_owned(),
            allowed: res.is_ok(),
            error: res.err().map(vocab_error_name),
            is_url_attr: wodget_dom_vocab::is_url_attr(name),
        }
    });

    DomVocabReport {
        dom_vocab_abi_version: DOM_VOCAB_ABI_VERSION,
        context,
        tag: Some(raw_tag.to_owned()),
        allowed: Some(allowed),
        namespace: Some(namespace.to_owned()),
        void_element: Some(void_element),
        allowed_attributes,
        attr_validation,
        html_tags: Vec::new(),
        svg_tags: Vec::new(),
        void_elements: Vec::new(),
        limits,
        url_rules,
        reserved_data_wodget_rules,
        style_rules,
    }
}

fn vocab_error_name(err: VocabError) -> String {
    match err {
        VocabError::InvalidTag => "InvalidTag",
        VocabError::InvalidAttrName => "InvalidAttrName",
        VocabError::EventHandlerAttr => "EventHandlerAttr",
        VocabError::ReservedAttr => "ReservedAttr",
        VocabError::DisallowedAttr => "DisallowedAttr",
        VocabError::UnsafeUrl => "UnsafeUrl",
        VocabError::UnsafeStyle => "UnsafeStyle",
        VocabError::UnsafeSvgUrlRef => "UnsafeSvgUrlRef",
        VocabError::AttrValueTooLong => "AttrValueTooLong",
    }
    .to_owned()
}
