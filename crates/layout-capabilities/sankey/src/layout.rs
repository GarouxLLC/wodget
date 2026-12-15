//! Deterministic multi-stage relaxed Sankey layout engine.

use std::cmp::Ordering;

use layout_cap_abi::{CapError, JsonVal, JsonWriter, StrIndex, fmt_num, stable_sort_by};

pub const MAX_NODES: usize = 500;
pub const MAX_LINKS: usize = 2_000;
pub const MAX_STAGES: usize = 16;
pub const MAX_ITERATIONS: usize = 64;

struct RawNode<'a> {
    id: &'a str,
    explicit_stage: Option<usize>,
}

struct RawLink<'a> {
    id: &'a str,
    source: usize,
    target: usize,
    value: f64,
}

#[inline(always)]
fn f_at(s: &[f64], i: usize) -> f64 {
    s.get(i).copied().unwrap_or(0.0)
}

#[inline(always)]
fn f_set(s: &mut [f64], i: usize, v: f64) {
    if let Some(slot) = s.get_mut(i) {
        *slot = v;
    }
}

#[inline(always)]
fn u_at(s: &[usize], i: usize) -> usize {
    s.get(i).copied().unwrap_or(0)
}

#[inline(always)]
fn u_set(s: &mut [usize], i: usize, v: usize) {
    if let Some(slot) = s.get_mut(i) {
        *slot = v;
    }
}

pub fn handle(_op_id: u32, input: &JsonVal, out: &mut JsonWriter) -> Result<(), CapError> {
    if input.as_object().is_none() {
        return Err(CapError::invalid("sankey input must be an object"));
    }

    let width = input.req_f64("width")?;
    let height = input.req_f64("height")?;
    if width <= 0.0 || height <= 0.0 {
        return Err(CapError::invalid("width and height must be positive"));
    }

    let node_width = input.opt_f64("node_width")?.unwrap_or(16.0);
    let node_padding = input.opt_f64("node_padding")?.unwrap_or(10.0);
    if node_width < 0.0 || node_padding < 0.0 {
        return Err(CapError::invalid("node dimensions must be non-negative"));
    }

    let iterations_raw = input.opt_i64("iterations")?.unwrap_or(24);
    if iterations_raw < 0 {
        return Err(CapError::invalid("iterations must be non-negative"));
    }
    let iterations = iterations_raw as usize;
    if iterations > MAX_ITERATIONS {
        return Err(CapError::budget("iterations exceeds max_iterations (64)"));
    }

    let nodes_json = input.req_array("nodes")?;
    if nodes_json.len() > MAX_NODES {
        return Err(CapError::budget("node count exceeds max_nodes (500)"));
    }
    let links_json = input.req_array("links")?;
    if links_json.len() > MAX_LINKS {
        return Err(CapError::budget("link count exceeds max_links (2000)"));
    }

    let mut nodes: Vec<RawNode<'_>> = Vec::with_capacity(nodes_json.len());
    let mut id_keys: Vec<&str> = Vec::with_capacity(nodes_json.len());
    let mut any_auto_stage = false;

    for item in nodes_json {
        if item.as_object().is_none() {
            return Err(CapError::invalid("each node must be an object"));
        }
        let id = item.req_str("id")?;
        let explicit_stage = match item.opt_i64("stage")? {
            None => {
                any_auto_stage = true;
                None
            }
            Some(s) if s < 0 => {
                any_auto_stage = true;
                None
            }
            Some(s) => {
                let st = s as usize;
                if st >= MAX_STAGES {
                    return Err(CapError::budget("node stage exceeds max_stages (16)"));
                }
                Some(st)
            }
        };
        id_keys.push(id);
        nodes.push(RawNode { id, explicit_stage });
    }
    let id_to_idx = StrIndex::build(id_keys).map_err(|_| CapError::invalid("duplicate node id"))?;

    let n = nodes.len();
    let mut links: Vec<RawLink<'_>> = Vec::with_capacity(links_json.len());
    let mut out_links: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut in_links: Vec<Vec<usize>> = vec![Vec::new(); n];

    for item in links_json {
        if item.as_object().is_none() {
            return Err(CapError::invalid("each link must be an object"));
        }
        let id = item.req_str("id")?;
        let src_id = item.req_str("source")?;
        let tgt_id = item.req_str("target")?;
        let value = item.req_f64("value")?;
        if value < 0.0 {
            return Err(CapError::invalid("link value must be non-negative"));
        }
        let Some(source) = id_to_idx.get(src_id) else {
            return Err(CapError::invalid("unknown source node id"));
        };
        let Some(target) = id_to_idx.get(tgt_id) else {
            return Err(CapError::invalid("unknown target node id"));
        };
        if source == target {
            return Err(CapError::invalid("sankey graph contains a cycle"));
        }
        let lidx = links.len();
        if let Some(v) = out_links.get_mut(source) {
            v.push(lidx);
        }
        if let Some(v) = in_links.get_mut(target) {
            v.push(lidx);
        }
        links.push(RawLink {
            id,
            source,
            target,
            value,
        });
    }

    if n == 0 {
        out.begin_obj();
        out.field_arr("nodes");
        out.end_arr();
        out.field_arr("links");
        out.end_arr();
        out.end_obj();
        return Ok(());
    }

    // Kahn's topological sort for cycle detection and longest-path stage assignment.
    let mut indegree = vec![0usize; n];
    for link in &links {
        if let Some(d) = indegree.get_mut(link.target) {
            *d += 1;
        }
    }
    let mut queue = Vec::with_capacity(n);
    for (i, &deg) in indegree.iter().enumerate() {
        if deg == 0 {
            queue.push(i);
        }
    }
    let mut topo_stage = vec![0usize; n];
    let mut q_head = 0usize;
    while let Some(&u) = queue.get(q_head) {
        q_head += 1;
        let su = u_at(&topo_stage, u);
        if let Some(outs) = out_links.get(u) {
            for &lidx in outs {
                if let Some(link) = links.get(lidx) {
                    let v = link.target;
                    let cand = su + 1;
                    if cand > u_at(&topo_stage, v) {
                        u_set(&mut topo_stage, v, cand);
                    }
                    let deg = u_at(&indegree, v).saturating_sub(1);
                    u_set(&mut indegree, v, deg);
                    if deg == 0 {
                        queue.push(v);
                    }
                }
            }
        }
    }
    if queue.len() != n {
        return Err(CapError::invalid("sankey graph contains a cycle"));
    }

    let all_same_explicit = !any_auto_stage
        && !links.is_empty()
        && nodes
            .first()
            .and_then(|first| first.explicit_stage)
            .is_some_and(|s0| nodes.iter().all(|nd| nd.explicit_stage == Some(s0)));

    let stages: Vec<usize> = if any_auto_stage || all_same_explicit {
        for &st in &topo_stage {
            if st >= MAX_STAGES {
                return Err(CapError::budget("stage depth exceeds max_stages (16)"));
            }
        }
        topo_stage
    } else {
        nodes
            .iter()
            .map(|nd| nd.explicit_stage.unwrap_or(0))
            .collect()
    };

    // Value conservation per node: max(sum_in, sum_out).
    let mut node_values = vec![0.0_f64; n];
    for i in 0..n {
        let in_sum: f64 = in_links
            .get(i)
            .map(|ls| {
                ls.iter()
                    .filter_map(|&li| links.get(li))
                    .map(|l| l.value)
                    .sum()
            })
            .unwrap_or(0.0);
        let out_sum: f64 = out_links
            .get(i)
            .map(|ls| {
                ls.iter()
                    .filter_map(|&li| links.get(li))
                    .map(|l| l.value)
                    .sum()
            })
            .unwrap_or(0.0);
        f_set(&mut node_values, i, in_sum.max(out_sum));
    }

    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); MAX_STAGES];
    for (i, &st) in stages.iter().enumerate() {
        let Some(bucket) = buckets.get_mut(st) else {
            return Err(CapError::budget("stage count exceeds max_stages (16)"));
        };
        bucket.push(i);
    }
    let mut columns: Vec<Vec<usize>> = buckets.into_iter().filter(|c| !c.is_empty()).collect();
    let num_cols = columns.len();

    let eff_node_w = node_width.min(width);
    let x_step = if num_cols > 1 {
        (width - eff_node_w).max(0.0) / (num_cols - 1) as f64
    } else {
        0.0
    };
    let mut node_x = vec![0.0_f64; n];
    for (col_idx, col) in columns.iter().enumerate() {
        let x = col_idx as f64 * x_step;
        for &u in col {
            f_set(&mut node_x, u, x);
        }
    }

    let mut col_pads = vec![0.0_f64; num_cols];
    let mut ky = f64::INFINITY;
    for (c, col) in columns.iter().enumerate() {
        let count = col.len();
        let col_val: f64 = col.iter().map(|&u| f_at(&node_values, u)).sum();
        let gaps = count.saturating_sub(1) as f64;
        let pad = if count <= 1 {
            0.0
        } else if node_padding * gaps >= height {
            if col_val > 0.0 {
                (height * 0.5) / gaps
            } else {
                height / gaps
            }
        } else {
            node_padding
        };
        f_set(&mut col_pads, c, pad);
        let avail_h = (height - pad * gaps).max(0.0);
        if col_val > 0.0 {
            let cand = avail_h / col_val;
            if cand < ky {
                ky = cand;
            }
        }
    }
    if !ky.is_finite() {
        ky = 0.0;
    }

    let mut node_h = vec![0.0_f64; n];
    for i in 0..n {
        f_set(&mut node_h, i, (f_at(&node_values, i) * ky).max(0.0));
    }

    let mut node_y = vec![0.0_f64; n];
    for (c, col) in columns.iter().enumerate() {
        let pad = f_at(&col_pads, c);
        let mut cursor = 0.0_f64;
        for &u in col {
            f_set(&mut node_y, u, cursor);
            cursor += f_at(&node_h, u) + pad;
        }
        resolve_column_collisions(col, &mut node_y, &node_h, pad, height);
    }

    // Iterative Gauss-Seidel vertical relaxation + barycentric crossing minimization.
    if iterations > 0 && num_cols > 1 {
        for iter in 0..iterations {
            let alpha = 0.5 * ((iterations - iter) as f64 / iterations as f64);

            for c in 1..num_cols {
                if let Some(col) = columns.get_mut(c) {
                    for &v in col.iter() {
                        let mut weighted = 0.0_f64;
                        let mut total_w = 0.0_f64;
                        if let Some(ins) = in_links.get(v) {
                            for &li in ins {
                                if let Some(link) = links.get(li)
                                    && link.value > 0.0
                                {
                                    let sc = f_at(&node_y, link.source)
                                        + f_at(&node_h, link.source) * 0.5;
                                    weighted += sc * link.value;
                                    total_w += link.value;
                                }
                            }
                        }
                        if total_w > 0.0 {
                            let desired = weighted / total_w;
                            let cur = f_at(&node_y, v) + f_at(&node_h, v) * 0.5;
                            let next_y = f_at(&node_y, v) + (desired - cur) * alpha;
                            f_set(&mut node_y, v, next_y);
                        }
                    }
                    sort_column_by_center(col, &node_y, &node_h);
                    resolve_column_collisions(
                        col,
                        &mut node_y,
                        &node_h,
                        f_at(&col_pads, c),
                        height,
                    );
                }
            }

            for c in (0..(num_cols - 1)).rev() {
                if let Some(col) = columns.get_mut(c) {
                    for &u in col.iter() {
                        let mut weighted = 0.0_f64;
                        let mut total_w = 0.0_f64;
                        if let Some(outs) = out_links.get(u) {
                            for &li in outs {
                                if let Some(link) = links.get(li)
                                    && link.value > 0.0
                                {
                                    let tc = f_at(&node_y, link.target)
                                        + f_at(&node_h, link.target) * 0.5;
                                    weighted += tc * link.value;
                                    total_w += link.value;
                                }
                            }
                        }
                        if total_w > 0.0 {
                            let desired = weighted / total_w;
                            let cur = f_at(&node_y, u) + f_at(&node_h, u) * 0.5;
                            let next_y = f_at(&node_y, u) + (desired - cur) * alpha;
                            f_set(&mut node_y, u, next_y);
                        }
                    }
                    sort_column_by_center(col, &node_y, &node_h);
                    resolve_column_collisions(
                        col,
                        &mut node_y,
                        &node_h,
                        f_at(&col_pads, c),
                        height,
                    );
                }
            }
        }
    }

    // Link vertical offset stacking.
    let mut link_stroke = vec![0.0_f64; links.len()];
    let mut link_y0 = vec![0.0_f64; links.len()];
    let mut link_y1 = vec![0.0_f64; links.len()];
    for (li, link) in links.iter().enumerate() {
        f_set(&mut link_stroke, li, (link.value * ky).max(0.0));
    }

    for u in 0..n {
        if let Some(orig_outs) = out_links.get(u) {
            let mut outs = orig_outs.clone();
            stable_sort_by(&mut outs, |&a, &b| {
                let ta = links.get(a).map(|l| l.target).unwrap_or(0);
                let tb = links.get(b).map(|l| l.target).unwrap_or(0);
                let ca = f_at(&node_y, ta) + f_at(&node_h, ta) * 0.5;
                let cb = f_at(&node_y, tb) + f_at(&node_h, tb) * 0.5;
                cmp_f64(ca, cb)
                    .then_with(|| ta.cmp(&tb))
                    .then_with(|| a.cmp(&b))
            });
            let mut cur_y = f_at(&node_y, u);
            for li in outs {
                let sw = f_at(&link_stroke, li);
                f_set(&mut link_y0, li, cur_y + sw * 0.5);
                cur_y += sw;
            }
        }

        if let Some(orig_ins) = in_links.get(u) {
            let mut ins = orig_ins.clone();
            stable_sort_by(&mut ins, |&a, &b| {
                let sa = links.get(a).map(|l| l.source).unwrap_or(0);
                let sb = links.get(b).map(|l| l.source).unwrap_or(0);
                let ca = f_at(&node_y, sa) + f_at(&node_h, sa) * 0.5;
                let cb = f_at(&node_y, sb) + f_at(&node_h, sb) * 0.5;
                cmp_f64(ca, cb)
                    .then_with(|| sa.cmp(&sb))
                    .then_with(|| a.cmp(&b))
            });
            let mut cur_in_y = f_at(&node_y, u);
            for li in ins {
                let sw = f_at(&link_stroke, li);
                f_set(&mut link_y1, li, cur_in_y + sw * 0.5);
                cur_in_y += sw;
            }
        }
    }

    out.begin_obj();

    out.field_arr("nodes");
    let mut visited = vec![false; n];
    let mut stack = Vec::with_capacity(n);
    let mut reach_idx: Vec<usize> = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        out.begin_obj();
        out.field_str("id", node.id);
        out.field_usize("stage", u_at(&stages, i));
        out.field_num("value", f_at(&node_values, i));
        out.field_num("x", f_at(&node_x, i));
        out.field_num("y", f_at(&node_y, i));
        out.field_num("w", eff_node_w);
        out.field_num("h", f_at(&node_h, i));

        collect_reachable(
            i,
            &in_links,
            &links,
            true,
            &nodes,
            &mut visited,
            &mut stack,
            &mut reach_idx,
        );
        out.field_arr("upstream_ids");
        for &idx in &reach_idx {
            if let Some(nd) = nodes.get(idx) {
                out.val_str(nd.id);
            }
        }
        out.end_arr();

        collect_reachable(
            i,
            &out_links,
            &links,
            false,
            &nodes,
            &mut visited,
            &mut stack,
            &mut reach_idx,
        );
        out.field_arr("downstream_ids");
        for &idx in &reach_idx {
            if let Some(nd) = nodes.get(idx) {
                out.val_str(nd.id);
            }
        }
        out.end_arr();

        out.end_obj();
    }
    out.end_arr();

    out.field_arr("links");
    let mut path_buf = String::with_capacity(64);
    for (li, link) in links.iter().enumerate() {
        let x0 = f_at(&node_x, link.source) + eff_node_w;
        let x1 = f_at(&node_x, link.target);
        let y0 = f_at(&link_y0, li);
        let y1 = f_at(&link_y1, li);
        let cx = (x0 + x1) * 0.5;

        path_buf.clear();
        path_buf.push_str("M ");
        fmt_num(&mut path_buf, x0);
        path_buf.push(',');
        fmt_num(&mut path_buf, y0);
        path_buf.push_str(" C ");
        fmt_num(&mut path_buf, cx);
        path_buf.push(',');
        fmt_num(&mut path_buf, y0);
        path_buf.push(' ');
        fmt_num(&mut path_buf, cx);
        path_buf.push(',');
        fmt_num(&mut path_buf, y1);
        path_buf.push(' ');
        fmt_num(&mut path_buf, x1);
        path_buf.push(',');
        fmt_num(&mut path_buf, y1);

        out.begin_obj();
        out.field_str("id", link.id);
        out.field_str(
            "source",
            nodes.get(link.source).map(|nd| nd.id).unwrap_or(""),
        );
        out.field_str(
            "target",
            nodes.get(link.target).map(|nd| nd.id).unwrap_or(""),
        );
        out.field_num("value", link.value);
        out.field_num("stroke_width", f_at(&link_stroke, li));
        out.field_num("y0", y0);
        out.field_num("y1", y1);
        out.field_str("path_d", &path_buf);
        out.end_obj();
    }
    out.end_arr();

    out.end_obj();
    Ok(())
}

fn cmp_f64(a: f64, b: f64) -> Ordering {
    if a < b {
        Ordering::Less
    } else if a > b {
        Ordering::Greater
    } else {
        Ordering::Equal
    }
}

fn sort_column_by_center(col: &mut [usize], node_y: &[f64], node_h: &[f64]) {
    stable_sort_by(col, |&a, &b| {
        let ca = f_at(node_y, a) + f_at(node_h, a) * 0.5;
        let cb = f_at(node_y, b) + f_at(node_h, b) * 0.5;
        cmp_f64(ca, cb).then_with(|| a.cmp(&b))
    });
}

fn resolve_column_collisions(
    col: &[usize],
    node_y: &mut [f64],
    node_h: &[f64],
    pad: f64,
    height: f64,
) {
    let Some(&last) = col.last() else {
        return;
    };
    let mut y_cursor = 0.0_f64;
    for &u in col {
        let yu = f_at(node_y, u);
        if yu < y_cursor {
            f_set(node_y, u, y_cursor);
        }
        y_cursor = f_at(node_y, u) + f_at(node_h, u) + pad;
    }
    let overflow = (f_at(node_y, last) + f_at(node_h, last)) - height;
    if overflow > 0.0 {
        f_set(node_y, last, (f_at(node_y, last) - overflow).max(0.0));
        for i in (0..(col.len().saturating_sub(1))).rev() {
            let u = u_at(col, i);
            let next = u_at(col, i + 1);
            let max_y = f_at(node_y, next) - pad - f_at(node_h, u);
            if f_at(node_y, u) > max_y {
                f_set(node_y, u, max_y);
            }
        }
        let mut top_cursor = 0.0_f64;
        for &u in col {
            if f_at(node_y, u) < top_cursor {
                f_set(node_y, u, top_cursor);
            }
            top_cursor = f_at(node_y, u) + f_at(node_h, u) + pad;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_reachable(
    start: usize,
    adj: &[Vec<usize>],
    links: &[RawLink<'_>],
    use_source: bool,
    nodes: &[RawNode<'_>],
    visited: &mut [bool],
    stack: &mut Vec<usize>,
    out_idx: &mut Vec<usize>,
) {
    visited.fill(false);
    stack.clear();
    out_idx.clear();
    if let Some(slot) = visited.get_mut(start) {
        *slot = true;
    }
    if let Some(list) = adj.get(start) {
        for &li in list {
            if let Some(link) = links.get(li) {
                let nb = if use_source { link.source } else { link.target };
                if let Some(slot) = visited.get_mut(nb)
                    && !*slot
                {
                    *slot = true;
                    stack.push(nb);
                }
            }
        }
    }
    while let Some(cur) = stack.pop() {
        out_idx.push(cur);
        if let Some(list) = adj.get(cur) {
            for &li in list {
                if let Some(link) = links.get(li) {
                    let nb = if use_source { link.source } else { link.target };
                    if let Some(slot) = visited.get_mut(nb)
                        && !*slot
                    {
                        *slot = true;
                        stack.push(nb);
                    }
                }
            }
        }
    }
    stable_sort_by(out_idx, |&a, &b| {
        let ka = nodes.get(a).map(|nd| nd.id).unwrap_or("");
        let kb = nodes.get(b).map(|nd| nd.id).unwrap_or("");
        ka.cmp(kb)
    });
}
