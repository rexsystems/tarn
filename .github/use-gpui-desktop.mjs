#!/usr/bin/env node
/**
 * Make the desktop release bundle the GPUI app instead of the Tauri webview
 * app. Android and iOS builds don't run this.
 *
 * `tauri build` bundles the `tarn` binary (renamed to the product name), so
 * the `tarn` bin is pointed at the GPUI sources (moved out of src/bin): installers, shortcuts,
 * the installed file name and the updater stay exactly as they were. Build
 * with `--features native`.
 *
 * Also adds the libraries GPUI needs at runtime to the deb / rpm depends.
 *
 * Usage: node .github/use-gpui-desktop.mjs
 */
import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import path from "node:path";

const cargoPath = path.resolve("src-tauri/Cargo.toml");
// Windows checkouts may have CRLF line endings.
let cargo = readFileSync(cargoPath, "utf8").replace(/\r\n/g, "\n");
const tauriBin = '[[bin]]\nname = "tarn"\npath = "src/main.rs"\n';
const gpuiBin = /\[\[bin\]\]\nname = "tarn-gpui"\npath = "src\/bin\/tarn-gpui\/main.rs"\nrequired-features = \["native"\]\n/;
if (!cargo.includes(tauriBin) || !gpuiBin.test(cargo)) {
  console.error("Unexpected [[bin]] layout in", cargoPath);
  process.exit(1);
}
cargo = cargo
  .replace(gpuiBin, "")
  .replace(
    tauriBin,
    '[[bin]]\nname = "tarn"\npath = "src/desktop/tarn-gpui/main.rs"\nrequired-features = ["native"]\n',
  );
writeFileSync(cargoPath, cargo);
// `tauri build` also bundles every target it finds under src/bin, so move
// the sources out of there (same depth, so relative include paths hold).
mkdirSync(path.resolve("src-tauri/src/desktop"), { recursive: true });
renameSync(path.resolve("src-tauri/src/bin/tarn-gpui"), path.resolve("src-tauri/src/desktop/tarn-gpui"));

const confPath = path.resolve("src-tauri/tauri.conf.json");
const conf = JSON.parse(readFileSync(confPath, "utf8"));
conf.bundle ??= {};
conf.bundle.linux ??= {};
const add = (kind, libs) => {
  conf.bundle.linux[kind] ??= {};
  const have = conf.bundle.linux[kind].depends ?? [];
  conf.bundle.linux[kind].depends = [...new Set([...have, ...libs])];
};
// Keyboard input on X11 and the Vulkan loader for the GPU renderer.
add("deb", ["libxkbcommon-x11-0", "libvulkan1"]);
add("rpm", ["libxkbcommon-x11", "vulkan-loader"]);
writeFileSync(confPath, `${JSON.stringify(conf, null, 2)}\n`);

console.log("Desktop bundle: tarn-gpui (GPUI)");
