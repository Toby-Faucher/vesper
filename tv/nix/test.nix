# The TV's machine against a small world, in three VMs: `tv` runs module.nix, `host` is the bridge it hangs on with
# host-wall.nft, and `world` is everything else: the Vesper server with two people in Chromium (web/e2e/tv-browser.mjs), the
# home network, the tailnet, the metadata address and the public internet, all answering on port 80. Shows that the TV works
# through both walls, that a page ends with all it started, that a page's user gets nowhere private, and that root in the machine does not either. Prints memory,
# processor and delays. The ad blocker is tried with it and without it. Needs KVM. From the repo root, after the usual release build and web build:
# `--arg call false` leaves the call out and only tries to get out.
#   nix-build tv/nix/test.nix --argstr repo $PWD [--argstr video "/path/to/film.webm"] [--arg cores 2] [--arg memory 2048]
{ pkgs ? import ./nixpkgs.nix, repo, video ? null, cores ? 2, memory ? 2048, call ? true }:
let
  inherit (pkgs) lib;
  # Built before with the repo's own toolchain; given this system's loader and libraries here.
  server = pkgs.runCommand "vesper-server-built" { nativeBuildInputs = [ pkgs.autoPatchelfHook ]; buildInputs = [ pkgs.stdenv.cc.cc.lib ]; } ''
    install -D ${builtins.path { path = "${repo}/target/release/vesper-server"; name = "vesper-server"; }} $out/bin/vesper-server
    autoPatchelf $out
  '';
  web = builtins.path {
    path = "${repo}/web";
    name = "web";
    filter = p: _: let r = lib.removePrefix "${repo}/web/" p; in
      lib.any (d: r == d || lib.hasPrefix "${d}/" r) [ "dist" "e2e" "package.json" "node_modules/playwright-core" ] || r == "node_modules";
  };
  videos = pkgs.runCommand "videos" { } ''
    mkdir $out
    ${lib.optionalString (video != null) "cp ${builtins.path { path = video; name = "film"; }} $out/film.${lib.last (lib.splitString "." video)}"}
  '';
  token = lib.concatStrings (lib.genList (_: "7e") 32); # 64 hex characters, as `vesper-server tv-token` makes
  mac = "02:00:00:00:00:78";
  static = address: { useDHCP = lib.mkForce false; interfaces.eth1.ipv4.addresses = lib.mkForce [ { inherit address; prefixLength = 24; } ]; };
  # Once a second: total and available memory in kB, then the processor's counters.
  meter = pkgs.writeShellScript "meter" ''
    PATH=${lib.makeBinPath [ pkgs.coreutils pkgs.gawk ]}
    while :; do
      echo $(awk '/MemTotal|MemAvailable/ {print $2}' /proc/meminfo) $(head -1 /proc/stat | cut -d' ' -f3-10) >> /run/meter
      sleep 1
    done
  '';
  adblock = import ./adblock { inherit pkgs; };
  # A page with two ads from ad servers, one that only its path tells, a box that only its class tells, and content of its own. Its title says what a
  # person sees of it. The number behind `?` keeps apart what each tab asked for.
  ads = pkgs.writeText "ads.html" ''
    <!doctype html><title>waiting</title><h1 id=content>Content</h1><div id=box class=ad_line2>An ad</div>
    <script>
      const n = location.search.slice(1);
      const add = (tag, src) => { const e = document.createElement(tag); e.src = src + n; document.body.append(e); };
      add("script", "http://ads.doubleclick.net/server.js?ad"); add("img", "http://www.google-analytics.com/collect?tracker");
      add("img", "/adserver/banner_ads/path.gif?ad"); add("script", "/content.js?own");
      const seen = id => document.getElementById(id).offsetHeight > 0;
      setInterval(() => { document.title = `content ''${seen("content")}, ad ''${seen("box")}`; }, 200);
    </script>
  '';
  # Asks for a page as the stage does, says what came back, and holds it until it is stopped.
  hold = pkgs.writeText "hold.py" ''
    import socket, sys
    s = socket.socket(socket.AF_UNIX)
    s.connect("/run/vesper-tv-pages")
    s.sendall(sys.argv[1].encode() + b"\n")
    print("page:", s.recv(9), flush=True)
    while s.recv(4096):  # what it says of its tabs
        pass
  '';
  # Asks for a page, then for each other address in a tab of its own, and says what tabs there are in the end.
  steer = pkgs.writeText "steer.py" ''
    import json, socket, sys, time
    s = socket.socket(socket.AF_UNIX)
    s.connect("/run/vesper-tv-pages")
    s.sendall(sys.argv[1].encode() + b"\n")
    said = s.makefile("rb")
    assert said.readline() == b"up\n"
    time.sleep(4)
    for a in sys.argv[2:]:
        kind = "web" if ":" in a else "file"
        s.sendall(json.dumps({"type": "go", "kind": kind, "target": a, "new_tab": True}).encode() + b"\n")
        time.sleep(1.5)
    s.shutdown(socket.SHUT_WR)
    print(said.readlines()[-1].decode())
  '';
  # The server's side of the TV's socket for one page. Once /run/go is there it says what a holder does, and then that the call ended.
  # `orders`: no word of the end, only more orders than a stage that takes none has room for.
  server-says = pkgs.writeText "says.py" ''
    import asyncio, json, os, sys, websockets
    async def tv(ws):
        async def say(**m):
            await ws.send(json.dumps(m))
        if os.path.exists("/run/said"):
            return await ws.wait_closed()
        open("/run/said", "w").close()
        await ws.recv()
        await say(type="open", kind="web", target="http://site.test/", page=1)
        while not os.path.exists("/run/go"):
            await asyncio.sleep(0.1)
        if sys.argv[1] == "orders":
            for i in range(20000):
                await say(type="go", kind="web", target="http://site.test/" + "x" * 900, new_tab=False)
        # A few minutes of a holder's mouse, more than waits on the way to a screen that takes none.
        for i in range(20000):
            await say(type="input", input={"type": "move", "x": i % 100 / 100, "y": 0.5})
            if i % 100 == 0:
                await asyncio.sleep(0.02)
        if sys.argv[1] != "orders":
            await say(type="close")
        await ws.wait_closed()
    async def main():
        async with websockets.serve(tv, "0.0.0.0", 443):
            await asyncio.Future()
    asyncio.run(main())
  '';
  # Holds the guard as the agent does.
  guard = pkgs.writeText "guard.py" ''
    import socket
    s = socket.socket(socket.AF_UNIX)
    s.connect("/run/vesper-tv-guard")
    s.recv(1)
  '';
  # Proxmox's command as far as the services use it: the machine is a process in the scope 120. /run/qm-locked: a task has locked the
  # machine. /run/qm-stuck: the command never answers.
  qm = pkgs.writeShellScript "qm" ''
    echo $* >> /run/qm
    PATH=${lib.makeBinPath [ pkgs.coreutils pkgs.systemd ]}
    case $1 in
      start) systemd-run --quiet --scope --unit=120 -- ${pkgs.bash}/bin/sh -c 'trap "" TERM; while :; do sleep 1; done' >/dev/null 2>&1 & ;;
      stop)
        if [ -e /run/qm-stuck ]; then sleep 1000; fi
        if [ -e /run/qm-locked ] && [ "$3" != --skiplock ]; then echo "VM is locked (backup)"; exit 1; fi
        systemctl kill --signal=KILL 120.scope ;;
    esac
  '';
  # Root in the machine: UDP and an ARP question for the host, in frames to each address that a bridge treats in its own way.
  frames = pkgs.writeText "frames.py" ''
    import socket, struct
    me, host = socket.inet_aton("10.77.0.120"), socket.inet_aton("10.77.0.3")
    mac = bytes.fromhex("${lib.replaceStrings [ ":" ] [ "" ] mac}")
    s = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(0x0806))
    s.bind(("eth1", 0x0806))
    s.settimeout(1)
    for last in range(16):
        to = bytes.fromhex("0180c20000") + bytes([last])
        data = b"%d\n" % last
        ip = struct.pack("!BBHHHBBH4s4s", 0x45, 0, 28 + len(data), 0, 0, 64, 17, 0, me, host)
        total = sum(struct.unpack("!10H", ip))
        total = (total >> 16) + (total & 0xffff)
        ip = ip[:10] + struct.pack("!H", ~(total + (total >> 16)) & 0xffff) + ip[12:]
        s.send(to + mac + b"\x08\x00" + ip + struct.pack("!HHHH", 9, 9999, 8 + len(data), 0) + data)
        if last in (2, 3, 14):  # the ones that skip the bridge's rules
            s.send(to + mac + b"\x08\x06" + struct.pack("!HHBBH6s4s6s4s", 1, 0x800, 6, 4, 1, mac, me, bytes(6), host))
    try:
        while True:
            f = s.recv(99)
            if f[20:22] == b"\x00\x02" and f[28:32] == host:
                print("the host answers ARP")
                break
    except TimeoutError:
        pass
  '';
  # On the host: writes down which of those came.
  heard = pkgs.writeText "heard.py" ''
    import socket
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind(("0.0.0.0", 9999))
    while True:
        with open("/run/heard", "ab") as f:
            f.write(s.recv(99))
  '';
  # The router says that a packet of the machine's to the internet was too large.
  toolarge = pkgs.writeText "toolarge.py" ''
    import socket, struct
    s = socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_ICMP)
    s.bind(("10.77.0.1", 0))
    ip = struct.pack("!BBHHHBBH4s4s", 0x45, 0, 1500, 1, 0x4000, 60, 17, 0, socket.inet_aton("10.77.0.120"), socket.inet_aton("203.0.113.10"))
    m = struct.pack("!BBHHH", 3, 4, 0, 0, 1300) + ip + struct.pack("!HHHH", 5555, 443, 1480, 0)
    total = sum(struct.unpack("!%dH" % (len(m) // 2), m))
    while total >> 16:
        total = (total >> 16) + (total & 0xffff)
    s.sendto(m[:2] + struct.pack("!H", ~total & 0xffff) + m[4:], ("10.77.0.120", 0))
  '';
  # Holds a UDP socket to the internet, for that word to be about.
  udp = pkgs.writeText "udp.py" ''
    import socket, time
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind(("0.0.0.0", 5555))
    s.connect(("203.0.113.10", 443))
    s.send(b"x")
    time.sleep(60)
  '';
  # An address of each kind of place the TV must not reach.
  forbidden = [ "10.77.0.1" "10.77.0.3" "10.77.0.110" "10.77.0.53" "192.168.7.7" "172.16.0.5" "100.64.0.9" "169.254.169.254" "198.18.0.1" "203.0.113.98" "203.0.113.99" ];
in
pkgs.testers.runNixOSTest {
  name = "vesper-tv";
  nodes.tv = { config, ... }: {
    imports = [ ./module.nix ];
    virtualisation = { inherit cores; memorySize = memory; vlans = [ 1 ]; };
    # The test's own setting stops a machine whose memory runs out. The real one ends a page.
    boot.kernel.sysctl."vm.panic_on_oom" = 0;
    networking = static "10.77.0.120" // { defaultGateway = "10.77.0.1"; };
    systemd.network.links."10-tv" = { matchConfig.OriginalName = "eth1"; linkConfig.MACAddress = mac; };
    vesperTv = {
      server = { url = "ws://vesper.test:443/ws/tv"; address = "10.77.0.110"; };
      tokenFile = "/etc/tv-token";
      dns = [ "203.0.113.53" ];
      videos = "/videos";
      stats = true;
    };
    environment.etc."tv-token" = { text = token; mode = "0400"; };
    virtualisation.fileSystems."/videos" = { device = "${videos}"; fsType = "none"; options = [ "bind" "ro" ]; };
    environment.systemPackages = [ pkgs.curl pkgs.dig pkgs.python3 ];
  };
  nodes.host = {
    virtualisation = { vlans = [ 1 2 ]; memorySize = 512; };
    networking = {
      useDHCP = false;
      firewall.enable = false;
      nftables.enable = true;
      bridges.br0.interfaces = [ "eth1" "eth2" ];
      interfaces = lib.genAttrs [ "eth1" "eth2" ] (_: { ipv4.addresses = lib.mkForce [ ]; ipv6.addresses = lib.mkForce [ ]; })
        // { br0.ipv4.addresses = [ { address = "10.77.0.3"; prefixLength = 24; } ]; };
    };
    environment.systemPackages = [ pkgs.python3 ];
    # The services as they are for Proxmox, with this system's paths and a stand-in for `qm`.
    environment.etc."units".source = pkgs.runCommand "units" { } ''
      mkdir $out; cp ${./proxmox}/*.service $out; chmod u+w $out/*
      sed -i 's#/usr/sbin/nft#${pkgs.nftables}/bin/nft#g; s#/usr/bin/sleep#${pkgs.coreutils}/bin/sleep#g; s#/usr/bin/timeout#${pkgs.coreutils}/bin/timeout#g; s#/usr/bin/systemctl#${pkgs.systemd}/bin/systemctl#g; s#/usr/sbin/qm#${qm}#g' $out/*
    '';
    services.nginx = { enable = true; virtualHosts.default.locations."/".return = "200 host"; };
    environment.etc."vesper-tv/host-wall.nft".text = builtins.replaceStrings [ "\"tap120i0\"" "bc:24:11:00:00:78" ] [ "\"eth1\"" mac ] (builtins.replaceStrings [ "9.9.9.9, 1.1.1.1" ] [ "203.0.113.53" ] (builtins.readFile ./proxmox/host-wall.nft));
  };
  nodes.world = {
    virtualisation = { cores = 8; memorySize = 5120; vlans = [ 2 ]; diskSize = 2048; };
    networking = static "10.77.0.1" // { firewall.enable = false; };
    systemd.services.places = {
      wantedBy = [ "multi-user.target" ];
      after = [ "network.target" ];
      path = [ pkgs.iproute2 pkgs.nftables ];
      serviceConfig = { Type = "oneshot"; RemainAfterExit = true; };
      script = ''
        for a in 10.77.0.110 10.77.0.53; do ip addr add $a/24 dev eth1; done
        ip link add places type dummy; ip link set places up
        for a in 203.0.113.10 203.0.113.20 203.0.113.53 203.0.113.98 203.0.113.99 192.168.7.7 172.16.0.5 100.64.0.9 169.254.169.254 198.18.0.1; do ip addr add $a/32 dev places; done
        # The internet is some routers away. The home's own public address is not: .99 is the router itself, .98 stands for a
        # port that it forwards to a container on a machine at home.
        nft -f - <<END
        table ip far {
        chain out {
          type filter hook output priority mangle;
          ip saddr { 203.0.113.10, 203.0.113.20, 203.0.113.53 } ip ttl set 58
          ip saddr 203.0.113.98 ip ttl set 62
        }
        }
        END
      '';
    };
    services.dnsmasq = {
      enable = true;
      resolveLocalQueries = false;
      settings = { no-resolv = true; address = [ "/site.test/203.0.113.10" "/vesper.test/203.0.113.20" "/inside.test/10.77.0.1" "/youtube.com/203.0.113.10" "/doubleclick.net/203.0.113.10" "/google-analytics.com/203.0.113.10" ]; };
    };
    fonts.packages = [ pkgs.dejavu_fonts ];
    environment.systemPackages = [ pkgs.nodejs pkgs.python3 ];
  };
  testScript = ''
    import json
    FORBIDDEN = json.loads('${builtins.toJSON forbidden}')
    start_all()
    host.wait_for_unit("nginx.service")
    host.succeed("mkdir -p /run/systemd/system && cp /etc/units/* /run/systemd/system && systemctl daemon-reload && systemctl start vesper-tv-machine")
    host.succeed("nft list table bridge vesper_tv && nft list table inet vesper_tv && nft list table arp vesper_tv && systemctl is-active vesper-tv-wall && grep -x 'start 120' /run/qm")
    tv.wait_for_unit("vesper-tv-agent.service")
    print(tv.succeed("ip -br addr; ip route"))
    world.wait_for_unit("places.service")
    world.wait_for_unit("dnsmasq.service")
    print("idle:", tv.succeed("free -m; systemctl show -p MemoryPeak vesper-tv-agent; df -h / /run | cat"))

    world.succeed("mkdir -p /w /shots")
    def call():
        tv.succeed("systemd-run --unit=meter ${meter}")
        world.succeed("cp -r ${web} /w/web && chmod -R u+w /w")
        world.succeed("printf %s '${token}' > /w/token")
        status, out = world.execute(
            "cd /w/web && HOME=/tmp TV_MACHINE=1 TV_TOKEN_FILE=/w/token TV_SERVER_IP=10.77.0.110 TV_DOOR_IP=203.0.113.20 E2E_UDP_PORT=40000 TV_PAGE=http://site.test/ "
            "TV_SHOTS=/shots ${lib.optionalString (video != null) "TV_FILE=film.${lib.last (lib.splitString "." video)} "}"
            "E2E_CHROMIUM=${lib.getExe pkgs.chromium} VESPER_SERVER_BIN=${server}/bin/vesper-server timeout 420 node e2e/tv-browser.mjs 2>&1 | grep -v INFO", timeout=450)
        print(out)
        print("the viewers' machine:", world.succeed("cat /proc/loadavg; nproc"))
        world.copy_from_vm("/shots")
        print(tv.succeed("journalctl -u vesper-tv-agent -u vesper-tv-stage -o cat | grep -vE 'dbus|xkbcomp|symbol map' | tail -60"))
        rows = [list(map(int, l.split())) for l in tv.succeed("cat /run/meter").splitlines()]
        used = [(r[0] - r[1]) // 1024 for r in rows]
        busy = []
        for a, b in zip(rows, rows[1:]):
            d = [y - x for x, y in zip(a[2:], b[2:])]
            busy.append(100 * (sum(d) - d[3] - d[4]) / max(1, sum(d)))
        print(f"machine: ${toString cores} cores, {rows[0][0] // 1024} MB; memory used: {used[0]} MB idle, {max(used)} MB at the peak, least available {min(r[1] for r in rows) // 1024} MB")
        print("processor, % of all cores, each second:", " ".join(f"{b:.0f}" for b in busy))
        if "a 1080p film" in out:
            film = busy[-22:-5]  # the test measures the film for its last 15 s or so
            print(f"processor while the film plays: {sum(film) / len(film):.0f}% on average, {max(film):.0f}% at most")
        if "PASS" not in out:
            # A failed build keeps no files: the last picture goes to the log.
            print("PICTURE " + world.execute("base64 -w0 /shots/failed.jpg")[1])
            print(tv.execute("systemd-run --quiet --pipe --uid=tv-browser -- curl -sv -m 3 http://site.test/ 2>&1 | head -20; cat /etc/resolv.conf; ls -la /etc/fonts; nft list ruleset | grep counter")[1])
        assert "e2e tv-browser: PASS" in out, "the end to end test failed"
        tv.wait_until_fails("pgrep -u tv-browser", timeout=6)
    if ${if call then "True" else "False"}:
        call()

    # The agent itself, and what broke out of the browser stops the program that the agent speaks to, or the screen. The end of the call
    # still ends all of it.
    for says, stopped in [("close", "vesper-tv (stage|page)"), ("orders", "vesper-tv (stage|page)"), ("close", "Xvfb"), ("close", "vesper-tv|Xvfb|pulseaudio|[c]hromium")]:
        world.succeed(f"rm -f /run/go /run/said; systemd-run --unit=says ${pkgs.python3.withPackages (p: [ p.websockets ])}/bin/python3 ${server-says} {says}")
        tv.wait_until_succeeds("pgrep -u tv-browser -f 'type=[r]enderer'", timeout=40)
        tv.sleep(4)
        tv.succeed(f"pkill -STOP -u tv-browser -f '{stopped}'")
        world.succeed("touch /run/go")
        tv.wait_until_succeeds("test ! -e /run/tv-page && test ! -e /run/vesper-tv && ! pgrep -u tv-browser", timeout=20)
        world.succeed("systemctl stop says")
        print(f"{says}, with {stopped} stopped: all of it ends: ok")

    # The users of the machine.
    def curl(user, url):
        return tv.execute(f"systemd-run --quiet --pipe --uid={user} -- curl -s -o /dev/null -m 3 {url}")[0] == 0
    world.succeed("systemd-run --unit=web80 ${pkgs.python3}/bin/python3 -m http.server 80 -d /shots")
    world.wait_for_open_port(80)
    world.wait_until_succeeds("curl -sf http://203.0.113.10/ -o /dev/null")
    assert curl("tv-browser", "http://site.test/"), "the browser has no internet"
    assert not curl("tv-agent", "http://site.test/"), "the agent reaches the internet"
    for a in FORBIDDEN:
        assert not curl("tv-browser", f"http://{a}/"), f"the browser reaches {a}"
        assert not curl("tv-agent", f"http://{a}/"), f"the agent reaches {a}"
    assert not curl("tv-browser", "http://inside.test/"), "a public name that points inside gets in"
    tv.fail("systemd-run --quiet --pipe --uid=tv-browser -- dig +time=2 +tries=1 @10.77.0.53 site.test")
    print("the browser's user gets nowhere private: ok")
    tv.fail("systemd-run --quiet --pipe --uid=tv-browser -- cat /etc/tv-token")
    tv.fail("systemd-run --quiet --pipe --uid=tv-browser -- cat /run/credentials/vesper-tv-agent.service/token")
    tv.fail("journalctl | grep -F '${token}'")
    tv.fail("ss -Hltn | grep .")
    print("the token stays with the agent, nothing listens: ok")

    # What broke out of the browser's sandbox ends with its page, also in a session of its own.
    tv.succeed("systemd-run --unit=screen7 --uid=tv-browser -- ${pkgs.xvfb}/bin/Xvfb :7 -screen 0 640x480x24 -ac -nolisten tcp")
    tv.wait_until_succeeds("test -S /tmp/.X11-unix/X7")
    tv.succeed("systemd-run --unit=on --uid=tv-agent -- ${lib.getExe pkgs.python3} ${guard}")
    tv.wait_until_succeeds("test -S /run/vesper-tv/stage", timeout=10)
    ask = "--uid=tv-browser -- ${lib.getExe pkgs.python3} ${hold} http://site.test/"
    tv.succeed(f"systemd-run --unit=hold {ask}")
    tv.wait_until_succeeds("journalctl -u hold -o cat | grep 'page:.*up'", timeout=20)
    group = tv.succeed("systemctl list-units 'vesper-tv-page@*' --plain --no-legend | awk '{print $1}' | xargs systemctl show -p ControlGroup --value").strip()
    tv.succeed(f"sh -c 'echo $$ > \"/sys/fs/cgroup{group}/cgroup.procs\" || exit; exec setsid -f setpriv --reuid=901 --clear-groups sleep 7777 >/dev/null 2>&1'")
    tv.sleep(3)
    tv.succeed("pgrep -f '[s]leep 7777' && pgrep -u tv-browser -f '[c]hromium'")
    for to in [group, "/system.slice/vesper-tv-stage.service"]:
        tv.succeed(f"test -e '/sys/fs/cgroup{to}/cgroup.procs'")
        tv.fail(f"systemd-run --quiet --pipe --uid=tv-browser -- test -w '/sys/fs/cgroup{to}/cgroup.procs'")
    assert "up" not in tv.succeed(f"timeout 5 systemd-run --quiet --pipe {ask} 2>&1 || true"), "a page can start a second one"
    tv.succeed("systemctl stop hold")
    tv.wait_until_fails("pgrep -f '[s]leep 7777'", timeout=6)
    tv.fail("pgrep -u tv-browser -f '[c]hromium'")
    tv.succeed("test ! -e /run/tv-page")
    print("a page ends with all that it started: ok")

    # What broke out stops all that runs as its user, the page's and the stage's own programs too. The agent letting go still ends it.
    tv.fail("systemd-run --quiet --pipe --uid=tv-browser -- ${lib.getExe pkgs.python3} ${guard}")
    tv.succeed(f"systemd-run --unit=hold2 {ask}")
    tv.wait_until_succeeds("journalctl -u hold2 -o cat | grep 'page:.*up'", timeout=20)
    tv.succeed("systemd-run --quiet --pipe --uid=tv-browser -- ${pkgs.bash}/bin/sh -c '! ${pkgs.coreutils}/bin/kill -STOP $(${pkgs.systemd}/bin/systemctl show -p MainPID --value vesper-tv-guard)'")
    tv.succeed("pkill -STOP -u tv-browser -f 'vesper-tv (page|stage)|[c]hromium'")
    tv.succeed("systemctl stop hold2")
    tv.sleep(3)
    tv.succeed("ps -o stat= -C vesper-tv | grep -c T | grep -x 2 && pgrep -u tv-browser -f '[c]hromium'")  # it does not end by itself
    tv.succeed("systemctl stop on")
    tv.wait_until_succeeds("test ! -e /run/tv-page && test ! -e /run/vesper-tv", timeout=6)
    tv.fail("pgrep -u tv-browser -f 'vesper-tv|[c]hromium'")
    tv.succeed("systemd-run --unit=on2 --uid=tv-agent -- ${lib.getExe pkgs.python3} ${guard}")
    tv.wait_until_succeeds("test -S /run/vesper-tv/stage", timeout=10)
    tv.succeed(f"systemd-run --unit=hold3 {ask}")
    tv.wait_until_succeeds("journalctl -u hold3 -o cat | grep 'page:.*up'", timeout=20)
    tv.succeed("systemctl stop on2")
    tv.wait_until_succeeds("test ! -e /run/tv-page && test ! -e /run/vesper-tv", timeout=6)
    tv.succeed("systemctl stop screen7")
    print("a frozen page ends too, and the next one opens: ok")

    # The holder's address bar goes past the vote, so what it is told to open meets the program's rules and the policy again.
    asked = lambda path: int(world.succeed(f"journalctl -u web80 -o cat | grep -c 'GET {path}' || true"))
    tv.succeed("systemd-run --unit=screen7b --uid=tv-browser -- ${pkgs.xvfb}/bin/Xvfb :7 -screen 0 1920x1080x24 -ac -nolisten tcp")
    tv.wait_until_succeeds("test -S /tmp/.X11-unix/X7")
    tv.succeed("systemd-run --unit=on3 --uid=tv-agent -- ${lib.getExe pkgs.python3} ${guard}")
    tv.wait_until_succeeds("test -S /run/vesper-tv/stage", timeout=10)
    def steer(*to, first="http://site.test/"):
        return json.loads(tv.succeed("systemd-run --quiet --pipe --uid=tv-browser -- ${lib.getExe pkgs.python3} ${steer} " + " ".join(f"'{t}'" for t in [first, *to])))
    tabs = steer("http://site.test/second", "file:///etc/passwd", "chrome://settings", "javascript:1", "../etc/passwd", "http://youtube.com/watchme", "http://10.77.0.1/home")
    print(tabs)
    assert asked("/second") == 1 and asked("/watchme") == 0 and asked("/home") == 0, "the address bar opens what is blocked"
    assert [t["url"] for t in tabs] == ["http://site.test/", "http://site.test/second", "http://youtube.com/watchme", "http://10.77.0.1/home"], "an address that is no website got to Chromium"
    assert len(steer(*[f"http://site.test/n{i}" for i in range(12)])) == 5, "the cap does not hold"
    print("the address bar opens nothing that is blocked: ok")

    # The ad blocker, from the first page of a new profile, and in a new tab. Then the same without it: the ads are there.
    world.succeed("cp ${ads} /shots/ads.html")
    def ads(n):
        """What two tabs asked for and showed, the seconds to the first page, and the memory with it on, in MB."""
        tabs = steer(f"http://site.test/ads.html?{n}b", first=f"http://site.test/ads.html?{n}a")
        assert [t["url"] for t in tabs] == [f"http://site.test/ads.html?{n}{t}" for t in "ab"], f"other tabs than the two: {tabs}"
        lines = world.succeed("journalctl -u web80 -o cat")
        got = {what: sum(f"{what}{n}{t} " in lines for t in "ab") for what in ["server.js?ad", "collect?tracker", "path.gif?ad", "content.js?own"]}
        took, memory = [], []
        for i in range(5):
            start = float(world.succeed("date +%s.%N"))
            tv.succeed(f"systemd-run --unit=timed --uid=tv-browser -- ${lib.getExe pkgs.python3} ${hold} http://site.test/ads.html?{n}t{i}")
            world.wait_until_succeeds(f"journalctl -u web80 -o cat | grep -F 'ads.html?{n}t{i} '", timeout=20)
            took.append(float(world.succeed(f"journalctl -u web80 -o short-unix | grep -F 'ads.html?{n}t{i} ' | head -1 | cut -d' ' -f1")) - start)
            tv.sleep(5)
            memory.append(int(tv.succeed("awk '/MemTotal/ {t=$2} /MemAvailable/ {print int((t-$2)/1024)}' /proc/meminfo")))
            tv.succeed("systemctl stop timed")
            tv.wait_until_succeeds("test ! -e /run/tv-page", timeout=6)
        return got, [t["title"] for t in tabs], sorted(took)[2], sorted(memory)[2]
    nothing = {"server.js?ad": 0, "collect?tracker": 0, "path.gif?ad": 0, "content.js?own": 2}
    got, titles, took, memory = ads("with")
    print(f"with the ad blocker: {got}, {titles}; first page after {took:.2f} s, {memory} MB used in the machine")
    assert got == nothing and titles == ["content true, ad false"] * 2, "an ad came through, or the page's own content did not"
    tv.succeed("mkdir -p /run/plain /run/systemd/system/vesper-tv-page@.service.d && cp ${../policy.json} /run/plain/vesper-tv.json && mount --bind /run/plain /etc/chromium/policies/managed")
    tv.succeed("printf '[Service]\nUnsetEnvironment=VESPER_TV_PROFILE\n' > /run/systemd/system/vesper-tv-page@.service.d/plain.conf && systemctl daemon-reload")
    got, titles, took, memory = ads("without")
    print(f"without it: {got}, {titles}; first page after {took:.2f} s, {memory} MB used in the machine")
    assert got == {what: 2 for what in nothing} and titles == ["content true, ad true"] * 2, "without the blocker there is no ad either: this proves nothing"
    tv.succeed("umount /etc/chromium/policies/managed && rm -r /run/systemd/system/vesper-tv-page@.service.d && systemctl daemon-reload")
    tv.succeed("systemctl stop on3 screen7b")
    tv.wait_until_succeeds("test ! -e /run/tv-page && test ! -e /run/vesper-tv", timeout=6)
    print("ads and trackers do not load, and the page's own content does: ok")

    # The browser's own rules, with the same user, policy and first profile. What a page shows is told by its screen: the page Chromium puts in
    # place of a forbidden one has no address on it, so all of them look the same.
    tv.succeed("systemd-run --unit=screen --uid=tv-browser -- ${pkgs.xvfb}/bin/Xvfb :9 -screen 0 1280x720x24 -nolisten tcp")
    def screen(url):
        tv.succeed("systemd-run --quiet --pipe --uid=tv-browser -- ${pkgs.bash}/bin/sh -c '${pkgs.coreutils}/bin/cp -r ${adblock}/profile /tmp/h && ${pkgs.coreutils}/bin/chmod -R u+w /tmp/h/Default/[!E]* /tmp/h/Default/Extension\ * /tmp/h/Default /tmp/h'")
        tv.succeed(f"systemd-run --unit=page --collect --uid=tv-browser -E HOME=/tmp/h -E DISPLAY=:9 -- ${lib.getExe pkgs.chromium} --kiosk --no-first-run --ozone-platform=x11 --window-size=1280,720 --user-data-dir=/tmp/h -- '{url}'")
        tv.sleep(5)
        seen = tv.succeed("systemd-run --quiet --pipe --uid=tv-browser -E DISPLAY=:9 -- ${pkgs.xwd}/bin/xwd -root -silent | sha256sum")
        tv.succeed("systemctl stop page; rm -rf /tmp/h")
        return seen
    blank = screen("about:blank")
    before = asked("/ ")
    open_page = screen("http://site.test/")
    assert asked("/ ") > before, "a website does not open"
    before = asked("/ ")
    blocked = screen("http://youtube.com/")
    assert asked("/ ") == before, "youtube.com opens"
    assert len({blank, open_page, blocked}) == 3, "the screen says nothing"
    blocker = tv.succeed("cat ${adblock}/id").strip()
    for bad in ["file:///etc/passwd", "file:///videos/../etc/passwd", "file:///videosx", "chrome://version", "view-source:http://site.test/", f"chrome-extension://{blocker}/dashboard.html", "https://chromewebstore.google.com/"]:
        assert screen(bad) == blocked, f"{bad} opens"
    assert screen("file:///videos/") not in [blank, blocked], "the videos do not open"
    world.succeed("head -c 1000 /dev/zero > /shots/thing.bin")
    screen("http://site.test/thing.bin")
    assert asked("/thing.bin") > 0, "the download was never asked for: this proves nothing"
    tv.fail("find /tmp /run /var /home -xdev -name '*thing*' | grep .")
    print("no files, no settings, no YouTube, no downloads: ok")

    # Someone broke out and is root: the machine's own rules are gone. The wall outside still holds.
    tv.succeed("nft flush ruleset")
    tv.succeed("sysctl -w net.ipv6.conf.all.disable_ipv6=0 net.ipv6.conf.eth1.disable_ipv6=0")
    def root(url):
        return tv.execute(f"curl -s -o /dev/null -m 3 {url}")[0] == 0
    assert root("http://203.0.113.10/"), "root has no internet: this proves nothing"
    for a in FORBIDDEN:
        assert not root(f"http://{a}/"), f"root reaches {a}"
    tv.fail("ping -c1 -W2 10.77.0.3")
    ping6 = "ping -6 -L -c2 -W2 ff02::1%eth1"  # everyone on the wire but this machine itself
    tv.fail(ping6)
    tv.fail("dig +time=2 +tries=1 @10.77.0.53 site.test")
    # Frames that a bridge hands to its host past its own rules.
    host.succeed("for i in all br0 eth1; do sysctl -w net.ipv4.conf.$i.rp_filter=0; done")  # the lax setting, with which it takes them
    host.succeed("systemd-run --unit=heard ${lib.getExe pkgs.python3} ${heard}")
    host.wait_until_succeeds("ss -Hlun | grep 9999")
    def heard():
        said = tv.succeed("python3 ${frames}")
        host.sleep(1)
        return sorted(map(int, host.succeed("cat /run/heard 2>/dev/null || true; rm -f /run/heard").split())), said
    assert heard() == ([], ""), "a frame to a reserved address reaches the host"
    # A router's word that a packet is too large does come in.
    tv.succeed("systemd-run --unit=udp ${lib.getExe pkgs.python3} ${udp}")
    tv.wait_until_succeeds("ss -Hun | grep 5555")
    tv.fail("ip route get 203.0.113.10 | grep mtu")
    world.succeed("python3 ${toolarge}")
    tv.wait_until_succeeds("ip route get 203.0.113.10 | grep 'mtu 1300'", timeout=5)
    # With another address of its own.
    tv.succeed("ip addr add 10.77.0.121/24 dev eth1")
    tv.fail("curl -s -m 3 --interface 10.77.0.121 http://203.0.113.10/")
    print("root in the machine gets nowhere private: ok")
    host.succeed("nft list table bridge vesper_tv | grep -E 'packets [1-9]'")

    # Someone on the host takes all rules away: the wall comes back by itself.
    for gone in ["flush ruleset", "delete table bridge vesper_tv", "delete table inet vesper_tv", "delete table arp vesper_tv"]:
        host.succeed(f"nft {gone} && sleep 3 && nft list table bridge vesper_tv && nft list table inet vesper_tv && nft list table arp vesper_tv && systemctl is-active vesper-tv-machine")
    assert not root("http://10.77.0.110/"), "the wall did not come back"
    # It cannot come back: the machine is stopped.
    host.succeed("mv /etc/vesper-tv/host-wall.nft /run/kept && nft flush ruleset && sleep 4")
    host.fail("systemctl is-active vesper-tv-machine")
    stopped = "test \"$(tail -n 1 /run/qm)\" = 'stop 120 --skiplock 1' && ! systemctl is-active 120.scope"
    host.succeed(stopped)
    # Stopping the wall stops the machine first.
    host.succeed("mv /run/kept /etc/vesper-tv/host-wall.nft && systemctl start vesper-tv-machine && test \"$(tail -n 1 /run/qm)\" = 'start 120'")
    host.wait_until_succeeds("systemctl is-active 120.scope", timeout=10)
    host.succeed("systemctl stop vesper-tv-wall")
    host.succeed(stopped)
    # Also when a backup has locked the machine, or Proxmox's own command hangs.
    for bad in ["locked", "stuck"]:
        host.succeed(f"touch /run/qm-{bad} && systemctl start vesper-tv-machine")
        host.wait_until_succeeds("systemctl is-active 120.scope", timeout=10)
        host.succeed("systemctl stop vesper-tv-wall")
        host.succeed(f"rm /run/qm-{bad}")
        host.succeed(stopped)
    print("the wall comes back, or the machine stops, also when it is locked: ok")

    # And it is the wall that does it.
    host.succeed("nft delete table bridge vesper_tv")
    for a in FORBIDDEN:
        assert root(f"http://{a}/"), f"{a} was never there: this proves nothing"
    tv.succeed(ping6)
    assert heard() == ([], ""), "the rules for reserved addresses do not work alone"
    host.succeed("nft delete table inet vesper_tv && nft delete table arp vesper_tv")
    came, said = heard()
    assert {2, 3, 14} <= set(came) and "ARP" in said, f"nothing ever came past the bridge: this proves nothing ({came}, {said})"
    print("without the wall it would: ok")
  '';
}
