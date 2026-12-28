# The nixpkgs the TV's machine is built from, so the same commit gives the same machine whoever builds it. It also decides the age
# of Chromium and the kernel in it: take a newer commit of nixos-26.05 before each new image.
#   nix-prefetch-url --unpack https://github.com/NixOS/nixpkgs/archive/<commit>.tar.gz
import (fetchTarball {
  url = "https://github.com/NixOS/nixpkgs/archive/ab5c18fdedfc8f9bbc9d773f10a540790e2787a7.tar.gz";
  sha256 = "sha256-iKXCN36qYfBni+3nH4vAd98/kshoIsPB2S9mYWhma30=";
}) { }
