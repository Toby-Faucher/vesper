//! Pictures kept on disk between runs (`media.rs`), against a real server: the second run has its profile pictures
//! before the server answers, and its inline pictures without asking the server.
#![cfg(unix)] // the server crates use Unix file permissions; Windows CI runs the unit tests

mod common;

use std::sync::Arc;
use std::time::Instant;

use common::{Client, Server};
use vesper_desktop::net::{Cmd, Event, Png};
use vesper_desktop::store::MemStore;

#[tokio::test(flavor = "multi_thread")]
async fn a_second_run_has_its_pictures_from_the_disk() {
    let s = Server::start().await;
    s.signup("ann", true).await;
    let media = tempfile::tempdir().unwrap();
    let store = Arc::new(MemStore::default());

    // First run: ann sets a picture and posts an image; both come over the network and are kept.
    let (mut a, _) = Client::start_with_media(store.clone(), media.path().into()).await;
    a.sign_in(&s.origin, "ann").await;
    let me = a.id();
    let photo = image::RgbImage::from_fn(300, 300, |x, y| image::Rgb([x as u8, y as u8, 90]));
    let mut png = std::io::Cursor::new(vec![]);
    photo.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let square = vesper_desktop::ui::account::square_picture(png.get_ref()).unwrap();
    a.run(vec![Cmd::PutAvatar(Png(square))]);
    a.until("my picture", |m| m.state.users[&me].avatar.is_some())
        .await;
    let version = a.model.state.users[&me].avatar.clone().unwrap();
    let t = Instant::now();
    a.run(vec![Cmd::FetchAvatar {
        user_id: me.clone(),
        version: version.clone(),
    }]);
    let (at, got) = a
        .event("the picture", |ev| match ev {
            Event::Avatar { picture, .. } => Some(picture.is_some()),
            _ => None,
        })
        .await;
    assert!(got);
    eprintln!("first run: picture over the network in {:?}", at - t);

    let g = a.room("general");
    let dir = tempfile::tempdir().unwrap();
    let pic = dir.path().join("pic.png");
    image::RgbaImage::from_pixel(800, 400, image::Rgba([0, 128, 255, 255]))
        .save(&pic)
        .unwrap();
    let size = std::fs::metadata(&pic).unwrap().len();
    let cmds = a.model.attach(vec![(pic, size)]);
    a.run(cmds);
    a.until("uploaded", |m| !m.tray.done(g).is_empty()).await;
    let cmds = a.model.send("a picture");
    a.run(cmds);
    a.until("sent", |m| {
        m.chat.rooms[&g]
            .messages
            .iter()
            .any(|x| x.body == "a picture" && !x.attachments.is_empty())
    })
    .await;
    let id = a.model.chat.rooms[&g]
        .messages
        .iter()
        .find(|x| x.body == "a picture")
        .unwrap()
        .attachments[0]
        .id
        .clone();
    let t = Instant::now();
    a.run(vec![Cmd::FetchImage(id.clone())]);
    let (at, got) = a
        .event("the image", |ev| match ev {
            Event::Image { picture, .. } => Some(picture.is_some()),
            _ => None,
        })
        .await;
    assert!(got);
    eprintln!("first run: image over the network in {:?}", at - t);
    drop(a);

    // The server loses the file: only the kept copy can answer now.
    let file = vesper_server::uploads::upload_path(&s.state.cfg.data_dir, &id).unwrap();
    std::fs::remove_file(&file).unwrap();

    // Second run, same session and cache: the picture is read from the disk while the session is checked, before
    // the hello, and nothing asks the server for it.
    let t = Instant::now();
    let (mut b, seen) = Client::start_with_media(store.clone(), media.path().into()).await;
    let at = |what: &str| {
        seen.iter()
            .find(|(_, e)| e.starts_with(what))
            .map(|(at, _)| *at)
            .unwrap_or_else(|| panic!("no {what} in {seen:?}"))
    };
    let hello = at("Server");
    let (avatar_at, signed_in_at) = (at("Avatar"), at("SignedIn"));
    eprintln!(
        "second run: kept picture at {:?}, signed in at {:?}, first server message at {:?}",
        avatar_at - t,
        signed_in_at - t,
        hello - t
    );
    assert!(avatar_at < hello, "the picture is there before the users");

    let t = Instant::now();
    b.run(vec![Cmd::FetchImage(id.clone())]);
    let (at, got) = b
        .event("the kept image", |ev| match ev {
            Event::Image { picture, .. } => Some(picture.is_some()),
            _ => None,
        })
        .await;
    assert!(got, "from the disk: the server no longer has it");
    eprintln!("second run: image from the disk in {:?}", at - t);

    // Signing out forgets this server's pictures.
    let cmds = b.model.sign_out();
    b.run(cmds);
    b.event("signed out", |ev| {
        matches!(ev, Event::SignedOut { .. }).then_some(())
    })
    .await;
    let left: Vec<_> = std::fs::read_dir(media.path()).unwrap().flatten().collect();
    assert!(left.is_empty(), "nothing kept after sign out: {left:?}");
}
