'use strict';
(()=>{
  const $ = sel => document.querySelector(sel);
  const root = document.documentElement;
  const theme = $('#theme'), menu = $('#menu');
  function scheme(mode) {
    root.dataset.mode = mode;
    theme.setAttribute('aria-label', mode === 'dark' ? 'Switch to light mode' : 'Switch to dark mode');
    $('meta[name=theme-color]').content = mode === 'dark' ? '#171716' : '#f8f5ed';
  }
  scheme(root.dataset.mode || 'light');
  theme.onclick = () => {
    scheme(root.dataset.mode === 'dark' ? 'light' : 'dark');
    try { localStorage.setItem('tarn-mode', root.dataset.mode); } catch {}
  };
  const open = () => menu.getAttribute('aria-expanded') === 'true';
  const close = () => menu.setAttribute('aria-expanded', 'false');
  menu.onclick = () => menu.setAttribute('aria-expanded', String(!open()));
  $('#navigation').onclick = close;
  document.addEventListener('keydown', e => {
    if (e.key === 'Escape' && open()) { close(); menu.focus(); }
  });
  document.addEventListener('click', e => {
    if (!e.target.closest('.site-header')) close();
  });

  const agent = navigator.userAgent;
  const os = /Android/i.test(agent) ? 'android' :
    /iPhone|iPad|iPod/.test(agent) || (/Mac/.test(agent) && navigator.maxTouchPoints > 1) ? 'ios' :
    /Mac/.test(agent) ? 'macos' : /Windows/.test(agent) ? 'windows' :
    /Linux|X11/.test(agent) ? 'linux' : '';
  const systems = {windows:'Windows', linux:'Linux', macos:'macOS', android:'Android', ios:'iOS'};
  const osLink = $('#packages') ? '#' : 'download#';
  const buttons = [...document.querySelectorAll('[data-download]')];
  for (const a of buttons) {
    if (os) {
      a.firstElementChild.classList.add('os-' + os);
      a.lastElementChild.textContent = 'Download for ' + systems[os];
      a.setAttribute('href', osLink + os);
    } else if ($('#packages')) {
      a.setAttribute('href', '#packages');
    }
  }
  if (!$('#packages')) return;
  if (os) {
    const current = $('#' + os);
    current.classList.add('me');
    $('#packages').prepend(current);
  }
  for (const button of document.querySelectorAll('[data-copy]')) {
    const code = button.closest('.terminal').querySelector('code');
    let reset;
    button.dataset.umamiEvent = 'Tarn repository';
    button.dataset.umamiEventPackage = button.dataset.copy;
    button.onclick = async () => {
      clearTimeout(reset);
      try {
        await navigator.clipboard.writeText(code.textContent);
        button.textContent = 'Copied';
      } catch {
        getSelection().selectAllChildren(code);
        button.textContent = 'Copy selected text';
      }
      reset = setTimeout(() => button.textContent = 'Copy commands', 2200);
    };
  }
  const packages = {
    windows: [
      ['Installer x64', /_x64-setup\.exe$/i, 'x64'],
      ['Installer ARM64', /_arm64-setup\.exe$/i, 'arm'],
      ['MSI x64', /_x64[^/]*\.msi$/i],
      ['MSI ARM64', /_arm64[^/]*\.msi$/i]
    ],
    macos: [
      ['Apple Silicon DMG', /(?:aarch64|arm64)\.dmg$/i],
      ['Intel DMG', /(?:x86_64|x64)\.dmg$/i]
    ],
    linux: [
      ['AppImage x64', /(?:amd64|x86_64)\.AppImage$/i],
      ['AppImage ARM64', /(?:arm64|aarch64)\.AppImage$/i],
      ['DEB x64', /amd64\.deb$/i],
      ['DEB ARM64', /arm64\.deb$/i],
      ['RPM x64', /x86_64\.rpm$/i],
      ['RPM ARM64', /aarch64\.rpm$/i]
    ],
    android: [
      ['APK ARM64', /android-arm64\.apk$/i],
      ['APK x64', /android-x86_64\.apk$/i]
    ],
    ios: [['Unsigned IPA', /\.ipa$/i, 'any']]
  };
  async function release() {
    const response = await fetch('https://api.github.com/repos/rexsystems/tarn/releases/latest',
      {signal: AbortSignal.timeout(9000)});
    if (!response.ok) throw Error('Release unavailable');
    const data = await response.json();
    if (!Array.isArray(data.assets) || !data.assets.length) throw Error('No assets');
    const architecture = /arm64|aarch64/i.test(agent) ? 'arm' : /x64|x86_64|amd64/i.test(agent) ? 'x64' : '';
    for (const [platform, selectors] of Object.entries(packages)) {
      const links = document.createDocumentFragment();
      for (const [label, re, direct] of selectors) {
        const match = data.assets.find(asset => re.test(asset.name));
        if (!match?.browser_download_url?.startsWith('https://github.com/rexsystems/tarn/releases/download/')) continue;
        const a = document.createElement('a');
        a.href = match.browser_download_url;
        a.textContent = label;
        a.dataset.umamiEvent = 'Tarn download';
        a.dataset.umamiEventPackage = platform + ' ' + label;
        links.append(a);
        if (os === platform && (direct === 'any' || direct === architecture)) {
          buttons[0].href = a.href;
          buttons[0].dataset.umamiEvent = a.dataset.umamiEvent;
          buttons[0].dataset.umamiEventPackage = a.dataset.umamiEventPackage;
        }
      }
      if (links.childElementCount) $('#' + platform + ' .files').replaceChildren(links);
    }
    const date = data.published_at ? new Date(data.published_at).toLocaleDateString('en',{day:'numeric',month:'short',year:'numeric'}) : '';
    $('#release').textContent = [data.name || data.tag_name, date].filter(Boolean).join(' · ');
  }
  release().catch(() => {
    $('#release').textContent = 'Could not load the latest version. Choose your build on GitHub Releases.';
    for (const btn of buttons) btn.href = 'https://github.com/rexsystems/tarn/releases/latest';
  });
})();
