// Collect only the CLI and the one explicitly selected Tauri installer.
// A digest detects corruption, not provenance. This script never signs or publishes.
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { copyFile, lstat, mkdir, readFile, readdir, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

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
}

export async function stage(platform, root) {
  const target = targetFor(platform);
  const bundle = join(root, "apps/desktop/src-tauri/target/release/bundle", target.bundle);
  const installer = installerName(await readdir(bundle), target);
  const configPath = join(root, "apps/desktop/src-tauri/tauri.conf.json");
  const { version } = JSON.parse(await readFile(configPath, "utf8"));
  if (typeof version !== "string" || !/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/.test(version)) {
    throw new Error("Expected an explicit OpenDive version in tauri.conf.json");
  }
  if (!installer.toLowerCase().startsWith("opendive_" + version.toLowerCase() + "_")) {
    throw new Error("Installer filename does not match configured OpenDive version " + version + ": " + installer);
  }
  const files = [
    [target.cli, join(root, "target/release", target.cli)],
    [installer, join(bundle, installer)],
  ];
  for (const [, path] of files) await requireFile(path);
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
  } else {
    throw new Error("Usage: node scripts/unsigned-artifacts.mjs stage PLATFORM | verify PLATFORM DIRECTORY");
  }
}
