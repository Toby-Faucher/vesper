# The TV's ad blocker: uBlock Origin Lite as its authors release it, less the four pages of its own that it lets websites open. Two
# things come out: `policy.json`, the browser's policy with this one extension forced in, and `profile`, what each page's new profile
# starts as. Its filter lists are inside the release, so they are as old as the version here: take the newest one before each new image.
#   gh api repos/uBlockOrigin/uBOL-home/releases/latest --jq '.tag_name, (.assets[] | select(.name | endswith("chromium.zip")) | .digest)'
{ pkgs ? import ../nixpkgs.nix }:
let
  inherit (pkgs) lib;
  version = "2026.1228.1533";
  release = pkgs.fetchurl {
    url = "https://github.com/uBlockOrigin/uBOL-home/releases/download/${version}/uBOLite_${version}.chromium.zip";
    sha256 = "df2da56b58a3322df722771caad81fdf334a482f44254f9f010956d978a7daf0";
  };
  # The authors' default lists, and the cookie banners: each start of the TV is a new visitor, so every site asks again.
  more = [ "annoyances-cookies" ];
  lists = [ "ublock-filters" "easylist" "easyprivacy" "pgl" "ublock-badware" "urlhaus-full" ] ++ more;
  tools = [ pkgs.bubblewrap pkgs.xvfb pkgs.jq pkgs.unzip pkgs.openssl pkgs.python3 ];
  # Fonts and a home, as Chromium wants them.
  setup = "export HOME=$TMPDIR/home FONTCONFIG_FILE=${pkgs.makeFontsConf { fontDirectories = [ pkgs.dejavu_fonts ]; }}; mkdir -p $HOME";
  # The package Chromium installs from. Its key is made here and thrown away with the build, so nobody can sign another version of it.
  package = pkgs.runCommand "ubol-${version}" { nativeBuildInputs = tools; } ''
    ${setup}
    mkdir -p $out ext; unzip -q ${release} -d ext; chmod -R u+w ext
    jq '.web_accessible_resources |= map(select(all(.resources[]; endswith(".html") and startswith("/") | not)))' ext/manifest.json > m
    [ "$(jq '.web_accessible_resources | length' m)" = 1 ] || { echo "its manifest has changed: look at what websites can open"; exit 1; }
    mv m ext/manifest.json
    openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out key.pem 2>/dev/null
    openssl pkey -in key.pem -pubout -outform DER | sha256sum | head -c 32 | tr 0-9a-f a-p > $out/id
    ${lib.getExe pkgs.chromium} --no-sandbox --headless --user-data-dir=$TMPDIR/p --pack-extension=$PWD/ext --pack-extension-key=$PWD/key.pem
    mv ext.crx $out/ubol.crx
    id=$(cat $out/id)
    echo "<gupdate xmlns='http://www.google.com/update2/response' protocol='2.0'><app appid='$id'><updatecheck codebase='file://$out/ubol.crx' version='${version}'/></app></gupdate>" > $out/update.xml
    jq --arg id "$id" --arg from "file://$out/update.xml" '.ExtensionInstallForcelist = ["\($id);\($from)"] | .URLBlocklist += ["chrome-extension://\($id)"]' \
      ${../../policy.json} > $out/policy.json
  '';
in
pkgs.runCommand "vesper-tv-adblock" { nativeBuildInputs = tools; passthru = { inherit package; }; } ''
  ${setup}
  mkdir -p $out etc/chromium/policies/managed; ln -s ${package}/policy.json $out/policy.json; ln -s ${package}/id $out/id
  # Without the rule that nobody opens the blocker's own pages: it is set up from one.
  jq '.URLBlocklist |= map(select(startswith("chrome-extension:") | not))' ${package}/policy.json > etc/chromium/policies/managed/tv.json
  # /etc is closed in a build, and Chromium looks for its policy nowhere else.
  cp /etc/passwd /etc/group etc/
  Xvfb :7 -screen 0 1280x720x24 -nolisten tcp & sleep 1
  DISPLAY=:7 bwrap --dev-bind / / --bind $PWD/etc /etc python3 ${./profile.py} ${lib.getExe pkgs.chromium} $(cat $out/id) $PWD/made ${lib.concatStringsSep "," lists}
  kill %1
  # Only the blocker's own part of it. The package stays here, where it is only read, and each profile gets a link to it.
  mkdir -p $out/profile/Default; cd made/Default
  mv Extensions $out/extensions; ln -s $out/extensions $out/profile/Default/Extensions
  cp -r Preferences "Local Extension Settings" "Extension State" "Extension Scripts" "Service Worker" $out/profile/Default/
''
