//! The web app's base components (`web/src/lib/ui/c/`), with the metrics and colours of their `<style>` blocks. Every
//! colour comes from the [`Tokens`](super::theme::Tokens) global, so a style or accent change repaints them.
//!
//! Button and IconButton fade their hover colours in `--dur-1` (`motion::hover`). An IconButton's `tip` is the
//! `data-tip` tooltip, drawn by GPUI after its 500 ms hover (the web's 400) next to the mouse, not centred under the
//! button. Not ported yet: focus-visible rings (GPUI 0.2.2 has no focus-visible), the press scale (GPUI scales only
//! an svg).
//!
//! 3.0 motion B: a hovered primary or secondary button gets an amber shadow ([`hover_light`]); a [`Switch`]'s knob
//! springs and a [`check`] draws in; [`name_bar`] is the speaking mark on a name; [`sun_rise`] is the call's sunrise;
//! [`face`] is the empty states' amber face.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::{Animation, AnimationExt};
use gpui::{
    AnyElement, App, AppContext, ClickEvent, Div, ElementId, Entity, Global, Hsla, ImageSource,
    InteractiveElement, IntoElement, ObjectFit, ParentElement, Pixels, RenderImage, RenderOnce,
    SharedString, StatefulInteractiveElement, StyleRefinement, Styled, StyledImage, Transformation,
    Window, anchored, deferred, div, img, percentage, px, transparent_black,
};
use gpui_component::StyledExt;
use gpui_component::input::{Input, InputState};
use gpui_component::slider::{Slider, SliderState};

use super::icons::{icon, icon_bold, spinner};
use super::motion;
use super::theme::{TEXT_LG, TEXT_SM, TEXT_XS, TextStepExt, Tokens, tokens};

type OnClick = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type OnBool = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// CSS `truncate`: one line cut with an ellipsis. GPUI's own `truncate()` (no wrap) measures the text once before its
/// width is known and keeps that size, so it clips without an ellipsis; this wraps at the width and keeps one line.
pub trait Ellipsis: Styled + Sized {
    fn ellipsis(self) -> Self {
        self.overflow_hidden().text_ellipsis().line_clamp(1)
    }
}

impl<T: Styled> Ellipsis for T {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Variant {
    /// The accent fill: at most one per view.
    Primary,
    /// The primary for Join voice (`call` in `Button.svelte`): the accent as a gradient, a heavier icon, and a soft
    /// glow on hover.
    Call,
    #[default]
    Secondary,
    Ghost,
    Danger,
    DangerGhost,
}

/// `Button.svelte`: 32 px tall (28 small), 12 px sides (8 small), 6 px gap, 1 px border, `--radius`, `--weight-ui`.
/// `loading` hides the label behind a spinner of the same width and ignores clicks.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    variant: Variant,
    small: bool,
    loading: bool,
    disabled: bool,
    icon: Option<&'static str>,
    on_click: Option<OnClick>,
    style: StyleRefinement,
}

impl Button {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Button {
            id: id.into(),
            label: label.into(),
            variant: Variant::Secondary,
            small: false,
            loading: false,
            disabled: false,
            icon: None,
            on_click: None,
            style: StyleRefinement::default(),
        }
    }
    pub fn variant(mut self, v: Variant) -> Self {
        self.variant = v;
        self
    }
    pub fn primary(self) -> Self {
        self.variant(Variant::Primary)
    }
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
    pub fn loading(mut self, on: bool) -> Self {
        self.loading = on;
        self
    }
    pub fn disabled(mut self, on: bool) -> Self {
        self.disabled = on;
        self
    }
    /// An icon before the label.
    pub fn icon(mut self, name: &'static str) -> Self {
        self.icon = Some(name);
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (h, on_hover) = motion::hover(self.id.clone(), window, cx);
        let t = tokens(cx);
        let none: Hsla = transparent_black();
        // (fill, border, text) at rest, then on hover.
        let (rest, hover): ((Hsla, Hsla, Hsla), (Hsla, Hsla, Hsla)) = match self.variant {
            Variant::Primary => (
                (t.accent.into(), none, t.on_accent.into()),
                (t.accent_hover.into(), none, t.on_accent.into()),
            ),
            // The fill is the gradient below; this colour shows only while disabled.
            Variant::Call => (
                (t.accent.into(), none, t.on_accent.into()),
                (t.accent.into(), none, t.on_accent.into()),
            ),
            // Hovered, the border turns `--accent-line` (motion B, idea 2).
            Variant::Secondary => (
                (t.bg_element.into(), t.line.into(), t.fg.into()),
                (t.bg_hover.into(), t.accent_line.into(), t.fg.into()),
            ),
            Variant::Ghost => (
                (none, none, t.fg_2.into()),
                (t.bg_hover.into(), none, t.fg.into()),
            ),
            // color-mix(in oklab, danger-solid, fg 8%), here in sRGB.
            Variant::Danger => (
                (t.danger_solid.into(), none, t.on_danger.into()),
                (
                    mix(t.danger_solid.into(), t.fg.into(), 0.08),
                    none,
                    t.on_danger.into(),
                ),
            ),
            Variant::DangerGhost => (
                (none, none, t.danger_fg.into()),
                (t.danger_subtle.into(), none, t.danger_fg.into()),
            ),
        };
        let disabled = self.disabled && !self.loading;
        let rest = if disabled {
            let fill = if self.variant == Variant::Ghost {
                none
            } else {
                t.bg_element.into()
            };
            let line = if self.variant == Variant::Ghost {
                none
            } else {
                t.line_subtle.into()
            };
            (fill, line, t.fg_disabled.into())
        } else {
            rest
        };
        let live = !disabled && !self.loading;
        let on_click = self.on_click.filter(|_| live);
        // The 100 ms transition of fill, border and text.
        let h = if live { h } else { 0. };
        let rest = (
            mix(rest.0, hover.0, h),
            mix(rest.1, hover.1, h),
            mix(rest.2, hover.2, h),
        );
        let text = if self.loading { none } else { rest.2 };
        let call = self.variant == Variant::Call && !disabled;
        // `linear-gradient(135deg, --accent-hover, --accent)`; both ends pass the accent's text rule.
        let fill: gpui::Background = if call {
            gpui::linear_gradient(
                135.,
                gpui::linear_color_stop(t.accent_hover, 0.),
                gpui::linear_color_stop(t.accent, 1.),
            )
        } else {
            rest.0.into()
        };
        // The hover glow: a 1 px ring and a 16 px blur in the accent, eased with the hover.
        let glow: Hsla = t.accent.into();
        let around = |color: Hsla, blur: f32, spread: f32| gpui::BoxShadow {
            color,
            offset: gpui::point(px(0.), px(0.)),
            blur_radius: px(blur),
            spread_radius: px(spread),
        };
        let light = hover_light(t, self.variant).filter(|_| live && h > 0.);
        let shadow = if call && h > 0. {
            Some(vec![
                around(glow.opacity(0.35 * h), 0., 1.),
                around(glow.opacity(0.45 * h), 16., 2.),
            ])
        } else {
            light.map(|c| vec![around(c.opacity(h), 12., 0.)])
        };
        let bold = self.variant == Variant::Call;
        div()
            .id(self.id)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .h(px(if self.small { 28. } else { 32. }))
            .px(px(if self.small { 8. } else { 12. }))
            .border_1()
            .border_color(rest.1)
            .rounded(t.radius)
            .bg(fill)
            .when_some(shadow, |d, s| d.shadow(s))
            .text_color(text)
            .text_step(TEXT_SM)
            .font_weight(t.weight_ui)
            .whitespace_nowrap()
            .when(live, |d| d.on_hover(on_hover))
            .when_some(on_click, |d, f| d.on_click(move |e, w, cx| f(e, w, cx)))
            .refine_style(&self.style)
            .when_some(self.icon, |d, name| {
                let i = if bold { icon_bold(name) } else { icon(name) };
                d.child(i.text_color(text))
            })
            .child(self.label)
            .when(self.loading, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(spinner().text_color(rest.2).with_animation(
                            "spin",
                            Animation::new(Duration::from_millis(800)).repeat(),
                            |s, delta| {
                                s.with_transformation(Transformation::rotate(percentage(delta)))
                            },
                        )),
                )
            })
    }
}

/// Motion B, idea 2: the web's light under the pointer is a radial gradient, which GPUI does not draw. A hovered
/// primary or secondary button gets an amber shadow (12 px blur) with its hover fill instead: the accent at 30 % around
/// a fill, `--btn-light-line` around an outline. Call keeps its own glow; ghost and danger get none. None under
/// reduced motion, like the web's light.
pub fn hover_light(t: &Tokens, v: Variant) -> Option<Hsla> {
    if t.motion.reduced {
        return None;
    }
    match v {
        Variant::Primary => Some(Hsla::from(t.accent).opacity(0.3)),
        Variant::Secondary => Some(t.btn_light_line()),
        _ => None,
    }
}

/// `IconButton.svelte`: a 32 px square, `--radius`, the icon in `--fg-2`. `pressed` is a toggle that is on; `danger`
/// draws the icon in the danger colour.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: &'static str,
    pressed: bool,
    danger: bool,
    disabled: bool,
    turn: bool,
    tip: Option<SharedString>,
    on_click: Option<OnClick>,
}

impl IconButton {
    pub fn new(id: impl Into<ElementId>, icon: &'static str) -> Self {
        IconButton {
            id: id.into(),
            icon,
            pressed: false,
            danger: false,
            disabled: false,
            turn: false,
            tip: None,
            on_click: None,
        }
    }
    /// The label as a tooltip on hover (`tip` in IconButton.svelte).
    pub fn tip(mut self, label: impl Into<SharedString>) -> Self {
        self.tip = Some(label.into());
        self
    }
    /// The Settings gear: a third of a turn on hover (its six teeth line up again), `--dur-3`, ease-out. None under
    /// reduced motion.
    pub fn turn(mut self) -> Self {
        self.turn = true;
        self
    }
    pub fn pressed(mut self, on: bool) -> Self {
        self.pressed = on;
        self
    }
    pub fn danger(mut self, on: bool) -> Self {
        self.danger = on;
        self
    }
    pub fn disabled(mut self, on: bool) -> Self {
        self.disabled = on;
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (h, on_hover) = motion::hover(self.id.clone(), window, cx);
        let turn = self.turn.then(|| {
            let m = &tokens(cx).motion;
            let dur = m.or(m.dur_3, Duration::ZERO);
            let id = ElementId::NamedChild(Box::new(self.id.clone()), "turn".into());
            motion::transition(id, dur, window, cx)
        });
        let angle = turn.as_ref().map_or(0., |t| t.0 * 120.);
        let turn = turn.map(|t| t.1);
        let t = tokens(cx);
        let fg: Hsla = if self.disabled {
            t.fg_disabled.into()
        } else if self.danger {
            t.danger_fg.into()
        } else if self.pressed {
            t.fg.into()
        } else {
            t.fg_2.into()
        };
        let hover_fg: Hsla = if self.danger {
            t.danger_fg.into()
        } else {
            t.fg.into()
        };
        let live = !self.disabled;
        let h = if live { h } else { 0. };
        let rest_bg: Hsla = if self.pressed {
            t.bg_selected.into()
        } else {
            transparent_black()
        };
        let hover_bg: Hsla = if self.pressed {
            t.bg_selected.into()
        } else {
            t.bg_hover.into()
        };
        let fg = mix(fg, hover_fg, h);
        div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(32.))
            .rounded(t.radius)
            .text_color(fg)
            .bg(mix(rest_bg, hover_bg, h))
            .when(live, |d| {
                d.on_hover(move |on, w, cx| {
                    on_hover(on, w, cx);
                    if let Some(f) = &turn {
                        f(on, w, cx);
                    }
                })
            })
            .when_some(self.on_click.filter(|_| live), |d, f| {
                d.on_click(move |e, w, cx| f(e, w, cx))
            })
            .when_some(self.tip, |d, tip| {
                d.tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into())
            })
            .child(
                icon(self.icon)
                    .text_color(fg)
                    .with_transformation(Transformation::rotate(gpui::Radians(angle.to_radians()))),
            )
    }
}

/// A tooltip view with `label`, for `.tooltip(move |_, cx| tip(label, cx))`.
pub fn tip(label: impl Into<SharedString>, cx: &mut App) -> gpui::AnyView {
    let label = label.into();
    cx.new(|_| Tip(label)).into()
}

/// The `[data-tip]::after` box of app.css: 4 px by 8 px, a `--line-subtle` border, `--radius-sm`, `--bg-raised`,
/// 12/16 text in `--fg`, one line.
struct Tip(SharedString);

impl gpui::Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        div()
            .px(px(8.))
            .py(px(4.))
            .border_1()
            .border_color(t.line_subtle)
            .rounded(t.radius_sm)
            .bg(t.bg_raised)
            .text_color(t.fg)
            .text_step(TEXT_XS)
            .whitespace_nowrap()
            .child(self.0.clone())
    }
}

/// `Field.svelte`: the label (13/20, `--weight-ui`, `--fg`) over the control with a 6 px gap, then the error (12/16,
/// danger) or else the help line (12/16, `--fg-2`). `value` shows at the right of the label.
#[derive(IntoElement)]
pub struct Field {
    label: SharedString,
    value: Option<SharedString>,
    help: Option<SharedString>,
    error: Option<SharedString>,
    children: Vec<AnyElement>,
}

impl Field {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Field {
            label: label.into(),
            value: None,
            help: None,
            error: None,
            children: vec![],
        }
    }
    pub fn value(mut self, v: impl Into<SharedString>) -> Self {
        self.value = Some(v.into());
        self
    }
    pub fn help(mut self, v: impl Into<SharedString>) -> Self {
        self.help = Some(v.into()).filter(|s: &SharedString| !s.is_empty());
        self
    }
    pub fn error(mut self, v: impl Into<SharedString>) -> Self {
        self.error = Some(v.into()).filter(|s: &SharedString| !s.is_empty());
        self
    }
}

impl ParentElement for Field {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Field {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let label = div()
            .text_step(TEXT_SM)
            .font_weight(t.weight_ui)
            .text_color(t.fg)
            .child(self.label);
        let head = match self.value {
            None => label,
            Some(v) => div()
                .flex()
                .items_baseline()
                .justify_between()
                .gap_4()
                .child(label)
                .child(div().text_step(TEXT_SM).text_color(t.fg_2).child(v)),
        };
        let below = match (self.error, self.help) {
            (Some(e), _) => Some(div().text_step(TEXT_XS).text_color(t.danger_fg).child(e)),
            (None, Some(h)) => Some(div().text_step(TEXT_XS).text_color(t.fg_2).child(h)),
            _ => None,
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(head)
            .children(self.children)
            .children(below)
    }
}

/// `TextInput.svelte` (the `.control` look of app.css): 32 px tall, 10 px sides, 1 px `--line` border, `--radius`,
/// `--bg-element`, 13 px text, placeholder in `--fg-3`. Focus draws the border in `--focus` (the web draws a 2 px
/// outline 2 px outside; GPUI has no outline). Hover (`--line-strong`) is not drawn: `Input` takes no hover style.
pub fn text_input(state: &Entity<InputState>, cx: &App) -> Input {
    let t = tokens(cx);
    // Styled::h, not Input::h (the multi-line height).
    Styled::h(Input::new(state), px(32.))
        .w_full()
        .px(px(10.))
        .py_0()
        .bg(t.bg_element)
        .border_1()
        .border_color(t.line)
        .rounded(t.radius)
        .text_step(TEXT_SM)
        .text_color(t.fg)
}

/// `PasswordInput.svelte`: a text input with room for a Show toggle at its right (24 px tall, 8 px sides, 12 px
/// `--weight-ui`, `--fg-2`; pressed: `--bg-selected` and `--fg`). The state's masking is set from `shown` on each click;
/// `on_toggle` gets the new value, which the owner keeps and passes back.
#[derive(IntoElement)]
pub struct PasswordInput {
    state: Entity<InputState>,
    shown: bool,
    on_toggle: OnBool,
}

impl PasswordInput {
    pub fn new(
        state: &Entity<InputState>,
        shown: bool,
        on_toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        PasswordInput {
            state: state.clone(),
            shown,
            on_toggle: Rc::new(on_toggle),
        }
    }
}

impl RenderOnce for PasswordInput {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let (shown, state, toggle) = (self.shown, self.state.clone(), self.on_toggle);
        let (hover, fg) = (t.bg_hover, t.fg);
        div()
            .relative()
            .flex()
            .w_full()
            .child(text_input(&self.state, cx).pr(px(64.)))
            .child(
                div()
                    .id(("show", self.state.entity_id()))
                    .absolute()
                    .top(px(4.))
                    .right(px(4.))
                    .h(px(24.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .rounded(t.radius_sm)
                    .text_step(TEXT_XS)
                    .line_height(px(24.))
                    .font_weight(t.weight_ui)
                    .text_color(if shown { t.fg } else { t.fg_2 })
                    .when(shown, |d| d.bg(t.bg_selected))
                    .hover(move |s| s.bg(hover).text_color(fg))
                    .on_click(move |_, window, cx| {
                        state.update(cx, |s, cx| s.set_masked(shown, window, cx));
                        toggle(!shown, window, cx);
                    })
                    .child("Show"),
            )
    }
}

/// `Switch.svelte`: the label left, a 28x16 track right on a row at least 32 px tall, `help` under the label. Off: the
/// track is `--bg-selected` inside a 1 px `--line-strong` ring and the 12 px knob `--fg-2`; on: `--accent` and
/// `--on-accent`. Locked on (`disabled` and `checked`) stays neutral; disabled is at half opacity. The knob springs
/// (motion B, idea 8): it lands over `--dur-spring` with `--ease-pop` and stretches to 15 px toward its way while held
/// (`--dur-stretch`); the colours fade over `--dur-2`. All at once under reduced motion. The knob is `<id>-knob` in tests.
#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    label: SharedString,
    help: Option<SharedString>,
    checked: bool,
    disabled: bool,
    on_change: Option<OnBool>,
}

impl Switch {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, checked: bool) -> Self {
        Switch {
            id: id.into(),
            label: label.into(),
            help: None,
            checked,
            disabled: false,
            on_change: None,
        }
    }
    pub fn help(mut self, v: impl Into<SharedString>) -> Self {
        self.help = Some(v.into());
        self
    }
    pub fn disabled(mut self, on: bool) -> Self {
        self.disabled = on;
        self
    }
    pub fn on_change(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let m = tokens(cx).motion.clone();
        let part =
            |name: &'static str| ElementId::NamedChild(Box::new(self.id.clone()), name.into());
        // Held down (`:active`): the knob stretches toward its way, 12 to 15 px over `--dur-stretch`.
        let held_state = window.use_keyed_state(part("held"), cx, |_, _| false);
        let held = *held_state.read(cx) && !self.disabled;
        let on = self.checked && !self.disabled;
        let checked = self.checked;
        // Motion B, idea 8: the knob lands with `--ease-pop` over `--dur-spring`, so it overshoots a little; the colours
        // fade over `--dur-2`. All at once under reduced motion.
        let x = motion::follow_eased(
            part("x"),
            match (checked, held) {
                (false, _) => 0.,
                (true, false) => 12.,
                (true, true) => 9.,
            },
            m.or(m.dur_spring, Duration::ZERO),
            m.ease_pop,
            window,
            cx,
        );
        let w = motion::follow(
            part("w"),
            if held { 15. } else { 12. },
            m.or(m.dur_stretch, Duration::ZERO),
            window,
            cx,
        );
        let lit = motion::follow(
            part("on"),
            if on { 1. } else { 0. },
            m.or(m.dur_2, Duration::ZERO),
            window,
            cx,
        );
        let t = tokens(cx);
        // The off ring is a border; on, it takes the track's colour, so the knob keeps its place inside it.
        let track = mix(t.bg_selected.into(), t.accent.into(), lit);
        let ring = mix(t.line_strong.into(), t.accent.into(), lit);
        let knob = mix(t.fg_2.into(), t.on_accent.into(), lit);
        let (down, up, up_out) = (held_state.clone(), held_state.clone(), held_state);
        let set = |s: Entity<bool>, v: bool| {
            move |_: &gpui::MouseDownEvent, _: &mut Window, cx: &mut App| {
                s.update(cx, |h, cx| {
                    *h = v;
                    cx.notify();
                });
            }
        };
        let release = |s: Entity<bool>| {
            move |_: &gpui::MouseUpEvent, _: &mut Window, cx: &mut App| {
                s.update(cx, |h, cx| {
                    if *h {
                        *h = false;
                        cx.notify();
                    }
                });
            }
        };
        let knob_sel = format!("{}-knob", self.id);
        div()
            .child(
                div()
                    .id(self.id)
                    .when(!self.disabled, |d| {
                        d.on_mouse_down(gpui::MouseButton::Left, set(down, true))
                            .on_mouse_up(gpui::MouseButton::Left, release(up))
                            .on_mouse_up_out(gpui::MouseButton::Left, release(up_out))
                    })
                    .flex()
                    .min_h(px(32.))
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .text_step(TEXT_SM)
                    .text_color(if self.disabled { t.fg_disabled } else { t.fg })
                    .when_some(self.on_change.filter(|_| !self.disabled), |d, f| {
                        d.on_click(move |_, w, cx| f(!checked, w, cx))
                    })
                    .child(self.label)
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .w(px(28.))
                            .h(px(16.))
                            .rounded(px(8.))
                            .bg(track)
                            .border_1()
                            .border_color(ring)
                            .when(self.disabled, |d| d.opacity(0.5))
                            .child(
                                div()
                                    .debug_selector(move || knob_sel)
                                    .absolute()
                                    .top(px(1.))
                                    .left(px(1. + x))
                                    .w(px(w))
                                    .h(px(12.))
                                    .rounded(px(6.))
                                    .bg(knob),
                            ),
                    ),
            )
            .when_some(self.help, |d, h| {
                d.child(
                    div()
                        .mt(px(-4.))
                        .pr(px(44.))
                        .text_step(TEXT_XS)
                        .text_color(t.fg_2)
                        .child(h),
                )
            })
    }
}

/// `Range.svelte` through gpui-component's slider, coloured from the tokens: the filled part `--accent`, the knob
/// `--fg`. shortcut: its knob is 16 px with a ring and its bar 6 px; the web's are 14 px plain and 4 px. Draw our own
/// when the Settings screen is matched.
pub fn range(state: &Entity<SliderState>, cx: &App) -> Slider {
    let t = tokens(cx);
    Slider::new(state).bg(t.accent).text_color(t.fg)
}

/// `avatar.ts` SLOT_HEX: the avatar colour of each slot, as the server stores it.
pub const SLOT_HEX: [&str; 8] = [
    "#ed8d7d", "#e5955d", "#99b860", "#6fc082", "#31c3b5", "#41bae4", "#6db0f4", "#e68aaf",
];

/// `avatar.ts`: the slot (1 to 8) of a user's accent, or a hash of the id for any other accent.
pub fn avatar_slot(user_id: &str, accent: &str) -> usize {
    let a = accent.trim().to_lowercase();
    if let Some(i) = SLOT_HEX.iter().position(|s| *s == a) {
        return i + 1;
    }
    // FNV-1a over UTF-16 code units, as JS charCodeAt.
    let h = user_id.encode_utf16().fold(0x811c9dc5u32, |h, c| {
        (h ^ c as u32).wrapping_mul(0x01000193)
    });
    (h % 8) as usize + 1
}

/// `avatar.ts` initials: the first letter of up to two words, upper case.
/// shortcut: a letter is a `char`, not a grapheme; a flag or a joined emoji as a first letter shows its first part.
pub fn initials(name: &str) -> String {
    name.split_whitespace()
        .take(2)
        .filter_map(|w| w.chars().next())
        .collect::<String>()
        .to_uppercase()
}

/// A profile picture: asked for, drawn, or not to be had (the letters stay).
pub enum Pic {
    Loading,
    Ready(Arc<RenderImage>),
    Failed,
}

/// Profile pictures by user id, each with the version (`UserInfo.avatar`) it is for. Kept in step with the users by
/// [`Pictures::sync`]; [`Avatar`] draws a ready one over its letters, as `Avatar.svelte` puts the `<img>` over them.
#[derive(Default)]
pub struct Pictures(pub HashMap<String, (String, Pic)>);

impl Global for Pictures {}

impl Pictures {
    /// Brings the cache in step with `want` (user id, picture version): a new or changed version is asked for (its
    /// user id and version returned), a user with no picture any more is dropped. A changed version drops the old
    /// picture at once, so the letters show until the new one comes. Returns the images let go too.
    pub fn sync<'a>(
        &mut self,
        want: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
    ) -> (Vec<(String, String)>, Vec<Arc<RenderImage>>) {
        let (mut fetch, mut keep, mut gone) = (vec![], HashMap::new(), vec![]);
        let mut let_go = |p: Pic| {
            if let Pic::Ready(i) = p {
                gone.push(i);
            }
        };
        for (id, v) in want {
            let Some(v) = v else { continue };
            let entry = match self.0.remove(id) {
                Some((had, pic)) if had == v => (had, pic),
                old => {
                    if let Some((_, p)) = old {
                        let_go(p);
                    }
                    fetch.push((id.to_string(), v.to_string()));
                    (v.to_string(), Pic::Loading)
                }
            };
            keep.insert(id.to_string(), entry);
        }
        for (_, (_, p)) in std::mem::replace(&mut self.0, keep) {
            let_go(p);
        }
        (fetch, gone)
    }

    /// A picture came: kept when it is the version wanted for that user, or, before the users are known (a picture
    /// kept on disk, read while the app connects), for a user not seen yet; [`Pictures::sync`] drops it then if that
    /// user is gone or has a newer one. Returns an image it did not keep, to let go.
    pub fn loaded(
        &mut self,
        user_id: &str,
        version: &str,
        image: Option<Arc<RenderImage>>,
    ) -> Option<Arc<RenderImage>> {
        match self.0.get_mut(user_id) {
            Some((v, pic)) if v == version => {
                if let Pic::Ready(_) = pic {
                    return image; // the first one stays: no redraw for the same picture
                }
                *pic = image.map_or(Pic::Failed, Pic::Ready);
                None
            }
            Some(_) => image,
            None => {
                if let Some(i) = image {
                    self.0
                        .insert(user_id.to_string(), (version.to_string(), Pic::Ready(i)));
                }
                None
            }
        }
    }

    /// Lets go of every picture (the session ended).
    pub fn clear(&mut self) -> Vec<Arc<RenderImage>> {
        self.0
            .drain()
            .filter_map(|(_, (_, p))| match p {
                Pic::Ready(i) => Some(i),
                _ => None,
            })
            .collect()
    }

    /// The picture to draw for a user, once it is there.
    pub fn ready(&self, user_id: &str) -> Option<Arc<RenderImage>> {
        match self.0.get(user_id) {
            Some((_, Pic::Ready(i))) => Some(i.clone()),
            _ => None,
        }
    }
}

/// Standard emoji as Twemoji pictures (`crate::twemoji`), decoded the first time each is drawn and kept (a few dozen
/// small pictures in practice). `None` is kept too: this build has no picture for that emoji.
#[derive(Default, Clone)]
pub struct Twemoji(pub Rc<std::cell::RefCell<HashMap<String, Option<Arc<RenderImage>>>>>);

impl Global for Twemoji {}

impl Twemoji {
    /// The picture of `e` (one emoji), decoded now if it was not yet.
    pub fn get(&self, e: &str) -> Option<Arc<RenderImage>> {
        if crate::twemoji::count() == 0 {
            return None;
        }
        let name = crate::twemoji::file_name(e);
        if let Some(got) = self.0.borrow().get(&name) {
            return got.clone();
        }
        let image = crate::twemoji::png(e)
            .and_then(crate::files::decode_picture)
            .and_then(super::chat::render_image);
        self.0.borrow_mut().insert(name, image.clone());
        image
    }

    /// The cache of the app, as a function for `md::Ctx`.
    pub fn of(cx: &App) -> super::md::TwemojiOf {
        let t = cx.try_global::<Twemoji>().cloned().unwrap_or_default();
        Rc::new(move |e| t.get(e))
    }
}

/// Custom emoji pictures by name, each with its version: the same cache as [`Pictures`], kept in step with
/// `Model::emoji` (`Vesper::sync_pictures`).
#[derive(Default)]
pub struct EmojiPictures(pub Pictures);

impl Global for EmojiPictures {}

/// `Avatar.svelte`: initials on the user's slot colour in `--on-avatar`, `--weight-ui`; 16 (the 20 scaled to 0.8), 20, 32 or 40 px
/// (12/16, 13/20, 16/24 text; one letter at 16 and 20). `speaking` draws a 2 px `--bg-sidebar` gap and a 2 px accent ring; muted or deafened
/// a danger glyph at the bottom right at 32 and 40. The user's picture ([`Pictures`]), once loaded, covers the
/// initials: the same circle, `object-fit: cover`.
#[derive(IntoElement)]
pub struct Avatar {
    user_id: SharedString,
    name: SharedString,
    accent: SharedString,
    size: f32,
    speaking: bool,
    muted: bool,
    deafened: bool,
    surface: Option<Hsla>,
}

impl Avatar {
    pub fn new(
        user_id: impl Into<SharedString>,
        name: impl Into<SharedString>,
        accent: impl Into<SharedString>,
        size: u32,
    ) -> Self {
        debug_assert!(matches!(size, 16 | 20 | 32 | 40));
        Avatar {
            user_id: user_id.into(),
            name: name.into(),
            accent: accent.into(),
            size: size as f32,
            speaking: false,
            muted: false,
            deafened: false,
            surface: None,
        }
    }
    /// The colour behind it, for the ring's gap and the glyph's disc: `--bg-sidebar` unless set (the call bar's
    /// `--bg-raised`).
    pub fn surface(mut self, c: impl Into<Hsla>) -> Self {
        self.surface = Some(c.into());
        self
    }
    pub fn speaking(mut self, on: bool) -> Self {
        self.speaking = on;
        self
    }
    pub fn muted(mut self, on: bool) -> Self {
        self.muted = on;
        self
    }
    pub fn deafened(mut self, on: bool) -> Self {
        self.deafened = on;
        self
    }
}

impl RenderOnce for Avatar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let gap = self.surface.unwrap_or(t.bg_sidebar.into());
        let s = self.size;
        let mut text = initials(&self.name);
        if text.is_empty() {
            text = "?".into();
        }
        if s <= 20. {
            text = text.chars().take(1).collect();
        }
        let step = match s as u32 {
            20 => TEXT_XS,
            32 => TEXT_SM,
            _ => TEXT_LG,
        };
        let glyph = match (s as u32, self.deafened, self.muted) {
            (16 | 20, ..) => None,
            (_, true, _) => Some("headphonesOff"),
            (_, _, true) => Some("micOff"),
            _ => None,
        };
        let (gw, iw, off) = if s == 32. {
            (18., 12., -4.)
        } else {
            (20., 14., -3.)
        };
        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(s))
            .rounded_full()
            .bg(t.avatar[avatar_slot(&self.user_id, &self.accent) - 1])
            .text_color(t.on_avatar)
            .text_step(step)
            // 16 is the composer's typing mark: the 20 px avatar scaled to 0.8, its text too.
            .when(s == 16., |d| d.text_size(px(9.6)).line_height(px(12.8)))
            .font_weight(t.weight_ui)
            .when(self.speaking, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(-4.))
                        .left(px(-4.))
                        .size(px(s + 8.))
                        .rounded_full()
                        .border_2()
                        .border_color(t.accent)
                        .child(
                            div()
                                .size_full()
                                .rounded_full()
                                .border_2()
                                .border_color(gap),
                        ),
                )
            })
            .child(text)
            .when_some(
                cx.try_global::<Pictures>()
                    .and_then(|p| p.ready(&self.user_id)),
                |d, i| {
                    d.child(
                        img(ImageSource::Render(i))
                            .absolute()
                            .top_0()
                            .left_0()
                            .size(px(s))
                            .rounded_full()
                            .object_fit(ObjectFit::Cover),
                    )
                },
            )
            .when_some(glyph, |d, g| {
                d.child(
                    div()
                        .absolute()
                        .right(px(off))
                        .bottom(px(off))
                        .size(px(gw))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(gap)
                        .text_color(t.danger_fg)
                        .child(icon(g).size(px(iw)).text_color(t.danger_fg)),
                )
            })
    }
}

/// `Badge.svelte`: an unread count (`--bg-selected`, `--fg-2`) or the `@n` mention pill (`--accent`, `--on-accent`):
/// 16 px tall, at least 16 wide, 6 px sides, fully round, 12/16 `--weight-strong`; above 99 it reads `99+`. `pose` is
/// the `bump` preset while it pops in: the web scales it from 0.6, here it is drawn smaller in the middle of its own
/// full-size box, so nothing around it moves.
#[derive(IntoElement)]
pub struct Badge {
    mention: bool,
    n: i64,
    pose: Option<motion::Pose>,
    /// Its digits roll when the number changes (`Roll.svelte`): kept per this id; `true` changes them at once.
    roll: Option<(ElementId, bool)>,
}

impl Badge {
    pub fn new(mention: bool, n: i64) -> Self {
        Badge {
            mention,
            n,
            pose: None,
            roll: None,
        }
    }
    pub fn pose(mut self, p: Option<motion::Pose>) -> Self {
        self.pose = p;
        self
    }
    pub fn roll(mut self, id: impl Into<ElementId>, still: bool) -> Self {
        self.roll = Some((id.into(), still));
        self
    }
    /// What it reads, which is also what a bump is keyed on.
    pub fn text(mention: bool, n: i64) -> String {
        let n = if n > 99 { "99+".into() } else { n.to_string() };
        if mention { format!("@{n}") } else { n }
    }
}

impl RenderOnce for Badge {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let digits = self.roll.clone().map(|(id, still)| {
            let n = if self.n > 99 {
                "99+".into()
            } else {
                self.n.to_string()
            };
            motion::roll(id, &n, px(16.), still, window, cx)
        });
        let t = tokens(cx);
        let (bg, fg) = if self.mention {
            (t.accent, t.on_accent)
        } else {
            (t.bg_selected, t.fg_2)
        };
        let text = Badge::text(self.mention, self.n);
        let pill = |k: f32| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .h(px(16. * k))
                .min_w(px(16. * k))
                .px(px(6. * k))
                .rounded_full()
                .bg(bg)
                .text_color(fg)
                .text_size(px(12. * k))
                .line_height(px(16. * k))
                .font_weight(t.weight_strong)
                .whitespace_nowrap()
        };
        match self.pose {
            None if digits.is_some() => pill(1.)
                .children(self.mention.then_some("@"))
                .child(digits.expect("checked"))
                .into_any_element(),
            None => pill(1.).child(text).into_any_element(),
            Some(p) => div()
                .relative()
                .flex_none()
                .child(pill(1.).child(text.clone()).invisible())
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(p.opacity)
                        .child(pill(0.6 + 0.4 * p.t).child(text)),
                )
                .into_any_element(),
        }
    }
}

/// `Popover.svelte`'s box: 176 to 320 px wide, 4 px padding, 1 px `--line-subtle`, `--radius-lg`, `--bg-raised`,
/// 13/20 text, `--shadow-float`. Place it with `gpui::anchored()`. A click or scroll on it never reaches what is under it.
pub fn popover_frame(cx: &App) -> Div {
    let t = tokens(cx);
    div()
        .occlude()
        .min_w(px(176.))
        .max_w(px(320.))
        .p(px(4.))
        .border_1()
        .border_color(t.line_subtle)
        .rounded(t.radius_lg)
        .bg(t.bg_raised)
        .text_color(t.fg)
        .text_step(TEXT_SM)
        .shadow(t.shadow_float.clone())
}

/// `MenuItem.svelte`: a 32 px row, 8 px sides and gap, `--radius-sm`, the icon in `--fg-2`, hover `--bg-hover`;
/// `danger` in the danger colour, `disabled` in `--fg-disabled`.
#[derive(IntoElement)]
pub struct MenuItem {
    id: ElementId,
    label: SharedString,
    icon: Option<&'static str>,
    danger: bool,
    disabled: bool,
    on_select: Option<OnClick>,
}

impl MenuItem {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        MenuItem {
            id: id.into(),
            label: label.into(),
            icon: None,
            danger: false,
            disabled: false,
            on_select: None,
        }
    }
    pub fn icon(mut self, name: &'static str) -> Self {
        self.icon = Some(name);
        self
    }
    pub fn danger(mut self, on: bool) -> Self {
        self.danger = on;
        self
    }
    pub fn disabled(mut self, on: bool) -> Self {
        self.disabled = on;
        self
    }
    pub fn on_select(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for MenuItem {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let (fg, icon_fg) = if self.disabled {
            (t.fg_disabled, t.fg_disabled)
        } else if self.danger {
            (t.danger_fg, t.danger_fg)
        } else {
            (t.fg, t.fg_2)
        };
        let hover = t.bg_hover;
        let live = !self.disabled;
        div()
            .id(self.id)
            .flex()
            .w_full()
            .h(px(32.))
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .rounded(t.radius_sm)
            .text_color(fg)
            .when(live, |d| d.hover(move |s| s.bg(hover)))
            .when_some(self.on_select.filter(|_| live), |d, f| {
                d.on_click(move |e, w, cx| f(e, w, cx))
            })
            .when_some(self.icon, |d, n| d.child(icon(n).text_color(icon_fg)))
            .child(div().truncate().child(self.label))
    }
}

/// `Dialog.svelte`: over a backdrop of `--bg-app` at 72 %, a 440 px box (1 px `--line-subtle`, `--radius-lg`,
/// `--bg-raised`, `--shadow-float`): the title (16/24, `--weight-strong`), the body (13/20, `--fg-2`), an optional
/// footer (right-aligned, 8 px gap, a `--line-subtle` rule above) and a Close button at the top right. Put it last in
/// a `relative` parent the size of the window. The backdrop takes every click and scroll; a click there closes. The parent holds the focus
/// (`Vesper::dialog_focus`), where Enter confirms and Esc closes.
/// shortcut: centred, not the web's `margin: auto` in a scrolling top layer; Tab is not trapped in it.
#[derive(IntoElement)]
pub struct Dialog {
    title: SharedString,
    body: Vec<AnyElement>,
    footer: Option<AnyElement>,
    on_close: Option<OnClick>,
    width: f32,
}

impl Dialog {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Dialog {
            title: title.into(),
            body: vec![],
            footer: None,
            on_close: None,
            width: 440.,
        }
    }
    /// Another width than 440 px (the image viewer's `wide`: as wide as its picture).
    pub fn width(mut self, w: f32) -> Self {
        self.width = w;
        self
    }
    pub fn footer(mut self, f: impl IntoElement) -> Self {
        self.footer = Some(f.into_any_element());
        self
    }
    pub fn on_close(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }
}

impl ParentElement for Dialog {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl RenderOnce for Dialog {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let mut close = IconButton::new("dialog-close", "x");
        if let Some(f) = self.on_close.clone() {
            close = close.on_click(move |e, w, cx| f(e, w, cx));
        }
        let mut backdrop: Hsla = t.bg_app.into();
        backdrop.a = 0.72;
        let on_close = self.on_close.clone();
        div()
            .id("dialog-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(backdrop)
            // A click on the backdrop closes, as the web's: pressed there, not dragged out of the box (the box takes
            // its own presses, so they never start a click here).
            .when_some(on_close, |d, f| d.on_click(move |e, w, cx| f(e, w, cx)))
            .child(
                div()
                    .id("dialog")
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .relative()
                    .flex()
                    .flex_col()
                    .w(px(self.width))
                    .border_1()
                    .border_color(t.line_subtle)
                    .rounded(t.radius_lg)
                    .bg(t.bg_raised)
                    .text_color(t.fg)
                    .shadow(t.shadow_float.clone())
                    .child(
                        div()
                            .pl(px(20.))
                            .pr(px(56.))
                            .pt(px(16.))
                            .pb(px(8.))
                            .text_step(TEXT_LG)
                            .font_weight(t.weight_strong)
                            .child(self.title),
                    )
                    .child(
                        div()
                            .px(px(20.))
                            .pt(px(8.))
                            .pb(px(20.))
                            .text_step(TEXT_SM)
                            .text_color(t.fg_2)
                            .children(self.body),
                    )
                    .when_some(self.footer, |d, f| {
                        d.child(
                            div()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .border_t_1()
                                .border_color(t.line_subtle)
                                .px(px(20.))
                                .py(px(12.))
                                .child(f),
                        )
                    })
                    .child(div().absolute().top(px(12.)).right(px(12.)).child(close)),
            )
    }
}

type OnPick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// `Select.svelte`: the `.control` box (32 px, 10 px left, 32 px right for the chevron in `--fg-3`) with the chosen
/// option. A click opens the options in a popover under it, `list_width` wide, the chosen one on `--bg-selected` (the
/// web shows the system's own list). Which select is open is the owner's: `on_toggle` gets the new state.
#[derive(IntoElement)]
pub struct Select {
    id: SharedString,
    options: Vec<SharedString>,
    chosen: Option<usize>,
    open: bool,
    disabled: bool,
    list_width: Pixels,
    on_toggle: Option<OnBool>,
    on_pick: Option<OnPick>,
}

impl Select {
    /// `id` is also the debug selector; option `i` is `<id>-<i>`.
    pub fn new(
        id: impl Into<SharedString>,
        options: impl IntoIterator<Item = impl Into<SharedString>>,
        chosen: Option<usize>,
        open: bool,
    ) -> Self {
        Select {
            id: id.into(),
            options: options.into_iter().map(Into::into).collect(),
            chosen,
            open,
            disabled: false,
            list_width: px(240.),
            on_toggle: None,
            on_pick: None,
        }
    }
    pub fn disabled(mut self, on: bool) -> Self {
        self.disabled = on;
        self
    }
    pub fn list_width(mut self, w: Pixels) -> Self {
        self.list_width = w;
        self
    }
    pub fn on_toggle(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(f));
        self
    }
    pub fn on_pick(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Select {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let label = self
            .chosen
            .and_then(|i| self.options.get(i).cloned())
            .unwrap_or_default();
        let open = self.open && !self.disabled;
        let toggle = self.on_toggle.clone();
        let sel = self.id.to_string();
        let trigger = div()
            .id(ElementId::Name(self.id.clone()))
            .debug_selector(move || sel)
            .relative()
            .flex()
            .items_center()
            .w_full()
            .h(px(32.))
            .pl(px(10.))
            .pr(px(32.))
            .border_1()
            .border_color(if open { t.focus } else { t.line })
            .rounded(t.radius)
            .bg(t.bg_element)
            .text_step(TEXT_SM)
            .text_color(if self.disabled { t.fg_disabled } else { t.fg })
            .when(self.disabled, |d| d.opacity(0.6))
            .when_some(toggle.filter(|_| !self.disabled), |d, f| {
                d.on_click(move |_, w, cx| f(!open, w, cx))
            })
            .child(div().min_w_0().ellipsis().child(label))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right(px(8.))
                    .flex()
                    .items_center()
                    .child(icon("chevronDown").text_color(t.fg_3)),
            );
        let list = open.then(|| {
            let (sel, hover) = (t.bg_selected, t.bg_hover);
            let close = self.on_toggle.clone();
            let rows = self.options.into_iter().enumerate().map(|(i, o)| {
                let pick = self.on_pick.clone();
                let close = self.on_toggle.clone();
                let selector = format!("{}-{i}", self.id);
                div()
                    .id(ElementId::NamedInteger("option".into(), i as u64))
                    .debug_selector(move || selector)
                    .flex()
                    .items_center()
                    .h(px(32.))
                    .px(px(8.))
                    .rounded(t.radius_sm)
                    .when(self.chosen == Some(i), |d| d.bg(sel))
                    .hover(move |s| s.bg(hover))
                    .on_click(move |_, w, cx| {
                        if let Some(f) = &close {
                            f(false, w, cx);
                        }
                        if let Some(f) = &pick {
                            f(i, w, cx);
                        }
                    })
                    .child(div().min_w_0().ellipsis().child(o))
            });
            deferred(
                anchored().snap_to_window_with_margin(px(8.)).child(
                    div().pt(px(4.)).child(
                        popover_frame(cx)
                            .id(ElementId::Name(format!("{}-list", self.id).into()))
                            .w(self.list_width)
                            .max_w(self.list_width)
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .on_mouse_down_out(move |_, w, cx| {
                                if let Some(f) = &close {
                                    f(false, w, cx);
                                }
                            })
                            .children(rows),
                    ),
                ),
            )
            .with_priority(2)
        });
        div()
            .flex()
            .flex_col()
            .w_full()
            .child(trigger)
            .children(list)
    }
}

/// `Kbd.svelte`: 20 px tall, at least 20 wide, 4 px sides, `--radius-sm`, a `--line` border with a `--line-strong`
/// bottom, `--bg-element`, 12/16 `--fg-2`.
pub fn kbd(text: impl Into<SharedString>, cx: &App) -> Div {
    let t = tokens(cx);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(20.))
        .min_w(px(20.))
        .px(px(4.))
        .rounded(t.radius_sm)
        .border_1()
        .border_color(t.line)
        .bg(t.bg_element)
        .text_step(TEXT_XS)
        .text_color(t.fg_2)
        .child(text.into())
}

/// A radio `.list .option` of Settings > Appearance: no border of its own, 12 px sides, the dot at the left; checked
/// `--bg-selected`, hover `--bg-hover`. `radio_list` frames the rows.
pub fn radio_row(id: impl Into<ElementId>, checked: bool, cx: &App) -> gpui::Stateful<Div> {
    let t = tokens(cx);
    let hover = t.bg_hover;
    let dot = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(13.))
        .rounded_full()
        .border_1()
        .border_color(if checked { t.accent } else { t.line_strong })
        .bg(if checked { t.accent } else { t.bg_element })
        .when(checked, |d| {
            d.child(div().size(px(5.)).rounded_full().bg(t.on_accent))
        });
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(12.))
        .when(checked, |d| d.bg(t.bg_selected))
        .when(!checked, |d| d.hover(move |s| s.bg(hover)))
        .text_step(TEXT_SM)
        .text_color(t.fg)
        .child(dot)
}

/// Appearance's `.list`: one 1 px `--line` box, `--radius`, at most 320 px wide, a 1 px `--line-subtle` hairline
/// between the rows. The end rows take the inner radius, as `overflow: clip` cuts them on the web.
pub fn radio_list(rows: Vec<gpui::Stateful<Div>>, cx: &App) -> Div {
    let t = tokens(cx);
    let (n, inner) = (rows.len(), t.radius - px(1.));
    div()
        .flex()
        .flex_col()
        .max_w(px(320.))
        .rounded(t.radius)
        .border_1()
        .border_color(t.line)
        .children(rows.into_iter().enumerate().map(|(i, r)| {
            r.when(i > 0, |d| d.border_t_1().border_color(t.line_subtle))
                .when(i == 0, |d| d.rounded_t(inner))
                .when(i + 1 == n, |d| d.rounded_b(inner))
        }))
}

/// `Status.svelte`'s kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusKind {
    Info,
    Warn,
    Error,
}

/// `Status.svelte`: the icon (in a 20 px row) and the text, 8 px apart, 13/20 `--fg`. Warn and error sit on their
/// subtle surface, 6 px by 10, `--radius`; info is `--fg-2` with the icon in `--fg-3`.
pub fn status(kind: StatusKind, text: impl Into<SharedString>, cx: &App) -> Div {
    let t = tokens(cx);
    let (name, mark) = match kind {
        StatusKind::Info => ("info", t.fg_3),
        StatusKind::Warn => ("warn", t.warn_fg),
        StatusKind::Error => ("error", t.danger_fg),
    };
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .text_step(TEXT_SM)
        .text_color(if kind == StatusKind::Info {
            t.fg_2
        } else {
            t.fg
        })
        .when(kind != StatusKind::Info, |d| {
            d.py(px(6.))
                .px(px(10.))
                .rounded(t.radius)
                .bg(if kind == StatusKind::Warn {
                    t.warn_subtle
                } else {
                    t.danger_subtle
                })
        })
        .child(
            div()
                .flex()
                .h(px(20.))
                .flex_none()
                .items_center()
                .child(icon(name).text_color(mark)),
        )
        .child(div().min_w_0().child(text.into()))
}

/// The three connection bars of `LinkIcon.svelte` and the call bar: 12 px, bars 3 px wide at x 0, 4 and 8, 4, 7 and
/// 10 px tall from the bottom less 1, rounded 0.5; `lit` of them full, the rest at 0.3.
pub fn bars(lit: u8, color: impl Into<Hsla>) -> Div {
    let c = color.into();
    div()
        .relative()
        .flex_none()
        .size(px(12.))
        .children((1..=3u8).map(|n| {
            let n_f = n as f32;
            div()
                .absolute()
                .left(px(n_f * 4. - 4.))
                .top(px(10. - n_f * 3.))
                .w(px(3.))
                .h(px(n_f * 3. + 1.))
                .rounded(px(0.5))
                .bg(c)
                .opacity(if n <= lit { 1. } else { 0.3 })
        }))
}

/// `a` moved `t` of the way to `b`, in sRGB (CSS transitions mix legacy colours there too).
pub fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b) = (a.to_rgb(), b.to_rgb());
    let l = |x: f32, y: f32| x + (y - x) * t;
    gpui::Rgba {
        r: l(a.r, b.r),
        g: l(a.g, b.g),
        b: l(a.b, b.b),
        a: l(a.a, b.a),
    }
    .into()
}

/// The glow band along the foot of a panel (`--glow-band`): a long faint tail with a bright edge over it, two linear
/// gradients from the glow colour to transparent, mixed in Oklab. Static: two quads, drawn when the window draws anyway.
/// GPUI has no dithering, so a gradient this faint can band on an 8-bit screen; the tail spans `height` to keep each
/// 8-bit step a few pixels wide. `on` (0 to 1) scales both layers: the band shows only in a call, and fades.
pub fn glow_band(t: &Tokens, on: f32) -> Div {
    let g = t.glow;
    let on = on.clamp(0., 1.);
    let c: Hsla = g.color.into();
    let band = |alpha: f32| {
        gpui::linear_gradient(
            0.,
            gpui::linear_color_stop(Hsla { a: alpha, ..c }, 0.),
            gpui::linear_color_stop(Hsla { a: 0., ..c }, 1.),
        )
        .color_space(gpui::ColorSpace::Oklab)
    };
    div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(g.height)
        .bg(band(g.tail * on))
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(g.height * g.edge)
                .bg(band(g.edge_alpha() * on)),
        )
}

/// An inset panel (Horizon, 3.0): the sidebar and the main pane on the canvas, rounded, with a line and the glow band
/// at the foot, under everything added after it. A flex item: its slot is a row of one. `glow` is the band's strength
/// (0 out of a call, 1 in one).
pub fn panel(t: &Tokens, bg: gpui::Rgba, glow: f32) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .h_full()
        .min_w_0()
        .overflow_hidden()
        .rounded(t.radius_lg)
        .border_1()
        .border_color(t.line_subtle)
        .bg(bg)
        .when(glow > 0., |d| d.child(glow_band(t, glow)))
}

/// The sun rising on connect (motion B, idea 5). The web's `--sun-rise` is a radial gradient, which GPUI does not draw:
/// here it is the panel's full height of glow colour, 2.5 times the band's peak at the foot and gone at the top, as two
/// stacked linear gradients (a long one and a bright one over the lower 55 %). `opacity` and `drop` (how far below its
/// rest, a fraction of the height) come from `motion::sunrise`. Under the panel's content, like the band.
pub fn sun_rise(t: &Tokens, opacity: f32, drop: f32) -> Div {
    let g = t.glow;
    let c: Hsla = g.color.into();
    let (peak, tail) = (g.peak * 2.5, g.peak * 1.2);
    let low = (peak - tail) / (1. - tail);
    let band = |alpha: f32| {
        gpui::linear_gradient(
            0.,
            gpui::linear_color_stop(
                Hsla {
                    a: alpha * opacity,
                    ..c
                },
                0.,
            ),
            gpui::linear_color_stop(Hsla { a: 0., ..c }, 1.),
        )
        .color_space(gpui::ColorSpace::Oklab)
    };
    div()
        .debug_selector(|| "sun-rise".into())
        .absolute()
        .left_0()
        .right_0()
        .top(gpui::relative(drop))
        .h_full()
        .bg(band(tail))
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(gpui::relative(0.55))
                .bg(band(low)),
        )
}

/// A checkbox (app.css `input[type=checkbox]`, motion B idea 8): a 16 px box with a 1.5 px `--line-strong` border,
/// `--radius-sm`, on `--bg-element`. Checked, it fills with the accent over `--dur-2`, and the check draws in from the
/// left over `--dur-3` after `--dur-1` (a box that widens over it, as the web's `clip-path`). At once under reduced
/// motion. Not ported: the press scale (GPUI scales only an svg). Kept per `id`.
pub fn check(id: impl Into<ElementId>, on: bool, window: &mut Window, cx: &mut App) -> Div {
    let id = id.into();
    let m = tokens(cx).motion.clone();
    let fill = motion::follow(
        ElementId::NamedChild(Box::new(id.clone()), "fill".into()),
        if on { 1. } else { 0. },
        m.or(m.dur_2, Duration::ZERO),
        window,
        cx,
    );
    let draw = window.use_keyed_state(
        ElementId::NamedChild(Box::new(id), "draw".into()),
        cx,
        |_, _| motion::Tween::new(if on { 1. } else { 0. }),
    );
    let now = std::time::Instant::now();
    let to = if on { 1. } else { 0. };
    draw.update(cx, |d, _| {
        if d.target() != to {
            let wait = m.or(m.dur_1, Duration::ZERO);
            d.go(to, now + wait, m.or(m.dur_3, Duration::ZERO), m.ease_out);
        }
    });
    let d = draw.read(cx);
    let drawn = d.at(now);
    if d.running(now) {
        window.request_animation_frame();
    }
    let t = tokens(cx);
    div()
        .relative()
        .size(px(16.))
        .flex_none()
        .rounded(t.radius_sm)
        .border(px(1.5))
        .border_color(mix(t.line_strong.into(), t.accent.into(), fill))
        .bg(mix(t.bg_element.into(), t.accent.into(), fill))
        .when(drawn > 0., |d| {
            d.child(
                div()
                    .absolute()
                    .left(px(0.5))
                    .top(px(0.5))
                    .w(px(12. * drawn))
                    .h(px(12.))
                    .overflow_hidden()
                    .child(icon_bold("check").size(px(12.)).text_color(t.on_accent)),
            )
        })
}

/// A name with the speaking mark (motion B, idea 19): while `speaking` the name is `--accent-fg` with a 2 px accent bar
/// under it, so the mark is a shape and not only a colour. A state, never animated (the call screen is cheap). The bar
/// sits just under the line box, out of the layout, so nothing moves when it comes. `key` names the bar for tests
/// (`name-bar-<key>`).
pub fn name_bar(name: impl Into<SharedString>, speaking: bool, key: &str, t: &Tokens) -> Div {
    let sel = format!("name-bar-{key}");
    div()
        .relative()
        .min_w_0()
        .when(speaking, |d| d.text_color(t.accent_fg))
        .child(div().min_w_0().ellipsis().child(name.into()))
        .when(speaking, |d| {
            d.child(
                div()
                    .debug_selector(move || sel)
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(-2.))
                    .h(px(2.))
                    .bg(t.accent),
            )
        })
}

/// The empty states' amber face (motion B, idea 4; `Face.svelte` on the web), as an SVG picture: the logo's amber lit
/// from the top left (`--face-hi` to `--face-lo`), two eyes and a smile in `--face-ink`, on the glow's halo. `shut` is
/// the blink's second frame (the eyes at a tenth of their height). Drawn at twice its box so it stays sharp on a HiDPI
/// screen. Facing you: the web's turn toward the pointer is not ported.
pub fn face_svg(t: &Tokens, shut: bool) -> String {
    // Red and blue are written swapped: GPUI 0.2.2 hands an SVG picture to the GPU as RGBA where every other picture is
    // BGRA (`Image::to_image_data` swaps the others only), so the amber came out blue on screen.
    let hex = |c: gpui::Rgba| {
        let h = |v: f32| (v * 255.).round() as u8;
        format!("#{:02x}{:02x}{:02x}", h(c.b), h(c.g), h(c.r))
    };
    let halo = t.face_halo().to_rgb();
    let ry = if shut { 0.34 } else { 3.4 };
    format!(
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="152" height="152" viewBox="0 0 76 76">"#,
            r#"<defs><radialGradient id="g" cx="40%" cy="35%" r="70%"><stop offset="0" stop-color="{hi}"/>"#,
            r#"<stop offset="1" stop-color="{lo}"/></radialGradient></defs>"#,
            r#"<circle cx="38" cy="40" r="30" fill="{halo}" fill-opacity="{a}"/>"#,
            r#"<circle cx="38" cy="38" r="24" fill="url(#g)"/>"#,
            r#"<ellipse cx="30" cy="35" rx="2.6" ry="{ry}" fill="{ink}"/>"#,
            r#"<ellipse cx="46" cy="35" rx="2.6" ry="{ry}" fill="{ink}"/>"#,
            r#"<path d="M30 45 Q38 51 46 45" stroke="{ink}" stroke-width="2.6" fill="none" stroke-linecap="round"/>"#,
            "</svg>"
        ),
        hi = hex(t.face_hi),
        lo = hex(t.face_lo),
        halo = hex(gpui::Rgba { a: 1., ..halo }),
        a = halo.a,
        ink = hex(t.face_ink),
        ry = ry,
    )
}

/// [`face_svg`] as a picture, made once per look and frame.
fn face_image(t: &Tokens, shut: bool) -> Arc<gpui::Image> {
    thread_local! {
        static MADE: std::cell::RefCell<HashMap<String, Arc<gpui::Image>>> = Default::default();
    }
    let svg = face_svg(t, shut);
    MADE.with(|m| {
        m.borrow_mut()
            .entry(svg.clone())
            .or_insert_with(|| {
                Arc::new(gpui::Image::from_bytes(
                    gpui::ImageFormat::Svg,
                    svg.into_bytes(),
                ))
            })
            .clone()
    })
}

/// The face with its blink, kept per `id`: two frames, the eyes shut for 160 ms every 5 s (`motion::blink`). No frame
/// is drawn in between: a timer wakes the window at the next change only. While `still` (in a call: the call screen is
/// cheap) or under reduced motion it does not blink and sets no timer.
pub fn face(
    id: impl Into<ElementId>,
    size: f32,
    still: bool,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    struct Blink {
        since: std::time::Instant,
        wake: Option<gpui::Task<()>>,
    }
    let still = still || tokens(cx).motion.reduced;
    let st = window.use_keyed_state(id, cx, |_, _| Blink {
        since: std::time::Instant::now(),
        wake: None,
    });
    let since = st.read(cx).since.elapsed();
    let (shut, next) = if still {
        (false, None)
    } else {
        let (shut, next) = motion::blink(since);
        (shut, Some(next))
    };
    let wake = next.map(|n| {
        window.spawn(cx, async move |cx| {
            cx.background_executor().timer(n).await;
            let _ = cx.update(|window, _| window.refresh());
        })
    });
    st.update(cx, |b, _| b.wake = wake);
    let t = tokens(cx);
    div()
        .debug_selector(move || format!("face-{}", if shut { "shut" } else { "open" }))
        .flex_none()
        .size(px(size))
        .child(img(face_image(t, shut)).size(px(size)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avatar_slot_and_initials_follow_avatar_ts() {
        assert_eq!(avatar_slot("x", "#31C3B5 "), 5);
        // FNV-1a("") = 0x811c9dc5, % 8 = 5, so slot 6; and a fixed id stays put.
        assert_eq!(avatar_slot("", "#7c8cff"), 6);
        assert_eq!(avatar_slot("abc", "#7c8cff"), avatar_slot("abc", "nope"));
        assert_eq!(initials("bartholomew  featherstonehaugh smith"), "BF");
        assert_eq!(initials("  "), "");
    }

    #[test]
    fn primary_and_secondary_buttons_get_an_amber_light() {
        let mut t = Tokens::default();
        let p = hover_light(&t, Variant::Primary).unwrap();
        assert!((p.a - 0.3).abs() < 1e-4);
        let s = hover_light(&t, Variant::Secondary).unwrap();
        assert!((s.a - 0.22).abs() < 1e-4, "--btn-light-line");
        for v in [
            Variant::Call,
            Variant::Ghost,
            Variant::Danger,
            Variant::DangerGhost,
        ] {
            assert!(hover_light(&t, v).is_none(), "{v:?}");
        }
        t.motion.reduced = true;
        assert!(
            hover_light(&t, Variant::Primary).is_none(),
            "no light under reduced motion"
        );
    }

    #[test]
    fn the_face_is_the_mockups_svg_in_two_frames() {
        let t = Tokens::default();
        let open = face_svg(&t, false);
        let shut = face_svg(&t, true);
        // --face-hi #ffcf55, --face-lo #d88f08, --face-ink #2a1a02, red and blue swapped for GPUI (see face_svg).
        for part in [
            "#55cfff",
            "#088fd8",
            "#021a2a",
            r#"d="M30 45 Q38 51 46 45""#,
        ] {
            assert!(open.contains(part), "{part}");
        }
        assert!(open.contains(r#"ry="3.4""#) && shut.contains(r#"ry="0.34""#));
    }
}
