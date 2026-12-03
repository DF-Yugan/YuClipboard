import { createHash } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const manifestPath = resolve(root, "versions.json");
const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
const args = process.argv.slice(2);
const action = args.find((arg) => !arg.startsWith("--")) || "check";
const channelArg = argValue("--channel");
const channel = channelArg || process.env.YSYNC_CHANNEL || manifest.defaultChannel;

function argValue(name) {
  const index = args.indexOf(name);
  return index >= 0 ? args[index + 1] : undefined;
}

function fail(message) {
  console.error(`[version] ${message}`);
  process.exit(1);
}

if (!["check", "apply"].includes(action)) {
  fail(`unknown action: ${action}`);
}

if (manifest.schema !== 1) {
  fail(`unsupported manifest schema: ${manifest.schema}`);
}

const selected = manifest.channels?.[channel];
if (!selected) {
  fail(`channel '${channel}' is not configured in versions.json`);
}

const windowsVersion = selected.windows?.version;
const androidVersion = selected.android?.version;
const androidVersionCode = selected.android?.versionCode;

if (windowsVersion !== androidVersion) {
  fail(`Windows ${windowsVersion} and Android ${androidVersion} must use the same version`);
}
if (!/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(windowsVersion)) {
  fail(`invalid SemVer: ${windowsVersion}`);
}
if (!Number.isInteger(androidVersionCode) || androidVersionCode <= 0) {
  fail(`invalid Android versionCode: ${androidVersionCode}`);
}

const numericVersion = windowsVersion.split("-")[0];
const setupName = `YSync-Setup-${windowsVersion}.exe`;

const files = {
  cargo: resolve(root, "desktop/app/Cargo.toml"),
  cargoLock: resolve(root, "desktop/Cargo.lock"),
  tauri: resolve(root, "desktop/app/tauri.conf.json"),
  gradle: resolve(root, "android/app/build.gradle.kts"),
  installer: resolve(root, "desktop/installer/syncboard.nsi"),
};

for (const path of Object.values(files)) {
  if (!existsSync(path)) fail(`missing file: ${path}`);
}

const changes = [];

function updateFile(key, transform, expected) {
  const path = files[key];
  const before = readFileSync(path, "utf8");
  const after = typeof transform === "function" ? transform(before) : before;
  const actual = expected(before);
  const wanted = expected(after);
  if (actual !== wanted) changes.push(`${key}: ${actual} -> ${wanted}`);
  if (action === "apply" && after !== before) writeFileSync(path, after);
}

function replaceOnce(text, pattern, replacement, label) {
  if (!pattern.test(text)) fail(`cannot find ${label}`);
  return text.replace(pattern, replacement);
}

updateFile(
  "cargo",
  (text) =>
    replaceOnce(
      text,
      /(\[package\][\s\S]*?^version = ")[^"]+(")/m,
      `$1${windowsVersion}$2`,
      "desktop/app/Cargo.toml package version",
    ),
  (text) => text.match(/\[package\][\s\S]*?^version = "([^"]+)"/m)?.[1],
);

updateFile(
  "cargoLock",
  (text) =>
    replaceOnce(
      text,
      /(name = "syncboard"\r?\nversion = ")[^"]+(")/,
      `$1${windowsVersion}$2`,
      "desktop syncboard package version in Cargo.lock",
    ),
  (text) => text.match(/name = "syncboard"\r?\nversion = "([^"]+)"/)?.[1],
);

updateFile(
  "tauri",
  (text) => {
    const json = JSON.parse(text);
    json.version = windowsVersion;
    return `${JSON.stringify(json, null, 2)}\n`;
  },
  (text) => JSON.parse(text).version,
);

updateFile(
  "gradle",
  (text) => {
    let next = replaceOnce(text, /versionCode\s*=\s*\d+/, `versionCode = ${androidVersionCode}`, "Android versionCode");
    next = replaceOnce(next, /versionName\s*=\s*"[^"]+"/, `versionName = "${androidVersion}"`, "Android versionName");
    return next;
  },
  (text) => {
    const code = text.match(/versionCode\s*=\s*(\d+)/)?.[1];
    const name = text.match(/versionName\s*=\s*"([^"]+)"/)?.[1];
    return `${name}/${code}`;
  },
);

updateFile(
  "installer",
  (text) => {
    let next = replaceOnce(
      text,
      /OutFile\s+"([^"\r\n]*[\\/])[^"\r\n]*\.exe"/,
      `OutFile "$1${setupName}"`,
      "installer output file",
    );
    next = replaceOnce(next, /VIProductVersion\s+"[^"]+"/, `VIProductVersion "${numericVersion}.0"`, "installer VIProductVersion");
    next = replaceOnce(
      next,
      /VIAddVersionKey\s+"FileVersion"\s+"[^"]+"/,
      `VIAddVersionKey "FileVersion" "${windowsVersion}"`,
      "installer FileVersion",
    );
    next = replaceOnce(
      next,
      /VIAddVersionKey\s+"ProductVersion"\s+"[^"]+"/,
      `VIAddVersionKey "ProductVersion" "${windowsVersion}"`,
      "installer ProductVersion",
    );
    next = replaceOnce(
      next,
      /WriteRegStr\s+HKCU\s+"Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\SyncBoard"\s+"DisplayVersion"\s+"[^"]+"/,
      `WriteRegStr HKCU "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\SyncBoard" "DisplayVersion" "${windowsVersion}"`,
      "installer DisplayVersion",
    );
    return next;
  },
  (text) => {
    const setup = text.match(/OutFile\s+"([^"]+)"/)?.[1]?.split(/[\\/]/).pop();
    const product = text.match(/VIAddVersionKey\s+"ProductVersion"\s+"([^"]+)"/)?.[1];
    const display = text.match(/Uninstall\\SyncBoard"\s+"DisplayVersion"\s+"([^"]+)"/)?.[1];
    return `${setup}/${product}/${display}`;
  },
);

if (action === "check" && changes.length) {
  console.error("[version] version sources are out of sync:");
  for (const change of changes) console.error(`  - ${change}`);
  process.exit(1);
}

for (const key of Object.keys(files)) {
  const value = readFileSync(files[key]);
  console.log(`${key.padEnd(10)} sha256 ${createHash("sha256").update(value).digest("hex").slice(0, 16)}`);
}

console.log(
  `[version] ${action === "apply" ? "applied" : "ok"} ${channel}: Windows ${windowsVersion}, Android ${androidVersion} (${androidVersionCode})`,
);
