//! The hidden mode's trigger: a downward slide along a screen edge.

/// How far the mouse must travel, in unscaled pixels, and how long it may take.
const TRAVEL: f32 = 140.0;
const TIME_LIMIT: f32 = 1.2;
/// Hands wobble, so a small move back up doesn't cancel the slide.
const WOBBLE: f32 = 12.0;

#[derive(Default)]
pub struct EdgeSwipe {
    start: Option<(f32, f32)>,
    lowest: f32,
}

impl EdgeSwipe {
    /// Feed the mouse position regularly. `y` is in unscaled pixels and `time` in seconds.
    /// Returns true once per completed slide.
    pub fn update(&mut self, at_edge: bool, y: f32, time: f32) -> bool {
        if !at_edge {
            self.start = None;
            return false;
        }
        let restart = match self.start {
            None => true,
            Some((_, began)) => y < self.lowest - WOBBLE || time - began > TIME_LIMIT,
        };
        if restart {
            self.start = Some((y, time));
            self.lowest = y;
            return false;
        }
        self.lowest = self.lowest.max(y);
        let done = self.start.is_some_and(|(top, _)| y - top >= TRAVEL);
        if done {
            self.start = None;
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slide(points: &[(bool, f32, f32)]) -> bool {
        let mut swipe = EdgeSwipe::default();
        points.iter().any(|&(edge, y, t)| swipe.update(edge, y, t))
    }

    #[test]
    fn a_slide_down_the_edge_triggers() {
        assert!(slide(&[(true, 100.0, 0.0), (true, 180.0, 0.1), (true, 175.0, 0.2), (true, 250.0, 0.3)]));
    }

    #[test]
    fn other_moves_do_not() {
        assert!(!slide(&[(true, 300.0, 0.0), (true, 200.0, 0.1), (true, 100.0, 0.2)]), "upwards");
        assert!(!slide(&[(true, 100.0, 0.0), (true, 100.0, 0.5), (true, 110.0, 1.0)]), "resting");
        assert!(!slide(&[(true, 100.0, 0.0), (false, 180.0, 0.1), (true, 250.0, 0.2)]), "leaving");
        assert!(!slide(&[(true, 0.0, 0.0), (true, 80.0, 1.0), (true, 160.0, 2.0)]), "too slow");
    }
}
