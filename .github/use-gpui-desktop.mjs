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
 * Also leaves the test tools (probe, soak, playcheck) out of the installers,
 * adds the libraries GPUI needs at runtime to the deb / rpm depends, and on
 * Windows ships the C++ runtime from src-tauri/vcrt (see release.yml).
 *
 * Usage: node .github/use-gpui-desktop.mjs
 */
import { existsSync, mkdirSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } from "node:fs";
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
// `tauri build` bundles every binary of the crate, so the test tools go.
const tools = ["probe", "soak", "playcheck"];
for (const name of tools) {
  cargo = cargo.replace(`[[bin]]\nname = "${name}"\npath = "src/bin/${name}.rs"\n`, "");
  rmSync(path.resolve(`src-tauri/src/bin/${name}.rs`));
}
if (tools.some((name) => cargo.includes(`"${name}"`))) {
  console.error("A test tool is still in", cargoPath);
  process.exit(1);
}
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
// Sound: cpal plays through ALSA, and ALSA's `pulse` device (in
// libasound2-plugins) reaches PulseAudio and PipeWire's pulse server on
// desktops that don't route ALSA's default there (Debian without
// pipewire-alsa). See src-tauri/src/output.rs.
conf.bundle.linux.deb.recommends = [...new Set([...(conf.bundle.linux.deb.recommends ?? []), "libasound2-plugins"])];
conf.bundle.linux.rpm.recommends = [...new Set([...(conf.bundle.linux.rpm.recommends ?? []), "alsa-plugins-pulseaudio"])];
// The lyrics generator (x64) is C++ and needs Microsoft's runtime, which a
// fresh Windows doesn't have. It sits next to Tarn.
if (process.platform === "win32") {
  conf.bundle.windows ??= {};
  conf.bundle.windows.nsis ??= {};
  conf.bundle.windows.nsis.installerHooks = "../.github/installer-hooks.nsh";
  const vcrt = path.resolve("src-tauri/vcrt");
  if (existsSync(vcrt)) {
    conf.bundle.resources = Object.fromEntries(readdirSync(vcrt).map((f) => [`vcrt/${f}`, f]));
  }
}
writeFileSync(confPath, `${JSON.stringify(conf, null, 2)}\n`);

console.log("Desktop bundle: tarn-gpui (GPUI)");
