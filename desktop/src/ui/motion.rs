//! The web's motion (`web/src/lib/ui/motion.ts` and the CSS transitions) for GPUI:
//!
//! - [`cubic_bezier`] and [`ease`]: CSS easing, also for `Animation::new(d).with_easing(..)`.
//! - [`Tween`]: a number easing to a target (the sidebar slide, the selected room's glide).
//! - [`hover`]: a CSS `transition` on hover (fills and colours, `--dur-1`, ease-out), kept per element id.
//! - [`Roster`] and [`pose`]: things that come and go (people in voice, unread badges) and the preset pose of each
//!   one at a time: [`ROW`] and [`BUMP`] in, a reversed shorter ease-in out, and `--dur-calm` opacity only under
//!   reduced motion.
//! - [`member`]: a voice row joining or leaving: it opens, then slides in; it greys, then closes.
//! - [`Slide`]: a sliding selector (`slides`): the picked option's fill glides from the one picked before.
//! - [`roll`]: number flip (`Roll.svelte`): each changed digit rolls out and the new one in.
//! - [`reveal_radius`]: the theme switch's circle (`reveal`).
//! - 3.0 motion B: [`sun`], [`breathe`] and [`sunrise`] (the call connecting), [`shake`] (talking while muted) and
//!   [`blink`] (the empty states' face, two frames).
//!
//! The tokens and reduced motion live in `theme::Motion`. Anything moving asks for the next frame itself
//! (`window.request_animation_frame()`), so an idle window draws nothing.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Bounds, Div, ElementId, IntoElement, ParentElement, Pixels, Point, SharedString, Styled,
    Window, canvas, div, point, px, size,
};

use super::theme::{Motion, tokens};

/// The easing CSS draws for `cubic-bezier(x1, y1, x2, y2)`: progress in time (0 to 1) to progress of the value.
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32) -> impl Fn(f32) -> f32 + Clone + 'static {
    let (x1, y1, x2, y2) = (x1 as f64, y1 as f64, x2 as f64, y2 as f64);
    // B(t) = 3(1-t)^2 t p1 + 3(1-t) t^2 p2 + t^3, with p0 = 0 and p3 = 1.
    let at = |p1: f64, p2: f64, t: f64| {
        ((1. - 3. * p2 + 3. * p1) * t + (3. * p2 - 6. * p1)) * t * t + 3. * p1 * t
    };
    let slope = |p1: f64, p2: f64, t: f64| {
        (3. - 9. * p2 + 9. * p1) * t * t + (6. * p2 - 12. * p1) * t + 3. * p1
    };
    move |x: f32| {
        let x = (x as f64).clamp(0., 1.);
        // Newton first, bisection if it does not settle (flat spots in x).
        let mut t = x;
        for _ in 0..8 {
            let d = slope(x1, x2, t);
            if d.abs() < 1e-6 {
                break;
            }
            t = (t - (at(x1, x2, t) - x) / d).clamp(0., 1.);
        }
        if (at(x1, x2, t) - x).abs() > 1e-6 {
            let (mut lo, mut hi) = (0., 1.);
            for _ in 0..40 {
                t = (lo + hi) / 2.;
                if at(x1, x2, t) < x { lo = t } else { hi = t }
            }
        }
        at(y1, y2, t) as f32
    }
}

/// An easing from a token (`Motion::ease_out` and the others).
pub fn ease(c: [f32; 4]) -> impl Fn(f32) -> f32 + Clone + 'static {
    cubic_bezier(c[0], c[1], c[2], c[3])
}

/// A value moving from `from` to `to` over `dur` from `start`, eased.
#[derive(Clone, Debug)]
pub struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    dur: Duration,
    ease: [f32; 4],
}

impl Tween {
    /// At rest at `v`.
    pub fn new(v: f32) -> Tween {
        Tween {
            from: v,
            to: v,
            start: Instant::now(),
            dur: Duration::ZERO,
            ease: [0., 0., 1., 1.],
        }
    }

    pub fn target(&self) -> f32 {
        self.to
    }

    /// The value at `now`.
    pub fn at(&self, now: Instant) -> f32 {
        let t = fraction(self.start, now, self.dur);
        self.from + (self.to - self.from) * ease(self.ease)(t)
    }

    pub fn running(&self, now: Instant) -> bool {
        fraction(self.start, now, self.dur) < 1.
    }

    /// Heads for `v` from wherever it is now, like a CSS transition that changes target half way.
    pub fn go(&mut self, v: f32, now: Instant, dur: Duration, ease: [f32; 4]) {
        if v == self.to {
            return;
        }
        self.from = self.at(now);
        (self.to, self.start, self.dur, self.ease) = (v, now, dur, ease);
    }
}

/// How far through `dur` `now` is, 0 to 1 (1 for a zero duration).
pub fn fraction(start: Instant, now: Instant, dur: Duration) -> f32 {
    if dur.is_zero() {
        return 1.;
    }
    (now.saturating_duration_since(start).as_secs_f32() / dur.as_secs_f32()).clamp(0., 1.)
}

/// A hover transition (`transition: background-color var(--dur-1) var(--ease-out)`): 0 at rest, 1 hovered, eased
/// in between. Kept per `id` across frames; give the element the same id and pass the listener to its `on_hover`.
/// Instant under reduced motion, as the web's transitions are.
pub fn hover(
    id: impl Into<ElementId>,
    window: &mut Window,
    cx: &mut App,
) -> (f32, impl Fn(&bool, &mut Window, &mut App) + 'static) {
    let m = &tokens(cx).motion;
    let dur = m.or(m.dur_1, Duration::ZERO);
    transition(id, dur, window, cx)
}

/// [`hover`] with its own duration (the gear's turn is `--dur-3`). `id` must differ from other transitions'.
pub fn transition(
    id: impl Into<ElementId>,
    dur: Duration,
    window: &mut Window,
    cx: &mut App,
) -> (f32, impl Fn(&bool, &mut Window, &mut App) + 'static) {
    fade(id, dur, dur, window, cx)
}

/// [`transition`] with one length on the way in and another on the way out: a message row's highlight is `--dur-2`
/// in and `--dur-3` out, so moving between rows crossfades.
pub fn fade(
    id: impl Into<ElementId>,
    dur_in: Duration,
    dur_out: Duration,
    window: &mut Window,
    cx: &mut App,
) -> (f32, impl Fn(&bool, &mut Window, &mut App) + 'static) {
    let ease = tokens(cx).motion.ease_out;
    let state = window.use_keyed_state(id, cx, |_, _| Tween::new(0.));
    let now = Instant::now();
    let t = state.read(cx);
    let v = t.at(now);
    if t.running(now) {
        window.request_animation_frame();
    }
    let listen = move |on: &bool, _: &mut Window, cx: &mut App| {
        let (to, dur) = if *on { (1., dur_in) } else { (0., dur_out) };
        state.update(cx, |t, cx| {
            t.go(to, Instant::now(), dur, ease);
            cx.notify();
        });
    };
    (v, listen)
}

/// A value easing to `target` over `dur` (ease-out), kept per `id`, like a CSS transition on a state change: the
/// fold chevron's turn. Pass `Duration::ZERO` under reduced motion.
pub fn follow(
    id: impl Into<ElementId>,
    target: f32,
    dur: Duration,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let ease = tokens(cx).motion.ease_out;
    follow_eased(id, target, dur, ease, window, cx)
}

/// [`follow`] with its own easing: a switch's knob lands with `--ease-pop`.
pub fn follow_eased(
    id: impl Into<ElementId>,
    target: f32,
    dur: Duration,
    ease: [f32; 4],
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let state = window.use_keyed_state(id, cx, |_, _| Tween::new(target));
    let now = Instant::now();
    state.update(cx, |t, _| t.go(target, now, dur, ease));
    let t = state.read(cx);
    if t.running(now) {
        window.request_animation_frame();
    }
    t.at(now)
}

/// When the element kept by `id` was first drawn (in a run of frames that drew it), for a preset's enter pose.
pub fn since(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Instant {
    *window
        .use_keyed_state(id, cx, |_, _| Instant::now())
        .read(cx)
}

/// A motion preset of `motion.ts`: the move's length and easing on the way in.
#[derive(Clone, Copy, Debug)]
pub struct Preset {
    pub dur: fn(&Motion) -> Duration,
    pub ease: fn(&Motion) -> [f32; 4],
}

/// `row`: a person joins or leaves voice, 8 px from the left, `--dur-2`.
pub const ROW: Preset = Preset {
    dur: |m| m.dur_2,
    ease: |m| m.ease_out,
};
/// `bump`: an unread count comes or changes, scale 0.6 to 1, `--dur-2`, `--ease-pop`.
pub const BUMP: Preset = Preset {
    dur: |m| m.dur_2,
    ease: |m| m.ease_pop,
};

/// `grow`: the reaction picker, from the button you clicked: 6 px up (GPUI has no element scale, so not the web's
/// 0.92), `--dur-2`, `--ease-pop`.
pub const GROW: Preset = Preset {
    dur: |m| m.dur_2,
    ease: |m| m.ease_pop,
};

/// The reaction sparks (`sparks` in reaction-motion.ts): five 4 px accent dots thrown from a pill's middle when you add
/// your reaction, over `--dur-3` plus `--dur-2`, ease-out, shrinking to 0.4 as they fade. Each dot's offset from the
/// middle, its size and its opacity; `None` once over, and always under reduced motion.
pub fn sparks(m: &Motion, start: Instant, now: Instant) -> Option<[(f32, f32, f32, f32); 5]> {
    if m.reduced {
        return None;
    }
    let x = fraction(start, now, m.dur_3 + m.dur_2);
    if x >= 1. {
        return None;
    }
    let e = ease(m.ease_out)(x);
    Some(std::array::from_fn(|i| {
        let a = (-150. + 30. * i as f32).to_radians();
        (
            16. * a.cos() * e,
            16. * a.sin() * e,
            4. * (1. - 0.6 * e),
            1. - e,
        )
    }))
}

/// `rise`: a new message (and the web's timeline pills), 6 px up, `--dur-3`.
pub const RISE: Preset = Preset {
    dur: |m| m.dur_3,
    ease: |m| m.ease_out,
};
/// `swap`: another room in the timeline, 4 px up, `--dur-2`.
pub const SWAP: Preset = Preset {
    dur: |m| m.dur_2,
    ease: |m| m.ease_out,
};
/// `pop`: popovers, menus and the @ list, scale 0.97 to 1, `--dur-2`.
pub const POP: Preset = Preset {
    dur: |m| m.dur_2,
    ease: |m| m.ease_out,
};

/// The jump flash (`flash` in motion.ts): how much of `--accent-subtle` is on the row, 0 to 1. Five `--dur-2` long,
/// linear: in over the first fifth, held, out over the last. Under reduced motion it is on at once for 600 ms. None once
/// it is over.
pub fn flash(m: &Motion, start: Instant, now: Instant) -> Option<f32> {
    let gone = now.saturating_duration_since(start);
    if m.reduced {
        return (gone < Duration::from_millis(600)).then_some(1.);
    }
    let x = fraction(start, now, m.dur_2 * 5);
    (x < 1.).then(|| (x / 0.2).min(1.).min((1. - x) / 0.2))
}

/// A typing dot's hop (`.dots` in Composer.svelte): `since` the last typing event, dot `i` (starting `i` x 50 ms late)
/// rises 3 px and comes back over `--dur-3`, ease-out over the whole hop. Its offset in px, up negative; 0 at rest and
/// always under reduced motion. Once per event, never a loop.
pub fn hop(m: &Motion, since: Duration, i: usize) -> f32 {
    let delay = Duration::from_millis(50 * i as u64);
    if m.reduced {
        return 0.;
    }
    let Some(t) = since.checked_sub(delay) else {
        return 0.;
    };
    let x = t.as_secs_f32() / m.dur_3.as_secs_f32();
    if x >= 1. {
        return 0.;
    }
    let p = ease(m.ease_out)(x);
    -3. * if p < 0.5 { 2. * p } else { 2. - 2. * p }
}

/// Where a preset is: `opacity`, and `t`, how far the move is from its start pose (0) to its rest pose (1). Under
/// reduced motion `t` stays 1 and only the opacity fades.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub opacity: f32,
    pub t: f32,
}

/// The pose of `p` started at `start`: entering, or leaving (`out`: backwards in `--dur-out`, ease-in). `None` once
/// it is over.
pub fn pose(m: &Motion, p: Preset, out: bool, start: Instant, now: Instant) -> Option<Pose> {
    let dur = if m.reduced {
        m.dur_calm
    } else if out {
        m.dur_out
    } else {
        (p.dur)(m)
    };
    let x = fraction(start, now, dur);
    if x >= 1. {
        return None;
    }
    let e = ease(if out { m.ease_in } else { (p.ease)(m) })(x);
    // anime.js eases every property with the one easing; the opacity is clamped where ease-pop overshoots.
    let opacity = (if out { 1. - e } else { e }).clamp(0., 1.);
    let t = if m.reduced {
        1.
    } else if out {
        1. - e
    } else {
        e
    };
    Some(Pose { opacity, t })
}

/// A voice row joining or leaving (`member` in motion-late.ts): `open`, how much of its height (or width, folded) it
/// takes, 0 to 1; `opacity`; and `t`, its 8 px slide from the left, 0 at the start pose and 1 at rest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Member {
    pub open: f32,
    pub opacity: f32,
    pub t: f32,
}

/// How long a joining or leaving voice row moves: `--dur-3`, or `--dur-calm` under reduced motion.
pub fn member_dur(m: &Motion) -> Duration {
    if m.reduced { m.dur_calm } else { m.dur_3 }
}

/// The pose of a voice row that came (or left, `out`) at `start`. In: it opens over the first half of `--dur-3`, then
/// slides in and fades up over the second, each half ease-out. Out: it greys to 0.4 over the first half, then fades
/// out and closes, each half ease-in. The rows below move with it instead of jumping. GPUI has no element scale or
/// grayscale, so the web's avatar pop and grey filter are left out: the fade carries it. Reduced motion: an opacity fade
/// in place over `--dur-calm`. `None` once it is over.
pub fn member(m: &Motion, out: bool, start: Instant, now: Instant) -> Option<Member> {
    let x = fraction(start, now, member_dur(m));
    if x >= 1. {
        return None;
    }
    if m.reduced {
        let o = ease(m.ease_out)(x);
        let opacity = if out { 1. - o } else { o };
        return Some(Member {
            open: 1.,
            opacity,
            t: 1.,
        });
    }
    let first = x < 0.5;
    let h = if first { x * 2. } else { x * 2. - 1. };
    Some(if out {
        let e = ease(m.ease_in)(h);
        if first {
            Member {
                open: 1.,
                opacity: 1. - 0.6 * e,
                t: 1.,
            }
        } else {
            Member {
                open: 1. - e,
                opacity: 0.4 * (1. - e),
                t: 1.,
            }
        }
    } else {
        let e = ease(m.ease_out)(h);
        if first {
            Member {
                open: e,
                opacity: 0.,
                t: 0.,
            }
        } else {
            Member {
                open: 1.,
                opacity: e,
                t: e,
            }
        }
    })
}

/// A sliding selector (`slides` in motion.ts): when the picked option changes, a fill glides from the old option's box
/// to the new one's (place and width, `--dur-3` with a little overshoot, `--ease-glide`), drawn first in the container so it sits under the text,
/// while the new option draws no fill of its own. Kept per id across frames. None under reduced motion.
#[derive(Clone, Default)]
pub struct Slide(Rc<RefCell<SlideState>>);

#[derive(Default)]
struct SlideState {
    origin: Point<Pixels>,
    boxes: HashMap<usize, Bounds<Pixels>>,
    at: Option<usize>,
    from: Option<(Bounds<Pixels>, Instant)>,
}

impl Slide {
    /// The slide of the control `id`, with option `at` picked now.
    pub fn new(id: impl Into<ElementId>, at: usize, window: &mut Window, cx: &mut App) -> Slide {
        let reduced = tokens(cx).motion.reduced;
        let s = window
            .use_keyed_state(id, cx, |_, _| Slide::default())
            .read(cx)
            .clone();
        {
            let mut st = s.0.borrow_mut();
            if st.at != Some(at) {
                let from = st.at.and_then(|i| st.boxes.get(&i).copied());
                st.from = from.filter(|_| !reduced).map(|b| (b, Instant::now()));
                st.at = Some(at);
            }
        }
        s
    }

    /// The fill's box in the container now, while it glides; `None` once there.
    pub fn fill(&self, window: &mut Window, cx: &App) -> Option<Bounds<Pixels>> {
        let m = &tokens(cx).motion;
        let mut st = self.0.borrow_mut();
        let (from, start) = st.from?;
        let to = *st.boxes.get(&st.at?)?;
        let x = fraction(start, Instant::now(), m.dur_3);
        if x >= 1. {
            st.from = None;
            return None;
        }
        window.request_animation_frame();
        let e = ease(m.ease_glide)(x);
        let mid = |a: Pixels, b: Pixels| a + (b - a) * e;
        Some(Bounds {
            origin: point(
                mid(from.origin.x, to.origin.x) - st.origin.x,
                mid(from.origin.y, to.origin.y) - st.origin.y,
            ),
            size: size(
                mid(from.size.width, to.size.width),
                mid(from.size.height, to.size.height),
            ),
        })
    }

    /// The picked option's fill is on its way.
    pub fn gliding(&self) -> bool {
        self.0.borrow().from.is_some()
    }

    /// `container` with the gliding fill: call it before adding the options, so the fill paints under them.
    /// `radius` and `color` are the option's fill.
    pub fn under(
        &self,
        container: Div,
        radius: Pixels,
        color: impl Into<gpui::Hsla>,
        window: &mut Window,
        cx: &App,
    ) -> Div {
        self.under_marked(container, radius, color, None, window, cx)
    }

    /// [`Slide::under`] whose fill also carries a marker bar (`bar`: the switcher's 2 px accent bar, drawn by
    /// [`marker_bar`]) while it glides.
    pub fn under_marked(
        &self,
        container: Div,
        radius: Pixels,
        color: impl Into<gpui::Hsla>,
        bar: Option<gpui::Hsla>,
        window: &mut Window,
        cx: &App,
    ) -> Div {
        let fill = self.fill(window, cx);
        let s = self.0.clone();
        let color = color.into();
        container
            .relative()
            .child(
                canvas(
                    move |b, _, _| s.borrow_mut().origin = b.origin,
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .when_some(fill, |d, b| {
                d.child(
                    div()
                        .absolute()
                        .left(b.origin.x)
                        .top(b.origin.y)
                        .w(b.size.width)
                        .h(b.size.height)
                        .rounded(radius)
                        .bg(color)
                        .when_some(bar, |d, c| d.child(marker_bar(c))),
                )
            })
    }

    /// Put in option `i` (positioned): it writes down where the option is.
    pub fn track(&self, i: usize) -> impl IntoElement {
        let s = self.0.clone();
        canvas(
            move |b, _, _| {
                s.borrow_mut().boxes.insert(i, b);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }
}

/// The switcher's marker bar (`.marker::before` in Switcher.svelte): 2 px of `color` at the left of a 36 px row, 16 px
/// tall.
pub fn marker_bar(color: gpui::Hsla) -> Div {
    div()
        .absolute()
        .left_0()
        .top(px(10.))
        .bottom(px(10.))
        .w(px(2.))
        .rounded(px(2.))
        .bg(color)
}

/// Number flip (`roll` in motion.ts, `Roll.svelte`): `text` with each digit that changed since the last frame rolling,
/// the old one out and the new one in, both `--dur-2` ease-out, up when the number grows. Columns line up from the
/// right, so 9 to 10 rolls a new tens digit in. `line` is the text's line height. Kept per `id`; `still` (the first
/// hello's calm) changes it at once. Reduced motion: a `--dur-calm` fade in place.
pub fn roll(
    id: impl Into<ElementId>,
    text: &str,
    line: Pixels,
    still: bool,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    #[derive(Default)]
    struct Roll {
        cur: String,
        prev: String,
        at: Option<Instant>,
        up: bool,
    }
    let m = tokens(cx).motion.clone();
    let st = window.use_keyed_state(id, cx, |_, _| Roll {
        cur: text.to_string(),
        ..Roll::default()
    });
    let now = Instant::now();
    let value = |t: &str| {
        t.chars()
            .filter(char::is_ascii_digit)
            .collect::<String>()
            .parse::<u64>()
            .unwrap_or(0)
    };
    st.update(cx, |r, _| {
        if r.cur != text {
            r.up = value(text) >= value(&r.cur);
            r.prev = std::mem::replace(&mut r.cur, text.to_string());
            r.at = (!still).then_some(now);
        }
    });
    let r = st.read(cx);
    let dur = if m.reduced { m.dur_calm } else { m.dur_2 };
    let x = r.at.map_or(1., |at| fraction(at, now, dur));
    if x < 1. {
        window.request_animation_frame();
    }
    let e = ease(m.ease_out)(x);
    let (cur, prev): (Vec<char>, Vec<char>) = (r.cur.chars().collect(), r.prev.chars().collect());
    let sign = if r.up { 1. } else { -1. };
    div().flex().children(cur.iter().enumerate().map(|(i, &c)| {
        let back = cur.len() - i; // from the right
        let old = prev.len().checked_sub(back).map(|j| prev[j]);
        let glyph = |c: char| SharedString::from(c.to_string());
        if x >= 1. || old == Some(c) {
            return div().child(glyph(c));
        }
        let (dy_in, dy_out) = if m.reduced {
            (px(0.), px(0.))
        } else {
            (line * (sign * (1. - e)), line * (-sign * e))
        };
        div()
            .relative()
            .overflow_hidden()
            .h(line)
            .child(div().invisible().child(glyph(c)))
            .when_some(old, |d, o| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(dy_out)
                        .opacity(1. - e)
                        .child(glyph(o)),
                )
            })
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(dy_in)
                    .opacity(e)
                    .child(glyph(c)),
            )
    }))
}

/// The call connecting, on the main pane's foot (`sunrise.ts` on the web). While you join, or a dropped call comes
/// back, the band breathes; when the call is up the sun rises once and fades into the static band. Then nothing moves
/// while the call runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sun {
    Breathe,
    Rise,
}

/// The next phase from the last one: `sun()` of `sunrise.ts`. A rise is held while joined until it is over (the caller
/// clears it then); leaving, or a join that fails, just stops.
pub fn sun(prev: Option<Sun>, connecting: bool, joined: bool) -> Option<Sun> {
    if connecting {
        Some(Sun::Breathe)
    } else if prev.is_some() && joined {
        Some(Sun::Rise)
    } else {
        None
    }
}

/// The breathing band's strength `since` it began (`@keyframes breathe`): 0.45 up to 1 over `--dur-breathe`, then back
/// down, ease-in-out each way. Under reduced motion a still band at 0.6 (the web's `.sun` opacity).
pub fn breathe(m: &Motion, since: Duration) -> f32 {
    if m.reduced {
        return 0.6;
    }
    let x = since.as_secs_f32() / m.dur_breathe.as_secs_f32().max(1e-3);
    let up = x % 2. < 1.;
    let e = cubic_bezier(0.42, 0., 0.58, 1.)(if up { x.fract() } else { 1. - x.fract() });
    0.45 + 0.55 * e
}

/// The sun rising (`@keyframes sunrise`, `--dur-sunrise`, ease-out per step): its opacity and how far below its rest it
/// is, as a fraction of its height. Up from 30 % lower and from half to full in the first half, then it fades out in
/// place. None once over, and always under reduced motion.
pub fn sunrise(m: &Motion, start: Instant, now: Instant) -> Option<(f32, f32)> {
    if m.reduced {
        return None;
    }
    let x = fraction(start, now, m.dur_sunrise);
    if x >= 1. {
        return None;
    }
    let e = ease(m.ease_out);
    Some(if x < 0.5 {
        let k = e(x / 0.5);
        (0.5 + 0.5 * k, 0.3 * (1. - k))
    } else {
        (1. - e((x - 0.5) / 0.5), 0.)
    })
}

/// The mic's one shake on talking while muted (`@keyframes shake`, `--dur-shake`, ease-out per step): its x offset.
/// None once over, and always under reduced motion.
pub fn shake(m: &Motion, start: Instant, now: Instant) -> Option<f32> {
    const STEPS: [(f32, f32); 6] = [
        (0., 0.),
        (0.2, -3.),
        (0.4, 3.),
        (0.6, -2.),
        (0.8, 1.),
        (1., 0.),
    ];
    if m.reduced {
        return None;
    }
    let x = fraction(start, now, m.dur_shake);
    if x >= 1. {
        return None;
    }
    let i = STEPS.iter().rposition(|s| s.0 <= x).unwrap_or(0).min(4);
    let ((x0, a), (x1, b)) = (STEPS[i], STEPS[i + 1]);
    Some(a + (b - a) * ease(m.ease_out)((x - x0) / (x1 - x0)))
}

/// The face's blink as two frames (`@keyframes blink`, every 5 s, shut at 95 %): shut from 4.68 s to 4.84 s of each
/// 5 s. Whether the eyes are shut `since` the face came, and how long until that changes.
pub fn blink(since: Duration) -> (bool, Duration) {
    const EVERY: u64 = 5000;
    const SHUT: u64 = 4680;
    const OPEN: u64 = 4840;
    let ms = since.as_millis() as u64 % EVERY;
    let (shut, next) = if ms < SHUT {
        (false, SHUT - ms)
    } else if ms < OPEN {
        (true, OPEN - ms)
    } else {
        (false, EVERY - ms + SHUT)
    };
    (shut, Duration::from_millis(next.max(1)))
}

/// The theme switch's circle (`reveal` in motion.ts): its radius `x` of the way through `--dur-reveal`, eased out,
/// reaching the window corner farthest from `at`.
pub fn reveal_radius(m: &Motion, at: Point<Pixels>, window: Bounds<Pixels>, x: f32) -> Pixels {
    let far = |v: Pixels, lo: Pixels, hi: Pixels| (v - lo).max(hi - v);
    let (w, h) = (
        far(at.x, window.left(), window.right()),
        far(at.y, window.top(), window.bottom()),
    );
    px((f32::from(w).powi(2) + f32::from(h).powi(2)).sqrt()) * ease(m.ease_out)(x)
}

/// Things that come and go, by key: when each came, and the ones that left with where they were and when, kept until
/// `keep` has passed. While calm (`settle`, like `motion.ts`: the first hello fills the sidebar), arrivals count as
/// long since and departures are not kept.
#[derive(Debug)]
pub struct Roster<K, V> {
    came: HashMap<K, Instant>,
    /// (key, value, index it had, when it left).
    gone: Vec<(K, V, usize, Instant)>,
    last: Vec<(K, V)>,
    calm_until: Option<Instant>,
}

impl<K, V> Default for Roster<K, V> {
    fn default() -> Self {
        Roster {
            came: HashMap::new(),
            gone: vec![],
            last: vec![],
            calm_until: None,
        }
    }
}

impl<K: Hash + Eq + Clone, V: Clone> Roster<K, V> {
    /// No motion until `until`.
    pub fn settle(&mut self, until: Instant) {
        self.calm_until = Some(until);
    }

    /// The keys shown now, in order.
    pub fn sync(&mut self, now: Instant, keep: Duration, cur: Vec<(K, V)>) {
        let calm = self.calm_until.is_some_and(|u| now < u);
        let long_ago = now.checked_sub(Duration::from_secs(60)).unwrap_or(now);
        for (k, _) in &cur {
            if !self.came.contains_key(k) {
                self.came
                    .insert(k.clone(), if calm { long_ago } else { now });
            }
            self.gone.retain(|g| &g.0 != k);
        }
        for (i, (k, v)) in self.last.iter().enumerate() {
            if !cur.iter().any(|c| &c.0 == k) {
                self.came.remove(k);
                if !calm {
                    self.gone.push((k.clone(), v.clone(), i, now));
                }
            }
        }
        self.gone
            .retain(|g| now.saturating_duration_since(g.3) < keep);
        self.last = cur;
    }

    /// When `k` came (long ago for the ones there from the start).
    pub fn came(&self, k: &K) -> Option<Instant> {
        self.came.get(k).copied()
    }

    pub fn gone(&self) -> &[(K, V, usize, Instant)] {
        &self.gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparks_fan_out_over_the_top_and_are_gone_after_dur_3_plus_dur_2() {
        let m = Motion::default();
        let t0 = Instant::now();
        let mid = sparks(&m, t0, t0 + Duration::from_millis(190)).unwrap();
        assert!(mid.iter().all(|s| s.1 < 0.), "all upwards: {mid:?}");
        assert!(
            (mid[0].0 + mid[4].0).abs() < 1e-3 && mid[2].0.abs() < 1e-3,
            "symmetric: {mid:?}"
        );
        assert!(mid[2].2 < 4. && mid[2].3 < 1.);
        assert_eq!(sparks(&m, t0, t0 + m.dur_3 + m.dur_2), None);
        let calm = Motion {
            reduced: true,
            ..Motion::default()
        };
        assert_eq!(sparks(&calm, t0, t0), None);
    }

    #[test]
    fn member_opens_first_then_slides_in_and_greys_first_then_closes() {
        let m = Motion::default();
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        // In, --dur-3 = 220 ms: the first half opens it, unseen and still left; the second slides and fades it in.
        let a = member(&m, false, t0, at(55)).unwrap();
        assert!(
            a.open > 0. && a.open < 1. && a.opacity == 0. && a.t == 0.,
            "{a:?}"
        );
        let b = member(&m, false, t0, at(110)).unwrap();
        assert_eq!(b.open, 1.);
        let c = member(&m, false, t0, at(165)).unwrap();
        assert!(
            c.open == 1. && c.opacity > 0. && c.opacity < 1. && c.t > 0.,
            "{c:?}"
        );
        assert_eq!(member(&m, false, t0, at(220)), None);
        // Out: greys to 0.4 at full height, then closes.
        let d = member(&m, true, t0, at(109)).unwrap();
        assert!(d.open == 1. && d.opacity > 0.4, "{d:?}");
        let e = member(&m, true, t0, at(165)).unwrap();
        assert!(e.open < 1. && e.opacity < 0.4, "{e:?}");
        assert_eq!(member(&m, true, t0, at(220)), None);
    }

    #[test]
    fn member_under_reduced_motion_only_fades_in_place() {
        let m = Motion {
            reduced: true,
            ..Motion::default()
        };
        let t0 = Instant::now();
        for out in [false, true] {
            let p = member(&m, out, t0, t0 + Duration::from_millis(40)).unwrap();
            assert_eq!((p.open, p.t), (1., 1.));
            assert!(p.opacity > 0. && p.opacity < 1.);
            assert_eq!(member(&m, out, t0, t0 + m.dur_calm), None);
        }
    }

    #[test]
    fn a_typing_dot_hops_once_then_rests() {
        let m = Motion::default();
        let ms = Duration::from_millis;
        assert_eq!(hop(&m, ms(0), 0), 0.);
        assert!(hop(&m, ms(40), 0) < -1., "{}", hop(&m, ms(40), 0));
        assert_eq!(hop(&m, ms(40), 1), 0., "the second dot waits 50 ms");
        assert_eq!(hop(&m, m.dur_3 + ms(100), 2), 0.);
        assert!((-3.0..=0.).contains(&hop(&m, ms(100), 0)));
        let calm = Motion {
            reduced: true,
            ..Motion::default()
        };
        assert_eq!(hop(&calm, ms(40), 0), 0.);
    }

    #[test]
    fn matches_css_cubic_bezier() {
        // Reference values: x solved by bisection to 1e-30 in JS. `ease` at 0.5 is the well-known 0.8024.
        let cases: [([f32; 4], [f32; 5]); 4] = [
            (
                [0.25, 0.1, 0.25, 1.],
                [0.094796, 0.408511, 0.802403, 0.960459, 0.994316],
            ),
            (
                [0.42, 0., 1., 1.],
                [0.017027, 0.093465, 0.315357, 0.621862, 0.839428],
            ),
            (
                Motion::default().ease_out,
                [0.15625, 0.60722, 0.877834, 0.97548, 0.996459],
            ),
            (
                Motion::default().ease_pop,
                [0.403933, 0.816289, 1.087401, 1.059647, 1.012616],
            ),
        ];
        for (c, want) in cases {
            let f = ease(c);
            for (x, w) in [0.1, 0.25, 0.5, 0.75, 0.9].into_iter().zip(want) {
                assert!((f(x) - w).abs() < 1e-4, "{c:?} at {x}: {} want {w}", f(x));
            }
            assert!(f(0.).abs() < 1e-6 && (f(1.) - 1.).abs() < 1e-6);
        }
    }

    #[test]
    fn reduced_motion_is_calm() {
        let mut m = Motion::default();
        assert_eq!(m.dur(m.dur_3), m.dur_3);
        m.reduced = true;
        assert_eq!(m.dur(m.dur_3), m.dur_calm);
    }

    #[test]
    fn a_tween_eases_and_turns_back_from_where_it_is() {
        let m = Motion::default();
        let t0 = Instant::now();
        let mut t = Tween::new(0.);
        t.go(1., t0, m.dur_1, m.ease_out);
        let half = t.at(t0 + m.dur_1 / 2);
        assert!((half - ease(m.ease_out)(0.5)).abs() < 1e-5, "{half}");
        assert!(t.running(t0 + m.dur_1 / 2) && !t.running(t0 + m.dur_1));
        assert_eq!(t.at(t0 + m.dur_1), 1.);
        // Back half way: from the value it had, not from 1.
        t.go(0., t0 + m.dur_1 / 2, m.dur_1, m.ease_out);
        assert!((t.at(t0 + m.dur_1 / 2) - half).abs() < 1e-5);
        assert_eq!(t.at(t0 + m.dur_1 * 2), 0.);
    }

    #[test]
    fn presets_pose_in_and_out() {
        let mut m = Motion::default();
        let t0 = Instant::now();
        let p = pose(&m, ROW, false, t0, t0 + m.dur_2 / 2).unwrap();
        assert!((p.t - ease(m.ease_out)(0.5)).abs() < 1e-5 && p.opacity == p.t);
        assert!(pose(&m, ROW, false, t0, t0 + m.dur_2).is_none());
        // ease-pop overshoots the scale, never the opacity.
        let b = pose(&m, BUMP, false, t0, t0 + m.dur_2 * 3 / 4).unwrap();
        assert!(b.t > 1. && b.opacity == 1.);
        let o = pose(&m, ROW, true, t0, t0 + m.dur_out / 2).unwrap();
        assert!((o.t - (1. - ease(m.ease_in)(0.5))).abs() < 1e-5);
        assert!(pose(&m, ROW, true, t0, t0 + m.dur_out).is_none());
        m.reduced = true;
        let r = pose(&m, ROW, false, t0, t0 + m.dur_calm / 2).unwrap();
        assert_eq!(r.t, 1., "no move under reduced motion");
        assert!(r.opacity > 0. && r.opacity < 1.);
    }

    #[test]
    fn the_flash_fades_in_holds_and_fades_out() {
        let mut m = Motion::default();
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        // 5 x 160 ms: in over 160, held to 640, out by 800.
        assert!((flash(&m, t0, at(80)).unwrap() - 0.5).abs() < 0.01);
        assert_eq!(flash(&m, t0, at(400)), Some(1.));
        assert!((flash(&m, t0, at(720)).unwrap() - 0.5).abs() < 0.01);
        assert_eq!(flash(&m, t0, at(800)), None);
        m.reduced = true;
        assert_eq!(flash(&m, t0, at(10)), Some(1.), "no fade");
        assert_eq!(flash(&m, t0, at(600)), None);
    }

    #[test]
    fn motion_b_poses() {
        let mut m = Motion::default();
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        // sunrise.ts: breathe while connecting, rise once on connect, stop on a leave or a failed join.
        assert_eq!(sun(None, true, false), Some(Sun::Breathe));
        assert_eq!(sun(Some(Sun::Breathe), false, true), Some(Sun::Rise));
        assert_eq!(sun(Some(Sun::Rise), false, true), Some(Sun::Rise));
        assert_eq!(sun(Some(Sun::Breathe), false, false), None);
        assert_eq!(sun(None, false, true), None, "already in the call: no rise");
        // Breathe: 0.45 to 1 over 1.2 s and back.
        assert!((breathe(&m, ms(0)) - 0.45).abs() < 1e-4);
        assert!((breathe(&m, ms(1200)) - 1.).abs() < 1e-3);
        assert!((breathe(&m, ms(2400)) - 0.45).abs() < 1e-3);
        assert!(breathe(&m, ms(1800)) > 0.45 && breathe(&m, ms(1800)) < 1.);
        // Rise: up in the first half, then it fades.
        let (o, d) = sunrise(&m, t0, t0).unwrap();
        assert!((o - 0.5).abs() < 1e-4 && (d - 0.3).abs() < 1e-4);
        let (o, d) = sunrise(&m, t0, t0 + ms(600)).unwrap();
        assert!((o - 1.).abs() < 1e-3 && d.abs() < 1e-3, "{o} {d}");
        assert!(sunrise(&m, t0, t0 + ms(900)).unwrap().0 < 1.);
        assert!(sunrise(&m, t0, t0 + ms(1200)).is_none());
        // Shake: left 3, right 3, left 2, right 1, home, in 320 ms.
        assert!((shake(&m, t0, t0 + ms(64)).unwrap() + 3.).abs() < 1e-3);
        assert!((shake(&m, t0, t0 + ms(128)).unwrap() - 3.).abs() < 1e-3);
        assert!(shake(&m, t0, t0 + ms(320)).is_none());
        // Blink: two frames, shut 160 ms near the end of every 5 s.
        assert_eq!(blink(ms(0)), (false, ms(4680)));
        assert_eq!(blink(ms(4700)), (true, ms(140)));
        assert_eq!(blink(ms(4900)), (false, ms(4780)));
        assert!(blink(ms(5000 + 4700)).0);
        m.reduced = true;
        assert_eq!(breathe(&m, ms(300)), 0.6, "a still band");
        assert!(sunrise(&m, t0, t0).is_none() && shake(&m, t0, t0).is_none());
    }

    #[test]
    fn a_roster_sees_who_came_and_who_left() {
        let t0 = Instant::now();
        let keep = Duration::from_millis(120);
        let mut r: Roster<&str, i32> = Roster::default();
        r.settle(t0 + Duration::from_secs(1));
        r.sync(t0, keep, vec![("a", 1), ("b", 2)]);
        assert!(
            r.came(&"a").unwrap() < t0,
            "there from the start: no motion"
        );
        r.sync(t0, keep, vec![("b", 2)]);
        assert!(r.gone().is_empty(), "calm: no exit");
        let t1 = t0 + Duration::from_secs(2);
        r.sync(t1, keep, vec![("b", 2), ("c", 3)]);
        assert_eq!(r.came(&"c"), Some(t1));
        r.sync(t1, keep, vec![("c", 3)]);
        assert_eq!(r.gone(), [("b", 2, 0, t1)]);
        r.sync(t1 + keep, keep, vec![("c", 3)]);
        assert!(r.gone().is_empty(), "dropped once its exit is over");
        // Back before the exit ended: in again.
        r.sync(t1, keep, vec![]);
        r.sync(t1, keep, vec![("c", 3)]);
        assert!(r.gone().is_empty() && r.came(&"c") == Some(t1));
    }
}
