# Starts the CD image (image.nix) in QEMU as docs/tv.md sets it up, with a seed disk and no login, and shows that by itself it
# reaches the one server it was built for with the seed's token. Needs KVM. From the repo root: nix-build tv/nix/image-test.nix
{ pkgs ? import ./nixpkgs.nix, memory ? 2048 }:
let
  image = import ./image.nix { inherit pkgs; url = "ws://203.0.113.110:443/ws/tv"; address = "10.77.0.110"; ip = "203.0.113.120/24"; gateway = "203.0.113.2"; };
  token = pkgs.lib.concatStrings (pkgs.lib.genList (_: "7e") 32);
  # Stands for the server: keeps the first bytes of a connection.
  listener = pkgs.writeShellScript "listener" "exec ${pkgs.coreutils}/bin/timeout 5 ${pkgs.coreutils}/bin/dd bs=4096 count=1 of=$ASKED 2>/dev/null";
in
pkgs.runCommand "vesper-tv-image-test" { requiredSystemFeatures = [ "kvm" ]; nativeBuildInputs = [ pkgs.qemu_kvm pkgs.e2fsprogs ]; } ''
  mkdir seed; printf %s ${token} > seed/token; chmod 400 seed/token
  mke2fs -q -t ext4 -L TVSEED -E root_owner=0:0 -d seed seed.img 8M
  debugfs -w -R "sif token uid 0" seed.img; debugfs -w -R "sif token gid 0" seed.img
  export ASKED=$PWD/asked; start=$(date +%s)
  timeout 120 qemu-kvm -cpu host -smp 2 -m ${toString memory} -nographic -monitor none -serial file:console -cdrom ${image}/iso/*.iso \
    -drive file=seed.img,format=raw,if=virtio,readonly=on \
    -netdev user,id=n,restrict=on,net=203.0.113.0/24,host=203.0.113.2,guestfwd=tcp:203.0.113.110:443-cmd:${listener} -device virtio-net-pci,netdev=n &
  for _ in $(seq 110); do [ -s asked ] && break; sleep 1; done
  took=$(( $(date +%s) - start )); sleep 3; kill %1; wait || true
  tail -n 5 console
  grep -q "^GET /ws/tv HTTP/1.1" asked && grep -qi "^authorization: Bearer ${token}" asked || { echo "it never asked for the server"; tail -n 60 console; exit 1; }
  ! grep -qE "login:|${token}" console || { echo "a login, or the token, on the console"; exit 1; }
  mkdir $out
  echo "the image starts and reaches its server after $took s; $(du -hL ${image}/iso/*.iso | cut -f1) image" | tee $out/result
''
