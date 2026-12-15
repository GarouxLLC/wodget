//! Deterministic local geographic projection, Ramer-Douglas-Peucker
//! simplification, and automatic `fit_extent` viewport scaling engine.

use std::f64::consts::PI;

use layout_cap_abi::{CapError, JsonVal, JsonWriter, fmt_num};

pub const MAX_FEATURES: usize = 1_000;
pub const MAX_VERTICES: usize = 50_000;
const MAX_RDP_EVALS: usize = 2_000_000;

const DEG_TO_RAD: f64 = PI / 180.0;
const EPS: f64 = 1e-9;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Projection {
    Mercator,
    AlbersUsa,
    EqualEarth,
    Orthographic,
}

#[derive(Clone, Copy)]
struct Pt {
    x: f64,
    y: f64,
}

struct Feature<'a> {
    id: &'a str,
    rings: Vec<Vec<Pt>>,
}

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
fn cos_f64(x: f64) -> f64 {
    sin_f64(x + FRAC_PI_2)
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

pub fn handle(_op_id: u32, input: &JsonVal, out: &mut JsonWriter) -> Result<(), CapError> {
    if input.as_object().is_none() {
        return Err(CapError::invalid("geo_project input must be an object"));
    }

    let width = input.req_f64("width")?;
    let height = input.req_f64("height")?;
    if width <= 0.0 || height <= 0.0 {
        return Err(CapError::invalid("width and height must be positive"));
    }

    let projection = match input.opt_str("projection")?.unwrap_or("equal_earth") {
        "mercator" => Projection::Mercator,
        "albers_usa" => Projection::AlbersUsa,
        "equal_earth" => Projection::EqualEarth,
        "orthographic" => Projection::Orthographic,
        _ => {
            return Err(CapError::invalid(
                "projection must be 'mercator', 'albers_usa', 'equal_earth', or 'orthographic'",
            ));
        }
    };

    let padding = input.opt_f64("padding")?.unwrap_or(0.0);
    let simplify_tol = input.opt_f64("simplify_tolerance")?.unwrap_or(0.0);
    if padding < 0.0 || simplify_tol < 0.0 {
        return Err(CapError::invalid(
            "padding and simplify_tolerance must be non-negative",
        ));
    }

    let center_lon = input.opt_f64("center_lon")?.unwrap_or(0.0);
    let center_lat = input.opt_f64("center_lat")?.unwrap_or(0.0);
    let fit_extent = input.opt_bool("fit_extent")?.unwrap_or(true);

    let features_json = input.req_array("features")?;
    if features_json.len() > MAX_FEATURES {
        return Err(CapError::budget(
            "feature count exceeds max_features (1000)",
        ));
    }

    let mut total_vertices = 0usize;
    let mut features: Vec<Feature<'_>> = Vec::with_capacity(features_json.len());

    for entry in features_json {
        if entry.as_object().is_none() {
            return Err(CapError::invalid("each feature must be an object"));
        }
        let id = entry.req_str("id")?;
        let mut rings: Vec<Vec<Pt>> = Vec::new();

        if let Some(rings_json) = entry.opt_array("rings")? {
            for ring_val in rings_json {
                let ring = parse_ring(ring_val, &mut total_vertices)?;
                rings.push(ring);
            }
        } else if let Some(polys_json) = entry.opt_array("polygons")? {
            for poly_val in polys_json {
                let Some(poly_rings) = poly_val.as_array() else {
                    return Err(CapError::invalid("each polygon must be an array of rings"));
                };
                for ring_val in poly_rings {
                    let ring = parse_ring(ring_val, &mut total_vertices)?;
                    rings.push(ring);
                }
            }
        } else {
            return Err(CapError::invalid(
                "each feature requires 'rings' or 'polygons'",
            ));
        }

        features.push(Feature { id, rings });
    }

    let mut view_box = String::with_capacity(32);
    view_box.push_str("0 0 ");
    fmt_num(&mut view_box, width);
    view_box.push(' ');
    fmt_num(&mut view_box, height);

    if features.is_empty() || total_vertices == 0 {
        out.begin_obj();
        out.field_str("view_box", &view_box);
        out.field_obj("bounds");
        out.field_num("min_x", 0.0);
        out.field_num("min_y", 0.0);
        out.field_num("max_x", width);
        out.field_num("max_y", height);
        out.end_obj();
        out.field_arr("features");
        for feat in &features {
            out.begin_obj();
            out.field_str("id", feat.id);
            out.field_str("path_d", "");
            out.field_num("cx", 0.0);
            out.field_num("cy", 0.0);
            out.end_obj();
        }
        out.end_arr();
        out.end_obj();
        return Ok(());
    }

    // 1. Project every vertex and compute projected bounding box.
    let mut p_min_x = f64::INFINITY;
    let mut p_min_y = f64::INFINITY;
    let mut p_max_x = f64::NEG_INFINITY;
    let mut p_max_y = f64::NEG_INFINITY;

    for feat in &mut features {
        for ring in &mut feat.rings {
            for pt in ring.iter_mut() {
                let (px, py) = project_point(projection, pt.x, pt.y, center_lon, center_lat);
                if !px.is_finite() || !py.is_finite() {
                    return Err(CapError::invalid("projected coordinate overflow"));
                }
                pt.x = px;
                pt.y = py;
                if px < p_min_x {
                    p_min_x = px;
                }
                if px > p_max_x {
                    p_max_x = px;
                }
                if py < p_min_y {
                    p_min_y = py;
                }
                if py > p_max_y {
                    p_max_y = py;
                }
            }
        }
    }

    // 2. Compute isotropic fit_extent transform into viewport coordinates.
    let pad_x = padding.min(width * 0.45);
    let pad_y = padding.min(height * 0.45);
    let avail_w = (width - 2.0 * pad_x).max(0.0);
    let avail_h = (height - 2.0 * pad_y).max(0.0);

    let (scale, tx, ty) = if fit_extent {
        let dx = p_max_x - p_min_x;
        let dy = p_max_y - p_min_y;
        let sum_x = p_min_x + p_max_x;
        let sum_y = p_min_y + p_max_y;
        if !dx.is_finite() || !dy.is_finite() || !sum_x.is_finite() || !sum_y.is_finite() {
            return Err(CapError::invalid("projected bounding span overflow"));
        }
        let s = if dx <= EPS && dy <= EPS {
            1.0
        } else if dx <= EPS {
            avail_h / dy
        } else if dy <= EPS {
            avail_w / dx
        } else {
            (avail_w / dx).min(avail_h / dy)
        };
        let cx_p = 0.5 * sum_x;
        let cy_p = 0.5 * sum_y;
        let res = (s, width * 0.5 - cx_p * s, height * 0.5 - cy_p * s);
        if !res.0.is_finite() || !res.1.is_finite() || !res.2.is_finite() {
            return Err(CapError::invalid("viewport transform overflow"));
        }
        res
    } else {
        let s = avail_w.min(avail_h) / (2.0 * PI);
        (s, width * 0.5, height * 0.5)
    };

    // 3. Transform into viewport pixels, simplify via RDP, and compute final bounds.
    let mut out_min_x = f64::INFINITY;
    let mut out_min_y = f64::INFINITY;
    let mut out_max_x = f64::NEG_INFINITY;
    let mut out_max_y = f64::NEG_INFINITY;
    let mut rdp_evals = 0usize;

    for feat in &mut features {
        for ring in &mut feat.rings {
            for pt in ring.iter_mut() {
                pt.x = pt.x * scale + tx;
                pt.y = pt.y * scale + ty;
                if !pt.x.is_finite() || !pt.y.is_finite() {
                    return Err(CapError::invalid("viewport coordinate overflow"));
                }
            }
            if simplify_tol > 0.0 && ring.len() > 3 {
                *ring = simplify_rdp(ring, simplify_tol, &mut rdp_evals);
            }
            for pt in ring.iter() {
                if pt.x < out_min_x {
                    out_min_x = pt.x;
                }
                if pt.x > out_max_x {
                    out_max_x = pt.x;
                }
                if pt.y < out_min_y {
                    out_min_y = pt.y;
                }
                if pt.y > out_max_y {
                    out_max_y = pt.y;
                }
            }
        }
    }

    if !out_min_x.is_finite() {
        out_min_x = 0.0;
        out_min_y = 0.0;
        out_max_x = width;
        out_max_y = height;
    }

    // 4. Emit view_box, bounds, and per-feature SVG path_d + visual centroid.
    out.begin_obj();
    out.field_str("view_box", &view_box);
    out.field_obj("bounds");
    out.field_num("min_x", out_min_x);
    out.field_num("min_y", out_min_y);
    out.field_num("max_x", out_max_x);
    out.field_num("max_y", out_max_y);
    out.end_obj();

    out.field_arr("features");
    let mut path_buf = String::with_capacity(256);
    for feat in &features {
        path_buf.clear();
        for ring in &feat.rings {
            append_ring_svg(&mut path_buf, ring);
        }
        let (cx, cy) = feature_centroid(&feat.rings);
        out.begin_obj();
        out.field_str("id", feat.id);
        out.field_str("path_d", &path_buf);
        out.field_num("cx", cx);
        out.field_num("cy", cy);
        out.end_obj();
    }
    out.end_arr();
    out.end_obj();

    Ok(())
}

fn parse_ring(ring_val: &JsonVal, total_vertices: &mut usize) -> Result<Vec<Pt>, CapError> {
    let Some(pts_json) = ring_val.as_array() else {
        return Err(CapError::invalid("each ring must be an array of points"));
    };
    let Some(next_total) = total_vertices.checked_add(pts_json.len()) else {
        return Err(CapError::budget(
            "vertex count exceeds max_vertices (50000)",
        ));
    };
    if next_total > MAX_VERTICES {
        return Err(CapError::budget(
            "vertex count exceeds max_vertices (50000)",
        ));
    }
    *total_vertices = next_total;

    let mut ring = Vec::with_capacity(pts_json.len());
    for pt_val in pts_json {
        let (lon, lat) = if let Some(pair) = pt_val.as_array() {
            if pair.len() < 2 {
                return Err(CapError::invalid("point array must have [lon, lat]"));
            }
            let x = pair
                .first()
                .and_then(JsonVal::as_f64)
                .ok_or_else(|| CapError::invalid("point lon must be a finite number"))?;
            let y = pair
                .get(1)
                .and_then(JsonVal::as_f64)
                .ok_or_else(|| CapError::invalid("point lat must be a finite number"))?;
            (x, y)
        } else if pt_val.as_object().is_some() {
            let x = if let Some(v) = pt_val.opt_f64("lon")? {
                v
            } else {
                pt_val.req_f64("x")?
            };
            let y = if let Some(v) = pt_val.opt_f64("lat")? {
                v
            } else {
                pt_val.req_f64("y")?
            };
            (x, y)
        } else {
            return Err(CapError::invalid(
                "each vertex must be [lon, lat] or {lon, lat}",
            ));
        };
        ring.push(Pt { x: lon, y: lat });
    }
    Ok(ring)
}

#[inline(never)]
fn project_point(
    proj: Projection,
    lon_deg: f64,
    lat_deg: f64,
    center_lon: f64,
    center_lat: f64,
) -> (f64, f64) {
    match proj {
        Projection::Mercator => {
            let lam = (lon_deg - center_lon) * DEG_TO_RAD;
            let phi = clamp_f64(lat_deg, -85.051129, 85.051129) * DEG_TO_RAD;
            let a = 0.25 * PI + 0.5 * phi;
            let y = -((sin_f64(a) / cos_f64(a)).ln());
            (lam, y)
        }
        Projection::AlbersUsa => project_albers_usa(lon_deg, lat_deg),
        Projection::EqualEarth => {
            const A1: f64 = 1.340264;
            const A2: f64 = -0.081106;
            const A3: f64 = 0.000893;
            const A4: f64 = 0.003796;
            const SQRT3: f64 = 1.7320508075688772;
            const M: f64 = 0.8660254037844386;

            let lam = (lon_deg - center_lon) * DEG_TO_RAD;
            let phi = clamp_f64(lat_deg, -90.0, 90.0) * DEG_TO_RAD;
            let theta = clamp_f64(M * sin_f64(phi), -1.0, 1.0).asin();
            let t2 = theta * theta;
            let t6 = t2 * t2 * t2;
            let denom = 3.0 * (A1 + 3.0 * A2 * t2 + t6 * (7.0 * A3 + 9.0 * A4 * t2));
            let x = (2.0 * SQRT3 * lam * cos_f64(theta)) / denom;
            let y = -(theta * (A1 + A2 * t2 + t6 * (A3 + A4 * t2)));
            (x, y)
        }
        Projection::Orthographic => {
            let phi0 = clamp_f64(center_lat, -90.0, 90.0) * DEG_TO_RAD;
            let phi = clamp_f64(lat_deg, -90.0, 90.0) * DEG_TO_RAD;
            let dlam = (lon_deg - center_lon) * DEG_TO_RAD;
            let sp0 = sin_f64(phi0);
            let cp0 = cos_f64(phi0);
            let sp = sin_f64(phi);
            let cp = cos_f64(phi);
            let cd = cos_f64(dlam);
            let cos_c = sp0 * sp + cp0 * cp * cd;
            let mut x = cp * sin_f64(dlam);
            let mut y = -(cp0 * sp - sp0 * cp * cd);
            if cos_c < 0.0 {
                let len = (x * x + y * y).sqrt();
                if len > EPS {
                    x /= len;
                    y /= len;
                } else {
                    x = 1.0;
                    y = 0.0;
                }
            }
            (x, y)
        }
    }
}

#[inline(never)]
fn project_albers_usa(lon_deg: f64, lat_deg: f64) -> (f64, f64) {
    // Alaska inset (including Aleutian islands across the antimeridian).
    if lat_deg > 50.0 && (lon_deg < -125.0 || lon_deg > 170.0) {
        let ak_lon = if lon_deg > 170.0 {
            lon_deg - 360.0
        } else {
            lon_deg
        };
        let (x, y) = albers_conic(ak_lon, lat_deg, 55.0, 65.0, -154.0, 50.0);
        return (x * 0.35 - 0.30, y * 0.35 + 0.22);
    }
    // Hawaii inset.
    if lat_deg < 30.0 && lon_deg < -145.0 {
        let (x, y) = albers_conic(lon_deg, lat_deg, 8.0, 18.0, -157.0, 13.0);
        return (x - 0.14, y + 0.22);
    }
    // Lower 48 (CONUS).
    albers_conic(lon_deg, lat_deg, 29.5, 45.5, -96.0, 38.7)
}

#[inline(never)]
fn albers_conic(
    lon_deg: f64,
    lat_deg: f64,
    phi1_deg: f64,
    phi2_deg: f64,
    lon0_deg: f64,
    lat0_deg: f64,
) -> (f64, f64) {
    let phi1 = phi1_deg * DEG_TO_RAD;
    let phi2 = phi2_deg * DEG_TO_RAD;
    let phi0 = lat0_deg * DEG_TO_RAD;
    let lam0 = lon0_deg * DEG_TO_RAD;
    let sp1 = sin_f64(phi1);
    let cp1 = cos_f64(phi1);
    let n = 0.5 * (sp1 + sin_f64(phi2));
    let c = cp1 * cp1 + 2.0 * n * sp1;
    let rho0 = (c - 2.0 * n * sin_f64(phi0)).max(0.0).sqrt() / n;
    let phi = clamp_f64(lat_deg, -89.9, 89.9) * DEG_TO_RAD;
    let lam = lon_deg * DEG_TO_RAD;
    let rho = (c - 2.0 * n * sin_f64(phi)).max(0.0).sqrt() / n;
    let theta = n * (lam - lam0);
    (rho * sin_f64(theta), -(rho0 - rho * cos_f64(theta)))
}

fn simplify_rdp(ring: &[Pt], tol: f64, evals: &mut usize) -> Vec<Pt> {
    let mut m = ring.len();
    if m >= 2
        && let (Some(first), Some(last)) = (ring.first(), ring.last())
        && (first.x - last.x).abs() <= EPS
        && (first.y - last.y).abs() <= EPS
    {
        m -= 1;
    }
    if m <= 3 {
        return ring.get(..m).unwrap_or(ring).to_vec();
    }

    let tol2 = tol * tol;
    let mut keep = vec![false; m];
    if let Some(s) = keep.first_mut() {
        *s = true;
    }
    if let Some(e) = keep.get_mut(m - 1) {
        *e = true;
    }

    let fallback_stride = (m / 512).max(1);
    let mut stack: Vec<(usize, usize)> = Vec::with_capacity(64);
    stack.push((0, m - 1));

    while let Some((start, end)) = stack.pop() {
        if end <= start + 1 {
            continue;
        }
        // Bound worst-case O(N^2) RDP evaluations deterministically.
        if *evals >= MAX_RDP_EVALS {
            let mut idx = start.saturating_add(fallback_stride);
            while idx < end {
                if let Some(slot) = keep.get_mut(idx) {
                    *slot = true;
                }
                idx = idx.saturating_add(fallback_stride);
            }
            continue;
        }
        let Some(&a) = ring.get(start) else {
            continue;
        };
        let Some(&b) = ring.get(end) else {
            continue;
        };
        *evals = evals.saturating_add(end - start - 1);
        let mut best_idx = start;
        let mut best_d2 = -1.0_f64;
        for idx in (start + 1)..end {
            if let Some(&p) = ring.get(idx) {
                let d2 = point_seg_dist2(p, a, b);
                if d2 > best_d2 {
                    best_d2 = d2;
                    best_idx = idx;
                }
            }
        }
        if best_d2 > tol2 && best_idx > start && best_idx < end {
            if let Some(slot) = keep.get_mut(best_idx) {
                *slot = true;
            }
            stack.push((start, best_idx));
            stack.push((best_idx, end));
        }
    }

    let mut out = Vec::with_capacity(m);
    for (idx, &k) in keep.iter().enumerate() {
        if k && let Some(&p) = ring.get(idx) {
            out.push(p);
        }
    }

    // Preserve a valid polygon (>= 3 vertices) if aggressive tolerance reduced it to 2.
    if out.len() < 3 && m >= 3 {
        let a = ring.first().copied().unwrap_or(Pt { x: 0.0, y: 0.0 });
        let b = ring.get(m - 1).copied().unwrap_or(a);
        let mut best_idx = 1usize;
        let mut best_d2 = -1.0_f64;
        for idx in 1..(m - 1) {
            if let Some(&p) = ring.get(idx) {
                let d2 = point_seg_dist2(p, a, b);
                if d2 > best_d2 {
                    best_d2 = d2;
                    best_idx = idx;
                }
            }
        }
        if let Some(&mid) = ring.get(best_idx) {
            out.clear();
            out.push(a);
            out.push(mid);
            out.push(b);
        }
    }
    out
}

#[inline(always)]
fn point_seg_dist2(p: Pt, a: Pt, b: Pt) -> f64 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len2 = dx * dx + dy * dy;
    if len2 <= 1e-12 {
        let ex = p.x - a.x;
        let ey = p.y - a.y;
        return ex * ex + ey * ey;
    }
    let t = clamp_f64(((p.x - a.x) * dx + (p.y - a.y) * dy) / len2, 0.0, 1.0);
    let px = a.x + t * dx;
    let py = a.y + t * dy;
    let ex = p.x - px;
    let ey = p.y - py;
    ex * ex + ey * ey
}

fn append_ring_svg(out: &mut String, ring: &[Pt]) {
    let mut m = ring.len();
    if m >= 2
        && let (Some(first), Some(last)) = (ring.first(), ring.last())
        && (first.x - last.x).abs() <= EPS
        && (first.y - last.y).abs() <= EPS
    {
        m -= 1;
    }
    if m == 0 {
        return;
    }
    if !out.is_empty() {
        out.push(' ');
    }
    for (i, pt) in ring.iter().take(m).enumerate() {
        if i == 0 {
            out.push_str("M ");
        } else {
            out.push_str(" L ");
        }
        fmt_num(out, pt.x);
        out.push(',');
        fmt_num(out, pt.y);
    }
    if m >= 3 {
        out.push_str(" Z");
    }
}

fn feature_centroid(rings: &[Vec<Pt>]) -> (f64, f64) {
    let mut best_abs_area = -1.0_f64;
    let mut best_c = (0.0_f64, 0.0_f64);
    let mut sum_x = 0.0_f64;
    let mut sum_y = 0.0_f64;
    let mut count = 0usize;

    for ring in rings {
        let n = ring.len();
        for pt in ring {
            sum_x += pt.x;
            sum_y += pt.y;
            count += 1;
        }
        if n < 3 {
            continue;
        }
        let mut area2 = 0.0_f64;
        let mut cx_acc = 0.0_f64;
        let mut cy_acc = 0.0_f64;
        for i in 0..n {
            if let (Some(&p0), Some(&p1)) = (ring.get(i), ring.get((i + 1) % n)) {
                let cross = p0.x * p1.y - p1.x * p0.y;
                area2 += cross;
                cx_acc += (p0.x + p1.x) * cross;
                cy_acc += (p0.y + p1.y) * cross;
            }
        }
        let abs_area = area2.abs();
        if abs_area > EPS && abs_area > best_abs_area {
            best_abs_area = abs_area;
            best_c = (cx_acc / (3.0 * area2), cy_acc / (3.0 * area2));
        }
    }

    if best_abs_area > EPS {
        best_c
    } else if count > 0 {
        (sum_x / count as f64, sum_y / count as f64)
    } else {
        (0.0, 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_f64_handles_nan_and_infinities() {
        assert_eq!(clamp_f64(f64::NAN, -1.0, 1.0), -1.0);
        assert_eq!(clamp_f64(f64::NEG_INFINITY, -1.0, 1.0), -1.0);
        assert_eq!(clamp_f64(f64::INFINITY, -1.0, 1.0), 1.0);
        assert_eq!(clamp_f64(0.25, -1.0, 1.0), 0.25);
    }

    #[test]
    fn simplify_rdp_adversarial_50k_alternating_ring_bounded() {
        // Adversarial monotone sawtooth with 50,000 vertices where the farthest point
        // from each chord sits near the boundary, triggering O(N^2) without an eval budget.
        let mut ring = Vec::with_capacity(MAX_VERTICES);
        for i in 0..MAX_VERTICES {
            let x = i as f64;
            let y = if i % 2 == 0 {
                0.0
            } else {
                // Strictly decreasing spike height forces splits at start + 1 every step.
                1000.0 - (i as f64) * 0.01
            };
            ring.push(Pt { x, y });
        }
        let mut evals = 0usize;
        let out = simplify_rdp(&ring, 0.001, &mut evals);
        assert!(out.len() >= 3 && out.len() <= MAX_VERTICES);
        assert!(
            evals <= MAX_RDP_EVALS + MAX_VERTICES,
            "RDP exceeded eval budget: evals={evals}"
        );
    }
}
