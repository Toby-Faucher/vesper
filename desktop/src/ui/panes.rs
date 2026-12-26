//! The window's two views. A view that is told to redraw redraws whole, and the messages are most of the cost of a
//! frame, so they have a view of their own that keeps its last picture until something in it changes:
//!
//! ```text
//! Vesper             the state; `cx.notify()` on it redraws everything
//! └ Frame            draws the window: a hover, an animation or `notify_frame` here leaves the messages as they are
//!   └ Messages       the list of messages, drawn again when Vesper or something in a row says so
//! ```
//!
//! While `Vesper::draw` and `message_row` run, the current view is the pane they are drawn in, so
//! `window.request_animation_frame()` and gpui's hover redraw that pane. What moves the messages from outside their
//! rows asks with [`Vesper::next_frame`]. A text field in a row (the edit box, the reaction picker's search) is a view in
//! Messages, and gpui draws a view's parents with it.

use gpui::{
    AnyElement, AnyView, AppContext, Context, Entity, IntoElement, Render, StyleRefinement, Styled,
    WeakEntity, Window, div, list,
};

use super::Vesper;
use super::select::{self, Selection};

/// Draws the whole window for [`Vesper`].
pub struct Frame(WeakEntity<Vesper>);

/// Draws the open room's messages for [`Vesper`].
pub struct Messages(WeakEntity<Vesper>);

pub(super) fn new(cx: &mut Context<Vesper>) -> (Entity<Frame>, Entity<Messages>) {
    let (this, vesper) = (cx.weak_entity(), cx.entity());
    let frame = cx.new(|_| Frame(this.clone()));
    let messages = cx.new(|cx| {
        cx.observe(&vesper, |_, _, cx| cx.notify()).detach();
        Messages(this)
    });
    (frame, messages)
}

impl Render for Frame {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0
            .update(cx, |v, cx| v.draw(window, cx))
            .unwrap_or_else(|_| div().into_any_element())
    }
}

impl Render for Messages {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        Selection::new_frame(&[select::CHAT], cx);
        let rows = self.0.update(cx, |v, _| {
            v.tl.row_pops.new_frame();
            #[cfg(test)]
            {
                v.tl.list_draws += 1;
            }
            v.list.clone()
        });
        let Ok(rows) = rows else {
            return div().into_any_element();
        };
        let vesper = self.0.clone();
        list(rows, move |ix, window, cx| {
            vesper
                .update(cx, |v, cx| v.message_row(ix, window, cx))
                .unwrap_or_else(|_| div().into_any_element())
        })
        .size_full()
        .into_any_element()
    }
}

impl Vesper {
    /// The list of messages: its last picture when nothing in it changed. `solid` is false while the list fades: the
    /// picture has the opacity it was drawn with.
    pub(super) fn message_list(&mut self, solid: bool, window: &mut Window) -> AnyElement {
        self.tl.shown = true;
        // Changed since the last frame with no word to the view (`sync_list`).
        if self.tl.changed || !solid {
            window.redraw_view(self.messages.entity_id());
        }
        AnyView::from(self.messages.clone())
            .cached(StyleRefinement::default().flex_1().min_h_0())
            .into_any_element()
    }

    /// Redraws the window around the messages.
    pub(super) fn notify_frame(&self, cx: &mut Context<Self>) {
        self.frame.update(cx, |_, cx| cx.notify());
    }

    /// Draws the next frame with the messages: something moves them.
    pub(super) fn next_frame(&self, window: &Window, cx: &Context<Self>) {
        let this = cx.entity_id();
        window.on_next_frame(move |_, cx| cx.notify(this));
    }
}
