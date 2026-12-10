// Tiny DOM helpers for the web-only screens (login, sign-in), styled with
// the app's own CSS variables so they match the theme.
export function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  attrs: Record<string, string> = {},
  ...kids: (Node | string)[]
): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === 'class') e.className = v;
    else e.setAttribute(k, v);
  }
  for (const k of kids) e.append(k);
  return e;
}

let styled = false;
export function webStyles() {
  if (styled) return;
  styled = true;
  const css = `
.tw-overlay{position:fixed;inset:0;z-index:5000;display:grid;place-items:center;padding:16px;
  background:color-mix(in srgb,var(--bg,#0b0b0d) 82%,transparent);backdrop-filter:blur(14px)}
.tw-card{width:min(440px,100%);max-height:calc(100vh - 32px);overflow:auto;padding:24px;border-radius:18px;
  background:var(--surface,#16161a);border:1px solid var(--border,#2a2a30);color:var(--text,#f2f2f3);
  box-shadow:0 30px 80px rgba(0,0,0,.45);font-family:inherit}
.tw-card h2{margin:0 0 6px;font-size:20px}
.tw-card p{margin:0 0 14px;color:var(--text-2,#a1a1aa);font-size:13.5px;line-height:1.5}
.tw-card ol{margin:0 0 14px;padding-left:20px;color:var(--text-2,#a1a1aa);font-size:13.5px;line-height:1.6}
.tw-card input,.tw-card textarea{width:100%;box-sizing:border-box;border-radius:10px;border:1px solid var(--border,#2a2a30);
  background:var(--bg,#0b0b0d);color:inherit;font:inherit;font-size:14px;padding:10px 12px;outline:none}
.tw-card textarea{min-height:120px;resize:vertical;font-family:ui-monospace,monospace;font-size:12px}
.tw-card input:focus,.tw-card textarea:focus{border-color:var(--accent,#ff5c8a)}
.tw-row{display:flex;gap:8px;justify-content:flex-end;margin-top:14px}
.tw-btn{height:38px;padding:0 16px;border-radius:999px;border:1px solid var(--border,#2a2a30);background:transparent;
  color:inherit;font:inherit;font-weight:600;cursor:pointer}
.tw-btn.primary{background:var(--accent,#ff5c8a);border-color:transparent;color:var(--on-accent,#111)}
.tw-btn:disabled{opacity:.5;cursor:default}
.tw-err{color:#ff6b6b;font-size:13px;min-height:18px;margin-top:8px}
.tw-logo{width:44px;height:44px;border-radius:12px;margin-bottom:12px}
.tw-pill{position:fixed;left:50%;bottom:120px;transform:translateX(-50%);z-index:4000;padding:10px 16px;border-radius:999px;
  background:var(--surface,#16161a);border:1px solid var(--border,#2a2a30);color:var(--text,#fff);font-size:13px;
  box-shadow:0 10px 30px rgba(0,0,0,.4);cursor:pointer}
html[data-web] .tb-btns,html[data-web] .np-mini,html[data-web] .rc-mini,html[data-web] .np-remote,html[data-web] .rc-remote{display:none!important}
`;
  document.head.append(el('style', {}, css));
}
