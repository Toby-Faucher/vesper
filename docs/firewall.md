# Firewall and ports

What a Vesper server needs open, with example rules. The router forward, `VESPER_PUBLIC_HOST` and split DNS are in
[deploy.md](deploy.md#network); every variable is in [env.md](env.md). This page is for people who run their own server.

## What Vesper listens on

| Port | Protocol | What | Who must reach it | Set by |
|---|---|---|---|---|
| 8080 | TCP | HTTP: the web app, `/api`, `/health` and the `/ws` signaling WebSocket | Only your reverse proxy (Caddy) | `VESPER_HTTP_BIND`, default `0.0.0.0:8080` |
| 40000 | UDP | All media: every person's audio and every screen share, in every room | Everyone, from the internet | `VESPER_UDP_BIND`, default `0.0.0.0:40000` |
| 9464 | TCP | `/metrics`, only when you turn it on | Only your metrics scraper | `VESPER_METRICS_BIND`, unset (off) by default |

Your reverse proxy adds its own ports. With Caddy as in `deploy/Caddyfile.example`, that is TCP 443 for HTTPS, plus TCP 80 if Caddy
gets its certificate by the HTTP challenge or redirects HTTP to HTTPS. Those are Caddy's defaults, not Vesper's. If you reach the
proxy through a Cloudflare tunnel (`cloudflared`), the tunnel connects out and you need no inbound TCP port at all.

Things Vesper does **not** use:

- **No port range.** Media is one UDP port for all calls, not a range per call or per person.
- **No TURN and no STUN server.** The server offers only host candidates on its UDP port (`Candidate::host(addr, "udp")` in
  `crates/vesper-sfu/src/room.rs`). The web client opens `new RTCPeerConnection()` with no ICE servers (`web/src/lib/join.ts`),
  and the desktop client adds only host candidates too. So there is no relay to open ports for.
- **No media over TCP.** There is no ICE-TCP fallback. A person whose own network blocks outbound UDP cannot get media; signaling
  and text chat still work for them.
- **No media through the proxy.** Caddy carries HTTPS and the WebSocket only. Audio and video go straight to UDP 40000.

Outbound, the server needs DNS (it resolves `VESPER_PUBLIC_HOST` every 60 s) and, with Web Push on, HTTPS (TCP 443) to the push
services listed in [deploy.md](deploy.md#web-push). Replies on UDP 40000 leave from that same port, so a stateful firewall lets them
out on its own.

The defaults above are read from `crates/vesper-server/src/config.rs`. `deploy/vesper.service` sets `VESPER_HTTP_BIND=127.0.0.1:8080`,
and `deploy/compose.yaml` publishes `127.0.0.1:8080:8080` and `40000:40000/udp`, so in both the HTTP port is on loopback only.

## Rules

Open UDP 40000 to everyone. Open TCP 443 (and 80 if Caddy needs it) to everyone only when Caddy runs on this host and takes
connections from the internet. Keep 8080 closed to the outside: a client that reaches it directly can set `X-Forwarded-For` and dodge
the rate limits ([deploy.md](deploy.md#network), Client address). Change the numbers if you changed the bind addresses.

None of the examples below were run on the dev machine. Add the lines to the firewall you already have; do not paste them over it,
or you may lock yourself out of SSH.

### nftables

In the `input` chain of your `inet filter` table, after the rule that accepts `ct state established,related`:

```
udp dport 40000 accept comment "vesper media"
tcp dport { 80, 443 } accept comment "caddy"
# Only with VESPER_METRICS_BIND set: allow your scraper, here 10.0.0.10.
ip saddr 10.0.0.10 tcp dport 9464 accept comment "vesper metrics"
```

### ufw

```
sudo ufw allow 40000/udp comment 'vesper media'
sudo ufw allow 80,443/tcp comment 'caddy'
sudo ufw allow from 10.0.0.10 to any port 9464 proto tcp comment 'vesper metrics'
```

With Docker: ports that Docker publishes skip ufw's rules, because Docker adds its own iptables rules ahead of them (Docker's
documentation says so; not tried here). A port
published as `"8080:8080"` is open to your LAN whatever ufw says. That is why `compose.yaml` publishes 8080 on `127.0.0.1` only. Keep
it that way, or put Caddy and Vesper on one Docker network and drop the 8080 mapping.

### firewalld

```
sudo firewall-cmd --permanent --add-port=40000/udp
sudo firewall-cmd --permanent --add-service=http --add-service=https
sudo firewall-cmd --permanent --add-rich-rule='rule family="ipv4" source address="10.0.0.10" port port="9464" protocol="tcp" accept'
sudo firewall-cmd --reload
```

### NixOS

```nix
{
  networking.firewall = {
    allowedUDPPorts = [ 40000 ]; # vesper media
    allowedTCPPorts = [ 80 443 ]; # caddy, only if it runs on this host
    # Only with VESPER_METRICS_BIND set: allow your scraper, here 10.0.0.10.
    extraInputRules = ''
      ip saddr 10.0.0.10 tcp dport 9464 accept
    '';
  };
  # The media socket's receive buffer (deploy.md, Network).
  boot.kernel.sysctl."net.core.rmem_max" = 4194304;
}
```

`extraInputRules` needs the nftables firewall (`networking.nftables.enable = true;`). With the iptables one, use
`networking.firewall.extraCommands` instead.

### Router

Forward UDP 40000 to the machine that runs Vesper (the Docker host, for Docker). Forward TCP 443 (and 80) to the Caddy host only if
people reach Caddy directly. Never forward 8080 or 9464.

## Check that it works

1. **On the server, is it listening?** `ss -ulpn | grep 40000` shows the UDP socket and `ss -tlpn | grep 8080` the HTTP one. With
   Docker, run it on the host; the process may show as `docker-proxy`.
2. **Does HTTPS work?** From outside, `curl https://<your host>/health` returns `{"status":"ok",...}`.
3. **Does media work?** Join, open Diagnostics, press **Test connection**. Do it once from outside your network (a phone on cellular)
   and once from the LAN. `ok: true` means the UDP path works. "media did not connect within 5 s" means UDP 40000 is blocked or not
   forwarded.
4. **Where does it stop?** Run `sudo tcpdump -ni any udp port 40000` on the server while you press Test connection.
   - Nothing arrives: the router forward, a firewall in front of the server, or the person's own network is blocking it.
   - Packets arrive but the test fails: check that `VESPER_PUBLIC_HOST` resolves to your public IP from the server, and that
     nothing drops the replies.

A plain UDP probe such as `nc -u` cannot tell you much: the server answers only real ICE checks, so silence is normal.

## NAT pitfalls

- **`VESPER_PUBLIC_HOST` is wrong or unset.** Unset, the server advertises its bound address, and with the default `0.0.0.0` it logs
  `VESPER_PUBLIC_HOST unset and UDP bound to 0.0.0.0:40000: clients cannot reach media`. It must resolve to your public IP from the
  server's own point of view; split DNS can make it resolve to a LAN address. See [deploy.md](deploy.md#network).
- **No hairpin NAT.** People on your LAN also send media to the public IP, so the router must loop it back to the server. If it does
  not, calls from outside work and calls from inside fail.
- **Carrier-grade NAT.** If your ISP shares one public address between customers (the router's WAN address is in `100.64.0.0/10`, or
  differs from what `curl ifconfig.me` shows), a port forward on your router cannot work. You need a public IP from the ISP, or a host
  with one.
- **A different external port.** If the router maps an external port other than 40000, set `VESPER_UDP_PORT_PUBLIC` to the external
  one. The server keeps listening on `VESPER_UDP_BIND`.
- **Your public IP changes.** The name is resolved again every 60 s, but people already in a call keep the old address and must rejoin.
- **Docker's UDP NAT.** If media fails only under Docker, try `network_mode: host` as the comment in `deploy/compose.yaml` describes.
- **IPv6.** The default `0.0.0.0` binds IPv4 only, but the server advertises every address `VESPER_PUBLIC_HOST` resolves to, AAAA
  records too (`crates/vesper-server/src/public_addr.rs`). Such an IPv6 candidate cannot work; the IPv4 one still does. Read from the
  code, not tested.

## What was checked

Every port, default and log line on this page was read from the code and deploy files named above, on 2026-11-28. The firewall
commands, the NixOS snippet, the Docker and ufw behaviour and the router steps were not run on the dev machine.
