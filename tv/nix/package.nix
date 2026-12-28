# The vesper-tv program. From the repo root: nix-build tv/nix/package.nix
{ pkgs ? import <nixpkgs> { } }:
let
  inherit (pkgs) lib;
  root = ../..;
in
pkgs.rustPlatform.buildRustPackage {
  pname = "vesper-tv";
  version = "3.3.0";
  src = lib.fileset.toSource {
    inherit root;
    fileset = lib.fileset.unions [
      ../src ../Cargo.toml ../Cargo.lock ../.cargo
      ../../Cargo.toml ../../crates/vesper-protocol ../../desktop/vendor ../../desktop/src/voice/layers.rs
    ];
  };
  cargoRoot = "tv";
  buildAndTestSubdir = "tv";
  cargoLock.lockFile = ../Cargo.lock;
  nativeBuildInputs = [ pkgs.rustPlatform.bindgenHook pkgs.pkg-config pkgs.cmake ];
  dontUseCmakeConfigure = true;
  buildInputs = [ pkgs.libopus ];
  env = {
    VPX_LIB_DIR = "${lib.getLib pkgs.libvpx}/lib";
    VPX_INCLUDE_DIR = "${lib.getDev pkgs.libvpx}/include";
    VPX_VERSION = pkgs.libvpx.version;
  };
  meta.mainProgram = "vesper-tv";
}
