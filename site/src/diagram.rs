//! A Mermaid `flowchart` subset rendered to static, themeable SVG.
//!
//! Supported: a `flowchart` (or `graph`) header with any direction, and lines
//! of `A[Label] --> B[Label] --> C` chains. Nodes are laid out in layers from
//! top to bottom whatever the declared direction, so labels stay legible at
//! article width. Edge labels, subgraphs, styling, other node shapes and
//! cycles are errors rather than approximations. Each figure also carries the
//! edges as a text list for readers who cannot see the drawing.

use crate::markdown::escape_text;
use std::collections::BTreeSet;

struct Node {
    id: String,
    label: String,
}

/// Nodes in first-appearance order and edges as `(from, to)` node indices.
type Graph = (Vec<Node>, Vec<(usize, usize)>);

struct Placed {
    lines: Vec<String>,
    width: f64,
    height: f64,
    x: f64,
    y: f64,
}

const CHAR_WIDTH: f64 = 7.4;
const LINE_HEIGHT: f64 = 18.0;
const PAD_X: f64 = 16.0;
const PAD_Y: f64 = 10.0;
const WRAP: usize = 22;
const GAP_X: f64 = 24.0;
const GAP_Y: f64 = 44.0;
const MARGIN: f64 = 4.0;

pub fn render(source: &str, index: usize) -> Result<String, String> {
    let (nodes, edges) = parse(source)?;
    let layers = layers(nodes.len(), &edges)?;
    let order = order(&layers, &edges);
    let boxes = place(&nodes, &order, &edges);
    Ok(svg(&nodes, &edges, &boxes, index))
}

fn parse(source: &str) -> Result<Graph, String> {
    let mut lines = source
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("%%"));
    let header: Vec<_> = lines
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    if !matches!(
        header.as_slice(),
        ["flowchart" | "graph", "LR" | "RL" | "TB" | "TD" | "BT"]
    ) {
        return Err("diagrams must start with `flowchart LR`, `flowchart TD` or similar".into());
    }
    let mut nodes: Vec<Node> = Vec::new();
    let mut edges = Vec::new();
    let mut seen = BTreeSet::new();
    for line in lines {
        let parts: Vec<_> = line.split("-->").collect();
        if parts.len() < 2 {
            return Err(format!(
                "unsupported diagram line `{line}`; use `A[Label] --> B[Label]` chains"
            ));
        }
        let mut previous = None;
        for part in parts {
            let (id, label) = node(part.trim())?;
            let index = match nodes.iter().position(|n| n.id == id) {
                Some(index) => {
                    if let Some(label) = label
                        && nodes[index].label != label
                    {
                        return Err(format!("diagram node `{id}` has two different labels"));
                    }
                    index
                }
                None => {
                    nodes.push(Node {
                        label: label.unwrap_or_else(|| id.clone()),
                        id,
                    });
                    nodes.len() - 1
                }
            };
            if let Some(from) = previous
                && seen.insert((from, index))
            {
                edges.push((from, index));
            }
            previous = Some(index);
        }
    }
    if nodes.is_empty() {
        return Err("diagram has no nodes".into());
    }
    Ok((nodes, edges))
}

fn node(text: &str) -> Result<(String, Option<String>), String> {
    let id_len = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    let (id, rest) = text.split_at(id_len);
    if id.is_empty() {
        return Err(format!("diagram node `{text}` needs an identifier"));
    }
    if rest.is_empty() {
        return Ok((id.to_owned(), None));
    }
    let label = rest
        .strip_prefix('[')
        .and_then(|r| r.strip_suffix(']'))
        .filter(|l| !l.contains(['[', ']', '|']))
        .ok_or_else(|| format!("unsupported diagram node `{text}`; use `Id[Label]`"))?;
    let label = label.trim();
    let label = label
        .strip_prefix('"')
        .and_then(|l| l.strip_suffix('"'))
        .unwrap_or(label);
    Ok((id.to_owned(), Some(label.to_owned())))
}

/// Longest-path layering; rejects cycles.
fn layers(count: usize, edges: &[(usize, usize)]) -> Result<Vec<usize>, String> {
    let mut indegree = vec![0usize; count];
    for &(_, to) in edges {
        indegree[to] += 1;
    }
    let mut ready: Vec<usize> = (0..count).filter(|n| indegree[*n] == 0).collect();
    let mut layer = vec![0usize; count];
    let mut visited = 0;
    while let Some(node) = ready.first().copied() {
        ready.remove(0);
        visited += 1;
        for &(from, to) in edges.iter().filter(|(from, _)| *from == node) {
            layer[to] = layer[to].max(layer[from] + 1);
            indegree[to] -= 1;
            if indegree[to] == 0 {
                ready.push(to);
            }
        }
    }
    if visited != count {
        return Err("diagram edges form a cycle".into());
    }
    Ok(layer)
}

/// Nodes per layer, ordered by first appearance and then by barycenters.
fn order(layer: &[usize], edges: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let depth = layer.iter().max().map_or(0, |m| m + 1);
    let mut rows: Vec<Vec<usize>> = vec![Vec::new(); depth];
    for (node, l) in layer.iter().enumerate() {
        rows[*l].push(node);
    }
    let position = |rows: &[Vec<usize>], node: usize| -> f64 {
        let row = &rows[layer[node]];
        row.iter().position(|n| *n == node).unwrap_or(0) as f64
    };
    for _ in 0..2 {
        for l in 1..depth {
            let keys: Vec<(usize, f64)> = rows[l]
                .iter()
                .enumerate()
                .map(|(i, &node)| {
                    let parents: Vec<f64> = edges
                        .iter()
                        .filter(|(_, to)| *to == node)
                        .map(|(from, _)| position(&rows, *from))
                        .collect();
                    let key = if parents.is_empty() {
                        i as f64
                    } else {
                        parents.iter().sum::<f64>() / parents.len() as f64
                    };
                    (node, key)
                })
                .collect();
            let mut sorted = keys;
            sorted.sort_by(|a, b| a.1.total_cmp(&b.1));
            rows[l] = sorted.into_iter().map(|(node, _)| node).collect();
        }
    }
    rows
}

fn wrap(label: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in label.split_whitespace() {
        if !current.is_empty() && current.chars().count() + 1 + word.chars().count() > WRAP {
            lines.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    lines.push(current);
    lines
}

fn place(nodes: &[Node], rows: &[Vec<usize>], edges: &[(usize, usize)]) -> Vec<Placed> {
    let mut boxes: Vec<Placed> = nodes
        .iter()
        .map(|node| {
            let lines = wrap(&node.label);
            let longest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1);
            Placed {
                width: (longest as f64 * CHAR_WIDTH + 2.0 * PAD_X).max(88.0),
                height: lines.len() as f64 * LINE_HEIGHT + 2.0 * PAD_Y,
                lines,
                x: 0.0,
                y: 0.0,
            }
        })
        .collect();
    let mut top = MARGIN;
    for row in rows {
        let desired: Vec<f64> = row
            .iter()
            .map(|&node| {
                let parents: Vec<f64> = edges
                    .iter()
                    .filter(|(_, to)| *to == node)
                    .map(|(from, _)| boxes[*from].x)
                    .collect();
                if parents.is_empty() {
                    0.0
                } else {
                    parents.iter().sum::<f64>() / parents.len() as f64
                }
            })
            .collect();
        // Keep order and spacing, then centre the row on its desired centres.
        let mut actual = desired.clone();
        for i in 1..row.len() {
            let spacing = (boxes[row[i - 1]].width + boxes[row[i]].width) / 2.0 + GAP_X;
            actual[i] = actual[i].max(actual[i - 1] + spacing);
        }
        let shift = (desired.iter().sum::<f64>() - actual.iter().sum::<f64>()) / row.len() as f64;
        let height = row.iter().map(|n| boxes[*n].height).fold(0.0, f64::max);
        for (i, &node) in row.iter().enumerate() {
            boxes[node].x = actual[i] + shift;
            boxes[node].y = top + (height - boxes[node].height) / 2.0;
        }
        top += height + GAP_Y;
    }
    let left = boxes
        .iter()
        .map(|b| b.x - b.width / 2.0)
        .fold(f64::INFINITY, f64::min);
    for b in &mut boxes {
        b.x += MARGIN - left;
    }
    boxes
}

fn svg(nodes: &[Node], edges: &[(usize, usize)], boxes: &[Placed], index: usize) -> String {
    let width = boxes
        .iter()
        .map(|b| b.x + b.width / 2.0)
        .fold(0.0, f64::max)
        + MARGIN;
    let height = boxes.iter().map(|b| b.y + b.height).fold(0.0, f64::max) + MARGIN;
    let id = format!("diagram-{index}");
    let described: Vec<String> = edges
        .iter()
        .map(|(from, to)| format!("{} to {}", nodes[*from].label, nodes[*to].label))
        .collect();
    let mut out = format!(
        "<figure class=\"diagram\">\n<svg class=\"diagram-svg\" viewBox=\"0 0 {width:.0} {height:.0}\" width=\"{width:.0}\" height=\"{height:.0}\" role=\"img\" aria-labelledby=\"{id}-title\">\n<title id=\"{id}-title\">Diagram: {}</title>\n<defs><marker id=\"{id}-arrow\" viewBox=\"0 0 10 10\" refX=\"9\" refY=\"5\" markerWidth=\"7\" markerHeight=\"7\" orient=\"auto-start-reverse\"><path class=\"diagram-arrow\" d=\"M 0 0 L 10 5 L 0 10 z\"/></marker></defs>\n",
        escape_text(&described.join("; "))
    );
    for (from, to) in edges {
        let (a, b) = (&boxes[*from], &boxes[*to]);
        let (x1, y1) = (a.x, a.y + a.height);
        let (x2, y2) = (b.x, b.y - 1.5);
        let middle = (y1 + y2) / 2.0;
        out.push_str(&format!(
            "<path class=\"diagram-edge\" d=\"M {x1:.1} {y1:.1} C {x1:.1} {middle:.1}, {x2:.1} {middle:.1}, {x2:.1} {y2:.1}\" marker-end=\"url(#{id}-arrow)\"/>\n"
        ));
    }
    for b in boxes {
        out.push_str(&format!(
            "<g class=\"diagram-node\"><rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"7\"/><text x=\"{:.1}\" text-anchor=\"middle\">",
            b.x - b.width / 2.0,
            b.y,
            b.width,
            b.height,
            b.x
        ));
        let block = b.lines.len() as f64 * LINE_HEIGHT;
        for (i, line) in b.lines.iter().enumerate() {
            let baseline = b.y + (b.height - block) / 2.0 + i as f64 * LINE_HEIGHT + 13.0;
            out.push_str(&format!(
                "<tspan x=\"{:.1}\" y=\"{baseline:.1}\">{}</tspan>",
                b.x,
                escape_text(line)
            ));
        }
        out.push_str("</text></g>\n");
    }
    out.push_str(
        "</svg>\n<details class=\"diagram-text\"><summary>Diagram as a list</summary><ul>\n",
    );
    for (from, to) in edges {
        out.push_str(&format!(
            "<li>{} <span aria-hidden=\"true\">→</span><span class=\"visually-hidden\">to</span> {}</li>\n",
            escape_text(&nodes[*from].label),
            escape_text(&nodes[*to].label)
        ));
    }
    out.push_str("</ul></details>\n</figure>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chains_layers_and_alignment() {
        let html = render(
            "flowchart LR\n  A[Agent] --> S[Source]\n  O[Owner] --> P[Policy]\n  S --> C[Check]\n  P --> C",
            0,
        )
        .unwrap();
        assert_eq!(html.matches("class=\"diagram-node\"").count(), 5);
        assert_eq!(html.matches("class=\"diagram-edge\"").count(), 4);
        assert!(html.contains("<li>Agent <span aria-hidden=\"true\">→</span>"));
        assert!(html.contains(
            "Diagram: Agent to Source; Owner to Policy; Source to Check; Policy to Check"
        ));
        let (nodes, edges) = parse("graph TD\nA --> B\nA --> C\nB --> D\nC --> D").unwrap();
        let rows = order(&layers(nodes.len(), &edges).unwrap(), &edges);
        assert_eq!(rows, vec![vec![0], vec![1, 2], vec![3]]);
        let boxes = place(&nodes, &rows, &edges);
        // D sits centred under its two parents.
        assert!((boxes[3].x - (boxes[1].x + boxes[2].x) / 2.0).abs() < 0.01);
    }

    #[test]
    fn labels_are_escaped_and_wrapped() {
        let html = render(
            "flowchart TD\nA[\"a <b> & c\"] --> B[Parse, link, typecheck and check grants]",
            3,
        )
        .unwrap();
        assert!(html.contains("a &lt;b&gt; &amp; c"));
        assert!(html.contains("id=\"diagram-3-arrow\""));
        assert_eq!(
            wrap("Parse, link, typecheck and check grants"),
            ["Parse, link, typecheck", "and check grants"]
        );
    }

    #[test]
    fn unsupported_syntax_is_rejected() {
        for source in [
            "sequenceDiagram\nA->>B: hi",
            "flowchart LR\nA -->|label| B",
            "flowchart LR\nA(round) --> B",
            "flowchart LR\nsubgraph x",
            "flowchart LR\nA --> B\nB --> A",
            "flowchart LR\nA[x] --> B\nA[y] --> C",
        ] {
            assert!(render(source, 0).is_err(), "{source}");
        }
    }
}
