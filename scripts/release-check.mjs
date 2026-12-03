import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const manifest = JSON.parse(readFileSync(resolve(root, "versions.json"), "utf8"));
const channel = process.env.YSYNC_CHANNEL || manifest.defaultChannel;
const configured = manifest.channels?.[channel];

if (!configured) {
  console.error(`[release] channel '${channel}' is not configured`);
  process.exit(1);
}

const version = configured.windows?.version;
const setup = resolve(root, "desktop/dist", `YSync-Setup-${version}.exe`);
const apk = resolve(root, "android/app/build/outputs/apk/debug/app-debug.apk");

function sha256(path) {
  if (!existsSync(path)) {
    console.error(`[release] missing artifact: ${path}`);
    process.exit(1);
  }
  return createHash("sha256").update(readFileSync(path)).digest("hex").toUpperCase();
}

console.log(`[release] channel=${channel} version=${version}`);
console.log(`[release] installer ${setup}`);
console.log(`[release] installer sha256 ${sha256(setup)}`);
console.log(`[release] apk ${apk}`);
console.log(`[release] apk sha256 ${sha256(apk)}`);
