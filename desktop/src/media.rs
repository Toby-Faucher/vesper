//! Pictures kept on this computer between runs, so a profile picture or an inline picture seen before shows at once
//! instead of after a download and a decode. The server answers both as immutable (an upload by its id, a profile
//! picture by its version), so a kept copy never goes stale. An inline picture is kept at the size it is drawn
//! (`files::kept_form`), not as it was sent. One folder per server under `<cache dir>/Vesper/media`, cleared on sign
//! out; the oldest files go once the whole cache passes [`CAP`].
//!
//! Every call here touches the disk: run them off the UI thread (`spawn_blocking`).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

/// The cache's size across all servers. Past it the files used least recently go.
pub const CAP: u64 = 256 << 20;

/// A profile picture is at most the server's 512 KiB.
const AVATAR_MAX: u64 = 512 * 1024;

/// One server's kept pictures.
#[derive(Clone, Debug)]
pub struct Media {
    dir: PathBuf,
}

/// A version is the server's name for a picture: kept only when it is short and plain, as it becomes a file name.
fn plain(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl Media {
    /// The folder of `origin` (e.g. `https://vesper.example.com`) under `root`: a hash, so no address is a path.
    pub fn new(root: &Path, origin: &str) -> Media {
        let hash = Sha256::digest(origin.as_bytes());
        let name: String = hash[..8].iter().map(|b| format!("{b:02x}")).collect();
        Media {
            dir: root.join(name),
        }
    }

    fn upload_path(&self, id: &str) -> Option<PathBuf> {
        crate::files::valid_id(id).then(|| self.dir.join(format!("p-{id}")))
    }

    fn avatar_path(&self, user_id: &str, version: &str) -> Option<PathBuf> {
        (crate::files::valid_id(user_id) && plain(version))
            .then(|| self.dir.join(format!("a-{user_id}-{version}")))
    }

    /// The kept inline picture of upload `id` (`files::kept_form`, or the file itself when animated), when kept and
    /// at most `max` long.
    pub fn upload(&self, id: &str, max: u64) -> Option<Vec<u8>> {
        read(&self.upload_path(id)?, max)
    }

    pub fn put_upload(&self, id: &str, bytes: &[u8]) {
        if let Some(p) = self.upload_path(id) {
            write(&p, bytes);
        }
    }

    /// The bytes of `user_id`'s picture at `version`, when kept.
    pub fn avatar(&self, user_id: &str, version: &str) -> Option<Vec<u8>> {
        read(&self.avatar_path(user_id, version)?, AVATAR_MAX)
    }

    /// Keeps `user_id`'s picture at `version`; an older version of it goes.
    pub fn put_avatar(&self, user_id: &str, version: &str, bytes: &[u8]) {
        let Some(p) = self.avatar_path(user_id, version) else {
            return;
        };
        for (id, v, old) in self.avatars() {
            if id == user_id && v != version {
                let _ = std::fs::remove_file(old);
            }
        }
        write(&p, bytes);
    }

    /// Every kept profile picture: (user id, version, file).
    pub fn avatars(&self) -> Vec<(String, String, PathBuf)> {
        let Ok(dir) = std::fs::read_dir(&self.dir) else {
            return vec![];
        };
        dir.flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let (id, v) = name.strip_prefix("a-")?.split_once('-')?;
                (crate::files::valid_id(id) && plain(v)).then(|| (id.into(), v.into(), e.path()))
            })
            .collect()
    }

    /// The bytes of a kept profile picture's file.
    pub fn read_avatar(path: &Path) -> Option<Vec<u8>> {
        read(path, AVATAR_MAX)
    }

    /// Forgets this server's pictures (sign out).
    pub fn clear(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Reads a kept file; a hit marks it used now, so [`prune`] keeps it longer.
fn read(p: &Path, max: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    // Append: the handle may set the time (Windows wants write access for it) but never changes the bytes.
    let mut f = std::fs::File::options()
        .read(true)
        .append(true)
        .open(p)
        .ok()?;
    let len = f.metadata().ok()?.len();
    if len > max {
        return None;
    }
    let _ = f.set_modified(SystemTime::now());
    let mut bytes = Vec::with_capacity(len as usize);
    f.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Writes through a temporary name, so a crash never leaves half a picture under the real one.
fn write(p: &Path, bytes: &[u8]) {
    let Some(dir) = p.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let tmp = p.with_extension("part");
    if std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, p).is_ok() {
        return;
    }
    let _ = std::fs::remove_file(&tmp);
}

/// Removes the files used least recently until the cache under `root` is at most `cap` bytes, and any half-written
/// one. Returns the bytes kept.
pub fn prune(root: &Path, cap: u64) -> u64 {
    let mut files = vec![];
    for server in std::fs::read_dir(root).into_iter().flatten().flatten() {
        for e in std::fs::read_dir(server.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let Ok(m) = e.metadata() else { continue };
            if e.path().extension().is_some_and(|x| x == "part") {
                let _ = std::fs::remove_file(e.path());
                continue;
            }
            let at = m.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            files.push((at, m.len(), e.path()));
        }
    }
    files.sort_by_key(|f| std::cmp::Reverse(f.0)); // newest first
    let mut kept = 0;
    for (_, len, path) in files {
        if kept + len > cap {
            let _ = std::fs::remove_file(path);
        } else {
            kept += len;
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    const U: &str = "0123456789abcdef0123456789abcdef";
    const V: &str = "fedcba9876543210fedcba9876543210";

    #[test]
    fn an_upload_and_a_picture_come_back_and_a_new_version_replaces_the_old() {
        let root = tempfile::tempdir().unwrap();
        let m = Media::new(root.path(), "https://a.example");
        assert_eq!(m.upload(U, 10), None);
        m.put_upload(U, b"png");
        assert_eq!(m.upload(U, 10).as_deref(), Some(&b"png"[..]));
        assert_eq!(m.upload(U, 2), None, "past max");
        m.put_avatar(V, "v1", b"one");
        m.put_avatar(V, "v2", b"two");
        assert_eq!(m.avatar(V, "v1"), None, "the old version went");
        assert_eq!(m.avatar(V, "v2").as_deref(), Some(&b"two"[..]));
        let all = m.avatars();
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].0.as_str(), all[0].1.as_str()), (V, "v2"));
        // Another server keeps its own.
        let other = Media::new(root.path(), "https://b.example");
        assert_eq!(other.upload(U, 10), None);
        m.clear();
        assert_eq!(m.upload(U, 10), None);
        assert!(m.avatars().is_empty());
    }

    #[test]
    fn names_from_the_server_never_become_paths() {
        let root = tempfile::tempdir().unwrap();
        let m = Media::new(root.path(), "https://a.example");
        m.put_upload("../../etc/passwd", b"x");
        m.put_avatar(V, "../x", b"x");
        m.put_avatar("../x", "v1", b"x");
        assert!(std::fs::read_dir(root.path()).unwrap().next().is_none());
    }

    #[test]
    fn prune_keeps_the_newest_within_the_cap() {
        let root = tempfile::tempdir().unwrap();
        let m = Media::new(root.path(), "https://a.example");
        let ids: Vec<String> = (0..4).map(|i| format!("{i:032x}")).collect();
        for (i, id) in ids.iter().enumerate() {
            m.put_upload(id, &[0; 100]);
            let at = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1000 + i as u64);
            let f = std::fs::File::options()
                .write(true)
                .open(m.upload_path(id).unwrap())
                .unwrap();
            f.set_modified(at).unwrap();
        }
        std::fs::write(m.dir.join("p-x.part"), b"half").unwrap();
        assert_eq!(prune(root.path(), 250), 200);
        let left: Vec<bool> = ids.iter().map(|id| m.upload(id, 1000).is_some()).collect();
        assert_eq!(left, [false, false, true, true]);
        assert!(!m.dir.join("p-x.part").exists());
    }
}
