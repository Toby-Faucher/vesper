//! What ends the browser's side. Everything that runs as the browser's user could be stopped (`SIGSTOP`) by code that got out of
//! Chromium's sandbox, and would then never end by itself. So in the machine that is the job of systemd: the stage's service and the
//! page's are bound to the guard's, which lasts as long as the agent's connection. The guard runs as the agent's user, whom the
//! browser's user cannot signal. Without systemd (`web/e2e/tv-browser.mjs`) there is no guard.

use std::io::Read;
use std::os::fd::AsFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustix::net::sockopt::{Timeout, set_socket_timeout};

/// The most the last page takes to end, or the stage to start.
const WAIT: Duration = Duration::from_secs(10);

/// `vesper-tv guard`: stdin is the listening socket. Ends with the first connection to it, and soon if there is none.
pub fn run() -> Result<(), String> {
    let e = |e: std::io::Error| e.to_string();
    let socket = std::io::stdin()
        .as_fd()
        .try_clone_to_owned()
        .map(UnixListener::from)
        .map_err(e)?;
    set_socket_timeout(&socket, Timeout::Recv, Some(Duration::from_secs(1)))
        .map_err(|e| e.to_string())?;
    let (mut agent, _) = socket.accept().map_err(e)?;
    // Nothing is said on it.
    let _ = agent.read(&mut [0]);
    Ok(())
}

/// Held by the agent while the TV shows a page: what runs as the browser's user ends when this is dropped.
pub struct Guard {
    _line: Option<UnixStream>,
}

impl Guard {
    /// Waits until nothing of the last page is left. systemd deletes the folders of the two services, and only after the
    /// last of their processes ended.
    pub fn hold(folders: &[&Path]) -> std::io::Result<Guard> {
        let Some(socket) = std::env::var_os("VESPER_TV_GUARD").map(PathBuf::from) else {
            return Ok(Guard { _line: None });
        };
        within("the last page did not end", || {
            (!folders.iter().any(|f| f.exists())).then_some(())
        })?;
        Ok(Guard {
            _line: Some(UnixStream::connect(socket)?),
        })
    }
}

/// What `f` gives once it is something.
pub fn within<T>(or: &str, f: impl Fn() -> Option<T>) -> std::io::Result<T> {
    let until = Instant::now() + WAIT;
    loop {
        if let Some(v) = f() {
            return Ok(v);
        }
        if Instant::now() > until {
            return Err(std::io::Error::other(or));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
