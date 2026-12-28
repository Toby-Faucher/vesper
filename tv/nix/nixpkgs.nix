# The nixpkgs the TV's machine is built from, so the same commit gives the same machine whoever builds it. It also decides the age
# of Chromium and the kernel in it: take a newer commit of nixos-26.05 before each new image.
#   nix-prefetch-url --unpack https://github.com/NixOS/nixpkgs/archive/<commit>.tar.gz
import (fetchTarball {
  url = "https://github.com/NixOS/nixpkgs/archive/505a3d0ea1cff0c36bfe65abd7497257969d9071.tar.gz";
  sha256 = "sha256-e0jogXX42wvpUDI79vi/0GgBs1K/xAJu6daHdp/55ac=";
}) { }
