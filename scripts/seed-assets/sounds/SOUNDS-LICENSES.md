# Seed clips: sources and licenses

`scripts/seed-staging.py` uploads these four clips to a staging server's soundboard. They are test data for staging
only; the product ships no clips.

Each file is the MP3 preview Freesound serves for the sound, unchanged. Every sound is under
[CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/) (public domain dedication), as its Freesound page
said on 2026-11-29. CC0 needs no credit; the authors are listed anyway.

| File | Clip name | Source | Author | License | Length |
| --- | --- | --- | --- | --- | --- |
| `ta-da.mp3` | Ta-da | [Tada Fanfare A](https://freesound.org/people/plasterbrain/sounds/397355/) | plasterbrain | CC0 1.0 | 1.7 s |
| `sad-trombone.mp3` | Sad trombone | [horn_fail_wahwah_1.wav](https://freesound.org/people/TaranP/sounds/362206/) | TaranP | CC0 1.0 | 4.3 s |
| `ding.mp3` | Ding | [bell ding 1.wav](https://freesound.org/people/5ro4/sounds/611113/) | 5ro4 | CC0 1.0 | 2.5 s |
| `alarm.mp3` | Alarm | [Alarm](https://freesound.org/people/D.S.G./sounds/337168/) | D.S.G. | CC0 1.0 | 0.8 s |

The server's limits (`crates/vesper-protocol/src/sounds.rs`): at most 512 KiB and 5 s after trimming silence. The
largest file here is 96 KiB.
