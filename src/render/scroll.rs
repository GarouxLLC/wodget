//! Pure bounded vertical alignment, independent of DOM measurement and effects.
#[derive(Clone, Copy, Debug)]
pub enum Block {
    Start,
    Center,
    End,
    Nearest,
}

/// All coordinates are in the registered scroller's content space. Invalid
/// browser geometry fails before issuing a scroll; rounding stays browser-owned.
pub fn position(
    current: f64,
    start: f64,
    height: f64,
    viewport: f64,
    extent: f64,
    block: Block,
) -> Option<f64> {
    if [current, start, height, viewport, extent]
        .iter()
        .any(|n| !n.is_finite())
        || current < 0.0
        || height < 0.0
        || viewport <= 0.0
        || extent < viewport
    {
        return None;
    }
    let end = start + height - viewport;
    let target = match block {
        Block::Start => start,
        Block::Center => start + (height - viewport) / 2.0,
        Block::End => end,
        Block::Nearest => {
            if start >= current && end <= current || start <= current && end >= current {
                current
            } else if (start - current).abs() < (end - current).abs() {
                start
            } else {
                end
            }
        }
    };
    target
        .is_finite()
        .then(|| target.clamp(0.0, extent - viewport))
}

pub(crate) const SOURCE: &str = r#"
function scrollPosition(current,start,height,viewport,extent,block){
 if(![current,start,height,viewport,extent].every(Number.isFinite)||current<0||height<0||viewport<=0||extent<viewport)fail('VALUE_REJECTED');
 const end=start+height-viewport;
 let target=block==='start'?start:block==='center'?start+(height-viewport)/2:block==='end'?end:block==='nearest'?(start>=current&&end<=current||start<=current&&end>=current?current:Math.abs(start-current)<Math.abs(end-current)?start:end):NaN;
 if(!Number.isFinite(target))fail('VALUE_REJECTED');return Math.max(0,Math.min(target,extent-viewport));
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alignment_clamps_and_nearest_preserves_visible_or_spanning_targets() {
        for (start, height, block, expected) in [
            (250., 20., Block::Start, 250.),
            (250., 20., Block::Center, 210.),
            (250., 20., Block::End, 170.),
            (250., 20., Block::Nearest, 170.),
            (110., 20., Block::Nearest, 100.),
            (50., 200., Block::Nearest, 100.),
            (-20., 10., Block::Start, 0.),
            (999., 20., Block::End, 400.),
        ] {
            assert_eq!(
                position(100., start, height, 100., 500., block),
                Some(expected)
            );
        }
        for values in [
            [0., 0., 0., 0., 0.],
            [0., 0., 1., 100., 99.],
            [0., f64::NAN, 1., 100., 500.],
            [0., f64::MAX, f64::MAX, 100., 500.],
        ] {
            assert!(
                position(
                    values[0],
                    values[1],
                    values[2],
                    values[3],
                    values[4],
                    Block::Center
                )
                .is_none()
            );
        }
    }
}
