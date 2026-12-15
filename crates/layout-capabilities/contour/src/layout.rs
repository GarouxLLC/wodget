//! Deterministic marching-squares isoline/isoband contouring and 2D Gaussian KDE.

use layout_cap_abi::{CapError, JsonVal, JsonWriter, fmt_num, round2};

pub const MAX_GRID_CELLS: usize = 16_384;
pub const MAX_KDE_DIM: usize = 128;
pub const MAX_POINTS: usize = 5_000;
pub const MAX_LEVELS: usize = 32;

const DEFAULT_KDE_DIM: usize = 64;
const DEFAULT_AUTO_LEVELS: usize = 8;
const NONE_U32: u32 = u32::MAX;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContourMode {
    Grid,
    Kde,
}

#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
    w: f64,
}

#[derive(Clone, Copy)]
struct Seg {
    from_edge: u32,
    to_edge: u32,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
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
fn clamp_f64(v: f64, lo: f64, hi: f64) -> f64 {
    if v.is_nan() || v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

pub fn handle(op_id: u32, input: &JsonVal, out: &mut JsonWriter) -> Result<(), CapError> {
    if input.as_object().is_none() {
        return Err(CapError::invalid("contour input must be an object"));
    }

    let width = input.req_f64("width")?;
    let height = input.req_f64("height")?;
    if width <= 0.0 || height <= 0.0 {
        return Err(CapError::invalid("width and height must be positive"));
    }

    let mode = match input.opt_str("mode")? {
        Some("grid") => ContourMode::Grid,
        Some("kde") => ContourMode::Kde,
        Some(_) => return Err(CapError::invalid("mode must be 'grid' or 'kde'")),
        None => {
            if op_id == 1 {
                ContourMode::Kde
            } else if input.get("values").is_some_and(|v| !v.is_null()) {
                ContourMode::Grid
            } else if input.get("points").is_some_and(|v| !v.is_null()) {
                ContourMode::Kde
            } else {
                return Err(CapError::invalid(
                    "contour input requires 'values' or 'points'",
                ));
            }
        }
    };

    let explicit_levels = match input.opt_array("levels")? {
        Some(arr) => {
            if arr.len() > MAX_LEVELS {
                return Err(CapError::budget("levels count exceeds max_levels (32)"));
            }
            let mut lvls = Vec::with_capacity(arr.len());
            for item in arr {
                let v = item
                    .as_f64()
                    .ok_or_else(|| CapError::invalid("each level must be a finite number"))?;
                lvls.push(v);
            }
            Some(lvls)
        }
        None => None,
    };

    let (rows, cols, grid) = match mode {
        ContourMode::Grid => parse_grid(input)?,
        ContourMode::Kde => compute_kde_grid(input, width, height)?,
    };

    if rows < 2 || cols < 2 || grid.is_empty() {
        write_empty(out);
        return Ok(());
    }

    let levels = match explicit_levels {
        Some(lvls) => lvls,
        None => auto_levels(&grid, DEFAULT_AUTO_LEVELS),
    };

    if levels.is_empty() {
        write_empty(out);
        return Ok(());
    }

    let mut path_buf = String::with_capacity(256);

    out.begin_obj();

    out.field_arr("bands");
    for (idx, &threshold) in levels.iter().enumerate() {
        path_buf.clear();
        extract_isobands(&grid, rows, cols, width, height, threshold, &mut path_buf);
        out.begin_obj();
        out.field_usize("level_idx", idx);
        out.field_num("threshold", threshold);
        out.field_str("path_d", &path_buf);
        out.end_obj();
    }
    out.end_arr();

    out.field_arr("lines");
    for (idx, &threshold) in levels.iter().enumerate() {
        path_buf.clear();
        extract_isolines(&grid, rows, cols, width, height, threshold, &mut path_buf);
        out.begin_obj();
        out.field_usize("level_idx", idx);
        out.field_num("threshold", threshold);
        out.field_str("path_d", &path_buf);
        out.end_obj();
    }
    out.end_arr();

    out.end_obj();
    Ok(())
}

fn write_empty(out: &mut JsonWriter) {
    out.begin_obj();
    out.field_arr("bands");
    out.end_arr();
    out.field_arr("lines");
    out.end_arr();
    out.end_obj();
}

fn parse_grid(input: &JsonVal) -> Result<(usize, usize, Vec<f64>), CapError> {
    let cols = input.req_usize("cols")?;
    let rows = input.req_usize("rows")?;
    let Some(cells) = rows.checked_mul(cols) else {
        return Err(CapError::budget("grid size exceeds max_grid_cells (16384)"));
    };
    if cells > MAX_GRID_CELLS {
        return Err(CapError::budget("grid size exceeds max_grid_cells (16384)"));
    }
    let values_json = input.req_array("values")?;
    if values_json.len() != cells {
        return Err(CapError::invalid("values length must equal rows * cols"));
    }
    let mut grid = Vec::with_capacity(cells);
    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    for v in values_json {
        let n = v
            .as_f64()
            .ok_or_else(|| CapError::invalid("each grid value must be a finite number"))?;
        if n < min_v {
            min_v = n;
        }
        if n > max_v {
            max_v = n;
        }
        grid.push(n);
    }
    if !grid.is_empty() && !(max_v - min_v).is_finite() {
        return Err(CapError::invalid("grid value span overflow"));
    }
    Ok((rows, cols, grid))
}

fn compute_kde_grid(
    input: &JsonVal,
    width: f64,
    height: f64,
) -> Result<(usize, usize, Vec<f64>), CapError> {
    let cols = input.opt_usize("cols")?.unwrap_or(DEFAULT_KDE_DIM);
    let rows = input.opt_usize("rows")?.unwrap_or(DEFAULT_KDE_DIM);
    if cols > MAX_KDE_DIM || rows > MAX_KDE_DIM {
        return Err(CapError::budget(
            "kde grid dimensions exceed max_kde_dim (128)",
        ));
    }
    let Some(cells) = rows.checked_mul(cols) else {
        return Err(CapError::budget("grid size exceeds max_grid_cells (16384)"));
    };
    if cells > MAX_GRID_CELLS {
        return Err(CapError::budget("grid size exceeds max_grid_cells (16384)"));
    }

    let pts_json = input.req_array("points")?;
    if pts_json.len() > MAX_POINTS {
        return Err(CapError::budget("point count exceeds max_points (5000)"));
    }

    let x_min = input.opt_f64("x_min")?.unwrap_or(0.0);
    let x_max = input.opt_f64("x_max")?.unwrap_or(width);
    let y_min = input.opt_f64("y_min")?.unwrap_or(0.0);
    let y_max = input.opt_f64("y_max")?.unwrap_or(height);
    if x_max <= x_min || y_max <= y_min {
        return Err(CapError::invalid("domain max must exceed domain min"));
    }

    let domain_w = x_max - x_min;
    let domain_h = y_max - y_min;
    if !domain_w.is_finite() || !domain_h.is_finite() {
        return Err(CapError::invalid("domain span overflow"));
    }
    let default_bw = (domain_w.min(domain_h) * 0.08).max(1e-3);
    let bandwidth = input.opt_f64("bandwidth")?.unwrap_or(default_bw);
    if bandwidth <= 0.0 {
        return Err(CapError::invalid("bandwidth must be positive"));
    }

    let mut points = Vec::with_capacity(pts_json.len());
    let mut total_w = 0.0_f64;
    for entry in pts_json {
        if entry.as_object().is_none() {
            return Err(CapError::invalid("each point must be an object"));
        }
        let x = entry.req_f64("x")?;
        let y = entry.req_f64("y")?;
        let w = entry.opt_f64("weight")?.unwrap_or(1.0);
        if w < 0.0 {
            return Err(CapError::invalid("point weight must be non-negative"));
        }
        total_w += w;
        if !total_w.is_finite() {
            return Err(CapError::invalid("point weight sum overflow"));
        }
        points.push(Point { x, y, w });
    }

    if rows < 2 || cols < 2 || points.is_empty() || total_w <= 0.0 {
        return Ok((0, 0, Vec::new()));
    }

    let cell_w = domain_w / (cols - 1) as f64;
    let cell_h = domain_h / (rows - 1) as f64;

    // Bilinear splat onto the grid.
    let mut grid = vec![0.0_f64; cells];
    for p in &points {
        if p.w <= 0.0 {
            continue;
        }
        let fx = (p.x - x_min) / cell_w;
        let fy = (p.y - y_min) / cell_h;
        if fx < -1.0 || fy < -1.0 || fx > cols as f64 || fy > rows as f64 {
            continue;
        }
        let c0_f = fx.floor();
        let r0_f = fy.floor();
        let tx = fx - c0_f;
        let ty = fy - r0_f;
        let c0 = c0_f as isize;
        let r0 = r0_f as isize;

        let weights = [
            (r0, c0, (1.0 - tx) * (1.0 - ty)),
            (r0, c0 + 1, tx * (1.0 - ty)),
            (r0 + 1, c0, (1.0 - tx) * ty),
            (r0 + 1, c0 + 1, tx * ty),
        ];
        for (rr, cc, ww) in weights {
            if rr >= 0 && cc >= 0 && (rr as usize) < rows && (cc as usize) < cols {
                let idx = (rr as usize) * cols + (cc as usize);
                if let Some(slot) = grid.get_mut(idx) {
                    *slot += p.w * ww;
                }
            }
        }
    }

    // Separable 1D unnormalized Gaussian convolution (peak = weight at exact point).
    let sigma_x = bandwidth / cell_w;
    let sigma_y = bandwidth / cell_h;
    let kx = gaussian_kernel_1d(sigma_x, cols);
    let ky = gaussian_kernel_1d(sigma_y, rows);

    let mut tmp = vec![0.0_f64; cells];
    let rx = kx.len().saturating_sub(1);
    for r in 0..rows {
        let row_off = r * cols;
        for c in 0..cols {
            let mut acc = f_at(&grid, row_off + c) * f_at(&kx, 0);
            for d in 1..=rx {
                let kv = f_at(&kx, d);
                if c >= d {
                    acc += f_at(&grid, row_off + c - d) * kv;
                }
                if c + d < cols {
                    acc += f_at(&grid, row_off + c + d) * kv;
                }
            }
            if !acc.is_finite() {
                return Err(CapError::invalid("kde density overflow"));
            }
            f_set(&mut tmp, row_off + c, acc);
        }
    }

    let ry = ky.len().saturating_sub(1);
    for r in 0..rows {
        for c in 0..cols {
            let mut acc = f_at(&tmp, r * cols + c) * f_at(&ky, 0);
            for d in 1..=ry {
                let kv = f_at(&ky, d);
                if r >= d {
                    acc += f_at(&tmp, (r - d) * cols + c) * kv;
                }
                if r + d < rows {
                    acc += f_at(&tmp, (r + d) * cols + c) * kv;
                }
            }
            if !acc.is_finite() {
                return Err(CapError::invalid("kde density overflow"));
            }
            f_set(&mut grid, r * cols + c, acc);
        }
    }

    Ok((rows, cols, grid))
}

fn gaussian_kernel_1d(sigma: f64, max_dim: usize) -> Vec<f64> {
    if !sigma.is_finite() || sigma <= 1e-6 || max_dim <= 1 {
        return vec![1.0];
    }
    let raw_r = (sigma * 3.0).ceil();
    let max_r = max_dim.saturating_sub(1);
    let r = if raw_r >= max_r as f64 {
        max_r
    } else if raw_r < 1.0 {
        1
    } else {
        raw_r as usize
    };
    let inv_2s2 = 0.5 / (sigma * sigma);
    let mut k = Vec::with_capacity(r + 1);
    k.push(1.0);
    for d in 1..=r {
        let df = d as f64;
        k.push((-df * df * inv_2s2).exp());
    }
    k
}

fn auto_levels(grid: &[f64], count: usize) -> Vec<f64> {
    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    for &v in grid {
        if v < min_v {
            min_v = v;
        }
        if v > max_v {
            max_v = v;
        }
    }
    if !min_v.is_finite() || !max_v.is_finite() || max_v <= min_v {
        return Vec::new();
    }
    let step = (max_v - min_v) / (count + 1) as f64;
    let mut out = Vec::with_capacity(count);
    for i in 1..=count {
        out.push(min_v + step * i as f64);
    }
    out
}

#[inline(always)]
fn interp_t(v0: f64, v1: f64, threshold: f64) -> f64 {
    let denom = v1 - v0;
    if !denom.is_finite() || denom.abs() < 1e-12 {
        0.5
    } else {
        clamp_f64((threshold - v0) / denom, 0.0, 1.0)
    }
}

/// Maps local cell edge `e` (0=top, 1=right, 2=bottom, 3=left) in a grid of
/// `g_rows x g_cols` vertices to a unique edge ID.
#[inline(always)]
fn edge_id(g_rows: usize, g_cols: usize, r: usize, c: usize, local_edge: u8) -> u32 {
    let h_stride = g_cols.saturating_sub(1);
    let h_total = g_rows * h_stride;
    let id = match local_edge {
        0 => r * h_stride + c,
        2 => (r + 1) * h_stride + c,
        3 => h_total + r * g_cols + c,
        _ => h_total + r * g_cols + (c + 1),
    };
    id as u32
}

/// Emits 0, 1, or 2 directed `(from_edge, to_edge)` pairs for a marching-squares
/// cell where `>= threshold` stays to the right of each directed segment.
#[inline(always)]
fn cell_pairs(case: u8, center_above: bool) -> (usize, [(u8, u8); 2]) {
    match case {
        1 => (1, [(0, 3), (0, 0)]),
        2 => (1, [(1, 0), (0, 0)]),
        3 => (1, [(1, 3), (0, 0)]),
        4 => (1, [(2, 1), (0, 0)]),
        5 => {
            if center_above {
                (2, [(0, 1), (2, 3)])
            } else {
                (2, [(0, 3), (2, 1)])
            }
        }
        6 => (1, [(2, 0), (0, 0)]),
        7 => (1, [(2, 3), (0, 0)]),
        8 => (1, [(3, 2), (0, 0)]),
        9 => (1, [(0, 2), (0, 0)]),
        10 => {
            if center_above {
                (2, [(3, 0), (1, 2)])
            } else {
                (2, [(1, 0), (3, 2)])
            }
        }
        11 => (1, [(1, 2), (0, 0)]),
        12 => (1, [(3, 1), (0, 0)]),
        13 => (1, [(0, 1), (0, 0)]),
        14 => (1, [(3, 0), (0, 0)]),
        _ => (0, [(0, 0), (0, 0)]),
    }
}

fn extract_isolines(
    grid: &[f64],
    rows: usize,
    cols: usize,
    width: f64,
    height: f64,
    threshold: f64,
    out: &mut String,
) {
    let sx = width / (cols - 1) as f64;
    let sy = height / (rows - 1) as f64;
    let num_edges = rows * (cols - 1) + (rows - 1) * cols;
    let mut segs: Vec<Seg> = Vec::new();

    for r in 0..(rows - 1) {
        for c in 0..(cols - 1) {
            let v0 = f_at(grid, r * cols + c);
            let v1 = f_at(grid, r * cols + c + 1);
            let v2 = f_at(grid, (r + 1) * cols + c + 1);
            let v3 = f_at(grid, (r + 1) * cols + c);

            let case = u8::from(v0 >= threshold)
                | (u8::from(v1 >= threshold) << 1)
                | (u8::from(v2 >= threshold) << 2)
                | (u8::from(v3 >= threshold) << 3);
            if case == 0 || case == 15 {
                continue;
            }
            let center_above = 0.25 * v0 + 0.25 * v1 + 0.25 * v2 + 0.25 * v3 >= threshold;
            let (count, pairs) = cell_pairs(case, center_above);
            for pair in pairs.iter().take(count) {
                let (e0, e1) = *pair;
                let (x0, y0) = unpadded_edge_pt(r, c, e0, v0, v1, v2, v3, threshold, sx, sy);
                let (x1, y1) = unpadded_edge_pt(r, c, e1, v0, v1, v2, v3, threshold, sx, sy);
                segs.push(Seg {
                    from_edge: edge_id(rows, cols, r, c, e0),
                    to_edge: edge_id(rows, cols, r, c, e1),
                    x0,
                    y0,
                    x1,
                    y1,
                });
            }
        }
    }

    stitch_segments(&segs, num_edges, false, out);
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn unpadded_edge_pt(
    r: usize,
    c: usize,
    edge: u8,
    v0: f64,
    v1: f64,
    v2: f64,
    v3: f64,
    threshold: f64,
    sx: f64,
    sy: f64,
) -> (f64, f64) {
    let cf = c as f64;
    let rf = r as f64;
    match edge {
        0 => ((cf + interp_t(v0, v1, threshold)) * sx, rf * sy),
        1 => ((cf + 1.0) * sx, (rf + interp_t(v1, v2, threshold)) * sy),
        2 => ((cf + interp_t(v3, v2, threshold)) * sx, (rf + 1.0) * sy),
        _ => (cf * sx, (rf + interp_t(v0, v3, threshold)) * sy),
    }
}

fn extract_isobands(
    grid: &[f64],
    rows: usize,
    cols: usize,
    width: f64,
    height: f64,
    threshold: f64,
    out: &mut String,
) {
    // Conceptually pad with a 1-cell border strictly below `threshold` whose
    // coordinates clamp onto the exact viewport boundary `[0, width] x [0, height]`.
    let p_rows = rows + 2;
    let p_cols = cols + 2;
    let sx = width / (cols - 1) as f64;
    let sy = height / (rows - 1) as f64;
    let num_edges = p_rows * (p_cols - 1) + (p_rows - 1) * p_cols;
    let mut segs: Vec<Seg> = Vec::new();

    let sample = |pr: usize, pc: usize| -> Option<f64> {
        if pr == 0 || pc == 0 || pr > rows || pc > cols {
            None
        } else {
            Some(f_at(grid, (pr - 1) * cols + (pc - 1)))
        }
    };

    for pr in 0..(p_rows - 1) {
        for pc in 0..(p_cols - 1) {
            let s0 = sample(pr, pc);
            let s1 = sample(pr, pc + 1);
            let s2 = sample(pr + 1, pc + 1);
            let s3 = sample(pr + 1, pc);

            let b0 = s0.is_some_and(|v| v >= threshold);
            let b1 = s1.is_some_and(|v| v >= threshold);
            let b2 = s2.is_some_and(|v| v >= threshold);
            let b3 = s3.is_some_and(|v| v >= threshold);

            let case =
                u8::from(b0) | (u8::from(b1) << 1) | (u8::from(b2) << 2) | (u8::from(b3) << 3);
            if case == 0 || case == 15 {
                continue;
            }
            let center_above = match (s0, s1, s2, s3) {
                (Some(v0), Some(v1), Some(v2), Some(v3)) => {
                    0.25 * v0 + 0.25 * v1 + 0.25 * v2 + 0.25 * v3 >= threshold
                }
                _ => false,
            };
            let (count, pairs) = cell_pairs(case, center_above);
            for pair in pairs.iter().take(count) {
                let (e0, e1) = *pair;
                let (x0, y0) =
                    padded_edge_pt(pr, pc, e0, s0, s1, s2, s3, rows, cols, threshold, sx, sy);
                let (x1, y1) =
                    padded_edge_pt(pr, pc, e1, s0, s1, s2, s3, rows, cols, threshold, sx, sy);
                segs.push(Seg {
                    from_edge: edge_id(p_rows, p_cols, pr, pc, e0),
                    to_edge: edge_id(p_rows, p_cols, pr, pc, e1),
                    x0,
                    y0,
                    x1,
                    y1,
                });
            }
        }
    }

    stitch_segments(&segs, num_edges, true, out);
}

#[inline(always)]
fn padded_coord(p_idx: usize, dim: usize, scale: f64) -> f64 {
    if p_idx <= 1 {
        0.0
    } else if p_idx >= dim {
        (dim - 1) as f64 * scale
    } else {
        (p_idx - 1) as f64 * scale
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn padded_edge_pt(
    pr: usize,
    pc: usize,
    edge: u8,
    s0: Option<f64>,
    s1: Option<f64>,
    s2: Option<f64>,
    s3: Option<f64>,
    rows: usize,
    cols: usize,
    threshold: f64,
    sx: f64,
    sy: f64,
) -> (f64, f64) {
    let x_l = padded_coord(pc, cols, sx);
    let x_r = padded_coord(pc + 1, cols, sx);
    let y_t = padded_coord(pr, rows, sy);
    let y_b = padded_coord(pr + 1, rows, sy);

    let interp_pair = |a: Option<f64>, b: Option<f64>, c_a: f64, c_b: f64| -> f64 {
        match (a, b) {
            (Some(va), Some(vb)) => c_a + interp_t(va, vb, threshold) * (c_b - c_a),
            (Some(_), None) => c_a,
            (None, Some(_)) => c_b,
            (None, None) => 0.5 * (c_a + c_b),
        }
    };

    match edge {
        0 => (interp_pair(s0, s1, x_l, x_r), y_t),
        1 => (x_r, interp_pair(s1, s2, y_t, y_b)),
        2 => (interp_pair(s3, s2, x_l, x_r), y_b),
        _ => (x_l, interp_pair(s0, s3, y_t, y_b)),
    }
}

fn stitch_segments(segs: &[Seg], num_edges: usize, force_close: bool, out: &mut String) {
    if segs.is_empty() {
        return;
    }

    let mut out_seg = vec![NONE_U32; num_edges];
    let mut has_in = vec![false; num_edges];
    for (i, seg) in segs.iter().enumerate() {
        if let Some(slot) = out_seg.get_mut(seg.from_edge as usize) {
            *slot = i as u32;
        }
        if let Some(slot) = has_in.get_mut(seg.to_edge as usize) {
            *slot = true;
        }
    }

    let mut visited = vec![false; segs.len()];
    let mut pts: Vec<(f64, f64)> = Vec::new();

    // First pass: trace open polylines starting on boundary edges (`has_in == false`).
    if !force_close {
        for (start_idx, seg) in segs.iter().enumerate() {
            if visited.get(start_idx).copied().unwrap_or(true) {
                continue;
            }
            if has_in.get(seg.from_edge as usize).copied().unwrap_or(false) {
                continue;
            }
            trace_chain(
                start_idx,
                segs,
                &out_seg,
                &mut visited,
                false,
                &mut pts,
                out,
            );
        }
    }

    // Second pass: trace all remaining chains (closed loops).
    for start_idx in 0..segs.len() {
        if visited.get(start_idx).copied().unwrap_or(true) {
            continue;
        }
        trace_chain(start_idx, segs, &out_seg, &mut visited, true, &mut pts, out);
    }
}

fn trace_chain(
    start_idx: usize,
    segs: &[Seg],
    out_seg: &[u32],
    visited: &mut [bool],
    close_loop: bool,
    pts: &mut Vec<(f64, f64)>,
    out: &mut String,
) {
    pts.clear();
    let Some(first) = segs.get(start_idx) else {
        return;
    };
    let start_edge = first.from_edge;
    let mut cur = start_idx;
    let mut closed = false;

    push_dedup_pt(pts, first.x0, first.y0);
    while let Some(slot) = visited.get_mut(cur) {
        if *slot {
            break;
        }
        *slot = true;
        let Some(seg) = segs.get(cur) else {
            break;
        };
        push_dedup_pt(pts, seg.x1, seg.y1);
        if seg.to_edge == start_edge {
            closed = true;
            break;
        }
        let next = out_seg
            .get(seg.to_edge as usize)
            .copied()
            .unwrap_or(NONE_U32);
        if next == NONE_U32 {
            break;
        }
        cur = next as usize;
    }

    let should_close = close_loop || closed;
    if should_close && pts.len() >= 2 {
        let first_pt = pts.first().copied();
        let last_pt = pts.last().copied();
        if first_pt == last_pt {
            pts.pop();
        }
    }

    let min_pts = if should_close { 3 } else { 2 };
    if pts.len() < min_pts {
        return;
    }

    if !out.is_empty() {
        out.push(' ');
    }
    for (i, &(x, y)) in pts.iter().enumerate() {
        if i == 0 {
            out.push_str("M ");
        } else {
            out.push_str(" L ");
        }
        fmt_num(out, x);
        out.push(',');
        fmt_num(out, y);
    }
    if should_close {
        out.push_str(" Z");
    }
}

#[inline(always)]
fn push_dedup_pt(pts: &mut Vec<(f64, f64)>, x: f64, y: f64) {
    let rx = round2(x);
    let ry = round2(y);
    if let Some(&(px, py)) = pts.last()
        && px == rx
        && py == ry
    {
        return;
    }
    pts.push((rx, ry));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_f64_handles_nan() {
        assert_eq!(clamp_f64(f64::NAN, 0.0, 1.0), 0.0);
        assert_eq!(clamp_f64(-0.5, 0.0, 1.0), 0.0);
        assert_eq!(clamp_f64(1.5, 0.0, 1.0), 1.0);
        assert_eq!(clamp_f64(0.4, 0.0, 1.0), 0.4);
    }
}
