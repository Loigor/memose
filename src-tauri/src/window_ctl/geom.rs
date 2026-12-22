//! Pure window geometry: snap, grid, resize, and slide math.

#[allow(clippy::too_many_arguments)]
pub fn tray_card_origin(
    icon_x: i32,
    icon_y: i32,
    icon_w: i32,
    icon_h: i32,
    win_w: i32,
    win_h: i32,
    area_x: i32,
    area_y: i32,
    area_w: i32,
    area_h: i32,
    gap: i32,
) -> (i32, i32) {
    let icon_mid_x = icon_x.saturating_add(icon_w / 2);
    let icon_mid_y = icon_y.saturating_add(icon_h / 2);
    let area_mid_x = area_x.saturating_add(area_w / 2);
    let area_mid_y = area_y.saturating_add(area_h / 2);
    let x = if icon_mid_x > area_mid_x {
        icon_x.saturating_add(icon_w).saturating_sub(win_w)
    } else {
        icon_x
    };
    let y = if icon_mid_y < area_mid_y {
        icon_y.saturating_add(icon_h).saturating_add(gap)
    } else {
        icon_y.saturating_sub(gap).saturating_sub(win_h)
    };
    clamp_position(x, y, win_w, win_h, area_x, area_y, area_w, area_h)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn rects_overlap(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    ox: i32,
    oy: i32,
    ow: i32,
    oh: i32,
    pad: i32,
) -> bool {
    x < ox.saturating_add(ow).saturating_add(pad)
        && x.saturating_add(w).saturating_add(pad) > ox
        && y < oy.saturating_add(oh).saturating_add(pad)
        && y.saturating_add(h).saturating_add(pad) > oy
}

/// Move the window origin so a card edge that is against the work area sticks to it.
/// Other positions stay where the pointer put them.
#[allow(clippy::too_many_arguments)]
pub fn snap_screen_edges(
    origin_x: i32,
    origin_y: i32,
    card_w: i32,
    card_h: i32,
    pad_x: i32,
    pad_top: i32,
    area_x: i32,
    area_y: i32,
    area_w: i32,
    area_h: i32,
    catch: i32,
) -> (i32, i32) {
    let left = origin_x.saturating_add(pad_x);
    let top = origin_y.saturating_add(pad_top);
    let right = left.saturating_add(card_w);
    let bottom = top.saturating_add(card_h);
    let area_right = area_x.saturating_add(area_w);
    let area_bottom = area_y.saturating_add(area_h);
    let mut x = origin_x;
    let mut y = origin_y;
    let left_gap = (left - area_x).abs();
    let right_gap = (right - area_right).abs();
    if right_gap <= catch && right_gap <= left_gap {
        x = area_right.saturating_sub(card_w).saturating_sub(pad_x);
    } else if left_gap <= catch {
        x = area_x.saturating_sub(pad_x);
    }
    let top_gap = (top - area_y).abs();
    let bottom_gap = (bottom - area_bottom).abs();
    if top_gap <= catch && top_gap <= bottom_gap {
        y = area_y.saturating_sub(pad_top);
    } else if bottom_gap <= catch {
        y = area_bottom.saturating_sub(card_h).saturating_sub(pad_top);
    }
    (x, y)
}

pub(super) fn axis_gap(start: i32, end: i32, other_start: i32, other_end: i32) -> i32 {
    if end < other_start {
        other_start - end
    } else if other_end < start {
        start - other_end
    } else {
        0
    }
}

/// Nudge a card so a nearby memo's left, right, top, or bottom edge lines up.
/// A deep overlap is left alone so a memo can still be dropped onto another.
#[allow(clippy::too_many_arguments)]
pub fn snap_memo_edges(
    origin_x: i32,
    origin_y: i32,
    card_w: i32,
    card_h: i32,
    pad_x: i32,
    pad_top: i32,
    neighbors: &[(i32, i32, i32, i32)],
    catch: i32,
) -> (i32, i32) {
    let left = origin_x.saturating_add(pad_x);
    let top = origin_y.saturating_add(pad_top);
    let right = left.saturating_add(card_w);
    let bottom = top.saturating_add(card_h);
    let mut best_dx: Option<(i32, i32)> = None;
    let mut best_dy: Option<(i32, i32)> = None;
    for &(other_left, other_top, other_w, other_h) in neighbors {
        let other_right = other_left.saturating_add(other_w);
        let other_bottom = other_top.saturating_add(other_h);
        if axis_gap(left, right, other_left, other_right) > catch
            || axis_gap(top, bottom, other_top, other_bottom) > catch
        {
            continue;
        }
        let overlap_x = right.min(other_right).saturating_sub(left.max(other_left));
        let overlap_y = bottom.min(other_bottom).saturating_sub(top.max(other_top));
        if overlap_x > catch && overlap_y > catch {
            continue;
        }
        for edge in [right, left] {
            for other in [other_left, other_right] {
                let delta = other.saturating_sub(edge);
                let distance = delta.abs();
                if distance <= catch
                    && best_dx.is_none_or(|(best, best_delta)| {
                        distance < best || (distance == best && delta > best_delta)
                    })
                {
                    best_dx = Some((distance, delta));
                }
            }
        }
        for edge in [top, bottom] {
            for other in [other_top, other_bottom] {
                let delta = other.saturating_sub(edge);
                let distance = delta.abs();
                if distance <= catch && best_dy.is_none_or(|(best, _)| distance < best) {
                    best_dy = Some((distance, delta));
                }
            }
        }
    }
    (
        origin_x.saturating_add(best_dx.map(|(_, delta)| delta).unwrap_or(0)),
        origin_y.saturating_add(best_dy.map(|(_, delta)| delta).unwrap_or(0)),
    )
}

pub(super) struct OrganizeGrid {
    pub origin_x: i32,
    pub origin_y: i32,
    pub step_x: i32,
    pub step_y: i32,
    pub columns: usize,
    pub rows: usize,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn organize_grid(
    area_x: i32,
    area_y: i32,
    area_w: i32,
    area_h: i32,
    win_w: i32,
    win_h: i32,
    pad_x: i32,
    pad_top: i32,
    pad_bottom: i32,
    gap: i32,
) -> OrganizeGrid {
    let gap = gap.max(0);
    let card_w = (win_w - pad_x.saturating_mul(2)).max(1);
    let card_h = (win_h - pad_top - pad_bottom).max(1);
    let step_x = card_w + gap;
    let step_y = card_h + gap;
    let columns = ((area_w.saturating_sub(gap)) / step_x).max(1) as usize;
    let rows = ((area_h.saturating_sub(gap)) / step_y).max(1) as usize;
    OrganizeGrid {
        origin_x: area_x + gap - pad_x,
        origin_y: area_y + gap - pad_top,
        step_x,
        step_y,
        columns,
        rows,
    }
}

pub(super) fn visual_card(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    pad_x: i32,
    pad_top: i32,
    pad_bottom: i32,
) -> (i32, i32, i32, i32) {
    (
        x + pad_x,
        y + pad_top,
        (w - pad_x.saturating_mul(2)).max(1),
        (h - pad_top - pad_bottom).max(1),
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn first_open_tile(
    occupied: &[(i32, i32, i32, i32)],
    origin_x: i32,
    origin_y: i32,
    step_x: i32,
    step_y: i32,
    pad_x: i32,
    pad_top: i32,
    card_w: i32,
    card_h: i32,
    columns: usize,
    rows: usize,
    gap: i32,
) -> (i32, i32) {
    let columns = columns.max(1);
    let rows = rows.max(1);
    for row in 0..rows {
        for col in 0..columns {
            let x = origin_x + col as i32 * step_x;
            let y = origin_y + row as i32 * step_y;
            let blocked = occupied.iter().any(|&(ox, oy, ow, oh)| {
                rects_overlap(x + pad_x, y + pad_top, card_w, card_h, ox, oy, ow, oh, gap)
            });
            if !blocked {
                return (x, y);
            }
        }
    }
    (origin_x, origin_y)
}

pub fn grid_slot(
    index: usize,
    columns: usize,
    origin_x: i32,
    origin_y: i32,
    cell_w: i32,
    cell_h: i32,
    gap: i32,
) -> (i32, i32) {
    let columns = columns.max(1);
    let col = (index % columns) as i32;
    let row = (index / columns) as i32;
    (
        origin_x + col * (cell_w + gap),
        origin_y + row * (cell_h + gap),
    )
}

pub(super) fn nudge_origin(x: i32, y: i32, taken: &[(i32, i32)], step: i32) -> (i32, i32) {
    let step = step.max(1);
    let mut x = x;
    let mut y = y;
    for _ in 0..32 {
        let blocked = taken
            .iter()
            .any(|(ox, oy)| (ox - x).abs() <= 8 && (oy - y).abs() <= 8);
        if !blocked {
            return (x, y);
        }
        x = x.saturating_add(step);
        y = y.saturating_add(step);
    }
    (x, y)
}

pub(super) fn closer_snap(current: i32, screen: i32, memo: i32) -> i32 {
    let screen_move = (screen - current).abs();
    let memo_move = (memo - current).abs();
    if screen_move == 0 {
        memo
    } else if memo_move == 0 || screen_move < memo_move {
        screen
    } else if memo_move < screen_move {
        memo
    } else {
        memo.max(screen)
    }
}

pub(super) fn closer_snap_x(current: i32, screen: i32, memo: i32) -> i32 {
    let screen_move = (screen - current).abs();
    let memo_move = (memo - current).abs();
    if screen_move == 0 {
        memo
    } else if memo_move == 0 {
        screen
    } else if memo > current && screen < current {
        // When caught between a screen edge on the left and a memo on the right,
        // prioritize snapping to the right.
        memo
    } else if (screen > current && memo < current) || screen_move < memo_move {
        screen
    } else if memo_move < screen_move {
        memo
    } else {
        screen.max(memo)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeEdge {
    East,
    North,
    South,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

#[allow(clippy::too_many_arguments)]
pub fn resize_frame(
    start_x: i32,
    start_y: i32,
    start_w: i32,
    start_h: i32,
    dx: i32,
    dy: i32,
    min_w: i32,
    min_h: i32,
    edge: ResizeEdge,
) -> (i32, i32, i32, i32) {
    let width = match edge {
        ResizeEdge::East | ResizeEdge::SouthEast | ResizeEdge::NorthEast => {
            start_w.saturating_add(dx).max(min_w)
        }
        ResizeEdge::West | ResizeEdge::SouthWest | ResizeEdge::NorthWest => {
            start_w.saturating_sub(dx).max(min_w)
        }
        ResizeEdge::South | ResizeEdge::North => start_w,
    };
    let height = match edge {
        ResizeEdge::South | ResizeEdge::SouthEast | ResizeEdge::SouthWest => {
            start_h.saturating_add(dy).max(min_h)
        }
        ResizeEdge::North | ResizeEdge::NorthEast | ResizeEdge::NorthWest => {
            start_h.saturating_sub(dy).max(min_h)
        }
        ResizeEdge::East | ResizeEdge::West => start_h,
    };
    let x = match edge {
        ResizeEdge::West | ResizeEdge::SouthWest | ResizeEdge::NorthWest => {
            start_x.saturating_add(start_w.saturating_sub(width))
        }
        _ => start_x,
    };
    let y = match edge {
        ResizeEdge::North | ResizeEdge::NorthEast | ResizeEdge::NorthWest => {
            start_y.saturating_add(start_h.saturating_sub(height))
        }
        _ => start_y,
    };
    (x, y, width, height)
}

pub(super) fn overlap_span(start: i32, length: i32, area_start: i32, area_end: i32) -> i32 {
    let end = start.saturating_add(length);
    area_end.min(end).saturating_sub(area_start.max(start))
}

/// Where to put a card that is even slightly, or almost entirely, off the left, right, or bottom.
/// `None` when the card is fully on screen or fully past that edge.
#[allow(clippy::too_many_arguments)]
pub fn slide_card_into_view(
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    area_x: i32,
    area_y: i32,
    area_w: i32,
    area_h: i32,
) -> Option<(i32, i32)> {
    if width >= area_w || height >= area_h {
        return None;
    }
    let area_right = area_x.saturating_add(area_w);
    let area_bottom = area_y.saturating_add(area_h);
    let mut next_left = left;
    let mut next_top = top;
    let mut moved = false;
    if left < area_x && overlap_span(left, width, area_x, area_right) > 0 {
        next_left = area_x;
        moved = true;
    } else if left.saturating_add(width) > area_right
        && overlap_span(left, width, area_x, area_right) > 0
    {
        next_left = area_right.saturating_sub(width);
        moved = true;
    }
    if top.saturating_add(height) > area_bottom
        && overlap_span(top, height, area_y, area_bottom) > 0
    {
        next_top = area_bottom.saturating_sub(height);
        moved = true;
    }
    if moved {
        Some((next_left, next_top))
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
pub fn clamp_position(
    cursor_x: i32,
    cursor_y: i32,
    window_w: i32,
    window_h: i32,
    area_x: i32,
    area_y: i32,
    area_w: i32,
    area_h: i32,
) -> (i32, i32) {
    let mut x = cursor_x;
    let mut y = cursor_y;
    let right = area_x.saturating_add(area_w);
    let bottom = area_y.saturating_add(area_h);
    if x.saturating_add(window_w) > right {
        x = right.saturating_sub(window_w);
    }
    if y.saturating_add(window_h) > bottom {
        y = bottom.saturating_sub(window_h);
    }
    if x < area_x {
        x = area_x;
    }
    if y < area_y {
        y = area_y;
    }
    (x, y)
}

/// Where a screen edge crosses this window, in CSS pixels from the window origin.
/// The shadow gutter can leave the screen without the card doing so; that is not a cue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenEdgeCue {
    pub left: Option<f64>,
    pub right: Option<f64>,
    pub top: Option<f64>,
    pub bottom: Option<f64>,
}

#[allow(clippy::too_many_arguments)]
pub fn screen_edge_cue(
    origin_x: i32,
    origin_y: i32,
    width: i32,
    height: i32,
    pad_x: i32,
    pad_top: i32,
    pad_bottom: i32,
    screen_x: i32,
    screen_y: i32,
    screen_w: i32,
    screen_h: i32,
    scale: f64,
) -> ScreenEdgeCue {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let card_left = origin_x.saturating_add(pad_x);
    let card_top = origin_y.saturating_add(pad_top);
    let card_right = origin_x.saturating_add(width).saturating_sub(pad_x);
    let card_bottom = origin_y.saturating_add(height).saturating_sub(pad_bottom);
    let screen_right = screen_x.saturating_add(screen_w);
    let screen_bottom = screen_y.saturating_add(screen_h);
    let mark = |edge: i32, origin: i32, span: i32, card_start: i32, card_end: i32| -> Option<f64> {
        if card_start >= edge || card_end <= edge {
            return None;
        }
        let window_end = origin.saturating_add(span);
        if edge <= origin || edge >= window_end {
            return None;
        }
        Some(((f64::from(edge.saturating_sub(origin)) / scale) * 10.0).round() / 10.0)
    };
    ScreenEdgeCue {
        left: mark(screen_x, origin_x, width, card_left, card_right),
        right: mark(screen_right, origin_x, width, card_left, card_right),
        top: mark(screen_y, origin_y, height, card_top, card_bottom),
        bottom: mark(screen_bottom, origin_y, height, card_top, card_bottom),
    }
}

/// When the card sits on the left or right of the work area and its bottom
/// hangs past that area, shorten the window so the bottom meets the area.
#[allow(clippy::too_many_arguments)]
pub fn fit_side_snap_height(
    origin_x: i32,
    origin_y: i32,
    width: i32,
    height: i32,
    pad_x: i32,
    pad_bottom: i32,
    area_x: i32,
    area_w: i32,
    area_bottom: i32,
    min_h: i32,
) -> i32 {
    let left = origin_x.saturating_add(pad_x);
    let right = origin_x.saturating_add(width).saturating_sub(pad_x);
    let area_right = area_x.saturating_add(area_w);
    let on_side = (left - area_x).abs() <= 2 || (right - area_right).abs() <= 2;
    if !on_side {
        return height;
    }
    let bottom = origin_y.saturating_add(height).saturating_sub(pad_bottom);
    if bottom <= area_bottom {
        return height;
    }
    let fitted = area_bottom
        .saturating_add(pad_bottom)
        .saturating_sub(origin_y);
    if fitted < min_h {
        return height;
    }
    fitted
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum StripEdge {
    Top,
    Bottom,
    Left,
    Right,
    /// Off the edges: a small window of its own.
    Float,
}

pub(super) fn strip_edge(value: &str) -> StripEdge {
    match value.trim() {
        "bottom" => StripEdge::Bottom,
        "left" => StripEdge::Left,
        "right" => StripEdge::Right,
        "float" => StripEdge::Float,
        _ => StripEdge::Top,
    }
}

pub(super) fn strip_edge_name(edge: StripEdge) -> &'static str {
    match edge {
        StripEdge::Top => "top",
        StripEdge::Bottom => "bottom",
        StripEdge::Left => "left",
        StripEdge::Right => "right",
        StripEdge::Float => "float",
    }
}

pub(crate) fn normalize_pin_edge(value: &str) -> &'static str {
    strip_edge_name(strip_edge(value))
}

pub(crate) fn normalize_pin_screen(value: &str) -> String {
    let value = value.trim();
    if value == "all"
        || (value.starts_with("display:") && value.len() > "display:".len() && value.len() <= 180)
    {
        return value.to_string();
    }
    "cursor".into()
}

/// shortcut: two monitors with the same name share one choice; include the position if that shows up.
pub(super) fn monitor_key(name: Option<&str>, x: i32, y: i32) -> String {
    match name.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => format!("display:{name}"),
        None => format!("display:{x},{y}"),
    }
}

/// A dragged memo opens the strip once the pointer is this close to it…
const STRIP_REACH_POINTER: f64 = 120.0;
/// …or the memo's card is.
const STRIP_REACH_CARD: f64 = 32.0;

/// Whether a dragged memo is close enough to a strip to open it. Rectangles are physical
/// `(x, y, w, h)`.
pub(super) fn memo_nears_strip(
    strip: (i32, i32, i32, i32),
    pointer: (i32, i32),
    card: (i32, i32, i32, i32),
    scale: f64,
) -> bool {
    let gap = |other: (i32, i32, i32, i32)| {
        let across = (strip.0 - (other.0 + other.2)).max(other.0 - (strip.0 + strip.2));
        let down = (strip.1 - (other.1 + other.3)).max(other.1 - (strip.1 + strip.3));
        f64::from(across.max(down).max(0)) / scale
    };
    gap((pointer.0, pointer.1, 0, 0)) <= STRIP_REACH_POINTER || gap(card) <= STRIP_REACH_CARD
}

/// Where a strip sits. `area` is the display's work area `(x, y, w, h)`, physical.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct StripPlace {
    pub edge: StripEdge,
    pub area: (i32, i32, u32, u32),
    pub scale: f64,
    /// Share of the area, 0 to 1, across and down. On an edge: the middle of the strip along
    /// that edge. Floating: the middle of its width, and its top.
    pub spot: (f64, f64),
}

/// What the strip's page asks for, logical: `long` along the edge and `thick` away from it.
/// `tabs` and `base` are the same two for the tabs alone, without an open menu.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct StripSize {
    pub long: f64,
    pub thick: f64,
    pub tabs: f64,
    pub base: f64,
}

impl StripSize {
    /// Until the page has measured its tabs.
    pub fn unmeasured(edge: StripEdge) -> Self {
        let (long, thick) = match edge {
            StripEdge::Float => (200.0, 168.0),
            _ => (160.0, 20.0),
        };
        Self {
            long,
            thick,
            tabs: long,
            base: thick,
        }
    }
}

impl StripPlace {
    /// A floating strip in the right half opens its menu to the left, where there is room.
    fn opens_left(&self) -> bool {
        self.edge == StripEdge::Float && self.spot.0 > 0.5
    }

    /// The layout the page draws. A floating strip looks like one on the named side.
    pub fn layout(&self) -> &'static str {
        match self.edge {
            StripEdge::Float if self.opens_left() => "float-right",
            StripEdge::Float => "float-left",
            edge => strip_edge_name(edge),
        }
    }

    /// Middle of the strip along its length, the length of its tabs, and that of the area.
    fn along(&self, size: &StripSize) -> (f64, f64, f64) {
        let sideways = matches!(self.edge, StripEdge::Top | StripEdge::Bottom);
        let len = f64::from(if sideways { self.area.2 } else { self.area.3 }.max(1));
        let tabs = (size.tabs * self.scale).clamp(1.0, len);
        let middle = match self.edge {
            StripEdge::Top | StripEdge::Bottom => self.spot.0 * len,
            StripEdge::Left | StripEdge::Right => self.spot.1 * len,
            StripEdge::Float => self.spot.1 * len + tabs / 2.0,
        };
        (middle.clamp(tabs / 2.0, len - tabs / 2.0), tabs, len)
    }

    /// Physical window frame. The tabs stay inside the area. The window is centred on them, so
    /// they do not move when a menu makes it longer; its empty end may then pass the area.
    pub fn frame(&self, size: &StripSize) -> (i32, i32, u32, u32) {
        let (middle, tabs, len) = self.along(size);
        let long = if tabs >= len {
            len
        } else {
            (size.long * self.scale).max(tabs)
        };
        let start = middle - long / 2.0;
        let sideways = matches!(self.edge, StripEdge::Top | StripEdge::Bottom);
        let depth = f64::from(if sideways { self.area.3 } else { self.area.2 }.max(1));
        let thick = (size.thick * self.scale).clamp(1.0, depth);
        let away = match self.edge {
            StripEdge::Top | StripEdge::Left => 0.0,
            StripEdge::Bottom | StripEdge::Right => depth - thick,
            StripEdge::Float => {
                let base = (size.base * self.scale).clamp(1.0, depth);
                let middle = (self.spot.0 * depth).clamp(base / 2.0, depth - base / 2.0);
                if self.opens_left() {
                    middle + base / 2.0 - thick
                } else {
                    middle - base / 2.0
                }
            }
        };
        let (x, y, w, h) = if sideways {
            (start, away, long, thick)
        } else {
            (away, start, thick, long)
        };
        (
            self.area.0 + x.round() as i32,
            self.area.1 + y.round() as i32,
            w.round().max(1.0) as u32,
            h.round().max(1.0) as u32,
        )
    }

    /// Logical room from the middle of the strip to both ends of the area, for the menu.
    pub fn room(&self, size: &StripSize) -> (f64, f64) {
        let (middle, _, len) = self.along(size);
        (middle / self.scale, (len - middle) / self.scale)
    }
}

/// Saved `spot` of a strip as `across,down`; the middle when there is none.
pub(super) fn parse_strip_spot(value: &str) -> (f64, f64) {
    let mut parts = value
        .split(',')
        .map(|part| part.trim().parse::<f64>().ok().filter(|v| v.is_finite()));
    match (parts.next().flatten(), parts.next().flatten()) {
        (Some(x), Some(y)) => (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)),
        _ => (0.5, 0.5),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_card_sits_under_a_top_right_icon() {
        let (x, y) = tray_card_origin(1800, 0, 40, 24, 400, 500, 0, 28, 1920, 1052, 8);
        assert_eq!(x, 1440);
        assert_eq!(y, 32);
    }

    #[test]
    fn tray_card_sits_above_a_bottom_right_icon() {
        let (x, y) = tray_card_origin(1800, 1040, 40, 40, 400, 500, 0, 0, 1920, 1000, 8);
        assert_eq!(x, 1440);
        assert_eq!(y, 500);
    }

    #[test]
    fn a_half_hidden_memo_slides_back_onto_the_screen() {
        let shown = slide_card_into_view(-150, 40, 300, 200, 0, 0, 1000, 800);
        assert_eq!(shown, Some((0, 40)));
        let right = slide_card_into_view(850, 40, 300, 200, 0, 0, 1000, 800);
        assert_eq!(right, Some((700, 40)));
        let bottom = slide_card_into_view(40, 700, 300, 200, 0, 0, 1000, 800);
        assert_eq!(bottom, Some((40, 600)));
        assert_eq!(
            slide_card_into_view(40, 40, 300, 200, 0, 0, 1000, 800),
            None
        );
        assert_eq!(
            slide_card_into_view(-8, 40, 300, 200, 0, 0, 1000, 800),
            Some((0, 40))
        );
        assert_eq!(
            slide_card_into_view(-294, 40, 300, 200, 0, 0, 1000, 800),
            Some((0, 40))
        );
        assert_eq!(
            slide_card_into_view(-400, 40, 300, 200, 0, 0, 1000, 800),
            None
        );
        assert_eq!(
            slide_card_into_view(-140, 0, 300, 800, 0, 0, 1000, 800),
            None
        );
        assert_eq!(
            slide_card_into_view(-140, -50, 300, 900, 0, 0, 1000, 800),
            None
        );
        assert_eq!(
            slide_card_into_view(-140, 40, 1000, 200, 0, 0, 1000, 800),
            None
        );
    }

    #[test]
    fn the_bottom_right_corner_changes_the_window_size() {
        assert_eq!(
            resize_frame(0, 0, 400, 500, 30, -20, 220, 140, ResizeEdge::SouthEast),
            (0, 0, 430, 480)
        );
        assert_eq!(
            resize_frame(0, 0, 400, 500, -300, -400, 220, 140, ResizeEdge::SouthEast),
            (0, 0, 220, 140)
        );
        assert_eq!(
            resize_frame(100, 50, 400, 500, -40, 30, 220, 140, ResizeEdge::SouthWest),
            (60, 50, 440, 530)
        );
        assert_eq!(
            resize_frame(100, 50, 400, 500, 300, 30, 220, 140, ResizeEdge::West),
            (280, 50, 220, 500)
        );
        assert_eq!(
            resize_frame(100, 50, 400, 500, 50, 40, 220, 140, ResizeEdge::East),
            (100, 50, 450, 500)
        );
        assert_eq!(
            resize_frame(100, 50, 400, 500, 50, 40, 220, 140, ResizeEdge::South),
            (100, 50, 400, 540)
        );
        assert_eq!(
            resize_frame(100, 50, 400, 500, 50, -40, 220, 140, ResizeEdge::North),
            (100, 10, 400, 540)
        );
        assert_eq!(
            resize_frame(100, 50, 400, 500, 50, 400, 220, 140, ResizeEdge::North),
            (100, 410, 400, 140)
        );
        assert_eq!(
            resize_frame(100, 50, 400, 500, 50, -40, 220, 140, ResizeEdge::NorthEast),
            (100, 10, 450, 540)
        );
        assert_eq!(
            resize_frame(100, 50, 400, 500, -40, -40, 220, 140, ResizeEdge::NorthWest),
            (60, 10, 440, 540)
        );
    }

    #[test]
    fn a_memo_lines_up_with_a_nearby_memo_edge() {
        let neighbors = [(110, 0, 100, 80)];
        let (x, y) = snap_memo_edges(0, 0, 100, 80, 0, 0, &neighbors, 22);
        assert_eq!((x, y), (10, 0));
        let (x, y) = snap_memo_edges(400, 0, 100, 80, 0, 0, &neighbors, 22);
        assert_eq!((x, y), (400, 0));
        let (x, y) = snap_memo_edges(50, 0, 100, 80, 0, 0, &neighbors, 22);
        assert_eq!((x, y), (50, 0));
        let (x, y) = snap_memo_edges(100, 8, 100, 80, 0, 0, &neighbors, 22);
        assert_eq!((x, y), (100, 8));
    }

    #[test]
    fn a_memo_moves_freely_until_it_meets_a_screen_edge() {
        let (x, y) = snap_screen_edges(200, 150, 300, 200, 0, 0, 0, 0, 1000, 800, 36);
        assert_eq!((x, y), (200, 150));
        let (x, y) = snap_screen_edges(10, 150, 300, 200, 0, 0, 0, 0, 1000, 800, 36);
        assert_eq!((x, y), (0, 150));
        let (x, y) = snap_screen_edges(680, 150, 300, 200, 0, 0, 0, 0, 1000, 800, 36);
        assert_eq!((x, y), (700, 150));
        let (x, y) = snap_screen_edges(200, 590, 300, 200, 0, 0, 0, 0, 1000, 800, 36);
        assert_eq!((x, y), (200, 600));
    }

    #[test]
    fn clamp_keeps_the_card_inside_the_work_area() {
        let (x, y) = clamp_position(1900, 1000, 380, 440, 0, 0, 1920, 1080);
        assert_eq!(x, 1920 - 380);
        assert_eq!(y, 1080 - 440);
        let (x, y) = clamp_position(12, 20, 380, 440, 0, 0, 1920, 1080);
        assert_eq!((x, y), (12, 20));
    }

    #[test]
    fn organized_notes_leave_a_few_pixels_between_cards() {
        let layout = organize_grid(0, 0, 1400, 900, 408, 476, 24, 24, 32, 4);
        assert_eq!(layout.step_x, 364);
        assert_eq!(layout.step_y, 424);
        let first = visual_card(layout.origin_x, layout.origin_y, 408, 476, 24, 24, 32);
        let second = visual_card(
            layout.origin_x + layout.step_x,
            layout.origin_y,
            408,
            476,
            24,
            24,
            32,
        );
        assert_eq!(first.0, 4);
        assert_eq!(second.0 - (first.0 + first.2), 4);
        let below = visual_card(
            layout.origin_x,
            layout.origin_y + layout.step_y,
            408,
            476,
            24,
            24,
            32,
        );
        assert_eq!(below.1 - (first.1 + first.3), 4);
        let last_col = (layout.columns - 1) as i32;
        let last = visual_card(
            layout.origin_x + last_col * layout.step_x,
            layout.origin_y,
            408,
            476,
            24,
            24,
            32,
        );
        assert!(last.0 + last.2 <= 1400 - 4);
    }

    #[test]
    fn grid_fills_rows_across_the_screen() {
        assert_eq!(grid_slot(0, 3, 10, 20, 100, 80, 8), (10, 20));
        assert_eq!(grid_slot(2, 3, 10, 20, 100, 80, 8), (10 + 2 * 108, 20));
        assert_eq!(grid_slot(3, 3, 10, 20, 100, 80, 8), (10, 20 + 88));
    }

    #[test]
    fn stacked_pins_step_apart() {
        assert_eq!(nudge_origin(10, 20, &[], 36), (10, 20));
        assert_eq!(nudge_origin(10, 20, &[(10, 20)], 36), (46, 56));
        assert_eq!(nudge_origin(10, 20, &[(10, 20), (46, 56)], 36), (82, 92));
        assert_eq!(nudge_origin(80, 20, &[(10, 20)], 36), (80, 20));
    }

    #[test]
    fn snapping_between_left_screen_edge_and_right_neighbor_prioritizes_right() {
        let layout = organize_grid(0, 0, 1400, 900, 408, 476, 24, 24, 32, 4);
        let first_x = layout.origin_x;
        let second = visual_card(
            layout.origin_x + layout.step_x,
            layout.origin_y,
            408,
            476,
            24,
            24,
            32,
        );
        let (screen_x, _) = snap_screen_edges(
            first_x,
            layout.origin_y,
            360,
            420,
            24,
            24,
            0,
            0,
            1400,
            900,
            36,
        );
        let (memo_x, _) =
            snap_memo_edges(first_x, layout.origin_y, 360, 420, 24, 24, &[second], 36);
        let chosen_x = closer_snap_x(first_x, screen_x, memo_x);
        assert_eq!(chosen_x, memo_x);
        assert!(chosen_x > first_x);
    }

    #[test]
    fn a_card_inside_the_screen_has_no_edge_cue() {
        let cue = screen_edge_cue(100, 80, 400, 500, 24, 24, 32, 0, 0, 1920, 1080, 2.0);
        assert_eq!(cue.left, None);
        assert_eq!(cue.right, None);
        assert_eq!(cue.top, None);
        assert_eq!(cue.bottom, None);
    }

    #[test]
    fn shadow_past_the_screen_is_not_an_offscreen_card() {
        let cue = screen_edge_cue(-24, 40, 400, 500, 24, 24, 32, 0, 0, 1920, 1080, 1.0);
        assert_eq!(cue.left, None);
    }

    #[test]
    fn a_card_past_the_left_edge_marks_that_edge() {
        let cue = screen_edge_cue(-64, 40, 400, 500, 24, 24, 32, 0, 0, 1920, 1080, 2.0);
        assert_eq!(cue.left, Some(32.0));
        assert_eq!(cue.right, None);
        assert_eq!(cue.top, None);
        assert_eq!(cue.bottom, None);
    }

    #[test]
    fn a_side_snapped_memo_stops_at_the_bottom_of_the_work_area() {
        assert_eq!(
            fit_side_snap_height(-24, 100, 400, 1200, 24, 32, 0, 1920, 1080, 140),
            1012
        );
        assert_eq!(
            fit_side_snap_height(1544, 100, 400, 1200, 24, 32, 0, 1920, 1080, 140),
            1012
        );
    }

    #[test]
    fn a_memo_that_is_not_on_the_side_keeps_its_height() {
        assert_eq!(
            fit_side_snap_height(100, 100, 400, 1200, 24, 32, 0, 1920, 1080, 140),
            1200
        );
    }

    #[test]
    fn a_side_snapped_memo_that_already_fits_keeps_its_height() {
        assert_eq!(
            fit_side_snap_height(-24, 100, 400, 400, 24, 32, 0, 1920, 1080, 140),
            400
        );
    }

    #[test]
    fn a_side_snap_does_not_shrink_below_the_minimum_height() {
        assert_eq!(
            fit_side_snap_height(-24, 1030, 400, 400, 24, 32, 0, 1920, 1080, 140),
            400
        );
    }

    fn strip_at(edge: StripEdge, spot: (f64, f64)) -> StripPlace {
        StripPlace {
            edge,
            area: (10, 20, 1920, 1080),
            scale: 1.0,
            spot,
        }
    }

    fn strip_size(long: f64, thick: f64, tabs: f64, base: f64) -> StripSize {
        StripSize {
            long,
            thick,
            tabs,
            base,
        }
    }

    #[test]
    fn the_strip_is_centred_on_the_chosen_edge_of_the_work_area() {
        let size = strip_size(400.0, 24.0, 400.0, 24.0);
        let frame = |edge| strip_at(edge, (0.5, 0.5)).frame(&size);
        assert_eq!(frame(StripEdge::Top), (770, 20, 400, 24));
        assert_eq!(frame(StripEdge::Bottom), (770, 1076, 400, 24));
        assert_eq!(frame(StripEdge::Left), (10, 360, 24, 400));
        assert_eq!(frame(StripEdge::Right), (1906, 360, 24, 400));
    }

    #[test]
    fn a_strip_near_the_end_of_its_edge_keeps_its_tabs_on_screen_and_in_place() {
        let place = strip_at(StripEdge::Top, (0.0, 0.0));
        let closed = place.frame(&strip_size(100.0, 12.0, 100.0, 12.0));
        assert_eq!(closed, (10, 20, 100, 12));
        // A menu makes the window longer. The middle, where the tabs are, does not move.
        let open = strip_size(300.0, 180.0, 100.0, 12.0);
        assert_eq!(place.frame(&open), (-90, 20, 300, 180));
        // The page keeps the menu within this room.
        assert_eq!(place.room(&open), (50.0, 1870.0));
    }

    #[test]
    fn a_floating_strip_keeps_its_tabs_in_place_when_the_menu_opens() {
        let closed = strip_size(200.0, 160.0, 200.0, 160.0);
        let open = strip_size(300.0, 412.0, 200.0, 160.0);
        let left = strip_at(StripEdge::Float, (0.25, 0.5));
        assert_eq!(left.layout(), "float-left");
        assert_eq!(left.frame(&closed), (410, 560, 160, 200));
        assert_eq!(left.frame(&open), (410, 510, 412, 300));
        let right = strip_at(StripEdge::Float, (0.75, 0.5));
        assert_eq!(right.layout(), "float-right");
        assert_eq!(right.frame(&closed), (1370, 560, 160, 200));
        assert_eq!(right.frame(&open), (1118, 510, 412, 300));
        // A place that is no longer on the display is brought back onto it.
        let low = strip_at(StripEdge::Float, (1.0, 1.0));
        assert_eq!(low.frame(&closed), (1770, 900, 160, 200));
    }

    #[test]
    fn a_saved_strip_spot_survives_nonsense() {
        assert_eq!(parse_strip_spot("0.25,0.75"), (0.25, 0.75));
        assert_eq!(parse_strip_spot("7,-2"), (1.0, 0.0));
        assert_eq!(parse_strip_spot("NaN,0.2"), (0.5, 0.5));
        assert_eq!(parse_strip_spot(""), (0.5, 0.5));
    }

    #[test]
    fn a_memo_dragged_towards_the_strip_opens_it_before_the_pointer_gets_there() {
        let top = (800, 0, 400, 12);
        let card_at = |x: i32, y: i32| (x, y, 360, 420);
        // Held by its header, 20 px into the card.
        assert!(!memo_nears_strip(top, (900, 300), card_at(850, 280), 1.0));
        assert!(memo_nears_strip(top, (900, 130), card_at(850, 110), 1.0));
        // At the same height but far along the edge.
        assert!(!memo_nears_strip(top, (300, 30), card_at(250, 10), 1.0));
        // On a bottom strip the card arrives long before the pointer in its header.
        let bottom = (800, 1068, 400, 12);
        assert!(memo_nears_strip(bottom, (900, 640), card_at(850, 620), 1.0));
        assert!(!memo_nears_strip(
            bottom,
            (900, 500),
            card_at(850, 480),
            1.0
        ));
        // The distance is the same to the eye on a Retina display.
        assert!(memo_nears_strip(top, (900, 250), card_at(850, 230), 2.0));
    }

    #[test]
    fn a_strip_with_many_tabs_stops_at_the_ends_of_the_edge() {
        let size = strip_size(5000.0, 24.0, 5000.0, 24.0);
        let frame = |edge| strip_at(edge, (0.2, 0.8)).frame(&size);
        assert_eq!(frame(StripEdge::Top), (10, 20, 1920, 24));
        assert_eq!(frame(StripEdge::Right), (1906, 20, 24, 1080));
    }

    #[test]
    fn pin_screen_choice_keeps_cursor_every_display_or_a_named_display() {
        assert_eq!(normalize_pin_screen(""), "cursor");
        assert_eq!(normalize_pin_screen("nope"), "cursor");
        assert_eq!(normalize_pin_screen("all"), "all");
        assert_eq!(normalize_pin_screen("display:Dell"), "display:Dell");
        assert_eq!(normalize_pin_edge("left"), "left");
        assert_eq!(normalize_pin_edge("float"), "float");
        assert_eq!(normalize_pin_edge("nope"), "top");
        assert_eq!(monitor_key(Some("Dell"), 0, 0), "display:Dell");
        assert_eq!(monitor_key(None, 1920, 0), "display:1920,0");
    }
}

/// Area two rectangles `(x, y, w, h)` share.
fn shared_area(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> i64 {
    let w = overlap_span(a.0, a.2, b.0, b.0.saturating_add(b.2)).max(0);
    let h = overlap_span(a.1, a.3, b.1, b.1.saturating_add(b.3)).max(0);
    i64::from(w) * i64::from(h)
}

/// Moves `card` so it covers as little of the `taken` cards as it can while staying in
/// `area`: beside, above, or below one of them, whichever is nearest among the least
/// covering. All rectangles are `(x, y, w, h)` of the visible card. A card that covers
/// nothing stays where it is.
pub(super) fn clear_of_cards(
    card: (i32, i32, i32, i32),
    area: (i32, i32, i32, i32),
    taken: &[(i32, i32, i32, i32)],
    gap: i32,
) -> (i32, i32) {
    let (x, y, w, h) = card;
    let covered = |cx: i32, cy: i32| -> i64 {
        taken
            .iter()
            .map(|other| shared_area((cx, cy, w, h), *other))
            .sum()
    };
    if covered(x, y) == 0 {
        return (x, y);
    }
    let (ax, ay, aw, ah) = area;
    let inside = |cx: i32, cy: i32| -> (i32, i32) {
        let max_x = (ax + aw - w).max(ax);
        let max_y = (ay + ah - h).max(ay);
        (cx.clamp(ax, max_x), cy.clamp(ay, max_y))
    };
    let mut candidates = vec![(x, y)];
    for &(tx, ty, tw, th) in taken {
        candidates.push(inside(tx + tw + gap, y));
        candidates.push(inside(tx - w - gap, y));
        candidates.push(inside(x, ty + th + gap));
        candidates.push(inside(x, ty - h - gap));
    }
    candidates
        .into_iter()
        .min_by_key(|&(cx, cy)| {
            let distance = i64::from(cx - x).pow(2) + i64::from(cy - y).pow(2);
            (covered(cx, cy), distance)
        })
        .unwrap_or((x, y))
}

#[cfg(test)]
mod clear_of_cards_tests {
    use super::clear_of_cards;

    const AREA: (i32, i32, i32, i32) = (0, 0, 3000, 2000);

    #[test]
    fn a_card_that_covers_nothing_stays() {
        let taken = [(0, 0, 500, 500)];
        assert_eq!(
            clear_of_cards((600, 0, 400, 400), AREA, &taken, 8),
            (600, 0)
        );
    }

    #[test]
    fn a_card_on_top_of_a_pinned_one_moves_beside_it() {
        // The pinned card sits where the new memo would open; there is room on its left.
        let taken = [(1500, 300, 1200, 1600)];
        let (x, y) = clear_of_cards((1500, 300, 1200, 1600), AREA, &taken, 8);
        assert_eq!((x, y), (1500 - 1200 - 8, 300));
    }

    #[test]
    fn with_no_free_room_it_takes_the_least_covering_spot() {
        let taken = [(0, 0, 3000, 1000)];
        // Only the lower half of the screen is free; the card fits there.
        assert_eq!(
            clear_of_cards((100, 100, 800, 900), AREA, &taken, 8),
            (100, 1008)
        );
        // A card taller than the free part still ends as low as the screen allows.
        assert_eq!(
            clear_of_cards((100, 100, 800, 1500), AREA, &taken, 8),
            (100, 500)
        );
    }
}
