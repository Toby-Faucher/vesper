//! The updater against a fake release server on 127.0.0.1: a manifest and builds signed with a key made here, then
//! the check, the download, the install and the watcher's rollback, as a release build runs them. The "builds" are
//! shell scripts in a tarball, so this runs on Unix only.
#![cfg(unix)]

use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use vesper_desktop::update::{self, Bad, Source, Watched};

type Files = Arc<Mutex<HashMap<String, Vec<u8>>>>;

/// Serves `files` by path; anything else is a 404.
async fn serve() -> (String, Files) {
    let files: Files = Arc::default();
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", l.local_addr().unwrap());
    let f = files.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let f = f.clone();
            tokio::spawn(async move {
                let mut req = Vec::new();
                let mut buf = [0u8; 1024];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => req.extend_from_slice(&buf[..n]),
                    }
                }
                let line = String::from_utf8_lossy(&req)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_string();
                let path = line
                    .split(' ')
                    .nth(1)
                    .unwrap_or("/")
                    .trim_start_matches('/')
                    .to_string();
                let body = f.lock().unwrap().get(&path).cloned();
                let (status, body) = match body {
                    Some(b) => ("200 OK", b),
                    None => ("404 Not Found", b"not found".to_vec()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes()).await;
                let _ = s.write_all(&body).await;
            });
        }
    });
    (base, files)
}

struct Key(minisign::KeyPair);

impl Key {
    fn new() -> Self {
        Key(minisign::KeyPair::generate_unencrypted_keypair().unwrap())
    }

    /// The `.pub` file's text.
    fn public(&self) -> String {
        self.0.pk.to_box().unwrap().into_string()
    }

    /// A `.minisig` file's text, as `minisign -S` writes it (prehashed).
    fn sign(&self, data: &[u8]) -> String {
        minisign::sign(
            Some(&self.0.pk),
            &self.0.sk,
            Cursor::new(data),
            Some("vesper test"),
            None,
        )
        .unwrap()
        .into_string()
    }
}

/// A tarball as the workflow makes it, with `script` as `Vesper/vesper-desktop`.
fn tarball(script: &str) -> Vec<u8> {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("Vesper")).unwrap();
    std::fs::write(d.path().join("Vesper/vesper-desktop"), script).unwrap();
    let out = d.path().join("t.tar.gz");
    let ok = std::process::Command::new("tar")
        .arg("-czf")
        .arg(&out)
        .arg("-C")
        .arg(d.path())
        .arg("Vesper")
        .status()
        .unwrap()
        .success();
    assert!(ok);
    std::fs::read(out).unwrap()
}

/// What the next writer of the named pipe `fifo` wrote (opening it waits for one).
async fn heard(fifo: &Path) -> String {
    let f = fifo.to_path_buf();
    tokio::task::spawn_blocking(move || std::fs::read_to_string(f).unwrap())
        .await
        .unwrap()
}

/// Writes an executable file.
fn exe(p: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(p, text).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

const NAME: &str = "vesper-desktop-linux-x64.tar.gz";

/// Publishes `build` as version `v` the way the release workflow does: the build, and a manifest with its size,
/// SHA-256 and signature, signed itself.
fn publish(base: &str, files: &Files, key: &Key, v: &str, build: &[u8]) {
    publish_signed(base, files, key, key, v, build);
}

/// [`publish`] with the manifest signed by `manifest_key` and the build by `build_key`.
fn publish_signed(
    base: &str,
    files: &Files,
    manifest_key: &Key,
    build_key: &Key,
    v: &str,
    build: &[u8],
) {
    let manifest = serde_json::json!({
        "version": v,
        "notes": format!("https://github.com/Toby-Faucher/vesper/releases/tag/v{v}"),
        "assets": [{
            "platform": "linux-x64",
            "name": NAME,
            "url": format!("{base}{NAME}"),
            "size": build.len(),
            "sha256": update::sha256_hex(build),
            "signature": build_key.sign(build),
        }],
    })
    .to_string();
    let mut f = files.lock().unwrap();
    f.insert(NAME.into(), build.to_vec());
    f.insert(update::MANIFEST.into(), manifest.clone().into_bytes());
    f.insert(
        format!("{}{}", update::MANIFEST, update::SIG),
        manifest_key.sign(manifest.as_bytes()).into_bytes(),
    );
}

fn source(base: &str, key: &Key) -> Source {
    sources(base, &[key])
}

/// A source that trusts every one of `keys`, as the app trusts its release key and its backup key.
fn sources(base: &str, keys: &[&Key]) -> Source {
    Source {
        base: base.into(),
        keys: keys.iter().map(|k| k.public()).collect(),
        https_only: false,
    }
}

/// A fake app: writes `marker` with its arguments, makes the watcher's ok file when it is given one and `healthy`,
/// then exits with `code`.
fn app(marker: &Path, healthy: bool, code: i32) -> String {
    let ok = if healthy {
        r#"for a in "$@"; do case "$a" in --updated-ok=*) : > "${a#--updated-ok=}";; esac; done"#
    } else {
        ""
    };
    format!(
        "#!/bin/sh\necho \"$@\" >> '{}'\n{ok}\nexit {code}\n",
        marker.display()
    )
}

#[test]
fn signatures_verify_only_with_the_right_key_and_untouched_data() {
    let (key, other) = (Key::new(), Key::new());
    let sig = key.sign(b"build");
    assert_eq!(update::verify(&[key.public()], b"build", &sig), Ok(()));
    // Just the key line (as minisign -P prints it) works too.
    let line = key.public().lines().nth(1).unwrap().to_string();
    assert_eq!(update::verify(&[line], b"build", &sig), Ok(()));
    assert_eq!(
        update::verify(&[key.public()], b"builD", &sig),
        Err(Bad::Signature),
        "tampered data"
    );
    assert_eq!(
        update::verify(&[other.public()], b"build", &sig),
        Err(Bad::Signature),
        "another key"
    );
    let mut forged = sig.clone();
    forged = forged.replace("vesper test", "vesper tesT");
    assert_eq!(
        update::verify(&[key.public()], b"build", &forged),
        Err(Bad::Signature),
        "tampered trusted comment"
    );
    assert_eq!(
        update::verify(&[key.public()], b"build", "garbage"),
        Err(Bad::Signature)
    );
    // With several keys, any one of them is enough; none of them is not.
    let third = Key::new();
    let both = [key.public(), other.public()];
    assert_eq!(update::verify(&both, b"build", &sig), Ok(()));
    assert_eq!(
        update::verify(&both, b"build", &other.sign(b"build")),
        Ok(())
    );
    assert_eq!(
        update::verify(&both, b"build", &third.sign(b"build")),
        Err(Bad::Signature),
        "an unknown key"
    );
    assert_eq!(
        update::verify(&both, b"builD", &sig),
        Err(Bad::Signature),
        "tampered data, two keys"
    );
    assert_eq!(
        update::verify(&["not a key".to_string(), key.public()], b"build", &sig),
        Ok(()),
        "an unreadable key does not hide a good one"
    );
    assert_eq!(
        update::verify(&[] as &[&str], b"build", &sig),
        Err(Bad::Signature),
        "no keys"
    );
    // The manifest is parsed only after its signature matched.
    let json = br#"{"version":"9.0.0","assets":[]}"#;
    assert_eq!(
        update::read_manifest(&[key.public()], json, &key.sign(json)).map(|m| m.version),
        Ok("9.0.0".to_string())
    );
    assert_eq!(
        update::read_manifest(&[other.public()], json, &key.sign(json)),
        Err(Bad::Signature)
    );
    assert_eq!(
        update::read_manifest(&[key.public()], b"{}", &key.sign(b"{}")),
        Err(Bad::Manifest)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signed_release_downloads_installs_and_starts() {
    let (base, files) = serve().await;
    let key = Key::new();
    let work = tempfile::tempdir().unwrap();
    let (dir, marker) = (work.path().join("update"), work.path().join("ran"));
    let target = work.path().join("app/vesper-desktop");
    std::fs::create_dir(target.parent().unwrap()).unwrap();
    exe(&target, &app(&marker, true, 0));
    let src = source(&base, &key);

    // No manifest in the latest release: nothing, and not an error.
    assert_eq!(
        update::check(&src, "2.3.2", Some("linux-x64"), true, &[]).await,
        Ok(None)
    );

    let new = tarball(&app(&marker, true, 0));
    publish(&base, &files, &key, "2.4.0", &new);
    assert_eq!(
        update::check(&src, "2.4.0", Some("linux-x64"), true, &[]).await,
        Ok(None),
        "not newer"
    );
    let offer = update::check(&src, "2.3.2", Some("linux-x64"), true, &[])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(offer.version, "2.4.0");
    assert!(offer.build.is_some());

    let staged = update::download(&src, offer, &dir).await.unwrap();
    assert!(staged.file.starts_with(&dir));
    update::install(&staged, &target, &src.keys).unwrap();
    assert!(
        !staged.file.exists(),
        "the download is removed once installed"
    );
    assert!(update::with_suffix(&target, ".old").is_file());

    // The watcher starts the new build, which says it runs.
    let w = tokio::task::spawn_blocking({
        let (t, d) = (target.clone(), dir.clone());
        move || update::watch(&t, "2.4.0", &d, Duration::from_secs(20))
    });
    assert_eq!(w.await.unwrap().unwrap(), Watched::Started);
    let ran = std::fs::read_to_string(&marker).unwrap();
    assert!(ran.starts_with("--updated --updated-ok="), "{ran}");
    assert!(update::bad_versions(&dir).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_build_that_does_not_start_is_rolled_back_and_never_offered_again() {
    let (base, files) = serve().await;
    let key = Key::new();
    let work = tempfile::tempdir().unwrap();
    let (dir, marker) = (work.path().join("update"), work.path().join("ran"));
    let target = work.path().join("vesper-desktop");
    // The old build tells the test it started through a named pipe.
    let old_ran = work.path().join("old-ran");
    let ok = std::process::Command::new("mkfifo")
        .arg(&old_ran)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let old = app(&old_ran, true, 0);
    exe(&target, &old);
    let src = source(&base, &key);

    // Crashes at start.
    publish(
        &base,
        &files,
        &key,
        "2.4.0",
        &tarball(&app(&marker, false, 3)),
    );
    let offer = update::check(&src, "2.3.2", Some("linux-x64"), true, &[])
        .await
        .unwrap()
        .unwrap();
    let staged = update::download(&src, offer, &dir).await.unwrap();
    update::install(&staged, &target, &src.keys).unwrap();
    let w = tokio::task::spawn_blocking({
        let (t, d) = (target.clone(), dir.clone());
        move || update::watch(&t, "2.4.0", &d, Duration::from_secs(20))
    });
    assert_eq!(w.await.unwrap().unwrap(), Watched::RolledBack);
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        old,
        "the old build is back"
    );
    assert!(update::with_suffix(&target, ".failed").is_file());
    assert_eq!(update::bad_versions(&dir), ["2.4.0"]);
    // The old build was started again (plain, not as an update): it writes its arguments into the pipe.
    assert_eq!(heard(&old_ran).await.trim(), "");
    let bad = update::bad_versions(&dir);
    assert_eq!(
        update::check(&src, "2.3.2", Some("linux-x64"), true, &bad).await,
        Ok(None)
    );

    // Hangs without saying it runs: killed at the limit and rolled back too.
    exe(
        &target,
        &app(&marker, false, 0).replace("exit 0", "exec sleep 30"),
    );
    exe(&update::with_suffix(&target, ".old"), &old);
    let t = target.clone();
    let d = dir.clone();
    let w = tokio::task::spawn_blocking(move || {
        update::watch(&t, "2.4.1", &d, Duration::from_millis(500))
    });
    assert_eq!(w.await.unwrap().unwrap(), Watched::RolledBack);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), old);
    assert_eq!(update::bad_versions(&dir), ["2.4.0", "2.4.1"]);
    assert_eq!(heard(&old_ran).await.trim(), "", "started again");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tampered_manifest_or_build_is_never_taken() {
    let (base, files) = serve().await;
    let (key, other) = (Key::new(), Key::new());
    let work = tempfile::tempdir().unwrap();
    let dir = work.path().join("update");
    let src = source(&base, &key);
    let build = tarball("#!/bin/sh\n");

    // Signed by another key.
    publish(&base, &files, &other, "2.4.0", &build);
    assert_eq!(
        update::check(&src, "2.3.2", Some("linux-x64"), true, &[]).await,
        Err(Bad::Signature)
    );

    // The manifest without its signature.
    publish(&base, &files, &key, "2.4.0", &build);
    let sig = files
        .lock()
        .unwrap()
        .remove(&format!("{}{}", update::MANIFEST, update::SIG))
        .unwrap();
    assert_eq!(
        update::check(&src, "2.3.2", Some("linux-x64"), true, &[]).await,
        Err(Bad::Signature)
    );

    // A manifest changed after it was signed.
    {
        let mut f = files.lock().unwrap();
        f.insert(format!("{}{}", update::MANIFEST, update::SIG), sig);
        let m = f.get_mut(update::MANIFEST).unwrap();
        *m = String::from_utf8(m.clone())
            .unwrap()
            .replace("2.4.0", "2.4.9")
            .into_bytes();
    }
    assert_eq!(
        update::check(&src, "2.3.2", Some("linux-x64"), true, &[]).await,
        Err(Bad::Signature)
    );

    // The build swapped on the server after the manifest was signed: same size, other bytes.
    publish(&base, &files, &key, "2.4.0", &build);
    let offer = update::check(&src, "2.3.2", Some("linux-x64"), true, &[])
        .await
        .unwrap()
        .unwrap();
    let mut evil = build.clone();
    *evil.last_mut().unwrap() ^= 1;
    files.lock().unwrap().insert(NAME.into(), evil);
    assert_eq!(
        update::download(&src, offer.clone(), &dir).await,
        Err(Bad::Hash)
    );
    // Longer than the manifest says.
    let mut long = build.clone();
    long.push(0);
    files.lock().unwrap().insert(NAME.into(), long);
    assert_eq!(
        update::download(&src, offer.clone(), &dir).await,
        Err(Bad::TooLarge)
    );
    assert!(
        !dir.exists() || std::fs::read_dir(&dir).unwrap().count() == 0,
        "nothing kept"
    );

    // A kept download changed on disk before the click: not installed.
    files.lock().unwrap().insert(NAME.into(), build.clone());
    let staged = update::download(&src, offer, &dir).await.unwrap();
    std::fs::write(&staged.file, b"changed").unwrap();
    let target = work.path().join("vesper-desktop");
    std::fs::write(&target, b"v1").unwrap();
    assert_eq!(
        update::install(&staged, &target, &src.keys),
        Err("The download did not match its signature.".to_string())
    );
    assert_eq!(std::fs::read(&target).unwrap(), b"v1");

    // The keys built into the app can not verify a test signature.
    assert_eq!(
        update::verify(update::KEYS, &build, &key.sign(&build)),
        Err(Bad::Signature)
    );
}

/// The app trusts the release key and the backup key: a release signed by either one is taken, from the check to the
/// install. One signed by any other key, or changed after it was signed, is not.
#[tokio::test(flavor = "multi_thread")]
async fn a_release_signed_by_either_trusted_key_is_taken() {
    let (base, files) = serve().await;
    let (primary, backup, unknown) = (Key::new(), Key::new(), Key::new());
    let work = tempfile::tempdir().unwrap();
    let marker = work.path().join("ran");
    let src = sources(&base, &[&primary, &backup]);
    let build = tarball(&app(&marker, true, 0));

    for (name, key) in [("primary", &primary), ("backup", &backup)] {
        publish(&base, &files, key, "2.4.0", &build);
        let offer = update::check(&src, "2.3.2", Some("linux-x64"), true, &[])
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("no offer when signed by the {name} key"));
        let dir = work.path().join(format!("update-{name}"));
        let staged = update::download(&src, offer, &dir).await.unwrap();
        let target = work.path().join(format!("app-{name}/vesper-desktop"));
        std::fs::create_dir(target.parent().unwrap()).unwrap();
        exe(&target, "#!/bin/sh\n");
        update::install(&staged, &target, &src.keys).unwrap();
        assert!(update::with_suffix(&target, ".old").is_file(), "{name}");
    }

    // A manifest and build signed by a key the app does not know.
    publish(&base, &files, &unknown, "2.4.0", &build);
    assert_eq!(
        update::check(&src, "2.3.2", Some("linux-x64"), true, &[]).await,
        Err(Bad::Signature)
    );

    // A good manifest (signed by the backup key) whose build is signed by an unknown key.
    publish_signed(&base, &files, &backup, &unknown, "2.4.0", &build);
    let offer = update::check(&src, "2.3.2", Some("linux-x64"), true, &[])
        .await
        .unwrap()
        .unwrap();
    let dir = work.path().join("update-unknown");
    assert_eq!(
        update::download(&src, offer, &dir).await,
        Err(Bad::Signature)
    );

    // A manifest signed by the backup key, then changed.
    publish(&base, &files, &backup, "2.4.0", &build);
    {
        let mut f = files.lock().unwrap();
        let m = f.get_mut(update::MANIFEST).unwrap();
        *m = String::from_utf8(m.clone())
            .unwrap()
            .replace("2.4.0", "2.4.9")
            .into_bytes();
    }
    assert_eq!(
        update::check(&src, "2.3.2", Some("linux-x64"), true, &[]).await,
        Err(Bad::Signature)
    );
}
