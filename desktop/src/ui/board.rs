//! The soundboard in the call tray (ADR 0018, `web/src/routes/Soundboard.svelte`): the Sounds button after Share screen,
//! and its board of clips above it. Each clip shows its name, its length and Alt+1 to Alt+9 (or "Playing"); a search
//! field once there are more than nine; "Clip volume, for you"; Add clip. Alt+1 to Alt+9 play the first nine during a
//! call, the board open or not. A clip plays when the server's `sound_play` comes back (`Vesper::play_clips`).
//!
//! The pads press like the keys of an old radio (3.0 motion B, idea 10): each sits on a 5 px floor that a press (the
//! pointer, or its Alt+n key for 120 ms) takes down to 1 px, moving the pad 4 px (`--dur-press`). While a clip plays,
//! for everyone in the call, its LED is lit in the accent and a 2 px bar fills once along its foot over the clip's
//! length; a replay starts the bar again. Reduced motion keeps the LED and the press position, with no bar.

use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, BoxShadow, Context, Corner, ElementId, Entity, InteractiveElement,
    IntoElement, MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, anchored, deferred, div, linear_color_stop, linear_gradient, point, px, relative,
};
use gpui_component::input::InputState;
use gpui_component::slider::{SliderEvent, SliderState};

use super::Vesper;
use super::c::{self, Ellipsis, IconButton};
use super::icons::icon;
use super::motion;
use super::theme::{TEXT_XS, TextStepExt, tokens};
use crate::model::Phase;
use crate::sounds;

/// The board's width, as the mockup's 372 px popover.
const WIDTH: f32 = 372.;
/// A pad played from its key stays down this long, as a click does while held.
const KEY_DOWN: Duration = Duration::from_millis(120);

#[derive(Default)]
pub struct Board {
    pub open: bool,
    query: Option<Entity<InputState>>,
    volume: Option<(Entity<SliderState>, gpui::Subscription)>,
    /// The pad the pointer holds down.
    held: Option<i64>,
    /// The pad last played from its Alt+n key, and when.
    key_down: Option<(i64, Instant)>,
}

impl Board {
    /// The pad last played from its key, and when.
    #[cfg(test)]
    pub fn key_down(&self) -> Option<(i64, Instant)> {
        self.key_down
    }

    /// The pad `id` is down now: held by the pointer, or played from its key less than 120 ms ago.
    pub fn down(&self, id: i64, now: Instant) -> bool {
        self.held == Some(id)
            || self
                .key_down
                .is_some_and(|(k, at)| k == id && now.saturating_duration_since(at) < KEY_DOWN)
    }
}

/// Alt+1 to Alt+9 with no other modifier: the clip's place on the board, 0 to 8.
pub fn clip_key(k: &gpui::Keystroke) -> Option<usize> {
    let m = &k.modifiers;
    if !m.alt || m.control || m.platform || m.shift || m.function {
        return None;
    }
    let n = k.key.parse::<usize>().ok()?;
    (1..=9).contains(&n).then(|| n - 1)
}

impl Vesper {
    /// Clips the model was told to play: on the chosen speakers, at the clip volume, apart from the call.
    pub(super) fn play_clips(&mut self) {
        let plays = std::mem::take(&mut self.model.sounds.to_play);
        let Some(audio) = self.audio.clone() else {
            return;
        };
        let gain = sounds::gain(self.model.settings.clip_volume);
        for p in plays {
            super::sound::play_clip(
                audio.clone(),
                self.model.settings.output_device.clone(),
                p.file,
                gain,
            );
        }
    }

    /// Alt+1 to Alt+9 in a call: true when the key was one (it plays the clip at that place, if there is one).
    pub(super) fn clip_shortcut(&mut self, k: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(n) = clip_key(k) else {
            return false;
        };
        if self.model.call.phase != Phase::Joined || !self.model.has_sounds() {
            return false;
        }
        if let Some(id) = self.model.sound_at(n) {
            self.act(|m| m.play_sound(id), cx);
            // The pad goes down for a moment, as under a click, and comes back up on the next draw after.
            self.board.key_down = Some((id, Instant::now()));
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(KEY_DOWN).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        true
    }

    /// The Sounds button of the call tray; none without the feature or in a DM.
    pub(super) fn sounds_button(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.model.has_sounds() {
            return None;
        }
        let open = self.board.open;
        Some(
            div()
                .relative()
                .debug_selector(|| "call-sounds".into())
                .child(self.probe("sounds-button".into()))
                .child(
                    IconButton::new("call-sounds", "sounds")
                        .tip("Sounds")
                        .pressed(open)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.board.open = !this.board.open;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    fn clip_volume_slider(&mut self, cx: &mut Context<Self>) -> Entity<SliderState> {
        if self.board.volume.is_none() {
            let start = self.model.settings.clip_volume as f32;
            let state = cx.new(|_| {
                SliderState::new()
                    .min(0.)
                    .max(100.)
                    .step(5.)
                    .default_value(start)
            });
            let sub = cx.subscribe(&state, |this, _, e: &SliderEvent, cx| {
                let SliderEvent::Change(v) = e;
                this.model.settings.clip_volume = v.start().round().clamp(0., 100.) as u32;
                this.save_settings_soon(cx);
                cx.notify();
            });
            self.board.volume = Some((state, sub));
        }
        self.board.volume.as_ref().expect("made above").0.clone()
    }

    /// Add clip: a file, named after it. The server transcodes it and says no with a reason.
    fn pick_clip(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(p) = paths.into_iter().next()
            {
                let name = clip_name(&p);
                let _ = this.update(cx, |v, cx| v.act(|m| m.add_sound(&name, p), cx));
            }
        })
        .detach();
    }

    /// The board, above its button, over everything.
    pub(super) fn render_board(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.board.open || self.model.call.phase != Phase::Joined || !self.model.has_sounds() {
            self.board.open = false;
            return None;
        }
        let b = *self.anchors.borrow().get("sounds-button")?;
        let t = tokens(cx).clone();
        let now = Instant::now();
        let many = self.model.sounds.list.len() > 9;
        if many && self.board.query.is_none() {
            self.board.query =
                Some(cx.new(|cx| InputState::new(window, cx).placeholder("Search clips")));
        }
        let query = self
            .board
            .query
            .as_ref()
            .filter(|_| many)
            .map(|q| q.read(cx).value().to_string())
            .unwrap_or_default();
        let volume = self.clip_volume_slider(cx);
        let s = &self.model.sounds;
        let progress = s.progress(now);
        let playing = progress.map(|p| p.0);
        if playing.is_some() {
            // Redraw when the mark should go, and for the bar.
            window.request_animation_frame();
        }
        let m = t.motion.clone();
        let board = &self.board;
        let shown: Vec<(usize, vesper_protocol::Sound)> = sounds::find(&s.list, &query)
            .into_iter()
            .map(|x| {
                (
                    s.list.iter().position(|y| y.id == x.id).unwrap_or(9),
                    x.clone(),
                )
            })
            .collect();
        let grid: AnyElement = if !s.loaded {
            div()
                .px(px(8.))
                .pb(px(8.))
                .text_color(t.fg_2)
                .child("Loading...")
                .into_any_element()
        } else if s.list.is_empty() {
            div()
                .px(px(8.))
                .pb(px(8.))
                .child(div().text_color(t.fg).child("No clips yet."))
                .child(
                    div()
                        .text_step(TEXT_XS)
                        .text_color(t.fg_2)
                        .child(if s.can_add {
                            "Add one: up to 5 seconds, everyone can play it."
                        } else {
                            "A moderator can add some."
                        }),
                )
                .into_any_element()
        } else if shown.is_empty() {
            div()
                .px(px(8.))
                .pb(px(8.))
                .text_color(t.fg_2)
                .child("No clip is called that.")
                .into_any_element()
        } else {
            div()
                .id("board-grid")
                .debug_selector(|| "board-grid".into())
                .grid()
                .grid_cols(3)
                .gap_x(px(8.))
                .gap_y(px(12.))
                .px(px(8.))
                .pt(px(4.))
                .pb(px(12.))
                .max_h(px(288.))
                .overflow_y_scroll()
                .children(shown.into_iter().map(|(n, x)| {
                    let on = playing == Some(x.id);
                    let id = x.id;
                    // Alt+n for the first nine, else the length.
                    let label = if n < 9 {
                        format!("Alt+{}", n + 1)
                    } else {
                        sounds::length(x.duration_ms)
                    };
                    // How far down the pad is, 0 to 1 (`--dur-press`, at once under reduced motion).
                    let p = motion::follow(
                        ElementId::Name(format!("clip-press-{id}").into()),
                        if board.down(id, now) { 1. } else { 0. },
                        m.or(m.dur_press, Duration::ZERO),
                        window,
                        cx,
                    );
                    let fill = progress
                        .filter(|(p, _)| *p == id && !m.reduced)
                        .map(|(_, f)| f);
                    let shadow = vec![
                        BoxShadow {
                            color: t.pad_floor.into(),
                            offset: point(px(0.), px(5. - 4. * p)),
                            blur_radius: px(0.),
                            spread_radius: px(0.),
                        },
                        BoxShadow {
                            color: t.pad_shade.into(),
                            offset: point(px(0.), px(6. - 4. * p)),
                            blur_radius: px(10. - 6. * p),
                            spread_radius: px(0.),
                        },
                    ];
                    div()
                        .id(SharedString::from(format!("clip-{id}")))
                        .debug_selector(move || format!("clip-{id}"))
                        .relative()
                        .top(px(4. * p))
                        .flex()
                        .flex_col()
                        .justify_between()
                        .gap(px(2.))
                        .h(px(54.))
                        .min_w_0()
                        .px(px(9.))
                        .py(px(6.))
                        .border_1()
                        .rounded(px(10.))
                        .border_color(t.line)
                        .hover(|d| d.border_color(t.line_strong))
                        .bg(linear_gradient(
                            180.,
                            linear_color_stop(t.bg_hover, 0.),
                            linear_color_stop(t.bg_element, 1.),
                        ))
                        .shadow(shadow)
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.board.held = Some(id);
                                cx.notify();
                            }),
                        )
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.board.held = None;
                                cx.notify();
                            }),
                        )
                        .on_mouse_up_out(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                if this.board.held.take().is_some() {
                                    cx.notify();
                                }
                            }),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.act(|m| m.play_sound(id), cx);
                        }))
                        // The faint light along the top edge (`inset 0 1px 0 --pad-shine`).
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left(px(8.))
                                .right(px(8.))
                                .h(px(1.))
                                .bg(t.pad_shine),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_step(TEXT_XS)
                                .text_color(t.fg_3)
                                .child(label)
                                .child(
                                    div()
                                        .debug_selector(move || {
                                            format!(
                                                "clip-led-{id}-{}",
                                                if on { "on" } else { "off" }
                                            )
                                        })
                                        .size(px(7.))
                                        .flex_none()
                                        .rounded_full()
                                        .bg(if on { t.accent } else { t.led_off })
                                        .when(on, |d| {
                                            d.shadow(vec![BoxShadow {
                                                color: t.accent.into(),
                                                offset: point(px(0.), px(0.)),
                                                blur_radius: px(8.),
                                                spread_radius: px(0.),
                                            }])
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .ellipsis()
                                .text_size(px(12.5))
                                .line_height(px(17.))
                                .font_weight(t.weight_ui)
                                .text_color(if on { t.accent_fg } else { t.fg })
                                .child(x.name),
                        )
                        // Fills once over the clip's length; inset from the rounded corners.
                        .when_some(fill, |d, f| {
                            d.child(
                                div()
                                    .absolute()
                                    .left(px(6.))
                                    .right(px(6.))
                                    .bottom_0()
                                    .h(px(2.))
                                    .child(
                                        div()
                                            .debug_selector(move || format!("clip-bar-{id}"))
                                            .h_full()
                                            .w(relative(f))
                                            .bg(t.accent),
                                    ),
                            )
                        })
                }))
                .into_any_element()
        };
        let notice = s.notice(now).map(str::to_string);
        let add_error = s.add_error.clone();
        let (can_add, adding) = (s.can_add, s.adding);
        let percent = self.model.settings.clip_volume;
        let card = c::popover_frame(cx)
            .id("board")
            .debug_selector(|| "board".into())
            .w(px(WIDTH))
            .max_w(px(WIDTH))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.board.open = false;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(8.))
                    .px(px(8.))
                    .pt(px(6.))
                    .pb(px(8.))
                    .child(div().font_weight(t.weight_strong).child("Sounds"))
                    .child(
                        div()
                            .text_step(TEXT_XS)
                            .text_color(t.fg_3)
                            .child("Everyone in the call hears them"),
                    ),
            )
            .when_some(self.board.query.clone().filter(|_| many), |d, q| {
                d.child(div().px(px(8.)).pb(px(8.)).child(c::text_input(&q, cx)))
            })
            .child(grid)
            .when_some(notice, |d, n| {
                d.child(
                    div()
                        .px(px(8.))
                        .pb(px(6.))
                        .text_step(TEXT_XS)
                        .text_color(t.warn_fg)
                        .child(n),
                )
            })
            .when(!add_error.is_empty(), |d| {
                d.child(
                    div()
                        .debug_selector(|| "board-error".into())
                        .px(px(8.))
                        .pb(px(6.))
                        .text_step(TEXT_XS)
                        .text_color(t.danger_fg)
                        .child(add_error),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(8.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(t.line_subtle)
                    .text_step(TEXT_XS)
                    .text_color(t.fg_3)
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_none()
                                    .child(format!("Clip volume, for you: {percent}%")),
                            )
                            .child(div().flex_1().min_w(px(60.)).child(c::range(&volume, cx))),
                    )
                    .when(can_add, |d| {
                        d.child(
                            div()
                                .id("board-add")
                                .debug_selector(|| "board-add".into())
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(6.))
                                .font_weight(t.weight_ui)
                                .text_color(t.fg)
                                .cursor_pointer()
                                .hover(|d| d.text_color(t.accent_fg))
                                .on_click(cx.listener(|this, _, _, cx| this.pick_clip(cx)))
                                .child(icon("upload").size(px(14.)))
                                .child(if adding { "Adding..." } else { "Add clip" }),
                        )
                    }),
            );
        Some(
            deferred(
                anchored()
                    .position(point(b.origin.x, b.origin.y - px(8.)))
                    .anchor(Corner::BottomLeft)
                    .snap_to_window_with_margin(px(8.))
                    .child(card),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }
}

/// A clip's name from its file: the stem, `_` and `-` as spaces, at most 32 characters.
pub fn clip_name(p: &std::path::Path) -> String {
    let stem = p
        .file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let spaced: String = stem
        .chars()
        .map(|c| if c == '_' || c == '-' { ' ' } else { c })
        .collect();
    spaced
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(32)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> gpui::Keystroke {
        gpui::Keystroke::parse(s).unwrap()
    }

    #[test]
    fn alt_and_a_digit_is_a_clip() {
        assert_eq!(clip_key(&key("alt-1")), Some(0));
        assert_eq!(clip_key(&key("alt-9")), Some(8));
        assert_eq!(clip_key(&key("alt-0")), None);
        assert_eq!(clip_key(&key("1")), None);
        assert_eq!(clip_key(&key("ctrl-alt-1")), None);
        assert_eq!(clip_key(&key("alt-shift-1")), None);
        assert_eq!(clip_key(&key("alt-a")), None);
    }

    #[test]
    fn a_file_names_its_clip() {
        let p = std::path::Path::new("/tmp/sad_trombone-v2.mp3");
        assert_eq!(clip_name(p), "sad trombone v2");
        let long = std::path::PathBuf::from(format!("{}.wav", "a".repeat(40)));
        assert_eq!(clip_name(&long).len(), 32);
    }
}
