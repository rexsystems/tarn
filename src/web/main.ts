// Entry of the browser build (tarn-server). Same app, plus: server password,
// sound over the network, desktop-only bits hidden.
import { ensureLogin } from './gate';
import { startAudio } from './audio';
import { webStyles } from './ui';

document.documentElement.dataset.web = '1';
webStyles();

(async () => {
  await ensureLogin();
  startAudio();
  await import('../main');
})();
