# Changelog - Verso (jellydn's modifications)

This fork, [jellydn/verso-inkwell](https://github.com/jellydn/verso-inkwell), is [ShaderCompilation/Verso](https://github.com/ShaderCompilation/Verso) with support for a Kindle without Amazon's powerd, such as a Kindle running the [Inkwell](https://github.com/pragyaangaur/inkwell) home screen. Upstream keeps this out of tree ([#118](https://github.com/ShaderCompilation/Verso/pull/118)), so the fork merges upstream `master` as it moves, and this file records each sync and every change that differs from upstream.

## [2026-12] - Kindle without powerd

### Base
Upstream Verso 0.6.8, ShaderCompilation/Verso@b788d6cd ("Mark the Kindle Scribe (2022) as tested").

### Added
- **Launcher starts where lipc is missing and `/mnt/us` is noexec** (`dist/kindle/verso/verso.sh`, `dist/launcher/shared.sh`). The awake check is skipped only when `lipc-get-prop` is not installed; the 120 s start timeout still covers a bad start. Where the userstore is mounted `noexec`, Verso runs from a copy in `/tmp`. `inkwell` is a known launch source. Fixes ShaderCompilation/Verso#102.
- **Runs without powerd** (`platform/kindle/own_sleep.rs`). When `lipc-wait-event` is not on `PATH`, the Kindle backend starts no lipc listeners and runs the Kobo sleep machine from the power button devices. A press that both PW4 devices report counts once, a hold suspends (the home screen owns power-off), and every resume wakes. It suspends with `mem`, turns the frontlight off before and on after through sysfs with a PW4 table measured in the stock UI, and keeps the awake state in memory. USB reads as unplugged.
- **Wi-Fi survives a sleep.** Where the home screen has a `wlan` script (Inkwell's `/usr/local/bin/wlan`), Verso runs `wlan down` before each suspend and `wlan up` after it, because the PW4's Broadcom driver does not survive a suspend while loaded. A `down` that fails skips that suspend.
- **Wi-Fi is read from `wlan0`** (`platform/wifi/mod.rs`). There is no wifid, so Wi-Fi reads as on while `wlan0` is up. Verso never switches it; the home screen's Wi-Fi app does.
- **MOBI books** (`library/mobi.rs`). The library lists `.mobi` files, with title, authors, language, description, subjects and cover read from the EXTH records, and crengine opens them. A DRM-protected MOBI shows the DRM notice. Language detection samples PalmDOC text. Web uploads accept MOBI; OPDS catalogues still offer only the formats they did. AZW3 and KFX are still unsupported. Refs ShaderCompilation/Verso#150.
- **Settings → Display → Sleep after**: 5, 10, 15, 30 or 60 minutes, 15 by default. Shown only where Verso runs sleep itself.

### Tested
Kindle Paperwhite 4, firmware 5.18.1, under Inkwell: start from home, page turns, frontlight, sleep and wake on the button and on Sleep after, Wi-Fi back after the wake, progress sync, dictionary downloads, and exit to home.

### Known gaps
- `verso-mdns` still runs from the noexec userstore. It does not stop the reader.
- The frontlight table is PW4-only. A PW3 is untested.
- Once, a first sleep stayed on the sleep screen for more than a minute before the suspend. It has not happened again.

### Releases
- [v0.6.8-inkwell-poc2](https://github.com/jellydn/verso-inkwell/releases/tag/v0.6.8-inkwell-poc2), unsigned, with no `latest.json`, so Verso's own updater ignores it.

## Syncing with upstream

Merge upstream, never rebase `master`, so people who install from the fork never see history rewritten:

```sh
git fetch upstream
git switch master
git merge upstream/master
```

Then add an entry above with the upstream commit and version, the main upstream changes, any conflicts and how they were resolved, and confirm that the changes listed here are still in place. Upstream's big refactor in ShaderCompilation/Verso#146 will touch `platform/kindle`; expect that sync to need care.
