//! Typed observations for timers, keyboard shortcuts and visibility.
//! Actual handles, browser clocks and native cancellation stay in the host.
use super::*;

fn number(r: &mut Reader<'_>) -> Result<f64, i32> {
    Ok(f64::from_le_bytes(r.number()?))
}

fn countdown(
    same: bool,
    was_paused: bool,
    was_fired: bool,
    prior: f64,
    elapsed: f64,
    ms: f64,
) -> (f64, bool) {
    if !same {
        return (ms.max(0.0), false);
    }
    if was_paused || was_fired {
        return (prior, was_fired);
    }
    ((prior - elapsed.max(0.0)).max(0.0), false)
}

fn shortcut(flags: u8, expected: u8, actual: u8, key: &str, pressed: &str) -> bool {
    flags == 1 && expected == actual && key.to_lowercase() == pressed.to_lowercase()
}

pub(super) fn timed(kind: u8, mut r: Reader<'_>, out: &mut Vec<u8>) -> Result<u16, i32> {
    match kind {
        COUNTDOWN => {
            let same = r.byte()? != 0;
            let was_paused = r.byte()? != 0;
            let was_fired = r.byte()? != 0;
            let paused = r.byte()? != 0;
            let (remaining, fired) = countdown(
                same,
                was_paused,
                was_fired,
                number(&mut r)?,
                number(&mut r)?,
                number(&mut r)?,
            );
            out.extend(remaining.to_le_bytes());
            out.push(u8::from(fired));
            out.extend(
                if fired || paused {
                    -1.0
                } else {
                    remaining.ceil()
                }
                .to_le_bytes(),
            );
        }
        ONCE_DELAY => {
            let repeated = r.byte()? != 0;
            let ms = number(&mut r)?;
            out.extend(if repeated { -1.0 } else { ms.max(0.0) }.to_le_bytes());
        }
        CLOCK_INTERVAL => {
            let ms = number(&mut r)?;
            out.extend(
                if ms == 0.0 || ms.is_nan() {
                    60000.0
                } else {
                    ms.max(1000.0)
                }
                .to_le_bytes(),
            );
        }
        SHORTCUT => out.push(u8::from(shortcut(
            r.byte()?,
            r.byte()?,
            r.byte()?,
            r.text()?,
            r.text()?,
        ))),
        VISIBILITY => {
            let enabled = r.byte()? != 0;
            let threshold = number(&mut r)?;
            out.push(u8::from(enabled && (0.0..=1.0).contains(&threshold)));
        }
        INTERSECTION => {
            let threshold = number(&mut r)?;
            let mut last = r.byte()?;
            while !r.0.is_empty() {
                let intersecting = r.byte()? != 0;
                let ratio = number(&mut r)?;
                let visible = u8::from(intersecting && ratio >= threshold);
                if visible != last {
                    out.push(visible);
                    last = visible;
                }
            }
        }
        _ => return Err(ERR_INVALID_TAG),
    }
    r.end()?;
    Ok(WORK)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserve_countdown_only_for_same_token_and_duration() {
        assert_eq!(countdown(true, false, false, 60., 20., 100.), (40., false));
        assert_eq!(countdown(true, true, false, 60., 20., 100.), (60., false));
        assert_eq!(countdown(true, false, true, 0., 20., 100.), (0., true));
        assert_eq!(countdown(false, false, true, 0., 20., 100.), (100., false));
        assert_eq!(countdown(true, false, false, 60., -1., 100.), (60., false));
    }
    #[test]
    fn shortcut_requires_eligible_unconsumed_event() {
        assert!(shortcut(1, 3, 3, "s", "S"));
        assert!(!shortcut(1, 3, 1, "s", "S"));
        for flags in [0, 3, 5, 9, 17] {
            assert!(!shortcut(flags, 3, 3, "s", "S"));
        }
    }
    #[test]
    fn visibility_coalesces_across_callbacks() {
        let mut bytes = 0.5f64.to_le_bytes().to_vec();
        bytes.push(0);
        for ratio in [0.0f64, 0.3, 0.5, 0.8, 0.1] {
            bytes.push(1);
            bytes.extend(ratio.to_le_bytes());
        }
        let mut out = Vec::new();
        timed(INTERSECTION, Reader(&bytes), &mut out).unwrap();
        assert_eq!(out, [1, 0]);
    }
}
