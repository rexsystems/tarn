// Tarn Server's own password (not the YouTube account): asked once per
// browser, then a long-lived cookie keeps it.
import { el, webStyles } from './ui';

export async function ensureLogin(): Promise<void> {
  let authed = false;
  try {
    const r = await fetch('/api/session', { credentials: 'same-origin' });
    authed = r.ok && (await r.json()).authed === true;
  } catch {
    /* server down: the form shows the error */
  }
  if (authed) return;
  webStyles();
  await new Promise<void>((done) => {
    const pass = el('input', { type: 'password', placeholder: 'Password', autocomplete: 'current-password' });
    const err = el('div', { class: 'tw-err' });
    const go = el('button', { class: 'tw-btn primary', type: 'submit' }, 'Open Tarn');
    const form = el(
      'form',
      { class: 'tw-card' },
      el('img', { class: 'tw-logo', src: '/logo.png', alt: '' }),
      el('h2', {}, 'Tarn Server'),
      el('p', {}, 'Enter the password from the server log (docker logs tarn) or the one you set with TARN_PASSWORD.'),
      pass,
      err,
      el('div', { class: 'tw-row' }, go),
    );
    const overlay = el('div', { class: 'tw-overlay' }, form);
    form.addEventListener('submit', async (e) => {
      e.preventDefault();
      go.disabled = true;
      err.textContent = '';
      try {
        const r = await fetch('/api/login', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          credentials: 'same-origin',
          body: JSON.stringify({ password: pass.value }),
        });
        if (r.ok) {
          overlay.remove();
          done();
          return;
        }
        err.textContent = r.status === 429 ? 'Too many tries, wait a minute.' : 'Wrong password.';
      } catch {
        err.textContent = "Can't reach the server.";
      }
      go.disabled = false;
      pass.select();
    });
    document.body.append(overlay);
    pass.focus();
  });
}

let asking = false;
/** The cookie expired or the password changed while the app was open: ask
 * again, then reload (never a reload loop). */
export function requireLogin() {
  if (asking) return;
  asking = true;
  ensureLogin().then(() => location.reload());
}
