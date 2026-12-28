# The TV's machine against a small world, in three VMs: `tv` runs module.nix, `host` is the bridge it hangs on with
# host-wall.nft, and `world` is everything else: the Vesper server with two people in Chromium (web/e2e/tv-browser.mjs), the
# home network, the tailnet, the metadata address and the public internet, all answering on port 80. Shows that the TV works
# through both walls, that a page's user gets nowhere private, and that root in the machine does not either. Prints memory,
# processor and delays. Needs KVM. From the repo root, after the usual release build and web build:
# `--arg call false` leaves the call out and only tries to get out.
#   nix-build tv/nix/test.nix --argstr repo $PWD [--argstr video "/path/to/film.webm"] [--arg cores 2] [--arg memory 2048]
{ pkgs ? import <nixpkgs> { }, repo, video ? null, cores ? 2, memory ? 2048, call ? true }:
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
  # An address of each kind of place the TV must not reach.
  forbidden = [ "10.0.0.2" "10.0.0.100" "10.0.0.110" "10.0.0.230" "192.168.7.7" "172.16.0.5" "100.64.0.9" "169.254.169.254" "198.18.0.1" "203.0.113.98" "203.0.113.99" ];
in
pkgs.testers.runNixOSTest {
  name = "vesper-tv";
  nodes.tv = { config, ... }: {
    imports = [ ./module.nix ];
    virtualisation = { inherit cores; memorySize = memory; vlans = [ 1 ]; };
    networking = static "10.0.0.120" // { defaultGateway = "10.0.0.2"; };
    systemd.network.links."10-tv" = { matchConfig.OriginalName = "eth1"; linkConfig.MACAddress = mac; };
    vesperTv = {
      server = { url = "ws://vesper.test:443/ws/tv"; address = "10.0.0.110"; };
      tokenFile = "/etc/tv-token";
      dns = [ "203.0.113.53" ];
      videos = "/videos";
      stats = true;
    };
    environment.etc."tv-token" = { text = token; mode = "0400"; };
    virtualisation.fileSystems."/videos" = { device = "${videos}"; fsType = "none"; options = [ "bind" "ro" ]; };
    environment.systemPackages = [ pkgs.curl pkgs.dig ];
  };
  nodes.host = {
    virtualisation = { vlans = [ 1 2 ]; memorySize = 512; };
    networking = {
      useDHCP = false;
      firewall.enable = false;
      nftables.enable = true;
      bridges.br0.interfaces = [ "eth1" "eth2" ];
      interfaces = lib.genAttrs [ "eth1" "eth2" ] (_: { ipv4.addresses = lib.mkForce [ ]; ipv6.addresses = lib.mkForce [ ]; })
        // { br0.ipv4.addresses = [ { address = "10.0.0.100"; prefixLength = 24; } ]; };
    };
    # The services as they are for Proxmox, with this system's paths and a `qm` that writes down what it is told.
    environment.etc."units".source = pkgs.runCommand "units" { } ''
      mkdir $out; cp ${./proxmox}/*.service $out; chmod u+w $out/*
      sed -i 's#/usr/sbin/nft#${pkgs.nftables}/bin/nft#g; s#/usr/bin/sleep#${pkgs.coreutils}/bin/sleep#g; s#/usr/sbin/qm#${pkgs.writeShellScript "qm" "echo $* >> /run/qm"}#g' $out/*
    '';
    services.nginx = { enable = true; virtualHosts.default.locations."/".return = "200 host"; };
    environment.etc."vesper-tv/host-wall.nft".text = builtins.replaceStrings [ "\"tap120i0\"" "bc:24:11:00:00:78" ] [ "\"eth1\"" mac ] (builtins.replaceStrings [ "9.9.9.9, 1.1.1.1" ] [ "203.0.113.53" ] (builtins.readFile ./proxmox/host-wall.nft));
  };
  nodes.world = {
    virtualisation = { cores = 8; memorySize = 5120; vlans = [ 2 ]; diskSize = 2048; };
    networking = static "10.0.0.2" // { firewall.enable = false; };
    systemd.services.places = {
      wantedBy = [ "multi-user.target" ];
      after = [ "network.target" ];
      path = [ pkgs.iproute2 pkgs.nftables ];
      serviceConfig = { Type = "oneshot"; RemainAfterExit = true; };
      script = ''
        for a in 10.0.0.110 10.0.0.230; do ip addr add $a/24 dev eth1; done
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
      settings = { no-resolv = true; address = [ "/site.test/203.0.113.10" "/vesper.test/203.0.113.20" "/inside.test/10.0.0.2" "/youtube.com/203.0.113.10" ]; };
    };
    fonts.packages = [ pkgs.dejavu_fonts ];
    environment.systemPackages = [ pkgs.nodejs ];
  };
  testScript = ''
    import json
    FORBIDDEN = json.loads('${builtins.toJSON forbidden}')
    start_all()
    host.wait_for_unit("nginx.service")
    host.succeed("mkdir -p /run/systemd/system && cp /etc/units/* /run/systemd/system && systemctl daemon-reload && systemctl start vesper-tv-machine")
    host.succeed("nft list table bridge vesper_tv && systemctl is-active vesper-tv-wall && grep -x 'start 120' /run/qm")
    tv.wait_for_unit("vesper-tv-stage.service")
    print(tv.succeed("ip -br addr; ip route"))
    world.wait_for_unit("places.service")
    world.wait_for_unit("dnsmasq.service")
    print("idle:", tv.succeed("free -m; systemctl show -p MemoryPeak vesper-tv-stage vesper-tv-agent; df -h / /run | cat"))

    world.succeed("mkdir -p /w /shots")
    def call():
        tv.succeed("systemd-run --unit=meter ${meter}")
        world.succeed("cp -r ${web} /w/web && chmod -R u+w /w")
        world.succeed("printf %s '${token}' > /w/token")
        status, out = world.execute(
            "cd /w/web && HOME=/tmp TV_MACHINE=1 TV_TOKEN_FILE=/w/token TV_SERVER_IP=10.0.0.110 TV_DOOR_IP=203.0.113.20 E2E_UDP_PORT=40000 TV_PAGE=http://site.test/ "
            "TV_SHOTS=/shots ${lib.optionalString (video != null) "TV_FILE=film.${lib.last (lib.splitString "." video)} "}"
            "E2E_CHROMIUM=${lib.getExe pkgs.chromium} VESPER_SERVER_BIN=${server}/bin/vesper-server timeout 260 node e2e/tv-browser.mjs 2>&1 | grep -v INFO", timeout=290)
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
    if ${if call then "True" else "False"}:
        call()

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
    tv.fail("systemd-run --quiet --pipe --uid=tv-browser -- dig +time=2 +tries=1 @10.0.0.230 site.test")
    print("the browser's user gets nowhere private: ok")
    tv.fail("systemd-run --quiet --pipe --uid=tv-browser -- cat /etc/tv-token")
    tv.fail("systemd-run --quiet --pipe --uid=tv-browser -- cat /run/credentials/vesper-tv-agent.service/token")
    tv.fail("journalctl | grep -F '${token}'")
    tv.fail("ss -Hltn | grep .")
    print("the token stays with the agent, nothing listens: ok")

    # The browser's own rules, with the same user and policy. What a page shows is told by its screen: the page Chromium puts in
    # place of a forbidden one has no address on it, so all of them look the same.
    tv.succeed("systemd-run --unit=screen --uid=tv-browser -- ${pkgs.xvfb}/bin/Xvfb :9 -screen 0 1280x720x24 -nolisten tcp")
    def screen(url):
        tv.succeed(f"systemd-run --unit=page --collect --uid=tv-browser -E HOME=/tmp/h -E DISPLAY=:9 -- ${lib.getExe pkgs.chromium} --kiosk --no-first-run --ozone-platform=x11 --window-size=1280,720 --user-data-dir=/tmp/h -- '{url}'")
        tv.sleep(5)
        seen = tv.succeed("systemd-run --quiet --pipe --uid=tv-browser -E DISPLAY=:9 -- ${pkgs.xwd}/bin/xwd -root -silent | sha256sum")
        tv.succeed("systemctl stop page; rm -rf /tmp/h")
        return seen
    asked = lambda path: int(world.succeed(f"journalctl -u web80 -o cat | grep -c 'GET {path}' || true"))
    blank = screen("about:blank")
    before = asked("/ ")
    open_page = screen("http://site.test/")
    assert asked("/ ") > before, "a website does not open"
    before = asked("/ ")
    blocked = screen("http://youtube.com/")
    assert asked("/ ") == before, "youtube.com opens"
    assert len({blank, open_page, blocked}) == 3, "the screen says nothing"
    for bad in ["file:///etc/passwd", "file:///videos/../etc/passwd", "file:///videosx", "chrome://version", "view-source:http://site.test/"]:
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
    tv.fail("ping -c1 -W2 10.0.0.100")
    ping6 = "ping -6 -L -c2 -W2 ff02::1%eth1"  # everyone on the wire but this machine itself
    tv.fail(ping6)
    tv.fail("dig +time=2 +tries=1 @10.0.0.230 site.test")
    # With another address of its own.
    tv.succeed("ip addr add 10.0.0.121/24 dev eth1")
    tv.fail("curl -s -m 3 --interface 10.0.0.121 http://203.0.113.10/")
    print("root in the machine gets nowhere private: ok")
    host.succeed("nft list table bridge vesper_tv | grep -E 'packets [1-9]'")

    # Someone on the host takes all rules away: the wall comes back by itself.
    host.succeed("nft flush ruleset && sleep 3 && nft list table bridge vesper_tv && systemctl is-active vesper-tv-machine")
    assert not root("http://10.0.0.110/"), "the wall did not come back"
    # It cannot come back: the machine is stopped.
    host.succeed("mv /etc/vesper-tv/host-wall.nft /run/kept && nft flush ruleset && sleep 4")
    host.fail("systemctl is-active vesper-tv-machine")
    host.succeed("test \"$(tail -n 1 /run/qm)\" = 'stop 120'")
    # Stopping the wall stops the machine first.
    host.succeed("mv /run/kept /etc/vesper-tv/host-wall.nft && systemctl start vesper-tv-machine && test \"$(tail -n 1 /run/qm)\" = 'start 120'")
    host.succeed("systemctl stop vesper-tv-wall && test \"$(tail -n 1 /run/qm)\" = 'stop 120'")
    print("the wall comes back, or the machine stops: ok")

    # And it is the wall that does it.
    host.succeed("nft delete table bridge vesper_tv")
    for a in FORBIDDEN:
        assert root(f"http://{a}/"), f"{a} was never there: this proves nothing"
    tv.succeed(ping6)
    print("without the wall it would: ok")
  '';
}
