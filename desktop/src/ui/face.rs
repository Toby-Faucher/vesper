//! The empty states' amber face (3.0 motion B, idea 4; `web/src/lib/ui/c/Face.svelte`, from the motion mockups): it
//! turns to look at the pointer and blinks every 5 s. The math is the web's, line for line: the face is a sphere (centre
//! C, radius R in a 76 x 76 box). Each feature (eyes, mouth points) has a fixed place on it. The pointer sets a target
//! yaw and pitch through `tanh` (smooth, saturating); a critically damped spring eases toward it with no overshoot; the
//! points are rotated (yaw about Y, then pitch about X) and projected orthographically. An eye's width and height
//! shrink as its surface turns away. The highlight slides with the turn and the halo shifts the other way, for depth.
//!
//! Drawn from GPUI primitives ([`paint`]): rounded quads for the halo, the head and the eyes, a stroked path for the
//! mouth. GPUI has no radial gradient, so the head's shading is a linear gradient from `--face-hi` at the highlight to
//! `--face-lo` across from it. Frames are asked for only while the spring moves; in a call the face holds still (no
//! turn, no blink, no listener), and under reduced motion it jumps to its target.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    App, Bounds, Corners, Div, ElementId, Hsla, InteractiveElement, MouseMoveEvent, ParentElement,
    PathBuilder, Pixels, Point, Styled, Window, canvas, div, point, px, size,
};

use super::motion;
use super::theme::{Tokens, tokens};

/// The sphere: centre and radius in the 76 x 76 box.
pub const C: (f32, f32) = (38., 38.);
pub const R: f32 = 24.;
pub const MAX_YAW: f32 = 0.62;
pub const MAX_PITCH: f32 = 0.42;
/// Spring stiffness; the damping 2 sqrt(K) is critical.
pub const K: f32 = 90.;
/// Pointer px for the turn to reach about 76 % of its maximum.
const REACH: f32 = 180.;
const EYES: [(f32, f32); 2] = [(30., 35.), (46., 35.)];
const EYE_RX: f32 = 2.6;
const EYE_RY: f32 = 3.4;
const MOUTH: [(f32, f32); 3] = [(30., 45.), (38., 51.), (46., 45.)];

/// A point on the unit sphere.
#[derive(Clone, Copy, Debug, PartialEq)]
struct P3 {
    x: f32,
    y: f32,
    z: f32,
}

/// A point on the visible face (dx, dy from C) on the unit sphere.
fn on_sphere(x: f32, y: f32) -> P3 {
    let (x, y) = ((x - C.0) / R, (y - C.1) / R);
    P3 {
        x,
        y,
        z: (1. - x * x - y * y).max(0.).sqrt(),
    }
}

/// Yaw about Y, then pitch about X (positive looks down, toward +y), projected: box x, box y, and depth.
fn project(p: P3, yaw: f32, pitch: f32) -> (f32, f32, f32) {
    let x1 = p.x * yaw.cos() + p.z * yaw.sin();
    let z1 = -p.x * yaw.sin() + p.z * yaw.cos();
    let y2 = p.y * pitch.cos() + z1 * pitch.sin();
    let z2 = -p.y * pitch.sin() + z1 * pitch.cos();
    (C.0 + R * x1, C.1 + R * y2, z2)
}

/// The target turn for a pointer `dx`, `dy` px from the face's centre.
pub fn target(dx: f32, dy: f32) -> (f32, f32) {
    (
        MAX_YAW * (dx / REACH).tanh(),
        MAX_PITCH * (dy / REACH).tanh(),
    )
}

/// The turn, its speed and its target.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spring {
    pub yaw: f32,
    pub pitch: f32,
    pub vy: f32,
    pub vp: f32,
    pub ty: f32,
    pub tp: f32,
}

impl Spring {
    /// One step of `dt` seconds (capped at 0.05) of `x'' = -K(x - t) - 2 sqrt(K) x'`. True while it still moves.
    pub fn step(&mut self, dt: f32) -> bool {
        let dt = dt.min(0.05);
        let d = 2. * K.sqrt();
        self.vy += (-K * (self.yaw - self.ty) - d * self.vy) * dt;
        self.yaw += self.vy * dt;
        self.vp += (-K * (self.pitch - self.tp) - d * self.vp) * dt;
        self.pitch += self.vp * dt;
        self.moving()
    }

    pub fn moving(&self) -> bool {
        (self.yaw - self.ty).abs() + (self.pitch - self.tp).abs() + self.vy.abs() + self.vp.abs()
            >= 1e-3
    }

    /// Reduced motion: at the target at once.
    pub fn jump(&mut self) {
        (self.yaw, self.pitch, self.vy, self.vp) = (self.ty, self.tp, 0., 0.);
    }
}

/// One eye: centre, radii in the box, and whether it shows (it hides past the edge of the sphere).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eye {
    pub cx: f32,
    pub cy: f32,
    pub rx: f32,
    pub ry: f32,
    pub shown: bool,
}

/// Where everything is for a turn, in the 76 x 76 box (`draw` in Face.svelte).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub eyes: [Eye; 2],
    /// The mouth's quadratic: start, control, end.
    pub mouth: [(f32, f32); 3],
    pub head: (f32, f32),
    pub halo: (f32, f32),
    /// The highlight, a fraction of the head's box (0.4, 0.35 at rest).
    pub hi: (f32, f32),
}

pub fn pose(yaw: f32, pitch: f32) -> Pose {
    let eyes = EYES.map(|(x, y)| {
        let (cx, cy, z) = project(on_sphere(x, y), yaw, pitch);
        let face = z.max(0.2); // 1 = facing you, 0 = edge-on
        Eye {
            cx,
            cy,
            rx: EYE_RX * (0.55 + 0.45 * face * yaw.cos() / yaw.cos().max(0.3)),
            ry: EYE_RY * (0.6 + 0.4 * pitch.cos()),
            shown: z >= 0.05,
        }
    });
    let mouth = MOUTH.map(|(x, y)| {
        let (px, py, _) = project(on_sphere(x, y), yaw, pitch);
        (px, py)
    });
    Pose {
        eyes,
        mouth,
        head: (C.0 + 1.6 * yaw.sin(), C.1 + 1.2 * pitch.sin()),
        halo: (38. - 2.2 * yaw.sin(), 40. - 1.6 * pitch.sin()),
        hi: (0.40 + 0.22 * yaw.sin(), 0.35 + 0.18 * pitch.sin()),
    }
}

/// The face's state across frames: the spring, when it last stepped, the blink's clock and timer, and where the face
/// was drawn (for the pointer's offset).
struct State {
    spring: Spring,
    last: Instant,
    since: Instant,
    /// The timer that wakes the window at the blink's next change, and when.
    wake: Option<(gpui::Task<()>, Instant)>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The pointer's last move over the window, none once it left (the face turns back to you).
    pointer: Rc<Cell<Option<Point<Pixels>>>>,
    /// The window was hovered last frame: a change to not hovered means the pointer left.
    was_hovered: bool,
}

/// The face, `size` px square, kept per `id`. While `still` (in a call: the call screen is cheap) it faces you, does not
/// blink and does not listen to the pointer.
pub fn face(
    id: impl Into<ElementId>,
    size_px: f32,
    still: bool,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let reduced = tokens(cx).motion.reduced;
    let st = window.use_keyed_state(id, cx, |_, _| State {
        spring: Spring::default(),
        last: Instant::now(),
        since: Instant::now(),
        wake: None,
        bounds: Rc::new(Cell::new(None)),
        pointer: Rc::new(Cell::new(None)),
        was_hovered: false,
    });
    let now = Instant::now();
    let hovered = window.is_window_hovered();
    let (spring, shut, bounds, pointer) = st.update(cx, |s, ecx| {
        // The pointer left the window: forget where it was.
        if s.was_hovered && !hovered {
            s.pointer.set(None);
        }
        s.was_hovered = hovered;
        // The target, from the pointer's last move and where the face was last drawn.
        let (ty, tp) = match (s.bounds.get(), s.pointer.get()) {
            (Some(b), Some(mouse)) if !still => {
                let c = b.center();
                target(f32::from(mouse.x - c.x), f32::from(mouse.y - c.y))
            }
            // Out of the window, or in a call: back to facing you.
            _ => (0., 0.),
        };
        (s.spring.ty, s.spring.tp) = (ty, tp);
        let dt = now.saturating_duration_since(s.last).as_secs_f32();
        s.last = now;
        if still || reduced {
            s.spring.jump();
        } else if s.spring.moving() {
            s.spring.step(if dt > 0. { dt } else { 0.016 });
        }
        let shut = if still || reduced {
            s.wake = None;
            false
        } else {
            let (shut, next) = motion::blink(now.saturating_duration_since(s.since));
            if s.wake.as_ref().is_none_or(|w| now >= w.1) {
                let task = window.spawn(ecx, async move |cx| {
                    cx.background_executor().timer(next).await;
                    let _ = cx.update(|window, _| window.refresh());
                });
                s.wake = Some((task, now + next));
            }
            shut
        };
        (s.spring, shut, s.bounds.clone(), s.pointer.clone())
    });
    if spring.moving() {
        window.request_animation_frame();
    }
    let t = tokens(cx).clone();
    let p = pose(spring.yaw, spring.pitch);
    let listen = !still;
    let sel = format!(
        "face-{}{}",
        if shut { "shut" } else { "open" },
        if still { "-still" } else { "" }
    );
    div()
        .debug_selector(move || sel)
        .flex_none()
        .size(px(size_px))
        .relative()
        // The left eye's centre, an empty 1 px box that tests find.
        .child(
            div()
                .debug_selector(|| "face-eye".into())
                .absolute()
                .left(px(p.eyes[0].cx * size_px / 76.))
                .top(px(p.eyes[0].cy * size_px / 76.))
                .size(px(1.)),
        )
        .child(
            canvas(
                move |b, _, _| bounds.set(Some(b)),
                move |b, _, window, _| {
                    paint(&t, &p, shut, b, window);
                    if listen {
                        // A pointer move that changes the target draws a frame; the spring asks for the rest.
                        let at = (spring.ty, spring.tp);
                        window.on_mouse_event(move |e: &MouseMoveEvent, _, window, _| {
                            pointer.set(Some(e.position));
                            let c = b.center();
                            let to = target(
                                f32::from(e.position.x - c.x),
                                f32::from(e.position.y - c.y),
                            );
                            if (to.0 - at.0).abs() + (to.1 - at.1).abs() > 1e-3 {
                                window.refresh();
                            }
                        });
                    }
                },
            )
            .size_full(),
        )
}

/// Paints `p` into `b` (the 76 x 76 box scaled to it).
fn paint(t: &Tokens, p: &Pose, shut: bool, b: Bounds<Pixels>, window: &mut Window) {
    let k = f32::from(b.size.width) / 76.;
    let at = |x: f32, y: f32| -> Point<Pixels> { b.origin + point(px(x * k), px(y * k)) };
    let oval = |cx: f32, cy: f32, rx: f32, ry: f32| Bounds {
        origin: at(cx - rx, cy - ry),
        size: size(px(2. * rx * k), px(2. * ry * k)),
    };
    let round = |rx: f32, ry: f32| Corners::all(px(rx.min(ry) * k));
    let quad = |bounds, radii, bg: gpui::Background| {
        gpui::quad(
            bounds,
            radii,
            bg,
            px(0.),
            gpui::transparent_black(),
            gpui::BorderStyle::default(),
        )
    };
    // The halo.
    window.paint_quad(quad(
        oval(p.halo.0, p.halo.1, 30., 30.),
        round(30., 30.),
        t.face_halo().into(),
    ));
    // The head: --face-hi at the highlight to --face-lo across from it. CSS angles: 0 is up, 90 is right.
    let (dx, dy) = (0.5 - p.hi.0, 0.5 - p.hi.1);
    let angle = dx.atan2(-dy).to_degrees();
    window.paint_quad(quad(
        oval(p.head.0, p.head.1, R, R),
        round(R, R),
        gpui::linear_gradient(
            angle,
            gpui::linear_color_stop(t.face_hi, 0.),
            gpui::linear_color_stop(t.face_lo, 1.),
        ),
    ));
    let ink: Hsla = t.face_ink.into();
    for e in p.eyes.iter().filter(|e| e.shown) {
        let ry = if shut { e.ry * 0.1 } else { e.ry };
        window.paint_quad(quad(
            oval(e.cx, e.cy, e.rx, ry),
            round(e.rx, ry),
            ink.into(),
        ));
    }
    let [a, c, z] = p.mouth;
    let mut path = PathBuilder::stroke(px(2.6 * k));
    path.move_to(at(a.0, a.1));
    path.curve_to(at(z.0, z.1), at(c.0, c.1));
    if let Ok(path) = path.build() {
        window.paint_path(path, ink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_rest_it_faces_you_as_drawn() {
        let p = pose(0., 0.);
        for (e, (x, y)) in p.eyes.iter().zip(EYES) {
            assert!((e.cx - x).abs() < 1e-4 && (e.cy - y).abs() < 1e-4, "{e:?}");
            // The web's foreshortening already applies at rest: z of an eye is about 0.93, not 1.
            let z = on_sphere(x, y).z;
            assert!((e.rx - EYE_RX * (0.55 + 0.45 * z)).abs() < 1e-4, "{e:?}");
            assert!((e.ry - EYE_RY).abs() < 1e-4);
            assert!(e.shown);
        }
        for (m, want) in p.mouth.iter().zip(MOUTH) {
            assert!((m.0 - want.0).abs() < 1e-4 && (m.1 - want.1).abs() < 1e-4);
        }
        assert_eq!((p.head, p.halo), ((38., 38.), (38., 40.)));
        assert!((p.hi.0 - 0.4).abs() < 1e-6 && (p.hi.1 - 0.35).abs() < 1e-6);
    }

    #[test]
    fn a_pointer_far_right_turns_it_right() {
        let (ty, tp) = target(5000., 0.);
        assert!((ty - MAX_YAW).abs() < 1e-4 && tp == 0.);
        let (ty, _) = target(180., 0.);
        assert!((ty / MAX_YAW - 0.7616).abs() < 1e-3, "tanh(1)");
        let (r, c) = (pose(MAX_YAW, 0.), pose(0., 0.));
        for (a, b) in r.eyes.iter().zip(c.eyes) {
            assert!(a.cx > b.cx + 5., "the eyes move right: {a:?} {b:?}");
        }
        assert!(r.eyes[1].rx < c.eyes[1].rx, "the far eye narrows");
        assert!(r.mouth[1].0 > c.mouth[1].0);
        assert!(r.head.0 > 38. && r.halo.0 < 38. && r.hi.0 > 0.4);
        // Down: pitch positive, the eyes go down.
        let (_, tp) = target(0., 5000.);
        assert!((tp - MAX_PITCH).abs() < 1e-4);
        assert!(pose(0., MAX_PITCH).eyes[0].cy > c.eyes[0].cy);
    }

    #[test]
    fn the_spring_settles_without_overshoot() {
        let mut s = Spring {
            ty: MAX_YAW,
            tp: -MAX_PITCH,
            ..Spring::default()
        };
        let mut frames = 0;
        while s.step(1. / 60.) {
            assert!(s.yaw <= MAX_YAW + 1e-4, "no overshoot: {}", s.yaw);
            assert!(s.pitch >= -MAX_PITCH - 1e-4, "no overshoot: {}", s.pitch);
            frames += 1;
            assert!(frames < 600, "it settles");
        }
        assert!((s.yaw - MAX_YAW).abs() < 1e-3 && !s.moving());
        // A long gap is one 50 ms step, not a jump.
        let mut j = Spring {
            ty: MAX_YAW,
            ..Spring::default()
        };
        j.step(5.);
        assert!(j.yaw < MAX_YAW / 2.);
        j.jump();
        assert_eq!((j.yaw, j.vy), (MAX_YAW, 0.), "reduced motion jumps");
    }
}
