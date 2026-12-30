//! The TV's line, above the call tray: what is on, who has the remote, and the votes (`crate::tv`).

use std::time::Instant;

use gpui::prelude::FluentBuilder;
use gpui::{Context, Div, InteractiveElement, IntoElement, ParentElement, Styled, Window, div, px};
use vesper_protocol::{ClientMsg, TvKind};

use super::Vesper;
use super::c::{self, Button, StatusKind};
use super::theme::{TEXT_SM, TEXT_XS, TextStepExt, tokens};
use crate::model::Phase;
use crate::tv;

/// Suggestions shown; the browser has them all.
const ROWS: usize = 4;

impl Vesper {
    pub(super) fn render_tv(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let m = &self.model;
        if m.call.phase != Phase::Joined {
            return None;
        }
        let room = m.call.room?;
        let now = Instant::now();
        let (tv, since) = m.tv.of(Some(room), now)?;
        let (tv, notice) = (tv.clone(), m.tv.notice(now).map(str::to_string));
        let me = m.state.my_id().to_string();
        let mine = tv.holder.as_deref() == Some(me.as_str());
        let name = |id: &str| {
            let u = m.state.users.get(id);
            u.map_or("someone who left".to_string(), |u| u.display_name.clone())
        };
        let remote = match &tv.holder {
            Some(_) if mine => "You have the remote".to_string(),
            Some(id) => format!("{} has the remote", name(id)),
            None => "Nobody has the remote".to_string(),
        };
        let browser = format!("{}/r/{room}", m.server);
        // The seconds of a count in are to be seen as they go; the call's timer draws once a second for the rest.
        if tv::count_in(&tv.clock, since).is_some() {
            window.request_animation_frame();
        }
        let t = tokens(cx).clone();
        let text = |id: &'static str, s: String| {
            div()
                .debug_selector(move || id.into())
                .text_step(TEXT_XS)
                .text_color(t.fg_2)
                .child(s)
        };
        let act =
            |label: &'static str, id: &'static str, msg: ClientMsg, cx: &mut Context<Self>| {
                div().debug_selector(move || id.into()).child(
                    Button::new(id, label)
                        .small()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.act(|m| m.tv_send(msg.clone()), cx);
                        })),
                )
            };
        let title = tv
            .now
            .as_ref()
            .map_or("Nothing is on".into(), |i| i.title.clone());
        let clock = tv
            .now
            .as_ref()
            .and_then(|i| tv::clock_text(i, &tv.clock, since));
        let has_clock = clock.is_some();
        let link = tv.now.as_ref().and_then(tv::link).map(str::to_string);
        let open = |id: &'static str, label: &'static str, url: String, cx: &mut Context<Self>| {
            div().debug_selector(move || id.into()).child(
                Button::new(id, label)
                    .small()
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
            )
        };
        let head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(text("tv-label", "Vesper TV".into()).text_color(t.fg_3))
            .child(
                div()
                    .debug_selector(|| "tv-now".into())
                    .min_w_0()
                    .max_w(px(360.))
                    .truncate()
                    .text_step(TEXT_SM)
                    .text_color(t.fg)
                    .child(title),
            )
            .children(clock.map(|s| text("tv-clock", s)))
            .child(text("tv-remote", remote))
            .child(div().flex_1())
            .when(mine && has_clock, |d| {
                let label = match tv.now.as_ref().map(|i| i.kind) {
                    _ if tv.clock.playing => "Pause for everyone",
                    Some(TvKind::Countdown) => "Start 3, 2, 1",
                    _ => "Play for everyone",
                };
                d.child(div().debug_selector(|| "tv-play".into()).child(
                    Button::new("tv-play", label).small().on_click(cx.listener(
                        |this, _, _, cx| {
                            this.act(|m| m.tv_play(), cx);
                        },
                    )),
                ))
            })
            .when(mine && tv.now.is_some(), |d| {
                d.child(act("Close it", "tv-close", ClientMsg::TvClose, cx))
            })
            .when(mine, |d| {
                d.child(act("Turn off", "tv-off", ClientMsg::TvOff, cx))
            })
            .children(link.map(|url| open("tv-link", "Open its page", url, cx)))
            .child(open("tv-browser", "Open in browser", browser, cx));
        // Most votes first, then oldest first, as the web's list.
        let mut queue = tv.queue.clone();
        queue.sort_by_key(|i| (std::cmp::Reverse(i.votes.len()), i.id));
        let more = queue.len().saturating_sub(ROWS);
        let rows: Vec<_> = queue
            .into_iter()
            .take(ROWS)
            .map(|i| {
                let voted = i.votes.contains(&me);
                let (id, on) = (i.id, !voted);
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_step(TEXT_SM)
                            .text_color(t.fg)
                            .child(i.title.clone()),
                    )
                    .child(
                        text(
                            "tv-votes",
                            format!("{} of {} votes", i.votes.len(), tv.votes_needed),
                        )
                        .flex_none(),
                    )
                    .child(
                        div().debug_selector(move || format!("tv-vote-{id}")).child(
                            Button::new(
                                ("tv-vote", id as usize),
                                if voted { "Voted" } else { "Vote" },
                            )
                            .small()
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    let vote = ClientMsg::TvVote { item_id: id, on };
                                    this.act(|m| m.tv_send(vote), cx);
                                },
                            )),
                        ),
                    )
                    .into_any_element()
            })
            .collect();
        Some(
            div()
                .debug_selector(|| "tv-line".into())
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(6.))
                .px(px(16.))
                .py(px(8.))
                .border_t_1()
                .border_color(t.line_subtle)
                .child(head)
                .children(notice.map(|n| c::status(StatusKind::Error, n, cx)))
                .children(
                    tv.now
                        .as_ref()
                        .map(|i| text("tv-hint", tv::hint(i.kind).into()).text_color(t.fg_3)),
                )
                .children(rows)
                .when(more > 0, |d| {
                    d.child(
                        text("tv-more", format!("{more} more in the browser")).text_color(t.fg_3),
                    )
                }),
        )
    }
}
