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

pub(super) fn initial_rect(work: Rect, source: Rect, size: u8, dpi: u32) -> Rect {
    let width = (work.width() * i32::from(size) / 100).min(source.width()).max(device_px(320, dpi));
    let height = (work.height() * i32::from(size) / 100).min(source.height()).max(device_px(220, dpi));
    fitted_rect(Rect::from_xywh(source.left, source.top, width, height), work)
}

pub(super) fn snap_edge(window: Rect, work: Rect, dpi: u32) -> Option<Edge> {
    let near = device_px(28, dpi);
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
    let f = 1.0 - (1.0 - t).powi(3);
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
    fn snapping_scales_with_dpi_and_never_tucks_a_full_width_window() {
        let work = Rect::new(-1440, 20, 0, 920);
        assert_eq!(snap_edge(Rect::new(-1403, 20, -850, 400), work, 144), Some(Edge::Left));
        assert_eq!(snap_edge(Rect::new(-1403, 20, -850, 400), work, 96), None);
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
