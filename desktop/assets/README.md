# Desktop assets fetched at build time

`twemoji/` holds the Twemoji pictures (72 px PNG) that `scripts/fetch-twemoji.sh --desktop` downloads. `build.rs` bundles
them into the app. They are not committed. Without them the app draws emoji with the system font. License and credit:
[THIRD_PARTY.md](../../THIRD_PARTY.md).
