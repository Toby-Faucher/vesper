use tempfile::TempDir;
use vesper_protocol::{Role, SOUND_MAX_COUNT};
use vesper_store::{Conflict, NewAccount, NewSound, Store, StoreError};

async fn open() -> (TempDir, Store, String) {
    let tmp = TempDir::new().unwrap();
    let s = Store::open(&tmp.path().join("v.db")).await.unwrap();
    let id = s
        .create_account(NewAccount {
            username: "alice",
            display_name: "Alice",
            password_phc: None,
            role: Role::Member,
        })
        .await
        .unwrap()
        .user_id;
    (tmp, s, id)
}

fn clip<'a>(name: &'a str, by: &'a str) -> NewSound<'a> {
    NewSound {
        name,
        duration_ms: 1200,
        added_by: by,
        version: "0123456789abcdef",
        audio: b"OggS-test",
    }
}

#[tokio::test]
async fn add_list_rename_delete() {
    let (_t, s, id) = open().await;
    let a = s.add_sound(clip("bruh", &id), 1).await.unwrap();
    assert_eq!(
        (a.name.as_str(), a.duration_ms, a.added_by.as_str()),
        ("bruh", 1200, id.as_str())
    );
    let b = s.add_sound(clip("nice", &id), 2).await.unwrap();
    assert!(matches!(
        s.add_sound(clip("BRUH", &id), 3).await,
        Err(StoreError::Conflict(Conflict::SoundNameTaken))
    ));
    assert_eq!(
        s.sounds()
            .await
            .unwrap()
            .iter()
            .map(|x| x.id)
            .collect::<Vec<_>>(),
        [a.id, b.id]
    );
    assert!(matches!(
        s.rename_sound(b.id, "Bruh").await,
        Err(StoreError::Conflict(Conflict::SoundNameTaken))
    ));
    assert_eq!(s.rename_sound(b.id, "gg").await.unwrap().name, "gg");
    let (audio, v) = s.sound_audio(a.id).await.unwrap();
    assert_eq!(
        (audio.as_slice(), v.as_str()),
        (&b"OggS-test"[..], "0123456789abcdef")
    );
    s.delete_sound(a.id).await.unwrap();
    assert!(matches!(
        s.delete_sound(a.id).await,
        Err(StoreError::NotFound)
    ));
    assert!(matches!(s.sound(a.id).await, Err(StoreError::NotFound)));
    assert!(matches!(
        s.sound_audio(a.id).await,
        Err(StoreError::NotFound)
    ));
    assert!(matches!(
        s.rename_sound(a.id, "x").await,
        Err(StoreError::NotFound)
    ));
}

#[tokio::test]
async fn the_board_has_a_cap() {
    let (_t, s, id) = open().await;
    for i in 0..SOUND_MAX_COUNT {
        s.add_sound(clip(&format!("clip {i}"), &id), 1)
            .await
            .unwrap();
    }
    assert!(matches!(
        s.add_sound(clip("one more", &id), 1).await,
        Err(StoreError::Conflict(Conflict::TooManySounds))
    ));
}
