pub const EDGE: f64 = 32.;
pub const SPEED: f64 = 600.;
pub const MAX_ELAPSED: f64 = 0.05;
pub fn displacement(distance_from_edge: f64, elapsed_seconds: f64) -> f64 {
    ((EDGE - distance_from_edge) / EDGE).clamp(0., 1.)
        * SPEED
        * elapsed_seconds.clamp(0., MAX_ELAPSED)
}
pub fn distribute(request: f64, capacities: &[f64]) -> Vec<f64> {
    let mut remaining = request.max(0.);
    capacities
        .iter()
        .map(|c| {
            let used = remaining.min(c.max(0.));
            remaining -= used;
            used
        })
        .collect()
}
pub(crate) fn emit() -> String {
    format!("const dragScrollPolicy={{edge:{EDGE},speed:{SPEED},maxElapsed:{MAX_ELAPSED}}};")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn time_and_capacity() {
        let a = (0..60).map(|_| displacement(0., 1. / 60.)).sum::<f64>();
        let b = (0..120).map(|_| displacement(0., 1. / 120.)).sum::<f64>();
        assert!((a - b).abs() < 0.001);
        assert_eq!(displacement(0., 5.), 30.);
        assert_eq!(distribute(20., &[7., 8., 50.]), vec![7., 8., 5.]);
        assert_eq!(displacement(32., 0.01), 0.);
    }
}
