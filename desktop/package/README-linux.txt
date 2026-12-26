Vesper for Linux (early test build)

1. Unpack: tar xzf vesper-desktop-linux-x64.tar.gz, then run ./Vesper/install.sh. It installs Vesper for you alone,
   without root: the app in ~/.local/share/vesper, a link in ~/.local/bin, Vesper in your app menu with its icon, and
   vesper:// links (invites and rooms) opening in Vesper. Run it again from a newer tarball to update by hand, or
   ./Vesper/install.sh --uninstall to remove it. You can also skip it and run ./Vesper/vesper-desktop where it is.
   Or take vesper-desktop-linux-x64.AppImage instead: chmod +x it and run it. It is the same app in one file. It adds
   no menu entry or link handler by itself.
2. It needs the usual desktop libraries, which most distributions already have: Vulkan (vulkan-icd-loader and a
   Vulkan driver for your GPU), libxkbcommon, Wayland or X11, fontconfig, ALSA (PipeWire and PulseAudio work through
   it), libopus and libpipewire (for sharing your screen). On Arch: pacman -S vulkan-icd-loader libxkbcommon-x11 opus
   pipewire
3. Sign in with the server address (for example https://vesper.tfaucher.com), your username and your password.
   New here? Open your invite link and pick "Open in the desktop app", or make the account in the web app.
   Passkeys are only in the web app.
4. Push to talk works while a game has focus only under X11 (or a game running through XWayland). On a Wayland
   session the push to talk, mute and deafen keys work while the Vesper window has focus. To mute or deafen from
   anywhere on Wayland, bind a key in your desktop to a command of the running Vesper. In mango:
     bind=SUPER,F10,spawn,vesper-desktop --toggle-mute
     bind=SUPER,F11,spawn,vesper-desktop --toggle-deafen
   Tap the key: many desktops run the command again while a key is held.
5. Staying signed in needs a Secret Service keyring (GNOME Keyring or KWallet). Without one you sign in each time.
6. Lowering other apps while people talk (Settings > Voice, off by default) needs pactl, version 16 or newer. Most
   desktops with PulseAudio or PipeWire have it (Arch: libpulse; Debian and Ubuntu: pulseaudio-utils).

Updates: Vesper checks GitHub for a new version every few hours. It downloads a new version in the background and
keeps it only if it carries the release key's signature. Then it shows "Restart to update"; nothing is installed
until you click it. It replaces the app file (or the AppImage) and keeps the old one beside it as .old. If the new
version does not start, Vesper puts the old one back and does not offer that version again. A copy it can not replace
(a distribution or Flatpak package, or a folder you can not write to) only says that a new version is out.
Settings > Desktop app turns the check off.

The noise filter downloads about 8 MB the first time you join a call. Built on Ubuntu 24.04, so it needs glibc 2.39
or newer. This is a test build. Tell Toby what breaks.
