//! Deterministic native HTML/SVG admission used while constructing the checked tree.
use crate::{Diagnostic, ast::*, check::err};
use std::collections::BTreeMap;
pub(crate) static TARGET: crate::language::target::Target = crate::language::target::Target {
    profile: super::profile::Profile::Legacy,
    styles,
    host_binding: super::host_adapters::validate,
    input_port: super::host_adapters::input_port,
    scroll_service: super::interaction_services::is_scroll,
    countdown_service: super::countdown::is_countdown,
    activation_service: super::activation::observation,
    observes_view_commit: super::host_adapters::observes_view_commit,
    observes_modality: super::host_adapters::observes_modality,
    events_observe_modality: super::host_adapters::events_observe_modality,
    changes_browser_defaults: super::host_adapters::changes_browser_defaults,
    changes_browser_focus: super::host_adapters::changes_browser_focus,
    focusable_view: super::host_adapters::focusable_view,
    document_effects: super::host_adapters::document_effects,
    shared_presentation: super::focus_effects::shared_presentation,
    automatic_focus: super::focus_effects::automatic,
    links: super::navigation::admit_links,
    tag: |tag| TAGS.contains(&tag),
    static_attribute,
    binding_type,
    dynamic_type,
    event,
    structure,
    check_ids,
};
fn styles(program: &Program) -> Result<(), Diagnostic> {
    styles_shared(program)?;
    if let Some(style) = program
        .styles
        .iter()
        .find(|style| super::styles::animations::new_rule(style))
    {
        return Err(err(
            "UIX_STYLE_PROFILE",
            "animations and generated/selection styling require web-uix-1",
        )
        .at_span(style.span));
    }
    Ok(())
}
pub(crate) fn styles_shared(program: &Program) -> Result<(), Diagnostic> {
    if !crate::css::identifier(&program.layout) {
        return Err(err("STYLE", "layout requires a class name"));
    }
    crate::css::validate(&program.styles)?;
    super::typed_styles::validate(program)
}
pub const TAGS: &[&str] = &[
    "section",
    "div",
    "article",
    "header",
    "footer",
    "main",
    "nav",
    "aside",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "p",
    "span",
    "strong",
    "em",
    "small",
    "b",
    "i",
    "ul",
    "ol",
    "li",
    "dl",
    "dt",
    "dd",
    "table",
    "caption",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "th",
    "td",
    "label",
    "input",
    "textarea",
    "button",
    "form",
    "output",
    "br",
    "hr",
    "select",
    "option",
    "svg",
    "g",
    "circle",
    "rect",
    "line",
    "path",
    "text",
    "polyline",
    "polygon",
    "ellipse",
    "tspan",
    "defs",
    "linearGradient",
    "radialGradient",
    "stop",
    "clipPath",
    "marker",
    "dialog",
    "a",
];
const TEXT_INPUT_TYPES: &[&str] = &[
    "text",
    "search",
    "email",
    "tel",
    "url",
    "date",
    "datetime-local",
    "time",
    "month",
    "week",
];
#[derive(Clone, Copy, Default)]
struct SvgContext<'a> {
    parent: Option<&'a str>,
    in_svg: bool,
    in_defs: bool,
    tspan_depth: usize,
}

fn is_whitespace_literal(expr: &Expr) -> bool {
    matches!(&expr.kind, ExprKind::Literal(Value::Text(text)) if text.trim().is_empty())
}

fn has_focus_attribute(attributes: &[Attribute]) -> bool {
    attributes.iter().any(|attr| {
        matches!(
            attr,
            Attribute::Static { name, .. } | Attribute::Dynamic { name, .. }
                if matches!(name.as_str(), "tabindex" | "focus-on-mount" | "autofocus")
        )
    })
}

fn has_event_attribute(attributes: &[Attribute]) -> bool {
    attributes
        .iter()
        .any(|attr| matches!(attr, Attribute::Event { .. }))
}

fn gradient_stop_bounds(nodes: &[Node]) -> Result<(usize, usize), Diagnostic> {
    let mut min_count = 0usize;
    let mut max_count = 0usize;
    for node in nodes {
        match node {
            Node::Element { tag, .. } if tag == "stop" => {
                min_count = min_count.saturating_add(1);
                max_count = max_count.saturating_add(1);
            }
            Node::If { yes, no, .. } => {
                let (ymin, ymax) = gradient_stop_bounds(yes)?;
                let (nmin, nmax) = gradient_stop_bounds(no)?;
                min_count = min_count.saturating_add(ymin.min(nmin));
                max_count = max_count.saturating_add(ymax.max(nmax));
            }
            Node::Outlet { children, .. } => {
                let (cmin, cmax) = gradient_stop_bounds(children)?;
                min_count = min_count.saturating_add(cmin);
                max_count = max_count.saturating_add(cmax);
            }
            Node::Each { span, .. } => {
                return Err(err(
                    "DOM_STRUCTURE",
                    "gradient stops must be statically bounded (2..=64 stops)",
                )
                .at_span(*span));
            }
            Node::Text { value } if is_whitespace_literal(value) => {}
            Node::Text { value } => {
                return Err(err("DOM_STRUCTURE", "gradient cannot contain text content")
                    .at_span(value.span));
            }
            Node::Element { span, .. } => {
                return Err(
                    err("DOM_STRUCTURE", "gradient may only contain stop elements").at_span(*span),
                );
            }
        }
    }
    Ok((min_count, max_count))
}

fn check_ids_scoped<'a>(
    nodes: &'a [Node],
    isolated_fills: bool,
    ctx: SvgContext<'a>,
) -> Result<(), Diagnostic> {
    let mut ids = BTreeMap::new();
    let mut references = vec![];
    check_ids_walk(nodes, isolated_fills, ctx, &mut ids, &mut references)?;
    for (key, id, span) in references {
        let Some(target_tag) = ids.get(id) else {
            return Err(err("DOM_REFERENCE", format!("unknown actor-local id {id}")).at_span(span));
        };
        if key == "for" && !["input", "textarea", "select", "button", "output"].contains(target_tag)
        {
            return Err(
                err("DOM_REFERENCE", "label target must be a labelable control").at_span(span),
            );
        }
        if matches!(key, "fill" | "stroke")
            && !matches!(*target_tag, "linearGradient" | "radialGradient")
        {
            return Err(err(
                "DOM_REFERENCE",
                "SVG paint url(#id) target must be linearGradient or radialGradient",
            )
            .at_span(span));
        }
        if key == "clip-path" && *target_tag != "clipPath" {
            return Err(err(
                "DOM_REFERENCE",
                "SVG clip-path url(#id) target must be clipPath",
            )
            .at_span(span));
        }
        if matches!(key, "marker-start" | "marker-mid" | "marker-end") && *target_tag != "marker" {
            return Err(
                err("DOM_REFERENCE", "SVG marker url(#id) target must be marker").at_span(span),
            );
        }
    }
    Ok(())
}

fn check_ids_walk<'a>(
    nodes: &'a [Node],
    isolated_fills: bool,
    ctx: SvgContext<'a>,
    ids: &mut BTreeMap<&'a str, &'a str>,
    references: &mut Vec<(&'static str, &'a str, Span)>,
) -> Result<(), Diagnostic> {
    for node in nodes {
        match node {
            Node::Text { value } => {
                if !is_whitespace_literal(value)
                    && matches!(
                        ctx.parent,
                        Some("defs" | "linearGradient" | "radialGradient" | "clipPath" | "marker")
                    )
                {
                    return Err(err(
                        "DOM_STRUCTURE",
                        "SVG definition container cannot contain text content",
                    )
                    .at_span(value.span));
                }
            }
            Node::If { yes, no, .. } => {
                check_ids_walk(yes, isolated_fills, ctx, ids, references)?;
                check_ids_walk(no, isolated_fills, ctx, ids, references)?;
            }
            Node::Each { children, .. }
            | Node::Outlet {
                isolated: true,
                children,
                ..
            } => check_ids_scoped(children, isolated_fills, ctx)?,
            Node::Outlet { children, .. } => {
                check_ids_walk(children, isolated_fills, ctx, ids, references)?;
            }
            Node::Element {
                span,
                tag,
                attributes,
                children,
                ..
            } => {
                let tag_str = tag.as_str();
                if isolated_fills && ["fill", "slot"].contains(&tag_str) {
                    check_ids_scoped(children, isolated_fills, ctx)?;
                    continue;
                }
                let is_component = tag_str
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_uppercase());
                if !is_component {
                    match ctx.parent {
                        Some("defs")
                            if !matches!(
                                tag_str,
                                "linearGradient" | "radialGradient" | "clipPath" | "marker"
                            ) =>
                        {
                            return Err(err(
                                "DOM_STRUCTURE",
                                "defs may only contain linearGradient, radialGradient, clipPath, or marker",
                            )
                            .at_span(*span));
                        }
                        Some("linearGradient" | "radialGradient") if tag_str != "stop" => {
                            return Err(err(
                                "DOM_STRUCTURE",
                                "gradient may only contain stop elements",
                            )
                            .at_span(*span));
                        }
                        Some("clipPath")
                            if !matches!(
                                tag_str,
                                "rect" | "circle" | "ellipse" | "polygon" | "path"
                            ) =>
                        {
                            return Err(err(
                                "DOM_STRUCTURE",
                                "clipPath may only contain rect, circle, ellipse, polygon, or path",
                            )
                            .at_span(*span));
                        }
                        Some("marker")
                            if !matches!(
                                tag_str,
                                "path"
                                    | "polygon"
                                    | "circle"
                                    | "rect"
                                    | "ellipse"
                                    | "line"
                                    | "polyline"
                            ) =>
                        {
                            return Err(err(
                                "DOM_STRUCTURE",
                                "marker may only contain path, polygon, circle, rect, ellipse, line, or polyline",
                            )
                            .at_span(*span));
                        }
                        Some("tspan") if tag_str != "tspan" => {
                            return Err(err(
                                "DOM_STRUCTURE",
                                "tspan may only contain text or nested tspan elements",
                            )
                            .at_span(*span));
                        }
                        _ => {}
                    }
                    match tag_str {
                        "defs" => {
                            if !ctx.in_svg || ctx.in_defs {
                                return Err(err(
                                    "DOM_STRUCTURE",
                                    "defs must appear as a descendant of svg outside another defs",
                                )
                                .at_span(*span));
                            }
                        }
                        "linearGradient" | "radialGradient" => {
                            if ctx.parent != Some("defs") {
                                return Err(err(
                                    "DOM_STRUCTURE",
                                    "gradient must be a direct child of defs",
                                )
                                .at_span(*span));
                            }
                            let (min_stops, max_stops) = gradient_stop_bounds(children)?;
                            if min_stops < 2 || max_stops > crate::limits::css_gradient_stops() {
                                return Err(err(
                                    "DOM_STRUCTURE",
                                    "gradient requires between 2 and 64 stop children",
                                )
                                .at_span(*span));
                            }
                        }
                        "stop" => {
                            if !matches!(ctx.parent, Some("linearGradient" | "radialGradient")) {
                                return Err(err(
                                    "DOM_STRUCTURE",
                                    "stop must be a direct child of linearGradient or radialGradient",
                                )
                                .at_span(*span));
                            }
                        }
                        "clipPath" => {
                            if ctx.parent != Some("defs") {
                                return Err(err(
                                    "DOM_STRUCTURE",
                                    "clipPath must be a direct child of defs",
                                )
                                .at_span(*span));
                            }
                        }
                        "marker" => {
                            if ctx.parent != Some("defs") {
                                return Err(err(
                                    "DOM_STRUCTURE",
                                    "marker must be a direct child of defs",
                                )
                                .at_span(*span));
                            }
                        }
                        "ellipse" => {
                            if !matches!(ctx.parent, Some("svg" | "g" | "clipPath" | "marker")) {
                                return Err(err(
                                    "DOM_STRUCTURE",
                                    "ellipse must appear inside svg, g, clipPath, or marker",
                                )
                                .at_span(*span));
                            }
                        }
                        "tspan" => {
                            if !matches!(ctx.parent, Some("text" | "tspan")) {
                                return Err(err(
                                    "DOM_STRUCTURE",
                                    "tspan must appear inside text or tspan",
                                )
                                .at_span(*span));
                            }
                            if ctx.tspan_depth + 1 > 4 {
                                return Err(err(
                                    "DOM_STRUCTURE",
                                    "tspan nesting depth cannot exceed 4",
                                )
                                .at_span(*span));
                            }
                        }
                        _ => {}
                    }
                    let in_defs = ctx.in_defs || tag_str == "defs";
                    if in_defs {
                        if has_event_attribute(attributes) {
                            return Err(err(
                                "DOM_EVENT",
                                "event handlers are not allowed inside SVG defs",
                            )
                            .at_span(*span));
                        }
                        if has_focus_attribute(attributes) {
                            return Err(err(
                                "DOM_STRUCTURE",
                                "focus attributes are not allowed inside SVG defs",
                            )
                            .at_span(*span));
                        }
                    }
                }

                if static_attr(attributes, "id").is_some_and(|id| ids.insert(id, tag_str).is_some())
                {
                    return Err(err("DUPLICATE", "duplicate actor-local id").at_span(*span));
                }
                for key in ["for", "aria-labelledby", "aria-describedby", "anchor"] {
                    if let Some(value) = static_attr(attributes, key) {
                        for id in value.split_whitespace() {
                            references.push((key, id, *span));
                        }
                    }
                }
                if svg_tag(tag_str) {
                    for key in [
                        "fill",
                        "stroke",
                        "clip-path",
                        "marker-start",
                        "marker-mid",
                        "marker-end",
                    ] {
                        if let Some(value) = static_attr(attributes, key)
                            && let Some(id) = url_fragment_id(value)
                        {
                            references.push((key, id, *span));
                        }
                    }
                }
                if is_component {
                    check_ids_scoped(children, isolated_fills, ctx)?;
                } else {
                    let child_ctx = SvgContext {
                        parent: Some(tag_str),
                        in_svg: ctx.in_svg || tag_str == "svg",
                        in_defs: ctx.in_defs || tag_str == "defs",
                        tspan_depth: if tag_str == "tspan" {
                            ctx.tspan_depth + 1
                        } else {
                            0
                        },
                    };
                    check_ids_walk(children, isolated_fills, child_ctx, ids, references)?;
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn check_ids(nodes: &[Node]) -> Result<(), Diagnostic> {
    check_ids_mode(nodes, false)
}
pub(crate) fn check_ids_mode(nodes: &[Node], isolated_fills: bool) -> Result<(), Diagnostic> {
    check_ids_scoped(nodes, isolated_fills, SvgContext::default())
}

pub(crate) fn svg_tag(tag: &str) -> bool {
    [
        "svg",
        "g",
        "circle",
        "rect",
        "line",
        "path",
        "text",
        "polyline",
        "polygon",
        "ellipse",
        "tspan",
        "defs",
        "linearGradient",
        "radialGradient",
        "stop",
        "clipPath",
        "marker",
    ]
    .contains(&tag)
}

pub(crate) fn svg_non_interactive_tag(tag: &str) -> bool {
    matches!(
        tag,
        "defs" | "linearGradient" | "radialGradient" | "stop" | "clipPath" | "marker" | "tspan"
    )
}

fn svg_transform_tag(tag: &str) -> bool {
    matches!(
        tag,
        "g" | "rect" | "circle" | "ellipse" | "line" | "path" | "polyline" | "polygon" | "text"
    )
}

fn svg_marker_target_tag(tag: &str) -> bool {
    matches!(tag, "line" | "path" | "polyline" | "polygon")
}

pub(crate) fn url_fragment_id(value: &str) -> Option<&str> {
    let inner = value.strip_prefix("url(#")?.strip_suffix(')')?;
    crate::css::identifier(inner).then_some(inner)
}

fn scan_svg_number(bytes: &[u8], start: usize) -> Option<(usize, f64)> {
    let mut i = start;
    if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
        i += 1;
    }
    let int_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - int_start;
    let mut frac_digits = 0usize;
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        frac_digits = i - frac_start;
    }
    if int_digits == 0 && frac_digits == 0 {
        return None;
    }
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        i += 1;
        if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return None;
        }
    }
    let slice = std::str::from_utf8(&bytes[start..i]).ok()?;
    let n = slice.parse::<f64>().ok()?;
    n.is_finite().then_some((i, n))
}

fn parse_svg_number(value: &str) -> Option<f64> {
    let bytes = value.as_bytes();
    let (end, n) = scan_svg_number(bytes, 0)?;
    (end == bytes.len()).then_some(n)
}

fn svg_number_list(value: &str) -> Option<Vec<f64>> {
    let bytes = value.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let mut nums = Vec::new();
    while i < bytes.len() {
        let tok_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b',' {
            i += 1;
        }
        if i == tok_start {
            return None;
        }
        let token = std::str::from_utf8(&bytes[tok_start..i]).ok()?;
        nums.push(parse_svg_number(token)?);
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b',' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i == bytes.len() {
                return None;
            }
        }
    }
    Some(nums)
}

fn valid_svg_unit_interval(value: &str) -> bool {
    parse_svg_number(value).is_some_and(|n| (0.0..=1.0).contains(&n))
}

fn valid_svg_percent_0_100(value: &str) -> bool {
    value
        .strip_suffix('%')
        .and_then(parse_svg_number)
        .is_some_and(|n| (0.0..=100.0).contains(&n))
}

fn valid_svg_gradient_coord(value: &str) -> bool {
    parse_svg_number(value).is_some() || valid_svg_percent_0_100(value)
}

fn valid_svg_stop_offset(value: &str) -> bool {
    valid_svg_unit_interval(value) || valid_svg_percent_0_100(value)
}

fn valid_svg_viewbox(value: &str) -> bool {
    svg_number_list(value).is_some_and(|n| n.len() == 4 && n[2] >= 0.0 && n[3] >= 0.0)
}

fn valid_svg_dasharray(value: &str) -> bool {
    value == "none"
        || svg_number_list(value)
            .is_some_and(|n| (1..=32).contains(&n.len()) && n.iter().all(|&v| v >= 0.0))
}

fn valid_svg_preserve_aspect_ratio(value: &str) -> bool {
    if value == "none" {
        return true;
    }
    let parts: Vec<_> = value.split(' ').collect();
    let align_ok = |s: &str| {
        matches!(
            s,
            "xMinYMin"
                | "xMinYMid"
                | "xMinYMax"
                | "xMidYMin"
                | "xMidYMid"
                | "xMidYMax"
                | "xMaxYMin"
                | "xMaxYMid"
                | "xMaxYMax"
        )
    };
    match parts.as_slice() {
        [align] => align_ok(align),
        [align, mos] => align_ok(align) && matches!(*mos, "meet" | "slice"),
        _ => false,
    }
}

fn valid_svg_points(value: &str) -> bool {
    svg_number_list(value).is_some_and(|n| n.len().is_multiple_of(2))
}

fn valid_svg_path(value: &str) -> bool {
    if value.len() > crate::limits::attribute_bytes() {
        return false;
    }
    let bytes = value.as_bytes();
    let mut i = 0usize;
    let skip_wsp = |i: &mut usize| {
        while *i < bytes.len() && bytes[*i].is_ascii_whitespace() {
            *i += 1;
        }
    };
    skip_wsp(&mut i);
    if i == bytes.len() {
        return true;
    }
    let mut first = true;
    while i < bytes.len() {
        let cmd = bytes[i];
        if first {
            if !matches!(cmd, b'M' | b'm') {
                return false;
            }
            first = false;
        } else if !b"MmLlHhVvCcSsQqTtAaZz".contains(&cmd) {
            return false;
        }
        i += 1;
        let arity = match cmd {
            b'Z' | b'z' => 0usize,
            b'H' | b'h' | b'V' | b'v' => 1,
            b'M' | b'm' | b'L' | b'l' | b'T' | b't' => 2,
            b'S' | b's' | b'Q' | b'q' => 4,
            b'C' | b'c' => 6,
            b'A' | b'a' => 7,
            _ => unreachable!(),
        };
        if arity == 0 {
            skip_wsp(&mut i);
            continue;
        }
        let mut count = 0usize;
        loop {
            skip_wsp(&mut i);
            let mut comma = false;
            if count > 0 && i < bytes.len() && bytes[i] == b',' {
                comma = true;
                i += 1;
                skip_wsp(&mut i);
            }
            if i == bytes.len() {
                if comma {
                    return false;
                }
                break;
            }
            if !comma && bytes[i].is_ascii_alphabetic() {
                break;
            }
            let pos = count % arity;
            if matches!(cmd, b'A' | b'a') && matches!(pos, 3 | 4) {
                if !matches!(bytes[i], b'0' | b'1') {
                    return false;
                }
                i += 1;
            } else {
                let Some((next, _)) = scan_svg_number(bytes, i) else {
                    return false;
                };
                i = next;
            }
            count += 1;
        }
        if count == 0 || !count.is_multiple_of(arity) {
            return false;
        }
    }
    true
}

fn valid_svg_transform(value: &str) -> bool {
    if value.len() > crate::limits::attribute_bytes() {
        return false;
    }
    let bytes = value.as_bytes();
    let mut i = 0usize;
    let skip_wsp = |i: &mut usize| {
        while *i < bytes.len() && bytes[*i].is_ascii_whitespace() {
            *i += 1;
        }
    };
    skip_wsp(&mut i);
    let mut ops = 0usize;
    while i < bytes.len() {
        let name_start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        let Ok(name) = std::str::from_utf8(&bytes[name_start..i]) else {
            return false;
        };
        if !matches!(
            name,
            "translate" | "rotate" | "scale" | "skewX" | "skewY" | "matrix"
        ) {
            return false;
        }
        if i >= bytes.len() || bytes[i] != b'(' {
            return false;
        }
        i += 1;
        let args_start = i;
        while i < bytes.len() && bytes[i] != b')' {
            if bytes[i] == b'(' {
                return false;
            }
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b')' {
            return false;
        }
        let Ok(args) = std::str::from_utf8(&bytes[args_start..i]) else {
            return false;
        };
        i += 1;
        let Some(nums) = svg_number_list(args) else {
            return false;
        };
        let arity_ok = match name {
            "translate" | "scale" => matches!(nums.len(), 1 | 2),
            "rotate" => matches!(nums.len(), 1 | 3),
            "skewX" | "skewY" => nums.len() == 1,
            "matrix" => nums.len() == 6,
            _ => false,
        };
        if !arity_ok {
            return false;
        }
        ops += 1;
        if ops > 8 {
            return false;
        }
        skip_wsp(&mut i);
        if i < bytes.len() && bytes[i] == b',' {
            i += 1;
            skip_wsp(&mut i);
            if i == bytes.len() {
                return false;
            }
        }
    }
    true
}

fn valid_svg_color_function(value: &str) -> bool {
    let valid_unsigned_decimal = |s: &str| {
        !s.is_empty()
            && !s.starts_with('+')
            && !s.starts_with('-')
            && !s.ends_with('.')
            && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            && s.parse::<f64>().ok().filter(|n| n.is_finite()).is_some()
    };
    for function in ["rgb", "rgba", "hsl", "hsla"] {
        if let Some(args) = value
            .strip_prefix(function)
            .and_then(|s| s.strip_prefix('('))
            .and_then(|s| s.strip_suffix(')'))
        {
            let comma = args.contains(',');
            let parts: Vec<_> = if comma {
                if args.contains('/') {
                    return false;
                }
                args.split(',').map(str::trim).collect()
            } else {
                let groups: Vec<_> = args.split('/').collect();
                if groups.len() > 2 {
                    return false;
                }
                let mut parts: Vec<_> = groups[0].split_whitespace().collect();
                if parts.len() != 3 {
                    return false;
                }
                if groups.len() == 2 {
                    parts.push(groups[1].trim());
                }
                parts
            };
            if comma
                && function.starts_with("rgb")
                && parts
                    .iter()
                    .take(3)
                    .any(|p| p.ends_with('%') != parts[0].ends_with('%'))
            {
                return false;
            }
            return (3..=4).contains(&parts.len())
                && parts.iter().enumerate().all(|(i, s)| {
                    let percent = s.ends_with('%');
                    if function.starts_with("hsl")
                        && i < 3
                        && ((i == 0 && percent) || (i > 0 && !percent))
                    {
                        return false;
                    }
                    let token = if function.starts_with("hsl") && i == 0 {
                        s.strip_suffix("deg").unwrap_or(s)
                    } else {
                        s.strip_suffix('%').unwrap_or(s)
                    };
                    if !valid_unsigned_decimal(token) {
                        return false;
                    }
                    token.parse::<f64>().is_ok_and(|n| {
                        let max = if percent {
                            100.0
                        } else if i == 3 {
                            1.0
                        } else if function.starts_with("hsl") {
                            if i == 0 { 360.0 } else { 0.0 }
                        } else {
                            255.0
                        };
                        n.is_finite() && (0.0..=max).contains(&n)
                    })
                });
        }
    }
    false
}

pub(crate) fn paint(value: &str) -> bool {
    value == "none"
        || value == "currentColor"
        || (!value.is_empty() && value.bytes().all(|b| b.is_ascii_alphabetic()))
        || (value.starts_with('#')
            && [4, 5, 7, 9].contains(&value.len())
            && value[1..].bytes().all(|b| b.is_ascii_hexdigit()))
        || valid_svg_color_function(value)
}

pub(crate) fn static_attribute(tag: &str, name: &str, value: &str) -> Result<(), Diagnostic> {
    if value.len() > crate::limits::attribute_bytes() {
        return Err(err("VALUE_SIZE", "attribute too long"));
    }
    let valid = match name {
        "data-drag-scope" | "data-drag-preview" => {
            value == "true" && ["div", "section", "article"].contains(&tag)
        }
        "data-drag-source" => tag == "button" && !value.is_empty(),
        "data-drop-target" => {
            ["div", "section", "article", "li"].contains(&tag) && !value.is_empty()
        }
        "data-drag-disabled" => ["true", "false"].contains(&value),
        "data-runtime-status" => value == "true" && ["p", "span", "div", "output"].contains(&tag),
        "class" => !value.is_empty() && value.split_whitespace().all(crate::css::identifier),
        "id" => crate::css::identifier(value),
        "behavior-scope" => {
            ["div", "section", "article"].contains(&tag) && crate::css::identifier(value)
        }
        "anchor" => ["aside", "div", "section"].contains(&tag) && crate::css::identifier(value),
        "focus-on-mount" => value == "true" && tag != "dialog" && !svg_non_interactive_tag(tag),
        "scroll-key" => !value.is_empty() && value.len() <= crate::limits::scroll_key_bytes(),
        "title" | "aria-label" | "aria-live" => true,
        "tabindex" => {
            tag != "dialog" && !svg_non_interactive_tag(tag) && (value == "0" || value == "-1")
        }
        "closedby" if tag == "dialog" => ["any", "closerequest", "none"].contains(&value),
        "autofocus" => {
            ["input", "textarea", "select", "button"].contains(&tag)
                && (value.is_empty() || value == "autofocus")
        }
        "value" if tag == "option" => true,
        "viewBox" if matches!(tag, "svg" | "marker") => valid_svg_viewbox(value),
        "rx" | "ry" if matches!(tag, "rect" | "ellipse") => {
            parse_svg_number(value).is_some_and(|n| n >= 0.0)
        }
        "dx" | "dy" if matches!(tag, "text" | "tspan") => parse_svg_number(value).is_some(),
        "opacity" | "fill-opacity" | "stroke-opacity" if svg_tag(tag) && tag != "defs" => {
            valid_svg_unit_interval(value)
        }
        "stroke-dashoffset" if svg_tag(tag) => parse_svg_number(value).is_some(),
        "stroke-dasharray" if svg_tag(tag) => valid_svg_dasharray(value),
        "dominant-baseline" if matches!(tag, "text" | "tspan") => [
            "auto",
            "middle",
            "central",
            "hanging",
            "alphabetic",
            "text-before-edge",
            "text-after-edge",
        ]
        .contains(&value),
        "text-anchor" if matches!(tag, "text" | "tspan") => {
            ["start", "middle", "end"].contains(&value)
        }
        "pointer-events" if svg_tag(tag) => {
            ["none", "auto", "visiblePainted", "fill", "stroke", "all"].contains(&value)
        }
        "preserveAspectRatio" if tag == "svg" => valid_svg_preserve_aspect_ratio(value),
        "fill" | "stroke" if svg_tag(tag) => paint(value) || url_fragment_id(value).is_some(),
        "clip-path" if svg_tag(tag) => url_fragment_id(value).is_some(),
        "marker-start" | "marker-mid" | "marker-end" if svg_marker_target_tag(tag) => {
            url_fragment_id(value).is_some()
        }
        "transform" if svg_transform_tag(tag) => valid_svg_transform(value),
        "x1" | "y1" | "x2" | "y2" | "cx" | "cy" | "r" | "fx" | "fy"
            if matches!(tag, "linearGradient" | "radialGradient") =>
        {
            valid_svg_gradient_coord(value)
        }
        "gradientUnits" if matches!(tag, "linearGradient" | "radialGradient") => {
            ["userSpaceOnUse", "objectBoundingBox"].contains(&value)
        }
        "clipPathUnits" if tag == "clipPath" => {
            ["userSpaceOnUse", "objectBoundingBox"].contains(&value)
        }
        "offset" if tag == "stop" => valid_svg_stop_offset(value),
        "stop-color" if tag == "stop" => paint(value),
        "stop-opacity" if tag == "stop" => valid_svg_unit_interval(value),
        "refX" | "refY" if tag == "marker" => parse_svg_number(value).is_some(),
        "markerWidth" | "markerHeight" if tag == "marker" => {
            parse_svg_number(value).is_some_and(|n| n >= 0.0)
        }
        "markerUnits" if tag == "marker" => ["strokeWidth", "userSpaceOnUse"].contains(&value),
        "orient" if tag == "marker" => {
            matches!(value, "auto" | "auto-start-reverse") || parse_svg_number(value).is_some()
        }
        "width" | "height" | "cx" | "cy" | "r" | "x" | "y" | "x1" | "x2" | "y1" | "y2"
        | "stroke-width"
            if svg_tag(tag) =>
        {
            parse_svg_number(value).is_some()
        }
        "stroke-linecap" if svg_tag(tag) => ["butt", "round", "square"].contains(&value),
        "stroke-linejoin" if svg_tag(tag) => ["miter", "round", "bevel"].contains(&value),
        "d" if svg_tag(tag) => valid_svg_path(value),
        "points" if svg_tag(tag) => valid_svg_points(value),
        "aria-labelledby" | "aria-describedby" => {
            !value.is_empty() && value.split_whitespace().all(crate::css::identifier)
        }
        "for" if tag == "label" => crate::css::identifier(value),
        "role" => [
            "status", "alert", "note", "group", "region", "img", "log", "button",
        ]
        .contains(&value),
        "type" if tag == "input" => {
            TEXT_INPUT_TYPES.contains(&value) || ["number", "checkbox"].contains(&value)
        }
        "type" if tag == "button" => ["button", "submit"].contains(&value),
        "placeholder" if tag == "input" || tag == "textarea" => true,
        "rows" if tag == "textarea" => value
            .parse::<u16>()
            .is_ok_and(|n| (1..=crate::limits::textarea_dimension()).contains(&(n as usize))),
        "colspan" | "rowspan" if tag == "td" || tag == "th" => value
            .parse::<u16>()
            .is_ok_and(|n| (1..=crate::limits::table_span()).contains(&(n as usize))),
        "scope" if tag == "th" => ["row", "col", "rowgroup", "colgroup"].contains(&value),
        _ => false,
    };
    if !valid {
        return Err(err(
            "DOM_ATTRIBUTE",
            format!("unsupported {tag} attribute {name} or value"),
        ));
    }
    Ok(())
}

pub(crate) fn binding_type(
    tag: &str,
    input_type: &str,
    property: &str,
) -> Result<Type, Diagnostic> {
    let expected = match (tag, input_type, property) {
        ("input", "checkbox", "checked") => Type::Bool,
        ("input", "number", "value") => Type::Number,
        ("input", input_type, "value") if TEXT_INPUT_TYPES.contains(&input_type) => Type::Text,
        ("textarea" | "select", _, "value") => Type::Text,
        _ => {
            return Err(err(
                "TYPE",
                "binding property is incompatible with element/type",
            ));
        }
    };

    Ok(expected)
}

pub(crate) fn dynamic_type(tag: &str, input_type: &str, name: &str) -> Result<Type, Diagnostic> {
    let expected = if name == "data-drag-disabled" {
        Type::Bool
    } else if (name == "data-drag-source" && tag == "button")
        || (name == "data-drop-target" && ["div", "section", "article", "li"].contains(&tag))
    {
        Type::Text
    } else if (matches!(tag, "rect" | "ellipse") && matches!(name, "rx" | "ry"))
        || (matches!(tag, "text" | "tspan") && matches!(name, "dx" | "dy"))
        || (svg_tag(tag)
            && tag != "defs"
            && matches!(name, "opacity" | "fill-opacity" | "stroke-opacity"))
        || (svg_tag(tag) && name == "stroke-dashoffset")
        || (matches!(tag, "linearGradient" | "radialGradient")
            && matches!(
                name,
                "x1" | "y1" | "x2" | "y2" | "cx" | "cy" | "r" | "fx" | "fy"
            ))
        || (tag == "stop" && matches!(name, "offset" | "stop-opacity"))
        || (svg_tag(tag)
            && [
                "width",
                "height",
                "cx",
                "cy",
                "r",
                "x",
                "y",
                "x1",
                "x2",
                "y1",
                "y2",
                "stroke-width",
            ]
            .contains(&name))
    {
        Type::Number
    } else if (tag == "svg" && name == "viewBox")
        || (svg_tag(tag)
            && [
                "d",
                "points",
                "stroke-dasharray",
                "pointer-events",
                "fill",
                "stroke",
            ]
            .contains(&name))
        || (matches!(tag, "text" | "tspan") && matches!(name, "dominant-baseline" | "text-anchor"))
        || (svg_transform_tag(tag) && name == "transform")
        || (tag == "stop" && name == "stop-color")
    {
        Type::Text
    } else if name == "value" && ["input", "textarea", "select", "option"].contains(&tag) {
        if tag == "input" && input_type == "number" {
            Type::Number
        } else {
            Type::Text
        }
    } else if (name == "checked" && tag == "input" && input_type == "checkbox")
        || (name == "open" && tag == "dialog")
        || (name == "popover" && ["aside", "div", "section"].contains(&tag))
        || (name == "disabled" && ["button", "input", "textarea", "select"].contains(&tag))
    {
        Type::Bool
    } else if [
        "class",
        "title",
        "aria-label",
        "aria-expanded",
        "aria-selected",
    ]
    .contains(&name)
    {
        Type::Text
    } else {
        return Err(err("DOM_ATTRIBUTE", "unsupported dynamic attribute"));
    };

    Ok(expected)
}

pub(crate) fn event(tag: &str, button_type: &str, event: &str) -> Result<(), Diagnostic> {
    if svg_non_interactive_tag(tag) {
        return Err(err(
            "DOM_EVENT",
            "interaction is incompatible with this element",
        ));
    }
    match event {
        "invalid" if ["input", "textarea"].contains(&tag) => {
            return Err(err(
                "DOM_EVENT",
                "use on:valuerejected for value-admission refusals; on:invalid is supported on forms",
            ));
        }
        "drop" if ["div", "section", "article"].contains(&tag) => (),
        "cancel" if ["dialog", "aside", "div", "section"].contains(&tag) => (),
        "submit" if tag == "form" => (),
        "input" | "change" | "focus" | "blur" if ["input", "textarea", "select"].contains(&tag) => {
        }
        "click" if tag != "button" || button_type == "button" => (),
        "keydown" | "keyup" | "pointerdown" | "pointermove" | "pointerup" | "pointercancel" => (),
        _ => {
            return Err(err(
                "DOM_EVENT",
                "interaction is incompatible with this element",
            ));
        }
    }

    Ok(())
}

pub(crate) fn structure(
    tag: &str,
    attributes: &[Attribute],
    has_children: bool,
    in_form: bool,
) -> Result<(), Diagnostic> {
    structure_mode(tag, attributes, has_children, in_form, false)
}

pub(crate) fn structure_mode(
    tag: &str,
    attributes: &[Attribute],
    has_children: bool,
    in_form: bool,
    anchors: bool,
) -> Result<(), Diagnostic> {
    if static_attr(attributes, "data-runtime-status").is_some() && has_children {
        return Err(err(
            "DOM_STRUCTURE",
            "runtime status outlets cannot have application children",
        ));
    }
    let input_type = static_attr(attributes, "type").unwrap_or("text");
    let button_type = static_attr(attributes, "type").unwrap_or("button");
    let bindings = attributes
        .iter()
        .filter(|a| matches!(a, Attribute::Bind { .. }))
        .count();
    let dynamic: std::collections::BTreeSet<&str> = attributes
        .iter()
        .filter_map(|a| {
            if let Attribute::Dynamic { name, .. } = a {
                Some(name.as_str())
            } else {
                None
            }
        })
        .collect();
    let events: std::collections::BTreeSet<&str> = attributes
        .iter()
        .filter_map(|a| {
            if let Attribute::Event { event, .. } = a {
                Some(event.as_str())
            } else {
                None
            }
        })
        .collect();
    let submit = events.contains("submit");
    if dynamic.contains("popover")
        != (static_attr(attributes, "anchor").is_some() || anchors && dynamic.contains("anchor"))
    {
        return Err(err("DOM_POPOVER", "popover requires an actor-local anchor"));
    }
    if events.contains("anchorlost")
        && !(anchors && dynamic.contains("anchor") && dynamic.contains("popover"))
    {
        return Err(err(
            "DOM_POPOVER",
            "anchorlost requires a dynamic anchored popover",
        ));
    }
    if events.contains("cancel") && tag != "dialog" && !dynamic.contains("popover") {
        return Err(err(
            "DOM_POPOVER",
            "cancel requires a dialog or controlled popover",
        ));
    }
    let drag_scope = static_attr(attributes, "data-drag-scope") == Some("true");
    if drag_scope != events.contains("drop") {
        return Err(err(
            "DOM_DRAG",
            "drag surface requires data-drag-scope and on:drop together",
        ));
    }
    if (dynamic.contains("data-drag-source")
        || static_attr(attributes, "data-drag-source").is_some())
        && button_type != "button"
    {
        return Err(err("DOM_DRAG", "drag sources must be non-submit buttons"));
    }
    if tag == "dialog"
        && (!dynamic.contains("open")
            || !(static_attr(attributes, "aria-label").is_some_and(|s| !s.trim().is_empty())
                || static_attr(attributes, "aria-labelledby").is_some()
                || dynamic.contains("aria-label")))
    {
        return Err(err(
            "DOM_DIALOG",
            "dialog requires a boolean open expression and accessible name",
        ));
    }
    let controlled = dynamic.contains(if input_type == "checkbox" {
        "checked"
    } else {
        "value"
    }) && (events.contains("input") || events.contains("change"));
    if matches!(tag, "input" | "textarea" | "select") && bindings + usize::from(controlled) != 1 {
        return Err(err("TYPE", "control requires exactly one typed binding"));
    }
    if matches!(tag, "input" | "textarea" | "br" | "hr") && has_children {
        return Err(err(
            "DOM_CHILDREN",
            "void/bound control cannot have children",
        ));
    }
    if matches!(tag, "ellipse" | "stop") && has_children {
        return Err(err("DOM_CHILDREN", "void SVG element cannot have children"));
    }
    if matches!(
        tag,
        "linearGradient" | "radialGradient" | "clipPath" | "marker"
    ) && static_attr(attributes, "id").is_none()
    {
        return Err(err(
            "DOM_STRUCTURE",
            "SVG definition element requires a static id",
        ));
    }
    if svg_non_interactive_tag(tag) {
        if !events.is_empty() {
            return Err(err(
                "DOM_EVENT",
                "interaction is incompatible with this element",
            ));
        }
        if has_focus_attribute(attributes) {
            return Err(err(
                "DOM_STRUCTURE",
                "focus attributes are not allowed on this SVG element",
            ));
        }
    }
    if static_attr(attributes, "data-runtime-status") == Some("true")
        && (has_children || !matches!(tag, "p" | "div" | "span" | "output"))
    {
        return Err(err(
            "DOM_CHILDREN",
            "status must be an empty p/div/span/output managed by the host",
        ));
    }
    if tag == "form" && (in_form || !submit) {
        return Err(err(
            "DOM_FORM",
            "form requires on:submit and cannot be nested",
        ));
    }
    if tag == "button" && button_type == "submit" && !in_form {
        return Err(err("DOM_FORM", "submit button requires a form"));
    }

    Ok(())
}

pub(crate) use crate::language::template::static_attr;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::profile::Profile;

    fn policy() -> crate::check::Policy {
        serde_json::from_str(
            r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
        )
        .unwrap()
    }

    fn check_src(
        src: &str,
        profile: Profile,
    ) -> Result<crate::check::Checked<'static>, Diagnostic> {
        let program = Box::leak(Box::new(crate::parser::parse(src)?));
        let policy = Box::leak(Box::new(policy()));
        crate::check::check_profile(program, policy, profile)
    }

    fn check_view(view: &str) -> Result<crate::check::Checked<'static>, Diagnostic> {
        check_src(
            &format!(
                r#"app "SvgTest" {{ layout workspace; actor main {{
                    state n: number = 0.5;
                    state s: text = "none";
                    action ping() {{ set n = 0.5; }}
                    view {{ {view} }}
                }} }}"#
            ),
            Profile::Legacy,
        )
    }

    #[test]
    fn pillar_a_and_b_positive_svg_presentation_surface() {
        let view = r##"
            <svg viewBox="0 0 400 240" preserveAspectRatio="xMidYMid meet" width="400" height="240">
                <defs>
                    <linearGradient id="areaGrad" x1="0%" y1="0%" x2="100%" y2="100%" gradientUnits="objectBoundingBox">
                        <stop offset="0%" stop-color="#1b4d3e" stop-opacity="0.9"></stop>
                        <stop offset={n} stop-color={s} stop-opacity={n}></stop>
                        <stop offset="1" stop-color="rgba(27, 77, 62, 0.25)"></stop>
                    </linearGradient>
                    <radialGradient id="spotGrad" cx="50%" cy="50%" r="50%" fx="35%" fy="35%" gradientUnits="objectBoundingBox">
                        <stop offset="0" stop-color="hsl(210, 80%, 55%)"></stop>
                        <stop offset="100%" stop-color="none"></stop>
                    </radialGradient>
                    <clipPath id="plotClip" clipPathUnits="userSpaceOnUse">
                        <rect x="20" y="20" width="360" height="200" rx="6" ry="6"></rect>
                        <ellipse cx="100" cy="100" rx="20" ry="12"></ellipse>
                    </clipPath>
                    <marker id="arrowHead" viewBox="0 0 10 10" refX="5" refY="5" markerWidth="6" markerHeight="6" markerUnits="strokeWidth" orient="auto-start-reverse">
                        <path d="M 0 0 L 10 5 L 0 10 z" fill="#111"></path>
                    </marker>
                </defs>
                <g clip-path="url(#plotClip)" transform="translate(10, 20) rotate(-15 50 50) scale(1.2)" opacity="0.95">
                    <rect x="0" y="0" width="120" height="80" rx={n} ry={n} fill="url(#areaGrad)" stroke="url(#spotGrad)" fill-opacity={n} stroke-opacity={n} stroke-dasharray="4, 2" stroke-dashoffset={n} pointer-events="none"></rect>
                    <ellipse cx="200" cy="100" rx="30" ry="18" fill={s} stroke={s} opacity={n} on:click={ping()}></ellipse>
                    <line x1="10" y1="10" x2="120" y2="80" stroke="#333" marker-start="url(#arrowHead)" marker-mid="url(#arrowHead)" marker-end="url(#arrowHead)" stroke-dasharray={s}></line>
                    <path d="M10 17.2l-1.2-1.1A4.2 4.2 0 016.2 2.6Z" transform={s} marker-end="url(#arrowHead)" pointer-events={s}></path>
                    <text x="40" y="50" dx="2" dy="-3" dominant-baseline="middle" text-anchor="middle">
                        <tspan dx={n} dy={n} dominant-baseline={s} text-anchor={s}>Line 1<tspan>Nested 2<tspan>Nested 3<tspan>Nested 4</tspan></tspan></tspan></tspan>
                    </text>
                </g>
            </svg>
        "##;
        let checked = check_view(view).expect("valid Pillar A/B SVG view should pass");
        let artifacts = crate::web::emit(&checked);
        let js = &artifacts.files["app.js"];
        assert!(js.contains("'linearGradient','radialGradient','stop','clipPath','marker'"));
        assert!(js.contains("url(#'+localId(a,urlRef[1],scope)+')'"));
        assert!(js.contains("function validateSvgAttr("));

        // Non-SVG apps omit the SVG validator runtime completely.
        let non_svg = check_view(r#"<p>Plain text</p>"#).unwrap();
        let non_svg_js = &crate::web::emit(&non_svg).files["app.js"];
        assert!(!non_svg_js.contains("function validateSvgAttr("));

        // Also check under web-uix-1 profile.
        let src = format!(
            r#"app "SvgUix" {{ layout workspace; actor main {{
                state n: number = 0.5;
                state s: text = "none";
                action ping() {{ set n = 0.5; }}
                view {{ {view} }}
            }} }}"#
        );
        check_src(&src, Profile::Uix1).expect("valid Pillar A/B SVG view should pass in web-uix-1");
    }

    #[test]
    fn pillar_a_rejects_disallowed_svg_elements() {
        for tag in [
            "foreignObject",
            "script",
            "style",
            "animate",
            "animateTransform",
            "set",
            "image",
            "use",
            "filter",
            "feGaussianBlur",
        ] {
            let err = check_view(&format!("<svg viewBox=\"0 0 10 10\"><{tag}></{tag}></svg>"))
                .err()
                .unwrap_or_else(|| panic!("expected {tag} to be rejected"));
            assert_eq!(err.code, "DOM_TAG", "tag {tag}");
        }
    }

    #[test]
    fn pillar_a_structural_rules_and_non_interactive_defs() {
        // defs outside svg
        assert_eq!(
            check_view(r#"<defs><clipPath id="c"><rect x="0" y="0" width="10" height="10"></rect></clipPath></defs>"#)
                .err()
                .unwrap()
                .code,
            "DOM_STRUCTURE"
        );
        // defs disallowed child
        assert_eq!(
            check_view(r#"<svg viewBox="0 0 10 10"><defs><rect x="0" y="0" width="10" height="10"></rect></defs></svg>"#)
                .err()
                .unwrap()
                .code,
            "DOM_STRUCTURE"
        );
        // gradient missing static id
        assert_eq!(
            check_view(r##"<svg viewBox="0 0 10 10"><defs><linearGradient><stop offset="0" stop-color="#000"></stop><stop offset="1" stop-color="#fff"></stop></linearGradient></defs></svg>"##)
                .err()
                .unwrap()
                .code,
            "DOM_STRUCTURE"
        );
        // gradient with href / xlink:href
        assert_eq!(
            check_view(r##"<svg viewBox="0 0 10 10"><defs><linearGradient id="g" href="#other"><stop offset="0" stop-color="#000"></stop><stop offset="1" stop-color="#fff"></stop></linearGradient></defs></svg>"##)
                .err()
                .unwrap()
                .code,
            "DOM_ATTRIBUTE"
        );
        assert_eq!(
            check_view(r##"<svg viewBox="0 0 10 10"><defs><linearGradient id="g" xlink:href="#other"><stop offset="0" stop-color="#000"></stop><stop offset="1" stop-color="#fff"></stop></linearGradient></defs></svg>"##)
                .err()
                .unwrap()
                .code,
            "PARSE"
        );
        // gradient with 1 stop
        assert_eq!(
            check_view(r##"<svg viewBox="0 0 10 10"><defs><linearGradient id="g"><stop offset="0" stop-color="#000"></stop></linearGradient></defs></svg>"##)
                .err()
                .unwrap()
                .code,
            "DOM_STRUCTURE"
        );
        // gradient with 65 stops
        let many_stops: String = (0..65)
            .map(|_| r##"<stop offset="0" stop-color="#000"></stop>"##)
            .collect();
        assert_eq!(
            check_view(&format!(
                r#"<svg viewBox="0 0 10 10"><defs><linearGradient id="g">{many_stops}</linearGradient></defs></svg>"#
            ))
            .err()
            .unwrap()
            .code,
            "DOM_STRUCTURE"
        );
        // stop with children
        assert_eq!(
            check_view(r##"<svg viewBox="0 0 10 10"><defs><linearGradient id="g"><stop offset="0" stop-color="#000">bad</stop><stop offset="1" stop-color="#fff"></stop></linearGradient></defs></svg>"##)
                .err()
                .unwrap()
                .code,
            "DOM_CHILDREN"
        );
        // clipPath with disallowed child (text)
        assert_eq!(
            check_view(r#"<svg viewBox="0 0 10 10"><defs><clipPath id="c"><text x="0" y="0">hi</text></clipPath></defs></svg>"#)
                .err()
                .unwrap()
                .code,
            "DOM_STRUCTURE"
        );
        // marker with disallowed child (g)
        assert_eq!(
            check_view(
                r#"<svg viewBox="0 0 10 10"><defs><marker id="m"><g></g></marker></defs></svg>"#
            )
            .err()
            .unwrap()
            .code,
            "DOM_STRUCTURE"
        );
        // ellipse outside svg/g/clipPath/marker
        assert_eq!(
            check_view(r#"<div><ellipse cx="5" cy="5" rx="3" ry="2"></ellipse></div>"#)
                .err()
                .unwrap()
                .code,
            "DOM_STRUCTURE"
        );
        // ellipse with children
        assert_eq!(
            check_view(r#"<svg viewBox="0 0 10 10"><ellipse cx="5" cy="5" rx="3" ry="2">bad</ellipse></svg>"#)
                .err()
                .unwrap()
                .code,
            "DOM_CHILDREN"
        );
        // tspan outside text/tspan
        assert_eq!(
            check_view(r#"<svg viewBox="0 0 10 10"><tspan>bad</tspan></svg>"#)
                .err()
                .unwrap()
                .code,
            "DOM_STRUCTURE"
        );
        // tspan depth 5 rejected
        assert_eq!(
            check_view(r#"<svg viewBox="0 0 10 10"><text><tspan><tspan><tspan><tspan><tspan>deep</tspan></tspan></tspan></tspan></tspan></text></svg>"#)
                .err()
                .unwrap()
                .code,
            "DOM_STRUCTURE"
        );
        // tspan with non-tspan element child
        assert_eq!(
            check_view(r#"<svg viewBox="0 0 10 10"><text><tspan><rect x="0" y="0" width="1" height="1"></rect></tspan></text></svg>"#)
                .err()
                .unwrap()
                .code,
            "DOM_STRUCTURE"
        );
        // events inside defs (gradient, marker child, clipPath child) & tspan
        assert_eq!(
            check_view(r##"<svg viewBox="0 0 10 10"><defs><linearGradient id="g" on:click={ping()}><stop offset="0" stop-color="#000"></stop><stop offset="1" stop-color="#fff"></stop></linearGradient></defs></svg>"##)
                .err()
                .unwrap()
                .code,
            "DOM_EVENT"
        );
        assert_eq!(
            check_view(r#"<svg viewBox="0 0 10 10"><defs><marker id="m"><path d="M 0 0 L 1 1" on:click={ping()}></path></marker></defs></svg>"#)
                .err()
                .unwrap()
                .code,
            "DOM_EVENT"
        );
        assert_eq!(
            check_view(r#"<svg viewBox="0 0 10 10"><defs><clipPath id="c"><ellipse cx="5" cy="5" rx="2" ry="2" on:click={ping()}></ellipse></clipPath></defs></svg>"#)
                .err()
                .unwrap()
                .code,
            "DOM_EVENT"
        );
        assert_eq!(
            check_view(
                r#"<svg viewBox="0 0 10 10"><text><tspan on:click={ping()}>x</tspan></text></svg>"#
            )
            .err()
            .unwrap()
            .code,
            "DOM_EVENT"
        );
        // tabindex / focus-on-mount inside defs
        assert_eq!(
            check_view(r#"<svg viewBox="0 0 10 10"><defs><clipPath id="c"><rect x="0" y="0" width="10" height="10" tabindex="0"></rect></clipPath></defs></svg>"#)
                .err()
                .unwrap()
                .code,
            "DOM_STRUCTURE"
        );
        // web-uix-1 pointerenter on tspan / defs rejected
        let uix_event = r#"app "SvgUixEvent" { layout workspace; actor main { action ping() {} view { <svg viewBox="0 0 10 10"><text><tspan on:pointerenter={ping()}>x</tspan></text></svg> } } }"#;
        assert_eq!(
            check_src(uix_event, Profile::Uix1).err().unwrap().code,
            "DOM_EVENT"
        );
    }

    #[test]
    fn pillar_b2_url_fragment_references_and_negative_controls() {
        // External / malformed URLs rejected at attribute admission
        for bad in [
            r#"<svg viewBox="0 0 10 10"><rect fill="url(https://evil.example/g#a)"></rect></svg>"#,
            r#"<svg viewBox="0 0 10 10"><rect fill="url(/local.svg#a)"></rect></svg>"#,
            r#"<svg viewBox="0 0 10 10"><rect fill="url('#a')"></rect></svg>"#,
            r#"<svg viewBox="0 0 10 10"><rect fill="url( #a )"></rect></svg>"#,
            r#"<svg viewBox="0 0 10 10"><rect marker-end="url(#m)"></rect></svg>"#,
        ] {
            assert_eq!(
                check_view(bad).err().unwrap().code,
                "DOM_ATTRIBUTE",
                "{bad}"
            );
        }

        // Missing target -> DOM_REFERENCE
        assert_eq!(
            check_view(r#"<svg viewBox="0 0 10 10"><rect clip-path="url(#missing)"></rect></svg>"#)
                .err()
                .unwrap()
                .code,
            "DOM_REFERENCE"
        );

        // Wrong target kinds -> DOM_REFERENCE
        assert_eq!(
            check_view(r#"<svg viewBox="0 0 10 10"><defs><clipPath id="c"><rect x="0" y="0" width="10" height="10"></rect></clipPath></defs><rect fill="url(#c)"></rect></svg>"#)
                .err()
                .unwrap()
                .code,
            "DOM_REFERENCE"
        );
        assert_eq!(
            check_view(r##"<svg viewBox="0 0 10 10"><defs><linearGradient id="g"><stop offset="0" stop-color="#000"></stop><stop offset="1" stop-color="#fff"></stop></linearGradient></defs><rect clip-path="url(#g)"></rect></svg>"##)
                .err()
                .unwrap()
                .code,
            "DOM_REFERENCE"
        );
        assert_eq!(
            check_view(r##"<svg viewBox="0 0 10 10"><defs><linearGradient id="g"><stop offset="0" stop-color="#000"></stop><stop offset="1" stop-color="#fff"></stop></linearGradient></defs><path d="M 0 0 L 10 10" marker-end="url(#g)"></path></svg>"##)
                .err()
                .unwrap()
                .code,
            "DOM_REFERENCE"
        );

        // Cross-actor reference rejected
        let cross_actor = r##"app "CrossActor" { layout workspace;
            actor a { view { <svg viewBox="0 0 10 10"><defs><linearGradient id="accent"><stop offset="0" stop-color="#000"></stop><stop offset="1" stop-color="#fff"></stop></linearGradient></defs></svg> } }
            actor b { view { <svg viewBox="0 0 10 10"><rect fill="url(#accent)"></rect></svg> } }
        }"##;
        let program = crate::parser::parse(cross_actor).unwrap();
        let multi_policy: crate::check::Policy = serde_json::from_str(
            r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"a":{"reads":[],"uses":[]},"b":{"reads":[],"uses":[]}}}"#,
        )
        .unwrap();
        assert_eq!(
            crate::check::check(&program, &multi_policy)
                .err()
                .unwrap()
                .code,
            "DOM_REFERENCE"
        );

        // Dynamic clip-path / marker-end rejected (static only)
        assert_eq!(
            check_view(r#"<svg viewBox="0 0 10 10"><rect clip-path={s}></rect></svg>"#)
                .err()
                .unwrap()
                .code,
            "DOM_ATTRIBUTE"
        );
        assert_eq!(
            check_view(r#"<svg viewBox="0 0 10 10"><line marker-end={s}></line></svg>"#)
                .err()
                .unwrap()
                .code,
            "DOM_ATTRIBUTE"
        );
    }

    #[test]
    fn pillar_b1_attribute_grammar_edge_cases() {
        assert!(valid_svg_transform(
            "translate(10, 20) rotate(-45 50 50) scale(2) skewX(5) skewY(-5) matrix(1 0 0 1 0 0)"
        ));
        assert!(!valid_svg_transform(
            "translate(1) translate(1) translate(1) translate(1) translate(1) translate(1) translate(1) translate(1) translate(1)"
        ));
        assert!(!valid_svg_transform("url(#x)"));
        assert!(!valid_svg_transform("translate(var(--x))"));
        assert!(!valid_svg_transform("translate(calc(10 + 5))"));
        assert!(!valid_svg_transform("rotate(45, 10)"));
        assert!(!valid_svg_transform("translate(NaN)"));

        assert!(valid_svg_dasharray("none"));
        assert!(valid_svg_dasharray("4, 2 1.5"));
        assert!(!valid_svg_dasharray("-1, 2"));
        assert!(!valid_svg_dasharray("4,,2"));
        assert!(!valid_svg_dasharray("4,"));
        let too_many: String = (0..33).map(|_| "1").collect::<Vec<_>>().join(" ");
        assert!(!valid_svg_dasharray(&too_many));

        assert!(valid_svg_viewbox("-10 -20 100 200"));
        assert!(!valid_svg_viewbox("0 0 -10 20"));
        assert!(!valid_svg_viewbox("0 0 10"));

        assert!(valid_svg_path(
            "M 0 0 L 10 20 C 1 2 3 4 5 6 A 5 5 0 0110 10 Z"
        ));
        assert!(!valid_svg_path("M 0 0 L 10"));
        assert!(!valid_svg_path("M 0 NaN"));
        assert!(!valid_svg_path("url(#x)"));

        assert!(valid_svg_points("0,0 10,20 30,40"));
        assert!(!valid_svg_points("0,0 10"));
        assert!(!valid_svg_points("0,NaN"));

        assert!(valid_svg_preserve_aspect_ratio("none"));
        assert!(valid_svg_preserve_aspect_ratio("xMidYMid"));
        assert!(valid_svg_preserve_aspect_ratio("xMinYMax slice"));
        assert!(!valid_svg_preserve_aspect_ratio("xMidYMid  meet"));
        assert!(!valid_svg_preserve_aspect_ratio("xCenterYMid"));

        // Static stop-color rejects url(#id)
        assert_eq!(
            check_view(r##"<svg viewBox="0 0 10 10"><defs><linearGradient id="g"><stop offset="0" stop-color="url(#g)"></stop><stop offset="1" stop-color="#fff"></stop></linearGradient></defs></svg>"##)
                .err()
                .unwrap()
                .code,
            "DOM_ATTRIBUTE"
        );
        // Negative rx / out-of-range opacity / dynamic viewBox on marker rejected
        assert_eq!(
            check_view(r#"<svg viewBox="0 0 10 10"><rect rx="-1"></rect></svg>"#)
                .err()
                .unwrap()
                .code,
            "DOM_ATTRIBUTE"
        );
        assert_eq!(
            check_view(r#"<svg viewBox="0 0 10 10"><rect opacity="1.5"></rect></svg>"#)
                .err()
                .unwrap()
                .code,
            "DOM_ATTRIBUTE"
        );
        assert_eq!(
            check_view(r#"<svg viewBox="0 0 10 10"><defs><marker id="m" viewBox={s}><path d="M 0 0 L 1 1"></path></marker></defs></svg>"#)
                .err()
                .unwrap()
                .code,
            "DOM_ATTRIBUTE"
        );
        // opacity on defs rejected
        assert_eq!(
            check_view(r#"<svg viewBox="0 0 10 10"><defs opacity="0.5"><clipPath id="c"><rect x="0" y="0" width="1" height="1"></rect></clipPath></defs></svg>"#)
                .err()
                .unwrap()
                .code,
            "DOM_ATTRIBUTE"
        );
    }
}
