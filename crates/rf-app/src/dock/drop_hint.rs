//! The islands say where the thing in the hand can go. While an icon is dragged (out of the Start panel, out of the middle island,
//! out of the left one), every island that would take it wears a dashed outline from the moment the drag begins, and the one under
//! the pointer wears the dock's highlight with a full outline: where it can be let go is seen before the pointer gets there, and
//! where it will land is seen when it does.
//!
//! The drags switch it on and off ([`show`], [`clear`]); the islands draw it ([`overlay`], one call in each one's render). It is
//! two small values and nothing else: at rest nothing is drawn and no frame is asked for.

use gpui_kit::*;

use super::look::Palette;

/// What an island shows while something is in the hand.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Hint {
    /// Nothing is in the hand, or nothing this island takes.
    #[default]
    Off,
    /// The island takes what is in the hand, and the pointer is somewhere else: a dashed outline.
    Can,
    /// The pointer is over it: letting go lands here. The highlight and a full outline.
    Over,
}

/// What an island shows for a thing it takes (`takes`), with the pointer over it or not. Pure.
pub fn hint(takes: bool, over: bool) -> Hint {
    match (takes, over) {
        (false, _) => Hint::Off,
        (true, false) => Hint::Can,
        (true, true) => Hint::Over,
    }
}

/// The two islands that take drops.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct DropHints {
    middle: Hint,
    left: Hint,
}

impl Global for DropHints {}

fn now(cx: &App) -> DropHints {
    cx.try_global::<DropHints>().copied().unwrap_or_default()
}

/// What the middle island shows.
pub fn middle(cx: &App) -> Hint {
    now(cx).middle
}

/// What the left island shows.
pub fn left(cx: &App) -> Hint {
    now(cx).left
}

/// Sets what the two islands show. An island draws again only when its own value changed.
///
/// The islands are told by their ids, not through an update of their own: this is called from inside an island's update (the island
/// the icon was taken out of), and an island updated from its own update ends the program.
pub fn show(middle: Hint, left: Hint, cx: &mut App) {
    let was = now(cx);
    let next = DropHints { middle, left };
    if was == next {
        return;
    }
    cx.set_global(next);
    // (every monitor's dock: the drop may come to any of them)
    if was.middle != middle {
        for (_, island) in super::host::middle_islands(cx) {
            cx.notify(island.entity_id());
        }
    }
    if was.left != left {
        for island in super::host::left_islands(cx) {
            cx.notify(island.entity_id());
        }
    }
}

/// The drag is over: nothing is shown.
pub fn clear(cx: &mut App) {
    show(Hint::Off, Hint::Off, cx);
}

/// The outline (and under the pointer the highlight) over an island's glass (`glass`: left, top, width, height in the island's
/// window; `None` when the glass is the whole box), `None` when the island has nothing to say. Drawn under the icons.
pub fn overlay(hint: Hint, pal: Palette, glass: Option<[Pixels; 4]>, radius: Pixels) -> Option<Div> {
    let frame = || {
        let d = div().absolute().rounded(radius).border_1();
        match glass {
            Some(g) => d.left(g[0]).top(g[1]).w(g[2]).h(g[3]),
            None => d.inset_0(),
        }
    };
    match hint {
        Hint::Off => None,
        Hint::Can => Some(frame().border_dashed().border_color(outline(pal, CAN_ALPHA))),
        Hint::Over => Some(frame().bg(pal.hover_fill().hsla()).border_color(outline(pal, OVER_ALPHA))),
    }
}

/// How strong the outline is: the dashed one must be seen at a glance on glass over any wallpaper, the full one says "here".
const CAN_ALPHA: f32 = 0.55;
const OVER_ALPHA: f32 = 0.85;

/// The outline's colour: the island's text colour (light on dark glass, dark on light), so it is seen on either.
fn outline(pal: Palette, alpha: f32) -> Hsla {
    let mut c = pal.text().hsla();
    c.a *= alpha;
    c
}

#[cfg(test)]
mod tests {
    // (not `super::*`: gpui's own `test` attribute would come with it)
    use super::{DropHints, Hint, hint};

    #[test]
    fn nothing_is_shown_until_a_drag_says_so() {
        // (no app here: only the pure default can be looked at)
        assert_eq!(DropHints::default(), DropHints { middle: Hint::Off, left: Hint::Off });
    }

    #[test]
    fn an_island_that_takes_the_drop_is_outlined_and_lit_under_the_pointer() {
        assert_eq!(hint(true, false), Hint::Can);
        assert_eq!(hint(true, true), Hint::Over);
        // an island that does not take it says nothing, wherever the pointer is
        assert_eq!(hint(false, false), Hint::Off);
        assert_eq!(hint(false, true), Hint::Off);
    }
}
