//! Deterministic Barnes-Hut (theta = 0.9) Velocity-Verlet force layout engine.

use std::cmp::Ordering;
use std::f64::consts::PI;

use layout_cap_abi::{CapError, JsonVal, JsonWriter, StrIndex, fmt_num, stable_sort_by};

pub const MAX_NODES: usize = 2_000;
pub const MAX_LINKS: usize = 8_000;
pub const MAX_ITERATIONS: usize = 300;

const BARNES_HUT_THETA: f64 = 0.9;
const BARNES_HUT_THETA2: f64 = BARNES_HUT_THETA * BARNES_HUT_THETA;
const MAX_QUAD_DEPTH: usize = 24;
const VELOCITY_DECAY: f64 = 0.6;
const MAX_COLLISION_CHECKS_PER_NODE: usize = 64;

struct RawLink {
    source: usize,
    target: usize,
    weight: f64,
}

#[derive(Clone, Copy)]
struct QuadNode {
    x0: f64,
    y0: f64,
    size: f64,
    cx: f64,
    cy: f64,
    mass: f64,
    /// `-1` = empty leaf, `>= 0` = single body index, `-2` = internal or multi-body leaf.
    body: i32,
    /// Child indices in `arena` (`0` means absent since root is at index `0`).
    children: [u32; 4],
}

impl QuadNode {
    fn empty(x0: f64, y0: f64, size: f64) -> Self {
        Self {
            x0,
            y0,
            size,
            cx: 0.0,
            cy: 0.0,
            mass: 0.0,
            body: -1,
            children: [0; 4],
        }
    }

    fn has_children(&self) -> bool {
        self.children != [0; 4]
    }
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
fn f_add(s: &mut [f64], i: usize, dv: f64) {
    if let Some(slot) = s.get_mut(i) {
        *slot += dv;
    }
}

#[inline(always)]
fn b_at(s: &[bool], i: usize) -> bool {
    s.get(i).copied().unwrap_or(false)
}

#[inline(always)]
fn u_at(s: &[usize], i: usize) -> usize {
    s.get(i).copied().unwrap_or(0)
}

pub fn handle(_op_id: u32, input: &JsonVal, out: &mut JsonWriter) -> Result<(), CapError> {
    if input.as_object().is_none() {
        return Err(CapError::invalid("force input must be an object"));
    }

    let width = input.req_f64("width")?;
    let height = input.req_f64("height")?;
    if width <= 0.0 || height <= 0.0 {
        return Err(CapError::invalid("width and height must be positive"));
    }

    let charge = input.opt_f64("charge")?.unwrap_or(-30.0);
    let link_distance = input.opt_f64("link_distance")?.unwrap_or(30.0);
    let gravity = input.opt_f64("gravity")?.unwrap_or(0.1);
    let collision_pad = input.opt_f64("collision_pad")?.unwrap_or(2.0);
    if link_distance < 0.0 || gravity < 0.0 || collision_pad < 0.0 {
        return Err(CapError::invalid("force parameters must be non-negative"));
    }

    let iterations_raw = input.opt_i64("iterations")?.unwrap_or(150);
    if iterations_raw < 0 {
        return Err(CapError::invalid("iterations must be non-negative"));
    }
    let iterations = iterations_raw as usize;
    if iterations > MAX_ITERATIONS {
        return Err(CapError::budget("iterations exceeds max_iterations (300)"));
    }

    let nodes_json = input.req_array("nodes")?;
    if nodes_json.len() > MAX_NODES {
        return Err(CapError::budget("node count exceeds max_nodes (2000)"));
    }
    let links_json = input.req_array("links")?;
    if links_json.len() > MAX_LINKS {
        return Err(CapError::budget("link count exceeds max_links (8000)"));
    }

    let n = nodes_json.len();
    let mut ids: Vec<&str> = Vec::with_capacity(n);
    let mut x = vec![0.0_f64; n];
    let mut y = vec![0.0_f64; n];
    let mut vx = vec![0.0_f64; n];
    let mut vy = vec![0.0_f64; n];
    let mut radius = vec![5.0_f64; n];
    let mut fixed = vec![false; n];

    let golden_angle = PI * (3.0 - 5.0_f64.sqrt());
    let center_x = width * 0.5;
    let center_y = height * 0.5;

    for (i, item) in nodes_json.iter().enumerate() {
        if item.as_object().is_none() {
            return Err(CapError::invalid("each node must be an object"));
        }
        let id = item.req_str("id")?;
        let r = item.opt_f64("radius")?.unwrap_or(5.0);
        if r < 0.0 {
            return Err(CapError::invalid("node radius must be non-negative"));
        }
        let is_fixed = item.opt_bool("fixed")?.unwrap_or(false);
        let opt_x = item.opt_f64("x")?;
        let opt_y = item.opt_f64("y")?;

        let seed_r = 10.0 * ((i as f64) + 0.5).sqrt();
        let seed_theta = (i as f64) * golden_angle;
        let (sin_t, cos_t) = sin_cos_pure(seed_theta);
        f_set(&mut x, i, opt_x.unwrap_or(center_x + seed_r * cos_t));
        f_set(&mut y, i, opt_y.unwrap_or(center_y + seed_r * sin_t));
        f_set(&mut radius, i, r);
        if let Some(slot) = fixed.get_mut(i) {
            *slot = is_fixed;
        }
        ids.push(id);
    }
    let id_to_idx =
        StrIndex::build(ids.clone()).map_err(|_| CapError::invalid("duplicate node id"))?;

    let mut links: Vec<RawLink> = Vec::with_capacity(links_json.len());
    let mut degree = vec![0usize; n];
    for item in links_json {
        if item.as_object().is_none() {
            return Err(CapError::invalid("each link must be an object"));
        }
        let src_id = item.req_str("source")?;
        let tgt_id = item.req_str("target")?;
        let weight = item.opt_f64("weight")?.unwrap_or(1.0);
        if weight < 0.0 {
            return Err(CapError::invalid("link weight must be non-negative"));
        }
        let Some(source) = id_to_idx.get(src_id) else {
            return Err(CapError::invalid("unknown source node id"));
        };
        let Some(target) = id_to_idx.get(tgt_id) else {
            return Err(CapError::invalid("unknown target node id"));
        };
        if let Some(d) = degree.get_mut(source) {
            *d += 1;
        }
        if let Some(d) = degree.get_mut(target) {
            *d += 1;
        }
        links.push(RawLink {
            source,
            target,
            weight,
        });
    }

    if n == 0 {
        let mut vb = String::with_capacity(32);
        vb.push_str("0 0 ");
        fmt_num(&mut vb, width);
        vb.push(' ');
        fmt_num(&mut vb, height);

        out.begin_obj();
        out.field_arr("nodes");
        out.end_arr();
        out.field_obj("bounds");
        out.field_num("min_x", 0.0);
        out.field_num("min_y", 0.0);
        out.field_num("max_x", width);
        out.field_num("max_y", height);
        out.end_obj();
        out.field_str("view_box", &vb);
        out.end_obj();
        return Ok(());
    }

    let mut alpha = 1.0_f64;
    let alpha_decay = if iterations > 0 {
        1.0 - exp_neg_pure(6.907_755_278_982_137 / (iterations as f64))
    } else {
        0.0
    };

    let mut arena: Vec<QuadNode> = Vec::with_capacity(n.saturating_mul(2).max(16));
    let mut traversal_stack: Vec<usize> = Vec::with_capacity(64);
    let mut order: Vec<usize> = (0..n).collect();
    let max_step = width.max(height).max(100.0) * 4.0;

    for _step in 0..iterations {
        alpha += (0.0 - alpha) * alpha_decay;

        if n > 1 && charge != 0.0 {
            build_quadtree(&x, &y, &mut arena);
            apply_barnes_hut(
                &arena,
                &x,
                &y,
                &fixed,
                &mut vx,
                &mut vy,
                charge * alpha,
                &mut traversal_stack,
            );
        }

        for (li, link) in links.iter().enumerate() {
            if link.source == link.target || link.weight == 0.0 {
                continue;
            }
            let u = link.source;
            let v = link.target;
            let mut dx = (f_at(&x, v) + f_at(&vx, v)) - (f_at(&x, u) + f_at(&vx, u));
            let mut dy = (f_at(&y, v) + f_at(&vy, v)) - (f_at(&y, u) + f_at(&vy, u));
            let mut dist = (dx * dx + dy * dy).sqrt();
            if dist < 1e-6 {
                let (jx, jy) = deterministic_jiggle(u, v.wrapping_add(li));
                dx = jx;
                dy = jy;
                dist = (dx * dx + dy * dy).sqrt().max(1e-6);
            }
            let du = u_at(&degree, u);
            let dv = u_at(&degree, v);
            let min_deg = du.min(dv).max(1) as f64;
            let strength = link.weight.min(10.0) / min_deg;
            let pull = ((dist - link_distance) / dist) * alpha * strength;
            let fx = dx * pull;
            let fy = dy * pull;

            let deg_sum = (du + dv).max(1) as f64;
            let bias = (du as f64) / deg_sum;
            if !b_at(&fixed, v) {
                f_add(&mut vx, v, -fx * bias);
                f_add(&mut vy, v, -fy * bias);
            }
            if !b_at(&fixed, u) {
                f_add(&mut vx, u, fx * (1.0 - bias));
                f_add(&mut vy, u, fy * (1.0 - bias));
            }
        }

        if gravity > 0.0 {
            let g = gravity * alpha;
            for i in 0..n {
                if !b_at(&fixed, i) {
                    f_add(&mut vx, i, (center_x - f_at(&x, i)) * g);
                    f_add(&mut vy, i, (center_y - f_at(&y, i)) * g);
                }
            }
        }

        for i in 0..n {
            if b_at(&fixed, i) {
                f_set(&mut vx, i, 0.0);
                f_set(&mut vy, i, 0.0);
            } else {
                let nvx = sanitize_vel(f_at(&vx, i) * VELOCITY_DECAY, max_step);
                let nvy = sanitize_vel(f_at(&vy, i) * VELOCITY_DECAY, max_step);
                f_set(&mut vx, i, nvx);
                f_set(&mut vy, i, nvy);
                f_add(&mut x, i, nvx);
                f_add(&mut y, i, nvy);
            }
        }

        if n > 1 {
            resolve_collisions(&mut order, &mut x, &mut y, &radius, &fixed, collision_pad);
        }
    }

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for i in 0..n {
        let r = f_at(&radius, i);
        let xi = f_at(&x, i);
        let yi = f_at(&y, i);
        min_x = min_x.min(xi - r);
        min_y = min_y.min(yi - r);
        max_x = max_x.max(xi + r);
        max_y = max_y.max(yi + r);
    }
    if !min_x.is_finite() || !max_x.is_finite() {
        min_x = 0.0;
        max_x = width;
    }
    if !min_y.is_finite() || !max_y.is_finite() {
        min_y = 0.0;
        max_y = height;
    }
    if max_x <= min_x {
        min_x -= 1.0;
        max_x += 1.0;
    }
    if max_y <= min_y {
        min_y -= 1.0;
        max_y += 1.0;
    }

    let mut view_box = String::with_capacity(48);
    fmt_num(&mut view_box, min_x);
    view_box.push(' ');
    fmt_num(&mut view_box, min_y);
    view_box.push(' ');
    fmt_num(&mut view_box, (max_x - min_x).max(0.01));
    view_box.push(' ');
    fmt_num(&mut view_box, (max_y - min_y).max(0.01));

    out.begin_obj();
    out.field_arr("nodes");
    for (i, &id) in ids.iter().enumerate() {
        out.begin_obj();
        out.field_str("id", id);
        out.field_num("x", f_at(&x, i));
        out.field_num("y", f_at(&y, i));
        out.end_obj();
    }
    out.end_arr();

    out.field_obj("bounds");
    out.field_num("min_x", min_x);
    out.field_num("min_y", min_y);
    out.field_num("max_x", max_x);
    out.field_num("max_y", max_y);
    out.end_obj();

    out.field_str("view_box", &view_box);
    out.end_obj();
    Ok(())
}

// Avoid `f64::clamp`, whose panic formatting pulls ~22 KB of `flt2dec` into WASM.
#[allow(clippy::manual_clamp)]
fn sanitize_vel(v: f64, limit: f64) -> f64 {
    if !v.is_finite() {
        0.0
    } else {
        v.max(-limit).min(limit)
    }
}

fn deterministic_jiggle(a: usize, b: usize) -> (f64, f64) {
    let seed = (a.wrapping_mul(2_654_435_761) ^ b.wrapping_mul(2_246_822_519)) as f64;
    let angle = seed * 0.618_033_988_749_895;
    let (s, c) = sin_cos_pure(angle);
    (c * 1e-3, s * 1e-3)
}

fn exp_neg_pure(x: f64) -> f64 {
    if x <= 0.0 {
        return 1.0;
    }
    let mut t = -x;
    let mut halvings = 0u32;
    while t.abs() > 0.25 && halvings < 16 {
        t *= 0.5;
        halvings += 1;
    }
    let mut term = 1.0;
    let mut sum = 1.0;
    for k in 1..=10 {
        term *= t / (k as f64);
        sum += term;
    }
    for _ in 0..halvings {
        sum *= sum;
    }
    sum
}

fn sin_cos_pure(x: f64) -> (f64, f64) {
    const TWO_PI: f64 = 2.0 * PI;
    const HALF_PI: f64 = 0.5 * PI;
    let mut r = x - (x / TWO_PI).floor() * TWO_PI;
    if r > PI {
        r -= TWO_PI;
    }
    let cos_sign = if r > HALF_PI {
        r = PI - r;
        -1.0
    } else if r < -HALF_PI {
        r = -PI - r;
        -1.0
    } else {
        1.0
    };
    let r2 = r * r;
    let s = r
        * (1.0
            - r2 * (1.0 / 6.0 - r2 * (1.0 / 120.0 - r2 * (1.0 / 5040.0 - r2 * (1.0 / 362_880.0)))));
    let c = cos_sign
        * (1.0 - r2 * (0.5 - r2 * (1.0 / 24.0 - r2 * (1.0 / 720.0 - r2 * (1.0 / 40_320.0)))));
    (s, c)
}

fn quadrant_of(node: &QuadNode, px: f64, py: f64) -> usize {
    let mid_x = node.x0 + node.size * 0.5;
    let mid_y = node.y0 + node.size * 0.5;
    let right = usize::from(px >= mid_x);
    let bottom = usize::from(py >= mid_y);
    (bottom << 1) | right
}

fn get_or_create_child(arena: &mut Vec<QuadNode>, parent_idx: usize, q: usize) -> usize {
    let Some(parent) = arena.get(parent_idx).copied() else {
        return 0;
    };
    let existing = parent.children.get(q).copied().unwrap_or(0);
    if existing != 0 {
        return existing as usize;
    }
    let half = parent.size * 0.5;
    let cx0 = if (q & 1) != 0 {
        parent.x0 + half
    } else {
        parent.x0
    };
    let cy0 = if (q & 2) != 0 {
        parent.y0 + half
    } else {
        parent.y0
    };
    let child_idx = arena.len();
    arena.push(QuadNode::empty(cx0, cy0, half));
    if let Some(p) = arena.get_mut(parent_idx)
        && let Some(slot) = p.children.get_mut(q)
    {
        *slot = child_idx as u32;
    }
    child_idx
}

fn insert_body(arena: &mut Vec<QuadNode>, body_idx: usize, px: f64, py: f64) {
    let mut cur = 0usize;
    let mut depth = 0usize;
    loop {
        let Some(node) = arena.get(cur).copied() else {
            return;
        };
        if node.body == -1 && !node.has_children() {
            if let Some(slot) = arena.get_mut(cur) {
                slot.body = body_idx as i32;
                slot.cx = px;
                slot.cy = py;
                slot.mass = 1.0;
            }
            return;
        }
        if depth >= MAX_QUAD_DEPTH {
            let new_mass = node.mass + 1.0;
            if let Some(slot) = arena.get_mut(cur) {
                slot.cx = (node.cx * node.mass + px) / new_mass;
                slot.cy = (node.cy * node.mass + py) / new_mass;
                slot.mass = new_mass;
                slot.body = -2;
            }
            return;
        }
        if node.body >= 0 {
            let old_body = node.body as usize;
            let old_x = node.cx;
            let old_y = node.cy;
            if (old_x - px).abs() < 1e-9 && (old_y - py).abs() < 1e-9 {
                let new_mass = node.mass + 1.0;
                if let Some(slot) = arena.get_mut(cur) {
                    slot.cx = (old_x * node.mass + px) / new_mass;
                    slot.cy = (old_y * node.mass + py) / new_mass;
                    slot.mass = new_mass;
                    slot.body = -2;
                }
                return;
            }
            if let Some(slot) = arena.get_mut(cur) {
                slot.body = -2;
            }
            let old_q = quadrant_of(&node, old_x, old_y);
            let old_child = get_or_create_child(arena, cur, old_q);
            if let Some(oc) = arena.get_mut(old_child) {
                oc.body = old_body as i32;
                oc.cx = old_x;
                oc.cy = old_y;
                oc.mass = 1.0;
            }
        } else if !node.has_children() {
            if (node.cx - px).abs() < 1e-9 && (node.cy - py).abs() < 1e-9 {
                let new_mass = node.mass + 1.0;
                if let Some(slot) = arena.get_mut(cur) {
                    slot.cx = (node.cx * node.mass + px) / new_mass;
                    slot.cy = (node.cy * node.mass + py) / new_mass;
                    slot.mass = new_mass;
                }
                return;
            }
            let old_q = quadrant_of(&node, node.cx, node.cy);
            let old_child = get_or_create_child(arena, cur, old_q);
            if let Some(oc) = arena.get_mut(old_child) {
                oc.body = -2;
                oc.cx = node.cx;
                oc.cy = node.cy;
                oc.mass = node.mass;
            }
        }
        let q = quadrant_of(&node, px, py);
        cur = get_or_create_child(arena, cur, q);
        depth += 1;
    }
}

fn build_quadtree(x: &[f64], y: &[f64], arena: &mut Vec<QuadNode>) {
    arena.clear();
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for i in 0..x.len() {
        let xi = f_at(x, i);
        let yi = f_at(y, i);
        min_x = min_x.min(xi);
        min_y = min_y.min(yi);
        max_x = max_x.max(xi);
        max_y = max_y.max(yi);
    }
    let span = (max_x - min_x).max(max_y - min_y).max(1.0);
    let pad = span * 0.05 + 1.0;
    let size = span + pad * 2.0;
    if !size.is_finite() {
        return;
    }
    arena.push(QuadNode::empty(min_x - pad, min_y - pad, size));

    for i in 0..x.len() {
        insert_body(arena, i, f_at(x, i), f_at(y, i));
    }

    for idx in (0..arena.len()).rev() {
        let Some(node) = arena.get(idx).copied() else {
            continue;
        };
        if !node.has_children() {
            continue;
        }
        let mut mass = 0.0_f64;
        let mut sx = 0.0_f64;
        let mut sy = 0.0_f64;
        for &c in &node.children {
            if c != 0
                && let Some(child) = arena.get(c as usize)
                && child.mass > 0.0
            {
                mass += child.mass;
                sx += child.cx * child.mass;
                sy += child.cy * child.mass;
            }
        }
        if mass > 0.0
            && let Some(slot) = arena.get_mut(idx)
        {
            slot.mass = mass;
            slot.cx = sx / mass;
            slot.cy = sy / mass;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_barnes_hut(
    arena: &[QuadNode],
    x: &[f64],
    y: &[f64],
    fixed: &[bool],
    vx: &mut [f64],
    vy: &mut [f64],
    strength_alpha: f64,
    stack: &mut Vec<usize>,
) {
    if arena.is_empty() {
        return;
    }
    for i in 0..x.len() {
        if b_at(fixed, i) {
            continue;
        }
        let xi = f_at(x, i);
        let yi = f_at(y, i);
        stack.clear();
        stack.push(0);

        while let Some(qidx) = stack.pop() {
            let Some(q) = arena.get(qidx) else {
                continue;
            };
            if q.mass <= 0.0 || q.body == i as i32 {
                continue;
            }
            let mut dx = q.cx - xi;
            let mut dy = q.cy - yi;
            let mut d2 = dx * dx + dy * dy;
            let is_leaf = !q.has_children();

            if is_leaf || (q.size * q.size) < BARNES_HUT_THETA2 * d2 {
                if d2 < 1e-6 {
                    let (jx, jy) = deterministic_jiggle(i, qidx);
                    dx = jx;
                    dy = jy;
                    d2 = dx * dx + dy * dy;
                }
                let eff_d2 = d2.max(1.0);
                let f = (strength_alpha * q.mass) / eff_d2;
                f_add(vx, i, dx * f);
                f_add(vy, i, dy * f);
            } else {
                for &c in &q.children {
                    if c != 0 {
                        stack.push(c as usize);
                    }
                }
            }
        }
    }
}

fn resolve_collisions(
    order: &mut [usize],
    x: &mut [f64],
    y: &mut [f64],
    radius: &[f64],
    fixed: &[bool],
    pad: f64,
) {
    let n = order.len();
    if n < 2 {
        return;
    }

    let mut any_movable = false;
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for i in 0..n {
        if !b_at(fixed, i) {
            any_movable = true;
        }
        let xi = f_at(x, i);
        let yi = f_at(y, i);
        min_x = min_x.min(xi);
        max_x = max_x.max(xi);
        min_y = min_y.min(yi);
        max_y = max_y.max(yi);
    }
    if !any_movable {
        return;
    }

    // Sweep along the axis with larger coordinate spread so collinear distributions
    // (e.g. all nodes at x = 0 spaced in y) break out of the inner loop immediately.
    let sweep_y = (max_y - min_y) > (max_x - min_x);
    stable_sort_by(order, |&a, &b| {
        let la = if sweep_y { f_at(y, a) } else { f_at(x, a) } - f_at(radius, a);
        let lb = if sweep_y { f_at(y, b) } else { f_at(x, b) } - f_at(radius, b);
        if la < lb {
            Ordering::Less
        } else if la > lb {
            Ordering::Greater
        } else {
            a.cmp(&b)
        }
    });

    for oi in 0..n {
        let a = u_at(order, oi);
        let fa = b_at(fixed, a);
        let primary_a = if sweep_y { f_at(y, a) } else { f_at(x, a) };
        let max_reach = primary_a + f_at(radius, a) + pad;
        let Some(rest) = order.get((oi + 1)..n) else {
            continue;
        };
        for &b in rest.iter().take(MAX_COLLISION_CHECKS_PER_NODE) {
            let primary_b = if sweep_y { f_at(y, b) } else { f_at(x, b) };
            if primary_b - f_at(radius, b) > max_reach {
                break;
            }
            let fb = b_at(fixed, b);
            if fa && fb {
                continue;
            }
            let min_dist = f_at(radius, a) + f_at(radius, b) + pad;
            let min_dist2 = min_dist * min_dist;
            if min_dist <= 0.0 || !min_dist2.is_finite() {
                continue;
            }
            let mut dx = f_at(x, b) - f_at(x, a);
            let mut dy = f_at(y, b) - f_at(y, a);
            let d2 = dx * dx + dy * dy;
            if d2 < min_dist2 {
                let dist = if d2 < 1e-12 {
                    let (jx, jy) = deterministic_jiggle(a, b);
                    dx = jx;
                    dy = jy;
                    (dx * dx + dy * dy).sqrt().max(1e-6)
                } else {
                    d2.sqrt()
                };
                let overlap = min_dist - dist;
                let nx = dx / dist;
                let ny = dy / dist;
                if fa {
                    f_add(x, b, nx * overlap);
                    f_add(y, b, ny * overlap);
                } else if fb {
                    f_add(x, a, -nx * overlap);
                    f_add(y, a, -ny * overlap);
                } else {
                    let half = overlap * 0.5;
                    f_add(x, a, -nx * half);
                    f_add(y, a, -ny * half);
                    f_add(x, b, nx * half);
                    f_add(y, b, ny * half);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quadtree_subdivides_after_coincident_root_nodes() {
        // Nodes 0 and 1 are coincident at (10, 10); nodes 2 and 3 are distant.
        let x = [10.0, 10.0, 400.0, 900.0];
        let y = [10.0, 10.0, 400.0, 900.0];
        let mut arena = Vec::new();
        build_quadtree(&x, &y, &mut arena);

        assert!(
            arena.len() > 1,
            "quadtree collapsed to root leaf on coincident nodes: arena.len()={}",
            arena.len()
        );
        assert!(arena[0].has_children(), "root node must have children");
        assert!(
            (arena[0].mass - 4.0).abs() < 1e-9,
            "root mass should be 4.0, got {}",
            arena[0].mass
        );
        assert!(arena[0].cx.is_finite() && arena[0].cy.is_finite());

        // Also confirm Barnes-Hut forces are finite and non-zero.
        let fixed = [false; 4];
        let mut vx = [0.0; 4];
        let mut vy = [0.0; 4];
        let mut stack = Vec::new();
        apply_barnes_hut(&arena, &x, &y, &fixed, &mut vx, &mut vy, -30.0, &mut stack);
        for i in 0..4 {
            assert!(vx[i].is_finite() && vy[i].is_finite());
        }
        assert!(
            vx[3] > 0.0 && vy[3] > 0.0,
            "distant node D should be repelled outward, got ({}, {})",
            vx[3],
            vy[3]
        );
    }
}
