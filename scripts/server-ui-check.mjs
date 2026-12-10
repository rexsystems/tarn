// CI check for tarn-server's web UI: log in, make sure the app mounts with no
// page errors, the event + audio sockets connect and commands answer.
// Usage: node scripts/server-ui-check.mjs <base-url> <password> <out-dir>
import { chromium } from 'playwright-core';
import { mkdirSync } from 'node:fs';

const [base, password, out] = process.argv.slice(2);
mkdirSync(out, { recursive: true });
const browser = await chromium.launch({ executablePath: process.env.CHROME || '/usr/bin/google-chrome', args: ['--autoplay-policy=no-user-gesture-required'] });
const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
const errors = [];
const sockets = new Set();
const failed = [];
page.on('pageerror', (e) => errors.push(`pageerror: ${e.message}`));
page.on('console', (m) => { if (m.type() === 'error') errors.push(`console: ${m.text()}`); });
page.on('websocket', (ws) => sockets.add(new URL(ws.url()).pathname));
const pending = new Map();
page.on('request', (r) => pending.set(r, Date.now()));
page.on('requestfinished', (r) => pending.delete(r));
page.on('requestfailed', (r) => { pending.delete(r); errors.push(`requestfailed: ${r.url()} ${r.failure()?.errorText}`); });
const stuck = () => [...pending.entries()].map(([r, t]) => `${r.url()} (${Date.now() - t} ms)`);
page.on('response', (r) => {
  const u = new URL(r.url());
  if (u.pathname.startsWith('/api/invoke/') && r.status() >= 500) failed.push(`${u.pathname} ${r.status()}`);
});

try {
  await page.goto(base, { waitUntil: 'domcontentloaded', timeout: 20000 });
  await page.waitForSelector('.tw-card input[type=password]', { timeout: 15000 });
} catch (e) {
  console.log('login screen did not show:', e.message.split('\n')[0]);
  console.log('unfinished requests:', stuck());
  console.log('errors:', errors);
  await page.screenshot({ path: `${out}/0-stuck.png` }).catch(() => {});
  process.exit(1);
}
await page.screenshot({ path: `${out}/1-login.png` });
await page.fill('.tw-card input[type=password]', password);
await page.click('.tw-card button[type=submit]');
await page.waitForSelector('#app *', { timeout: 20000 });
await page.waitForTimeout(4000);
await page.screenshot({ path: `${out}/2-home.png` });
// Settings via the account / settings entry if it's there.
const set = await page.$('.acct-set, [aria-label="Settings"], [title="Settings"]');
if (set) {
  await set.click();
  await page.waitForTimeout(1500);
  await page.screenshot({ path: `${out}/3-settings.png` });
}
await page.setViewportSize({ width: 390, height: 844 });
await page.waitForTimeout(1200);
await page.screenshot({ path: `${out}/4-phone.png` });

const appText = (await page.textContent('#app'))?.trim().length ?? 0;
console.log('unfinished requests:', stuck().filter((x) => !x.includes('/api/')).join(', ') || 'none');
console.log('sockets:', [...sockets].join(', '));
console.log('app text length:', appText);
console.log('5xx commands:', failed.join(', ') || 'none');
console.log('errors:', errors.length ? '\n  ' + errors.join('\n  ') : 'none');
await browser.close();
const ok = appText > 50 && sockets.has('/api/events') && sockets.has('/api/audio') && failed.length === 0
  && !errors.some((e) => e.startsWith('pageerror'));
process.exit(ok ? 0 : 1);
