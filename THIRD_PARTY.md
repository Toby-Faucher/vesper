# Third-party material

Material from others that ships with Vesper, and its license. Code dependencies keep their own licenses; `cargo deny check
licenses` lists the allowed ones in `deny.toml`, and `web/package-lock.json` names each npm package's license.

## Twemoji

- **What:** the emoji pictures (SVG in the web app, 72 px PNG in the desktop app).
- **From:** [jdecked/twemoji](https://github.com/jdecked/twemoji) v17.0.3, the maintained fork of Twitter's Twemoji.
  `scripts/fetch-twemoji.sh` downloads it and checks its sha256. The pictures are not in this repository.
- **License:** graphics Copyright 2019 Twitter, Inc and other contributors, licensed under
  [CC-BY 4.0](https://creativecommons.org/licenses/by/4.0/). Code MIT. The license file is copied next to the pictures
  (`LICENSE-GRAPHICS`).
- **Changes:** none. The files are used as they are.
- **Credit in the apps:** Settings > Appearance, in the web app and the desktop app.

## uBlock Origin Lite

- **What:** the ad blocker in the browser of the TV's machine ([docs/tv.md](docs/tv.md#ads)). It is in the machine's CD image, not in
  the server, the web app or the desktop app.
- **From:** [uBlockOrigin/uBOL-home](https://github.com/uBlockOrigin/uBOL-home), the version and sha256 in `tv/nix/adblock/default.nix`,
  which downloads it. It is not in this repository.
- **License:** GPL-3.0. Its license file stays in the package. The filter lists in it keep their own licenses.
- **Changes:** four pages of its own that websites could open are taken off that list in its manifest. Whoever passes the image on passes
  this on too, with where the source is: the release's page and that file.

## DeepFilterNet3 model

- **From:** [Rikorose/DeepFilterNet](https://github.com/Rikorose/DeepFilterNet), fetched by `scripts/fetch-model.sh`.
- **License:** MIT or Apache-2.0.
