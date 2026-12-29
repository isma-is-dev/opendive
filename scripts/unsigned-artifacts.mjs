// Collect only the CLI and the one explicitly selected Tauri installer.
// A digest detects corruption, not provenance. This script never signs or publishes.
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { copyFile, lstat, mkdir, readFile, readdir, writeFile } from "node:fs/promises";
import { basename, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { promisify } from "node:util";

const exec = promisify(execFile);
const versionPattern = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;
const debFields = ["Package", "Version", "Architecture"];

const targets = new Map([
  ["windows", { cli: "opendive.exe", bundle: "nsis", installer: /^opendive_[\w.+-]+-setup\.exe$/i }],
  ["linux", { cli: "opendive", bundle: "deb", installer: /^opendive_[\w.+-]+\.deb$/i }],
  ["macos", { cli: "opendive", bundle: "dmg", installer: /^opendive_[\w.+-]+\.dmg$/i }],
]);

function targetFor(name) {
  const target = targets.get(name);
  if (!target) throw new Error("Expected windows, linux or macos");
  return target;
}

function installerName(names, target) {
  const matches = names.filter(name => target.installer.test(name));
  if (matches.length !== 1) throw new Error("Expected exactly one OpenDive " + target.bundle + " installer");
  return matches[0];
}

async function requireFile(path) {
  const stat = await lstat(path);
  if (!stat.isFile() || !stat.size) throw new Error("Expected non-empty regular file: " + path);
}

// Read only the control archive. Never install, run package scripts or
// execute the packaged program. This verifies consistency, not provenance.
export async function inspectDeb(path) {
  const name = basename(path);
  const match = /^opendive_([^_]+)_([a-z0-9][a-z0-9-]*)\.deb$/i.exec(name);
  if (!match || !versionPattern.test(match[1])) {
    throw new Error("Expected an OpenDive Debian filename with version and architecture");
  }
  await requireFile(path);
  let stdout;
  try {
    ({ stdout } = await exec("dpkg-deb", ["--field", resolve(path), ...debFields], {
      encoding: "utf8", timeout: 8000, maxBuffer: 64 * 1024, windowsHide: true,
    }));
  } catch (error) {
    if (error.code === "ENOENT") {
      throw new Error("Checking Debian metadata requires dpkg-deb. Run on a Debian-compatible host or WSL.");
    }
    throw new Error("Could not read Debian package metadata: " + name);
  }
  const fields = new Map();
  for (const line of stdout.trimEnd().split(/\r?\n/)) {
    const field = /^(Package|Version|Architecture):[ \t]+(\S+)$/.exec(line);
    if (!field || fields.has(field[1])) throw new Error("Invalid Debian package metadata: " + name);
    fields.set(field[1], field[2]);
  }
  const expected = new Map([
    ["Package", "open-dive"], ["Version", match[1]], ["Architecture", match[2]],
  ]);
  for (const [field, value] of expected) {
    if (fields.get(field) !== value) {
      throw new Error("Debian " + field + " does not match expected value " + value + ": " + name);
    }
  }
  return Object.fromEntries(fields);
}

async function manifest(dir, files) {
  const lines = [];
  for (const name of files.sort()) {
    const path = join(dir, name);
    await requireFile(path);
    const hash = createHash("sha256");
    for await (const chunk of createReadStream(path)) hash.update(chunk);
    lines.push(hash.digest("hex") + "  " + name + "\n");
  }
  return lines.join("");
}

// Derive the allowed filenames from the target, not from untrusted manifest paths.
export async function verify(platform, dir) {
  const target = targetFor(platform);
  const names = await readdir(dir);
  const installer = installerName(names, target);
  if (names.length !== 3 || !names.includes(target.cli) || !names.includes("SHA256SUMS")) {
    throw new Error("Expected only the CLI, installer and SHA256SUMS");
  }
  const sums = join(dir, "SHA256SUMS");
  await requireFile(sums);
  const expected = await manifest(dir, [target.cli, installer]);
  if ((await readFile(sums, "utf8")) !== expected) throw new Error("SHA256SUMS mismatch");
  if (platform === "linux") await inspectDeb(join(dir, installer));
}

export async function stage(platform, root) {
  const target = targetFor(platform);
  const bundle = join(root, "apps/desktop/src-tauri/target/release/bundle", target.bundle);
  const installer = installerName(await readdir(bundle), target);
  const configPath = join(root, "apps/desktop/src-tauri/tauri.conf.json");
  const { version } = JSON.parse(await readFile(configPath, "utf8"));
  if (typeof version !== "string" || !versionPattern.test(version)) {
    throw new Error("Expected an explicit OpenDive version in tauri.conf.json");
  }
  if (!installer.startsWith(version + "_", "opendive_".length)) {
    throw new Error("Installer filename does not match configured OpenDive version " + version + ": " + installer);
  }
  const files = [
    [target.cli, join(root, "target/release", target.cli)],
    [installer, join(bundle, installer)],
  ];
  for (const [, path] of files) await requireFile(path);
  if (platform === "linux") await inspectDeb(join(bundle, installer));
  const output = join(root, "target/unsigned", platform);
  await mkdir(join(root, "target/unsigned"), { recursive: true });
  await mkdir(output); // Refuse to mix a fresh build with stale artifacts.
  for (const [name, path] of files) await copyFile(path, join(output, name));
  const sums = await manifest(output, files.map(([name]) => name));
  await writeFile(join(output, "SHA256SUMS"), sums, { flag: "wx" });
  await verify(platform, output);
  return output;
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const [, , command, platform, dir] = process.argv;
  if (command === "stage" && !dir) {
    console.log("Verified unsigned artifacts:", await stage(platform, process.cwd()));
  } else if (command === "verify" && dir) {
    await verify(platform, dir);
    console.log("Checksums match. Publisher identity and signatures were not checked.");
  } else if (command === "check-deb" && platform && !dir && process.argv.length === 4) {
    const metadata = await inspectDeb(platform);
    console.log("Debian metadata matches:", metadata.Package, metadata.Version, metadata.Architecture);
  } else {
    throw new Error("Usage: node scripts/unsigned-artifacts.mjs stage PLATFORM | verify PLATFORM DIRECTORY | check-deb FILE");
  }
}
