# The machine as a CD image: it starts from it, keeps nothing on a disk, and a restart is a new machine. The token and the
# settings that differ per home are not in the image: they come on a second, tiny disk (docs/tv.md). From the repo root:
#   nix-build tv/nix/image.nix --argstr url wss://vesper.example/ws/tv --argstr address 10.77.0.110 --argstr ip 10.77.0.120/24 --argstr gateway 10.77.0.1
{ pkgs ? import ./nixpkgs.nix, url, address, ip, gateway, mediaPort ? 40000 }:
let
  inherit (pkgs) lib;
  machine = import (pkgs.path + "/nixos/lib/eval-config.nix") {
    system = pkgs.stdenv.hostPlatform.system;
    modules = [
      ./module.nix
      (pkgs.path + "/nixos/modules/installer/cd-dvd/iso-image.nix")
      (pkgs.path + "/nixos/modules/profiles/qemu-guest.nix")
      {
        vesperTv = { server = { inherit url address mediaPort; }; tokenFile = "/seed/token"; };
        # The seed: an ext4 or ISO disk labelled TVSEED with the file `token`. The videos: a disk labelled TVVIDEOS, if any.
        fileSystems."/seed" = { device = "/dev/disk/by-label/TVSEED"; fsType = "auto"; options = [ "ro" "nosuid" "nodev" "noexec" ]; };
        fileSystems."/videos" = { device = "/dev/disk/by-label/TVVIDEOS"; fsType = "auto"; options = [ "ro" "nosuid" "nodev" "noexec" "nofail" "x-systemd.device-timeout=5s" ]; };
        networking = {
          hostName = "vesper-tv";
          useDHCP = false;
          usePredictableInterfaceNames = false;
          interfaces.eth0.ipv4.addresses = [ { address = lib.head (lib.splitString "/" ip); prefixLength = lib.toInt (lib.last (lib.splitString "/" ip)); } ];
          defaultGateway = gateway;
        };
        # No way to log in, on the console too.
        users.allowNoPasswordLogin = true;
        services.getty.autologinUser = lib.mkForce null;
        systemd.services."getty@".enable = false;
        systemd.services."serial-getty@".enable = false;
        boot.kernelParams = [ "console=ttyS0" ];
        boot.supportedFilesystems = lib.mkForce [ "ext4" "iso9660" "squashfs" "tmpfs" "overlay" ];
        hardware.enableRedistributableFirmware = lib.mkForce false;
        isoImage = { makeEfiBootable = false; makeUsbBootable = false; squashfsCompression = "zstd -Xcompression-level 12"; volumeID = "VESPERTV"; };
        environment.defaultPackages = lib.mkForce [ ];
      }
    ];
  };
in
machine.config.system.build.isoImage
