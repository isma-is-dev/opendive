import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import assert from "node:assert/strict";
import { mkdir, mkdtemp, readFile, readdir, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { promisify } from "node:util";
import { inspectDeb, stage, verify } from "./unsigned-artifacts.mjs";

const exec = promisify(execFile);
const needsDpkg = { skip: process.platform !== "linux" };
const debName = "OpenDive_0.1.0_amd64.deb";

async function makeDeb(root, output, fields = {}) {
  const payload = await mkdtemp(join(root, "deb-"));
  await mkdir(join(payload, "DEBIAN"));
  const control = {
    Package: "open-dive",
    Version: "0.1.0",
    Architecture: "amd64",
    Maintainer: "Test Fixture <fixture@example.invalid>",
    Description: "Synthetic package metadata fixture",
    ...fields,
  };
  await writeFile(join(payload, "DEBIAN/control"), Object.entries(control).map(
    ([key, value]) => key + ": " + value + "\n",
  ).join(""));
  await exec("dpkg-deb", ["--build", "--root-owner-group", payload, output]);
}

async function fixture(t, bundle, cli, installer) {
  const root = await mkdtemp(join(tmpdir(), "opendive-artifacts-"));
  t.after(() => rm(root, { force: true, recursive: true }));
  const cliDir = join(root, "target/release");
  const installerDir = join(root, "apps/desktop/src-tauri/target/release/bundle", bundle);
  await mkdir(cliDir, { recursive: true });
  await mkdir(installerDir, { recursive: true });
  const config = join(root, "apps/desktop/src-tauri/tauri.conf.json");
  await writeFile(config, JSON.stringify({ version: "0.1.0" }));
  await writeFile(join(cliDir, cli), "abc");
  await writeFile(join(cliDir, "companion.d"), "not a binary");
  await writeFile(join(installerDir, installer), "synthetic installer fixture");
  return { root, cliDir, installerDir };
}

for (const [platform, bundle, cli, installer] of [
  ["windows", "nsis", "opendive.exe", "OpenDive_0.1.0_x64-setup.exe"],
  ["linux", "deb", "opendive", "opendive_0.1.0_amd64.deb"],
  ["macos", "dmg", "opendive", "OpenDive_0.1.0_aarch64.dmg"],
]) {
  test(platform + " stages exactly the CLI, installer and portable SHA-256 manifest", platform === "linux" ? needsDpkg : {}, async t => {
    const { root, installerDir } = await fixture(t, bundle, cli, installer);
    if (platform === "linux") await makeDeb(root, join(installerDir, installer));
    const out = await stage(platform, root);
    assert.deepEqual((await readdir(out)).sort(), [cli, installer, "SHA256SUMS"].sort());
    const sums = await readFile(join(out, "SHA256SUMS"), "utf8");
    assert.ok(sums.includes("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  " + cli + "\n"));
    assert.ok(!sums.includes(root));
    await verify(platform, out);
    await assert.rejects(stage(platform, root), { code: "EEXIST" });
    await writeFile(join(out, installer), "altered");
    await assert.rejects(verify(platform, out), /mismatch/);
  });
}

test("missing, empty or ambiguous artifacts fail before staging", async t => {
  const { root, cliDir, installerDir } = await fixture(t, "deb", "opendive", "unrelated.deb");
  await assert.rejects(stage("linux", root), /exactly one/);
  await writeFile(join(installerDir, "OpenDive_0.1.0_amd64.deb"), "one");
  await writeFile(join(cliDir, "opendive"), "");
  await assert.rejects(stage("linux", root), /non-empty/);
  await writeFile(join(installerDir, "OpenDive_0.0.9_amd64.deb"), "two");
  await assert.rejects(stage("linux", root), /exactly one/);
  await assert.rejects(stage("../other", root), /Expected windows/);
});

test("staging refuses a solitary stale installer before creating any output", async t => {
  const { root } = await fixture(t, "deb", "opendive", "OpenDive_0.0.9_amd64.deb");
  await assert.rejects(stage("linux", root), /does not match configured OpenDive version 0\.1\.0/);
  await assert.rejects(readdir(join(root, "target/unsigned")), { code: "ENOENT" });
});

test("verification does not reject historical versions", async t => {
  const { root } = await fixture(t, "dmg", "opendive", "OpenDive_0.1.0_aarch64.dmg");
  const out = await stage("macos", root);
  await writeFile(join(root, "apps/desktop/src-tauri/tauri.conf.json"), JSON.stringify({ version: "0.2.0" }));
  await verify("macos", out);
  await assert.rejects(stage("macos", root), /does not match configured OpenDive version 0\.2\.0/);
});

test("verification refuses injected files and malformed manifests", async t => {
  const { root } = await fixture(t, "nsis", "opendive.exe", "OpenDive_0.1.0_x64-setup.exe");
  const out = await stage("windows", root);
  await writeFile(join(out, "SHA256SUMS"), "bad  ../../outside\n");
  await assert.rejects(verify("windows", out), /mismatch/);
  await writeFile(join(out, "extra"), "unexpected");
  await assert.rejects(verify("windows", out), /Expected only/);
});

test("symbolic links are never staged", { skip: process.platform === "win32" }, async t => {
  const { root, cliDir, installerDir } = await fixture(t, "deb", "opendive", "source");
  await symlink(join(cliDir, "opendive"), join(installerDir, "OpenDive_0.1.0_amd64.deb"));
  await assert.rejects(stage("linux", root), /regular file/);
});

test("an invalid package file is rejected before output is created", needsDpkg, async t => {
  const { root } = await fixture(t, "deb", "opendive", debName);
  await assert.rejects(stage("linux", root), /Could not read Debian package metadata/);
  await assert.rejects(readdir(join(root, "target/unsigned")), { code: "ENOENT" });
});

for (const [field, altered] of [["Package", "unrelated-fixture"], ["Version", "0.0.9"], ["Architecture", "arm64"]]) {
  test("staging rejects the wrong internal " + field + " even with the expected filename", needsDpkg, async t => {
    const { root, installerDir } = await fixture(t, "deb", "opendive", debName);
    await makeDeb(root, join(installerDir, debName), { [field]: altered });
    await assert.rejects(stage("linux", root), new RegExp("Debian " + field + " does not match"));
    await assert.rejects(readdir(join(root, "target/unsigned")), { code: "ENOENT" });
  });
}

test("a recomputed digest does not bypass Debian metadata checks", needsDpkg, async t => {
  const { root, installerDir } = await fixture(t, "deb", "opendive", debName);
  await makeDeb(root, join(installerDir, debName));
  const out = await stage("linux", root);
  // A package can be internally valid but use a different version.
  await makeDeb(root, join(out, debName), { Version: "0.0.9" });
  const sums = await Promise.all([debName, "opendive"].sort().map(async name => {
    const digest = createHash("sha256").update(await readFile(join(out, name))).digest("hex");
    return digest + "  " + name + "\n";
  }));
  await writeFile(join(out, "SHA256SUMS"), sums.join(""));
  await assert.rejects(verify("linux", out), /Debian Version does not match/);
});

test("valid Debian metadata is independent of the current checkout version", needsDpkg, async t => {
  const { root, installerDir } = await fixture(t, "deb", "opendive", debName);
  await makeDeb(root, join(installerDir, debName));
  const out = await stage("linux", root);
  await writeFile(join(root, "apps/desktop/src-tauri/tauri.conf.json"), JSON.stringify({ version: "0.2.0" }));
  await verify("linux", out);
  const fields = await inspectDeb(join(out, debName));
  assert.deepEqual(fields, { Package: "open-dive", Version: "0.1.0", Architecture: "amd64" });
});
