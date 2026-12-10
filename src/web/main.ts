// Entry of the browser build (tarn-server). Same app, plus: server password,
// sound over the network, desktop-only bits hidden.
import '../app.css';
import { initTheme } from '../lib/theme';
import { ensureLogin } from './gate';
import { startAudio } from './audio';
import { webStyles } from './ui';

document.documentElement.dataset.web = '1';
// The app's fonts, colours and accent also for the password screen.
initTheme();
webStyles();

(async () => {
  await ensureLogin();
  startAudio();
  await import('../main');
})();
