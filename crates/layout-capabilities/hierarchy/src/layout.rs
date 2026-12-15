//! Deterministic hierarchy layout engine: Reingold-Tilford tidy tree,
//! leaf-aligned dendrogram (cluster), radial partition (sunburst), and
//! front-chain circle packing (pack).

use std::cmp::Ordering;
use std::f64::consts::PI;

use layout_cap_abi::{CapError, JsonVal, JsonWriter, StrIndex, fmt_num, stable_sort_by};

pub const MAX_NODES: usize = 2_000;
pub const MAX_DEPTH: usize = 16;

const TWO_PI: f64 = 2.0 * PI;
const FRAC_PI_2: f64 = PI * 0.5;
const EPS: f64 = 1e-9;
const NONE: usize = usize::MAX;

#[derive(Clone, Copy, PartialEq, Eq)]
enum HierarchyMode {
    Tree,
    Cluster,
    Sunburst,
    Pack,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Orientation {
    Horizontal,
    Vertical,
    Radial,
}

#[derive(Clone, Copy)]
struct Node<'a> {
    id: &'a str,
    parent_id: &'a str,
    parent: usize,
    first_child: usize,
    last_child: usize,
    prev_sib: usize,
    next_sib: usize,
    raw_value: f64,
    agg_value: f64,
    weight: f64,
    depth: usize,
    is_virtual: bool,
    // Working slots reused across mutually exclusive modes:
    // Tree: x=prelim, y=mod_v, r=shift, a1=change, a0=mod_acc (then screen x,y,r,a0).
    // Cluster: x, y, r, a0.
    // Sunburst: a0, a1.
    // Pack: x, y, r (and thread/ancestor for front-chain prev/next).
    x: f64,
    y: f64,
    r: f64,
    a0: f64,
    a1: f64,
    thread: usize,
    ancestor: usize,
    sib_idx: usize,
    aux_u: usize,
}

#[derive(Clone, Copy, Default)]
struct Circle {
    x: f64,
    y: f64,
    r: f64,
}

#[inline(never)]
fn sin_f64(x: f64) -> f64 {
    let mut t = x - (x * (1.0 / TWO_PI)).round() * TWO_PI;
    if t > FRAC_PI_2 {
        t = PI - t;
    } else if t < -FRAC_PI_2 {
        t = -PI - t;
    }
    let t2 = t * t;
    t * (1.0
        - t2 / 6.0
            * (1.0
                - t2 / 20.0
                    * (1.0
                        - t2 / 42.0
                            * (1.0
                                - t2 / 72.0
                                    * (1.0
                                        - t2 / 110.0 * (1.0 - t2 / 156.0 * (1.0 - t2 / 210.0)))))))
}

#[inline(never)]
fn polar(cx: f64, cy: f64, r: f64, a: f64) -> (f64, f64) {
    (cx + r * sin_f64(a), cy - r * sin_f64(a + FRAC_PI_2))
}

#[inline(always)]
fn u_at(s: &[usize], i: usize) -> usize {
    s.get(i).copied().unwrap_or(0)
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

#[inline(never)]
fn push_xy(out: &mut String, prefix: &str, x: f64, y: f64) {
    out.push_str(prefix);
    fmt_num(out, x);
    out.push(',');
    fmt_num(out, y);
}

#[inline(never)]
fn push_arc_cmd(out: &mut String, r: f64, large_arc: bool, sweep_cw: bool, x: f64, y: f64) {
    out.push_str(" A ");
    fmt_num(out, r);
    out.push(',');
    fmt_num(out, r);
    out.push_str(if large_arc { " 0 1," } else { " 0 0," });
    out.push(if sweep_cw { '1' } else { '0' });
    push_xy(out, " ", x, y);
}

#[inline(never)]
fn write_node_common(out: &mut JsonWriter, nd: &Node<'_>) {
    out.field_str("id", nd.id);
    out.field_str("parent_id", nd.parent_id);
    out.field_usize("depth", nd.depth);
    out.field_num("value", nd.agg_value);
}

fn new_node<'a>(
    id: &'a str,
    parent_id: &'a str,
    raw_value: f64,
    idx: usize,
    is_virtual: bool,
) -> Node<'a> {
    Node {
        id,
        parent_id,
        parent: NONE,
        first_child: NONE,
        last_child: NONE,
        prev_sib: NONE,
        next_sib: NONE,
        raw_value,
        agg_value: 0.0,
        weight: 0.0,
        depth: 0,
        is_virtual,
        x: 0.0,
        y: 0.0,
        r: 0.0,
        a0: 0.0,
        a1: 0.0,
        thread: NONE,
        ancestor: idx,
        sib_idx: 0,
        aux_u: 0,
    }
}

fn link_child(nodes: &mut [Node<'_>], parent: usize, child: usize) {
    let prev = nodes.get(parent).map(|p| p.last_child).unwrap_or(NONE);
    let sib_idx = if prev == NONE {
        0
    } else {
        nodes.get(prev).map(|n| n.sib_idx + 1).unwrap_or(0)
    };
    if let Some(c) = nodes.get_mut(child) {
        c.parent = parent;
        c.prev_sib = prev;
        c.next_sib = NONE;
        c.sib_idx = sib_idx;
    }
    if prev == NONE {
        if let Some(p) = nodes.get_mut(parent) {
            p.first_child = child;
            p.last_child = child;
        }
    } else {
        if let Some(pr) = nodes.get_mut(prev) {
            pr.next_sib = child;
        }
        if let Some(p) = nodes.get_mut(parent) {
            p.last_child = child;
        }
    }
}

pub fn handle(op_id: u32, input: &JsonVal, out: &mut JsonWriter) -> Result<(), CapError> {
    if input.as_object().is_none() {
        return Err(CapError::invalid("input must be an object"));
    }

    let width = input.req_f64("width")?;
    let height = input.req_f64("height")?;
    if width <= 0.0 || height <= 0.0 {
        return Err(CapError::invalid("width and height must be positive"));
    }

    let mode = match input.opt_str("mode")? {
        Some("tree") => HierarchyMode::Tree,
        Some("cluster") => HierarchyMode::Cluster,
        Some("sunburst") => HierarchyMode::Sunburst,
        Some("pack") => HierarchyMode::Pack,
        Some(_) => return Err(CapError::invalid("invalid mode")),
        None => match op_id {
            0 => HierarchyMode::Tree,
            1 => HierarchyMode::Cluster,
            2 => HierarchyMode::Sunburst,
            3 => HierarchyMode::Pack,
            _ => return Err(CapError::invalid("invalid op_id")),
        },
    };

    let orientation = match input.opt_str("orientation")?.unwrap_or("horizontal") {
        "horizontal" => Orientation::Horizontal,
        "vertical" => Orientation::Vertical,
        "radial" => Orientation::Radial,
        _ => return Err(CapError::invalid("invalid orientation")),
    };

    let padding = input.opt_f64("padding")?.unwrap_or(0.0);
    let inner_radius = input.opt_f64("inner_radius")?.unwrap_or(0.0);
    if padding < 0.0 || inner_radius < 0.0 {
        return Err(CapError::invalid("padding/inner_radius must be >= 0"));
    }

    let items_json = if let Some(arr) = input.opt_array("items")? {
        arr
    } else if let Some(arr) = input.opt_array("nodes")? {
        arr
    } else {
        return Err(CapError::invalid("missing items array"));
    };

    if items_json.len() > MAX_NODES {
        return Err(CapError::budget("node count exceeds max_nodes (2000)"));
    }

    if items_json.is_empty() {
        out.begin_obj();
        out.field_arr("nodes");
        out.end_arr();
        if matches!(mode, HierarchyMode::Tree | HierarchyMode::Cluster) {
            out.field_arr("links");
            out.end_arr();
        }
        out.end_obj();
        return Ok(());
    }

    let mut nodes: Vec<Node<'_>> = Vec::with_capacity(items_json.len() + 1);
    let mut id_keys: Vec<&str> = Vec::with_capacity(items_json.len());

    for (idx, entry) in items_json.iter().enumerate() {
        if entry.as_object().is_none() {
            return Err(CapError::invalid("each node must be an object"));
        }
        let id = entry.req_str("id")?;
        let parent_id = entry.opt_str("parent_id")?.unwrap_or("");
        let raw_value = entry.opt_f64("value")?.unwrap_or(0.0);
        if raw_value < 0.0 {
            return Err(CapError::invalid("node value must be non-negative"));
        }
        id_keys.push(id);
        nodes.push(new_node(id, parent_id, raw_value, idx, false));
    }

    let id_to_idx = StrIndex::build(id_keys).map_err(|_| CapError::invalid("duplicate node id"))?;

    let real_n = nodes.len();
    let mut roots: Vec<usize> = Vec::new();
    for i in 0..real_n {
        let pid = nodes.get(i).map(|nd| nd.parent_id).unwrap_or("");
        if pid.is_empty() {
            roots.push(i);
        } else {
            let Some(pidx) = id_to_idx.get(pid) else {
                return Err(CapError::invalid("unknown parent_id"));
            };
            if pidx == i {
                return Err(CapError::invalid("hierarchy contains a cycle"));
            }
            link_child(&mut nodes, pidx, i);
        }
    }

    if roots.is_empty() {
        return Err(CapError::invalid("hierarchy contains a cycle"));
    }

    let root_idx = if roots.len() == 1 {
        u_at(&roots, 0)
    } else {
        let v_idx = nodes.len();
        nodes.push(new_node("", "", 0.0, v_idx, true));
        for &r in &roots {
            link_child(&mut nodes, v_idx, r);
        }
        v_idx
    };

    // Single iterative DFS from root_idx computes exact depths, enforces MAX_DEPTH,
    // builds postorder, and detects any cycle (unreachable nodes => postorder.len() < total_n).
    let total_n = nodes.len();
    let mut postorder = Vec::with_capacity(total_n);
    let mut stack: Vec<usize> = Vec::with_capacity(total_n * 2);
    stack.push(root_idx);
    while let Some(u) = stack.pop() {
        let (state, is_virt, depth, lc) = nodes
            .get(u)
            .map(|nd| (nd.aux_u, nd.is_virtual, nd.depth, nd.last_child))
            .unwrap_or((0, false, 0, NONE));
        if state != 0 {
            postorder.push(u);
        } else {
            if let Some(nd) = nodes.get_mut(u) {
                nd.aux_u = 1;
            }
            stack.push(u);
            let child_depth = if is_virt { 0 } else { depth + 1 };
            let mut c = lc;
            while c != NONE {
                if child_depth > MAX_DEPTH {
                    return Err(CapError::budget("hierarchy depth exceeds max_depth (16)"));
                }
                let prev_c = if let Some(cn) = nodes.get_mut(c) {
                    if cn.aux_u != 0 {
                        return Err(CapError::invalid("hierarchy contains a cycle"));
                    }
                    cn.depth = child_depth;
                    cn.prev_sib
                } else {
                    NONE
                };
                stack.push(c);
                c = prev_c;
            }
        }
    }
    if postorder.len() != total_n {
        return Err(CapError::invalid("hierarchy contains a cycle"));
    }

    for &u in &postorder {
        let fc = nodes.get(u).map(|n| n.first_child).unwrap_or(NONE);
        let (val, unit_w) = if fc == NONE {
            (nodes.get(u).map(|n| n.raw_value).unwrap_or(0.0), 1.0)
        } else {
            let mut sv = 0.0;
            let mut sw = 0.0;
            let mut c = fc;
            while c != NONE {
                if let Some(cn) = nodes.get(c) {
                    sv += cn.agg_value;
                    sw += cn.weight;
                    c = cn.next_sib;
                } else {
                    break;
                }
            }
            (sv, sw)
        };
        if !val.is_finite() {
            return Err(CapError::invalid("aggregated node value overflow"));
        }
        if let Some(nd) = nodes.get_mut(u) {
            nd.agg_value = val;
            nd.weight = unit_w;
        }
    }
    if nodes.get(root_idx).map(|n| n.agg_value).unwrap_or(0.0) > 0.0 {
        for nd in &mut nodes {
            nd.weight = nd.agg_value;
        }
    }

    match mode {
        HierarchyMode::Tree => layout_tree(
            &mut nodes,
            real_n,
            root_idx,
            &postorder,
            width,
            height,
            padding,
            orientation,
            out,
        ),
        HierarchyMode::Cluster => layout_cluster(
            &mut nodes,
            real_n,
            &postorder,
            width,
            height,
            padding,
            orientation,
            out,
        ),
        HierarchyMode::Sunburst => layout_sunburst(
            &mut nodes,
            real_n,
            root_idx,
            &postorder,
            width,
            height,
            padding,
            inner_radius,
            out,
        ),
        HierarchyMode::Pack => layout_pack(
            &mut nodes, real_n, root_idx, &postorder, width, height, padding, out,
        ),
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Mode 1: Reingold-Tilford Tidy Tree (Buchheim-Junger-Leipert O(N))
// ---------------------------------------------------------------------------

fn rt_next_left(nodes: &[Node<'_>], v: usize) -> usize {
    match nodes.get(v) {
        Some(n) if n.first_child != NONE => n.first_child,
        Some(n) => n.thread,
        None => NONE,
    }
}

fn rt_next_right(nodes: &[Node<'_>], v: usize) -> usize {
    match nodes.get(v) {
        Some(n) if n.last_child != NONE => n.last_child,
        Some(n) => n.thread,
        None => NONE,
    }
}

#[inline(never)]
fn rt_apportion(
    nodes: &mut [Node<'_>],
    v: usize,
    left_sib: usize,
    mut default_anc: usize,
) -> usize {
    let p_v = nodes.get(v).map(|n| n.parent).unwrap_or(NONE);
    let first_sib = nodes.get(p_v).map(|p| p.first_child).unwrap_or(NONE);
    if first_sib == NONE {
        return default_anc;
    }

    let mut vir = v;
    let mut vor = v;
    let mut vil = left_sib;
    let mut vol = first_sib;

    let mut sir = nodes.get(vir).map(|n| n.y).unwrap_or(0.0);
    let mut sor = nodes.get(vor).map(|n| n.y).unwrap_or(0.0);
    let mut sil = nodes.get(vil).map(|n| n.y).unwrap_or(0.0);
    let mut sol = nodes.get(vol).map(|n| n.y).unwrap_or(0.0);

    loop {
        let nl_r = rt_next_right(nodes, vil);
        let nr_l = rt_next_left(nodes, vir);
        if nl_r == NONE || nr_l == NONE {
            break;
        }
        vil = nl_r;
        vir = nr_l;
        let n_vol = rt_next_left(nodes, vol);
        if n_vol != NONE {
            vol = n_vol;
        }
        let n_vor = rt_next_right(nodes, vor);
        if n_vor != NONE {
            vor = n_vor;
        }
        if let Some(n) = nodes.get_mut(vor) {
            n.ancestor = v;
        }
        let (p_il, pre_il, cand_anc) = nodes
            .get(vil)
            .map(|n| (n.parent, n.x, n.ancestor))
            .unwrap_or((NONE, 0.0, default_anc));
        let (p_ir, pre_ir) = nodes
            .get(vir)
            .map(|n| (n.parent, n.x))
            .unwrap_or((NONE, 0.0));
        let sep = if p_il == p_ir { 1.0 } else { 1.5 };
        let shift = (pre_il + sil) - (pre_ir + sir) + sep;
        if shift > 0.0 {
            let p_anc = nodes.get(cand_anc).map(|n| n.parent).unwrap_or(NONE);
            let wl = if p_anc != NONE && p_anc == p_v {
                cand_anc
            } else {
                default_anc
            };
            let sl = nodes.get(wl).map(|n| n.sib_idx).unwrap_or(0);
            let sr = nodes.get(v).map(|n| n.sib_idx).unwrap_or(0);
            let subtrees = sr.saturating_sub(sl);
            if subtrees > 0 {
                let delta = shift / subtrees as f64;
                if let Some(n) = nodes.get_mut(v) {
                    n.a1 -= delta;
                    n.r += shift;
                }
                if let Some(n) = nodes.get_mut(wl) {
                    n.a1 += delta;
                }
            }
            if let Some(n) = nodes.get_mut(v) {
                n.x += shift;
                n.y += shift;
            }
            sir += shift;
            sor += shift;
        }
        sil += nodes.get(vil).map(|n| n.y).unwrap_or(0.0);
        sir += nodes.get(vir).map(|n| n.y).unwrap_or(0.0);
        sol += nodes.get(vol).map(|n| n.y).unwrap_or(0.0);
        sor += nodes.get(vor).map(|n| n.y).unwrap_or(0.0);
    }

    let nr_l = rt_next_right(nodes, vil);
    if nr_l != NONE
        && rt_next_right(nodes, vor) == NONE
        && let Some(n) = nodes.get_mut(vor)
    {
        n.thread = nr_l;
        n.y += sil - sor;
    }

    let nl_r = rt_next_left(nodes, vir);
    if nl_r != NONE && rt_next_left(nodes, vol) == NONE {
        if let Some(n) = nodes.get_mut(vol) {
            n.thread = nl_r;
            n.y += sir - sol;
        }
        default_anc = v;
    }

    default_anc
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn layout_tree(
    nodes: &mut [Node<'_>],
    real_n: usize,
    root_idx: usize,
    postorder: &[usize],
    width: f64,
    height: f64,
    padding: f64,
    orientation: Orientation,
    out: &mut JsonWriter,
) {
    for &v in postorder {
        let (fc, lc, left_sib) = nodes
            .get(v)
            .map(|n| (n.first_child, n.last_child, n.prev_sib))
            .unwrap_or((NONE, NONE, NONE));
        if fc == NONE {
            if left_sib != NONE {
                let lp = nodes.get(left_sib).map(|n| n.x).unwrap_or(0.0);
                if let Some(n) = nodes.get_mut(v) {
                    n.x = lp + 1.0;
                }
            }
        } else {
            let mut default_anc = fc;
            let mut w = nodes.get(fc).map(|n| n.next_sib).unwrap_or(NONE);
            while w != NONE {
                let prev_w = nodes.get(w).map(|n| n.prev_sib).unwrap_or(NONE);
                default_anc = rt_apportion(nodes, w, prev_w, default_anc);
                w = nodes.get(w).map(|n| n.next_sib).unwrap_or(NONE);
            }
            let mut shift = 0.0_f64;
            let mut change = 0.0_f64;
            let mut cur = lc;
            while cur != NONE {
                let prev_c = if let Some(wn) = nodes.get_mut(cur) {
                    wn.x += shift;
                    wn.y += shift;
                    change += wn.a1;
                    shift += wn.r + change;
                    wn.prev_sib
                } else {
                    NONE
                };
                cur = prev_c;
            }
            let midpoint = 0.5
                * (nodes.get(fc).map(|n| n.x).unwrap_or(0.0)
                    + nodes.get(lc).map(|n| n.x).unwrap_or(0.0));
            if left_sib != NONE {
                let prel = nodes.get(left_sib).map(|n| n.x).unwrap_or(0.0) + 1.0;
                if let Some(n) = nodes.get_mut(v) {
                    n.x = prel;
                    n.y = prel - midpoint;
                }
            } else if let Some(n) = nodes.get_mut(v) {
                n.x = midpoint;
            }
        }
    }

    for &u in postorder.iter().rev() {
        let pm = if u == root_idx {
            0.0
        } else {
            let p = nodes.get(u).map(|n| n.parent).unwrap_or(NONE);
            nodes.get(p).map(|pn| pn.a0).unwrap_or(0.0)
        };
        if let Some(n) = nodes.get_mut(u) {
            let mv = n.y;
            n.x += pm;
            n.y = n.depth as f64;
            n.a0 = pm + mv;
        }
    }

    emit_tree_or_cluster(nodes, real_n, width, height, padding, orientation, out);
}

// ---------------------------------------------------------------------------
// Mode 2: Leaf-Aligned Dendrogram (Cluster)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn layout_cluster(
    nodes: &mut [Node<'_>],
    real_n: usize,
    postorder: &[usize],
    width: f64,
    height: f64,
    padding: f64,
    orientation: Orientation,
    out: &mut JsonWriter,
) {
    let mut leaf_cursor = 0usize;
    for &u in postorder {
        let (fc, lc) = nodes
            .get(u)
            .map(|n| (n.first_child, n.last_child))
            .unwrap_or((NONE, NONE));
        if fc == NONE {
            if let Some(n) = nodes.get_mut(u) {
                n.x = leaf_cursor as f64;
                n.aux_u = 0;
            }
            leaf_cursor += 1;
        } else {
            let mid = 0.5
                * (nodes.get(fc).map(|n| n.x).unwrap_or(0.0)
                    + nodes.get(lc).map(|n| n.x).unwrap_or(0.0));
            let mut max_ch = 0usize;
            let mut c = fc;
            while c != NONE {
                if let Some(cn) = nodes.get(c) {
                    if cn.aux_u > max_ch {
                        max_ch = cn.aux_u;
                    }
                    c = cn.next_sib;
                } else {
                    break;
                }
            }
            if let Some(n) = nodes.get_mut(u) {
                n.x = mid;
                n.aux_u = max_ch + 1;
            }
        }
    }

    let max_h = nodes
        .iter()
        .take(real_n)
        .map(|n| n.aux_u)
        .max()
        .unwrap_or(0);
    for nd in nodes.iter_mut().take(real_n) {
        nd.y = max_h.saturating_sub(nd.aux_u) as f64;
    }

    emit_tree_or_cluster(nodes, real_n, width, height, padding, orientation, out);
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn emit_tree_or_cluster(
    nodes: &mut [Node<'_>],
    real_n: usize,
    width: f64,
    height: f64,
    padding: f64,
    orientation: Orientation,
    out: &mut JsonWriter,
) {
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for nd in nodes.iter().take(real_n) {
        min_x = min_x.min(nd.x);
        max_x = max_x.max(nd.x);
        min_y = min_y.min(nd.y);
        max_y = max_y.max(nd.y);
    }

    let pad_x = padding.min(width * 0.45);
    let pad_y = padding.min(height * 0.45);
    let usable_w = (width - 2.0 * pad_x).max(0.0);
    let usable_h = (height - 2.0 * pad_y).max(0.0);
    let cx = width * 0.5;
    let cy = height * 0.5;
    let max_r = (0.5 * width.min(height) - padding).max(0.0);

    let dx = max_x - min_x;
    let dy = max_y - min_y;

    for nd in nodes.iter_mut().take(real_n) {
        let nx = if dx > EPS { (nd.x - min_x) / dx } else { 0.5 };
        let ny = if dy > EPS { (nd.y - min_y) / dy } else { 0.5 };
        match orientation {
            Orientation::Horizontal => {
                nd.x = pad_x + ny * usable_w;
                nd.y = pad_y + nx * usable_h;
            }
            Orientation::Vertical => {
                nd.x = pad_x + nx * usable_w;
                nd.y = pad_y + ny * usable_h;
            }
            Orientation::Radial => {
                let a = ((nd.x - min_x) / (dx + 1.0)) * TWO_PI;
                let r = if dy > EPS { ny * max_r } else { 0.0 };
                nd.a0 = a;
                nd.r = r;
                let (px, py) = polar(cx, cy, r, a);
                nd.x = px;
                nd.y = py;
            }
        }
    }

    out.begin_obj();
    out.field_arr("nodes");
    for nd in nodes.iter().take(real_n) {
        out.begin_obj();
        write_node_common(out, nd);
        out.field_num("x", nd.x);
        out.field_num("y", nd.y);
        out.end_obj();
    }
    out.end_arr();

    out.field_arr("links");
    let mut path_buf = String::with_capacity(80);
    for nd in nodes.iter().take(real_n) {
        let Some(pnd) = nodes.get(nd.parent) else {
            continue;
        };
        if pnd.is_virtual {
            continue;
        }
        let (c1x, c1y, c2x, c2y) = match orientation {
            Orientation::Horizontal => {
                let mx = 0.5 * (pnd.x + nd.x);
                (mx, pnd.y, mx, nd.y)
            }
            Orientation::Vertical => {
                let my = 0.5 * (pnd.y + nd.y);
                (pnd.x, my, nd.x, my)
            }
            Orientation::Radial => {
                let rm = 0.5 * (pnd.r + nd.r);
                let (p1x, p1y) = polar(cx, cy, rm, pnd.a0);
                let (p2x, p2y) = polar(cx, cy, rm, nd.a0);
                (p1x, p1y, p2x, p2y)
            }
        };

        path_buf.clear();
        push_xy(&mut path_buf, "M ", pnd.x, pnd.y);
        push_xy(&mut path_buf, " C ", c1x, c1y);
        push_xy(&mut path_buf, " ", c2x, c2y);
        push_xy(&mut path_buf, " ", nd.x, nd.y);

        out.begin_obj();
        out.field_str("source", pnd.id);
        out.field_str("target", nd.id);
        out.field_str("path_d", &path_buf);
        out.end_obj();
    }
    out.end_arr();
    out.end_obj();
}

// ---------------------------------------------------------------------------
// Mode 3: Radial Partition (Sunburst)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn layout_sunburst(
    nodes: &mut [Node<'_>],
    real_n: usize,
    root_idx: usize,
    postorder: &[usize],
    width: f64,
    height: f64,
    padding: f64,
    inner_radius: f64,
    out: &mut JsonWriter,
) {
    if let Some(root) = nodes.get_mut(root_idx) {
        root.a0 = 0.0;
        root.a1 = TWO_PI;
    }

    for &u in postorder.iter().rev() {
        let (start, span, fc) = nodes
            .get(u)
            .map(|n| (n.a0, n.a1 - n.a0, n.first_child))
            .unwrap_or((0.0, 0.0, NONE));
        if fc == NONE {
            continue;
        }
        let mut child_sum = 0.0;
        let mut c = fc;
        while c != NONE {
            if let Some(cn) = nodes.get(c) {
                child_sum += cn.weight;
                c = cn.next_sib;
            } else {
                break;
            }
        }
        let mut cursor = start;
        let mut c = fc;
        while c != NONE {
            let next_c = if let Some(cn) = nodes.get_mut(c) {
                let next = cursor
                    + if child_sum > 0.0 {
                        span * (cn.weight / child_sum)
                    } else {
                        0.0
                    };
                cn.a0 = cursor;
                cn.a1 = next;
                cursor = next;
                cn.next_sib
            } else {
                NONE
            };
            c = next_c;
        }
    }

    let max_depth = nodes
        .iter()
        .take(real_n)
        .map(|nd| nd.depth)
        .max()
        .unwrap_or(0);
    let cx = width * 0.5;
    let cy = height * 0.5;
    let outer_r = (0.5 * width.min(height) - padding).max(0.0);
    let base_r = inner_radius.min(outer_r);
    let ring_w = (outer_r - base_r) / (max_depth + 1) as f64;

    out.begin_obj();
    out.field_arr("nodes");
    let mut arc_buf = String::with_capacity(128);
    for nd in nodes.iter().take(real_n) {
        let r0 = base_r + nd.depth as f64 * ring_w;
        let r1 = r0 + ring_w;
        let mid_a = 0.5 * (nd.a0 + nd.a1);
        let (lx, ly) = polar(cx, cy, 0.5 * (r0 + r1), mid_a);

        arc_buf.clear();
        write_annular_arc(&mut arc_buf, cx, cy, r0, r1, nd.a0, nd.a1);

        out.begin_obj();
        write_node_common(out, nd);
        out.field_num("x0", nd.a0);
        out.field_num("x1", nd.a1);
        out.field_num("y0", r0);
        out.field_num("y1", r1);
        out.field_str("arc_d", &arc_buf);
        out.field_num("label_x", lx);
        out.field_num("label_y", ly);
        out.field_num("angle_deg", mid_a * (180.0 / PI));
        out.end_obj();
    }
    out.end_arr();
    out.end_obj();
}

#[inline(never)]
fn push_full_circle(out: &mut String, cx: f64, cy: f64, r: f64, a0: f64, cw: bool) {
    let (x0, y0) = polar(cx, cy, r, a0);
    let (xm, ym) = polar(cx, cy, r, a0 + PI);
    push_xy(out, if out.is_empty() { "M " } else { " M " }, x0, y0);
    push_arc_cmd(out, r, false, cw, xm, ym);
    push_arc_cmd(out, r, false, cw, x0, y0);
    out.push_str(" Z");
}

#[inline(never)]
fn write_annular_arc(
    out: &mut String,
    cx: f64,
    cy: f64,
    r0: f64,
    r1: f64,
    start_a: f64,
    end_a: f64,
) {
    let sweep = end_a - start_a;
    if sweep <= 1e-6 || r1 <= 1e-6 || r1 <= r0 + 1e-6 {
        return;
    }
    if sweep >= TWO_PI - 1e-5 {
        push_full_circle(out, cx, cy, r1, start_a, true);
        if r0 > 1e-6 {
            push_full_circle(out, cx, cy, r0, start_a, false);
        }
        return;
    }

    let large = sweep > PI;
    let (ox0, oy0) = polar(cx, cy, r1, start_a);
    let (ox1, oy1) = polar(cx, cy, r1, end_a);
    push_xy(out, "M ", ox0, oy0);
    push_arc_cmd(out, r1, large, true, ox1, oy1);
    if r0 > 1e-6 {
        let (ix1, iy1) = polar(cx, cy, r0, end_a);
        let (ix0, iy0) = polar(cx, cy, r0, start_a);
        push_xy(out, " L ", ix1, iy1);
        push_arc_cmd(out, r0, large, false, ix0, iy0);
    } else {
        push_xy(out, " L ", cx, cy);
    }
    out.push_str(" Z");
}

// ---------------------------------------------------------------------------
// Mode 4: Front-Chain Circle Packing (Wang et al. / Bostock)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn layout_pack(
    nodes: &mut [Node<'_>],
    real_n: usize,
    root_idx: usize,
    postorder: &[usize],
    width: f64,
    height: f64,
    padding: f64,
    out: &mut JsonWriter,
) {
    let mut order: Vec<usize> = Vec::new();
    for &u in postorder {
        let fc = nodes.get(u).map(|n| n.first_child).unwrap_or(NONE);
        if fc == NONE {
            if let Some(nd) = nodes.get_mut(u) {
                nd.x = 0.0;
                nd.y = 0.0;
                nd.r = nd.weight.max(0.0).sqrt();
            }
        } else {
            order.clear();
            let mut c = fc;
            while c != NONE {
                order.push(c);
                c = nodes.get(c).map(|n| n.next_sib).unwrap_or(NONE);
            }
            stable_sort_by(&mut order, |&a, &b| {
                let ra = nodes.get(a).map(|n| n.r).unwrap_or(0.0);
                let rb = nodes.get(b).map(|n| n.r).unwrap_or(0.0);
                cmp_f64(rb, ra).then_with(|| a.cmp(&b))
            });
            let enc = pack_siblings(nodes, &order);
            for &ch in &order {
                if let Some(cn) = nodes.get_mut(ch) {
                    cn.x -= enc.x;
                    cn.y -= enc.y;
                }
            }
            if let Some(nd) = nodes.get_mut(u) {
                nd.x = 0.0;
                nd.y = 0.0;
                nd.r = enc.r;
            }
        }
    }

    let root_r = nodes.get(root_idx).map(|n| n.r).unwrap_or(0.0);
    let target_r = (0.5 * width.min(height) - padding).max(0.0);
    let scale = if root_r > 0.0 && root_r.is_finite() {
        let s = target_r / root_r;
        if s.is_finite() { s } else { 0.0 }
    } else {
        0.0
    };

    if let Some(root) = nodes.get_mut(root_idx) {
        root.x = width * 0.5;
        root.y = height * 0.5;
        root.r = root_r * scale;
    }
    for &u in postorder.iter().rev() {
        if u == root_idx {
            continue;
        }
        let p = nodes.get(u).map(|n| n.parent).unwrap_or(NONE);
        let (px, py) = nodes.get(p).map(|pn| (pn.x, pn.y)).unwrap_or((0.0, 0.0));
        if let Some(nd) = nodes.get_mut(u) {
            nd.x = px + nd.x * scale;
            nd.y = py + nd.y * scale;
            nd.r = (nd.r * scale).max(0.0);
        }
    }

    out.begin_obj();
    out.field_arr("nodes");
    for nd in nodes.iter().take(real_n) {
        out.begin_obj();
        write_node_common(out, nd);
        out.field_num("cx", nd.x);
        out.field_num("cy", nd.y);
        out.field_num("r", nd.r);
        out.end_obj();
    }
    out.end_arr();
    out.end_obj();
}

#[inline(never)]
fn circle_of(nodes: &[Node<'_>], order: &[usize], pos: usize) -> Circle {
    nodes
        .get(u_at(order, pos))
        .map(|n| Circle {
            x: n.x,
            y: n.y,
            r: n.r,
        })
        .unwrap_or_default()
}

#[inline(never)]
fn set_pos(nodes: &mut [Node<'_>], order: &[usize], pos: usize, x: f64, y: f64) {
    if let Some(n) = nodes.get_mut(u_at(order, pos)) {
        n.x = x;
        n.y = y;
    }
}

#[inline(never)]
fn pack_siblings(nodes: &mut [Node<'_>], order: &[usize]) -> Circle {
    let n = order.len();
    if n == 0 {
        return Circle::default();
    }
    let max_r = circle_of(nodes, order, 0).r;
    if !max_r.is_finite() || max_r <= 0.0 {
        for pos in 0..n {
            set_pos(nodes, order, pos, 0.0, 0.0);
        }
        return Circle::default();
    }
    if n == 1 {
        set_pos(nodes, order, 0, 0.0, 0.0);
        return circle_of(nodes, order, 0);
    }

    for &u in order {
        if let Some(nd) = nodes.get_mut(u) {
            nd.r /= max_r;
        }
    }

    let r0 = circle_of(nodes, order, 0).r;
    let r1 = circle_of(nodes, order, 1).r;
    set_pos(nodes, order, 0, -r1, 0.0);
    set_pos(nodes, order, 1, r0, 0.0);
    let enc = if n == 2 {
        Circle {
            x: 0.0,
            y: 0.0,
            r: r0 + r1,
        }
    } else {
        let c0 = circle_of(nodes, order, 0);
        let c1 = circle_of(nodes, order, 1);
        let mut c2 = circle_of(nodes, order, 2);
        place_tangent(c1, c0, &mut c2);
        set_pos(nodes, order, 2, c2.x, c2.y);

        let set_chain = |nodes: &mut [Node<'_>], from: usize, to: usize| {
            if let Some(nf) = nodes.get_mut(u_at(order, from)) {
                nf.thread = to;
            }
            if let Some(nt) = nodes.get_mut(u_at(order, to)) {
                nt.ancestor = from;
            }
        };
        let next_of = |nodes: &[Node<'_>], pos: usize| -> usize {
            nodes.get(u_at(order, pos)).map(|n| n.thread).unwrap_or(0)
        };
        let prev_of = |nodes: &[Node<'_>], pos: usize| -> usize {
            nodes.get(u_at(order, pos)).map(|n| n.ancestor).unwrap_or(0)
        };

        set_chain(nodes, 0, 2);
        set_chain(nodes, 2, 1);
        set_chain(nodes, 1, 0);

        let mut a = 0usize;
        let mut b = 2usize;

        let mut i = 3usize;
        let mut guard = 0usize;
        let max_guard = n * 8 + 32;
        while i < n && guard < max_guard {
            guard += 1;
            let ca = circle_of(nodes, order, a);
            let cb = circle_of(nodes, order, b);
            let mut ci = circle_of(nodes, order, i);
            place_tangent(cb, ca, &mut ci);
            set_pos(nodes, order, i, ci.x, ci.y);

            let mut j = next_of(nodes, b);
            let mut k = prev_of(nodes, a);
            let mut sj = cb.r;
            let mut sk = ca.r;
            let mut hit = 0u8;

            let mut scan_steps = 0usize;
            while scan_steps <= n {
                scan_steps += 1;
                if sj <= sk {
                    let cj = circle_of(nodes, order, j);
                    if circles_intersect(cj, ci) {
                        hit = 1;
                        break;
                    }
                    sj += cj.r;
                    j = next_of(nodes, j);
                } else {
                    let ck = circle_of(nodes, order, k);
                    if circles_intersect(ck, ci) {
                        hit = 2;
                        break;
                    }
                    sk += ck.r;
                    k = prev_of(nodes, k);
                }
                if j == next_of(nodes, k) {
                    break;
                }
            }

            if hit == 1 {
                set_chain(nodes, a, j);
                b = j;
                continue;
            }
            if hit == 2 {
                set_chain(nodes, k, b);
                a = k;
                continue;
            }

            set_chain(nodes, a, i);
            set_chain(nodes, i, b);

            let mut best_a = a;
            let mut best_score = pair_score(nodes, order, a, next_of(nodes, a));
            let mut cur = next_of(nodes, a);
            let mut walk_steps = 0usize;
            while cur != a && walk_steps <= n {
                walk_steps += 1;
                let nxt = next_of(nodes, cur);
                let sc = pair_score(nodes, order, cur, nxt);
                if sc < best_score {
                    best_score = sc;
                    best_a = cur;
                }
                cur = nxt;
            }
            a = best_a;
            b = next_of(nodes, a);
            i += 1;
        }

        enclose_circles(nodes, order)
    };

    for &u in order {
        if let Some(nd) = nodes.get_mut(u) {
            nd.x *= max_r;
            nd.y *= max_r;
            nd.r *= max_r;
        }
    }
    Circle {
        x: enc.x * max_r,
        y: enc.y * max_r,
        r: enc.r * max_r,
    }
}

#[inline(never)]
fn place_tangent(b: Circle, a: Circle, c: &mut Circle) {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let d2 = dx * dx + dy * dy;
    if d2 > EPS {
        let a2 = (a.r + c.r) * (a.r + c.r);
        let b2 = (b.r + c.r) * (b.r + c.r);
        if a2 > b2 {
            let x = (d2 + b2 - a2) / (2.0 * d2);
            let y = (b2 / d2 - x * x).max(0.0).sqrt();
            c.x = b.x - x * dx - y * dy;
            c.y = b.y - x * dy + y * dx;
        } else {
            let x = (d2 + a2 - b2) / (2.0 * d2);
            let y = (a2 / d2 - x * x).max(0.0).sqrt();
            c.x = a.x + x * dx - y * dy;
            c.y = a.y + x * dy + y * dx;
        }
    } else {
        c.x = a.x + c.r;
        c.y = a.y;
    }
}

fn circles_intersect(a: Circle, b: Circle) -> bool {
    let dr = a.r + b.r - 1e-6;
    if dr <= 0.0 {
        return false;
    }
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    dr * dr > dx * dx + dy * dy
}

fn pair_score(nodes: &[Node<'_>], order: &[usize], i: usize, j: usize) -> f64 {
    let a = circle_of(nodes, order, i);
    let b = circle_of(nodes, order, j);
    let ab = a.r + b.r;
    if ab <= EPS {
        return a.x * a.x + a.y * a.y;
    }
    let dx = (a.x * b.r + b.x * a.r) / ab;
    let dy = (a.y * b.r + b.y * a.r) / ab;
    dx * dx + dy * dy
}

fn max_enclosing_r(nodes: &[Node<'_>], order: &[usize], x: f64, y: f64) -> (f64, f64, f64) {
    let mut best_d = 0.0_f64;
    let mut fx = x;
    let mut fy = y;
    for pos in 0..order.len() {
        let c = circle_of(nodes, order, pos);
        let dx = c.x - x;
        let dy = c.y - y;
        let dist = (dx * dx + dy * dy).sqrt();
        let reach = dist + c.r;
        if reach > best_d {
            best_d = reach;
            if dist > EPS {
                fx = dx / dist;
                fy = dy / dist;
            } else {
                fx = 0.0;
                fy = 0.0;
            }
        }
    }
    (best_d, fx, fy)
}

#[inline(never)]
fn enclose_circles(nodes: &[Node<'_>], order: &[usize]) -> Circle {
    if order.is_empty() {
        return Circle::default();
    }
    let mut cx = 0.0_f64;
    let mut cy = 0.0_f64;
    let (mut best_r, mut dir_x, mut dir_y) = max_enclosing_r(nodes, order, cx, cy);
    let mut best_x = cx;
    let mut best_y = cy;
    let mut step = best_r * 0.5;

    for _ in 0..48 {
        if step <= EPS {
            break;
        }
        cx += dir_x * step;
        cy += dir_y * step;
        let (r, nx, ny) = max_enclosing_r(nodes, order, cx, cy);
        dir_x = nx;
        dir_y = ny;
        if r < best_r {
            best_r = r;
            best_x = cx;
            best_y = cy;
        }
        step *= 0.82;
    }

    Circle {
        x: best_x,
        y: best_y,
        r: best_r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_pack_nodes(radii: &[f64]) -> Vec<Node<'static>> {
        radii
            .iter()
            .map(|&r| Node {
                id: "",
                parent_id: "",
                parent: NONE,
                first_child: NONE,
                last_child: NONE,
                prev_sib: NONE,
                next_sib: NONE,
                raw_value: r * r,
                agg_value: r * r,
                weight: r * r,
                depth: 1,
                is_virtual: false,
                x: 0.0,
                y: 0.0,
                r,
                a0: 0.0,
                a1: 0.0,
                thread: 0,
                ancestor: 0,
                sib_idx: 0,
                aux_u: 0,
            })
            .collect()
    }

    #[test]
    fn pack_siblings_equal_and_varied_non_overlapping_and_enclosed() {
        // 16 equal-radius siblings
        let equal_radii = vec![10.0_f64; 16];
        // 15 varied-radius siblings (sorted descending like layout_pack)
        let varied_radii = vec![
            25.0, 20.0, 18.0, 15.0, 13.0, 12.0, 10.0, 9.0, 8.0, 7.0, 6.0, 5.0, 4.0, 3.0, 2.0,
        ];

        for (label, radii) in [("equal", equal_radii), ("varied", varied_radii)] {
            let mut nodes = make_pack_nodes(&radii);
            let order: Vec<usize> = (0..nodes.len()).collect();
            let enc = pack_siblings(&mut nodes, &order);
            assert!(enc.r.is_finite() && enc.r > 0.0, "{label}: bad enc.r");

            for (i, ci) in nodes.iter().enumerate() {
                let d_enc = ((ci.x - enc.x).powi(2) + (ci.y - enc.y).powi(2)).sqrt();
                assert!(
                    d_enc + ci.r <= enc.r + 1e-6,
                    "{label}: circle {i} exceeds parent radius: {d_enc} + {} > {}",
                    ci.r,
                    enc.r
                );
                for (j, cj) in nodes.iter().enumerate().skip(i + 1) {
                    let dist = ((ci.x - cj.x).powi(2) + (ci.y - cj.y).powi(2)).sqrt();
                    assert!(
                        dist + 1e-6 >= ci.r + cj.r,
                        "{label}: circles {i} and {j} overlap: dist={dist} < r_i+r_j={}",
                        ci.r + cj.r
                    );
                }
            }
        }
    }

    #[test]
    fn pack_siblings_extreme_scales_full_precision_non_overlapping() {
        let cases = [
            ("tiny_1e-10", 1e-10_f64, 4usize),
            ("tiny_1e-20", 1e-20_f64, 4usize),
            ("large_1e22", 1e22_f64, 8usize),
            ("huge_5e307", 5e307_f64, 3usize),
        ];
        let target_r = 290.0_f64;

        for (label, value, count) in cases {
            let radii = vec![value.sqrt(); count];
            let mut nodes = make_pack_nodes(&radii);
            let order: Vec<usize> = (0..nodes.len()).collect();
            let enc = pack_siblings(&mut nodes, &order);
            assert!(
                enc.r.is_finite() && enc.r > 0.0,
                "{label}: bad enc.r={}",
                enc.r
            );

            let scale = target_r / enc.r;
            assert!(
                scale.is_finite() && scale > 0.0,
                "{label}: bad scale={scale}"
            );

            for (i, ci) in nodes.iter().enumerate() {
                let xi = (ci.x - enc.x) * scale;
                let yi = (ci.y - enc.y) * scale;
                let ri = ci.r * scale;
                assert!(
                    xi.is_finite() && yi.is_finite() && ri.is_finite() && ri > 0.0,
                    "{label}: circle {i} non-finite or collapsed"
                );
                let d_enc = (xi * xi + yi * yi).sqrt();
                assert!(
                    d_enc + ri <= target_r + 1e-4,
                    "{label}: circle {i} exceeds target_r: {} > {target_r}",
                    d_enc + ri
                );
                for (j, cj) in nodes.iter().enumerate().skip(i + 1) {
                    let xj = (cj.x - enc.x) * scale;
                    let yj = (cj.y - enc.y) * scale;
                    let rj = cj.r * scale;
                    let dist = ((xi - xj).powi(2) + (yi - yj).powi(2)).sqrt();
                    assert!(
                        dist + 1e-4 >= ri + rj,
                        "{label}: circles {i} and {j} overlap: dist={dist} < {}",
                        ri + rj
                    );
                }
            }
        }
    }
}
