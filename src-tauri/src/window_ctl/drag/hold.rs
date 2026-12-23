//! What a drag aims at: holding a memo still over a target, and which card the pointer is on.
//! Nothing here touches a window, so every platform tests it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How long the pointer rests on a target before the drop counts.
const HOLD: Duration = Duration::from_millis(750);
/// The pointer may move this far, in pixels on each axis, and still count as resting.
const STILL_RADIUS: i32 = 10;

/// The target a dragged memo is held over: a memo to stack on, or a tab.
pub(super) struct Hold {
    pub(super) target: String,
    anchor: (i32, i32),
    since: Instant,
    pub(super) ready: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// The pointer came onto this target. The one it was on before is given back.
    Started(Option<String>),
    /// Nothing to show: still waiting, or ready since an earlier step.
    Held,
    /// The pointer has now rested long enough. Reported once.
    Ready,
}

/// One step of the drag loop with the pointer over `target`.
pub(super) fn hold_over(
    holds: &mut HashMap<String, Hold>,
    guest: &str,
    target: &str,
    cursor: (i32, i32),
    now: Instant,
) -> Step {
    if let Some(hold) = holds.get_mut(guest).filter(|hold| hold.target == target) {
        if hold.ready {
            return Step::Held;
        }
        let moved = (cursor.0 - hold.anchor.0).abs() > STILL_RADIUS
            || (cursor.1 - hold.anchor.1).abs() > STILL_RADIUS;
        if moved {
            hold.anchor = cursor;
            hold.since = now;
            return Step::Held;
        }
        if now.duration_since(hold.since) >= HOLD {
            hold.ready = true;
            return Step::Ready;
        }
        return Step::Held;
    }
    let previous = holds.insert(
        guest.to_string(),
        Hold {
            target: target.to_string(),
            anchor: cursor,
            since: now,
            ready: false,
        },
    );
    Step::Started(previous.map(|hold| hold.target))
}

/// How far the pointer is from the middle of a card, squared. Nothing when it is not well inside:
/// the edge of a card does not count. `card` is x, y, width and height in pixels.
pub(super) fn distance_inside(
    cursor: (i32, i32),
    card: (i32, i32, i32, i32),
    scale: f64,
) -> Option<i64> {
    let (left, top, width, height) = card;
    let inset_x = (24.0 * scale).round().min(f64::from(width) * 0.2) as i32;
    let inset_y = (16.0 * scale).round().min(f64::from(height) * 0.2) as i32;
    let inside = cursor.0 >= left + inset_x
        && cursor.0 < left + width - inset_x
        && cursor.1 >= top + inset_y
        && cursor.1 < top + height - inset_y;
    if !inside {
        return None;
    }
    let dx = i64::from(cursor.0) - i64::from(left + width / 2);
    let dy = i64::from(cursor.1) - i64::from(top + height / 2);
    Some(dx * dx + dy * dy)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn a_target_is_ready_once_after_the_pointer_rests() {
        let (mut holds, start) = (HashMap::new(), Instant::now());
        let mut step = |x, at| hold_over(&mut holds, "memo", "host", (x, 0), start + MS(at));
        assert_eq!(step(0, 0), Step::Started(None));
        assert_eq!(step(10, 749), Step::Held, "10 px is still resting");
        assert_eq!(step(0, 750), Step::Ready);
        assert_eq!(step(0, 800), Step::Held, "reported once");
        assert_eq!(step(300, 900), Step::Held, "moving does not undo it");
        assert!(holds["memo"].ready);
    }

    #[test]
    fn moving_on_the_target_starts_the_wait_again() {
        let (mut holds, start) = (HashMap::new(), Instant::now());
        let mut step = |x, at| hold_over(&mut holds, "memo", "host", (x, 0), start + MS(at));
        step(0, 0);
        assert_eq!(step(11, 700), Step::Held);
        assert_eq!(step(11, 1449), Step::Held);
        assert_eq!(step(11, 1450), Step::Ready);
    }

    #[test]
    fn another_target_starts_over_and_each_memo_has_its_own() {
        let (mut holds, start) = (HashMap::new(), Instant::now());
        let mut step =
            |memo, target, at| hold_over(&mut holds, memo, target, (0, 0), start + MS(at));
        step("memo", "a", 0);
        assert_eq!(step("other", "a", 10), Step::Started(None));
        assert_eq!(step("memo", "b", 700), Step::Started(Some("a".to_string())));
        assert_eq!(step("memo", "b", 800), Step::Held);
        assert_eq!(step("other", "a", 760), Step::Ready);
    }

    #[test]
    fn the_edge_of_a_card_does_not_count() {
        let card = (100, 100, 400, 300);
        assert_eq!(distance_inside((300, 250), card, 1.0), Some(0));
        assert_eq!(distance_inside((303, 254), card, 1.0), Some(25));
        assert!(distance_inside((123, 250), card, 1.0).is_none());
        assert!(distance_inside((124, 250), card, 1.0).is_some());
        assert!(distance_inside((476, 250), card, 1.0).is_none());
        assert!(distance_inside((300, 115), card, 1.0).is_none());
        assert!(distance_inside((300, 116), card, 1.0).is_some());
        // On a small card the edge is a fifth of its size, so a middle is left.
        assert!(distance_inside((10, 5), (0, 0, 20, 10), 2.0).is_some());
        assert!(distance_inside((3, 5), (0, 0, 20, 10), 2.0).is_none());
    }
}
