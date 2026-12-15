//! Deterministic chord / flow ribbon diagram layout engine.

use std::f64::consts::PI;

use layout_cap_abi::json::push_u64;
use layout_cap_abi::{CapError, JsonVal, JsonWriter, fmt_num};

pub const MAX_GROUPS: usize = 64;

const TWO_PI: f64 = 2.0 * PI;

const FRAC_PI_2: f64 = PI * 0.5;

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
fn f_at(s: &[f64], i: usize) -> f64 {
    s.get(i).copied().unwrap_or(0.0)
}

#[inline(always)]
fn f_set(s: &mut [f64], i: usize, v: f64) {
    if let Some(slot) = s.get_mut(i) {
        *slot = v;
    }
}

pub fn handle(_op_id: u32, input: &JsonVal, out: &mut JsonWriter) -> Result<(), CapError> {
    if input.as_object().is_none() {
        return Err(CapError::invalid("chord input must be an object"));
    }

    let width = input.req_f64("width")?;
    let height = input.req_f64("height")?;
    if width <= 0.0 || height <= 0.0 {
        return Err(CapError::invalid("width and height must be positive"));
    }

    let pad_angle = input.opt_f64("pad_angle")?.unwrap_or(0.04);
    if pad_angle < 0.0 || pad_angle >= TWO_PI {
        return Err(CapError::invalid("pad_angle must be in [0, 2*pi)"));
    }

    let min_dim = width.min(height);
    let default_outer = (min_dim * 0.5 - 24.0).max(min_dim * 0.35);
    let outer_radius = input.opt_f64("outer_radius")?.unwrap_or(default_outer);
    let inner_radius = input
        .opt_f64("inner_radius")?
        .unwrap_or(outer_radius * 0.88);
    let label_offset = input.opt_f64("label_offset")?.unwrap_or(10.0);
    if outer_radius < 0.0 || inner_radius < 0.0 || label_offset < 0.0 {
        return Err(CapError::invalid(
            "radii and label_offset must be non-negative",
        ));
    }
    let inner_r = inner_radius.min(outer_radius);

    let matrix_json = input.req_array("matrix")?;
    let n = matrix_json.len();
    if n > MAX_GROUPS {
        return Err(CapError::budget("group count exceeds max_groups (64)"));
    }

    let labels: Option<Vec<&str>> = match input.opt_array("labels")? {
        Some(arr) => {
            if arr.len() != n {
                return Err(CapError::invalid(
                    "labels length must match matrix dimension",
                ));
            }
            let mut out_l = Vec::with_capacity(n);
            for item in arr {
                let s = item
                    .as_str()
                    .ok_or_else(|| CapError::invalid("each label must be a string"))?;
                out_l.push(s);
            }
            Some(out_l)
        }
        None => None,
    };

    let mut matrix = vec![0.0_f64; n * n];
    let mut group_sums = vec![0.0_f64; n];
    let mut grand_total = 0.0_f64;

    for (i, row_val) in matrix_json.iter().enumerate() {
        let Some(row) = row_val.as_array() else {
            return Err(CapError::invalid("each matrix row must be an array"));
        };
        if row.len() != n {
            return Err(CapError::invalid("matrix must be square"));
        }
        let mut row_sum = 0.0_f64;
        for (j, cell) in row.iter().enumerate() {
            let v = cell
                .as_f64()
                .ok_or_else(|| CapError::invalid("matrix entries must be finite numbers"))?;
            if v < 0.0 {
                return Err(CapError::invalid("matrix entries must be non-negative"));
            }
            f_set(&mut matrix, i * n + j, v);
            row_sum += v;
        }
        if !row_sum.is_finite() {
            return Err(CapError::invalid("matrix row sum overflow"));
        }
        f_set(&mut group_sums, i, row_sum);
        grand_total += row_sum;
        if !grand_total.is_finite() {
            return Err(CapError::invalid("matrix grand total overflow"));
        }
    }

    let cx = width * 0.5;
    let cy = height * 0.5;

    if n == 0 {
        out.begin_obj();
        out.field_num("cx", cx);
        out.field_num("cy", cy);
        out.field_num("inner_radius", inner_r);
        out.field_num("outer_radius", outer_radius);
        out.field_arr("groups");
        out.end_arr();
        out.field_arr("ribbons");
        out.end_arr();
        out.end_obj();
        return Ok(());
    }

    // Compute group arc angular spans.
    let eff_pad = if n <= 1 {
        0.0
    } else if pad_angle * n as f64 >= TWO_PI * 0.95 {
        (TWO_PI * 0.5) / n as f64
    } else {
        pad_angle
    };
    let avail_angle = (TWO_PI - eff_pad * n as f64).max(0.0);

    let mut g_start = vec![0.0_f64; n];
    let mut g_end = vec![0.0_f64; n];
    let mut sub_start = vec![0.0_f64; n * n];
    let mut sub_end = vec![0.0_f64; n * n];

    let mut cursor = 0.0_f64;
    for i in 0..n {
        let start = cursor;
        let mut sub_cur = start;
        // Crossing-minimizing cyclic-reverse order: targets from (i + n - 1) % n down to (i + 1) % n,
        // with self-loop (i == j) placed at the end so chords never cross neighbors unnecessarily.
        for step in (0..n).rev() {
            let j = (i + step) % n;
            let val = f_at(&matrix, i * n + j);
            let next = sub_cur
                + if grand_total > 0.0 {
                    avail_angle * (val / grand_total)
                } else {
                    0.0
                };
            f_set(&mut sub_start, i * n + j, sub_cur);
            f_set(&mut sub_end, i * n + j, next);
            sub_cur = next;
        }
        f_set(&mut g_start, i, start);
        f_set(&mut g_end, i, sub_cur);
        cursor = sub_cur + eff_pad;
    }

    out.begin_obj();
    out.field_num("cx", cx);
    out.field_num("cy", cy);
    out.field_num("inner_radius", inner_r);
    out.field_num("outer_radius", outer_radius);

    // Emit outer group arcs and label anchors.
    let label_r = outer_radius + label_offset;
    let mut path_buf = String::with_capacity(160);
    let mut fallback_label = String::with_capacity(8);

    out.field_arr("groups");
    for i in 0..n {
        let sa = f_at(&g_start, i);
        let ea = f_at(&g_end, i);
        let mid_a = 0.5 * (sa + ea);
        let (lx, ly) = polar(cx, cy, label_r, mid_a);
        let angle_deg = mid_a * (180.0 / PI);

        path_buf.clear();
        write_group_arc(&mut path_buf, cx, cy, inner_r, outer_radius, sa, ea);

        let label_str: &str = match &labels {
            Some(ls) => ls.get(i).copied().unwrap_or(""),
            None => {
                fallback_label.clear();
                push_u64(&mut fallback_label, i as u64);
                &fallback_label
            }
        };

        out.begin_obj();
        out.field_usize("index", i);
        out.field_str("label", label_str);
        out.field_num("value", f_at(&group_sums, i));
        out.field_num("start_angle", sa);
        out.field_num("end_angle", ea);
        out.field_str("path_d", &path_buf);
        out.field_num("label_x", lx);
        out.field_num("label_y", ly);
        out.field_num("angle_deg", angle_deg);
        out.end_obj();
    }
    out.end_arr();

    // Emit interior quadratic-Bezier ribbons for every non-zero flow pair (i <= j).
    out.field_arr("ribbons");
    for i in 0..n {
        for j in i..n {
            let v_ij = f_at(&matrix, i * n + j);
            let v_ji = f_at(&matrix, j * n + i);
            if v_ij <= 0.0 && v_ji <= 0.0 {
                continue;
            }
            let sa0 = f_at(&sub_start, i * n + j);
            let sa1 = f_at(&sub_end, i * n + j);
            let ta0 = f_at(&sub_start, j * n + i);
            let ta1 = f_at(&sub_end, j * n + i);

            path_buf.clear();
            write_ribbon_path(&mut path_buf, cx, cy, inner_r, i == j, sa0, sa1, ta0, ta1);

            out.begin_obj();
            out.field_usize("source", i);
            out.field_usize("target", j);
            out.field_num("source_value", v_ij);
            out.field_num("target_value", v_ji);
            out.field_num("source_start_angle", sa0);
            out.field_num("source_end_angle", sa1);
            out.field_num("target_start_angle", ta0);
            out.field_num("target_end_angle", ta1);
            out.field_str("path_d", &path_buf);
            out.end_obj();
        }
    }
    out.end_arr();

    out.end_obj();
    Ok(())
}

#[inline(never)]
fn write_group_arc(out: &mut String, cx: f64, cy: f64, r0: f64, r1: f64, start_a: f64, end_a: f64) {
    let sweep = end_a - start_a;
    if sweep <= 1e-6 || r1 <= 1e-6 || r1 <= r0 + 1e-6 {
        return;
    }

    if sweep >= TWO_PI - 1e-5 {
        let mid = start_a + PI;
        let (ox0, oy0) = polar(cx, cy, r1, start_a);
        let (oxm, oym) = polar(cx, cy, r1, mid);
        out.push_str("M ");
        fmt_num(out, ox0);
        out.push(',');
        fmt_num(out, oy0);
        push_arc(out, r1, false, true, oxm, oym);
        push_arc(out, r1, false, true, ox0, oy0);
        out.push_str(" Z");
        if r0 > 1e-6 {
            let (ix0, iy0) = polar(cx, cy, r0, start_a);
            let (ixm, iym) = polar(cx, cy, r0, mid);
            out.push_str(" M ");
            fmt_num(out, ix0);
            out.push(',');
            fmt_num(out, iy0);
            push_arc(out, r0, false, false, ixm, iym);
            push_arc(out, r0, false, false, ix0, iy0);
            out.push_str(" Z");
        }
        return;
    }

    let large = sweep > PI;
    let (ox0, oy0) = polar(cx, cy, r1, start_a);
    let (ox1, oy1) = polar(cx, cy, r1, end_a);

    out.push_str("M ");
    fmt_num(out, ox0);
    out.push(',');
    fmt_num(out, oy0);
    push_arc(out, r1, large, true, ox1, oy1);
    if r0 > 1e-6 {
        let (ix1, iy1) = polar(cx, cy, r0, end_a);
        let (ix0, iy0) = polar(cx, cy, r0, start_a);
        out.push_str(" L ");
        fmt_num(out, ix1);
        out.push(',');
        fmt_num(out, iy1);
        push_arc(out, r0, large, false, ix0, iy0);
    } else {
        out.push_str(" L ");
        fmt_num(out, cx);
        out.push(',');
        fmt_num(out, cy);
    }
    out.push_str(" Z");
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn write_ribbon_path(
    out: &mut String,
    cx: f64,
    cy: f64,
    r: f64,
    is_self: bool,
    sa0: f64,
    sa1: f64,
    ta0: f64,
    ta1: f64,
) {
    if r <= 1e-6 {
        return;
    }
    let (sx0, sy0) = polar(cx, cy, r, sa0);
    let (sx1, sy1) = polar(cx, cy, r, sa1);
    let s_sweep = sa1 - sa0;

    out.push_str("M ");
    fmt_num(out, sx0);
    out.push(',');
    fmt_num(out, sy0);

    let full_s = s_sweep >= TWO_PI - 1e-5;
    if full_s {
        let (sxm, sym) = polar(cx, cy, r, sa0 + PI);
        push_arc(out, r, false, true, sxm, sym);
        push_arc(out, r, false, true, sx1, sy1);
    } else if s_sweep > 1e-6 {
        push_arc(out, r, s_sweep > PI, true, sx1, sy1);
    }

    if is_self {
        if !full_s {
            push_quad(out, cx, cy, sx0, sy0);
        }
        out.push_str(" Z");
        return;
    }

    let (tx0, ty0) = polar(cx, cy, r, ta0);
    let (tx1, ty1) = polar(cx, cy, r, ta1);
    let t_sweep = ta1 - ta0;

    push_quad(out, cx, cy, tx0, ty0);
    if t_sweep >= TWO_PI - 1e-5 {
        let (txm, tym) = polar(cx, cy, r, ta0 + PI);
        push_arc(out, r, false, true, txm, tym);
        push_arc(out, r, false, true, tx1, ty1);
    } else if t_sweep > 1e-6 {
        push_arc(out, r, t_sweep > PI, true, tx1, ty1);
    }
    push_quad(out, cx, cy, sx0, sy0);
    out.push_str(" Z");
}

#[inline(never)]
fn push_arc(out: &mut String, r: f64, large_arc: bool, sweep_cw: bool, x: f64, y: f64) {
    out.push_str(" A ");
    fmt_num(out, r);
    out.push(',');
    fmt_num(out, r);
    out.push_str(if large_arc { " 0 1," } else { " 0 0," });
    out.push(if sweep_cw { '1' } else { '0' });
    out.push(' ');
    fmt_num(out, x);
    out.push(',');
    fmt_num(out, y);
}

fn push_quad(out: &mut String, qx: f64, qy: f64, x: f64, y: f64) {
    out.push_str(" Q ");
    fmt_num(out, qx);
    out.push(',');
    fmt_num(out, qy);
    out.push(' ');
    fmt_num(out, x);
    out.push(',');
    fmt_num(out, y);
}
