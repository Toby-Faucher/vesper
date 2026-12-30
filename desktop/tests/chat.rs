//! Chat against a real `vesper-server`: edits, deletes, reactions, replies, mentions, typing and files, each seen live
//! by a second client. No window: the clients drive `Model` and the network thread, as the views do.
#![cfg(unix)] // the server crates use Unix file permissions; Windows CI runs the unit tests

mod common;

use std::assert_matches;
use std::time::{Duration, Instant};

use common::{Client, two};
use vesper_desktop::files::Picture;
use vesper_desktop::model::EMOJIS;
use vesper_desktop::net::{Cmd, Event};
use vesper_desktop::state::merge_latest;
use vesper_protocol::{AttachmentKind, Message, MessagePage, ServerMsg};

fn find<'a>(c: &'a Client, room: i64, body: &str) -> Option<&'a Message> {
    c.model
        .chat
        .rooms
        .get(&room)?
        .messages
        .iter()
        .find(|m| m.body == body)
}

fn by_id(c: &Client, room: i64, id: i64) -> Message {
    c.model.chat.rooms[&room]
        .messages
        .iter()
        .find(|m| m.id == id)
        .cloned()
        .unwrap()
}

async fn send(c: &mut Client, body: &str) {
    let cmds = c.model.send(body);
    c.run(cmds);
}

/// Pumps `c` until `pick` takes an event the model does not keep (a picture, a download).
async fn event<T>(c: &mut Client, what: &str, mut pick: impl FnMut(&Event) -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let mut got = None;
        c.pump_with(|ev| {
            if got.is_none() {
                got = pick(ev);
            }
            vec![]
        });
        if let Some(v) = got {
            return v;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn edit_delete_and_reactions_are_seen_live() {
    let (_s, mut a, mut b) = two().await;
    let g = a.room("general");
    send(&mut a, "first").await;
    b.until("the message", |m| {
        m.chat
            .rooms
            .get(&g)
            .is_some_and(|l| l.messages.iter().any(|x| x.body == "first"))
    })
    .await;
    let id = find(&b, g, "first").unwrap().id;

    // Ann edits; Bob sees the new text marked edited.
    a.until("her own copy", |m| {
        m.chat.rooms[&g].messages.iter().any(|x| x.id == id)
    })
    .await;
    assert_eq!(a.model.edit_last().map(|e| e.0), Some(id));
    let cmds = a.model.save_edit("first, edited");
    a.run(cmds);
    a.until("the edit closes", |m| m.editing.is_none()).await;
    b.until("the edit", |m| {
        m.chat.rooms[&g]
            .messages
            .iter()
            .any(|x| x.body == "first, edited")
    })
    .await;
    assert!(by_id(&b, g, id).edited_at.is_some());

    // Bob reacts; Ann sees who. Bob takes it off again.
    let cmds = b.model.react(id, EMOJIS[0]);
    b.run(cmds);
    let bob = b.id();
    a.until("the reaction", |m| {
        m.chat.rooms[&g].messages.iter().any(|x| {
            x.id == id
                && x.reactions
                    .iter()
                    .any(|r| r.emoji == EMOJIS[0] && r.user_ids == [bob.clone()])
        })
    })
    .await;
    b.until("his own copy", |m| {
        m.chat.rooms[&g]
            .messages
            .iter()
            .any(|x| x.id == id && !x.reactions.is_empty())
    })
    .await;
    let cmds = b.model.react(id, EMOJIS[0]);
    b.run(cmds);
    a.until("the reaction goes", |m| {
        m.chat.rooms[&g]
            .messages
            .iter()
            .any(|x| x.id == id && x.reactions.is_empty())
    })
    .await;

    // Bob is a member: the app offers no delete of Ann's message, and the server refuses one sent anyway.
    assert!(b.model.delete(id, true).is_empty());
    b.run(vec![Cmd::Delete(id)]);
    b.until("the refusal", |m| !m.error.is_empty()).await;
    assert_eq!(b.model.error, "You are not allowed to do that.");

    // Ann deletes her own, after the confirm.
    assert!(a.model.delete(id, false).is_empty());
    let cmds = a.model.delete(id, true);
    a.run(cmds);
    b.until("the delete", |m| {
        m.chat.rooms[&g]
            .messages
            .iter()
            .any(|x| x.id == id && x.deleted)
    })
    .await;
    assert_eq!(by_id(&b, g, id).body, "");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reply_round_trip_and_a_mention_counted() {
    let (_s, mut a, mut b) = two().await;
    let g = a.room("general");
    send(&mut a, "question **bold**").await;
    b.until("the question", |m| {
        m.chat.rooms.get(&g).is_some_and(|l| !l.messages.is_empty())
    })
    .await;
    let q = find(&b, g, "question **bold**").unwrap().id;
    b.model.reply(q);
    send(&mut b, "answer").await;
    b.until("the reply bar closes", |m| m.reply_to.is_none())
        .await;
    a.until("the reply", |m| {
        m.chat.rooms[&g].messages.iter().any(|x| x.body == "answer")
    })
    .await;
    let r = find(&a, g, "answer").unwrap().reply_to.clone().unwrap();
    assert_eq!(
        (r.id, r.author_id, r.excerpt.as_str()),
        (q, a.id(), "question **bold**")
    );
    assert!(
        a.model.jump_to(r.id),
        "the quoted message is loaded: a click jumps to it"
    );

    // A mention of Ann in a room she is not looking at counts as an unread mention.
    let cmds = a.model.open_room(a.room("hangout"));
    a.run(cmds);
    send(&mut b, "@ann look").await;
    a.until("the mention", |m| {
        m.state.unread.get(&g).is_some_and(|u| u.mentions == 1)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn typing_is_seen_by_the_other_client() {
    let (_s, mut a, mut b) = two().await;
    let g = a.room("general");
    let cmds = a.model.typed("h", Instant::now());
    assert_eq!(cmds.len(), 1);
    a.run(cmds);
    assert!(a.model.typed("he", Instant::now()).is_empty(), "throttled");
    b.until("ann is typing", |m| m.typers(g, Instant::now()) == ["ann"])
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn files_upload_attach_and_download_with_the_cookie() {
    let (s, mut a, mut b) = two().await;
    let g = a.room("general");
    let dir = tempfile::tempdir().unwrap();

    // A small text file, sent with no text: the body is empty, the kind is file.
    let notes = dir.path().join("notes.txt");
    std::fs::write(&notes, "hello file").unwrap();
    let cmds = a.model.attach(vec![(notes.clone(), 10)]);
    a.run(cmds);
    a.until("uploaded", |m| !m.tray.done(g).is_empty()).await;
    send(&mut a, "").await;
    a.until("the tray empties", |m| m.tray.items.is_empty())
        .await;
    b.until("the file", |m| {
        m.chat.rooms[&g]
            .messages
            .iter()
            .any(|x| !x.attachments.is_empty())
    })
    .await;
    let m = b.model.chat.rooms[&g]
        .messages
        .iter()
        .find(|x| !x.attachments.is_empty())
        .unwrap();
    assert!(m.body.is_empty());
    let f = m.attachments[0].clone();
    assert_eq!(
        (f.name.as_str(), f.kind, f.size),
        ("notes.txt", AttachmentKind::File, 10)
    );

    // Bob saves it.
    let to = dir.path().join("saved").join("notes.txt");
    b.run(vec![Cmd::Download {
        id: f.id.clone(),
        to: to.clone(),
        open: false,
    }]);
    b.until("saved", |m| m.saved.is_some()).await;
    assert_eq!(std::fs::read_to_string(&to).unwrap(), "hello file");

    // A sound: the server finds audio/wav in its first bytes; Open downloads it under the extension of that type
    // (what the system player is picked by), then hands it over.
    let wav = dir.path().join("clip.bin");
    let mut bytes = b"RIFF\x24\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data\0\0\0\0".to_vec();
    bytes.resize(64, 0);
    std::fs::write(&wav, &bytes).unwrap();
    let cmds = a.model.attach(vec![(wav, 64)]);
    a.run(cmds);
    a.until("uploaded", |m| !m.tray.done(g).is_empty()).await;
    send(&mut a, "a sound").await;
    b.until("the sound", |m| {
        m.chat.rooms[&g]
            .messages
            .iter()
            .any(|x| x.body == "a sound")
    })
    .await;
    let snd = find(&b, g, "a sound").unwrap().attachments[0].clone();
    assert_eq!(
        (snd.kind, snd.mime.as_str()),
        (AttachmentKind::Audio, "audio/wav")
    );
    let ext = vesper_desktop::files::media_ext(&snd.mime).unwrap();
    let to = dir.path().join("open").join(format!("{}.{ext}", snd.id));
    b.run(vec![Cmd::Download {
        id: snd.id.clone(),
        to: to.clone(),
        open: true,
    }]);
    let path = event(&mut b, "the sound to open", |ev| match ev {
        Event::Downloaded { path, open: true } => Some(path.clone()),
        _ => None,
    })
    .await;
    assert_eq!(path, to);
    assert_eq!(std::fs::read(&to).unwrap(), bytes);
    assert!(path.extension().is_some_and(|e| e == "wav"));

    // An image: the server sees a png, Bob's client fetches it with his cookie and decodes it small.
    let pic = dir.path().join("pic.png");
    image::RgbaImage::from_pixel(800, 400, image::Rgba([0, 128, 255, 255]))
        .save(&pic)
        .unwrap();
    let size = std::fs::metadata(&pic).unwrap().len();
    let cmds = a.model.attach(vec![(pic, size)]);
    a.run(cmds);
    a.until("uploaded", |m| !m.tray.done(g).is_empty()).await;
    send(&mut a, "a picture").await;
    b.until("the image", |m| {
        m.chat.rooms[&g]
            .messages
            .iter()
            .any(|x| x.body == "a picture")
    })
    .await;
    let img = find(&b, g, "a picture").unwrap().attachments[0].clone();
    assert_eq!(
        (img.kind, img.mime.as_str()),
        (AttachmentKind::Image, "image/png")
    );
    b.run(vec![Cmd::FetchImage(img.id.clone())]);
    let p: Picture = event(&mut b, "the picture", |ev| match ev {
        Event::Image { id, picture } if *id == img.id => Some(picture.clone().expect("it decodes")),
        _ => None,
    })
    .await;
    assert_eq!((p.width, p.height), (720, 360));
    assert_eq!(&p.bgra[..4], [255, 128, 0, 255], "BGRA");

    // Without the cookie the same route is refused.
    let res = s
        .http()
        .get(format!("{}/api/uploads/{}", s.origin, img.id))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_upload_leaves_the_tray_and_too_large_is_refused_before_sending() {
    let (_s, mut a, _b) = two().await;
    let dir = tempfile::tempdir().unwrap();
    let big = dir.path().join("big.bin");
    std::fs::write(&big, vec![0u8; 4 << 20]).unwrap();
    let cmds = a.model.attach(vec![(big.clone(), 4 << 20)]);
    a.run(cmds);
    let key = a.model.tray.items[0].key;
    let cmds = a.model.remove_upload(key);
    assert_matches!(cmds.as_slice(), [Cmd::CancelUpload(k)] if *k == key);
    a.run(cmds);
    assert!(a.model.tray.items.is_empty());

    a.model.state.me.as_mut().unwrap().upload_max = 1 << 20;
    assert!(a.model.attach(vec![(big, 4 << 20)]).is_empty());
    assert_eq!(a.model.tray.items[0].error, "Files can be up to 1 MB.");
}

/// Custom emoji (feature `custom_emoji`) against a real server: Ann adds one, Bob gets the list live and its picture,
/// and a `:name:` reaction reaches him.
#[tokio::test(flavor = "multi_thread")]
async fn a_custom_emoji_is_added_seen_and_used_as_a_reaction() {
    use vesper_desktop::model::EMOJI_LIST;
    use vesper_desktop::net::{Json, Png};
    let (_s, mut a, mut b) = two().await;
    assert!(
        b.model.features.has(vesper_protocol::Feature::CustomEmoji),
        "a 3.0 server gives this app the feature"
    );
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_pixel(64, 64, image::Rgba([200, 120, 40, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    a.run(vec![Cmd::PutEmoji {
        name: "sambruh".into(),
        picture: Png(png.into_inner()),
    }]);
    let (_, added) = a
        .event("the add", |ev| match ev {
            Event::Http { tag, result } if tag == "admin:emoji-add" => Some(result.is_ok()),
            _ => None,
        })
        .await;
    assert!(added, "the server took it");
    b.until("emoji_changed", |m| m.find_emoji("sambruh").is_some())
        .await;
    let version = b.model.find_emoji("sambruh").unwrap().version.clone();

    // The list route answers the same, and the picture comes.
    b.run(vec![Cmd::Http {
        tag: EMOJI_LIST.into(),
        method: reqwest::Method::GET,
        path: "/api/emoji".into(),
        body: None,
    }]);
    b.event("the list with the new emoji", |ev| match ev {
        // The app also asked for the list at sign-in, and that answer, from before the add, may still be on its way.
        Event::Http {
            tag,
            result: Ok(Json(v)),
        } if tag == EMOJI_LIST && v["emoji"][0]["name"] == "sambruh" => Some(()),
        _ => None,
    })
    .await;
    b.run(vec![Cmd::FetchEmoji {
        name: "sambruh".into(),
        version,
    }]);
    let (_, size) = b
        .event("the picture", |ev| match ev {
            Event::EmojiPicture { picture, .. } => {
                Some(picture.as_ref().map(|p| (p.width, p.height)))
            }
            _ => None,
        })
        .await;
    assert_eq!(size, Some((64, 64)));

    // Ann's message and her :sambruh: reaction reach Bob.
    let g = a.room("general");
    send(&mut a, "count me in :sambruh:").await;
    a.until("her message", |m| {
        m.chat.rooms[&g]
            .messages
            .iter()
            .any(|x| x.body == "count me in :sambruh:")
    })
    .await;
    let id = find(&a, g, "count me in :sambruh:").unwrap().id;
    let cmds = a.model.react(id, ":sambruh:");
    a.run(cmds);
    b.until("the reaction", |m| {
        m.chat.rooms.get(&g).is_some_and(|l| {
            l.messages
                .iter()
                .any(|x| x.id == id && x.reactions.iter().any(|r| r.emoji == ":sambruh:"))
        })
    })
    .await;
}

/// Polls (feature `polls`) against a real server: Ann posts one, Bob votes, changes his vote and takes it back, and
/// Ann's copy follows each.
#[tokio::test(flavor = "multi_thread")]
async fn a_poll_is_made_voted_changed_and_taken_back() {
    let (_s, mut a, mut b) = two().await;
    assert!(b.model.polls(), "a 3.0 server gives this app polls");
    let g = a.room("general");
    a.model.show_new_poll(true);
    let options = ["Co-op".to_string(), "Racing".to_string()];
    let cmds = a.model.post_poll("Which game tonight?", &options);
    a.run(cmds);
    a.until("the poll is posted", |m| m.new_poll.is_none())
        .await;
    let poll_of = |c: &Client, id: i64| by_id(c, g, id).poll.expect("a poll");
    let id = a.model.chat.rooms[&g]
        .messages
        .iter()
        .find(|m| m.poll.is_some())
        .expect("the poll")
        .id;
    b.until("Bob sees the poll", |m| {
        m.chat
            .rooms
            .get(&g)
            .is_some_and(|l| l.messages.iter().any(|x| x.id == id && x.poll.is_some()))
    })
    .await;
    assert_eq!(poll_of(&b, id).question, "Which game tonight?");
    let bob = b.id();
    let voters = |c: &Client, i: usize| poll_of(c, id).options[i].voters.clone();

    // Bob votes Co-op; Ann's copy follows.
    let cmds = b.model.vote(id, 0);
    b.run(cmds);
    a.until("Bob's vote", |m| {
        m.chat.rooms[&g].messages.iter().any(|x| {
            x.id == id
                && x.poll
                    .as_ref()
                    .is_some_and(|p| p.options[0].voters == [bob.clone()])
        })
    })
    .await;
    // He changes to Racing.
    b.until("his own vote back", |m| {
        m.chat.rooms[&g].messages.iter().any(|x| {
            x.id == id
                && x.poll
                    .as_ref()
                    .is_some_and(|p| !p.options[0].voters.is_empty())
        })
    })
    .await;
    let cmds = b.model.vote(id, 1);
    b.run(cmds);
    a.until("the change", |m| {
        m.chat.rooms[&g].messages.iter().any(|x| {
            x.id == id
                && x.poll.as_ref().is_some_and(|p| {
                    p.options[0].voters.is_empty() && p.options[1].voters.len() == 1
                })
        })
    })
    .await;
    // He takes it back.
    b.until("his change back", |m| {
        m.chat.rooms[&g].messages.iter().any(|x| {
            x.id == id
                && x.poll
                    .as_ref()
                    .is_some_and(|p| p.options[1].voters.len() == 1)
        })
    })
    .await;
    let cmds = b.model.vote(id, 1);
    b.run(cmds);
    a.until("no votes", |m| {
        m.chat.rooms[&g].messages.iter().any(|x| {
            x.id == id
                && x.poll
                    .as_ref()
                    .is_some_and(|p| p.options.iter().all(|o| o.voters.is_empty()))
        })
    })
    .await;
    assert!(voters(&a, 1).is_empty());
}

/// A vote must not be undone by what was on its way before it: a history page fetched before the vote, an earlier
/// vote's event arriving late, or one arriving after the poll is deleted.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_page_or_vote_event_does_not_undo_a_newer_one() {
    let (_s, mut a, mut b) = two().await;
    let g = a.room("general");
    a.model.show_new_poll(true);
    let options = ["Co-op".to_string(), "Racing".to_string()];
    let cmds = a.model.post_poll("Which game tonight?", &options);
    a.run(cmds);
    a.until("the poll is posted", |m| m.new_poll.is_none())
        .await;
    let id = find(&a, g, "Which game tonight?").expect("the poll").id;
    b.until("Bob sees the poll", |m| {
        m.chat
            .rooms
            .get(&g)
            .is_some_and(|l| l.messages.iter().any(|x| x.id == id))
    })
    .await;
    let votes = |c: &Client| {
        let poll = by_id(c, g, id).poll.expect("a poll");
        poll.options
            .iter()
            .map(|o| o.voters.len())
            .collect::<Vec<_>>()
    };

    // Ann's history page as the server would have sent it before the votes.
    let page = MessagePage {
        messages: a.model.chat.rooms[&g].messages.clone(),
        more_before: false,
        more_after: false,
    };
    let mut events = vec![];
    for option in [0, 1] {
        let cmds = b.model.vote(id, option);
        b.run(cmds);
        let (_, event) = a
            .event("the vote", |ev| match ev {
                Event::Server(m)
                    if matches!(
                        **m,
                        ServerMsg::PollUpdated { .. } | ServerMsg::MessageUpdated { .. }
                    ) =>
                {
                    Some(m.clone())
                }
                _ => None,
            })
            .await;
        events.push(event);
        b.until("his own answer", |m| {
            m.chat.rooms[&g].messages.iter().any(|x| {
                x.id == id
                    && x.poll
                        .as_ref()
                        .is_some_and(|p| !p.options[option].voters.is_empty())
            })
        })
        .await;
    }
    assert_eq!(votes(&a), [0, 1]);

    // It lands now, merged as `Model` merges any newest page.
    let log = merge_latest(a.model.chat.rooms.get(&g), &page);
    a.model.chat.rooms.insert(g, log);
    assert_eq!(votes(&a), [0, 1], "a page from before the votes");
    a.model.apply(Event::Server(events[0].clone()));
    assert_eq!(
        votes(&a),
        [0, 1],
        "the first vote's event, after the second"
    );

    let cmds = a.model.delete(id, true);
    a.run(cmds);
    a.until("deleted", |m| {
        m.chat.rooms[&g]
            .messages
            .iter()
            .any(|x| x.id == id && x.deleted)
    })
    .await;
    a.model.apply(Event::Server(events[1].clone()));
    let held = by_id(&a, g, id);
    assert!(held.deleted && held.poll.is_none(), "{held:?}");
}
