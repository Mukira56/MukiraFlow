# Releasing

## One-time setup

The release workflow publishes to two places:

* the private repository's Releases (this repo);
* [Mukira56/MukiraFlow-releases](https://github.com/Mukira56/MukiraFlow-releases), which is public and
  hosts the update feed (`latest.json`) that the app checks.

This repository needs three Actions secrets:

| Secret | What it is | Set |
|---|---|---|
| `TAURI_SIGNING_PRIVATE_KEY` | Private key that signs app updates | Done |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | Its password | Done |
| `RELEASES_TOKEN` | Fine-grained token: **Contents: Read and write** on `MukiraFlow-releases` only | You |

To create `RELEASES_TOKEN`:

1. Go to GitHub → Settings → Developer settings → Fine-grained tokens → **Generate new token**.
2. Set **Repository access** to *Only select repositories* → `MukiraFlow-releases`.
3. Set **Permissions** → Repository → **Contents: Read and write**.
4. Store the token without it appearing on screen or in shell history:
   ```sh
   gh secret set RELEASES_TOKEN -R Mukira56/MukiraFlow
   ```
   Paste the token when asked.

Without `RELEASES_TOKEN`, releases still reach this repository, but the public feed is not updated.

### The signing key

The update signing key was generated on the Parrot laptop:

* `~/.tauri/mukiraflow-updater.key` is the private key;
* `~/.tauri/mukiraflow-updater.password` is its password;
* `~/.tauri/mukiraflow-updater.key.pub` is the public key, also in `tauri.conf.json`.

**Back up the private key and password somewhere safe and offline.** If they are lost, installed apps
can never accept another update: they refuse anything not signed with this key, and users would have
to reinstall by hand. If they leak, generate a new pair, put the new public key in `tauri.conf.json`,
replace both secrets, and ship that build to every user by hand.

## Making a release

1. Set `version` in `[workspace.package]` of the root `Cargo.toml`, e.g. `0.1.0-preview.3`. The
   desktop app takes its version from there. Commit it through a pull request.
2. Tag the merged commit with exactly that version, and push the tag:
   ```sh
   git tag v0.1.0-preview.3 && git push origin v0.1.0-preview.3
   ```
3. The **Release** workflow then:
   * builds the agent for Windows and Linux;
   * builds and signs the app (Windows installer, Linux AppImage), each with the agent inside;
   * writes `SHA256SUMS` and `latest.json`;
   * publishes everything to both repositories, with notes that open with which file to download;
   * deletes the older releases in both repositories, so each shows one release. Version tags stay in
     this repository. Installed apps are unaffected, because they read only the latest release's
     `latest.json`.

   It stops if the tag does not match the version.

Installed apps find the new version through **Check for updates**.
