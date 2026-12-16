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
Staging also rejects a single old installer if its filename does not match the
version in `apps/desktop/src-tauri/tauri.conf.json`. This is a filename check, not
a binary provenance check. Verifying an already staged older version still works.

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
uses temporary synthetic files only. Passing it verifies filename selection,
inventory and integrity checks, not a native build, launch or installation.
Before distributing real software, verify the intended platform's installer,
launch, microphone permissions and stop controls on that OS.
