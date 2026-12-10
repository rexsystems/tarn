// YouTube Music sign-in for the browser version: the desktop app captures
// the session in its own sign-in window; here you paste a cookie export.
import { el, webStyles } from './ui';

let open = false;

export function openWebSignIn() {
  if (open) return;
  open = true;
  webStyles();
  const box = el('textarea', {
    placeholder: '# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t...\n\nor a Cookie header: SID=...; HSID=...',
    spellcheck: 'false',
  });
  const err = el('div', { class: 'tw-err' });
  const cancel = el('button', { class: 'tw-btn', type: 'button' }, 'Cancel');
  const save = el('button', { class: 'tw-btn primary', type: 'submit' }, 'Sign in');
  const card = el(
    'form',
    { class: 'tw-card' },
    el('h2', {}, 'Sign in to YouTube Music'),
    el(
      'p',
      {},
      'Already signed in with the Tarn desktop app on the computer running the server (not in Docker)? Then you are signed in here too, just reload. Otherwise:',
    ),
    el(
      'ol',
      {},
      el('li', {}, 'Open music.youtube.com in your browser, signed in.'),
      el('li', {}, 'Export its cookies with a "cookies.txt" extension (e.g. "Get cookies.txt LOCALLY").'),
      el('li', {}, 'Paste the file contents below. They stay on your server, encrypted.'),
    ),
    box,
    err,
    el('div', { class: 'tw-row' }, cancel, save),
  );
  const overlay = el('div', { class: 'tw-overlay' }, card);
  const close = () => {
    overlay.remove();
    open = false;
  };
  cancel.addEventListener('click', close);
  card.addEventListener('submit', async (e) => {
    e.preventDefault();
    save.disabled = true;
    err.textContent = '';
    try {
      const r = await fetch('/api/web_sign_in', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        credentials: 'same-origin',
        body: JSON.stringify({ cookies: box.value }),
      });
      if (r.ok) {
        close();
        return;
      }
      const j = await r.json().catch(() => null);
      err.textContent = j?.error ?? `Sign-in failed (HTTP ${r.status}).`;
    } catch {
      err.textContent = "Can't reach the server.";
    }
    save.disabled = false;
  });
  document.body.append(overlay);
  box.focus();
}
