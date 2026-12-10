// Web build of '@tauri-apps/api/window': the browser tab is the window.
const noop = async () => {};
const unlisten = async () => () => {};

const tab = {
  label: 'main',
  minimize: noop,
  maximize: noop,
  unmaximize: noop,
  toggleMaximize: noop,
  close: noop,
  hide: noop,
  show: noop,
  setFocus: noop,
  startDragging: noop,
  setEffects: noop,
  clearEffects: noop,
  setAlwaysOnTop: noop,
  setDecorations: noop,
  setSize: noop,
  setTitle: async (t: string) => {
    document.title = t;
  },
  isMaximized: async () => false,
  isMinimized: async () => false,
  isVisible: async () => document.visibilityState === 'visible',
  isFocused: async () => document.hasFocus(),
  isFullscreen: async () => !!document.fullscreenElement,
  setFullscreen: async (on: boolean) => {
    try {
      if (on && !document.fullscreenElement) await document.documentElement.requestFullscreen();
      if (!on && document.fullscreenElement) await document.exitFullscreen();
    } catch {
      /* needs a user gesture */
    }
  },
  onResized: async (cb: () => void) => {
    window.addEventListener('resize', cb);
    return () => window.removeEventListener('resize', cb);
  },
  onFocusChanged: async (cb: (e: { payload: boolean }) => void) => {
    const f = () => cb({ payload: true });
    const b = () => cb({ payload: false });
    window.addEventListener('focus', f);
    window.addEventListener('blur', b);
    return () => {
      window.removeEventListener('focus', f);
      window.removeEventListener('blur', b);
    };
  },
  onCloseRequested: unlisten,
  onMoved: unlisten,
  onScaleChanged: unlisten,
  onThemeChanged: unlisten,
  listen: unlisten,
};

export function getCurrentWindow() {
  return tab;
}

export const Effect = { Mica: 'mica', Acrylic: 'acrylic', Blur: 'blur', Tabbed: 'tabbed' } as const;
export const EffectState = { Active: 'active', Inactive: 'inactive', FollowsWindowActiveState: 'followsWindowActiveState' } as const;
