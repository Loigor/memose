//! Moving the pinned tab strip by hand. It slides along the edge it is on, comes off when it is
//! pulled away and is then a small window of its own, and attaches to an edge it is pushed
//! against. All of that shows while the button is still down; the release only saves it.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

use super::drag::{drag_active, dragging, left_button_down, monitor_containing};
use super::geom::{normalize_pin_screen, strip_edge_name, StripEdge, StripPlace, StripSize};
use super::{
    is_pin_strip, known_strip, monitor_key_of, pinned_always_on_top, set_strip_place,
    show_pin_tabs, stacking, strip_place_on,
};
use crate::state::AppState;

type Rect = (i32, i32, i32, i32);
type Area = (i32, i32, u32, u32);

/// Travel that turns a press into a move.
const START: f64 = 4.0;
/// The pointer this close to an edge attaches the strip.
const EDGE_POINTER: f64 = 24.0;
/// The strip counts as clear of an edge past this gap; only then can it be pushed against it.
const EDGE_CLEAR: f64 = 12.0;
/// The pointer this far from the edge pulls the strip off.
const PULL_OFF: f64 = 64.0;
/// Attach after this many steps at an edge, so passing over one to the next display does not.
const EDGE_STEPS: u8 = 5;
/// Near the middle of an edge the strip settles in the middle.
const MIDDLE_CATCH: f64 = 12.0;
/// Shadow gutter around the floating strip, as in pin-tabs.css.
const GUTTER: f64 = 6.0;
/// Where the pointer holds a strip that just came off: the middle of its grip, from the top.
const GRIP: f64 = GUTTER + 8.0;

const EDGES: [StripEdge; 4] = [
    StripEdge::Top,
    StripEdge::Bottom,
    StripEdge::Left,
    StripEdge::Right,
];

/// Decides when a strip being dragged comes off an edge and when it attaches to one.
#[derive(Clone, Copy, Debug)]
struct Pull {
    docked: Option<StripEdge>,
    /// Pointer distance from the edge up to which a docked strip stays on it.
    hold: f64,
    /// Edges the strip has been clear of since it came off.
    clear: [bool; 4],
    /// The edge it is at now, and for how many steps.
    waiting: Option<(StripEdge, u8)>,
}

/// Physical distance of `rect` from an edge of `area`, from the inside. Negative past it.
fn inset(edge: StripEdge, rect: Rect, area: Area) -> i32 {
    match edge {
        StripEdge::Top => rect.1 - area.1,
        StripEdge::Bottom => area.1 + area.3 as i32 - (rect.1 + rect.3),
        StripEdge::Left => rect.0 - area.0,
        _ => area.0 + area.2 as i32 - (rect.0 + rect.2),
    }
}

impl Pull {
    fn new(edge: StripEdge) -> Self {
        Self {
            docked: (edge != StripEdge::Float).then_some(edge),
            hold: PULL_OFF,
            clear: [false; 4],
            waiting: None,
        }
    }

    /// The first position of a drag: a strip opened wide may be held far from its edge.
    fn hold_from(&mut self, pointer: (i32, i32), area: Area, scale: f64) {
        if let Some(edge) = self.docked {
            let reach = f64::from(inset(edge, (pointer.0, pointer.1, 0, 0), area)) / scale;
            self.hold = PULL_OFF.max(reach + EDGE_POINTER);
        }
    }

    /// One step. `strip` is where the strip is, or would be, off the edges.
    fn step(&mut self, pointer: (i32, i32), strip: Rect, area: Area, scale: f64) {
        let logical = |physical: i32| f64::from(physical) / scale;
        let reach = |edge| logical(inset(edge, (pointer.0, pointer.1, 0, 0), area)).max(0.0);
        let gap = |edge| logical(inset(edge, strip, area));
        if let Some(edge) = self.docked {
            if reach(edge) <= self.hold {
                return;
            }
            self.docked = None;
            self.waiting = None;
            self.clear = [false; 4];
        }
        for (clear, edge) in self.clear.iter_mut().zip(EDGES) {
            *clear |= gap(edge) > EDGE_CLEAR;
        }
        let at = EDGES
            .iter()
            .zip(self.clear)
            .filter_map(|(&edge, clear)| {
                if reach(edge) <= EDGE_POINTER {
                    Some((edge, reach(edge)))
                } else if clear && gap(edge) <= 0.0 {
                    // The pointer goes first where both apply, as in a corner.
                    Some((edge, EDGE_POINTER + reach(edge)))
                } else {
                    None
                }
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(edge, _)| edge);
        self.waiting = at.map(|edge| match self.waiting {
            Some((same, steps)) if same == edge => (edge, steps.saturating_add(1)),
            _ => (edge, 1),
        });
        if let Some((edge, steps)) = self.waiting {
            if steps >= EDGE_STEPS {
                self.dock(edge, reach(edge));
            }
        }
    }

    fn dock(&mut self, edge: StripEdge, reach: f64) {
        self.docked = Some(edge);
        self.hold = PULL_OFF.max(reach + EDGE_POINTER);
        self.waiting = None;
    }

    /// Let go: a strip that has just reached an edge attaches without waiting.
    fn release(&mut self) {
        if let Some((edge, _)) = self.waiting {
            self.dock(edge, 0.0);
        }
    }
}

struct Move {
    pull: Pull,
    start: (i32, i32),
    moved: bool,
    /// Logical pointer position in the floating strip's window.
    grab: (f64, f64),
    /// Logical pointer distance from the middle of a docked strip.
    along: f64,
    display: String,
    place: StripPlace,
}

/// Top left of the floating strip's window for this pointer.
fn floating_origin(pointer: (i32, i32), grab: (f64, f64), scale: f64) -> (f64, f64) {
    (
        f64::from(pointer.0) - grab.0 * scale,
        f64::from(pointer.1) - grab.1 * scale,
    )
}

/// Share of an area's length, kept to its middle when close.
fn edge_spot(at: f64, start: i32, len: u32, scale: f64) -> f64 {
    let len = f64::from(len.max(1));
    let at = at - f64::from(start);
    if (at - len / 2.0).abs() <= MIDDLE_CATCH * scale {
        return 0.5;
    }
    (at / len).clamp(0.0, 1.0)
}

impl Move {
    fn new(pointer: (i32, i32), display: String, place: StripPlace, size: &StripSize) -> Self {
        let tabs_only = StripSize {
            long: size.tabs,
            thick: size.base,
            ..*size
        };
        let (x, y, w, h) = place.frame(&tabs_only);
        let from = |at: i32, start: i32| f64::from(at - start) / place.scale;
        let (across, down) = (from(pointer.0, x), from(pointer.1, y));
        let half = |len: u32| f64::from(len) / 2.0 / place.scale;
        let mut pull = Pull::new(place.edge);
        pull.hold_from(pointer, place.area, place.scale);
        Self {
            pull,
            start: pointer,
            moved: false,
            grab: if place.edge == StripEdge::Float {
                (across, down)
            } else {
                floating_grab()
            },
            along: match place.edge {
                StripEdge::Top | StripEdge::Bottom => across - half(w),
                StripEdge::Left | StripEdge::Right => down - half(h),
                StripEdge::Float => 0.0,
            },
            display,
            place,
        }
    }

    /// The place for a pointer on a display whose work area and scale are in `on`.
    fn follow(&mut self, pointer: (i32, i32), on: StripPlace, floating: &StripSize, down: bool) {
        let StripPlace { area, scale, .. } = on;
        if area != self.place.area {
            // On another display nothing has been pushed against its edges yet.
            self.pull.clear = [false; 4];
        }
        let was = self.pull.docked;
        let (x, y) = floating_origin(pointer, self.grab, scale);
        let px = |logical: f64| (logical * scale).round() as i32;
        let strip = (
            x.round() as i32 + px(GUTTER),
            y.round() as i32 + px(GUTTER),
            px(floating.base - 2.0 * GUTTER),
            px(floating.tabs - 2.0 * GUTTER),
        );
        if down {
            self.pull.step(pointer, strip, area, scale);
        } else {
            self.pull.release();
        }
        if self.pull.docked != was {
            // The strip changed shape in the hand; hold the new one in a sensible spot.
            self.along = 0.0;
            self.grab = floating_grab();
        }
        self.place = match self.pull.docked {
            Some(edge) => {
                let along = self.along * scale;
                StripPlace {
                    edge,
                    spot: (
                        edge_spot(f64::from(pointer.0) - along, area.0, area.2, scale),
                        edge_spot(f64::from(pointer.1) - along, area.1, area.3, scale),
                    ),
                    ..on
                }
            }
            None => {
                let (x, y) = floating_origin(pointer, self.grab, scale);
                let share = |at: f64, start: i32, len: u32| {
                    ((at - f64::from(start)) / f64::from(len.max(1))).clamp(0.0, 1.0)
                };
                StripPlace {
                    edge: StripEdge::Float,
                    spot: (
                        share(x + floating.base * scale / 2.0, area.0, area.2),
                        share(y, area.1, area.3),
                    ),
                    ..on
                }
            }
        };
    }
}

fn floating_grab() -> (f64, f64) {
    (StripSize::unmeasured(StripEdge::Float).base / 2.0, GRIP)
}

pub fn begin_strip_drag(app: AppHandle, label: String) {
    if !is_pin_strip(&label) {
        return;
    }
    let (Some(window), Some((place, size)), Ok(cursor)) = (
        app.get_webview_window(&label),
        known_strip(&label),
        app.cursor_position(),
    ) else {
        return;
    };
    let inserted = dragging()
        .lock()
        .map(|mut labels| labels.insert(label.clone()))
        .unwrap_or(false);
    if !inserted {
        return;
    }
    stacking::raise_strip(&window, pinned_always_on_top(&app));
    let pointer = (cursor.x.round() as i32, cursor.y.round() as i32);
    let display = monitor_containing(&app, pointer.0, pointer.1)
        .map(|monitor| monitor_key_of(&monitor))
        .unwrap_or_default();
    let state = Arc::new(Mutex::new(Move::new(pointer, display, place, &size)));
    std::thread::spawn(move || {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(60) && drag_active(&label) {
            let (tx, rx) = std::sync::mpsc::channel();
            let (app2, label2, state2) = (app.clone(), label.clone(), Arc::clone(&state));
            let posted = app.run_on_main_thread(move || {
                let down = left_button_down();
                if let (Some(window), Ok(mut state)) =
                    (app2.get_webview_window(&label2), state2.lock())
                {
                    step(&app2, &window, &mut state, down);
                }
                let _ = tx.send(down);
            });
            if posted.is_err() || rx.recv_timeout(Duration::from_secs(1)) != Ok(true) {
                break;
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        let app2 = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Ok(mut labels) = dragging().lock() {
                labels.remove(&label);
            }
            if let Ok(state) = state.lock() {
                finish(&app2, &label, &state);
            }
        });
    });
}

fn step(app: &AppHandle, window: &WebviewWindow, state: &mut Move, down: bool) {
    let Ok(cursor) = app.cursor_position() else {
        return;
    };
    let pointer = (cursor.x.round() as i32, cursor.y.round() as i32);
    let Some(monitor) = monitor_containing(app, pointer.0, pointer.1) else {
        return;
    };
    let on = strip_place_on(&monitor, state.place.edge, state.place.spot);
    if !state.moved {
        let travel = (pointer.0 - state.start.0)
            .abs()
            .max((pointer.1 - state.start.1).abs());
        if !down || f64::from(travel) < START * on.scale {
            return;
        }
        state.moved = true;
        let _ = window.emit_to(window.label(), "pin-strip-moving", true);
    }
    let floating = known_strip(window.label())
        .filter(|(place, _)| place.edge == StripEdge::Float)
        .map_or(StripSize::unmeasured(StripEdge::Float), |(_, size)| size);
    let before = state.place;
    state.follow(pointer, on, &floating, down);
    if state.place != before {
        set_strip_place(window, state.place);
    }
}

fn finish(app: &AppHandle, label: &str, state: &Move) {
    if !state.moved {
        return;
    }
    if let Err(err) = save(app, state) {
        eprintln!("memose: could not save the tab bar's place: {err}");
    }
    let _ = app.emit("pin-tab-place-changed", ());
    if app.state::<AppState>().pinned_mode.load(Ordering::SeqCst) {
        show_pin_tabs(app);
    }
    let _ = app.emit_to(label, "pin-strip-moving", false);
}

/// Which display setting goes with the place it was dropped in. "Every display" lasts while the
/// strip is on an edge. "Follow the cursor" lasts while it stays on an edge of the same display.
fn dropped_screen(saved: &str, edge: StripEdge, from: &str, to: &str) -> String {
    let keep = edge != StripEdge::Float && (saved == "all" || from == to);
    if keep { saved } else { to }.to_string()
}

fn save(app: &AppHandle, state: &Move) -> Result<(), crate::error::AppError> {
    let db = &app.state::<AppState>().db;
    let StripPlace {
        edge, area, spot, ..
    } = state.place;
    let saved = normalize_pin_screen(
        &db.get_meta(crate::notes::PIN_TAB_SCREEN)?
            .unwrap_or_default(),
    );
    let middle = (area.0 + area.2 as i32 / 2, area.1 + area.3 as i32 / 2);
    let to = monitor_containing(app, middle.0, middle.1)
        .map(|monitor| monitor_key_of(&monitor))
        .unwrap_or_default();
    db.set_meta(
        crate::notes::PIN_TAB_SCREEN,
        &normalize_pin_screen(&dropped_screen(&saved, edge, &state.display, &to)),
    )?;
    db.set_meta(crate::notes::PIN_TAB_EDGE, strip_edge_name(edge))?;
    db.set_meta(
        crate::notes::PIN_TAB_SPOT,
        &format!("{:.4},{:.4}", spot.0, spot.1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Area = (0, 0, 1600, 1000);

    fn place(edge: StripEdge, spot: (f64, f64)) -> StripPlace {
        StripPlace {
            edge,
            area: AREA,
            scale: 1.0,
            spot,
        }
    }

    /// Moves the pointer in a straight line, 10 px a step, and holds it there for a moment.
    fn drag(state: &mut Move, to: (i32, i32)) {
        let floating = StripSize::unmeasured(StripEdge::Float);
        let from = state.start;
        let steps = ((to.0 - from.0).abs().max((to.1 - from.1).abs()) / 10).max(1);
        for i in 1..=steps + i32::from(EDGE_STEPS) {
            let i = i.min(steps);
            let at = (
                from.0 + (to.0 - from.0) * i / steps,
                from.1 + (to.1 - from.1) * i / steps,
            );
            state.follow(
                at,
                place(state.place.edge, state.place.spot),
                &floating,
                true,
            );
        }
        state.start = to;
    }

    fn from_top() -> Move {
        let place = place(StripEdge::Top, (0.5, 0.5));
        let size = StripSize {
            long: 400.0,
            thick: 36.0,
            tabs: 400.0,
            base: 12.0,
        };
        Move::new((850, 15), "display:Main".into(), place, &size)
    }

    #[test]
    fn a_strip_slides_along_its_edge_and_catches_the_middle() {
        let mut state = from_top();
        drag(&mut state, (450, 20));
        assert_eq!(state.place.edge, StripEdge::Top);
        // Held 50 px right of its middle, and still so.
        assert_eq!(state.place.spot.0, 400.0 / 1600.0);
        drag(&mut state, (843, 20));
        assert_eq!(state.place.spot.0, 0.5);
    }

    #[test]
    fn pulled_away_it_floats_under_the_pointer_by_its_grip() {
        let mut state = from_top();
        drag(&mut state, (850, 60));
        assert_eq!(state.place.edge, StripEdge::Top);
        drag(&mut state, (700, 300));
        assert_eq!(state.place.edge, StripEdge::Float);
        let (x, y, w, _) = state.place.frame(&StripSize::unmeasured(StripEdge::Float));
        assert_eq!((x + w as i32 / 2, y + GRIP as i32), (700, 300));
    }

    #[test]
    fn pushed_against_any_edge_it_attaches_there() {
        for (to, edge) in [
            ((72, 500), StripEdge::Left),
            ((1528, 500), StripEdge::Right),
            // Its lower end arrives with the pointer still far up, in the grip.
            ((800, 830), StripEdge::Bottom),
            ((800, 10), StripEdge::Top),
        ] {
            let mut state = from_top();
            drag(&mut state, (800, 400));
            assert_eq!(state.place.edge, StripEdge::Float);
            drag(&mut state, to);
            assert_eq!(state.place.edge, edge, "{to:?}");
            // It stays while the pointer does, and comes off again when pulled back.
            drag(&mut state, (to.0 + 1, to.1 + 1));
            assert_eq!(state.place.edge, edge, "{to:?}");
            drag(&mut state, (800, 400));
            assert_eq!(state.place.edge, StripEdge::Float, "{to:?}");
        }
    }

    #[test]
    fn coming_off_a_side_does_not_put_it_straight_back() {
        let size = StripSize {
            long: 200.0,
            thick: 154.0,
            tabs: 200.0,
            base: 12.0,
        };
        let mut state = Move::new(
            (30, 500),
            String::new(),
            place(StripEdge::Left, (0.5, 0.5)),
            &size,
        );
        // Past the pull-off distance, half of the floating strip is still over the edge.
        drag(&mut state, (72, 500));
        assert_eq!(state.place.edge, StripEdge::Float);
        drag(&mut state, (76, 500));
        assert_eq!(state.place.edge, StripEdge::Float);
    }

    #[test]
    fn passing_over_an_edge_does_not_attach_but_letting_go_there_does() {
        let floating = StripSize::unmeasured(StripEdge::Float);
        let mut state = from_top();
        drag(&mut state, (800, 400));
        let on = state.place;
        state.follow((1590, 400), on, &floating, true);
        assert_eq!(state.place.edge, StripEdge::Float);
        state.follow((1590, 400), on, &floating, false);
        assert_eq!(state.place.edge, StripEdge::Right);
    }

    #[test]
    fn a_drop_keeps_the_display_setting_when_it_still_fits() {
        let top = StripEdge::Top;
        assert_eq!(dropped_screen("cursor", top, "a", "a"), "cursor");
        assert_eq!(dropped_screen("cursor", top, "a", "b"), "b");
        assert_eq!(dropped_screen("all", top, "a", "b"), "all");
        assert_eq!(dropped_screen("all", StripEdge::Float, "a", "a"), "a");
        assert_eq!(dropped_screen("cursor", StripEdge::Float, "a", "a"), "a");
    }
}
