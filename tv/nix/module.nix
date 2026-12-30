# The TV's machine (ADR 0023, docs/tv.md): a NixOS system that runs the TV's browser and nothing else. Two users: `tv-browser`
# runs the pages, `tv-agent` has the token. The firewall here goes by user. It is the first wall, not the only one: someone
# who gets root in here can take it down, so the machine's host needs its own (docs/tv.md, "The wall outside").
{ config, lib, pkgs, ... }:
let
  cfg = config.vesperTv;
  tv = pkgs.callPackage ./package.nix { inherit pkgs; };
  adblock = import ./adblock { inherit pkgs; };
  # Every IPv4 range that is not the public internet (IANA's special-purpose registry). IPv6 is off.
  private = "0.0.0.0/8, 10.0.0.0/8, 100.64.0.0/10, 127.0.0.0/8, 169.254.0.0/16, 172.16.0.0/12, 192.0.0.0/24, 192.168.0.0/16, 198.18.0.0/15, 224.0.0.0/3";
  uid = { browser = 901; agent = 902; }; # numbers in the rules: they are checked at build time, without the users
  common = {
    NoNewPrivileges = true;
    CapabilityBoundingSet = "";
    ProtectSystem = "strict";
    ProtectHome = true;
    RestrictSUIDSGID = true;
    LockPersonality = true;
    Restart = "always";
    RestartSec = 2;
  };
in
{
  options.vesperTv = {
    server = {
      url = lib.mkOption { type = lib.types.str; example = "wss://vesper.example/ws/tv"; description = "At its public address, port 443, as everyone's."; };
      address = lib.mkOption { type = lib.types.str; description = "The server's IPv4 address on this network, for the media only."; };
      mediaPort = lib.mkOption { type = lib.types.port; default = 40000; description = "The server's VESPER_UDP_BIND port."; };
    };
    tokenFile = lib.mkOption { type = lib.types.str; description = "A file that only root reads, with the token of `vesper-server tv-token`."; };
    dns = lib.mkOption { type = lib.types.listOf lib.types.str; default = [ "9.9.9.9" "1.1.1.1" ]; description = "Public resolvers: the home's own would answer for its private names."; };
    kbps = lib.mkOption { type = lib.types.ints.positive; default = 5000; };
    videos = lib.mkOption { type = lib.types.str; default = "/videos"; description = "The folder of videos. Mount it read-only."; };
    stats = lib.mkEnableOption "a line about the picture in the journal every 10 seconds";
  };

  config = {
    users.groups.vesper-tv = { };
    users.users.tv-browser = { isSystemUser = true; group = "vesper-tv"; uid = uid.browser; };
    users.users.tv-agent = { isSystemUser = true; group = "vesper-tv"; uid = uid.agent; };

    environment.etc."chromium/policies/managed/vesper-tv.json".source = "${adblock}/policy.json";
    fonts.packages = [ pkgs.dejavu_fonts pkgs.noto-fonts-cjk-sans pkgs.noto-fonts-color-emoji ];
    fonts.enableDefaultPackages = false;
    fonts.fontconfig.enable = true;
    boot.tmp.useTmpfs = true;
    systemd.tmpfiles.rules = [ "d /tmp/.X11-unix 1777 root root" ];

    systemd.services.vesper-tv-stage = {
      description = "Vesper TV: the screen, the sound and the browser";
      bindsTo = [ "vesper-tv-guard.service" ];
      after = [ "vesper-tv-guard.service" ];
      startLimitIntervalSec = 0;
      path = [ pkgs.xvfb pkgs.pulseaudio ];
      environment = {
        VESPER_TV_PAGES = "/run/vesper-tv-pages";
        VESPER_TV_VIDEOS = cfg.videos;
      };
      serviceConfig = common // {
        ExecStart = "${lib.getExe tv} stage";
        Restart = "no"; # the agent asks for a new one
        KillSignal = "SIGKILL"; # it keeps nothing
        User = "tv-browser";
        Group = "vesper-tv";
        UMask = "0007"; # the agent reads the screen's memory
        RuntimeDirectory = "vesper-tv";
        RuntimeDirectoryMode = "0750";
        ReadWritePaths = [ "/tmp" ];
      };
    };
    # What ends the two services of the browser's user: this one, which lasts as long as the agent's connection. They are bound to it, so
    # systemd kills them when it ends. Nothing here waits for a process that the browser's user could stop.
    systemd.sockets.vesper-tv-guard = {
      wantedBy = [ "sockets.target" ];
      listenStreams = [ "/run/vesper-tv-guard" ];
      socketConfig = { SocketUser = "tv-agent"; SocketMode = "0600"; };
    };
    systemd.services.vesper-tv-guard = {
      description = "Vesper TV: while the agent shows a page";
      wants = [ "vesper-tv-stage.service" ];
      startLimitIntervalSec = 0;
      serviceConfig = common // {
        ExecStart = "${lib.getExe tv} guard";
        Restart = "no";
        StandardInput = "socket";
        StandardOutput = "journal";
        StandardError = "journal";
        User = "tv-agent";
        Group = "vesper-tv";
        ProtectProc = "invisible";
        PrivateNetwork = true;
        OOMScoreAdjust = -500;
      };
    };
    # Each page is a service of its own, started by the stage's connection and ended with it. Its control group is systemd's: what
    # breaks out of Chromium's sandbox cannot leave it, and ends with the page. One at a time, so a page cannot keep itself
    # alive through another one that it started.
    systemd.sockets.vesper-tv-page = {
      wantedBy = [ "sockets.target" ];
      listenStreams = [ "/run/vesper-tv-pages" ];
      socketConfig = { Accept = true; MaxConnections = 1; SocketUser = "tv-browser"; SocketMode = "0600"; };
    };
    systemd.services."vesper-tv-page@" = {
      description = "Vesper TV: one page";
      bindsTo = [ "vesper-tv-guard.service" ];
      after = [ "vesper-tv-guard.service" ];
      environment = { VESPER_TV_CHROMIUM = lib.getExe pkgs.chromium; VESPER_TV_VIDEOS = cfg.videos; VESPER_TV_PROFILE = "${adblock}/profile"; };
      serviceConfig = common // {
        ExecStart = "${lib.getExe tv} page";
        Restart = "no";
        StandardInput = "socket";
        StandardOutput = "null";
        StandardError = "journal";
        User = "tv-browser";
        Group = "vesper-tv";
        # The profile, and /tmp: made for this page and deleted with it.
        RuntimeDirectory = "tv-page";
        RuntimeDirectoryMode = "0700";
        PrivateTmp = true;
        BindReadOnlyPaths = [ "/tmp/.X11-unix" ];
        KillSignal = "SIGKILL";
        # A page that eats the memory must not take the agent with it.
        MemoryMax = "75%";
        OOMPolicy = "continue";
        TasksMax = 1500;
      };
    };
    systemd.services.vesper-tv-agent = {
      description = "Vesper TV: sends the screen to the call";
      wantedBy = [ "multi-user.target" ];
      after = [ "vesper-tv-guard.socket" "network-online.target" "nftables.service" ];
      wants = [ "network-online.target" ];
      path = [ pkgs.pulseaudio ];
      environment = {
        VESPER_TV_GUARD = "/run/vesper-tv-guard";
        VESPER_TV_SERVER = cfg.server.url;
        VESPER_TV_TOKEN_FILE = "%d/token";
        VESPER_TV_KBPS = toString cfg.kbps;
        VESPER_TV_MEDIA = "${cfg.server.address}:${toString cfg.server.mediaPort}";
        VESPER_TV_VIDEOS = cfg.videos;
        SSL_CERT_FILE = "/etc/ssl/certs/ca-certificates.crt";
      } // lib.optionalAttrs cfg.stats { VESPER_TV_STATS = "1"; };
      serviceConfig = common // {
        ExecStart = "${lib.getExe tv} agent";
        User = "tv-agent";
        Group = "vesper-tv";
        LoadCredential = "token:${cfg.tokenFile}";
        ProtectProc = "invisible";
        ProtectKernelTunables = true;
        ProtectKernelModules = true;
        ProtectControlGroups = true;
        PrivateDevices = true;
        RestrictNamespaces = true;
        MemoryDenyWriteExecute = true;
        MemoryMin = "64M";
        OOMScoreAdjust = -500;
        # Picture and sound first, when a page uses all the processor.
        CPUWeight = 400;
      };
    };

    networking.firewall.enable = false; # the rules below take its place
    networking.enableIPv6 = false;
    networking.nameservers = cfg.dns;
    networking.nftables = {
      enable = true;
      ruleset = ''
        table inet tv {
          chain out {
            type filter hook output priority 0; policy drop;
            meta skuid ${toString uid.browser} jump browser
            oifname lo accept
            ct state established,related accept
            meta skuid ${toString uid.agent} ip daddr ${cfg.server.address} udp dport ${toString cfg.server.mediaPort} accept
            meta skuid { ${toString uid.agent}, 0 } ip daddr { ${lib.concatStringsSep ", " cfg.dns} } meta l4proto { tcp, udp } th dport 53 accept
            ip daddr { ${private} } drop
            meta skuid ${toString uid.agent} tcp dport 443 accept
          }
          chain browser {
            ip daddr { ${lib.concatStringsSep ", " cfg.dns} } meta l4proto { tcp, udp } th dport 53 accept
            ip daddr { ${private} } counter reject with icmp type admin-prohibited
            ip daddr ${cfg.server.address} counter reject
            tcp dport { 80, 443 } accept
            udp dport 443 accept
            counter reject
          }
          chain in {
            type filter hook input priority 0; policy drop;
            iifname lo accept
            ct state established,related accept
          }
          chain forward {
            type filter hook forward priority 0; policy drop;
          }
        }
      '';
    };

    # Nothing to log in to, nothing that updates itself, nothing kept: a restart is a new machine.
    services.openssh.enable = false;
    services.timesyncd.enable = false; # the host's clock (kvm-clock)
    # Each user looks names up itself, so the rules above know who asks.
    services.resolved.enable = false;
    services.nscd.enable = false;
    system.nssModules = lib.mkForce [ ];
    services.dbus.implementation = "broker";
    nix.enable = false;
    documentation.enable = false;
    security.sudo.enable = false;
    services.journald.storage = "volatile";
    services.journald.extraConfig = "RuntimeMaxUse=16M";
    boot.kernelParams = [ "transparent_hugepage=madvise" ];
    system.stateVersion = "26.05";
  };
}
