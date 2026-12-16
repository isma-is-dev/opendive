# Verify unsigned development artifacts

The release workflow stages one CLI, one native installer and `SHA256SUMS`
in an Actions artifact per target. It does **not** create a GitHub Release,
publish downloads, sign or notarize software. An Actions artifact may not
exist or may have expired. A link to the Releases tab is not an installer.

| Target | CLI | Tauri bundle | Expected installer |
| --- | --- | --- | --- |
| windows | opendive.exe | nsis | OpenDive_*-setup.exe |
| linux | opendive | deb | OpenDive_*.deb |
| macos | opendive | dmg | OpenDive_*.dmg |

A completed native build is required before staging. From the repository
root, `node scripts/unsigned-artifacts.mjs stage windows` collects files from
`target/release` and `apps/desktop/src-tauri/target/release/bundle/nsis` into
`target/unsigned/windows`. Use `linux` or `macos` on those hosts. A second
run against an existing output directory fails rather than mixing builds.
Staging rejects an installer whose filename does not match the version in
`apps/desktop/src-tauri/tauri.conf.json`. For Debian, staging and verification
also read the package's internal control metadata with `dpkg-deb` (Debian
or WSL). The package must identify itself as `open-dive` and its version and
architecture must match the filename. A renamed stale Debian bundle fails even
when its checksums match. Linux CI also applies this check to the native bundle:

```sh
node scripts/unsigned-artifacts.mjs check-deb ./OpenDive_0.1.0_amd64.deb
```

This does not install or launch the package or prove its contents came from a
particular build. Verifying an internally consistent historical version still
works; NSIS and DMG remain filename and checksum checks only.

To check an extracted artifact before use, point the script at the directory
containing all three files. For example, from a trusted checkout:

```sh
node scripts/unsigned-artifacts.mjs verify windows ./opendive-windows-unsigned
```

The check rejects missing, empty, changed or unexpected files. It recomputes
digests from expected filenames, without opening paths supplied by a
manifest. A matching checksum detects corruption, **not** a malicious package
with a replaced manifest. Verify the source, commit and workflow run
independently. Do not treat these artifacts as trusted public releases.

## Test without building an installer

Run `node --test scripts/unsigned-artifacts.test.mjs` with Node 24. The suite
uses temporary fixtures, including real Debian control archives with no
program payload on Linux. It checks filename selection, metadata, inventory
and digests, not native execution or installation.
Before distributing real software, verify the intended platform's installer,
launch, microphone permissions and stop controls on that OS.
