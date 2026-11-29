//! Writing the media socket. Datagrams are queued as the clients make them and go out together: on Linux one
//! `sendmmsg` call sends up to [`BATCH`], so a packet forwarded to a room of N costs one system call, not N - 1.
//! Elsewhere each goes out with its own `send_to`, as before. The SFU loop flushes before it waits for input, so a
//! datagram waits at most for the rest of one pass of the loop.

use std::net::{SocketAddr, UdpSocket};

use tracing::debug;

use crate::stats::{Counters, PacketKind};

/// Most datagrams one call sends, as many as one read takes (`recv::BATCH`).
pub(crate) const BATCH: usize = crate::recv::BATCH;

pub(crate) struct Writer<'s> {
    socket: &'s UdpSocket,
    /// Each queued datagram, where it goes and what it carries (for the error count).
    queue: Vec<(Vec<u8>, SocketAddr, PacketKind)>,
    #[cfg(target_os = "linux")]
    headers: nix::sys::socket::MultiHeaders<nix::sys::socket::SockaddrStorage>,
}

impl<'s> Writer<'s> {
    pub fn new(socket: &'s UdpSocket) -> Writer<'s> {
        Writer {
            socket,
            queue: Vec::with_capacity(BATCH),
            #[cfg(target_os = "linux")]
            headers: nix::sys::socket::MultiHeaders::preallocate(BATCH, None),
        }
    }

    /// Queues a datagram; a full queue goes out first.
    pub fn send(&mut self, data: Vec<u8>, to: SocketAddr, kind: PacketKind, stats: &Counters) {
        if self.queue.len() == BATCH {
            self.flush(stats);
        }
        self.queue.push((data, to, kind));
    }

    /// Sends everything queued. UDP send errors (e.g. ICMP unreachable) are transient, as ICE handles loss: the
    /// datagram is counted and dropped, and the rest still go.
    pub fn flush(&mut self, stats: &Counters) {
        let mut sent = 0;
        while sent < self.queue.len() {
            match self.send_some(sent) {
                Ok(n) => sent += n.max(1),
                Err((e, to, kind)) => {
                    debug!("send_to {to} failed: {e}");
                    stats.send_error(kind);
                    sent += 1;
                }
            }
        }
        self.queue.clear();
    }

    /// Sends from the `from`th datagram on; how many went. An error is the first one's.
    #[cfg(target_os = "linux")]
    fn send_some(
        &mut self,
        from: usize,
    ) -> Result<usize, (std::io::Error, SocketAddr, PacketKind)> {
        use std::io::IoSlice;
        use std::os::fd::AsRawFd;

        use nix::sys::socket::{MsgFlags, SockaddrStorage, sendmmsg};

        let rest = &self.queue[from..];
        let slices: Vec<[IoSlice<'_>; 1]> = rest.iter().map(|(d, ..)| [IoSlice::new(d)]).collect();
        let addrs: Vec<Option<SockaddrStorage>> =
            rest.iter().map(|&(_, to, _)| Some(to.into())).collect();
        let no_cmsgs: [nix::sys::socket::ControlMessage<'_>; 0] = [];
        sendmmsg(
            self.socket.as_raw_fd(),
            &mut self.headers,
            &slices,
            &addrs,
            no_cmsgs,
            MsgFlags::empty(),
        )
        .map(Iterator::count)
        .map_err(|e| (e.into(), rest[0].1, rest[0].2))
    }

    #[cfg(not(target_os = "linux"))]
    fn send_some(
        &mut self,
        from: usize,
    ) -> Result<usize, (std::io::Error, SocketAddr, PacketKind)> {
        let (data, to, kind) = &self.queue[from];
        self.socket
            .send_to(data, *to)
            .map(|_| 1)
            .map_err(|e| (e, *to, *kind))
    }
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;
    use std::time::Duration;

    use super::*;

    #[test]
    fn queued_datagrams_go_out_in_order_on_flush_and_when_full() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let to = rx.local_addr().unwrap();
        let stats = Counters::default();
        let mut w = Writer::new(&tx);
        let mut buf = [0u8; 16];
        w.send(vec![1], to, PacketKind::Other, &stats);
        rx.set_nonblocking(true).unwrap();
        assert_eq!(
            rx.recv(&mut buf).unwrap_err().kind(),
            ErrorKind::WouldBlock,
            "queued, not sent"
        );
        rx.set_nonblocking(false).unwrap();
        w.flush(&stats);
        assert_eq!(rx.recv(&mut buf).unwrap(), 1);
        assert_eq!(buf[0], 1);

        // A full queue goes out before the next one is queued.
        for i in 0..=BATCH {
            w.send(vec![i as u8, 0], to, PacketKind::Audio, &stats);
        }
        for i in 0..BATCH {
            assert_eq!(rx.recv(&mut buf).unwrap(), 2);
            assert_eq!(buf[0], i as u8, "in order");
        }
        rx.set_nonblocking(true).unwrap();
        assert_eq!(
            rx.recv(&mut buf).unwrap_err().kind(),
            ErrorKind::WouldBlock,
            "the last one waits"
        );
        w.flush(&stats);
        rx.set_nonblocking(false).unwrap();
        assert_eq!(rx.recv(&mut buf).unwrap(), 2);
        assert_eq!(buf[0], BATCH as u8);
    }

    #[test]
    fn a_failed_datagram_is_counted_and_the_rest_still_go() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let stats = Counters::default();
        let mut w = Writer::new(&tx);
        // An IPv6 destination from an IPv4 socket fails at once (EAFNOSUPPORT or EINVAL).
        let bad: SocketAddr = "[::1]:9".parse().unwrap();
        w.send(vec![7], bad, PacketKind::Video, &stats);
        w.send(vec![8], rx.local_addr().unwrap(), PacketKind::Video, &stats);
        w.flush(&stats);
        let mut buf = [0u8; 4];
        assert_eq!(rx.recv(&mut buf).unwrap(), 1);
        assert_eq!(buf[0], 8);
        assert_eq!(
            stats.snapshot().dropped_send_error.get(PacketKind::Video),
            1
        );
    }
}
