use std::time::{Duration, Instant};

use crate::dock::layout::Rect;
use crate::dock::winmove::fitted_rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
}

pub(super) fn device_px(logical: i32, dpi: u32) -> i32 {
    (i64::from(logical) * i64::from(if dpi == 0 { 96 } else { dpi }) / 96) as i32
}

pub(super) fn preset(size: u8, width: u8, height: u8) -> (i32, i32) {
    match size {
        30 => (240, 360),
        35 => (270, 405),
        50 => (340, 510),
        60 | 75 => (400, 600),
        90 => (i32::from(width.clamp(22, 60)) * 10, i32::from(height.clamp(33, 90)) * 10),
        _ => (300, 450),
    }
}

pub(super) fn initial_rect(work: Rect, size: (i32, i32), dpi: u32, occupied: &[Rect]) -> Rect {
    let gap = device_px(16, dpi);
    let width = device_px(size.0, dpi).min((work.width() - 2 * gap).max(1));
    let height = device_px(size.1, dpi).min((work.height() - 2 * gap).max(1));
    let top = work.top + (work.height() - height) / 2;
    let cols = ((work.width() - gap) / (width + gap)).max(1);
    let start = work.left + (work.width() - cols * (width + gap) + gap) / 2;
    let mut candidates = (0..cols).map(|col| Rect::from_xywh(start + col * (width + gap), top, width, height));
    candidates.find(|r| occupied.iter().all(|o| r.left >= o.right + gap || r.right + gap <= o.left
        || r.top >= o.bottom + gap || r.bottom + gap <= o.top)).unwrap_or_else(|| {
        let shift = (occupied.len() as i32 % 6) * gap;
        fitted_rect(Rect::from_xywh(start + shift, top + shift, width, height), work)
    })
}

pub(super) fn attract(r: Rect, work: Rect, dpi: u32, held: Option<Edge>) -> (Rect, Option<Edge>) {
    let distance = |e| if e == Edge::Left { r.left - work.left } else { work.right - r.right };
    let side = if distance(Edge::Left) < distance(Edge::Right) { Edge::Left } else { Edge::Right };
    let d = distance(side);
    let range = device_px(if held == Some(side) { 60 } else { 40 }, dpi);
    if d >= range || r.width() >= work.width() { return (r, None); }
    let delta = (device_px(12, dpi) - d) * (range - d.max(0)) / range.max(1);
    let x = if side == Edge::Left { r.left + delta } else { r.left - delta };
    (Rect::from_xywh(x, r.top, r.width(), r.height()), Some(side))
}

pub(super) fn snap_edge(window: Rect, work: Rect, dpi: u32) -> Option<Edge> {
    let near = device_px(24, dpi);
    let left = (window.left - work.left).abs();
    let right = (work.right - window.right).abs();
    match (left <= near, right <= near) {
        (true, false) => Some(Edge::Left),
        (false, true) => Some(Edge::Right),
        _ => None,
    }
}

pub(super) fn expanded_rect(window: Rect, work: Rect, edge: Edge, dpi: u32) -> Rect {
    let gap = device_px(42, dpi);
    let x = match edge {
        Edge::Left => work.left + gap,
        Edge::Right => work.right - window.width() - gap,
    };
    fitted_rect(Rect::from_xywh(x, window.top, window.width(), window.height()), work)
}

/// Search near the requested height first. A full edge is left as it is; the caller can try the other side.
pub(super) fn bubble_rect(work: Rect, edge: Edge, center: i32, diameter: i32, occupied: &[Rect]) -> Option<Rect> {
    let gap = (diameter / 8).max(1);
    let stride = diameter + gap;
    let lo = work.top + gap;
    let hi = work.bottom - diameter - gap;
    if hi < lo {
        return None;
    }
    let top = (center - diameter / 2).clamp(lo, hi);
    let half = diameter / 2;
    let x = match edge {
        Edge::Left => work.left - half,
        Edge::Right => work.right - half,
    };
    let free = |y| {
        let r = Rect::from_xywh(x, y, diameter, diameter);
        occupied.iter().all(|o| r.bottom + gap <= o.top || o.bottom + gap <= r.top).then_some(r)
    };
    for n in 0..=(hi - lo) / stride + 1 {
        for y in [top + n * stride, top - n * stride] {
            if let Some(r) = free(y.clamp(lo, hi)) {
                return Some(r);
            }
        }
    }
    // The first lane can be obstructed by a bubble dragged off the grid; try the ends of the occupied intervals too.
    occupied.iter().filter_map(|o| {
        let y = o.bottom + gap;
        (y <= hi).then(|| free(y.max(lo))).flatten()
    }).min_by_key(|r| (r.top - top).abs())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Motion {
    Expanded,
    Sliding { from: Rect, to: Rect, start: Instant, retract: bool, interruptible: bool },
    Collapsed,
}

pub(super) fn slide(from: Rect, to: Rect, start: Instant, now: Instant, duration: Duration) -> Option<Rect> {
    let t = now.saturating_duration_since(start).as_secs_f64() / duration.as_secs_f64();
    if duration.is_zero() || t >= 1.0 {
        return None;
    }
    let f = 1.0 - (-7.0 * t).exp() * (1.0 + 7.0 * t);
    let at = |a: i32, b: i32| a + (f64::from(b - a) * f).round() as i32;
    Some(Rect::from_xywh(at(from.left, to.left), at(from.top, to.top), to.width(), to.height()))
}

#[derive(Default)]
pub(super) struct Dwell(Option<Instant>);

impl Dwell {
    pub fn elapsed(&mut self, condition: bool, delay: Duration, now: Instant) -> bool {
        if !condition {
            self.0 = None;
            return false;
        }
        now.duration_since(*self.0.get_or_insert(now)) >= delay
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portrait_slots_respect_work_areas_and_dpi() {
        let work = Rect::new(-1920, 40, 0, 1080);
        let mut used = Vec::new();
        for _ in 0..5 {
            let r = initial_rect(work, preset(40, 0, 0), 96, &used);
            assert_eq!((r.width(), r.height()), (300, 450));
            assert!(work.covers(&r));
            assert!(used.iter().all(|o| o.right + 16 <= r.left));
            used.push(r);
        }
        let big = initial_rect(work, preset(40, 0, 0), 192, &[]);
        assert_eq!((big.width(), big.height()), (600, 900));
        assert_eq!(preset(90, 1, 2), (220, 330));
    }

    #[test]
    fn attraction_has_a_release_band() {
        let work = Rect::new(0, 0, 1920, 1080);
        let r = Rect::from_xywh(50, 30, 300, 450);
        assert_eq!(attract(r, work, 96, None).1, None);
        assert_eq!(attract(r, work, 96, Some(Edge::Left)).1, Some(Edge::Left));
    }

    #[test]
    fn snapping_scales_with_dpi_and_never_tucks_a_full_width_window() {
        let work = Rect::new(-1440, 20, 0, 920);
        assert_eq!(snap_edge(Rect::new(-1405, 20, -850, 400), work, 144), Some(Edge::Left));
        assert_eq!(snap_edge(Rect::new(-1405, 20, -850, 400), work, 96), None);
        assert_eq!(snap_edge(work, work, 144), None);
        assert!(work.covers(&expanded_rect(Rect::new(0, 0, 620, 460), work, Edge::Right, 144)));
    }

    #[test]
    fn a_new_bubble_stays_half_visible_and_avoids_existing_bubbles() {
        let work = Rect::new(-1600, -850, 0, -50);
        let first = bubble_rect(work, Edge::Left, -600, 60, &[]).unwrap();
        let second = bubble_rect(work, Edge::Left, -600, 60, &[first]).unwrap();
        let right = bubble_rect(work, Edge::Right, -600, 60, &[]).unwrap();
        assert_eq!(first.left, -1630);
        assert_eq!(right.right, 30);
        assert!(second.top > first.bottom || second.bottom < first.top);
        assert!(bubble_rect(Rect::new(-1600, -850, 0, -780), Edge::Left, -815, 60, &[]).is_none());
    }

    #[test]
    fn interrupted_hover_and_busy_retraction_start_a_fresh_delay() {
        let mut dwell = Dwell::default();
        let t = Instant::now();
        let delay = Duration::from_millis(200);
        assert!(!dwell.elapsed(true, delay, t));
        assert!(!dwell.elapsed(false, delay, t + delay));
        assert!(!dwell.elapsed(true, delay, t + delay));
        assert!(dwell.elapsed(true, delay, t + delay * 2));
    }

    #[test]
    fn a_slide_ends_at_the_requested_placement() {
        let t = Instant::now();
        let from = Rect::from_xywh(10, 10, 100, 80);
        let to = Rect::from_xywh(30, 10, 100, 80);
        let duration = Duration::from_millis(200);
        assert_eq!(slide(from, to, t, t, duration), Some(from));
        assert!(slide(from, to, t, t + duration / 2, duration).unwrap().left > 10);
        assert_eq!(slide(from, to, t, t + duration, duration), None);
    }
}
