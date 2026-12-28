//! The screens shared in my call, on the call room's page (`SharePanel.svelte`, `ShareTile.svelte`): a head line,
//! then a tile per share in one of three layouts (Grid, Focus, Dock) with chat beside them. Every share with a tile is
//! watched. A tile draws the whole picture inside its 16:9 box (letterboxed), and has Point, Zoom, Full screen, Pop
//! out (`popout.rs`) and Hide on hover, each with its tooltip, and the line with the size, frame rate and bitrate
//! received.
//!
//! Not here: the divider's arrow keys.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder;
use gpui::{
    AppContext, Bounds, Context, Div, ElementId, Entity, ImageSource, InteractiveElement,
    MouseButton, ParentElement, Pixels, Point, RenderImage, Size, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, canvas, div, img, point, px, relative,
};

use gpui_component::slider::{SliderEvent, SliderState};

use super::Vesper;
use super::c::{self, Avatar, Ellipsis};
use super::icons::icon;
use super::motion;
use super::popout::PopOut;
use super::theme::{TEXT_XS, TextStepExt, Tokens, tokens};
use crate::model::{Phase, SHARE_VOLUME_MAX};
use crate::net::{Cmd, Event};
use crate::settings::ShareLayout;
use crate::voice::{Frame, VoiceCmd};

/// The stage's gap between tiles, `gap-3`.
const GAP: f32 = 12.;
/// A thumbnail in Focus, `w-44`.
const THUMB: f32 = 176.;
/// The size the popped out share's pictures are asked for: as sent, whatever its tile's size.
const AS_SENT: u32 = 1 << 16;

/// A decoded picture as GPUI's image. The pixels move over without a copy when nothing else holds them.
pub fn picture(f: Frame) -> Option<Arc<RenderImage>> {
    let bgra = Arc::try_unwrap(f.bgra).unwrap_or_else(|a| (*a).clone());
    let buf = image::RgbaImage::from_raw(f.width, f.height, bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

/// The largest 16:9 tiles for `n` shares in a `w` x `h` stage, with at most `max_cols` columns: the column count and
/// the tile width (`fit` in `web/src/lib/share/geometry.ts`).
pub fn fit(n: usize, w: f32, h: f32, gap: f32, max_cols: usize) -> (usize, f32) {
    let mut best = (1, 0f32);
    for cols in 1..=n.min(max_cols).max(1) {
        let rows = n.div_ceil(cols) as f32;
        let c = cols as f32;
        let width = ((w - gap * (c - 1.)) / c).min((h - gap * (rows - 1.)) / rows * (16. / 9.));
        if width > best.1 {
            best = (cols, width);
        }
    }
    (best.0, best.1.floor().max(0.))
}

/// How `repeat(auto-fit, minmax(min(160px, 100%), {width}px))` lays out `n` tiles in a `w` wide grid: the columns
/// and their width. A track never goes below 160 px (or the whole width), and as many tracks fit as there is room.
pub fn grid_columns(n: usize, w: f32, width: f32, gap: f32) -> (usize, f32) {
    let track = width.max(160f32.min(w));
    let fits = ((w + gap) / (track + gap)).floor().max(1.) as usize;
    (fits.min(n.max(1)), track)
}

/// Where the picture sits in a `w` x `h` box with object-fit: contain (`pictureBox`).
pub fn picture_box(w: f32, h: f32, pw: f32, ph: f32) -> Bounds<f32> {
    let scale = if pw > 0. && ph > 0. {
        (w / pw).min(h / ph)
    } else {
        0.
    };
    let (iw, ih) = if scale > 0. {
        (pw * scale, ph * scale)
    } else {
        (w, h)
    };
    Bounds {
        origin: point((w - iw) / 2., (h - ih) / 2.),
        size: Size {
            width: iw,
            height: ih,
        },
    }
}

/// A spot in a box as 0 to 1 of it, or none outside (`pointIn`, with the picture's box as drawn).
pub fn point_in(at: Point<f32>, b: Bounds<f32>) -> Option<(f32, f32)> {
    if b.size.width <= 0. || b.size.height <= 0. {
        return None;
    }
    let x = (at.x - b.origin.x) / b.size.width;
    let y = (at.y - b.origin.y) / b.size.height;
    ((0. ..=1.).contains(&x) && (0. ..=1.).contains(&y)).then_some((x, y))
}

/// The tile's frame zoomed 2x around `(zx, zy)` of it, like `transform: scale(2)` with that transform-origin: where a
/// box inside it ends up.
fn zoomed(b: Bounds<f32>, w: f32, h: f32, z: Option<(f32, f32)>) -> Bounds<f32> {
    let Some((zx, zy)) = z else { return b };
    let (ox, oy) = (zx * w, zy * h);
    Bounds {
        origin: point(ox + 2. * (b.origin.x - ox), oy + 2. * (b.origin.y - oy)),
        size: Size {
            width: b.size.width * 2.,
            height: b.size.height * 2.,
        },
    }
}

fn f(p: Pixels) -> f32 {
    f32::from(p)
}

/// A zoomed tile dragged: where it started and the zoom then.
struct Drag {
    id: String,
    at: Point<Pixels>,
    z: (f32, f32),
    moved: bool,
}

/// What the share panel keeps between frames.
pub struct ShareView {
    /// The newest picture of each watched share.
    pub screens: HashMap<String, Arc<RenderImage>>,
    /// The share shown full screen, and whether the window was full screen already.
    pub full: Option<(String, bool)>,
    /// Zoomed tiles: the spot zoomed around, 0 to 1 of the tile.
    pub zoom: HashMap<String, (f32, f32)>,
    /// Tiles where the next click points.
    pointing: HashSet<String>,
    drag: Option<Drag>,
    /// The panel's part of the width in Dock, in per cent (in memory only, as on the web).
    dock: f32,
    divider: bool,
    /// `swap_pictures` runs with the window's next frame.
    swap_waits: bool,
    /// Times it ran: the window is on screen (`frame_came`).
    pub swaps: u64,
    /// The stage's size last frame, the row's bounds and each tile's, for the layout and the mouse.
    stage: Rc<Cell<Size<Pixels>>>,
    row: Rc<Cell<Bounds<Pixels>>>,
    tiles: super::person::Anchors,
    /// The volume of each share's sound, by user id.
    sliders: HashMap<String, (Entity<SliderState>, Subscription)>,
    /// The size each share's pictures were asked for, in the call it was asked in.
    sent: (u64, HashMap<String, (u32, u32)>),
    /// Redraws when the next point marker goes.
    marker_timer: Option<(Instant, Task<()>)>,
    /// Where the pointer is, per tile (`{id}-{kind:?}`): on the tile, on its controls. The controls occlude the tile
    /// so a click on a button never points or zooms, which also makes GPUI count the tile as not hovered while the
    /// pointer is on them. Either one shows the controls, as the web's `:hover` counts the children.
    over: HashMap<String, [bool; 2]>,
}

impl Default for ShareView {
    fn default() -> Self {
        ShareView {
            screens: HashMap::new(),
            full: None,
            zoom: HashMap::new(),
            pointing: HashSet::new(),
            drag: None,
            dock: 60.,
            divider: false,
            swap_waits: false,
            swaps: 0,
            stage: Rc::default(),
            row: Rc::default(),
            tiles: Rc::default(),
            sliders: HashMap::new(),
            sent: (0, HashMap::new()),
            marker_timer: None,
            over: HashMap::new(),
        }
    }
}

impl ShareView {
    /// The pointer is on the tile `key` or its controls, so they show.
    pub fn controls_shown(&self, key: &str) -> bool {
        self.over.get(key).is_some_and(|o| o[0] || o[1])
    }

    /// The pointer came onto (`on`) or left `part` of tile `key`: 0 the tile, 1 its controls.
    fn hover(&mut self, key: &str, part: usize, on: bool) {
        let o = self.over.entry(key.to_string()).or_default();
        o[part] = on;
        if *o == [false; 2] {
            self.over.remove(key);
        }
    }
}

impl Vesper {
    /// Whether `f` can take the place of its share's last picture on screen: the same size, in this window.
    pub(super) fn share_fits(&self, f: &Frame) -> bool {
        self.model.call.popped.is_none()
            && self.share.screens.get(&f.user_id).is_some_and(|i| {
                let s = i.size(0);
                (s.width.0 as u32, s.height.0 as u32) == (f.width, f.height)
            })
    }

    /// The event of a picture that fits ([`Self::share_fits`]): only the pixels change, with no layout and no paint of
    /// the rest of the window, up to 60 times a second.
    pub(super) fn share_picture(&mut self, ev: Event, window: &mut Window, cx: &mut Context<Self>) {
        let cmds = self.model.apply(ev);
        self.run(cmds);
        if !self.model.call.frames.is_empty() {
            // Untaken with no frame for 2 s: the window is covered.
            self.frame_came(cx);
            if !window.waits_to_present() {
                self.swap_pictures(window, cx);
            } else if !std::mem::replace(&mut self.share.swap_waits, true) {
                // The last one is not on screen yet: the newest goes in with the next frame.
                let view = cx.entity().downgrade();
                window.on_next_frame(move |window, cx| {
                    let _ = view.update(cx, |v, cx| {
                        v.share.swap_waits = false;
                        v.swap_pictures(window, cx);
                    });
                });
            }
        }
    }

    /// The newest pictures in the place of the ones on screen; a draw for those that cannot be.
    fn swap_pictures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (id, f) in self.model.call.take_frames() {
            let Some(new) = picture(f) else { continue };
            let old = self.share.screens.insert(id, new.clone());
            if !old.as_ref().is_some_and(|o| window.replace_image(o, &new)) {
                if let Some(o) = old {
                    cx.drop_image(o, Some(window));
                }
                cx.notify();
            }
        }
        self.share.swaps += 1;
    }

    /// Before each draw: tells the model whether the share view is on screen, swaps in the newest pictures (freeing
    /// the last ones' GPU copies), lets go of shares no longer shown, and keeps timers for the next `watch off` and
    /// the next point marker to go.
    pub(super) fn sync_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Back from the tray, with or without the focus.
        if std::mem::take(&mut self.hidden) {
            self.minimised = false;
        }
        let m = &self.model;
        self.draws += 1;
        let visible = !self.settings_open
            && !self.minimised
            && m.call.phase == Phase::Joined
            && m.call.room == m.active;
        let cmds = self.model.set_share_visible(visible, Instant::now());
        self.run(cmds);

        for (id, f) in self.model.call.take_frames() {
            if let Some(new) = picture(f)
                && let Some(old) = self.share.screens.insert(id, new)
            {
                cx.drop_image(old, Some(window));
            }
        }
        if let Some(p) = &self.pop {
            p.update(cx, |_, cx| cx.notify()); // a new picture of its share, maybe
        }
        let sharers: Vec<String> = self.model.sharers().into_iter().map(|(id, _)| id).collect();
        for id in &sharers {
            if self.model.share_has_sound(id) && !self.share.sliders.contains_key(id) {
                let slider = self.share_slider(id, cx);
                self.share.sliders.insert(id.clone(), slider);
            }
        }
        let c = &self.model.call;
        let shown: HashSet<String> = sharers.iter().filter(|id| c.shown(id)).cloned().collect();
        let gone: Vec<String> = (self.share.screens.keys())
            .filter(|id| !sharers.contains(*id) || !c.wanted(id))
            .cloned()
            .collect();
        for id in gone {
            if let Some(old) = self.share.screens.remove(&id) {
                cx.drop_image(old, Some(window));
            }
        }
        let s = &mut self.share;
        s.zoom.retain(|id, _| shown.contains(id));
        s.pointing.retain(|id| shown.contains(id));
        s.over
            .retain(|key, _| shown.iter().any(|id| key.starts_with(&format!("{id}-"))));
        if s.full.as_ref().is_some_and(|(id, _)| !shown.contains(id)) {
            self.leave_full(window, cx);
        }

        let now = Instant::now();
        self.model.call.markers.retain(|m| m.until > now);
        let next = self.model.call.markers.iter().map(|m| m.until).min();
        if next != self.share.marker_timer.as_ref().map(|t| t.0) {
            self.share.marker_timer = next.map(|at| {
                let wait = at.saturating_duration_since(now);
                let task = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |v, cx| {
                        v.share.marker_timer = None;
                        cx.notify();
                    });
                });
                (at, task)
            });
        }

        self.sync_watch_timer(cx);
    }

    /// The slider of `id`'s share sound, from the volume saved for it.
    fn share_slider(
        &self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> (Entity<SliderState>, Subscription) {
        let start = self.model.share_volume(id);
        let state = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(SHARE_VOLUME_MAX)
                .step(5.)
                .default_value(start)
        });
        let user = id.to_string();
        let sub = cx.subscribe(&state, move |this, _, e: &SliderEvent, cx| {
            let SliderEvent::Change(v) = e;
            let v = v.start();
            this.act(|m| m.set_share_volume(&user, v, Instant::now()), cx);
            this.save_settings_soon(cx);
        });
        (state, sub)
    }

    /// Keeps a timer for the next `watch off`. Also called with no draw, for a window that is not drawn.
    pub(super) fn sync_watch_timer(&mut self, cx: &mut Context<Self>) {
        let due = self.model.call.watch_deadline();
        if due != self.watch_timer.as_ref().map(|t| t.0) {
            self.watch_timer = due.map(|at| {
                let wait = at.saturating_duration_since(Instant::now());
                let task = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |v, cx| {
                        v.watch_timer = None;
                        v.act(|m| m.sync_watches(Instant::now()), cx);
                        v.sync_watch_timer(cx);
                    });
                });
                (at, task)
            });
        }
    }

    /// Full screen off (Esc, the button, or the share went): the window goes back to how it was.
    pub(super) fn leave_full(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, was)) = self.share.full.take() else {
            return;
        };
        if !was && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        self.composer.update(cx, |i, cx| i.focus(window, cx));
    }

    fn toggle_full(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.share.full.is_some() {
            self.leave_full(window, cx);
        } else {
            let was = window.is_fullscreen();
            self.share.full = Some((id.to_string(), was));
            // The keys (Esc) go to the full screen view, the only thing drawn.
            self.key_focus.focus(window);
            if !was {
                window.toggle_fullscreen();
            }
        }
        cx.notify();
    }

    /// Pops a share out into its own window, or back in.
    fn toggle_pop(&mut self, id: &str, cx: &mut Context<Self>) {
        let out = self.model.call.popped.as_deref() != Some(id);
        self.act(
            |m| m.pop_out(out.then(|| id.to_string()), Instant::now()),
            cx,
        );
        if out && self.pop.is_none() {
            // After this update: the new window draws at once, and it reads this view.
            let main = cx.entity();
            cx.defer(move |cx| {
                if main.read(cx).pop.is_some() {
                    return;
                }
                let pop = PopOut::open(&main, cx);
                main.update(cx, |v, cx| {
                    if pop.is_none() {
                        v.act(|m| m.pop_out(None, Instant::now()), cx);
                    }
                    v.pop = pop;
                });
            });
        }
    }

    /// Tells the decoder the size each share is drawn at, in device pixels (twice that zoomed), when it changed. The
    /// share popped out comes as sent: its window can be any size.
    fn share_sizes(&mut self, sizes: Vec<(String, f32, f32)>, window: &Window) {
        let k = window.scale_factor();
        let call = self.model.call.id;
        let (at, sent) = &mut self.share.sent;
        if *at != call {
            (*at, *sent) = (call, HashMap::new()); // a new call's decoder knows no sizes
        }
        let mut cmds = vec![];
        for (user_id, w, h) in sizes {
            let z = if self.share.zoom.contains_key(&user_id) {
                2.
            } else {
                1.
            };
            let (width, height) = if self.model.call.popped.as_ref() == Some(&user_id) {
                (AS_SENT, AS_SENT)
            } else {
                ((w * k * z).round() as u32, (h * k * z).round() as u32)
            };
            if width == 0 || height == 0 || sent.get(&user_id) == Some(&(width, height)) {
                continue;
            }
            sent.insert(user_id.clone(), (width, height));
            cmds.push(Cmd::Voice(VoiceCmd::ShareSize {
                user_id,
                width,
                height,
            }));
        }
        self.run(cmds);
    }

    /// The share shown full screen, filling the window, when there is one.
    pub(super) fn render_full_share(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let (id, _) = self.share.full.clone()?;
        let name = self.model.state.name_of(&id);
        let t = tokens(cx).clone();
        let vp = window.viewport_size();
        let tile = self.share_tile(
            &id,
            &name,
            f(vp.width),
            f(vp.height),
            Tile::Full,
            &t,
            window,
            cx,
        );
        self.share_sizes(vec![(id, f(vp.width), f(vp.height))], window);
        Some(
            div()
                .track_focus(&self.key_focus)
                .size_full()
                .bg(t.bg_app)
                .child(tile),
        )
    }

    /// The row under the room's header: the share panel (or its head line) and `chat`, beside it while the panel is
    /// open (`RoomView.svelte` with `SharePanel.svelte`'s styles), else under it.
    pub(super) fn share_row(
        &mut self,
        chat: Div,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let row = div().relative().flex().flex_1().min_h_0();
        let m = &self.model;
        let c = &m.call;
        let ids: Vec<(String, String)> = if c.phase == Phase::Joined && c.room == m.active {
            m.sharers()
        } else {
            vec![]
        };
        if ids.is_empty() {
            return row.flex_col().child(chat);
        }
        let t = tokens(cx).clone();
        let shown: Vec<&(String, String)> = ids
            .iter()
            .filter(|(id, _)| !c.hidden.contains(id))
            .collect();
        let hidden: Vec<&(String, String)> =
            ids.iter().filter(|(id, _)| c.hidden.contains(id)).collect();
        let open = c.panel_open && !shown.is_empty();
        let layout = m.settings.share_layout;
        let chat_open = c.chat_open;

        let head = self.share_head(&ids, &shown, &hidden, open, layout, &t, cx);
        if !open {
            return row
                .flex_col()
                .child(div().flex_none().px(px(16.)).pt(px(8.)).child(head))
                .child(chat);
        }

        // The stage and its tiles, sized from the stage's size last frame (`fit`).
        let big = c
            .focus
            .as_ref()
            .filter(|f| shown.iter().any(|(id, _)| id == *f))
            .cloned()
            .unwrap_or_else(|| shown[0].0.clone());
        let tiles: Vec<&(String, String)> = if layout == ShareLayout::Focus {
            shown.iter().copied().filter(|(id, _)| *id == big).collect()
        } else {
            shown.clone()
        };
        let stage = self.share.stage.get();
        let (sw, sh) = (f(stage.width), f(stage.height));
        let n = tiles.len();
        let max_cols = if layout == ShareLayout::Dock { 1 } else { n };
        let (_, width) = fit(n, sw, sh, GAP, max_cols);
        let (cols, width) = if layout == ShareLayout::Grid {
            grid_columns(n, sw, width, GAP)
        } else {
            (1, width.min(sw))
        };
        let height = width * 9. / 16.;
        let mut rows = vec![];
        for chunk in tiles.chunks(cols) {
            let r = div()
                .flex()
                .flex_none()
                .gap(px(GAP))
                .w(px(width * cols as f32 + GAP * (cols as f32 - 1.)))
                .children(chunk.iter().map(|(id, name)| {
                    self.share_tile(id, name, width, height, Tile::Big, &t, window, cx)
                }));
            rows.push(r);
        }
        let probe = self.share.stage.clone();
        let stage_el = div()
            .debug_selector(|| "share-stage".into())
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .justify_center()
            .items_center()
            .gap(px(GAP))
            .child(
                canvas(
                    move |b, window, _| {
                        // A new size lays the tiles out again next frame.
                        if probe.replace(b.size) != b.size {
                            window.refresh();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .children(rows);
        let thumbs = (layout == ShareLayout::Focus && shown.len() > 1).then(|| {
            div()
                .flex()
                .flex_none()
                .justify_center()
                .gap(px(GAP))
                .children(shown.iter().filter(|(id, _)| *id != big).map(|(id, name)| {
                    self.share_tile(
                        id,
                        name,
                        THUMB,
                        THUMB * 9. / 16.,
                        Tile::Thumb,
                        &t,
                        window,
                        cx,
                    )
                }))
        });
        let dock = layout == ShareLayout::Dock;
        let mut sizes: Vec<(String, f32, f32)> = tiles
            .iter()
            .map(|(id, _)| (id.clone(), width, height))
            .collect();
        if layout == ShareLayout::Focus {
            sizes.extend(
                shown
                    .iter()
                    .filter(|(id, _)| *id != big)
                    .map(|(id, _)| (id.clone(), THUMB, THUMB * 9. / 16.)),
            );
        }
        let panel = div()
            .debug_selector(|| "share-panel".into())
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .gap(px(8.))
            .px(px(16.))
            .pt(px(8.))
            .map(|d| {
                if dock {
                    // `flex: 0 1 <dock>%`.
                    let mut d = d.flex_shrink().flex_basis(relative(self.share.dock / 100.));
                    d.style().flex_grow = Some(0.);
                    d
                } else {
                    d.flex_1()
                }
            })
            .child(head)
            .child(stage_el)
            .children(thumbs);

        // Chat: a 400 px drawer in Grid and Focus (laid out but hidden while closed), a column after the divider in Dock.
        let chat = chat.min_w(px(300.)).map(|d| {
            if dock {
                d
            } else if chat_open {
                d.flex_none()
                    .w(px(400.))
                    .border_l_1()
                    .border_color(t.line_subtle)
            } else {
                d.flex_none()
                    .w(px(400.))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .invisible()
            }
        });
        let divider = dock.then(|| {
            let on = self.share.divider;
            div()
                .id("share-divider")
                .debug_selector(|| "share-divider".into())
                .flex_none()
                .w(px(9.))
                .h_full()
                .flex()
                .justify_center()
                .cursor_col_resize()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.share.divider = true;
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .child(div().h_full().w(px(if on { 3. } else { 1. })).bg(if on {
                    t.line_strong
                } else {
                    t.line_subtle
                }))
        });
        self.share_sizes(sizes, window);
        let probe = self.share.row.clone();
        row.flex_row()
            .child(
                canvas(move |b, _, _| probe.set(b), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .child(panel)
            .children(divider)
            .child(chat)
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| {
                if this.share.divider && e.pressed_button == Some(MouseButton::Left) {
                    let r = this.share.row.get();
                    let x = (f(e.position.x) - f(r.origin.x)) / f(r.size.width).max(1.) * 100.;
                    this.share.dock = x.clamp(20., 80.);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.share.divider {
                        this.share.divider = false;
                        cx.notify();
                    }
                }),
            )
    }

    /// The head line: the count, each hidden share with Show, the layouts, Chat and Hide screens; Show alone while
    /// the panel is closed.
    #[allow(clippy::too_many_arguments)]
    fn share_head(
        &self,
        ids: &[(String, String)],
        shown: &[&(String, String)],
        hidden: &[&(String, String)],
        open: bool,
        layout: ShareLayout,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Div {
        let c = &self.model.call;
        let count = |n: usize| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(icon("monitor").text_color(t.fg_3))
                .child(if n == 1 {
                    "1 screen".to_string()
                } else {
                    format!("{n} screens")
                })
        };
        let ghost = |id: String, label: &'static str| {
            c::Button::new(ElementId::Name(id.into()), label)
                .small()
                .variant(c::Variant::Ghost)
        };
        let head = div()
            .debug_selector(|| "share-head".into())
            .flex()
            .min_h(px(28.))
            .flex_none()
            .flex_wrap()
            .items_center()
            // `gap-x-2` as margins: GPUI's gap and an auto margin together leave the gaps at the end.
            .text_step(TEXT_XS)
            .text_color(t.fg_3);
        let head = if !c.panel_open {
            head.child(count(ids.len())).child(
                div()
                    .ml(px(8.))
                    .debug_selector(|| "share-show-all".into())
                    .child(ghost("share-show-all".into(), "Show").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.act(|m| m.set_panel_open(true, Instant::now()), cx);
                        },
                    ))),
            )
        } else {
            head.when(open, |d| d.child(count(shown.len())))
                .children(hidden.iter().enumerate().map(|(i, (id, name))| {
                    let user = id.clone();
                    div()
                        .when(open || i > 0, |d| d.ml(px(8.)))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_color(t.fg_2)
                        .child(icon("eyeOff"))
                        .child(format!("{name}'s screen is hidden."))
                        .child(
                            div()
                                .debug_selector({
                                    let s = format!("share-show-{id}");
                                    move || s
                                })
                                .child(ghost(format!("share-show-{id}"), "Show").on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        let user = user.clone();
                                        this.act(
                                            |m| m.hide_share(&user, false, Instant::now()),
                                            cx,
                                        );
                                    }),
                                )),
                        )
                }))
                .when(open, |d| {
                    let layouts = [
                        (ShareLayout::Grid, "layoutGrid", "grid"),
                        (ShareLayout::Focus, "galleryVerticalEnd", "focus"),
                        (ShareLayout::Dock, "columns2", "dock"),
                    ];
                    d.child(
                        div()
                            .debug_selector(|| "share-layouts".into())
                            .ml_auto()
                            .flex()
                            .items_center()
                            .children(layouts.map(|(l, i, name)| {
                                div()
                                    .debug_selector(move || format!("share-layout-{name}"))
                                    .child(
                                        c::IconButton::new(
                                            ElementId::Name(format!("share-layout-{name}").into()),
                                            i,
                                        )
                                        .pressed(layout == l)
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.change_settings(|s| s.share_layout = l, cx);
                                                cx.notify();
                                            }),
                                        ),
                                    )
                            })),
                    )
                    .when(layout != ShareLayout::Dock, |d| {
                        d.child(
                            div()
                                .ml(px(8.))
                                .debug_selector(|| "share-chat".into())
                                .child(ghost("share-chat".into(), "Chat").icon("room").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.model.call.chat_open = !this.model.call.chat_open;
                                        cx.notify();
                                    }),
                                )),
                        )
                    })
                    .child(
                        div()
                            .ml(px(8.))
                            .debug_selector(|| "share-hide-all".into())
                            .child(ghost("share-hide-all".into(), "Hide screens").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.act(|m| m.set_panel_open(false, Instant::now()), cx);
                                }),
                            )),
                    )
                })
        };
        // A share the server stopped (`SHARE_STOPPED`), until OK.
        head.when(!c.share_notice.is_empty(), |d| {
            d.child(
                div()
                    .ml(px(8.))
                    .debug_selector(|| "share-notice".into())
                    .text_color(t.fg_2)
                    .child(c.share_notice.clone()),
            )
            .child(div().ml(px(8.)).child(
                ghost("share-notice-ok".into(), "OK").on_click(cx.listener(|this, _, _, cx| {
                    this.model.call.share_notice.clear();
                    cx.notify();
                })),
            ))
        })
    }

    /// One share's tile, `w` x `h`. Hovered, its controls fade in (`--dur-2`, none under reduced motion).
    #[allow(clippy::too_many_arguments)]
    fn share_tile(
        &self,
        id: &str,
        name: &str,
        w: f32,
        h: f32,
        kind: Tile,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let c = &self.model.call;
        let s = &self.share;
        let thumb = kind == Tile::Thumb;
        let tile_id = ElementId::Name(format!("share-tile-{id}-{kind:?}").into());
        // Motion B, idea 19: speaking marks are state, never motion. The tile's edge turns accent and the name gets
        // its bar.
        let speaking = if id == self.model.state.my_id() {
            c.me_speaking
        } else {
            c.speaking.iter().any(|u| u == id)
        };
        let mo = &t.motion;
        let key = format!("{id}-{kind:?}");
        let hov = motion::follow(
            ElementId::Name(format!("share-hov-{key}").into()),
            if s.controls_shown(&key) { 1. } else { 0. },
            mo.or(mo.dur_2, Duration::ZERO),
            window,
            cx,
        );
        let mut on_hover = [0, 1].map(|part| {
            let key = key.clone();
            Some(cx.listener(move |this, on: &bool, _, cx| {
                this.share.hover(&key, part, *on);
                cx.notify();
            }))
        });
        let accent_of = |u: &str| {
            self.model
                .state
                .users
                .get(u)
                .map_or(String::new(), |u| u.accent.clone())
        };
        let chip = || {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(t.radius)
                .bg(t.bg_app)
                .text_step(TEXT_XS)
                .text_color(t.fg)
        };
        let zoom = s.zoom.get(id).copied().filter(|_| !thumb);
        let pointing = s.pointing.contains(id) && !thumb;
        // The picture's box inside the tile, as drawn (zoomed or not).
        let image = s.screens.get(id).cloned();
        let pic = image.as_ref().map(|i| {
            let size = i.size(0);
            let b = picture_box(w, h, size.width.0 as f32, size.height.0 as f32);
            zoomed(b, w, h, zoom)
        });
        let picture = image.zip(pic).map(|(i, b)| {
            div()
                .debug_selector(|| "share-picture".into())
                .absolute()
                .left(px(b.origin.x))
                .top(px(b.origin.y))
                .w(px(b.size.width))
                .h(px(b.size.height))
                .child(img(ImageSource::Render(i)).size_full())
        });
        let markers = pic.filter(|_| !thumb).map(|b| {
            let mut out = vec![];
            for m in c.markers.iter().filter(|m| m.share == id) {
                let who = self.model.state.name_of(&m.from);
                let slot = c::avatar_slot(&m.from, &accent_of(&m.from));
                out.push(
                    div()
                        .absolute()
                        .left(px(b.origin.x + m.x * b.size.width))
                        .top(px(b.origin.y + m.y * b.size.height))
                        .child(
                            div()
                                .absolute()
                                .left(px(-8.))
                                .top(px(-8.))
                                .size(px(16.))
                                .rounded_full()
                                .border_2()
                                .border_color(t.fg)
                                .bg(t.avatar[slot - 1]),
                        )
                        .child(
                            chip()
                                .absolute()
                                .left(px(12.))
                                .top(px(8.))
                                .px(px(8.))
                                .py(px(2.))
                                .whitespace_nowrap()
                                .child(who),
                        ),
                );
            }
            out
        });

        // The frame takes the clicks: point, move the zoom, drag it; a thumbnail's makes it the big one.
        let user = id.to_string();
        let tiles = s.tiles.clone();
        let frame = div()
            .id(ElementId::Name(format!("share-frame-{id}-{kind:?}").into()))
            .absolute()
            .inset_0()
            .when(pointing, |d| d.cursor_crosshair())
            .when(zoom.is_some() && !pointing, |d| d.cursor_move())
            .when(thumb, |d| d.cursor_pointer())
            .child({
                let (tiles, key) = (tiles.clone(), key.clone());
                canvas(
                    move |b, _, _| {
                        tiles.borrow_mut().insert(key, b);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
            })
            .on_mouse_down(MouseButton::Left, {
                let user = user.clone();
                cx.listener(move |this, e: &gpui::MouseDownEvent, _, _| {
                    let s = &mut this.share;
                    if let Some(&z) = s.zoom.get(&user).filter(|_| !s.pointing.contains(&user)) {
                        s.drag = Some(Drag {
                            id: user.clone(),
                            at: e.position,
                            z,
                            moved: false,
                        });
                    } else {
                        s.drag = None;
                    }
                })
            })
            .on_mouse_move({
                let (user, tiles, key) = (user.clone(), tiles.clone(), key.clone());
                cx.listener(move |this, e: &gpui::MouseMoveEvent, _, cx| {
                    let Some(d) = this.share.drag.as_mut().filter(|d| d.id == user) else {
                        return;
                    };
                    if e.pressed_button != Some(MouseButton::Left) {
                        this.share.drag = None;
                        return;
                    }
                    let Some(b) = tiles.borrow().get(&key).copied() else {
                        return;
                    };
                    let (dx, dy) = (f(e.position.x - d.at.x), f(e.position.y - d.at.y));
                    d.moved |= dx.abs() + dy.abs() > 4.;
                    let z = (
                        (d.z.0 - dx / f(b.size.width).max(1.)).clamp(0., 1.),
                        (d.z.1 - dy / f(b.size.height).max(1.)).clamp(0., 1.),
                    );
                    this.share.zoom.insert(user.clone(), z);
                    cx.notify();
                })
            })
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                if thumb {
                    this.model.call.focus = Some(user.clone());
                    return cx.notify();
                }
                let Some(b) = tiles.borrow().get(&key).copied() else {
                    return;
                };
                let at = e.position();
                let local = point(f(at.x - b.origin.x), f(at.y - b.origin.y));
                let (w, h) = (f(b.size.width), f(b.size.height));
                let s = &mut this.share;
                let moved = s.drag.take().is_some_and(|d| d.moved);
                if s.pointing.contains(&user) {
                    let Some(i) = s.screens.get(&user) else {
                        return;
                    };
                    let size = i.size(0);
                    let pic = picture_box(w, h, size.width.0 as f32, size.height.0 as f32);
                    let Some((x, y)) =
                        point_in(local, zoomed(pic, w, h, s.zoom.get(&user).copied()))
                    else {
                        return; // outside the picture
                    };
                    s.pointing.remove(&user);
                    let cmds = this.model.point_at(&user, x, y);
                    this.run(cmds);
                } else if let Some(&(zx, zy)) = s.zoom.get(&user).filter(|_| !moved) {
                    // The spot clicked of the frame as drawn, which a 2x zoom puts at -zx*w..2w-zx*w.
                    let z = ((local.x + zx * w) / (2. * w), (local.y + zy * h) / (2. * h));
                    s.zoom
                        .insert(user.clone(), (z.0.clamp(0., 1.), z.1.clamp(0., 1.)));
                }
                cx.notify();
            }))
            .children(picture)
            .children(markers.into_iter().flatten());

        let struggle = (!thumb && c.struggling.contains(id)).then(|| {
            chip()
                .debug_selector(|| "share-struggling".into())
                .absolute()
                .top(px(8.))
                .left(px(8.))
                .px(px(8.))
                .py(px(4.))
                .child(icon("warn").text_color(t.warn_fg))
                .child(format!("{name}'s upload is struggling."))
        });
        let full = kind == Tile::Full;
        let toolbar = (!thumb).then(|| {
            let button = |what: &str,
                          tip: &'static str,
                          icon: &'static str,
                          pressed: bool,
                          f: Box<ToolFn>| {
                let sel = format!("share-{what}-{id}");
                div().debug_selector(move || sel).child(
                    c::IconButton::new(ElementId::Name(format!("share-{what}-{id}").into()), icon)
                        .tip(tip)
                        .pressed(pressed)
                        .on_click(cx.listener(move |this, _, window, cx| f(this, window, cx))),
                )
            };
            let (u1, u2, u3, u4, u5) = (
                id.to_string(),
                id.to_string(),
                id.to_string(),
                id.to_string(),
                id.to_string(),
            );
            let popped = c.popped.as_deref() == Some(id);
            // The share's own sound: a mute and a volume, apart from the person's voice (their card has that one).
            let quiet = c.quiet.contains(id);
            let slider = (s.sliders.get(id)).filter(|_| self.model.share_has_sound(id));
            let sound = slider.map(|(state, _)| {
                let user = id.to_string();
                let sel = format!("share-volume-{id}");
                div()
                    .flex()
                    .items_center()
                    .child(button(
                        "mute",
                        "Mute the sound of this screen",
                        if quiet { "volumeX" } else { "volume2" },
                        quiet,
                        Box::new(move |this, _, cx| {
                            this.act(|m| m.mute_share(&user, !quiet, Instant::now()), cx);
                        }),
                    ))
                    .child(
                        div()
                            .debug_selector(move || sel)
                            .w(px(80.))
                            .pr(px(8.))
                            .when(quiet, |d| d.opacity(0.5))
                            .child(c::range(state, cx)),
                    )
            });
            chip()
                .id(ElementId::Name(format!("share-controls-{id}").into()))
                .debug_selector({
                    let s = format!("share-controls-{id}");
                    move || s
                })
                .absolute()
                .top(px(8.))
                .right(px(8.))
                .gap(px(2.))
                .p(px(2.))
                .opacity(hov)
                .occlude()
                .when_some(on_hover[1].take(), |d, f| d.on_hover(f))
                .children(sound)
                .child(button(
                    "point",
                    "Point",
                    "mousePointerClick",
                    pointing,
                    Box::new(move |this, _, cx| {
                        let p = &mut this.share.pointing;
                        if !p.remove(&u1) {
                            p.insert(u1.clone());
                        }
                        cx.notify();
                    }),
                ))
                .child(button(
                    "zoom",
                    "Zoom",
                    "zoomIn",
                    zoom.is_some(),
                    Box::new(move |this, _, cx| {
                        let z = &mut this.share.zoom;
                        if z.remove(&u2).is_none() {
                            z.insert(u2.clone(), (0.5, 0.5));
                        }
                        cx.notify();
                    }),
                ))
                .child(button(
                    "full",
                    "Full screen",
                    "maximize",
                    full,
                    Box::new(move |this, window, cx| {
                        this.toggle_full(&u3, window, cx);
                    }),
                ))
                .child(button(
                    "pop",
                    "Pop out",
                    "pictureInPicture2",
                    popped,
                    Box::new(move |this, _, cx| this.toggle_pop(&u5, cx)),
                ))
                .child(button(
                    "hide",
                    "Hide",
                    "eyeOff",
                    false,
                    Box::new(move |this, window, cx| {
                        this.leave_full(window, cx);
                        this.act(|m| m.hide_share(&u4, true, Instant::now()), cx);
                    }),
                ))
        });
        let watched = !thumb;
        let line = c
            .seen
            .get(id)
            .filter(|_| !thumb)
            .map(|&(w, h, fps, kbps)| super::send::figures(w, h, fps, kbps));
        div()
            .id(tile_id)
            .when(watched, |d| d.debug_selector(|| "share-view".into()))
            .debug_selector({
                let s = format!("share-tile-{id}");
                move || s
            })
            .relative()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .overflow_hidden()
            .border_1()
            .border_color(if speaking { t.accent } else { t.line_subtle })
            .bg(t.bg_sidebar)
            .map(|d| match kind {
                Tile::Big => d.rounded(t.radius_lg),
                Tile::Thumb => d.rounded(t.radius),
                Tile::Full => d,
            })
            .when_some(on_hover[0].take(), |d, f| d.on_hover(f))
            .child(frame)
            .children(struggle)
            // The accent edge: the border, and a second pixel inside it over the picture (the web's outline).
            .when(speaking, |d| {
                let radius = match kind {
                    Tile::Big => t.radius_lg - px(1.),
                    Tile::Thumb => t.radius - px(1.),
                    Tile::Full => px(0.),
                };
                let sel = format!("share-speaking-{id}");
                d.child(
                    div()
                        .debug_selector(move || sel)
                        .absolute()
                        .inset_0()
                        .border_1()
                        .border_color(t.accent)
                        .rounded(radius),
                )
            })
            .children(toolbar)
            .child(
                div()
                    .absolute()
                    .left(px(8.))
                    .right(px(8.))
                    .bottom(px(8.))
                    .flex()
                    .min_w_0()
                    .gap(px(6.))
                    .child(
                        chip()
                            .flex_none()
                            .h(px(24.))
                            .pr(px(8.))
                            .pl(px(2.))
                            .whitespace_nowrap()
                            .child(Avatar::new(
                                id.to_string(),
                                name.to_string(),
                                accent_of(id),
                                20,
                            ))
                            .child(c::name_bar(
                                name.to_string(),
                                speaking,
                                &format!("{id}-{kind:?}"),
                                t,
                            )),
                    )
                    .children(line.map(|l| {
                        chip()
                            .debug_selector(|| "share-figures".into())
                            .min_w_0()
                            .px(px(8.))
                            .opacity(hov)
                            .child(div().min_w_0().ellipsis().child(l))
                    })),
            )
    }
}

/// What a tile's toolbar button does.
type ToolFn = dyn Fn(&mut Vesper, &mut Window, &mut Context<Vesper>);

/// Where a tile is drawn: in the stage, as a thumbnail in Focus, or full screen.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Tile {
    Big,
    Thumb,
    Full,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_matches_the_web() {
        // geometry.test.ts: one share fills the width when the stage is wide enough, else the height decides.
        assert_eq!(fit(1, 1600., 900., 12., 1), (1, 1600.));
        assert_eq!(fit(1, 1600., 450., 12., 1), (1, 800.));
        // Two in a wide stage go side by side; in a tall one, one above the other.
        assert_eq!(fit(2, 1600., 450., 12., 2).0, 2);
        assert_eq!(fit(2, 600., 900., 12., 2).0, 1);
        // Dock: one column whatever the width.
        assert_eq!(fit(3, 3000., 900., 12., 1).0, 1);
        assert_eq!(fit(0, 100., 100., 12., 0), (1, 100.));
        assert_eq!(fit(1, 0., 0., 12., 1), (1, 0.));
    }

    #[test]
    fn grid_columns_follow_auto_fit() {
        // As wide as fit says, and as many as fit, never more than the tiles.
        assert_eq!(grid_columns(3, 1000., 494., 12.), (2, 494.));
        assert_eq!(grid_columns(1, 1000., 900., 12.), (1, 900.));
        // A track is at least 160 px (or the whole stage).
        assert_eq!(grid_columns(4, 400., 100., 12.), (2, 160.));
        assert_eq!(grid_columns(2, 100., 50., 12.), (1, 100.));
    }

    #[test]
    fn a_1440p_picture_fits_a_smaller_tile_whole() {
        // 2560x1440 in a 1280x720 tile: scaled down, nothing cut. 4:3 in 16:9: letterboxed at the sides.
        let b = picture_box(1280., 720., 2560., 1440.);
        assert_eq!(
            (b.origin.x, b.origin.y, b.size.width, b.size.height),
            (0., 0., 1280., 720.)
        );
        let b = picture_box(1600., 900., 1024., 768.);
        assert_eq!(
            (b.origin.x, b.origin.y, b.size.width, b.size.height),
            (200., 0., 1200., 900.)
        );
        // A 21:9 picture: bars above and below.
        let b = picture_box(1600., 900., 2560., 1080.);
        assert!(b.size.width == 1600. && b.size.height < 900. && b.origin.y > 0.);
        assert_eq!(picture_box(100., 50., 0., 0.).size.width, 100.);
    }

    #[test]
    fn points_and_zoom() {
        let b = picture_box(1600., 900., 1024., 768.);
        assert_eq!(point_in(point(200., 0.), b), Some((0., 0.)));
        assert_eq!(point_in(point(800., 450.), b), Some((0.5, 0.5)));
        assert_eq!(
            point_in(point(100., 450.), b),
            None,
            "in the bar beside the picture"
        );
        // Zoomed 2x around the middle: the middle stays, the box doubles.
        let z = zoomed(b, 1600., 900., Some((0.5, 0.5)));
        assert_eq!((z.size.width, z.size.height), (2400., 1800.));
        assert_eq!(point_in(point(800., 450.), z), Some((0.5, 0.5)));
        // Around the top left corner: that corner stays.
        let z = zoomed(picture_box(160., 90., 16., 9.), 160., 90., Some((0., 0.)));
        assert_eq!((z.origin.x, z.origin.y), (0., 0.));
    }
}
