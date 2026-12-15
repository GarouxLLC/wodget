//! Deterministic squarified / binary / slice-and-dice hierarchical treemap layout.

use std::cmp::Ordering;

use layout_cap_abi::{CapError, JsonVal, JsonWriter, StrIndex, stable_sort_by};

pub const MAX_NODES: usize = 2_000;
pub const MAX_DEPTH: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TilingMode {
    Squarify,
    Binary,
    SliceDice,
}

#[derive(Clone, Copy, Debug, Default)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

struct Item<'a> {
    id: &'a str,
    parent_id: &'a str,
    parent_idx: Option<usize>,
    raw_value: f64,
    agg_value: f64,
    depth: usize,
    children: Vec<usize>,
    rect: Rect,
}

#[inline(always)]
fn f_at(s: &[f64], i: usize) -> f64 {
    s.get(i).copied().unwrap_or(0.0)
}

#[inline(always)]
fn u_at(s: &[usize], i: usize) -> usize {
    s.get(i).copied().unwrap_or(0)
}

pub fn handle(_op_id: u32, input: &JsonVal, out: &mut JsonWriter) -> Result<(), CapError> {
    if input.as_object().is_none() {
        return Err(CapError::invalid("treemap input must be an object"));
    }

    let width = input.req_f64("width")?;
    let height = input.req_f64("height")?;
    if width <= 0.0 || height <= 0.0 {
        return Err(CapError::invalid("width and height must be positive"));
    }
    if !(width * height).is_finite() {
        return Err(CapError::invalid("treemap viewport area overflow"));
    }

    let padding_outer = input.opt_f64("padding_outer")?.unwrap_or(0.0);
    let padding_inner = input.opt_f64("padding_inner")?.unwrap_or(0.0);
    let header_height = input.opt_f64("header_height")?.unwrap_or(0.0);
    if padding_outer < 0.0 || padding_inner < 0.0 || header_height < 0.0 {
        return Err(CapError::invalid("padding and header must be non-negative"));
    }

    let tiling = match input.opt_str("tiling")?.unwrap_or("squarify") {
        "squarify" => TilingMode::Squarify,
        "binary" => TilingMode::Binary,
        "slice_dice" => TilingMode::SliceDice,
        _ => {
            return Err(CapError::invalid(
                "tiling must be 'squarify', 'binary', or 'slice_dice'",
            ));
        }
    };

    let items_json = input.req_array("items")?;
    if items_json.len() > MAX_NODES {
        return Err(CapError::budget("item count exceeds max_nodes (2000)"));
    }

    if items_json.is_empty() {
        out.begin_obj();
        out.field_arr("groups");
        out.end_arr();
        out.field_arr("leaves");
        out.end_arr();
        out.end_obj();
        return Ok(());
    }

    let mut items: Vec<Item<'_>> = Vec::with_capacity(items_json.len());
    let mut id_keys: Vec<&str> = Vec::with_capacity(items_json.len());

    for entry in items_json {
        if entry.as_object().is_none() {
            return Err(CapError::invalid("each item must be an object"));
        }
        let id = entry.req_str("id")?;
        let parent_id = entry.opt_str("parent_id")?.unwrap_or("");
        let raw_value = entry.opt_f64("value")?.unwrap_or(0.0);
        if raw_value < 0.0 {
            return Err(CapError::invalid("item value must be non-negative"));
        }
        id_keys.push(id);
        items.push(Item {
            id,
            parent_id,
            parent_idx: None,
            raw_value,
            agg_value: 0.0,
            depth: 0,
            children: Vec::new(),
            rect: Rect::default(),
        });
    }
    let id_to_idx = StrIndex::build(id_keys).map_err(|_| CapError::invalid("duplicate item id"))?;

    let n = items.len();
    let mut roots: Vec<usize> = Vec::new();
    for i in 0..n {
        let pid = items.get(i).map(|it| it.parent_id).unwrap_or("");
        if pid.is_empty() {
            roots.push(i);
        } else {
            let Some(pidx) = id_to_idx.get(pid) else {
                return Err(CapError::invalid("item references unknown parent_id"));
            };
            if pidx == i {
                return Err(CapError::invalid("treemap parent_id contains a cycle"));
            }
            if let Some(it) = items.get_mut(i) {
                it.parent_idx = Some(pidx);
            }
            if let Some(p) = items.get_mut(pidx) {
                p.children.push(i);
            }
        }
    }

    // Detect cycles and compute depth iteratively (0=unvisited, 1=visiting, 2=resolved).
    let mut visit_state = vec![0u8; n];
    let mut path_buf: Vec<usize> = Vec::new();
    for start in 0..n {
        if visit_state.get(start).copied().unwrap_or(0) == 2 {
            continue;
        }
        path_buf.clear();
        let mut cur = start;
        let base_depth = loop {
            let st = visit_state.get(cur).copied().unwrap_or(0);
            if st == 1 {
                return Err(CapError::invalid("treemap parent_id contains a cycle"));
            }
            if st == 2 {
                break items.get(cur).map(|it| it.depth).unwrap_or(0);
            }
            if let Some(slot) = visit_state.get_mut(cur) {
                *slot = 1;
            }
            path_buf.push(cur);
            match items.get(cur).and_then(|it| it.parent_idx) {
                Some(p) => cur = p,
                None => break 0,
            }
        };
        let top_is_root = path_buf
            .last()
            .and_then(|&idx| items.get(idx))
            .is_some_and(|it| it.parent_idx.is_none());
        let start_d = if top_is_root { 0 } else { base_depth + 1 };
        for (d, &idx) in (start_d..).zip(path_buf.iter().rev()) {
            if d > MAX_DEPTH {
                return Err(CapError::budget("treemap depth exceeds max_depth (8)"));
            }
            if let Some(it) = items.get_mut(idx) {
                it.depth = d;
            }
            if let Some(slot) = visit_state.get_mut(idx) {
                *slot = 2;
            }
        }
    }

    // Aggregate values bottom-up by descending depth.
    let mut by_depth: Vec<usize> = (0..n).collect();
    stable_sort_by(&mut by_depth, |&a, &b| {
        let da = items.get(a).map(|it| it.depth).unwrap_or(0);
        let db = items.get(b).map(|it| it.depth).unwrap_or(0);
        db.cmp(&da).then_with(|| a.cmp(&b))
    });
    for idx in by_depth {
        let is_leaf = items.get(idx).is_none_or(|it| it.children.is_empty());
        let val = if is_leaf {
            items.get(idx).map(|it| it.raw_value).unwrap_or(0.0)
        } else {
            items
                .get(idx)
                .map(|it| {
                    it.children
                        .iter()
                        .filter_map(|&c| items.get(c))
                        .map(|c| c.agg_value)
                        .sum()
                })
                .unwrap_or(0.0)
        };
        if !val.is_finite() {
            return Err(CapError::invalid("aggregated item value overflow"));
        }
        if let Some(it) = items.get_mut(idx) {
            it.agg_value = val;
        }
    }

    let total_val: f64 = roots
        .iter()
        .filter_map(|&r| items.get(r))
        .map(|it| it.agg_value)
        .sum();
    if !total_val.is_finite() {
        return Err(CapError::invalid("total treemap value overflow"));
    }

    let outer_rect = Rect {
        x: padding_outer.min(width * 0.5),
        y: padding_outer.min(height * 0.5),
        w: (width - 2.0 * padding_outer).max(0.0),
        h: (height - 2.0 * padding_outer).max(0.0),
    };

    tile_children(&roots, outer_rect, 0, tiling, padding_inner, &mut items)?;

    let mut queue: Vec<usize> = roots;
    let mut head = 0usize;
    while let Some(&u) = queue.get(head) {
        head += 1;
        let (r, children, child_depth) = match items.get(u) {
            Some(it) if !it.children.is_empty() => (it.rect, it.children.clone(), it.depth + 1),
            _ => continue,
        };
        let inner = Rect {
            x: r.x + padding_inner.min(r.w * 0.5),
            y: r.y + (header_height + padding_inner).min(r.h),
            w: (r.w - 2.0 * padding_inner).max(0.0),
            h: (r.h - header_height - 2.0 * padding_inner).max(0.0),
        };
        tile_children(
            &children,
            inner,
            child_depth,
            tiling,
            padding_inner,
            &mut items,
        )?;
        queue.extend(children);
    }

    let mut groups: Vec<usize> = Vec::new();
    let mut leaves: Vec<usize> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        if item.children.is_empty() {
            leaves.push(i);
        } else {
            groups.push(i);
        }
    }
    stable_sort_by(&mut groups, |&a, &b| {
        let da = items.get(a).map(|it| it.depth).unwrap_or(0);
        let db = items.get(b).map(|it| it.depth).unwrap_or(0);
        da.cmp(&db).then_with(|| a.cmp(&b))
    });

    out.begin_obj();

    out.field_arr("groups");
    for idx in groups {
        if let Some(it) = items.get(idx) {
            out.begin_obj();
            out.field_str("id", it.id);
            out.field_usize("depth", it.depth);
            out.field_num("value", it.agg_value);
            out.field_num("x", it.rect.x);
            out.field_num("y", it.rect.y);
            out.field_num("w", it.rect.w);
            out.field_num("h", it.rect.h);
            out.end_obj();
        }
    }
    out.end_arr();

    out.field_arr("leaves");
    for idx in leaves {
        if let Some(it) = items.get(idx) {
            let share_pct = if total_val > 0.0 {
                (it.agg_value / total_val) * 100.0
            } else {
                0.0
            };
            out.begin_obj();
            out.field_str("id", it.id);
            out.field_str("parent_id", it.parent_id);
            out.field_num("value", it.agg_value);
            out.field_num("share_pct", share_pct);
            out.field_num("x", it.rect.x);
            out.field_num("y", it.rect.y);
            out.field_num("w", it.rect.w);
            out.field_num("h", it.rect.h);
            out.end_obj();
        }
    }
    out.end_arr();

    out.end_obj();
    Ok(())
}

// Avoid `f64::clamp`, whose panic formatting pulls ~22 KB of `flt2dec` into WASM.
#[allow(clippy::manual_clamp)]
fn clamp_f64(v: f64, lo: f64, hi: f64) -> f64 {
    if v.is_nan() || v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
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

fn tile_children(
    children: &[usize],
    rect: Rect,
    depth: usize,
    mode: TilingMode,
    padding_inner: f64,
    items: &mut [Item<'_>],
) -> Result<(), CapError> {
    if children.is_empty() {
        return Ok(());
    }
    if children.len() == 1 {
        if let Some(it) = children.first().and_then(|&c| items.get_mut(c)) {
            it.rect = rect;
        }
        return Ok(());
    }
    if rect.w <= 0.0 || rect.h <= 0.0 {
        for &c in children {
            if let Some(it) = items.get_mut(c) {
                it.rect = Rect {
                    x: rect.x,
                    y: rect.y,
                    w: 0.0,
                    h: 0.0,
                };
            }
        }
        return Ok(());
    }

    let half_pad = padding_inner * 0.5;
    let work_rect = Rect {
        x: rect.x - half_pad,
        y: rect.y - half_pad,
        w: rect.w + padding_inner,
        h: rect.h + padding_inner,
    };
    if !(work_rect.w * work_rect.h).is_finite() {
        return Err(CapError::invalid("treemap work area overflow"));
    }

    let mut ordered: Vec<usize> = children.to_vec();
    if mode != TilingMode::SliceDice {
        stable_sort_by(&mut ordered, |&a, &b| {
            let va = items.get(a).map(|it| it.agg_value).unwrap_or(0.0);
            let vb = items.get(b).map(|it| it.agg_value).unwrap_or(0.0);
            cmp_f64(vb, va).then_with(|| a.cmp(&b))
        });
    }

    let total_val: f64 = ordered
        .iter()
        .filter_map(|&c| items.get(c))
        .map(|it| it.agg_value)
        .sum();
    if total_val <= 0.0 {
        for &c in &ordered {
            if let Some(it) = items.get_mut(c) {
                it.rect = Rect {
                    x: rect.x,
                    y: rect.y,
                    w: 0.0,
                    h: 0.0,
                };
            }
        }
        return Ok(());
    }

    match mode {
        TilingMode::Squarify => tile_squarify(&ordered, total_val, work_rect, items),
        TilingMode::Binary => tile_binary(&ordered, work_rect, items),
        TilingMode::SliceDice => tile_slice_dice(&ordered, total_val, work_rect, depth, items),
    }

    if padding_inner > 0.0 {
        for &c in &ordered {
            if let Some(it) = items.get_mut(c) {
                let r = it.rect;
                if r.w == 0.0 && r.h == 0.0 {
                    it.rect = Rect {
                        x: clamp_f64(r.x, rect.x, rect.x + rect.w),
                        y: clamp_f64(r.y, rect.y, rect.y + rect.h),
                        w: 0.0,
                        h: 0.0,
                    };
                } else {
                    let nx = clamp_f64(r.x + half_pad, rect.x, rect.x + rect.w);
                    let ny = clamp_f64(r.y + half_pad, rect.y, rect.y + rect.h);
                    let nw = (r.w - padding_inner).max(0.0).min(rect.x + rect.w - nx);
                    let nh = (r.h - padding_inner).max(0.0).min(rect.y + rect.h - ny);
                    it.rect = Rect {
                        x: nx,
                        y: ny,
                        w: nw,
                        h: nh,
                    };
                }
            }
        }
    }
    Ok(())
}

fn tile_squarify(ordered: &[usize], total_val: f64, rect: Rect, items: &mut [Item<'_>]) {
    let total_area = rect.w * rect.h;
    let areas: Vec<f64> = ordered
        .iter()
        .map(|&c| (items.get(c).map(|it| it.agg_value).unwrap_or(0.0) / total_val) * total_area)
        .collect();

    let mut rx = rect.x;
    let mut ry = rect.y;
    let mut rw = rect.w;
    let mut rh = rect.h;

    let mut pos = 0usize;
    while pos < ordered.len() {
        let a0 = f_at(&areas, pos);
        if a0 <= 0.0 || rw <= 0.0 || rh <= 0.0 {
            if let Some(it) = items.get_mut(u_at(ordered, pos)) {
                it.rect = Rect {
                    x: rx,
                    y: ry,
                    w: 0.0,
                    h: 0.0,
                };
            }
            pos += 1;
            continue;
        }

        let side = rw.min(rh);
        let mut row_sum = a0;
        let mut row_min = a0;
        let mut row_max = a0;
        let mut end = pos + 1;

        while end < ordered.len() && f_at(&areas, end) > 0.0 {
            let next_a = f_at(&areas, end);
            let cand_sum = row_sum + next_a;
            if !cand_sum.is_finite() {
                break;
            }
            let cand_min = row_min.min(next_a);
            let cand_max = row_max.max(next_a);
            if worst_ratio(cand_sum, cand_min, cand_max, side)
                <= worst_ratio(row_sum, row_min, row_max, side)
            {
                row_sum = cand_sum;
                row_min = cand_min;
                row_max = cand_max;
                end += 1;
            } else {
                break;
            }
        }

        if rw <= rh {
            let strip_h = (row_sum / rw).min(rh);
            let mut cx = rx;
            for k in pos..end {
                let cw = if k + 1 == end {
                    (rx + rw - cx).max(0.0)
                } else {
                    (rw * (f_at(&areas, k) / row_sum)).max(0.0)
                };
                if let Some(it) = items.get_mut(u_at(ordered, k)) {
                    it.rect = Rect {
                        x: cx,
                        y: ry,
                        w: cw,
                        h: strip_h,
                    };
                }
                cx += cw;
            }
            ry += strip_h;
            rh = (rh - strip_h).max(0.0);
        } else {
            let strip_w = (row_sum / rh).min(rw);
            let mut cy = ry;
            for k in pos..end {
                let ch = if k + 1 == end {
                    (ry + rh - cy).max(0.0)
                } else {
                    (rh * (f_at(&areas, k) / row_sum)).max(0.0)
                };
                if let Some(it) = items.get_mut(u_at(ordered, k)) {
                    it.rect = Rect {
                        x: rx,
                        y: cy,
                        w: strip_w,
                        h: ch,
                    };
                }
                cy += ch;
            }
            rx += strip_w;
            rw = (rw - strip_w).max(0.0);
        }

        pos = end;
    }
}

fn worst_ratio(sum: f64, min_a: f64, max_a: f64, side: f64) -> f64 {
    if sum <= 0.0 || min_a <= 0.0 || side <= 0.0 {
        return f64::INFINITY;
    }
    let strip = sum / side;
    if strip <= 0.0 || !strip.is_finite() {
        return f64::INFINITY;
    }
    let r1 = (max_a / strip) / strip;
    let r2 = strip / (min_a / strip);
    r1.max(r2)
}

fn tile_binary(ordered: &[usize], rect: Rect, items: &mut [Item<'_>]) {
    let mut prefix = Vec::with_capacity(ordered.len() + 1);
    prefix.push(0.0_f64);
    for &c in ordered {
        let prev = prefix.last().copied().unwrap_or(0.0);
        let val = items.get(c).map(|it| it.agg_value).unwrap_or(0.0);
        prefix.push(prev + val);
    }

    let mut stack: Vec<(usize, usize, Rect)> = Vec::with_capacity(64);
    stack.push((0, ordered.len(), rect));

    while let Some((lo, hi, r)) = stack.pop() {
        let count = hi.saturating_sub(lo);
        if count == 0 {
            continue;
        }
        if count == 1 {
            let idx = u_at(ordered, lo);
            if let Some(it) = items.get_mut(idx) {
                it.rect = if it.agg_value > 0.0 {
                    r
                } else {
                    Rect {
                        x: r.x,
                        y: r.y,
                        w: 0.0,
                        h: 0.0,
                    }
                };
            }
            continue;
        }
        let total = f_at(&prefix, hi) - f_at(&prefix, lo);
        if total <= 0.0 || r.w <= 0.0 || r.h <= 0.0 {
            if let Some(sub) = ordered.get(lo..hi) {
                for &idx in sub {
                    if let Some(it) = items.get_mut(idx) {
                        it.rect = Rect {
                            x: r.x,
                            y: r.y,
                            w: 0.0,
                            h: 0.0,
                        };
                    }
                }
            }
            continue;
        }

        let target = f_at(&prefix, lo) + total * 0.5;
        let mut mid = lo + 1;
        while mid + 1 < hi && f_at(&prefix, mid) < target {
            mid += 1;
        }
        if mid > lo + 1
            && (target - f_at(&prefix, mid - 1)).abs() < (f_at(&prefix, mid) - target).abs()
        {
            mid -= 1;
        }

        let left_val = f_at(&prefix, mid) - f_at(&prefix, lo);
        let frac = clamp_f64(left_val / total, 0.0, 1.0);
        if r.w >= r.h {
            let w1 = r.w * frac;
            let r1 = Rect {
                x: r.x,
                y: r.y,
                w: w1,
                h: r.h,
            };
            let r2 = Rect {
                x: r.x + w1,
                y: r.y,
                w: (r.w - w1).max(0.0),
                h: r.h,
            };
            stack.push((mid, hi, r2));
            stack.push((lo, mid, r1));
        } else {
            let h1 = r.h * frac;
            let r1 = Rect {
                x: r.x,
                y: r.y,
                w: r.w,
                h: h1,
            };
            let r2 = Rect {
                x: r.x,
                y: r.y + h1,
                w: r.w,
                h: (r.h - h1).max(0.0),
            };
            stack.push((mid, hi, r2));
            stack.push((lo, mid, r1));
        }
    }
}

fn tile_slice_dice(
    ordered: &[usize],
    total_val: f64,
    rect: Rect,
    depth: usize,
    items: &mut [Item<'_>],
) {
    let horizontal = depth.is_multiple_of(2);
    if horizontal {
        let mut cx = rect.x;
        for (i, &c) in ordered.iter().enumerate() {
            let val = items.get(c).map(|it| it.agg_value).unwrap_or(0.0);
            let cw = if val <= 0.0 {
                0.0
            } else if i + 1 == ordered.len() {
                (rect.x + rect.w - cx).max(0.0)
            } else {
                rect.w * (val / total_val)
            };
            if let Some(it) = items.get_mut(c) {
                it.rect = Rect {
                    x: cx,
                    y: rect.y,
                    w: cw,
                    h: if val > 0.0 { rect.h } else { 0.0 },
                };
            }
            cx += cw;
        }
    } else {
        let mut cy = rect.y;
        for (i, &c) in ordered.iter().enumerate() {
            let val = items.get(c).map(|it| it.agg_value).unwrap_or(0.0);
            let ch = if val <= 0.0 {
                0.0
            } else if i + 1 == ordered.len() {
                (rect.y + rect.h - cy).max(0.0)
            } else {
                rect.h * (val / total_val)
            };
            if let Some(it) = items.get_mut(c) {
                it.rect = Rect {
                    x: rect.x,
                    y: cy,
                    w: if val > 0.0 { rect.w } else { 0.0 },
                    h: ch,
                };
            }
            cy += ch;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_f64_handles_nan() {
        assert_eq!(clamp_f64(f64::NAN, 0.0, 1.0), 0.0);
        assert_eq!(clamp_f64(-2.0, 0.0, 1.0), 0.0);
        assert_eq!(clamp_f64(3.0, 0.0, 1.0), 1.0);
        assert_eq!(clamp_f64(0.5, 0.0, 1.0), 0.5);
    }
}
