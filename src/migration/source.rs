//! Rewrites 1 to 4 on one source file.

use super::{
    DISCLOSURE_SETTINGS, Entry, Gate, HOST_CONTRACT_DECLARATION, Outcome, Report, apply, endpoint,
    failure, unplaced,
};
use crate::Diagnostic;
use crate::ast::{Attribute, Node};
use crate::language::parser::{self, Removed, RemovedKind};

/// Migrate one source file.
///
/// Fails, rewriting nothing, when the text does not parse, when it mixes
/// label-era and label-free syntax, and when a `disclosure` setting is not one
/// the label era defined.
pub fn source(text: &str) -> Result<Outcome, Diagnostic> {
    let (unit, found) = parser::parse_unit_for_migration(text)?;
    if found.removed.is_empty() {
        // Label-free already. Whether it compiles is the compiler's question.
        return Ok(Outcome {
            text: text.to_owned(),
            report: Report::default(),
        });
    }
    // A file whose only construct of the label era is a `disclosure` member is
    // otherwise label-free: the member, not the label syntax it lacks, is what
    // makes it neither.
    let disclosure_only = found.removed.iter().all(|removed| {
        matches!(
            removed.kind,
            RemovedKind::DisclosureMember | RemovedKind::DisclosureConfiguration
        )
    });
    if let (Some(removed), Some(_)) = (found.removed.first(), found.foreign.first())
        && disclosure_only
    {
        return Err(failure(
            format!(
                "source is neither label-era nor label-free: the `disclosure` member of the host configuration of capability `{}` belongs to the removed label system and the file carries no other label syntax; remove the member by hand; nothing was rewritten",
                removed.name
            ),
            removed.line,
            removed.column,
        ));
    }
    if let Some(foreign) = found.foreign.first() {
        return Err(failure(
            format!(
                "source is neither label-era nor label-free: {}; nothing was rewritten",
                foreign.what
            ),
            foreign.line,
            foreign.column,
        ));
    }
    let mut report = Report::default();
    let mut edits = vec![];
    for removed in &found.removed {
        let entry = |construct| Entry {
            line: removed.line,
            column: removed.column,
            construct,
            name: removed.name.clone(),
        };
        let private = |at: usize| removed.words.get(at).is_some_and(|word| word == "private");
        match removed.kind {
            RemovedKind::ParameterLabel
            | RemovedKind::DataLabel
            | RemovedKind::FormStateLabel
            | RemovedKind::ComponentStateLabel
            | RemovedKind::ActorStateLabel => {
                let construct = match removed.kind {
                    RemovedKind::ParameterLabel => "action_parameter_label",
                    RemovedKind::DataLabel => "data_label",
                    RemovedKind::FormStateLabel => "form_state_label",
                    RemovedKind::ComponentStateLabel => "component_state_label",
                    _ => "actor_state_label",
                };
                delete(&mut edits, text, with_gap(text, removed));
                report.removed.push(entry(construct));
                if private(0) {
                    report.private_sources.push(entry(construct));
                }
            }
            RemovedKind::HostLabels => {
                delete(&mut edits, text, with_gap(text, removed));
                report.removed.push(entry("host_capability_labels"));
                if private(2) {
                    report.private_sources.push(entry("host_capability_result"));
                }
                if !private(1) {
                    let (endpoint, effect) = endpoint(removed.words.first().map(String::as_str));
                    report.former_gates.push(Gate {
                        line: removed.line,
                        column: removed.column,
                        name: removed.name.clone(),
                        endpoint,
                        effect,
                    });
                }
            }
            RemovedKind::Presentation => {
                // The statement is several tokens, and a comment may stand
                // between any two of them. The declaration, or nothing, takes
                // the place of the last stretch of tokens, after the comments.
                let mut pieces = outside_comments(text, removed.start, removed.end);
                let whole = pieces.len() == 1;
                let (start, end) = pieces.pop().unwrap_or((removed.start, removed.end));
                edits.extend(pieces.into_iter().map(|(start, end)| (start, end, "")));
                if private(0) {
                    edits.push((start, end, HOST_CONTRACT_DECLARATION));
                    report
                        .declarations_written
                        .push(entry("browser_host_contract"));
                    report.private_sources.push(entry("browser_presentation"));
                } else {
                    let (start, end) = if whole || end == removed.end {
                        statement(text, start, end)
                    } else {
                        (start, end)
                    };
                    edits.push((start, end, ""));
                }
                report.removed.push(entry("browser_presentation"));
            }
            RemovedKind::DisclosureMember | RemovedKind::DisclosureConfiguration => {
                let setting = removed.words.first().map_or("", String::as_str);
                let Some(setting) = DISCLOSURE_SETTINGS.iter().find(|known| **known == setting)
                else {
                    return Err(failure(
                        format!(
                            "the `disclosure` member of host capability `{}` is not public_only, private_to_url or private_to_storage; nothing was rewritten",
                            removed.name
                        ),
                        removed.line,
                        removed.column,
                    ));
                };
                if removed.kind == RemovedKind::DisclosureConfiguration {
                    delete(&mut edits, text, with_gap(text, removed));
                    report.removed.push(entry("host_configuration"));
                } else {
                    delete(&mut edits, text, (removed.start, removed.end));
                }
                report.removed.push(entry("host_disclosure"));
                if *setting != "public_only" {
                    report.disclosure_settings.push(entry(setting));
                }
            }
        }
    }
    // An asset request was a sink the label system closed to private data.
    for asset in &unit.program.assets {
        report.former_gates.push(Gate {
            line: asset.span.line,
            column: asset.span.column,
            name: asset.name.clone(),
            endpoint: "host_effect",
            effect: Some("asset_request"),
        });
    }
    // A capability that writes a store labeled `public` was a sink the label
    // system closed to private data. Only a store declared in this file is
    // known here; a policy states the label of every store.
    for capability in &unit.program.capabilities {
        if found.removed.iter().any(|removed| {
            removed.kind == RemovedKind::DataLabel
                && removed.name == capability.store
                && removed.words.first().is_some_and(|word| word == "public")
        }) {
            report.former_gates.push(Gate {
                line: capability.span.line,
                column: capability.span.column,
                name: capability.name.clone(),
                endpoint: "capability_argument",
                effect: None,
            });
        }
    }
    // A native link took only a public destination, whatever its capability
    // accepted. A link is admitted only in the view of an actor.
    for actor in &unit.program.actors {
        for view in actor.all_views() {
            links(view, &mut report.former_gates);
        }
    }
    report
        .former_gates
        .sort_by_key(|gate| (gate.line, gate.column));
    let out = apply(text, edits)?;
    // The result is read back by the compiler's own parser and by this one:
    // it must be source the compiler takes, with nothing left to remove.
    // A position in the rewritten text is not one of the input, so neither
    // internal error is placed.
    parser::parse_unit(&out).map_err(|error| {
        unplaced(format!(
            "internal error: the rewritten source does not parse ({}: {} at {}:{} of the rewritten text); nothing was rewritten",
            error.code, error.message, error.line, error.column
        ))
    })?;
    if !parser::parse_unit_for_migration(&out)?.1.removed.is_empty() {
        return Err(unplaced(
            "internal error: the rewritten source still carries a label; nothing was rewritten",
        ));
    }
    Ok(Outcome { text: out, report })
}

/// Each `route:NAME` and `external:NAME` link of a view, as the gate the
/// label system kept on it: the destination of the link reached the browser's
/// address, or another origin, only when it was public.
fn links(nodes: &[Node], gates: &mut Vec<Gate>) {
    for node in nodes {
        match node {
            Node::If { yes, no, .. } => {
                links(yes, gates);
                links(no, gates);
            }
            Node::Each { children, .. } | Node::Outlet { children, .. } => links(children, gates),
            Node::Element {
                attributes,
                children,
                ..
            } => {
                for attribute in attributes {
                    let Attribute::Dynamic { span, name, .. } = attribute else {
                        continue;
                    };
                    let effect = match name.split_once(':') {
                        Some(("route", _)) => "route_publish",
                        Some(("external", _)) => "external_open",
                        _ => continue,
                    };
                    gates.push(Gate {
                        line: span.line,
                        column: span.column,
                        name: name.split_once(':').map_or("", |(_, name)| name).to_owned(),
                        endpoint: "host_effect",
                        effect: Some(effect),
                    });
                }
                links(children, gates);
            }
            Node::Text { .. } => (),
        }
    }
}

/// The construct, and the whitespace before it when nothing but whitespace
/// separates it from the token before. A comment there is kept, with the
/// whitespace around it.
fn with_gap(text: &str, removed: &Removed) -> (usize, usize) {
    let gap = &text[removed.previous_end.min(removed.start)..removed.start];
    let start = if gap.chars().all(char::is_whitespace) {
        removed.previous_end.min(removed.start)
    } else {
        removed.start
    };
    (start, removed.end)
}

/// Delete a range, keeping every comment written inside it.
fn delete(edits: &mut Vec<(usize, usize, &str)>, text: &str, (start, end): (usize, usize)) {
    edits.extend(
        outside_comments(text, start, end)
            .into_iter()
            .map(|(start, end)| (start, end, "")),
    );
}

/// The parts of `[start, end)` that are not a comment, in order. A comment
/// stays with the whitespace around it, up to the tokens on either side, so
/// the line break that ends it stays too; whitespace that touches no comment
/// goes with the tokens. A range that holds no comment is returned whole.
///
/// The range is read as the lexer reads source outside a `view` or `style`
/// block, which is where every removed construct stands: `//` starts a
/// comment that runs to the end of its line, except inside a `"` string.
fn outside_comments(text: &str, start: usize, end: usize) -> Vec<(usize, usize)> {
    let mut parts = vec![];
    let mut from = start;
    // The start of the whitespace and comments being read, and whether a
    // comment is among them.
    let mut run: Option<(usize, bool)> = None;
    let (mut quoted, mut escaped) = (false, false);
    let mut characters = text[start..end].char_indices().peekable();
    while let Some((at, character)) = characters.next() {
        let at = start + at;
        if quoted {
            quoted = character != '"' || escaped;
            escaped = character == '\\' && !escaped;
        } else if character.is_whitespace() {
            run.get_or_insert((at, false));
        } else if character == '/' && characters.peek().is_some_and(|(_, next)| *next == '/') {
            run.get_or_insert((at, false)).1 = true;
            while characters.next_if(|(_, next)| *next != '\n').is_some() {}
        } else {
            if let Some((run_start, true)) = run.take() {
                if from < run_start {
                    parts.push((from, run_start));
                }
                from = at;
            }
            (quoted, escaped) = (character == '"', false);
        }
    }
    let stop = match run {
        Some((run_start, true)) => run_start,
        _ => end,
    };
    if from < stop {
        parts.push((from, stop));
    }
    parts
}

/// The range to delete for a statement: its whole line when it is alone on
/// one, and otherwise the statement with the blanks after it.
fn statement(text: &str, start: usize, end: usize) -> (usize, usize) {
    let blank = |c: char| c == ' ' || c == '\t';
    let line_start = text[..start].rfind('\n').map_or(0, |at| at + 1);
    let after = end + text[end..].find(|c| !blank(c)).unwrap_or(text.len() - end);
    let rest = &text[after..];
    let newline = if rest.starts_with("\r\n") {
        Some(2)
    } else if rest.starts_with('\n') {
        Some(1)
    } else if rest.is_empty() {
        Some(0)
    } else {
        None
    };
    match newline {
        Some(length) if text[line_start..start].chars().all(blank) => (line_start, after + length),
        _ => (start, after),
    }
}
