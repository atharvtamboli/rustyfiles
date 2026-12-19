//! Settings and menu entry points for the Windows HyperFloat worker.

use std::time::Duration;

use gpui_kit::{App, Global};
use rf_win::dock::hyperfloat::{Edge, HyperFloat, Labels, Options};
use rf_win::dock::winops::WinRef;

use crate::{settings::Settings, t};

struct FloatHost(HyperFloat);
impl Global for FloatHost {}

pub(super) fn options(s: &Settings, animations: bool) -> Option<Options> {
    s.dock_hyperfloat.then(|| Options {
        hover: s.dock_hyperfloat_hover,
        retract: s.dock_hyperfloat_retract,
        hover_delay: Duration::from_millis(u64::from(s.dock_hyperfloat_hover_delay.min(20)) * 100),
        retract_delay: Duration::from_millis(u64::from(s.dock_hyperfloat_retract_delay.clamp(4, 60)) * 100),
        animation: Duration::from_millis(if animations { u64::from(s.dock_hyperfloat_animation.min(60)) * 10 } else { 0 }),
        size: s.dock_hyperfloat_size.clamp(25, 90),
        bubble_size: i32::from(s.dock_hyperfloat_bubble_size.clamp(48, 96)),
        edge: if s.dock_hyperfloat_edge == 0 { Edge::Left } else { Edge::Right },
        bar: s.dock_hyperfloat_bar,
        pin: s.dock_hyperfloat_pin,
        magnet: s.dock_hyperfloat_magnet,
        stack: s.dock_hyperfloat_stack,
        remember: s.dock_hyperfloat_remember,
        opacity: s.dock_hyperfloat_opacity,
        inactive: s.dock_hyperfloat_inactive,
        width: s.dock_hyperfloat_width,
        height: s.dock_hyperfloat_height,
        exclude: s.dock_hyperfloat_exclude.clone(),
        shortcut: s.dock_hyperfloat_shortcut.clone(),
        yield_fullscreen: s.dock_hyperfloat_fullscreen,
    })
}

pub(super) fn enabled(cx: &App) -> bool {
    cx.has_global::<FloatHost>() && cx.try_global::<Settings>().is_some_and(|s| s.dock_hyperfloat)
}

pub(super) fn on_settings(cx: &mut App) {
    let configured = cx.try_global::<Settings>().and_then(|s| options(s, crate::settings::animations()));
    if let Some(host) = cx.try_global::<FloatHost>() {
        host.0.configure(configured);
    } else if let Some(configured) = configured {
        let labels = Labels {
            controls: [t!("Kapat"), t!("Küçült"), t!("Geri yükle")],
            title: "HyperFloat",
            expand: t!("HyperFloat'u aç"),
            tuck: t!("Kenara çek"),
            pin: t!("Yüzen pencereyi sabitle"),
            unpin: t!("Yüzen pencerenin sabitlemesini kaldır"),
            opposite: t!("Karşı kenara taşı"),
            restore: t!("Pencereyi eski boyutuna döndür"),
        };
        match HyperFloat::start(configured, labels) {
            Ok(host) => cx.set_global(FloatHost(host)),
            Err(err) => log::warn!("HyperFloat could not start: {err}"),
        }
    }
}

pub(super) fn open(window: WinRef, cx: &App) {
    if enabled(cx) {
        cx.global::<FloatHost>().0.open(window);
    }
}

pub(super) fn take(cx: &mut App) -> Option<HyperFloat> {
    cx.has_global::<FloatHost>().then(|| cx.remove_global::<FloatHost>().0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_settings_do_not_enable_hyperfloat() {
        let s = Settings::parse_lenient_pub("dock_enabled = true").unwrap();
        assert!(options(&s, true).is_none());
    }

    #[test]
    fn hyperfloat_respects_reduced_motion_and_bounds_file_edits() {
        let s = Settings { dock_hyperfloat: true, dock_hyperfloat_bubble_size: 0, ..Settings::default() };
        let o = options(&s, false).unwrap();
        assert_eq!(o.animation, Duration::ZERO);
        assert_eq!(o.bubble_size, 48);
    }
}
