// Dump every icon the Svelte UI uses (src/lib/icons.ts) to JSON for the GPUI
// app: { Name: [[tag, attrs], ...] }. Run after changing icons.ts:
//   node scripts/gen-gpui-icons.mjs
import fs from 'node:fs';
import * as free from '@hugeicons/core-free-icons';

const src = fs.readFileSync(new URL('../src/lib/icons.ts', import.meta.url), 'utf8');
const out = {};
for (const m of src.matchAll(/export \{ (\w+)(?: as (\w+))? \} from '@hugeicons\/core-free-icons'/g)) {
  const [_, name, alias] = m;
  if (!free[name]) throw new Error('missing icon ' + name);
  out[alias || name] = free[name];
}
// Icons defined inline in icons.ts: evaluate those `export const X = [...] as const;` blocks.
for (const m of src.matchAll(/export const (\w+) = (\[[\s\S]*?\]) as const;/g)) {
  out[m[1]] = Function('return ' + m[2])();
}
const clean = {};
for (const [k, parts] of Object.entries(out)) {
  clean[k] = parts.map(([tag, attrs]) => {
    const a = {};
    for (const [n, v] of Object.entries(attrs)) if (n !== 'key') a[n.replace(/([a-z0-9])([A-Z])/g, '$1-$2').toLowerCase()] = String(v);
    return [tag, a];
  });
}
fs.writeFileSync(new URL('../src-tauri/src/bin/tarn-gpui/icons.json', import.meta.url), JSON.stringify(clean));
console.log(Object.keys(clean).length, 'icons');
