# Desktop release keys

The desktop app takes an update only when the manifest and the build are signed with a key built into it
(`desktop/src/update.rs`, `KEYS`). From v2.4.0 it trusts two minisign (Ed25519) keys. A signature by either one is
enough.

| Key | Public half | Secret half | Key id |
| --- | --- | --- | --- |
| Release key | `desktop/package/minisign.pub` | the `DESKTOP_MINISIGN_KEY` Actions secret, nowhere else | `CAECAC4D7B753613` |
| Backup key | `desktop/package/minisign-backup.pub` | lab repo, sops: `secrets/release-keys.yaml`, key `vesper` > `desktop_minisign_backup` | `A6FCDF1EA0D3C1CC` |

Both were made on 2026-11-28 with `minisign -G -W` (no password; the secret is its own protection). The backup's
secret half is encrypted to Toby's two sops keys only (bawn and the laptop); no lab host can read it. The release
workflow never sees it unless it is set as the Actions secret (below).

The tests check both pairs: `desktop/tests/fixtures/release-key-check.json` was signed with the release key and
`backup-key-check.json` with the backup key, by `desktop/scripts/release-manifest.sh`, when each key was made. If a
test fails after a key change, the public file and the secret do not belong together.

## If the Actions secret is lost

Lost means deleted or overwritten, and nobody else has it. The installed apps still trust the backup key, so sign with
it.

1. On bawn, in `~/code/lab` (`git pull` first), put the backup key into the Actions secret. It goes from sops to `gh`
   through a pipe and never lands in a file:

   ```sh
   nix run nixpkgs#sops -- -d --extract '["vesper"]["desktop_minisign_backup"]' secrets/release-keys.yaml \
     | gh secret set DESKTOP_MINISIGN_KEY --repo Toby-Faucher/vesper
   ```

2. Cut the release as usual ([versions.md](versions.md#how-a-release-is-cut)). `release-manifest.sh` signs with the
   secret and checks each signature against both public files, so the job passes with the backup key.
3. The backup key is now the one in use, and there is no spare. Make a new backup in the next release: follow
   "Retire a key" below with the lost key as the old key.

If the secret may have leaked rather than been lost, do the same and retire the leaked key in that same release.

## Retire a key

An app checks a release against the keys of the version it runs, not the one it downloads. So a release must be
signed with a key the installed apps trust, and it sets the keys that later releases may use. To retire one key, keep
the other as the release key and make a new backup:

1. Make the new pair on bawn, in a folder in `/dev/shm` (memory only):
   `nix run nixpkgs#minisign -- -G -W -p new.pub -s new.key`.
2. In one pull request:
   - `desktop/package/minisign.pub` holds the key that stays. If the backup is the one that stays, move
     `minisign-backup.pub` there and rename `backup-key-check.json` (and its `.minisig`) to `release-key-check.json`.
   - `desktop/package/minisign-backup.pub` gets `new.pub`.
   - Sign the new backup's fixture: four files with the text `test build <name>\n` (the names are in
     `desktop/scripts/release-manifest.sh`), then `desktop/scripts/release-manifest.sh <folder> 0.0.1 new.key`. Copy
     `vesper-desktop.json` and its `.minisig` to `desktop/tests/fixtures/backup-key-check.json` and `.json.minisig`.
     The release key's fixture is never signed again, so its secret never has to leave the Actions secret.
   - Update the table above and the key line in "Check the backup" (the last line of `minisign-backup.pub`).
3. Store the new secret in the lab repo, `secrets/release-keys.yaml`, through a variable:
   `sops set secrets/release-keys.yaml '["vesper"]["desktop_minisign_backup"]' "$(jq -Rs . < new.key)"`, then commit
   and push there. Shred the plain file (`shred -u new.key`). Run "Check the backup" below.
4. The Actions secret holds the key that stays (if that is the old backup, set it as in "If the Actions secret is
   lost").
5. Release that version. Apps that update to it trust only the key that stayed and the new backup.

Apps that have not updated still trust the retired key until they do: there is no way to take it back from them. A
leaked key stays usable against those apps, so say so in the release notes and ask people to update.

Never ship a pair whose two secrets you have not both stored and checked. Losing both strands every installed app:
people must then download the app by hand.

## Check the backup

Signs a small file with the stored backup key and checks it against the backup's public key (the last line of
`desktop/package/minisign-backup.pub`). Run it on bawn; nothing is written outside `/dev/shm`, and the folder is
shredded after.

```sh
cd ~/code/lab && d=$(mktemp -d /dev/shm/vk.XXXXXX) && (umask 077 &&
  nix run nixpkgs#sops -- -d --extract '["vesper"]["desktop_minisign_backup"]' secrets/release-keys.yaml > "$d/k" &&
  echo check > "$d/t" && nix run nixpkgs#minisign -- -S -s "$d/k" -m "$d/t" &&
  nix run nixpkgs#minisign -- -V -P RWTMwdOgHt/8pubvUT4XK6tUsZruDkbfdFB42PnIVKol9//uV5+HumP8 -m "$d/t");
  shred -u "$d"/*; rmdir "$d"
```

It prints `Signature and comment signature verified` when the stored secret matches the key built into the app.
