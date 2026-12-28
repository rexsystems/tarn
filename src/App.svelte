<script lang="ts">
  import { t as tr, i18n, setLocale, localeOptions } from './lib/i18n.svelte';
  import Stats from './lib/components/Stats.svelte';
  import AccountMenu from './lib/components/AccountMenu.svelte';
  import PhoneRemote from './lib/components/PhoneRemote.svelte';
  import RemoteQuick from './lib/components/RemoteQuick.svelte';
  import ListenTogether from './lib/components/ListenTogether.svelte';
  import JamQuick from './lib/components/JamQuick.svelte';
  import { jam, jamPrefs } from './lib/jam.svelte';
  import Shortcuts from './lib/components/Shortcuts.svelte';
  import { appCombo, actionFor, appShortcuts } from './lib/shortcuts';
  import { onMount, untrack } from 'svelte';
  import { cubicOut } from 'svelte/easing';
  import { listen } from '@tauri-apps/api/event';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { api, type PlaylistPrivacy } from './lib/api';
  import type {
    ArtistPage, AuthStatus, Collection, Explore, GenrePage, Home, Library,
    Lyrics, LyricsTranslation, PlayerState, PlaylistCard, Related, SearchResults, Settings as SettingsT,
    Shelf, ShelfItem, Track, View, CtxTarget, LyricsFont, LyricsStyle, ExportStatus,
  } from './lib/types';
  import { coverFor, itemToTrack, preloadNowCover } from './lib/cover';
  import {
    clearHomeCaches,
    homeCacheKey,
    homeFeedOk,
    homeFingerprint,
    isHomeUpgrade,
    readHomeCache,
    warmHomeCovers,
    writeHomeCache,
  } from './lib/home-cache';
  import { artistsLine, fmtCount, fmtTime, shareUrl } from './lib/format';
  import type { MenuEntry, CollTarget } from './lib/types';
  import { paintAccent } from './lib/contrast';
  import Cover from './lib/components/Cover.svelte';
  import PlaylistCover from './lib/components/PlaylistCover.svelte';
  import Hi from './lib/components/Hi.svelte';
  import IconBtn from './lib/components/IconBtn.svelte';
  import ShelfRow from './lib/components/ShelfRow.svelte';
  import LibShelf from './lib/components/LibShelf.svelte';
  import TrackTable from './lib/components/TrackTable.svelte';
  import ContextMenu from './lib/components/ContextMenu.svelte';
  import SleepTimer from './lib/components/SleepTimer.svelte';
  import ImportPlaylist from './lib/components/ImportPlaylist.svelte';
  import NewPlaylist from './lib/components/NewPlaylist.svelte';
  import LyricsStage from './lib/components/LyricsStage.svelte';
  import BgVideo from './lib/components/BgVideo.svelte';
  import LyricsLook from './lib/components/LyricsLook.svelte';
  import { LYRICS_COLORS, LYRICS_FONTS, LYRICS_STYLES } from './lib/lyricsStyles';
  import Scrobbling from './lib/components/Scrobbling.svelte';
  import { WebviewWindow } from '@tauri-apps/api/webviewWindow';
  import { Scrobbler } from './lib/scrobble';
  import { tracksToCsv } from './lib/playlistIo';
  import QueueList from './lib/components/QueueList.svelte';
  import FilterBar from './lib/components/FilterBar.svelte';
  import { off, initOffline, refreshOffline, sourceInfo, fmtBytes } from './lib/offline.svelte';
  import { filterTracks, filterNamed } from './lib/filter';
  import Slider from './lib/components/Slider.svelte';
  import Visualizer from './lib/components/Visualizer.svelte';
  import TitleBar from './lib/components/TitleBar.svelte';
  import Dropdown from './lib/components/Dropdown.svelte';
  import Toggle from './lib/components/Toggle.svelte';
  import Skeleton from './lib/components/Skeleton.svelte';
  import HomeBuilding from './lib/components/HomeBuilding.svelte';
  import GlobalSearch from './lib/components/GlobalSearch.svelte';
  import CommandPalette from './lib/components/CommandPalette.svelte';
  import type { Command } from './lib/palette';
  import MixShelf from './lib/components/MixShelf.svelte';
  import { dailyMixes, isMixId, MIX_DAYS, MIX_NAMES, MIX_PREFIX, type Mix } from './lib/mixes';
  import Toast from './lib/components/Toast.svelte';
  import UpdatePrompt from './lib/components/UpdatePrompt.svelte';
  import { fail, authPrompt, toast } from './lib/toast';
  import { friendlyError, isAuthError } from './lib/errors';
  import { localLikes, isLocalLiked, setLocalLiked, localRecents, recordRecent, localSearchHistory, recordSearch, removeSearch, loadSidePanel, saveSidePanel, type SidePanelId } from './lib/local';
  import {Home01Icon, Search01Icon, Compass01Icon, LibraryIcon, Settings02Icon, PlayIcon, PauseIcon, PreviousIcon, NextIcon, ShuffleIcon, RepeatIcon, RepeatOne01Icon, VolumeHighIcon, VolumeMute01Icon, FavouriteIcon, FavouriteFilledIcon, ThumbsDownIcon, Queue02Icon, Radio02Icon, Cancel01Icon, HistoryIcon, UserCircle02Icon, Logout03Icon, Login03Icon, MicVocalIcon, Bookmark02Icon, Notification01Icon, DiscordIcon, Globe02Icon, LanguageCircleIcon, Album02Icon, Playlist01Icon, MusicNote01Icon, SlidersHorizontalIcon, Download04Icon, Forward01Icon, WifiOff01Icon, CheckmarkCircle02Icon, Delete02Icon, PlayListAddIcon, Link01Icon, UserIcon, Add01Icon, ArrowRight01Icon, Share01Icon, MiniPlayerIcon, AudioWave01Icon, PaintBoardIcon, MoreHorizontalIcon, AutoMixIcon, PlayListSavedIcon, Tick02Icon, PencilEdit01Icon, ImageAdd01Icon, Copy01Icon, SquareLock02Icon, ArrowUp01Icon, ArrowDown01Icon, CastIcon, SubtitleIcon, ChartColumnIcon, Mic01Icon} from './lib/icons';
  import EditPlaylist from './lib/components/EditPlaylist.svelte';
  import { isPinned, togglePinned, withPinnedFirst } from './lib/pinnedPlaylists.svelte';
  import { customCover, setCustomCover, clearCustomCover, fileToCover, pickImage } from './lib/customCovers.svelte';
  import { applyTheme, applyTransparency, applyFloating, ACCENTS, hexRgb, type Theme } from './lib/theme';

  const isMac =
    typeof navigator !== 'undefined' &&
    (/Mac/i.test(navigator.platform) || /macOS|Macintosh/i.test(navigator.userAgent));
  const isPhone = typeof navigator !== 'undefined' && /Android|iPhone|iPad/i.test(navigator.userAgent);
  const isAndroid = typeof navigator !== 'undefined' && /Android/i.test(navigator.userAgent);
  let cast = $state<{ available: boolean; connected: boolean; device: string | null; playing: boolean; position: number; duration: number }>({
    available: false,
    connected: false,
    device: null,
    playing: false,
    position: 0,
    duration: 0,
  });
  const EQ_LABELS = ['60', '230', '910', '3.6k', '14k'] as const;
  type EqBands = SettingsT['eq_bands'];
  const EQ_PRESETS = $derived<{ id: string; label: string; bands: EqBands }[]>([
    { id: 'flat', label: tr('Flat'), bands: [0, 0, 0, 0, 0] },
    { id: 'bass', label: tr('Bass Boost'), bands: [7.5, 4.5, 0, -1, 0] },
    { id: 'bass-cut', label: tr('Bass Cut'), bands: [-6, -3.5, 0, 1.5, 2] },
    { id: 'treble', label: tr('Treble Boost'), bands: [-1, 0, 1, 4.5, 7] },
    { id: 'vocal', label: tr('Vocal'), bands: [-3, -1, 4, 3.5, 1] },
    { id: 'rock', label: tr('Rock'), bands: [5, 2, -1.5, 2.5, 4] },
    { id: 'electronic', label: tr('Electronic'), bands: [6, 3, -2, 2.5, 5] },
    { id: 'hiphop', label: tr('Hip-Hop'), bands: [7, 3.5, 0, 1.5, 3] },
    { id: 'night', label: tr('Late Night'), bands: [3, 1, 0, -2, -4] },
  ]);
  function eqBandsMatch(a: EqBands, b: EqBands) {
    return a.every((g, i) => Math.abs(g - b[i]) < 0.05);
  }

  let view = $state<View>({ id: 'home' });
  // Anonymous statistics: only the screen's name ("home", "search"...).
  $effect(() => {
    const id = view.id;
    const screen = `${Math.round(window.screen.width)}x${Math.round(window.screen.height)}`;
    api.trackView(id, screen).catch(() => {});
  });
  let home = $state<Home | null>(null);
  /** True until first Home cache hydrate / fetch settles - avoids a blank flash on cold start. */
  let homeBoot = $state(true);
  let explore = $state<Explore | null>(null);
  let searchQ = $state('');
  let results = $state<SearchResults | null>(null);
  let searchTab = $state<'top' | 'songs' | 'videos' | 'albums' | 'artists' | 'playlists' | 'community'>('top');
  let artist = $state<ArtistPage | null>(null);
  let collection = $state<Collection | null>(null);
  let genre = $state<GenrePage | null>(null);
  let charts = $state<Home | null>(null);
  let releases = $state<Home | null>(null);
  let library = $state<Library | null>(null);
  let history = $state<Track[] | null>(null);
  let auth = $state<AuthStatus>({ signed_in: false, mock: false, account: null, store: null });
  $effect(() => { jamPrefs.accountName = auth.account?.name ?? ''; });
  let updateCheck = $state(0);
  let appVersion = $state('0.1.0');
  const XF_DEFAULTS = {
    crossfade_seconds: 4,
    album_continuity: true,
    crossfade_curve_out: 'equal_power',
    crossfade_curve_in: 'equal_power',
    crossfade_out_len: 100,
    crossfade_in_len: 100,
    crossfade_manual: true,
    crossfade_smart: false,
    crossfade_filter: 'off',
    bpm_match: false,
    bpm_max_change: 6,
    bpm_beat_align: true,
    bpm_return_seconds: 8,
    bpm_keylock: false,
  } satisfies Partial<SettingsT>;
  const XF_CURVES = $derived([
    { value: 'equal_power', label: tr('Equal power') },
    { value: 'linear', label: tr('Linear') },
    { value: 's_curve', label: tr('S-curve') },
    { value: 'logarithmic', label: tr('Logarithmic') },
    { value: 'exponential', label: tr('Exponential') },
  ]);
  let settings = $state<SettingsT>({ quality: 'high', language: 'en', region: 'US', notifications: false, discord_presence: true, autoplay: true, resume_on_start: false, cache_max_mb: 1024, offline_mode: false, crossfade: true, eq_enabled: false, eq_bands: [0, 0, 0, 0, 0], listening_stats: true, analytics: true, shortcuts: {}, global_hotkeys: {}, tray_icon: false, close_to_tray: false, normalize: false, normalize_target: -14, auto_dj: false, lyrics_karaoke: true, lyrics_glow: true, lyrics_blur: true, lyrics_dots: true, lyrics_size: 100, phone_remote: false, daily_mixes: true, ...XF_DEFAULTS });
  const eqPresetId = $derived(
    EQ_PRESETS.find((p) => eqBandsMatch(settings.eq_bands, p.bands))?.id ?? null,
  );
  function resetCrossfade() {
    Object.assign(settings, XF_DEFAULTS);
    api.setSettings(settings);
  }
  let player = $state<PlayerState>({
    track: null, playing: false, loading: false, buffering: false, buffered: 0,
    position: 0, duration: 0,
    volume: 0.85, queue: [], index: 0, error: null, accent: null,
    shuffle: false, repeat: 'off', liked: false, disliked: false, autoplay: true,
  });
  let loading = $state(false);
  // Shared page-loading flag: bump so a slower Home/search/etc. finish can't
  // clear the skeleton while a newer page fetch is still in flight.
  let pageLoad = 0;
  function beginPageLoad() {
    loading = true;
    return ++pageLoad;
  }
  function endPageLoad(token: number) {
    if (token === pageLoad) loading = false;
  }
  // Local "find in this list" filters. Cleared whenever the view changes.
  let filterQ = $state('');
  let sideQ = $state('');
  let fCollection = $derived(collection ? filterTracks(collection.tracks, filterQ) : []);
  const LIKED_PREVIEW = 10;
  let likedAll = $state(false);
  let fLiked = $derived(filterTracks((library?.liked ?? []).filter((t) => !off.offline || off.playable.has(t.id)), filterQ));
  let likedShown = $derived(likedAll ? fLiked : fLiked.slice(0, LIKED_PREVIEW));
  let fPlaylists = $derived(filterNamed((library?.playlists ?? []).filter((p) => !off.offline || offSrcIds.has(p.id)), filterQ));
  let fAlbums = $derived(filterNamed((library?.albums ?? []).filter((a) => !off.offline || offSrcIds.has(a.id)), filterQ, (a) => a.subtitle ?? ''));
  let fArtists = $derived(off.offline ? [] : filterNamed(library?.artists ?? [], filterQ));
  let fSide = $derived(filterNamed(library?.playlists ?? [], sideQ));
  let fHistory = $derived(filterTracks(history ?? [], filterQ));
  // ---- offline / downloads ----
  const ONLINE_ONLY = new Set(['home', 'explore', 'search', 'charts', 'new-releases', 'genre']);
  let dlTracks = $state<Track[]>([]);
  /** MP3 export progress (desktop only). */
  let exp = $state<ExportStatus | null>(null);
  const canExport = !isPhone;
  let fDl = $derived(filterTracks(dlTracks, filterQ));
  let confirmRm = $state<string | null>(null);
  let colSourceId = $derived(
    view.id === 'playlist' ? (isMixId(view.playlistId) ? null : view.playlistId) : view.id === 'album' ? view.albumId : null,
  );
  let colSrc = $derived(sourceInfo(colSourceId));
  let dlBusy = $derived((off.status?.queued ?? 0) + (off.status?.active.length ?? 0) > 0);
  let dlDone = $derived(
    (off.status?.sources ?? []).reduce((n, s) => n + s.done, 0),
  );
  let dlTotal = $derived(
    (off.status?.sources ?? []).reduce((n, s) => n + s.total, 0),
  );
  // Offline library: only what is on disk.
  let offSrcIds = $derived(new Set((off.status?.sources ?? []).map((s) => s.id)));
  let sidePlaylists = $derived(
    withPinnedFirst(off.offline ? fSide.filter((p) => offSrcIds.has(p.id)) : fSide),
  );
  $effect(() => {
    void JSON.stringify(view);
    filterQ = '';
    confirmRm = null;
  });
  $effect(() => {
    const m = off.mode;
    if (settings.offline_mode !== m) settings.offline_mode = m;
  });
  // Keep the "Downloaded songs" list fresh while the Downloads page is open.
  $effect(() => {
    void off.status?.downloaded.length;
    if (view.id === 'downloads') loadDownloads();
  });
  // Seek-bar waveform of the current track (polled until it is analysed).
  let wave = $state<number[] | null>(null);
  // Derived so the poll restarts only when the track changes, not on every tick.
  let waveId = $derived(player.track?.id);
  $effect(() => {
    const id = waveId;
    const on = !!settings.seek_waveform;
    wave = null;
    if (!id || !on) return;
    let stop = false;
    let tries = 0;
    const poll = () => {
      if (stop) return;
      api.trackWave(id).then((w) => {
        if (stop) return;
        if (w && w.length) wave = w;
        else if (++tries < 60) timer = setTimeout(poll, tries < 5 ? 1500 : 4000);
      }).catch(() => {});
    };
    let timer: ReturnType<typeof setTimeout> | undefined = setTimeout(poll, 300);
    return () => { stop = true; clearTimeout(timer); };
  });
  // Playback speed / reverb presets (the backend clamps and applies them).
  const FX_PRESETS: Record<string, { speed: number; speed_keep_pitch: boolean; reverb: number }> = {
    normal: { speed: 1, speed_keep_pitch: false, reverb: 0 },
    nightcore: { speed: 1.25, speed_keep_pitch: false, reverb: 0 },
    slowed: { speed: 0.85, speed_keep_pitch: false, reverb: 0.35 },
  };
  let fxPreset = $derived.by(() => {
    const s = settings.speed ?? 1, k = !!settings.speed_keep_pitch, r = settings.reverb ?? 0;
    for (const [name, p] of Object.entries(FX_PRESETS)) {
      if (Math.abs(p.speed - s) < 0.001 && p.speed_keep_pitch === k && Math.abs(p.reverb - r) < 0.001) return name;
    }
    return 'custom';
  });
  function applyFxPreset(name: string) {
    const p = FX_PRESETS[name];
    if (p) Object.assign(settings, p);
    else if (fxPreset === 'normal') Object.assign(settings, { speed: 1.1, speed_keep_pitch: true, reverb: 0 });
    api.setSettings(settings);
  }
  function fmtSpeed(v: number): string {
    return `${(Math.round(v * 100) / 100).toString()}×`;
  }
  let libLoading = $state(false);
  // True while `library` holds only the cached / sidebar-fast subset.
  let libPartial = $state(false);
  let chip = $state<string | null>(null);
  let mainEl: HTMLElement | undefined = $state();
  let likes = $state<Track[]>(localLikes());
  // Disliked song ids, remembered here so the thumbs-down stays lit when the
  // song comes up again (the player state only knows the current track).
  const DISLIKE_KEY = 'tarn.disliked.v1';
  let dislikedIds = $state<string[]>((() => {
    try { const v = JSON.parse(localStorage.getItem(DISLIKE_KEY) ?? '[]'); return Array.isArray(v) ? v.slice(-2000) : []; } catch { return []; }
  })());
  function isDisliked(id: string) { return dislikedIds.includes(id); }
  function setDisliked(id: string, on: boolean) {
    const has = dislikedIds.includes(id);
    if (on === has) return;
    dislikedIds = on ? [...dislikedIds, id].slice(-2000) : dislikedIds.filter((x) => x !== id);
    try { localStorage.setItem(DISLIKE_KEY, JSON.stringify(dislikedIds)); } catch {}
  }
  let recents = $state<Track[]>(localRecents());
  let searchHist = $state<string[]>(localSearchHistory());
  type HistEntry = { view: View; scroll: number; searchQ: string; results: SearchResults | null; searchTab: typeof searchTab };
  let backStack = $state<HistEntry[]>([]);
  let fwdStack = $state<HistEntry[]>([]);
  let navLock = false;
  type PanelId = SidePanelId;
  let queueOn = $state(false);
  let lyricsOn = $state(false);
  let relatedOn = $state(false);
  /** Which side-panel body to show when not fullscreen. */
  let panelFocus = $state<PanelId | null>(null);
  let panelRestored = false;
  let sidePanelOn = $derived(queueOn || lyricsOn || relatedOn);
  let sidePanelView = $derived.by((): PanelId | null => {
    if (panelFocus === 'queue' && queueOn) return 'queue';
    if (panelFocus === 'lyrics' && lyricsOn) return 'lyrics';
    if (panelFocus === 'related' && relatedOn) return 'related';
    if (relatedOn) return 'related';
    if (lyricsOn) return 'lyrics';
    if (queueOn) return 'queue';
    return null;
  });
  let expanded = $state(false);
  /** Stays true through the NP outro so chrome/layout don't snap under the fade. */
  let npLayer = $state(false);
  /** One-shot class for staged art/meta enter (not re-fired on track skip). */
  let npEntering = $state(false);
  let npEnterTimer: ReturnType<typeof setTimeout> | null = null;
  let npOutroTimer: ReturnType<typeof setTimeout> | null = null;
  let npShow = $state(true);
  let npHoverChrome = $state(false);
  let npHideTimer: ReturnType<typeof setTimeout> | undefined;

  /** Immersive open/close: fade + soft scale from the player. */
  function npReveal(_node: Element, { duration = 460 }: { duration?: number } = {}) {
    const reduce =
      typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
    const d = reduce ? 0 : duration;
    return {
      duration: d,
      easing: cubicOut,
      css: (t: number) => {
        const s = 0.972 + 0.028 * t;
        return `opacity:${t};transform:scale(${s});transform-origin:50% 62%`;
      },
    };
  }

  /** Side panel / Up Next rail: slide from the right on open and close. */
  function sideReveal(
    _node: Element,
    { duration = 340, x = 22 }: { duration?: number; x?: number } = {},
  ) {
    const reduce =
      typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
    const d = reduce ? 0 : duration;
    return {
      duration: d,
      easing: cubicOut,
      css: (t: number) => {
        const u = 1 - t;
        return `opacity:${t};transform:translateX(${u * x}px) scale(${0.98 + 0.02 * t})`;
      },
    };
  }

  function clearNpTimers() {
    if (npEnterTimer) {
      clearTimeout(npEnterTimer);
      npEnterTimer = null;
    }
    if (npOutroTimer) {
      clearTimeout(npOutroTimer);
      npOutroTimer = null;
    }
  }

  function openExpanded() {
    clearNpTimers();
    expanded = true;
    npLayer = true;
    npShow = true;
    npEntering = true;
    npEnterTimer = setTimeout(() => {
      npEntering = false;
      npEnterTimer = null;
    }, 620);
  }

  function closeExpanded() {
    if (!expanded && !npLayer) return;
    npShow = true;
    npEntering = false;
    clearNpTimers();
    if (npHideTimer) clearTimeout(npHideTimer);
    expanded = false;
    // Safety if outroend never fires (duration 0 / interrupted).
    npOutroTimer = setTimeout(() => {
      if (!expanded) {
        npLayer = false;
        npEntering = false;
      }
      npOutroTimer = null;
    }, 700);
  }

  function toggleExpanded() {
    if (expanded) closeExpanded();
    else openExpanded();
  }

  function onNpOutroEnd() {
    npLayer = false;
    npShow = true;
    npEntering = false;
    if (npOutroTimer) {
      clearTimeout(npOutroTimer);
      npOutroTimer = null;
    }
  }
  let npSlide = $state<'next' | 'prev' | null>(null);
  let npPrevId = '';
  let npPrevIndex = 0;
  let volHud = $state<number | null>(null);
  let volHudTimer: ReturnType<typeof setTimeout> | undefined;
  let volBeforeMute = 0.85;
  let remoteQuick = $state<{ openRemote: () => Promise<void>; running: () => boolean } | null>(null);
  let titleClipEl: HTMLDivElement | null = $state(null);
  let titleEl: HTMLDivElement | null = $state(null);
  let titleOverflow = $state(false);
  let lyrics = $state<Lyrics | null>(null);
  let related = $state<Related | null>(null);
  let ctx = $state<CtxTarget | null>(null);
  let addTitle = $state('');
  let cacheUsed = $state(0);
  let cacheMax = $state(1024 * 1024 * 1024);

  /** idle | out (fade stale) | in (fresh settle) - only for cache → live swaps */
  let homeAnim = $state<'idle' | 'out' | 'in'>('idle');
  let homeApplyGen = 0;
  function dedupeTracks(list: Track[]): Track[] {
    const seen = new Set<string>();
    return list.filter((t) => t.id && !seen.has(t.id) && (seen.add(t.id), true));
  }

  let accentWasFixed = false;
  $effect(() => {
    // A fixed accent from settings wins over the colour of the cover art.
    const fixed = hexRgb(settings.accent_color);
    const rgb = fixed ?? player.accent;
    const root = document.documentElement.style;
    if (!rgb && accentWasFixed) {
      // Fixed accent turned off with nothing playing: back to the default.
      for (const p of ['--accent-rgb', '--accent', '--accent-dim', '--accent-fg', '--accent-fg-rgb']) root.removeProperty(p);
    }
    accentWasFixed = !!fixed;
    if (rgb) {
      const [r, g, b] = rgb;
      const paint = paintAccent(r, g, b);
      root.setProperty('--accent-rgb', paint.rgb);
      root.setProperty('--accent', paint.css);
      root.setProperty('--accent-dim', paint.dim);
      root.setProperty('--accent-fg', paint.fg);
      root.setProperty('--accent-fg-rgb', paint.fgRgb);
    }
  });
  $effect(() => {
    // Undefined until the saved settings arrive (main.ts painted the last theme).
    if (settings.theme !== undefined) applyTheme(settings.theme);
  });
  $effect(() => {
    if (settings.transparency !== undefined) void applyTransparency(settings.transparency);
  });
  $effect(() => {
    if (settings.floating_ui !== undefined) applyFloating(settings.floating_ui);
  });

  onMount(() => {
    const unsubs: Array<() => void> = [];
    (async () => {
      /* home cache is account-keyed; filled after auth() below */
      likes = localLikes();
      recents = localRecents();
      if (!panelRestored && !isPhone) {
        panelRestored = true;
        const saved = loadSidePanel();
        if (saved) applySidePanel(saved);
      }
      try {
        player = await api.state();
        // Both the global hotkeys and the tray menu can ask to like the track.
        for (const ev of ['hotkey', 'tray']) {
          unsubs.push(await listen<string>(ev, (e) => {
            if (!player.track) return;
            if (e.payload === 'like') void toggleLike();
            else if (e.payload === 'dislike') void toggleDislike();
          }));
        }
        unsubs.push(await listen<string>('toast', (e) => {
          if (e.payload) toast(String(e.payload), 'info', 3600);
        }));
        await initOffline((offline, was) => {
          if (offline && !was) {
            toast(off.mode ? tr('Offline mode: only downloaded songs play') : tr("You're offline. Downloaded music still plays"), 'info', 4200);
            if (ONLINE_ONLY.has(view.id)) go({ id: 'downloads' }, { replace: true });
          } else if (!offline && was) {
            toast(tr('Back online'), 'info', 2500);
            if (auth.signed_in) loadLibrary({ retries: 1 });
            if (view.id === 'home') loadHome();
          }
        });
        auth = await api.auth();
        settings = await api.settings();
        setLocale(settings.ui_language);
        if (!Array.isArray(settings.eq_bands) || settings.eq_bands.length !== 5) {
          settings.eq_bands = [0, 0, 0, 0, 0];
        }
        settings.eq_enabled = !!settings.eq_enabled;
        if (settings.listening_stats == null) settings.listening_stats = true;
        settings.shortcuts ??= {};
        settings.global_hotkeys ??= {};
        settings.normalize = !!settings.normalize;
        if (settings.normalize_target == null || Number.isNaN(Number(settings.normalize_target))) settings.normalize_target = -14;
        if (settings.crossfade_manual == null) settings.crossfade_manual = true;
        if (settings.cache_max_mb == null || Number.isNaN(Number(settings.cache_max_mb))) {
          settings.cache_max_mb = 1024;
        }
        syncCacheCustomFromSettings();
        const acct = auth.signed_in ? (auth.account?.name ?? 'user') : 'anon';
        if (auth.signed_in) {
          // Drop any leftover logged-out snapshot so we never flash it.
          try { localStorage.removeItem(homeCacheKey('anon')); } catch {}
        }
        // Disk caches first — paint Home + sidebar playlists before any network.
        try {
          const disk = await api.homeCached();
          if (disk?.shelves?.length) home = disk;
        } catch {}
        if (!home) home = readHomeCache(acct);
        if (home) {
          warmHomeCovers(home);
          homeBoot = false;
          writeHomeCache(home, acct);
        }
        if (auth.signed_in) {
          try {
            const cached = await api.libraryCached();
            if (cached) {
              library = cached;
              libPartial = true;
              libLoading = false;
            }
          } catch {}
        }
      } catch {}
      if (!auth.signed_in && player.track && isLocalLiked(player.track.id)) {
        player.liked = true;
      }
      try {
        const sess = await api.savedSession();
        if (sess?.search_q) searchQ = sess.search_q;
        if (sess?.view && (sess.view.id as string) === 'smart') sess.view = { id: 'home' };
        if (sess?.view && sess.view.id) {
          await go(sess.view, { replace: true, scroll: sess.scroll ?? 0 });
          if (sess.view.id === 'search' && sess.search_q) {
            await runSearch(sess.search_q, { replace: true });
          }
        }
      } catch {}
      // Don't await Home before Library: that left playlists as skeletons
      // for the whole Home network round-trip.
      if (view.id === 'home') void loadHome();
      if (auth.signed_in) {
        void loadLibrary();
      } else {
        // restore_session may finish after first auth(); listen('auth') handles
        // the happy path. Poll for a bit in case the event was missed while
        // account_menu was still retrying.
        let tries = 0;
        const poll = () => {
          tries += 1;
          api.auth().then((a) => {
            if (!a.signed_in) {
              if (tries < 20) setTimeout(poll, 500);
              return;
            }
            auth = a;
            void api.libraryCached().then((cached) => {
              if (cached && !library) {
                library = cached;
                libPartial = true;
                libLoading = false;
              }
            }).catch(() => {});
            void loadLibrary({ retries: 4 });
            if (!home) void loadHome();
          }).catch(() => {
            if (tries < 20) setTimeout(poll, 500);
          });
        };
        setTimeout(poll, 400);
      }
    })();
    import('@tauri-apps/api/app').then((m) => m.getVersion()).then((v) => { appVersion = v; }).catch(() => {});
    if (isAndroid) {
      api.castStatus().then((c) => { cast = c; }).catch(() => {});
      listen<typeof cast>('cast', (e) => {
        cast = e.payload;
        if (cast.connected) {
          player.playing = cast.playing;
          player.position = cast.position;
          if (cast.duration > 0) player.duration = cast.duration;
        }
      });
    }
    listen<PlayerState>('player', (e) => {
      const next = e.payload;
      // The backend leaves the queue out of unchanged updates (it can be
      // thousands of tracks): keep the same array so nothing is re-parsed,
      // re-proxied or re-rendered five times a second.
      if (next.queue_same) next.queue = player.queue;
      // Heart: pending tap wins, else any known like (library / local) fills an
      // empty backend heart. Unlike removes the id from those sets first, so
      // this does not re-light after removelike. Stopping the patch after
      // library load made liked songs flash then go empty whenever liked_ids
      // lagged the list on screen.
      if (pendingRating && next.track?.id === pendingRating.id) {
        next.liked = pendingRating.liked;
        next.disliked = pendingRating.disliked;
      } else if (next.track) {
        const id = next.track.id;
        if (!next.liked && knownLikedId(id)) {
          next.liked = true;
          next.disliked = false;
        }
        if (!next.liked && isDisliked(id)) next.disliked = true;
      }
      if (next.error) {
        if (isAuthError(next.error)) {
          next.error = null;
          authPrompt('expired');
        } else {
          next.error = friendlyError(next.error, "Can't play this track");
        }
      }
      if (cast.connected) {
        next.playing = cast.playing;
        next.position = cast.position;
        if (cast.duration > 0) next.duration = cast.duration;
      }
      player = next;
    }).then((u) => unsubs.push(u));
    listen<ExportStatus>('export', (e) => {
      const was = exp?.running;
      exp = e.payload;
      if (was && !e.payload.running) {
        const s = e.payload;
        const n = s.done + s.skipped;
        if (s.failed) toast(tr('Exported {n} songs as MP3, {f} failed', { n, f: s.failed }), 'error', 6000);
        else if (n) toast(tr('Exported {n} songs as MP3 to {dir}', { n, dir: s.dir ?? '' }), 'info', 6000);
      }
    }).then((u) => unsubs.push(u));
    api.exportStatus().then((s) => { exp = s; }).catch(() => {});
    listen<{ error?: string; expired?: boolean }>('auth', (ev) => {
      // The session could not be renewed: ask for a new sign-in instead of
      // showing an empty library.
      if (ev.payload?.expired) {
        authPrompt('expired');
        return;
      }
      if (ev.payload?.error) {
        toast(tr("Sign-in didn't work: YouTube Music still sees you as signed out. Close the sign-in window and try again; if it keeps failing, send the diagnostics."), 'error', 9000);
      }
      api.auth().then(async (a) => {
        const was = auth.signed_in;
        const wasName = auth.account?.name ?? null;
        auth = a;
        if (a.signed_in !== was) {
          explore = null;
          if (!a.signed_in) {
            // Sign-out: drop personalized feed.
            clearHomeCaches();
            try { await api.clearHomeCache(); } catch {}
            home = null;
            homeBoot = true;
          } else {
            // Sign-in: never wipe the cache - paint this account's snapshot if we have one.
            try { localStorage.removeItem(homeCacheKey('anon')); } catch {}
            const acct = a.account?.name ?? 'user';
            if (!home?.shelves?.length) {
              try {
                const disk = await api.homeCached();
                if (disk?.shelves?.length) home = disk;
              } catch {}
              if (!home) home = readHomeCache(acct);
              if (home) {
                warmHomeCovers(home);
                homeBoot = false;
              }
            }
          }
        } else if (
          a.signed_in &&
          wasName &&
          a.account?.name &&
          a.account.name !== wasName
        ) {
          // Switched Google account in-session.
          clearHomeCaches();
          try { await api.clearHomeCache(); } catch {}
          home = null;
          homeBoot = true;
        }
        if (a.signed_in) {
          const libDone = loadLibrary({ retries: was ? 2 : 4 });
          loadHome();
          if (view.id === 'explore') loadExplore();
          // Push likes made while signed out - once per session, and only
          // the ones the account doesn't have yet. This used to re-like every
          // locally known song on every auth event (thousands of requests).
          if (!likesPushed) {
            likesPushed = true;
            void Promise.resolve(libDone).finally(() => {
              const have = new Set((library?.liked ?? []).map((t) => t.id));
              if (!library?.liked?.length) return; // unknown: don't guess
              const missing = localLikes().filter((t) => !have.has(t.id)).slice(0, 50);
              (async () => {
                for (const t of missing) {
                  await api.like(t.id, 'like').catch(() => {});
                  await new Promise((r) => setTimeout(r, 250));
                }
              })();
            });
          }
        } else if (was) {
          library = null;
          loadHome();
        }
      });
    }).then((u) => unsubs.push(u));
    listen<Home>('home-partial', (e) => {
      // Live shelves while continuations / expands still run. Ignore during mood chips.
      if (chip) return;
      const h = e.payload;
      if (!h?.shelves?.length) return;
      if (!isHomeUpgrade(h, home)) return;
      home = h;
      homeBoot = false;
      // Don't kill Explore/artist/etc. skeletons when Home streams in the background.
      if (view.id === 'home') loading = false;
      if (homeFeedOk(h)) writeHomeCache(h, auth.signed_in ? (auth.account?.name ?? 'user') : 'anon');
    }).then((u) => unsubs.push(u));

    const keys = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement)?.tagName;
      const typing = tag === 'INPUT' || tag === 'TEXTAREA' || (e.target as HTMLElement)?.isContentEditable;
      const combo = appCombo(e);
      const action = combo ? actionFor(appShortcuts(settings.shortcuts), combo) : null;
      const cmdK = isMac && combo === 'Cmd+K' && appShortcuts(settings.shortcuts).palette === 'Ctrl+K';
      // A bare key bound to it must still type in text fields.
      if ((action === 'palette' || cmdK) && (!typing || e.ctrlKey || e.metaKey || e.altKey)) {
        e.preventDefault();
        paletteOpen = !paletteOpen;
        return;
      }
      if (paletteOpen) return;
      if (action === 'search' && !typing) {
        e.preventDefault();
        openSearch();
        return;
      }
      if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === 'f') {
        const el = document.getElementById('filter-input');
        if (el) {
          e.preventDefault();
          el.focus();
          (el as HTMLInputElement).select();
          return;
        }
      }
      if (!typing && (e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'a') {
        e.preventDefault();
        return;
      }
      if (typing) return;
      if ((e.altKey && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')) || e.key === 'BrowserBack' || e.key === 'BrowserForward') {
        e.preventDefault();
        if (e.key === 'ArrowLeft' || e.key === 'BrowserBack') goBack();
        else goFwd();
        return;
      }
      if (action === 'play_pause' || e.code === 'MediaPlayPause') {
        e.preventDefault();
        api.toggle();
      } else if (action === 'next') {
        e.preventDefault();
        api.next();
      } else if (action === 'prev') {
        e.preventDefault();
        api.prev();
      } else if (action === 'seek_forward') {
        e.preventDefault();
        api.seek(player.position + 5);
      } else if (action === 'seek_back') {
        e.preventDefault();
        api.seek(Math.max(0, player.position - 5));
      } else if (action === 'volume_up' || action === 'volume_down') {
        e.preventDefault();
        setVolumePrecise(player.volume + (action === 'volume_up' ? 0.05 : -0.05));
      } else if (action === 'like') {
        e.preventDefault();
        void toggleLike();
      } else if (e.code === 'MediaTrackNext') {
        api.next();
      } else if (e.code === 'MediaTrackPrevious') {
        api.prev();
      } else if (e.key === 'F11') {
        e.preventDefault();
        void toggleWindowFullscreen();
      } else if (e.key === 'Escape') {
        if (expanded || npLayer) closeExpanded();
        else if (sidePanelOn) closePanels();
        else if (ctx) ctx = null;
      }
    };
    window.addEventListener('keydown', keys);

    const mouseNav = (e: MouseEvent) => {
      if (e.button === 3 || e.button === 4) {
        e.preventDefault();
        if (e.type !== 'mousedown') {
          if (e.button === 3) goBack();
          else goFwd();
        }
      }
    };
    window.addEventListener('mousedown', mouseNav, true);
    window.addEventListener('mouseup', mouseNav, true);
    window.addEventListener('auxclick', mouseNav, true);

    const tick = setInterval(() => rememberUi(), 3000);
    const onHide = () => {
      rememberUi();
      api.saveSessionNow().catch(() => {});
    };
    window.addEventListener('pagehide', onHide);
    window.addEventListener('beforeunload', onHide);

    unsubs.push(() => {
      window.removeEventListener('mousedown', mouseNav, true);
      window.removeEventListener('mouseup', mouseNav, true);
      window.removeEventListener('auxclick', mouseNav, true);
      window.removeEventListener('pagehide', onHide);
      window.removeEventListener('beforeunload', onHide);
      clearInterval(tick);
    });

    return () => {
      unsubs.forEach((u) => u());
      window.removeEventListener('keydown', keys);
    };
  });

  function viewKey(v: View, q = searchQ): string {
    return JSON.stringify(v) + (v.id === 'search' ? `::${q}` : '');
  }

  function snapshot(): HistEntry {
    return {
      view,
      scroll: mainEl?.scrollTop ?? 0,
      searchQ,
      results,
      searchTab,
    };
  }

  function rememberUi() {
    api.rememberUi({
      view,
      search_q: searchQ || null,
      scroll: mainEl?.scrollTop ?? 0,
    }).catch(() => {});
  }

  function fillView(v: View) {
    ctx = null;
    libAddMenu = null;
    queueMenu = null;
    if (v.id === 'home' && !home) loadHome();
    if (v.id === 'explore' && !explore) loadExplore();
    // Opening Library: fetch now (cancel any boot defer).
    if (v.id === 'library') loadLibrary({ deferMs: 0 });
    if (v.id === 'artist') loadArtist(v.artistId);
    if (v.id === 'album') loadAlbum(v.albumId);
    if (v.id === 'playlist') loadPlaylist(v.playlistId);
    if (v.id === 'genre') loadGenre(v.genreId);
    if (v.id === 'charts') loadCharts();
    if (v.id === 'new-releases') loadReleases();
    if (v.id === 'history') loadHistory();
    if (v.id === 'downloads') loadDownloads();
    if (v.id === 'search') queueMicrotask(() => document.getElementById('q')?.focus());
  }

  /** Sidebar Home: show cache immediately, then quiet-refresh and soft-replace. */
  async function goHome() {
    chip = null;
    go({ id: 'home' });
    if (!home) {
      try {
        const disk = await api.homeCached();
        if (disk?.shelves?.length) home = disk;
      } catch {}
      if (!home) {
        const acct = auth.signed_in ? (auth.account?.name ?? 'user') : 'anon';
        home = readHomeCache(acct);
      }
      if (home) {
        warmHomeCovers(home);
        homeBoot = false;
      }
    }
    void loadHome();
  }

  function applyEntry(e: HistEntry) {
    navLock = true;
    view = e.view;
    searchQ = e.searchQ;
    results = e.results;
    searchTab = e.searchTab;
    fillView(e.view);
    const top = e.scroll;
    requestAnimationFrame(() => {
      requestAnimationFrame(() => {
        if (mainEl) mainEl.scrollTop = top;
        navLock = false;
      });
    });
    rememberUi();
  }

  function go(v: View, opts?: { replace?: boolean; scroll?: number }) {
    if (off.offline) {
      if (ONLINE_ONLY.has(v.id)) v = { id: 'downloads' };
      else if (v.id === 'artist') {
        toast(tr('Artist pages need a connection'), 'info', 2600);
        return;
      }
    }
    // Navigating from the fullscreen player (artist / album links) must leave
    // it, otherwise the page changes underneath and nothing seems to happen.
    if (!opts?.replace && (expanded || npLayer)) closeExpanded();
    if (!opts?.replace && !navLock && viewKey(v) !== viewKey(view)) {
      backStack = [...backStack, snapshot()];
      fwdStack = [];
    }
    view = v;
    ctx = null;
    fillView(v);
    const top = opts?.scroll ?? 0;
    requestAnimationFrame(() => {
      if (mainEl) mainEl.scrollTop = top;
    });
    rememberUi();
  }

  function goBack() {
    const prev = backStack[backStack.length - 1];
    if (!prev) return;
    backStack = backStack.slice(0, -1);
    fwdStack = [...fwdStack, snapshot()];
    applyEntry(prev);
  }

  function goFwd() {
    const next = fwdStack[fwdStack.length - 1];
    if (!next) return;
    fwdStack = fwdStack.slice(0, -1);
    backStack = [...backStack, snapshot()];
    applyEntry(next);
  }

  function needAccount(reason: 'like' | 'dislike' | 'save' | 'playlist' | 'subscribe' | 'expired' | 'continue'): boolean {
    if (auth.signed_in) return false;
    authPrompt(reason);
    return true;
  }

  // iOS webviews often refuse clipboard writes; then show the text so it can be selected by hand.
  let diagText = $state<string | null>(null);

  let setQuery = $state('');
  let setEl = $state<HTMLElement | null>(null);
  let setEmpty = $state(false);
  let setSec = $state('general');
  const SET_SECS: [string, string][] = [
    ['general', 'General'],
    ['playback', 'Playback'],
    ['transitions', 'Transitions'],
    ['sound', 'Sound'],
    ['lyrics', 'Lyrics & visuals'],
    ['storage', 'Storage'],
    ['connect', 'Connections'],
    ['system', 'System'],
    ['about', 'About'],
  ];
  function jumpSetSec(id: string) {
    setSec = id;
    document.getElementById('set-' + id)?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  }
  function applySetFilter() {
    if (!setEl) return;
    const q = setQuery.trim().toLowerCase();
    let any = false;
    setEl.querySelectorAll<HTMLElement>('.set-sec').forEach((sec) => {
      const titleHit = !!q && (sec.querySelector('.set-h')?.textContent ?? '').toLowerCase().includes(q);
      let shown = 0;
      sec.querySelectorAll<HTMLElement>('.set-card > *').forEach((row) => {
        const hit = !q || titleHit || (row.textContent ?? '').toLowerCase().includes(q);
        row.style.display = hit ? '' : 'none';
        if (hit) shown++;
      });
      sec.style.display = shown ? '' : 'none';
      if (shown) any = true;
    });
    const nav = setEl.querySelector<HTMLElement>('.set-nav');
    if (nav) nav.style.display = q ? 'none' : '';
    setEmpty = !!q && !any;
  }
  $effect(() => {
    void setQuery;
    if (!setEl) return;
    applySetFilter();
    const mo = new MutationObserver(() => applySetFilter());
    mo.observe(setEl, { childList: true, subtree: true });
    return () => mo.disconnect();
  });
  $effect(() => {
    if (view.id !== 'settings' || !setEl) return;
    const root = setEl.closest('.main') ?? setEl;
    const secs = [...setEl.querySelectorAll<HTMLElement>('.set-sec')];
    if (!secs.length) return;
    const io = new IntersectionObserver(
      (entries) => {
        const visible = entries
          .filter((e) => e.isIntersecting)
          .sort((a, b) => a.boundingClientRect.top - b.boundingClientRect.top);
        const id = visible[0]?.target.id?.replace(/^set-/, '');
        if (id) setSec = id;
      },
      { root: root instanceof Element ? root : null, rootMargin: '-12% 0px -70% 0px', threshold: 0 },
    );
    secs.forEach((s) => io.observe(s));
    return () => io.disconnect();
  });
  async function copyDiagnostics() {
    let text = '';
    try {
      text = await api.diagnostics();
    } catch (e) {
      fail(e, "Couldn't read diagnostics");
      return;
    }
    try {
      await navigator.clipboard.writeText(text);
      toast(tr('Diagnostics copied'), 'info', 2500);
    } catch {
      diagText = text;
    }
  }
  let homeInflight: Promise<void> | null = null;
  /** Startup triggers Home from several places; share one request. */
  function loadHome(params?: string | null): Promise<void> {
    if (params) return loadHomeNow(params);
    homeInflight ??= loadHomeNow(params).finally(() => { homeInflight = null; });
    return homeInflight;
  }
  function sleep(ms: number) {
    return new Promise<void>((r) => setTimeout(r, ms));
  }
  /** Paint live Home; crossfade when replacing a cached snapshot that actually changed. */
  async function applyHome(h: Home, animate: boolean) {
    const gen = ++homeApplyGen;
    const prev = home;
    // Never let a logged-out thin race wipe Listen again / New releases from cache.
    if (prev && !isHomeUpgrade(h, prev)) {
      homeAnim = 'idle';
      return;
    }
    const changed = !!prev && homeFingerprint(prev) !== homeFingerprint(h);
    if (animate && changed) {
      homeAnim = 'out';
      await sleep(220);
      if (gen !== homeApplyGen) return;
      home = h;
      warmHomeCovers(h);
      homeAnim = 'in';
      await sleep(520);
      if (gen !== homeApplyGen) return;
      homeAnim = 'idle';
      return;
    }
    home = h;
    // First paint after the building screen: soft settle instead of a hard pop.
    homeAnim = prev ? 'idle' : 'in';
    warmHomeCovers(h);
    if (!prev) {
      await sleep(520);
      if (gen !== homeApplyGen) return;
      homeAnim = 'idle';
    }
  }
  function clearHomeFeedCache() {
    clearHomeCaches();
    void api.clearHomeCache().catch(() => {});
    home = null;
    homeAnim = 'idle';
    homeBoot = true;
    toast(tr('Home feed cache cleared'), 'info', 2500);
    if (view.id === 'home' && !off.offline) void loadHome();
    else homeBoot = false;
  }
  async function loadHomeNow(params?: string | null) {
    if (off.offline) {
      loading = false;
      homeBoot = false;
      if (view.id === 'home') go({ id: 'downloads' }, { replace: true });
      return;
    }
    const quiet = !params && !!home;
    // Quiet refresh must not steal/clear another page's skeleton (Explore, etc.).
    const token = quiet ? null : beginPageLoad();
    try {
      const h = await api.home(params);
      const before = home;
      // Partials may already have painted; only animate a real cache→live swap.
      await applyHome(h, quiet && !!before);
      if (!params && homeFeedOk(h) && isHomeUpgrade(h, before)) {
        writeHomeCache(h, auth.signed_in ? (auth.account?.name ?? 'user') : 'anon');
      }
    } catch (e) {
      if (!home) fail(e, "Couldn't load Home");
    } finally {
      if (token != null) endPageLoad(token);
      homeBoot = false;
    }
  }
  async function loadExplore() {
    if (off.offline) return;
    const token = beginPageLoad();
    try { explore = await api.explore(); } catch (e) { fail(e, "Couldn't load Explore"); } finally { endPageLoad(token); }
  }
  async function loadArtist(id: string) {
    const token = beginPageLoad();
    artist = null;
    try { artist = await api.artist(id); } catch (e) { fail(e, "Couldn't load this artist"); } finally { endPageLoad(token); }
  }
  /** Playlist/album with a downloaded copy as the offline (or failure) fallback. */
  async function openCollection(kind: 'album' | 'playlist', id: string): Promise<Collection> {
    if (isMixId(id)) return mixCollection(id);
    const local = () => api.offlineCollection(id).catch(() => null);
    if (off.offline) {
      const c = await local();
      if (c) return c;
      throw new Error("Not downloaded. Available when you're back online");
    }
    try {
      return kind === 'album' ? await api.album(id) : await api.playlist(id);
    } catch (e) {
      const c = await local();
      if (c) return c;
      throw e;
    }
  }
  async function toggleDownload() {
    const c = collection;
    const id = colSourceId;
    if (!c || !id) return;
    const have = sourceInfo(id);
    try {
      if (have) {
        if (have.done < have.total) {
          await api.offlineCancel(id);
          toast(tr('Download cancelled'), 'info', 2200);
        } else if (confirmRm === id) {
          await api.offlineRemove(id);
          confirmRm = null;
          toast(tr('Download removed'), 'info', 2200);
        } else {
          // Second tap on a finished download removes it.
          confirmRm = id;
          toast(tr('Tap again to remove this download'), 'info', 2400);
          setTimeout(() => { if (confirmRm === id) confirmRm = null; }, 3000);
        }
      } else {
        const tracks = c.tracks.filter((t) => t.id);
        if (!tracks.length) return;
        await api.offlineDownload(
          { id, kind: c.kind === 'album' ? 'album' : 'playlist', name: c.name, cover: c.cover ?? null, subtitle: c.author || artistsLine(c.artists) || null },
          tracks,
        );
        toast(tr('Downloading {n} songs', { n: tracks.length }), 'info', 2600);
      }
      refreshOffline();
    } catch (e) { fail(e, "Couldn't change this download"); }
  }
  async function toggleLikedDownload() {
    const have = sourceInfo('liked');
    try {
      if (have && have.done < have.total) {
        await api.offlineCancel('liked');
        toast(tr('Download cancelled'), 'info', 2200);
      } else if (have) {
        if (confirmRm === 'liked') {
          await api.offlineRemove('liked');
          confirmRm = null;
          toast(tr('Download removed'), 'info', 2200);
        } else {
          confirmRm = 'liked';
          toast(tr('Tap again to remove downloaded liked songs'), 'info', 2400);
          setTimeout(() => { if (confirmRm === 'liked') confirmRm = null; }, 3000);
        }
      } else {
        const tracks = (library?.liked ?? []).filter((t) => t.id);
        if (!tracks.length) return;
        await api.offlineDownload({ id: 'liked', kind: 'liked', name: 'Liked songs', cover: null, subtitle: null }, tracks);
        toast(tr('Downloading {n} liked songs', { n: tracks.length }), 'info', 2600);
      }
      refreshOffline();
    } catch (e) { fail(e, "Couldn't change this download"); }
  }
  /** Queue songs for MP3 export (they line up behind a running export). */
  async function exportMp3(tracks: Track[], folder: string | null, numbered = false) {
    const list = tracks.filter((t) => t.id);
    if (!list.length) { toast(tr('Nothing to export'), 'info', 2200); return; }
    try {
      const dir = await api.exportMp3(list, folder, numbered);
      exp = exp?.running
        ? { ...exp, total: exp.total + list.length }
        : { running: true, total: list.length, done: 0, skipped: 0, failed: 0, current: null, dir };
      toast(tr('Exporting {n} songs as MP3…', { n: list.length }), 'info', 2600);
    } catch (e) { fail(e, "Couldn't start the MP3 export"); }
  }
  async function cancelExport() {
    try { await api.exportCancel(); toast(tr('MP3 export cancelled'), 'info', 2200); } catch (e) { fail(e, "Couldn't cancel the export"); }
  }
  function exportLabel(): string {
    if (!exp?.running) return tr('MP3');
    return `${tr('Cancel')} · ${exp.done + exp.skipped + exp.failed}/${exp.total}`;
  }
  async function loadDownloads() {
    try { dlTracks = await api.offlineTracks(); } catch { dlTracks = []; }
  }
  async function loadAlbum(id: string) {
    playlistSeq++; // an unfinished playlist load must not overwrite this album
    const token = beginPageLoad();
    collection = null;
    try { collection = await openCollection('album', id); } catch (e) { fail(e, "Couldn't load this album"); } finally { endPageLoad(token); }
  }
  // A newer open (or leaving the page) makes the slower, older load drop its result.
  let playlistSeq = 0;
  /** Visibility of the open playlist, only set when this account owns it. */
  let plPrivacy = $state<{ id: string; value: PlaylistPrivacy; busy: boolean } | null>(null);
  const bareId = (id: string) => id.replace(/^VL/, '');

  function loadPrivacy(id: string, seq: number) {
    plPrivacy = null;
    const bare = bareId(id);
    if (!auth.signed_in || off.offline || bare === 'LM' || bare === 'SE' || bare.startsWith('RD') || isMixId(bare)) return;
    api.playlistPrivacy(bare)
      .then((v) => { if (v && seq === playlistSeq) plPrivacy = { id: bare, value: v, busy: false }; })
      .catch(() => {});
  }

  async function setPlaylistPrivacy(v: PlaylistPrivacy) {
    const p = plPrivacy;
    if (!p || p.busy) return;
    const was = p.value;
    plPrivacy = { ...p, value: v, busy: true };
    try {
      await api.playlistSetPrivacy(p.id, v);
      const label = v === 'PUBLIC' ? tr('Public') : v === 'UNLISTED' ? tr('Unlisted') : tr('Private');
      toast(tr('Playlist is now {v}', { v: label.toLowerCase() }), 'info', 2400);
    } catch (e) {
      if (plPrivacy?.id === p.id) plPrivacy = { ...plPrivacy, value: was };
      fail(e, "Couldn't change who can see this playlist");
    } finally {
      if (plPrivacy?.id === p.id) plPrivacy = { ...plPrivacy, busy: false };
    }
  }

  // ---- daily mixes: made on this device from the listen log ----
  let mixes = $state<Mix[]>([]);
  const MIX_KEY = 'tarn.mixes.v1';
  let mixJob: Promise<void> | null = null;
  const mixDay = () => new Date().toDateString();
  /** Mixes as shown now: nothing disliked since they were made. */
  let shownMixes = $derived(
    settings.daily_mixes === false ? [] : mixes
      .map((m) => ({ ...m, tracks: m.tracks.filter((t) => !dislikedIds.includes(t.id)) }))
      .filter((m) => m.tracks.length > 0),
  );
  function loadMixes(): Promise<void> {
    if (settings.daily_mixes === false) { mixes = []; return Promise.resolve(); }
    mixJob ??= (async () => {
      const since = Math.floor(Date.now() / 1000) - MIX_DAYS * 86400;
      const [listens, skips] = await Promise.all([api.getListens(since), api.getSkips(since)]);
      // History cleared: nothing made from it may stay either.
      if (!listens.length) {
        mixes = [];
        try { localStorage.removeItem(MIX_KEY); } catch {}
        return;
      }
      const day = mixDay();
      const fresh = () => dailyMixes({ listens, skips, liked: library?.liked?.length ? library.liked : localLikes(), disliked: dislikedIds });
      let saved: { day: string; mixes: Mix[] } | null = null;
      try { saved = JSON.parse(localStorage.getItem(MIX_KEY) || 'null'); } catch {}
      if (saved?.day === day && Array.isArray(saved.mixes) && saved.mixes.length) {
        // Same songs all day; only their order on Home follows the clock.
        const order = fresh().map((m) => m.id);
        const at = (m: Mix) => { const i = order.indexOf(m.id); return i < 0 ? 99 : i; };
        mixes = [...saved.mixes].sort((a, b) => at(a) - at(b));
        return;
      }
      mixes = fresh();
      // Signed in but the library isn't here yet: made again, for good, once it is.
      if (mixes.length && (!auth.signed_in || library?.liked?.length)) {
        try { localStorage.setItem(MIX_KEY, JSON.stringify({ day, mixes })); } catch {}
      }
    })().catch(() => {}).finally(() => { mixJob = null; });
    return mixJob;
  }
  $effect(() => {
    if (view.id !== 'home') return;
    void library?.liked?.length;
    void settings.daily_mixes;
    untrack(() => void loadMixes());
  });
  async function mixCollection(id: string): Promise<Collection> {
    if (!mixes.length) await loadMixes();
    const m = shownMixes.find((x) => MIX_PREFIX + x.id === id);
    if (!m) throw new Error('This mix is gone, a new one is made every day');
    return {
      kind: 'playlist', id, playlist_id: id, name: tr(MIX_NAMES[m.id].name),
      cover: m.tracks[0]?.cover ?? null, artists: [], artist_ids: [], author: tr('Made by Tarn for you'),
      year: null, description: tr(MIX_NAMES[m.id].hint), track_count: m.tracks.length, album_type: null,
      tracks: m.tracks, related: [], owned: false, saved: false,
    };
  }
  function openMix(id: string) { go({ id: 'playlist', playlistId: id }); }
  function playMix(m: Mix) {
    api.setShuffle(false).catch(() => {});
    void playTracks(m.tracks, 0);
  }
  /** Keep today's mix as a real playlist in the account. */
  async function saveMix(id: string) {
    if (needAccount('playlist')) return;
    try {
      const c = await mixCollection(id);
      const ids = c.tracks.map((t) => t.id).filter((v) => /^[\w-]{11}$/.test(v));
      if (!ids.length) { toast(tr('Nothing to add'), 'info', 2200); return; }
      const name = `${c.name} · ${new Date().toLocaleDateString(i18n.locale, { day: 'numeric', month: 'short' })}`;
      toast(tr('Saving {n} songs…', { n: ids.length }), 'info', 2000);
      const pid = await api.playlistCreateWith(name, null, 'PRIVATE');
      for (const v of ids) await api.playlistAdd(pid, v);
      toast(tr('Saved “{title}” ({n} songs)', { title: name, n: ids.length }), 'info', 2800);
      loadLibrary({ retries: 0, deferMs: 4000 });
    } catch (e) { fail(e, "Couldn't create this playlist", 'playlist'); }
  }
  const HEAD_TRACKS = 100;
  // Playlists already opened: painted at once next time (like Liked), then
  // refreshed. Whole lists live in memory; the first batch also survives a
  // restart via localStorage.
  const PL_CACHE_KEY = 'tarn.plcache.v1';
  const plMem = new Map<string, Collection>();
  function plDisk(): Record<string, Collection> {
    try { return JSON.parse(localStorage.getItem(PL_CACHE_KEY) || '{}'); } catch { return {}; }
  }
  function plCached(id: string): Collection | null {
    const bare = id.replace(/^VL/, '');
    return plMem.get(bare) ?? plDisk()[bare] ?? null;
  }
  function plRemember(id: string, c: Collection) {
    const bare = id.replace(/^VL/, '');
    plMem.set(bare, c);
    try {
      const all = plDisk();
      delete all[bare]; // re-insert last so the newest stay when trimming
      all[bare] = { ...c, tracks: c.tracks.slice(0, HEAD_TRACKS) };
      const keys = Object.keys(all);
      for (const k of keys.slice(0, Math.max(0, keys.length - 25))) delete all[k];
      localStorage.setItem(PL_CACHE_KEY, JSON.stringify(all));
    } catch {}
  }
  async function loadPlaylist(id: string) {
    // Still being created: createPlaylist reopens it with the real id.
    if (id.startsWith('pending:')) { collection = null; return; }
    if (isMixId(id)) {
      const seq = ++playlistSeq;
      const token = beginPageLoad();
      plPrivacy = null;
      collection = null;
      try {
        const c = await mixCollection(id);
        if (seq === playlistSeq) collection = c;
      } catch (e) {
        if (seq === playlistSeq) fail(e, "Couldn't load this playlist");
      } finally { if (seq === playlistSeq) endPageLoad(token); }
      return;
    }
    const seq = ++playlistSeq;
    const stale = () => seq !== playlistSeq;
    loadPrivacy(id, seq);
    const token = beginPageLoad();
    collection = null;
    try {
      const isLiked = id === 'LM' || id === 'VLLM';
      if (isLiked && library?.liked?.length) {
        // Paint the first batch from the cached library at once; the whole
        // list replaces it when the load below finishes.
        const all = library.liked;
        collection = {
          kind: 'playlist', id: 'LM', playlist_id: 'LM', name: 'Liked Music',
          cover: all[0]?.cover ?? null, artists: [], artist_ids: [], author: null,
          year: null, description: null, track_count: all.length, album_type: null,
          tracks: all.slice(0, HEAD_TRACKS), related: [], owned: true, saved: true,
        };
        endPageLoad(token);
      } else if (!isLiked && plCached(id)) {
        // Seen before: show it instantly, refresh below.
        collection = plCached(id);
        endPageLoad(token);
      } else if (!isLiked && !off.offline) {
        // First page now, the rest right after, so a big playlist opens instantly.
        const head = await api.playlistHead(id);
        if (stale()) return;
        collection = head;
        endPageLoad(token);
      }
      const full = await openCollection('playlist', id);
      if (stale()) return;
      collection = full;
      if (!isLiked) plRemember(id, full);
    } catch (e) {
      if (stale()) return;
      // Keep whatever is already on screen if only the full load failed.
      if (!collection) fail(e, "Couldn't load this playlist");
    } finally {
      if (!stale()) endPageLoad(token);
    }
  }
  async function loadGenre(id: string) {
    const token = beginPageLoad();
    genre = null;
    try { genre = await api.genre(id); } catch (e) { fail(e, "Couldn't load this page"); } finally { endPageLoad(token); }
  }
  async function loadCharts() {
    const token = beginPageLoad();
    try { charts = await api.charts(); } catch (e) { fail(e, "Couldn't load charts"); } finally { endPageLoad(token); }
  }
  async function loadReleases() {
    const token = beginPageLoad();
    try { releases = await api.newReleases(); } catch (e) { fail(e, "Couldn't load new releases"); } finally { endPageLoad(token); }
  }
  let libRefreshTimer: ReturnType<typeof setTimeout> | undefined;
  async function loadLibrary(opts?: { retries?: number; deferMs?: number }) {
    if (!auth.signed_in) {
      libLoading = false;
      return;
    }
    if (!library) {
      libLoading = true;
      // Paint something immediately: last session's library from disk, else
      // the sidebar-fast subset, while the full (1500+ tracks) load runs.
      try {
        const cached = await api.libraryCached();
        if (cached && !library) { library = cached; libPartial = true; }
      } catch {}
      if (!library) {
        try {
          const lite = await api.libraryLite();
          if (!library && lite.signed_in && (lite.playlists?.length || lite.artists?.length || lite.albums?.length)) {
            library = lite;
            libPartial = true;
          }
        } catch {}
      }
    }
    if (off.offline) {
      // No network: whatever was cached on disk is the library.
      if (!library) {
        try { library = await api.libraryCached(); } catch {}
      }
      libLoading = false;
      libPartial = false;
      return;
    }

    const runFull = async () => {
      const retries = opts?.retries ?? 3;
      try {
        let last = await api.library();
        // Session restore / cookie settle can return an empty library once;
        // retry a few times so the sidebar playlists show without a manual reload.
        for (let i = 0; i < retries; i++) {
          const empty =
            !last.playlists?.length &&
            !last.liked?.length &&
            !last.albums?.length &&
            !last.artists?.length;
          if (!empty) break;
          await new Promise((r) => setTimeout(r, 350 + i * 250));
          if (!auth.signed_in) break;
          last = await api.library();
        }
        library = withPending(last);
        // Keep the now-playing heart lit if this song is in the liked list.
        if (player.track && knownLikedId(player.track.id)) {
          player.liked = true;
          player.disliked = false;
        }
      } catch (e) {
        fail(e, "Couldn't load your library");
        if (!library) {
          library = { signed_in: auth.signed_in, mock: auth.mock, account: auth.account, playlists: [], liked: [], albums: [], artists: [], recents: [] };
        }
      } finally {
        libLoading = false;
        libPartial = false;
      }
    };

    // Cached library is enough for the sidebar/hearts. Defer the multi-MB
    // liked pagination so it does not fight Home + mix covers at boot.
    const cachedOk =
      (library?.liked?.length ?? 0) >= 20 ||
      (library?.playlists?.length ?? 0) >= 3;
    const deferMs = opts?.deferMs ?? (cachedOk ? 2500 : 0);
    if (libRefreshTimer) {
      clearTimeout(libRefreshTimer);
      libRefreshTimer = undefined;
    }
    if (deferMs > 0) {
      libLoading = false;
      libPartial = true;
      libRefreshTimer = setTimeout(() => { void runFull(); }, deferMs);
      return;
    }
    await runFull();
  }
  async function loadHistory() {
    const token = beginPageLoad();
    if (off.offline) { history = []; endPageLoad(token); return; }
    try { history = await api.history(); } catch (e) { fail(e, "Couldn't load history"); history = []; } finally { endPageLoad(token); }
  }

  async function runSearch(q?: string, opts?: { replace?: boolean }) {
    const qq = (q ?? searchQ).trim();
    if (!qq) return;
    searchQ = qq;
    searchHist = recordSearch(qq);
    results = null;
    const token = beginPageLoad();
    if (view.id !== 'search') go({ id: 'search' }, { replace: opts?.replace });
    else rememberUi();
    try {
      results = await api.searchAll(qq);
      searchTab = 'top';
    } catch (e) {
      fail(e, "Couldn't search");
    } finally {
      endPageLoad(token);
    }
  }

  /** Desktop: focus title-bar search in place. Phone: open the search page. */
  function openSearch() {
    if (isPhone) {
      go({ id: 'search' });
      return;
    }
    const el = document.getElementById('q') as HTMLInputElement | null;
    if (!el) return;
    el.focus();
    el.select();
  }

  function noteSearch(q: string) {
    searchHist = recordSearch(q);
  }

  function dropSearchHist(q: string) {
    searchHist = removeSearch(q);
  }

  function withCoverFallback(tracks: Track[], fallback?: string | null): Track[] {
    if (!fallback) return tracks;
    return tracks.map((t) => (t.cover ? t : { ...t, cover: fallback }));
  }

  /** Player bar / NP art - album/queue art, then public YouTube thumb. */
  let nowCover = $derived.by(() => {
    const t = player.track;
    if (!t) return null;
    if (t.cover) return coverFor(t);
    const fromQueue = player.queue.find((x) => x.id === t.id && x.cover);
    if (fromQueue) return coverFor(fromQueue);
    if (collection?.cover && collection.tracks.some((x) => x.id === t.id)) {
      return coverFor({ id: t.id, cover: collection.cover });
    }
    return coverFor(t);
  });
  /** Live audio-crossfade morph only (no per-tick client tween — that froze WebView2). */
  let xfading = $derived(player.xfade != null && !!player.xfade_from);
  /** AutoMix is blending two songs right now. */
  let autoMixing = $derived(!!settings.automix && xfading);
  function toggleAutoMix() {
    settings.automix = !settings.automix;
    api.setSettings(settings);
    toast(settings.automix
      ? (settings.automix_mode === 'dj' ? tr('AutoMix DJ on: club-style mixes') : tr('AutoMix on: songs blend like a DJ set'))
      : tr('AutoMix off'), 'info', 2200);
  }
  function toggleKaraoke() {
    settings.karaoke = !settings.karaoke;
    api.setSettings(settings);
    toast(settings.karaoke ? tr('Karaoke on: the voice is turned down') : tr('Karaoke off'), 'info', 2200);
  }
  let xfP = $derived(player.xfade ?? 0);
  let xfFromCover = $derived.by(() => {
    const t = player.xfade_from;
    if (!t) return null;
    if (t.cover) return coverFor(t);
    const fromQueue = player.queue.find((x) => x.id === t.id && x.cover);
    return coverFor(fromQueue ?? t);
  });
  let morphing = $derived(xfading);
  let morphP = $derived(xfP);
  let morphFrom = $derived(player.xfade_from ?? null);
  let morphFromCover = $derived(xfFromCover);
  let morphDir = $state<'next' | 'prev'>('next');

  // Skipping with the fullscreen player (lyrics / up next) remounts the art;
  // load the neighbours' covers ahead so it paints at once instead of
  // flickering while it streams in.
  $effect(() => {
    const q = player.queue;
    const i = player.index;
    if (!q?.length) return;
    for (const t of [q[i], q[i + 1], q[i + 2], q[i - 1]]) {
      if (t) preloadNowCover(coverFor(t));
    }
  });

  async function playTracks(tracks: Track[], index: number, fallbackCover?: string | null) {
    if (!tracks.length) return;
    const list = withCoverFallback(tracks, fallbackCover ?? null);
    const t = list[index] ?? list[0];
    recents = recordRecent(t);
    try {
      await api.play(t, list, index);
    } catch (e) {
      fail(e, "Can't play this track");
    }
  }
  // Replace the queue - never keep leftover tracks from the previous playlist.
  function playOne(t: Track) { playTracks([t], 0); }

  // One song from search / Home: play it, then its radio (like YouTube Music)
  // instead of the rest of that list.
  async function playSong(tracks: Track[], index: number) {
    const list = withCoverFallback(tracks, null);
    const t = list[index] ?? list[0];
    if (!t) return;
    recents = recordRecent(t);
    try {
      await api.playSongRadio(t);
    } catch (e) {
      fail(e, "Can't play this track");
    }
  }

  async function startRadio(id?: string) {
    const vid = id || player.track?.id;
    if (!vid) return;
    try { await api.radio(vid); } catch (e) { fail(e, "Couldn't start radio"); }
  }

  async function playTopShuffled(top: ShelfItem) {
    const songs = results?.songs?.length ? results.songs : [itemToTrack(top)];
    // Backend reshuffles the live queue so Up next matches; keep original order here.
    await playTracks(songs, 0);
    api.setShuffle(true);
  }

  async function playCollection(item: ShelfItem, shuffle: boolean) {
    try {
      let tracks: Track[] = [];
      let cover: string | null = item.cover ?? null;
      if (item.kind === 'artist') {
        const a = await api.artist(item.id || item.browse_id || '');
        tracks = a.tracks;
        cover = a.cover ?? cover;
      } else if (item.kind === 'album') {
        const c = await openCollection('album', item.id || item.browse_id || '');
        tracks = c.tracks;
        cover = c.cover ?? cover;
      } else if (item.kind === 'playlist') {
        const c = await openCollection('playlist', item.id);
        tracks = c.tracks;
        cover = c.cover ?? cover;
      } else if (item.kind === 'track' || item.kind === 'video') {
        tracks = [itemToTrack(item)];
      }
      if (!tracks.length) { toast(tr('This playlist is empty'), 'info', 2600); openItem(item); return; }
      await playTracks(tracks, 0, cover);
      if (shuffle) api.setShuffle(true);
      else api.setShuffle(false);
    } catch (e) { fail(e, "Can't play this"); }
  }

  function playAlbumId(id: string, cover?: string | null) {
    playCollection({
      kind: 'album', id, title: '', cover: cover ?? null, subtitle: null,
      artists: [], artist_ids: [], album: null, album_id: null, duration: null,
      playlist_id: null, color: null, browse_id: id, params: null, year: null,
      album_type: null, track_count: null, is_video: false,
    }, false);
  }
  function playPlaylistId(id: string, cover?: string | null, covers?: string[]) {
    playCollection({
      kind: 'playlist', id, title: '', cover: cover ?? covers?.[0] ?? null, subtitle: null,
      artists: [], artist_ids: [], album: null, album_id: null, duration: null,
      playlist_id: id, color: null, browse_id: null, params: null, year: null,
      album_type: null, track_count: null, is_video: false,
    }, false);
  }
  function playArtistId(id: string, cover?: string | null) {
    playCollection({
      kind: 'artist', id, title: '', cover: cover ?? null, subtitle: null,
      artists: [], artist_ids: [], album: null, album_id: null, duration: null,
      playlist_id: null, color: null, browse_id: id, params: null, year: null,
      album_type: null, track_count: null, is_video: false,
    }, false);
  }

  function openItem(item: ShelfItem) {
    if (item.kind === 'artist') go({ id: 'artist', artistId: item.id || item.browse_id || '' });
    else if (item.kind === 'album') go({ id: 'album', albumId: item.id || item.browse_id || '' });
    else if (item.kind === 'playlist') go({ id: 'playlist', playlistId: item.id });
    else if (item.kind === 'mood') {
      const id = item.params || item.id;
      const bid = item.browse_id || '';
      if (bid === 'FEmusic_moods_and_genres_category' || (id && id.length > 8 && !id.startsWith('FE'))) {
        go({ id: 'genre', genreId: id, title: item.title });
      } else if (bid === 'FEmusic_home' || item.params) {
        go({ id: 'home' });
        chip = item.title;
        loadHome(item.params);
      } else {
        go({ id: 'genre', genreId: id, title: item.title });
      }
    } else if (item.kind === 'track' || item.kind === 'video') {
      playOne(itemToTrack(item));
    }
  }

  function openChip(c: { title: string; params?: string | null; browse_id?: string | null }) {
    chip = c.title;
    if (c.browse_id === 'FEmusic_moods_and_genres_category' && c.params) {
      go({ id: 'genre', genreId: c.params, title: c.title });
      return;
    }
    loadHome(c.params);
    go({ id: 'home' });
  }

  function contextItem(e: MouseEvent, item: ShelfItem) {
    e.preventDefault();
    if (item.kind === 'playlist' || item.kind === 'album' || item.kind === 'artist') {
      ctxColl(e, {
        kind: item.kind, id: item.kind === 'artist' ? (item.id || item.browse_id || '') : item.id,
        title: item.title, cover: item.cover, subtitle: item.subtitle,
      });
      return;
    }
    const track = item.kind === 'track' || item.kind === 'video' ? itemToTrack(item) : undefined;
    ctx = {
      x: e.clientX, y: e.clientY, track, item,
      albumId: item.kind === 'album' ? item.id : item.album_id || undefined,
      artistId: item.kind === 'artist' ? item.id : item.artist_ids?.[0],
      playlistId: item.kind === 'playlist' ? item.id : undefined,
    };
  }
  function contextTrack(e: MouseEvent, t: Track) {
    e.preventDefault();
    ctx = { x: e.clientX, y: e.clientY, track: t, albumId: t.album_id || undefined, artistId: t.artist_ids?.[0] };
  }

  /** True if this id is liked in library and/or the local like mirror. */
  function knownLikedId(id: string): boolean {
    if (!id) return false;
    if (isLocalLiked(id)) return true;
    return !!library?.liked?.some((t) => t.id === id);
  }

  function trackIsLiked(track: Track | undefined | null): boolean {
    if (!track?.id) return false;
    if (pendingRating?.id === track.id) return pendingRating.liked;
    if (player.track?.id === track.id && player.liked) return true;
    return knownLikedId(track.id);
  }

  function applyLocalLike(track: Track, liked: boolean) {
    likes = setLocalLiked(track, liked);
    if (player.track?.id === track.id) {
      player.liked = liked;
      if (liked) player.disliked = false;
    }
  }

  // Reflect a like/unlike in the lists on screen right away (Library > Liked
  // and the Liked Music playlist page) instead of waiting for a reload.
  function syncLikedViews(track: Track, liked: boolean) {
    if (library) {
      const rest = (library.liked ?? []).filter((t) => t.id !== track.id);
      library = { ...library, liked: liked ? [track, ...rest] : rest };
    }
    const c = collection;
    if (c && (c.id === 'LM' || c.playlist_id === 'LM' || c.id === 'VLLM')) {
      const rest = c.tracks.filter((t) => t.id !== track.id);
      const tracks = liked ? [track, ...rest] : rest;
      collection = { ...c, tracks, track_count: tracks.length };
    }
  }

  // Rating the user just chose that the server hasn't confirmed yet.
  let pendingRating: { id: string; liked: boolean; disliked: boolean } | null = null;
  /** Signed-out likes already pushed to the account this session. */
  let likesPushed = false;
  const likeSeq = new Map<string, number>();

  let homeRefreshTimer: ReturnType<typeof setTimeout> | undefined;
  /** YouTube learns from the dislike: hide the song now, re-pull the feed shortly. */
  function refreshHomeAfterDislike(id: string) {
    if (home) {
      home = {
        ...home,
        shelves: home.shelves.map((s) => ({
          ...s,
          items: s.items.filter((it) => !(it.kind === 'track' && it.id === id)),
        })),
      };
    }
    clearHomeCaches();
    clearTimeout(homeRefreshTimer);
    homeRefreshTimer = setTimeout(() => { if (!off.offline && auth.signed_in) void loadHome(); }, 2500);
  }
  async function likeTrack(track: Track | undefined, action: string) {
    if (!track?.id) return;
    if (!auth.signed_in) {
      if (action === 'like') applyLocalLike(track, true);
      else if (action === 'removelike') applyLocalLike(track, false);
      else if (action === 'dislike') applyLocalLike(track, false);
      authPrompt(action === 'dislike' ? 'dislike' : 'like');
      return;
    }
    const id = track.id;
    const want =
      action === 'like' ? { liked: true, disliked: false }
      : action === 'dislike' ? { liked: false, disliked: true }
      : { liked: false, disliked: false };
    const current = player.track?.id === id;
    const was = {
      liked: trackIsLiked(track),
      disliked: current ? player.disliked : isDisliked(id),
    };
    setDisliked(id, want.disliked);
    if (action === 'dislike') toast(tr('Disliked'), 'info', 2200);
    const seq = (likeSeq.get(id) ?? 0) + 1;
    likeSeq.set(id, seq);

    // Instant: heart, local likes, Library > Liked and the Liked Music page.
    pendingRating = { id, ...want };
    if (current) { player.liked = want.liked; player.disliked = want.disliked; }
    likes = setLocalLiked(track, want.liked);
    syncLikedViews(track, want.liked);

    // Disliked: stop hearing it - skip if it's playing, drop it from Up next.
    if (action === 'dislike') {
      const ahead: number[] = [];
      player.queue.forEach((t, i) => { if (t.id === id && i > player.index) ahead.push(i); });
      // A guest only rates the song: the host decides what plays.
      if (jam.info.mode !== 'joined') {
        for (const i of ahead.reverse()) api.queueRemove(i).catch(() => {});
        if (current) api.next().catch(() => {});
      }
    }

    try {
      const st = await api.like(id, action, track);
      if (likeSeq.get(id) !== seq) return; // a newer tap on this song wins
      if (player.track?.id === id) { player.liked = st.liked; player.disliked = st.disliked; }
      if (action === 'dislike') refreshHomeAfterDislike(id);
      if (st.liked !== want.liked) {
        likes = setLocalLiked(track, st.liked);
        syncLikedViews(track, st.liked);
      }
    } catch (e) {
      if (likeSeq.get(id) === seq) {
        // Roll it back, then say why.
        if (player.track?.id === id) { player.liked = was.liked; player.disliked = was.disliked; }
        setDisliked(id, was.disliked);
        likes = setLocalLiked(track, was.liked);
        syncLikedViews(track, was.liked);
      }
      fail(e, "Couldn't update this", action === 'dislike' ? 'dislike' : 'like');
    } finally {
      if (likeSeq.get(id) === seq && pendingRating?.id === id) pendingRating = null;
    }
  }
  async function like(action: string) {
    const t = player.track;
    if (t) await likeTrack(t, action);
  }
  async function toggleLike() {
    const t = player.track;
    if (!t) return;
    await likeTrack(t, trackIsLiked(t) ? 'removelike' : 'like');
  }
  async function toggleDislike() {
    await like(player.disliked ? 'removelike' : 'dislike');
  }

  function applySidePanel(tab: PanelId | null) {
    queueOn = tab === 'queue';
    lyricsOn = tab === 'lyrics';
    relatedOn = tab === 'related';
    panelFocus = tab;
    saveSidePanel(tab);
  }

  function closePanels() {
    if (expanded) {
      queueOn = false;
      lyricsOn = false;
      relatedOn = false;
      panelFocus = null;
      saveSidePanel(null);
      return;
    }
    applySidePanel(null);
  }

  /** Side-panel tabs: switch to a tab (does not toggle closed). */
  function showPanel(tab: PanelId) {
    if (tab === 'lyrics' && lyricsReady && !lyricsOk) return;
    if (expanded) {
      void openPanel(tab);
      return;
    }
    applySidePanel(tab);
  }

  async function openPanel(tab: PanelId) {
    if (tab === 'lyrics' && lyricsReady && !lyricsOk && !lyricsOn) return;
    if (expanded) {
      // Fullscreen: queue + lyrics can both stay open.
      if (tab === 'queue') {
        queueOn = !queueOn;
        if (queueOn) panelFocus = 'queue';
        saveSidePanel(queueOn || lyricsOn || relatedOn ? (panelFocus ?? tab) : null);
        return;
      }
      if (tab === 'lyrics') {
        lyricsOn = !lyricsOn;
        if (lyricsOn) panelFocus = 'lyrics';
        saveSidePanel(queueOn || lyricsOn || relatedOn ? (panelFocus ?? tab) : null);
        return;
      }
      relatedOn = !relatedOn;
      if (relatedOn) {
        queueOn = false;
        lyricsOn = false;
        panelFocus = 'related';
      } else {
        panelFocus = queueOn ? 'queue' : lyricsOn ? 'lyrics' : null;
      }
      saveSidePanel(panelFocus);
      return;
    }
    // Side panel: exclusive tabs - toggle from player chrome.
    if (tab === 'queue') {
      applySidePanel(queueOn ? null : 'queue');
    } else if (tab === 'lyrics') {
      applySidePanel(lyricsOn ? null : 'lyrics');
    } else {
      applySidePanel(relatedOn ? null : 'related');
    }
  }

  // Fetch lyrics/related once per track. A plain (non-reactive) last-id
  // is required: the player snapshot is replaced every 200 ms and a
  // naive $effect would refetch in a loop.
  let relatedFor = '';
  let lyricsFor = '';
  let lyricsOk = $state(false);
  let lyricsReady = $state(false);
  $effect(() => {
    const id = player.track?.id ?? '';
    if (!id) {
      // Keep lyrics/queue panel mode across brief track gaps (next/crossfade).
      lyrics = null;
      lyricsFor = '';
      lyricsOk = false;
      lyricsReady = false;
      related = null;
      relatedFor = '';
      return;
    }
    if (lyricsFor !== id) {
      lyricsFor = id;
      lyrics = null;
      lyricsOk = false;
      lyricsReady = false;
      const req = id;
      (off.offline ? Promise.reject(new Error('offline')) : api.lyrics(id)).then((l) => {
        if (lyricsFor !== req) return;
        lyrics = l;
        lyricsOk = !!(l?.lines?.length);
        lyricsReady = true;
        // Stay on Lyrics mode even if this track has none / isn't synced.
      }).catch(() => {
        if (lyricsFor !== req) return;
        lyrics = { source: null, lines: [], synced: false };
        lyricsOk = false;
        lyricsReady = true;
      });
    }
    if (relatedOn && relatedFor !== id) {
      relatedFor = id;
      related = null;
      const req = id;
      (off.offline ? Promise.reject(new Error('offline')) : api.related(id)).then((r) => {
        if (relatedFor !== req) return;
        related = { ...r, tracks: dedupeTracks(r.tracks), versions: dedupeTracks(r.versions || []) };
      }).catch(() => {
        if (relatedFor === req) related = { tracks: [], versions: [], albums: [], artists: [], playlists: [] };
      });
    }
  });

  // ---- lyrics translation / reading ----
  /** Per line of the current lyrics; null = turned off or nothing yet. */
  let lyTr = $state<LyricsTranslation['lines'] | null>(null);
  let lyTrFor = '';
  let lyTrFailed = false;
  /** Language lyrics are translated to. */
  let lyTrTo = $derived(settings.lyrics_translate_to || i18n.locale);
  let lySubsOn = $derived(!!(settings.lyrics_translate || settings.lyrics_romanize));
  $effect(() => {
    const l = lyrics;
    // Only for lyrics somebody is looking at.
    if (!lySubsOn || !lyricsOn || !l?.lines.length || off.offline) return;
    const key = `${player.track?.id}|${lyTrTo}|${l.lines.length}|${l.source}`;
    if (key === lyTrFor) return;
    lyTrFor = key;
    lyTr = null;
    api.translateLyrics(l.lines.map((x) => x.text), lyTrTo).then((r) => {
      if (lyTrFor !== key) return;
      lyTr = r.lines;
      lyTrFailed = false;
    }).catch(() => {
      if (lyTrFor !== key) return;
      if (!lyTrFailed) toast(tr("Couldn't translate the lyrics right now"), 'info', 3000);
      lyTrFailed = true;
    });
  });
  // New song: never show the old one's lines under it.
  $effect(() => { if (!lyrics) { lyTr = null; lyTrFor = ''; } });
  /** What to show under each line, with the two switches applied. */
  let lySubs = $derived.by(() => {
    if (!lySubsOn || !lyTr || lyTr.length !== lyrics?.lines.length) return null;
    const out = lyTr.map((x) => ({
      text: settings.lyrics_translate ? x.text : null,
      roman: settings.lyrics_romanize ? x.roman : null,
    }));
    return out.some((x) => x.text || x.roman) ? out : null;
  });

  // ---- command palette (Ctrl+K) ----
  let paletteOpen = $state(false);
  const LY_LANGS = $derived([
    { value: '', label: tr('Same as the interface') },
    ...[
      ['ro', 'Română'], ['en', 'English'], ['es', 'Español'], ['fr', 'Français'], ['de', 'Deutsch'], ['it', 'Italiano'],
      ['pt', 'Português'], ['nl', 'Nederlands'], ['pl', 'Polski'], ['hu', 'Magyar'], ['tr', 'Türkçe'], ['el', 'Ελληνικά'],
      ['ru', 'Русский'], ['uk', 'Українська'], ['ar', 'العربية'], ['ja', '日本語'], ['ko', '한국어'], ['zh-CN', '中文'],
    ].map(([value, label]) => ({ value, label })),
  ]);
  function paletteCommands(): Command[] {
    const out: Command[] = [];
    const online = !off.offline;
    const add = (id: string, label: string, icon: unknown, run: () => void, x: Partial<Command> = {}) => out.push({ id, label, icon, run, ...x });
    const flip = (id: string, label: string, on: boolean, set: (v: boolean) => void, keywords = '', icon: unknown = Settings02Icon) =>
      add(`set:${id}`, label, icon, () => { set(!on); }, { hint: on ? tr('On') : tr('Off'), keywords: `${keywords} setare setting`, onType: true });
    const save = () => api.setSettings(settings);
    const t = player.track;
    if (t) {
      add('play', player.playing ? tr('Pause') : tr('Play'), player.playing ? PauseIcon : PlayIcon, () => api.toggle(), { keywords: 'play pause pauza reda' });
      add('next', tr('Next track'), NextIcon, () => api.next(), { keywords: 'next skip urmatoarea sari' });
      add('prev', tr('Previous track'), PreviousIcon, () => api.prev(), { keywords: 'previous back anterioara', onType: true });
      if (online) {
        add('like', trackIsLiked(t) ? tr('Remove like') : tr('Like'), trackIsLiked(t) ? FavouriteFilledIcon : FavouriteIcon, () => void toggleLike(), { keywords: 'like heart love apreciaza inima' });
        add('radio', tr('Start radio'), Radio02Icon, () => void startRadio(t.id), { keywords: 'radio similar' });
        add('copy', tr('Copy link'), Link01Icon, () => void copyLink({ video: t.id }), { keywords: 'share link distribuie', onType: true });
      }
      if (lyricsOk) add('lyrics', tr('Lyrics'), SubtitleIcon, () => { if (!lyricsOn) void openPanel('lyrics'); }, { keywords: 'lyrics versuri text karaoke' });
      add('queue', tr('Up next'), Queue02Icon, () => { if (!queueOn) void openPanel('queue'); }, { keywords: 'queue coada', onType: true });
      add('full', tr('Fullscreen player'), PlayIcon, () => toggleExpanded(), { keywords: 'fullscreen expand ecran complet', onType: true });
    }
    add('shuffle', tr('Shuffle'), ShuffleIcon, toggleShuffle, { hint: player.shuffle ? tr('On') : tr('Off'), keywords: 'shuffle amesteca aleatoriu' });
    add('repeat', tr('Repeat'), RepeatIcon, cycleRepeatUi, { hint: player.repeat === 'off' ? tr('Off') : player.repeat === 'one' ? tr('One song') : tr('All'), keywords: 'repeat repeta loop', onType: true });
    add('automix', 'AutoMix', AudioWave01Icon, toggleAutoMix, { hint: settings.automix ? tr('On') : tr('Off'), keywords: 'dj mix blend crossfade' });
    if (settings.karaoke_show) add('karaoke', tr('Karaoke'), Mic01Icon, toggleKaraoke, { hint: settings.karaoke ? tr('On') : tr('Off'), keywords: 'karaoke sing voice vocals voce canta' });
    add('mute', player.volume < 0.01 ? tr('Unmute') : tr('Mute'), VolumeMute01Icon, toggleMute, { keywords: 'mute volume sunet volum', onType: true });

    if (online) for (const m of shownMixes) add(`mix:${m.id}`, tr(MIX_NAMES[m.id].name), PlayIcon, () => playMix(m), { hint: tr('Mix'), keywords: 'mix daily zilnic' });

    add('go:home', tr('Home'), Home01Icon, () => void goHome(), { keywords: 'home acasa', onType: true });
    if (online) {
      add('go:explore', tr('Explore'), Compass01Icon, () => go({ id: 'explore' }), { keywords: 'explore exploreaza', onType: true });
      add('go:charts', tr('Charts'), MusicNote01Icon, () => go({ id: 'charts' }), { keywords: 'top charts topuri', onType: true });
      add('go:new', tr('New releases'), Album02Icon, () => go({ id: 'new-releases' }), { keywords: 'new noutati lansari', onType: true });
    }
    add('go:library', tr('Library'), LibraryIcon, () => go({ id: 'library' }), { keywords: 'library biblioteca' });
    add('go:liked', tr('Liked Music'), FavouriteFilledIcon, () => go({ id: 'playlist', playlistId: 'LM' }), { keywords: 'liked apreciate favorite', onType: true });
    add('go:downloads', tr('Downloads'), Download04Icon, () => go({ id: 'downloads' }), { keywords: 'downloads offline descarcari', onType: true });
    add('go:history', tr('History'), HistoryIcon, () => go({ id: 'history' }), { keywords: 'history istoric recent', onType: true });
    add('go:stats', tr('Stats'), ChartColumnIcon, () => go({ id: 'stats' }), { keywords: 'stats statistici wrapped recap', onType: true });
    add('go:settings', tr('Settings'), Settings02Icon, () => go({ id: 'settings' }), { keywords: 'settings setari preferences' });
    for (const [sid, sl] of SET_SECS) {
      add(`sec:${sid}`, tr(sl), Settings02Icon, () => {
        setQuery = '';
        go({ id: 'settings' });
        setTimeout(() => jumpSetSec(sid), 120);
      }, { hint: tr('Settings'), keywords: `${sl} settings setari`, onType: true });
    }

    if (online && auth.signed_in) {
      add('new', tr('New playlist'), Add01Icon, () => (newPl = {}), { keywords: 'create new playlist creeaza', onType: true });
      add('import', tr('Import playlist'), Link01Icon, () => (importOpen = true), { keywords: 'import apple music spotify csv', onType: true });
    }
    for (const [v, l] of [['dark', 'Dark'], ['light', 'Light'], ['oled', 'OLED black'], ['system', 'System']] as const) {
      add(`theme:${v}`, tr(l), PaintBoardIcon, () => { settings.theme = v; save(); }, { hint: tr('Theme'), keywords: 'theme tema color dark light intunecat luminos', onType: true });
    }
    flip('crossfade', tr('Crossfade'), !!settings.crossfade, (v) => { settings.crossfade = v; save(); }, 'fade tranzitie');
    flip('normalize', tr('Normalize volume'), !!settings.normalize, (v) => { settings.normalize = v; save(); }, 'loudness volum');
    flip('autoplay', tr('Autoplay'), !!settings.autoplay, (v) => { settings.autoplay = v; save(); }, 'similar redare automata');
    flip('eq', tr('Equalizer'), !!settings.eq_enabled, (v) => { settings.eq_enabled = v; save(); }, 'eq egalizator bass');
    flip('translate', tr('Translate lyrics'), !!settings.lyrics_translate, (v) => { settings.lyrics_translate = v; save(); }, 'lyrics versuri traducere');
    flip('romanize', tr('Show how it reads'), !!settings.lyrics_romanize, (v) => { settings.lyrics_romanize = v; save(); }, 'lyrics versuri romanize pronunie');
    flip('offline', tr('Offline mode'), off.mode, (v) => { api.setOfflineMode(v); }, 'internet');

    for (const p of library?.playlists ?? []) {
      if (bareId(p.id) === 'LM') continue;
      add(`pl:${p.id}`, p.name, PlayListAddIcon, () => go({ id: 'playlist', playlistId: p.id }), { hint: tr('Playlist'), onType: true });
    }
    for (const a of library?.albums ?? []) add(`al:${a.id}`, a.name, Album02Icon, () => go({ id: 'album', albumId: a.id }), { hint: tr('Album'), onType: true, keywords: a.subtitle ?? '' });
    if (online) for (const a of library?.artists ?? []) add(`ar:${a.id}`, a.name, UserIcon, () => go({ id: 'artist', artistId: a.id }), { hint: tr('Artist'), onType: true });
    return out;
  }

  function commitSeek(seconds: number) {
    api.seek(seconds);
  }

  function measureTitleOverflow() {
    const clip = titleClipEl;
    const text = titleEl;
    if (!clip || !text) {
      titleOverflow = false;
      return;
    }
    const overflow = text.scrollWidth > clip.clientWidth + 1;
    titleOverflow = overflow;
    clip.style.setProperty(
      '--title-shift',
      overflow ? `${clip.clientWidth - text.scrollWidth}px` : '0px',
    );
  }

  $effect(() => {
    // Re-measure when the now-playing title (or its box) changes.
    void player.track?.title;
    void titleClipEl;
    void titleEl;
    const clip = titleClipEl;
    if (!clip) {
      titleOverflow = false;
      return;
    }
    measureTitleOverflow();
    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(() => measureTitleOverflow());
    ro.observe(clip);
    return () => ro.disconnect();
  });

  function showVolHud(v: number) {
    volHud = Math.round(Math.max(0, Math.min(1, v)) * 100);
    clearTimeout(volHudTimer);
    volHudTimer = setTimeout(() => { volHud = null; }, 900);
  }

  function toggleShuffle() {
    const on = !player.shuffle;
    player.shuffle = on;
    api.setShuffle(on).catch((e) => { player.shuffle = !on; fail(e, "Couldn't change shuffle"); });
  }
  function cycleRepeatUi() {
    const prev = player.repeat;
    player.repeat = prev === 'off' ? 'all' : prev === 'all' ? 'one' : 'off';
    api.cycleRepeat()
      .then((r) => { player.repeat = r; })
      .catch((e) => { player.repeat = prev; fail(e, "Couldn't change repeat"); });
  }

  async function saveShortcuts(sc: Record<string, string>, gh: Record<string, string>) {
    const globalChanged = JSON.stringify(gh) !== JSON.stringify(settings.global_hotkeys);
    settings.shortcuts = sc;
    settings.global_hotkeys = gh;
    await api.setSettings(settings);
    if (!globalChanged) return;
    // Registration happens on the hotkey thread; give it a moment.
    await new Promise((r) => setTimeout(r, 400));
    try {
      const errs = await api.hotkeyErrors();
      if (errs.length) toast(tr("Couldn't register {keys}. Try another combo", { keys: errs.map((e) => e.split(':')[0].replace(/_/g, ' ')).join(', ') }), 'error', 4200);
    } catch {}
  }

  function setVolumePrecise(v: number) {
    const next = Math.round(Math.max(0, Math.min(1, v)) * 100) / 100;
    if (Math.abs(next - player.volume) < 1e-6) return;
    if (next > 0.009) volBeforeMute = next;
    player.volume = next;
    api.setVolume(next).catch(() => {});
    showVolHud(next);
  }

  function toggleMute() {
    if (player.volume < 0.01) setVolumePrecise(volBeforeMute > 0.01 ? volBeforeMute : 0.85);
    else {
      volBeforeMute = player.volume;
      setVolumePrecise(0);
    }
  }

  function nudgeVolume(e: WheelEvent) {
    if (!player.track) return;
    e.preventDefault();
    const step = e.shiftKey ? 0.05 : 0.01;
    setVolumePrecise(player.volume + (e.deltaY > 0 ? -step : step));
  }

  function setEqBand(i: number, gain: number) {
    const bands = [...settings.eq_bands] as EqBands;
    bands[i] = Math.round(Math.max(-12, Math.min(12, gain)) * 10) / 10;
    settings.eq_bands = bands;
    if (!settings.eq_enabled) settings.eq_enabled = true;
    api.setSettings(settings);
  }

  function applyEqPreset(bands: EqBands) {
    settings.eq_bands = [...bands] as EqBands;
    settings.eq_enabled = true;
    api.setSettings(settings);
  }

  async function copyLink(opts: { video?: string; album?: string; playlist?: string; artist?: string }) {
    try {
      await navigator.clipboard.writeText(shareUrl(opts));
      toast(tr('Link copied'), 'info', 1800);
    } catch { toast(tr("Couldn't copy the link"), 'info', 2400); }
  }

  /** Right-click on a playlist / album / artist card. */
  function ctxColl(e: MouseEvent, c: CollTarget) {
    e.preventDefault();
    e.stopPropagation();
    ctx = {
      x: e.clientX, y: e.clientY, coll: c,
      playlistId: c.kind === 'playlist' ? c.id : undefined,
      albumId: c.kind === 'album' ? c.id : undefined,
      artistId: c.kind === 'artist' ? c.id : undefined,
    };
  }

  function mkItem(c: CollTarget): ShelfItem {
    return {
      kind: c.kind, id: c.id, title: c.title, cover: c.cover, subtitle: c.subtitle ?? null,
      artists: [], artist_ids: [], album: null, album_id: null, duration: null,
      playlist_id: c.kind === 'playlist' ? c.id : null, color: null,
      browse_id: c.kind === 'artist' ? c.id : null, params: null, year: null,
      album_type: null, track_count: null, is_video: false,
    };
  }

  async function collTracks(c: CollTarget): Promise<Track[]> {
    if (c.kind === 'artist') return (await api.artist(c.id)).tracks;
    return (await openCollection(c.kind, c.id)).tracks;
  }

  async function queueColl(c: CollTarget, next: boolean) {
    try {
      const tracks = (await collTracks(c)).filter((t) => t.id);
      if (!tracks.length) { toast(tr('Nothing to add'), 'info', 2200); return; }
      await api.queueAdd(tracks, next);
      toast(next ? tr('Playing {n} songs next', { n: tracks.length }) : tr('Added {n} songs to the queue', { n: tracks.length }), 'info', 2400);
    } catch (e) { fail(e, "Couldn't add this to the queue"); }
  }

  async function radioColl(c: CollTarget) {
    try {
      const first = (await collTracks(c)).find((t) => t.id);
      if (!first) { toast(tr('Nothing to start a radio from'), 'info', 2200); return; }
      await startRadio(first.id);
    } catch (e) { fail(e, "Couldn't start the radio"); }
  }

  async function downloadColl(c: CollTarget) {
    if (c.kind === 'artist') return;
    const have = sourceInfo(c.id);
    try {
      if (have) {
        await (have.done < have.total ? api.offlineCancel(c.id) : api.offlineRemove(c.id));
        toast(have.done < have.total ? tr('Download cancelled') : tr('Download removed'), 'info', 2200);
      } else {
        const col = await openCollection(c.kind, c.id);
        const tracks = col.tracks.filter((t) => t.id);
        if (!tracks.length) { toast(tr('Nothing to download'), 'info', 2200); return; }
        await api.offlineDownload(
          { id: c.id, kind: c.kind, name: col.name || c.title, cover: col.cover ?? c.cover, subtitle: col.author || artistsLine(col.artists) || null },
          tracks,
        );
        toast(tr('Downloading {n} songs', { n: tracks.length }), 'info', 2600);
      }
      refreshOffline();
    } catch (e) { fail(e, "Couldn't change this download"); }
  }

  function inLibrary(c: CollTarget): boolean {
    const id = c.id.replace(/^VL/, '');
    if (c.kind === 'playlist') return !!library?.playlists?.some((p) => p.id.replace(/^VL/, '') === id);
    if (c.kind === 'album') return !!library?.albums?.some((a) => a.id === c.id);
    return !!library?.artists?.some((a) => a.id === c.id);
  }

  function buildMenu(c: CtxTarget): MenuEntry[] {
    const out: MenuEntry[] = [];
    const sep = () => { if (out.length && !('sep' in out[out.length - 1])) out.push({ sep: true }); };
    const online = !off.offline;
    const t = c.track;
    if (t) {
      out.push({ label: tr('Play'), icon: PlayIcon, onclick: () => playOne(t) });
      out.push({ label: tr('Play next'), icon: PlayListAddIcon, onclick: () => { api.queueAdd([t], true); toast(tr('Playing next'), 'info', 1800); } });
      out.push({ label: tr('Add to queue'), icon: Queue02Icon, onclick: () => { api.queueAdd([t], false); toast(tr('Added to queue'), 'info', 1800); } });
      if (online) out.push({ label: tr('Start radio'), icon: Radio02Icon, onclick: () => startRadio(t.id) });
      if (jam.info.mode === 'joined') {
        out.push({ label: "Add to host's queue", icon: Queue02Icon, onclick: () => {
          api.jamAdd(t).then(() => toast("Added to the host's queue", 'info', 1800)).catch((e) => toast(String(e), 'error', 2600));
        } });
      }
      if (online) {
        sep();
        if (trackIsLiked(t)) out.push({ label: tr('Liked'), icon: FavouriteFilledIcon, onclick: () => likeTrack(t, 'removelike') });
        else out.push({ label: tr('Like'), icon: FavouriteIcon, onclick: () => likeTrack(t, 'like') });
        if (isDisliked(t.id)) out.push({ label: tr('Remove dislike'), icon: ThumbsDownIcon, onclick: () => likeTrack(t, 'removelike') });
        else out.push({ label: tr('Dislike'), icon: ThumbsDownIcon, onclick: () => likeTrack(t, 'dislike') });
        if (auth.signed_in) {
          out.push({
            label: tr('Add to playlist'), icon: Add01Icon,
            children: [
              ...(library?.playlists ?? []).filter((p) => p.id !== 'LM' && p.id !== 'SE').map((p): MenuEntry => ({ label: p.name, onclick: () => addToPlaylist(p.id, t.id) })),
              { sep: true },
              { label: tr('New playlist…'), onclick: () => addToPlaylist('', t.id) },
            ],
          });
          if (colOwned && view.id === 'playlist' && collection?.tracks.some((x) => x.id === t.id)) {
            const pid = collection.playlist_id || collection.id;
            out.push({ label: tr('Move to top'), icon: ArrowUp01Icon, onclick: () => void moveInPlaylist(pid, t, true) });
            out.push({ label: tr('Move to bottom'), icon: ArrowDown01Icon, onclick: () => void moveInPlaylist(pid, t, false) });
            out.push({ label: tr('Remove from playlist'), icon: Delete02Icon, danger: true, onclick: () => void removeFromPlaylist(pid, t) });
          }
        }
      }
      sep();
      const artistId = c.artistId || t.artist_ids?.[0];
      if (online && (artistId || t.artists?.[0])) out.push({ label: tr('Go to artist'), icon: UserIcon, onclick: () => goArtist(artistId || '', t.artists?.[0]) });
      const albumId = c.albumId || t.album_id;
      if (albumId) out.push({ label: tr('Go to album'), icon: Album02Icon, onclick: () => go({ id: 'album', albumId }) });
      if (online) out.push({ label: tr('Copy link'), icon: Link01Icon, onclick: () => copyLink({ video: t.id }) });
      if (canExport && (online || off.playable.has(t.id))) out.push({ label: tr('Export as MP3'), icon: MusicNote01Icon, onclick: () => exportMp3([t], null) });
      return out;
    }
    const k = c.coll;
    if (!k) return out;
    out.push({ label: tr('Play'), icon: PlayIcon, onclick: () => playCollection(mkItem(k), false) });
    out.push({ label: tr('Shuffle'), icon: ShuffleIcon, onclick: () => playCollection(mkItem(k), true) });
    out.push({ label: tr('Play next'), icon: PlayListAddIcon, onclick: () => queueColl(k, true) });
    out.push({ label: tr('Add to queue'), icon: Queue02Icon, onclick: () => queueColl(k, false) });
    if (online) out.push({ label: tr('Start radio'), icon: Radio02Icon, onclick: () => radioColl(k) });
    sep();
    if (isMixId(k.id)) {
      if (online) out.push({ label: tr('Save as playlist'), icon: Bookmark02Icon, onclick: () => void saveMix(k.id) });
      out.push({ label: tr('Open'), icon: ArrowRight01Icon, onclick: () => openMix(k.id) });
      return out;
    }
    if (k.kind !== 'artist' && (online || sourceInfo(k.id))) {
      const have = sourceInfo(k.id);
      out.push({
        label: !have ? tr('Download') : have.done < have.total ? tr('Cancel download') : tr('Remove download'),
        icon: !have ? Download04Icon : have.done < have.total ? Cancel01Icon : Delete02Icon,
        onclick: () => downloadColl(k),
      });
    }
    if (canExport && k.kind !== 'artist' && (online || sourceInfo(k.id))) {
      out.push({
        label: exp?.running ? tr('Cancel MP3 export') : tr('Export as MP3'), icon: MusicNote01Icon,
        onclick: async () => {
          if (exp?.running) return cancelExport();
          try {
            const col = await openCollection(k.kind, k.id);
            await exportMp3(col.tracks, col.name || k.title, k.kind === 'album');
          } catch (e) { fail(e, "Couldn't start the MP3 export"); }
        },
      });
    }
    if (online && auth.signed_in && !(k.kind === 'playlist' && isAccountList(k.id))) {
      const saved = inLibrary(k);
      if (saved) out.push({ label: k.kind === 'artist' ? tr('Already subscribed') : tr('Already saved'), icon: CheckmarkCircle02Icon, disabled: true });
      out.push({
        label: saved ? tr('Remove from library') : k.kind === 'artist' ? tr('Subscribe') : tr('Save to library'),
        icon: Bookmark02Icon,
        onclick: async () => {
          try {
            if (k.kind === 'artist') await api.subscribe(k.id, !saved);
            else await api.librarySave(k.id, !saved);
            toast(saved ? tr('Removed from library') : k.kind === 'artist' ? tr('Subscribed') : tr('Saved to library'), 'info', 2000);
            loadLibrary({ retries: 0 });
          } catch (e) { fail(e, "Couldn't update your library", 'save'); }
        },
      });
    }
    if (k.kind === 'playlist') {
      const extra = playlistManageEntries(k.id, k.title, k.cover, null);
      if (extra.length) { sep(); out.push(...extra); }
    }
    sep();
    out.push({ label: tr('Open'), icon: ArrowRight01Icon, onclick: () => go(k.kind === 'artist' ? { id: 'artist', artistId: k.id } : k.kind === 'album' ? { id: 'album', albumId: k.id } : { id: 'playlist', playlistId: k.id }) });
    if (online && !(k.kind === 'playlist' && isAccountList(k.id))) out.push({ label: tr('Copy link'), icon: Link01Icon, onclick: () => copyLink({ [k.kind]: k.id }) });
    return out;
  }

  let importOpen = $state(false);
  /** New-playlist dialog; `vid` = song to put in it right away. */
  let newPl = $state<{ vid?: string } | null>(null);
  /** Compact Library “+” menu (new / import playlist). */
  let libAddMenu = $state<{ x: number; y: number } | null>(null);
  /** Player-bar “Save to playlist” picker, opened above its button. */
  let saveMenu = $state<{ x: number; y: number } | null>(null);
  const plKey = (id: string) => id.replace(/^VL/, '');
  /** Playlists we added songs to this session, by video id (YouTube can lag). */
  const addedHere = new Map<string, Set<string>>();
  /** Playlist ids holding the current song, for the bar icon and menu checks. */
  let savedIn = $state<{ vid: string; ids: Set<string> }>({ vid: '', ids: new Set() });
  let curSaved = $derived(
    !!player.track && savedIn.vid === player.track.id &&
    [...savedIn.ids].some((id) => library?.playlists?.some((p) => plKey(p.id) === id)),
  );

  function markAdded(pid: string, vid: string) {
    const k = plKey(pid);
    let set = addedHere.get(vid);
    if (!set) addedHere.set(vid, (set = new Set()));
    set.add(k);
    if (savedIn.vid === vid) savedIn = { vid, ids: new Set([...savedIn.ids, k]) };
  }

  // Derived so the player's frequent state swaps don't restart the lookup.
  const curVid = $derived(player.track?.id ?? '');
  const canLookup = $derived(auth.signed_in && !off.offline);
  $effect(() => {
    const vid = curVid;
    if (!vid || !canLookup) return;
    const local = addedHere.get(vid) ?? new Set<string>();
    savedIn = { vid, ids: new Set(local) };
    // Skip songs that are only passing by (skipping through a queue).
    const t = setTimeout(() => {
      api.playlistsContaining(vid).then((ids) => {
        if (player.track?.id !== vid) return;
        savedIn = { vid, ids: new Set([...ids.map(plKey), ...(addedHere.get(vid) ?? [])]) };
      }).catch(() => {});
    }, 700);
    return () => clearTimeout(t);
  });

  function openSaveMenu(e: MouseEvent) {
    if (!player.track || needAccount('playlist')) return;
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const n = (library?.playlists ?? []).filter((p) => p.id !== 'LM' && p.id !== 'SE').length;
    // Rough menu height so it opens above the button; ContextMenu clamps the rest.
    const h = Math.min(window.innerHeight - 16, 12 + 9 + 40 * (n + 1));
    saveMenu = { x: Math.max(8, r.left + r.width / 2 - 114), y: Math.max(8, r.top - h - 6) };
  }

  function saveMenuEntries(): MenuEntry[] {
    const vid = player.track?.id;
    if (!vid) return [];
    const pls = (library?.playlists ?? []).filter((p) => p.id !== 'LM' && p.id !== 'SE');
    return [
      { label: tr('New playlist…'), icon: PlayListAddIcon, onclick: () => addToPlaylist('', vid) },
      ...(pls.length ? [{ sep: true } as MenuEntry] : []),
      ...pls.map((p): MenuEntry => {
        const has = savedIn.vid === vid && savedIn.ids.has(plKey(p.id));
        return {
          label: p.name,
          icon: has ? Tick02Icon : Playlist01Icon,
          onclick: () => has ? toast(tr('Already in {name}', { name: p.name }), 'info', 2000) : addToPlaylist(p.id, vid),
        };
      }),
    ];
  }
  let queueMenu = $state<{ x: number; y: number } | null>(null);

  // ---- Playlist management (edit / delete / cover / copy / merge) ----
  type EditPl = {
    id: string; name: string; description: string | null; privacy: PlaylistPrivacy | null;
    cover: string | null; covers: string[]; startDelete: boolean;
  };
  let editPl = $state<EditPl | null>(null);
  /** YouTube Music-style account popover, anchored to the sidebar avatar. */
  let acctMenu = $state<DOMRect | null>(null);
  /** Experiment: account avatar in the title bar (top right, like YouTube Music) instead of the sidebar foot. */
  let acctTop = $state(typeof localStorage === 'undefined' || localStorage.getItem('tarn.acctInTitlebar') !== '0');
  function setAcctTop(v: boolean) {
    acctTop = v;
    acctMenu = null;
    try { localStorage.setItem('tarn.acctInTitlebar', v ? '1' : '0'); } catch {}
  }
  function toggleAcctMenu(e: MouseEvent) {
    acctMenu = acctMenu ? null : (e.currentTarget as HTMLElement).getBoundingClientRect();
  }

  async function signOutNow() {
    await api.signOut();
    auth = { signed_in: false, mock: false, account: null, store: null };
    library = null;
    clearHomeCaches();
    home = null;
    explore = null;
    if (view.id === 'home') loadHome();
    if (view.id === 'explore') loadExplore();
  }

  function acctNavigate(id: 'stats' | 'history' | 'downloads' | 'settings' | 'library' | 'liked') {
    if (id === 'liked') void go({ id: 'playlist', playlistId: 'LM' });
    else void go({ id });
  }

  /** Hero "⋯" menu on a playlist / album page. */
  let heroMenu = $state<{ x: number; y: number } | null>(null);
  /** The open playlist is this account's own (editable). */
  let colOwned = $derived(
    !!collection && collection.kind === 'playlist' && !isSystemPlaylist(collection.playlist_id || collection.id) &&
    (collection.owned || (!!plPrivacy && bareId(collection.playlist_id || collection.id) === plPrivacy.id)),
  );

  async function toggleSaveCollection() {
    if (needAccount('save')) return;
    const c0 = collection;
    if (!c0) return;
    const s = !c0.saved;
    collection = { ...c0, saved: s };
    try {
      await api.librarySave(c0.playlist_id || c0.id, s);
      toast(s ? tr('Saved to library') : tr('Removed from library'), 'info', 1800);
      loadLibrary({ retries: 0 });
    } catch (e) {
      if (collection?.id === c0.id) collection = { ...collection!, saved: !s };
      fail(e, "Couldn't save this", 'save');
    }
  }

  function heroMenuEntries(): MenuEntry[] {
    const c = collection;
    if (!c) return [];
    const out: MenuEntry[] = [];
    const online = !off.offline;
    const tracks = c.tracks.filter((t) => t.id);
    const sep = () => { if (out.length && !('sep' in out[out.length - 1])) out.push({ sep: true }); };
    if (online && tracks.length) out.push({ label: tr('Start radio'), icon: Radio02Icon, onclick: () => void startRadio(tracks[0].id) });
    if (tracks.length) {
      out.push({ label: tr('Play next'), icon: PlayListAddIcon, onclick: () => void api.queueAdd(tracks, true).then(() => toast(tr('Playing {n} songs next', { n: tracks.length }), 'info', 2200)) });
      out.push({ label: tr('Add to queue'), icon: Queue02Icon, onclick: () => void api.queueAdd(tracks, false).then(() => toast(tr('Added {n} songs to the queue', { n: tracks.length }), 'info', 2200)) });
    }
    sep();
    if (tracks.length) out.push({ label: tr('Export CSV'), icon: Link01Icon, onclick: () => void exportCollection() });
    if (canExport && tracks.length && !exp?.running) {
      out.push({ label: tr('Export as MP3'), icon: MusicNote01Icon, onclick: () => void exportMp3(c.tracks, c.name, c.kind === 'album') });
    }
    if (canExport && exp?.dir && !exp.running && exp.done + exp.skipped > 0) {
      out.push({ label: tr('Open MP3 folder'), icon: ArrowRight01Icon, onclick: () => void api.exportReveal(exp?.dir).catch((e) => fail(e, "Couldn't open the folder")) });
    }
    if (isMixId(c.id)) {
      if (online) { sep(); out.push({ label: tr('Save as playlist'), icon: Bookmark02Icon, onclick: () => void saveMix(c.id) }); }
      return out;
    }
    if (c.kind === 'playlist') {
      const pid = c.playlist_id || c.id;
      sep();
      if (colOwned && online && plPrivacy && bareId(pid) === plPrivacy.id) {
        const cur = plPrivacy.value;
        const opt = (v: PlaylistPrivacy, label: string): MenuEntry => ({ label: tr(label), icon: cur === v ? Tick02Icon : undefined, onclick: () => void setPlaylistPrivacy(v) });
        out.push({
          label: tr('Visibility: {v}', { v: tr(cur === 'PUBLIC' ? 'Public' : cur === 'UNLISTED' ? 'Unlisted' : 'Private') }),
          icon: cur === 'PUBLIC' ? Globe02Icon : cur === 'UNLISTED' ? Link01Icon : SquareLock02Icon,
          children: [opt('PUBLIC', 'Public'), opt('UNLISTED', 'Unlisted'), opt('PRIVATE', 'Private')],
        });
      }
      if (colOwned && online) {
        const ids = c.tracks.map((t) => t.id).filter(Boolean);
        if (new Set(ids).size < ids.length) {
          out.push({ label: tr('Remove duplicates ({n})', { n: ids.length - new Set(ids).size }), icon: Delete02Icon, onclick: () => void removeDuplicates(pid) });
        }
      }
      out.push(...playlistManageEntries(pid, c.name, c.cover, colOwned));
    }
    sep();
    if (online && !(c.kind === 'playlist' && isAccountList(c.playlist_id || c.id))) out.push({ label: tr('Copy link'), icon: Link01Icon, onclick: () => copyLink({ [c.kind === 'album' ? 'album' : 'playlist']: c.playlist_id || c.id }) });
    if (out.length && 'sep' in out[out.length - 1]) out.pop();
    return out;
  }

  /** Your own account lists (Liked music, Episodes): always in the library, never saved/removed/copied. */
  function isAccountList(id: string): boolean {
    const b = bareId(id);
    return b === 'LM' || b === 'SE' || isMixId(b);
  }

  /** Auto-made lists you can't edit: Liked, Episodes, mixes, Recaps. */
  function isSystemPlaylist(id: string): boolean {
    const b = bareId(id);
    return b === 'LM' || b === 'SE' || b.startsWith('RD') || b.startsWith('LRYR') || isMixId(b);
  }

  /** Playlists songs can be added to (yours, from the library). */
  function playlistTargets(exceptId: string): { id: string; name: string }[] {
    return (library?.playlists ?? []).filter((p) => !isSystemPlaylist(p.id) && bareId(p.id) !== bareId(exceptId));
  }

  async function openEditPlaylist(id: string, name: string, cover: string | null | undefined, startDelete = false) {
    const bare = bareId(id);
    if (needAccount('playlist')) return;
    try {
      const privacy = plPrivacy?.id === bare ? plPrivacy.value : await api.playlistPrivacy(bare);
      if (!privacy) {
        toast(tr('You can only edit playlists you made'), 'info', 2600);
        return;
      }
      let description: string | null = null;
      const open = collection && bareId(collection.playlist_id || collection.id) === bare ? collection : null;
      if (open) description = open.description;
      else {
        try { description = (await api.playlistHead(bare)).description; } catch {}
      }
      const card = library?.playlists?.find((p) => bareId(p.id) === bare);
      editPl = {
        id: bare, name: open?.name || name, description, privacy,
        cover: cover ?? card?.cover ?? open?.cover ?? null, covers: card?.covers ?? [], startDelete,
      };
    } catch (e) {
      fail(e, "Couldn't open this playlist for editing", 'playlist');
    }
  }

  function afterPlaylistEdit(id: string, next: { name: string; description: string; privacy: PlaylistPrivacy | null }) {
    if (collection && bareId(collection.playlist_id || collection.id) === id) {
      collection = { ...collection, name: next.name, description: next.description || null };
      plRemember(collection.id, collection);
    }
    if (plPrivacy?.id === id && next.privacy) plPrivacy = { ...plPrivacy, value: next.privacy };
    toast(tr('Playlist updated'), 'info', 2000);
    loadLibrary({ retries: 0 });
  }

  function afterPlaylistDelete(id: string) {
    plMem.delete(id);
    toast(tr('Playlist deleted'), 'info', 2200);
    if (view.id === 'playlist' && collection && bareId(collection.playlist_id || collection.id) === id) {
      go({ id: 'library' });
    }
    loadLibrary({ retries: 0 });
  }

  async function changePlaylistCover(id: string) {
    try {
      const f = await pickImage();
      if (!f) return;
      setCustomCover(id, await fileToCover(f));
      toast(tr('Cover changed (on this device)'), 'info', 2400);
    } catch (e) {
      fail(e, "Couldn't use this image");
    }
  }

  async function copyPlaylist(id: string, name: string) {
    if (needAccount('playlist')) return;
    try {
      await api.playlistCopy(bareId(id), tr('{name} (copy)', { name }));
      toast(tr('Copied to a new private playlist'), 'info', 2400);
      loadLibrary({ retries: 0 });
    } catch (e) {
      fail(e, "Couldn't copy this playlist", 'playlist');
    }
  }

  async function addAllToPlaylist(target: { id: string; name: string }, source: string) {
    if (needAccount('playlist')) return;
    try {
      await api.playlistAddAll(bareId(target.id), bareId(source));
      toast(tr('Added the songs to {name}', { name: target.name }), 'info', 2400);
      plMem.delete(bareId(target.id));
      loadLibrary({ retries: 0 });
    } catch (e) {
      fail(e, "Couldn't add these songs", 'playlist');
    }
  }

  /** Visibility picker opened from the badge next to the playlist title. */
  let visMenu = $state<{ x: number; y: number } | null>(null);
  const VIS_LABEL: Record<PlaylistPrivacy, string> = { PUBLIC: 'Public', UNLISTED: 'Unlisted', PRIVATE: 'Private' };
  const visIcon = (v: PlaylistPrivacy) => (v === 'PUBLIC' ? Globe02Icon : v === 'UNLISTED' ? Link01Icon : SquareLock02Icon);
  function visEntries(): MenuEntry[] {
    const cur = plPrivacy?.value;
    const hint: Record<PlaylistPrivacy, string> = {
      PUBLIC: 'Anyone can search for and see it',
      UNLISTED: 'Only people with the link can see it',
      PRIVATE: 'Only you can see it',
    };
    return (['PUBLIC', 'UNLISTED', 'PRIVATE'] as PlaylistPrivacy[]).map((v) => ({
      label: `${tr(VIS_LABEL[v])}${cur === v ? '  ✓' : ''} · ${tr(hint[v])}`,
      icon: visIcon(v),
      onclick: () => void setPlaylistPrivacy(v),
    }));
  }

  /** "6 songs · 23 min" for the playlist header. */
  function totalLength(tracks: Track[]): string {
    const s = tracks.reduce((a, t) => a + (t.duration ?? 0), 0);
    if (!s) return '';
    const h = Math.floor(s / 3600);
    const m = Math.round((s % 3600) / 60);
    return h ? tr('{h} h {m} min', { h, m }) : tr('{m} min', { m: Math.max(1, m) });
  }

  function patchOpenPlaylist(pid: string, f: (tracks: Track[]) => Track[]) {
    if (!collection || bareId(collection.playlist_id || collection.id) !== bareId(pid)) return;
    const tracks = f(collection.tracks);
    collection = { ...collection, tracks, track_count: tracks.length };
    plRemember(collection.id, collection);
  }

  async function removeFromPlaylist(pid: string, t: Track) {
    const before = collection?.tracks ?? [];
    patchOpenPlaylist(pid, (ts) => ts.filter((x) => x.id !== t.id));
    try {
      await api.playlistRemoveVideos(bareId(pid), [t.id]);
      toast(tr('Removed “{name}” from the playlist', { name: t.title }), 'info', 2200);
      loadLibrary({ retries: 0, deferMs: 2500 });
    } catch (e) {
      patchOpenPlaylist(pid, () => before);
      fail(e, "Couldn't remove this song", 'playlist');
    }
  }

  async function moveInPlaylist(pid: string, t: Track, toTop: boolean) {
    const before = collection?.tracks ?? [];
    patchOpenPlaylist(pid, (ts) => {
      const i = ts.findIndex((x) => x.id === t.id);
      if (i < 0) return ts;
      const rest = ts.filter((_, j) => j !== i);
      return toTop ? [ts[i], ...rest] : [...rest, ts[i]];
    });
    try {
      await api.playlistMove(bareId(pid), t.id, toTop);
      toast(toTop ? tr('Moved to the top') : tr('Moved to the bottom'), 'info', 1800);
    } catch (e) {
      patchOpenPlaylist(pid, () => before);
      fail(e, "Couldn't move this song", 'playlist');
    }
  }

  async function removeDuplicates(pid: string) {
    try {
      const n = await api.playlistRemoveDuplicates(bareId(pid));
      if (!n) { toast(tr('No duplicates in this playlist'), 'info', 2000); return; }
      patchOpenPlaylist(pid, (ts) => { const seen = new Set<string>(); return ts.filter((x) => !x.id || (!seen.has(x.id) && !!seen.add(x.id))); });
      toast(tr('Removed {n} duplicates', { n }), 'info', 2400);
      loadLibrary({ retries: 0, deferMs: 2500 });
    } catch (e) {
      fail(e, "Couldn't remove duplicates", 'playlist');
    }
  }

  /** Playlist-only entries shared by the right-click menu and the hero "⋯". */
  function playlistManageEntries(id: string, name: string, cover: string | null | undefined, owned: boolean | null): MenuEntry[] {
    const out: MenuEntry[] = [];
    const online = !off.offline;
    const system = isSystemPlaylist(id);
    if (online && auth.signed_in) {
      if (!system && owned !== false) out.push({ label: tr('Edit playlist'), icon: PencilEdit01Icon, onclick: () => void openEditPlaylist(id, name, cover) });
      const targets = playlistTargets(id);
      if (targets.length) {
        out.push({
          label: tr('Add songs to playlist'), icon: PlayListAddIcon,
          children: targets.map((p): MenuEntry => ({ label: p.name, onclick: () => void addAllToPlaylist(p, id) })),
        });
      }
      if (!isAccountList(id)) out.push({ label: tr('Make a copy'), icon: Copy01Icon, onclick: () => void copyPlaylist(id, name) });
    }
    out.push({
      label: isPinned(id) ? tr('Unpin from sidebar') : tr('Pin to top of sidebar'), icon: Bookmark02Icon,
      onclick: () => toast(togglePinned(id) ? tr('Pinned to the top') : tr('Unpinned'), 'info', 1600),
    });
    if (bareId(id) !== 'LM' && bareId(id) !== 'SE') {
      out.push({ label: tr('Change cover'), icon: ImageAdd01Icon, onclick: () => void changePlaylistCover(bareId(id)) });
      if (customCover(id)) out.push({ label: tr('Use YouTube cover'), icon: Cancel01Icon, onclick: () => clearCustomCover(id) });
    }
    if (online && auth.signed_in && !system && owned !== false) {
      out.push({ label: tr('Delete playlist'), icon: Delete02Icon, danger: true, onclick: () => void openEditPlaylist(id, name, cover, true) });
    }
    return out;
  }
  /**
   * Playlists we just made. YouTube's library listing lags behind a create by
   * a while, so a refresh would drop them; keep them until the server has them.
   */
  let pendingPls: { card: PlaylistCard; at: number }[] = [];
  let pendingSeq = 0;

  function withPending(lib: Library): Library {
    const now = Date.now();
    pendingPls = pendingPls.filter((p) => now - p.at < 10 * 60_000 && !lib.playlists?.some((q) => q.id.replace(/^VL/, '') === p.card.id.replace(/^VL/, '')));
    if (!pendingPls.length) return lib;
    return { ...lib, playlists: [...pendingPls.map((p) => p.card), ...(lib.playlists ?? [])] };
  }

  function patchPlaylists(fn: (pls: PlaylistCard[]) => PlaylistCard[]) {
    if (library) library = { ...library, playlists: fn(library.playlists ?? []) };
  }

  /** Optimistic: the playlist shows up right away, the account catches up. */
  async function createPlaylist(title: string, vid?: string, opts?: { description: string; privacy: PlaylistPrivacy }) {
    const tmp = `pending:${++pendingSeq}`;
    const cover = vid && player.track?.id === vid ? (player.track.cover ?? null) : null;
    const card: PlaylistCard = {
      id: tmp, name: title, cover, covers: cover ? [cover] : [], track_count: vid ? 1 : 0,
      subtitle: auth.account?.name ?? null, year: null, album_type: null, author: auth.account?.name ?? null,
      from_ytm: true, color: null, params: null, browse_id: null,
    };
    patchPlaylists((pls) => [card, ...pls]);
    toast(tr('Created “{name}”', { name: title }), 'info', 2200);
    try {
      const id = opts
        ? await api.playlistCreateWith(title, opts.description || null, opts.privacy)
        : await api.playlistCreate(title);
      const real = { ...card, id };
      pendingPls.push({ card: real, at: Date.now() });
      patchPlaylists((pls) => pls.map((p) => (p.id === tmp ? real : p)));
      if (view.id === 'playlist' && view.playlistId === tmp) go({ id: 'playlist', playlistId: id });
      if (vid) { markAdded(id, vid); await api.playlistAdd(id, vid); }
      // Give YouTube a moment before re-reading the library.
      loadLibrary({ retries: 0, deferMs: 4000 });
    } catch (e) {
      patchPlaylists((pls) => pls.filter((p) => p.id !== tmp));
      if (view.id === 'playlist' && view.playlistId === tmp) go({ id: 'library' });
      pendingPls = pendingPls.filter((p) => p.card.id !== tmp);
      fail(e, "Couldn't create this playlist", 'playlist');
    }
  }

  // Small always-on-top player window (same page, ?mini=1).
  async function openMini(at?: { x: number; y: number }) {
    try {
      const existing = await WebviewWindow.getByLabel('mini');
      if (existing) {
        // Opened from the tray: a second click closes the popup.
        if (at) await existing.close();
        else await existing.setFocus();
        return;
      }
      // Tray popup: appear next to the cursor (physical px -> css px).
      let pos: { x?: number; y?: number } = {};
      if (at && at.x >= 0) {
        const d = window.devicePixelRatio || 1;
        const cx = at.x / d, cy = at.y / d;
        const x = Math.max(8, Math.min(window.screen.width - 360 - 8, cx - 180));
        const y = cy > window.screen.height / 2 ? cy - 110 - 14 : cy + 14;
        pos = { x: Math.round(x), y: Math.round(Math.max(8, y)) };
      }
      const w = new WebviewWindow('mini', {
        url: at ? '/?mini=1&pop=1' : '/?mini=1',
        ...pos,
        title: 'Tarn',
        width: 360,
        height: 110,
        resizable: false,
        decorations: false,
        // Transparent so the rounded card has no square window corners behind it.
        transparent: true,
        alwaysOnTop: true,
        shadow: false,
      });
      w.once('tauri://error', (e) => fail(e.payload, "Couldn't open the mini player"));
    } catch (e) { fail(e, "Couldn't open the mini player"); }
  }

  // Scrobbling (Last.fm / ListenBrainz): the tracker watches playback state.
  const scrobbler = new Scrobbler();
  $effect(() => {
    scrobbler.update(player.track ?? null, player.position, player.duration, player.playing);
  });

  async function exportCollection() {
    const c = collection;
    if (!c?.tracks.length) return;
    const csv = tracksToCsv(c.tracks);
    try {
      await navigator.clipboard.writeText(csv);
      toast(tr('Copied {n} songs as CSV', { n: c.tracks.length }), 'info', 2800);
    } catch {
      toast(tr("Couldn't copy to the clipboard"), 'error', 2800);
    }
  }

  async function addToPlaylist(pid: string, videoId?: string) {
    const vid = videoId || ctx?.track?.id;
    if (!vid) return;
    if (needAccount('playlist')) return;
    if (!pid) {
      // window.prompt is not available in the webview: use our own dialog.
      newPl = { vid };
      return;
    }
    if (pid.startsWith('pending:')) { toast(tr('Still creating this playlist…'), 'info', 2000); return; }
    const name = library?.playlists?.find((p) => p.id === pid)?.name;
    toast(name ? tr('Added to {name}', { name }) : tr('Added to playlist'), 'info', 2000);
    markAdded(pid, vid);
    try { await api.playlistAdd(pid, vid); } catch (e) {
      addedHere.get(vid)?.delete(plKey(pid));
      if (savedIn.vid === vid) { const ids = new Set(savedIn.ids); ids.delete(plKey(pid)); savedIn = { vid, ids }; }
      fail(e, "Couldn't add to this playlist", 'playlist');
    }
  }

  /** Turn the current queue into a new playlist on the account. */
  async function saveQueueAsPlaylist() {
    const ids = [...new Set(player.queue.map((t) => t.id).filter(Boolean))];
    if (!ids.length) return;
    if (needAccount('playlist')) return;
    const title = prompt('Playlist name', 'Queue');
    if (!title) return;
    toast(tr('Saving {n} songs…', { n: ids.length }), 'info', 2000);
    try {
      const pid = await api.playlistCreate(title);
      for (const id of ids) await api.playlistAdd(pid, id);
      toast(tr('Saved “{title}” ({n} songs)', { title, n: ids.length }), 'info', 2800);
      loadLibrary();
    } catch (e) { fail(e, "Couldn't save the queue", 'playlist'); }
  }

  function goArtist(id: string, name?: string) {
    if (id) go({ id: 'artist', artistId: id });
    else if (name) { searchQ = name; runSearch(name); }
  }

  // Smooth playback clock (ms) for lyrics: the backend position ticks
  // coarsely, so extrapolate between ticks with rAF while lyrics are visible.
  let lyMs = $state(0);
  let lyAnchor = { pos: 0, t: 0 };
  $effect(() => {
    const pos = player.position;
    const now = performance.now();
    const est = lyAnchor.pos + (player.playing ? (now - lyAnchor.t) / 1000 : 0);
    const err = pos - est;
    if (!player.playing || Math.abs(err) > 0.35) {
      // Seek, pause or big drift: snap.
      lyAnchor = { pos, t: now };
      lyMs = pos * 1000;
    } else {
      // Normal tick: absorb a fraction of the error so the fill never jumps.
      lyAnchor = { pos: est + err * 0.2, t: now };
    }
  });
  $effect(() => {
    if (!lyricsOn || !lyrics?.synced || !player.playing) return;
    let raf = 0;
    const tick = () => {
      lyMs = (lyAnchor.pos + (performance.now() - lyAnchor.t) / 1000) * 1000;
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  });
  let activeLyric = $derived.by(() => {
    if (!lyrics?.synced) return -1;
    const ms = lyMs;
    let idx = -1;
    for (let i = 0; i < lyrics.lines.length; i++) {
      const s = lyrics.lines[i].start_ms;
      if (s != null && s <= ms) idx = i;
    }
    return idx;
  });
  /** People sing ~12 letters/s; don't stretch the fill across long pauses. */
  const sungMs = (ln: { text: string }) => Math.max(900, ln.text.length * 85);
  /** Long instrumental gaps: [startMs, endMs] before line i (null = none). */
  let lyGaps = $derived.by(() => {
    const out: ({ a: number; b: number } | null)[] = [];
    const ls = lyrics?.synced ? lyrics.lines : [];
    let prevEnd = 0;
    for (let i = 0; i < ls.length; i++) {
      const st = ls[i].start_ms;
      if (st == null) { out.push(null); continue; }
      const gapStart = i === 0 ? 0 : prevEnd + 400;
      out.push(st - gapStart >= (i === 0 ? 5000 : 4500) ? { a: gapStart, b: st } : null);
      prevEnd = st + sungMs(ls[i]);
    }
    return out;
  });
  /** Index of the line a gap is currently waiting for, or -1. */
  let gapNow = $derived.by(() => {
    if (!settings.lyrics_dots) return -1;
    for (let i = 0; i < lyGaps.length; i++) {
      const g = lyGaps[i];
      if (g && lyMs >= g.a && lyMs < g.b) return i;
    }
    return -1;
  });
  let gapP = $derived(gapNow < 0 ? 0 : (lyMs - lyGaps[gapNow]!.a) / (lyGaps[gapNow]!.b - lyGaps[gapNow]!.a));

  /** 0..1 progress through the active line, estimated from its length. */
  let lineProgress = $derived.by(() => {
    if (!lyrics?.synced || activeLyric < 0) return 0;
    const ln = lyrics.lines[activeLyric];
    const start = ln.start_ms ?? 0;
    let nextStart = Infinity;
    for (let j = activeLyric + 1; j < lyrics.lines.length; j++) {
      const n = lyrics.lines[j].start_ms;
      if (n != null) { nextStart = n; break; }
    }
    const dur = Math.min(nextStart - start, sungMs(ln));
    if (!isFinite(dur) || dur <= 0) return 1;
    return Math.min(1, Math.max(0, (lyMs - start) / dur));
  });
  /** Words of the active line with each letter's global index. */
  let activeWords = $derived.by(() => {
    if (activeLyric < 0 || !lyrics) return { words: [] as { chars: string[]; off: number }[], n: 0 };
    const text = lyrics.lines[activeLyric].text.trim();
    let off = 0;
    const words = text.split(/\s+/).filter(Boolean).map((w) => {
      const chars = Array.from(w);
      const o = off;
      off += chars.length + 1;
      return { chars, off: o };
    });
    return { words, n: Math.max(1, off - 1) };
  });
  /** Lyrics panel is active on fullscreen (kept across track changes / outro). */
  let npLyricsMode = $derived(npLayer && lyricsOn);
  /** Synced karaoke column is ready to show. */
  let npLyricsOn = $derived(
    npLyricsMode && lyricsOk && !!lyrics?.synced && (lyrics?.lines.length ?? 0) > 0,
  );
  let npQueueOn = $derived(npLayer && queueOn);
  const lyStyle = $derived(settings.lyrics_style ?? 'classic');
  /** Full-stage lyric styles (everything but the classic scrolling column). */
  let lyImmersive = $derived(npLyricsOn && lyStyle !== 'classic');
  /** The music video is playing behind the fullscreen player. */
  let bgVideoOn = $state(false);
  let videoCache = $state(0);
  $effect(() => {
    if (settings.bg_video) api.bgVideoCacheSize().then((n) => (videoCache = n)).catch(() => {});
  });
  let npLyricsEl: HTMLDivElement | null = $state(null);

  let scrollRaf = 0;
  /** The element to keep centred: the gap dots during a gap, else the active line. */
  function focusEl(root: ParentNode): HTMLElement | null {
    return (gapNow >= 0
      ? root.querySelector(`.ly-gap[data-g="${gapNow}"]`)
      : root.querySelector(`.ly[data-i="${activeLyric}"]`)) as HTMLElement | null;
  }
  // While the fullscreen chrome opens/closes the column resizes for 0.6s;
  // keep the active line pinned to the centre instead of chasing it.
  $effect(() => {
    const el = npLyricsEl;
    if (!el || typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(() => {
      const line = focusEl(el);
      if (!line) return;
      cancelAnimationFrame(scrollRaf);
      el.scrollTop = Math.max(0, line.offsetTop - el.clientHeight / 2 + line.offsetHeight / 2);
    });
    ro.observe(el);
    return () => ro.disconnect();
  });
  function easeScroll(el: HTMLElement, to: number) {
    cancelAnimationFrame(scrollRaf);
    const from = el.scrollTop;
    const dist = to - from;
    if (Math.abs(dist) < 1) return;
    const dur = Math.min(900, 450 + Math.abs(dist) * 0.5);
    const t0 = performance.now();
    const step = (now: number) => {
      const k = Math.min(1, (now - t0) / dur);
      el.scrollTop = from + dist * (1 - Math.pow(1 - k, 4));
      if (k < 1) scrollRaf = requestAnimationFrame(step);
    };
    scrollRaf = requestAnimationFrame(step);
  }

  $effect(() => {
    if (!lyrics?.synced || (activeLyric < 0 && gapNow < 0)) return;
    const i = activeLyric;
    void gapNow;
    if (npLyricsOn && npLyricsEl) {
      const line = focusEl(npLyricsEl);
      if (!line) return;
      const top = line.offsetTop - npLyricsEl.clientHeight / 2 + line.offsetHeight / 2;
      easeScroll(npLyricsEl, Math.max(0, top));
      return;
    }
    if (!expanded) {
      const el = focusEl(document.querySelector('.panel .lyrics') ?? document);
      el?.scrollIntoView({ block: 'center', behavior: 'smooth' });
    }
  });

  function fmtCache(n: number) {
    if (n < 1024) return `${n} B`;
    if (n < 1024 ** 2) return `${(n / 1024).toFixed(0)} KB`;
    if (n < 1024 ** 3) return `${(n / 1024 ** 2).toFixed(n >= 10 * 1024 ** 2 ? 0 : 1)} MB`;
    if (n < 1024 ** 4) return `${(n / 1024 ** 3).toFixed(n >= 10 * 1024 ** 3 ? 0 : 1)} GB`;
    if (n < 1024 ** 5) return `${(n / 1024 ** 4).toFixed(1)} TB`;
    if (n < 1024 ** 6) return `${(n / 1024 ** 5).toFixed(1)} PB`;
    return `${(n / 1024 ** 6).toFixed(1)} EB`;
  }
  type CacheUnit = 'MB' | 'GB' | 'TB' | 'PB' | 'EB';
  const CACHE_UNIT_MB: Record<CacheUnit, number> = {
    MB: 1,
    GB: 1024,
    TB: 1024 ** 2,
    PB: 1024 ** 3,
    EB: 1024 ** 4,
  };
  const CACHE_PRESETS = $derived<{ value: string; label: string }[]>([
    { value: '0', label: tr('Off') },
    { value: '256', label: '256 MB' },
    { value: '512', label: '512 MB' },
    { value: '1024', label: '1 GB' },
    { value: '2048', label: '2 GB' },
    { value: '4096', label: '4 GB' },
    { value: '5120', label: '5 GB' },
    { value: '10240', label: '10 GB' },
    { value: '15360', label: '15 GB' },
    { value: '20480', label: '20 GB' },
    { value: '25600', label: '25 GB' },
    { value: String(1024 ** 2), label: '1 TB' },
    { value: String(1024 ** 3), label: '1 PB' },
    { value: String(1024 ** 4), label: '1 EB' },
    { value: 'custom', label: tr('Custom…') },
  ]);
  let cacheMode = $state<'preset' | 'custom'>('preset');
  let cacheCustomAmt = $state('8');
  let cacheCustomUnit = $state<CacheUnit>('GB');
  const cacheSelect = $derived(
    CACHE_PRESETS.some((p) => p.value !== 'custom' && Number(p.value) === settings.cache_max_mb)
      ? String(settings.cache_max_mb)
      : 'custom',
  );
  function syncCacheCustomFromSettings() {
    const mb = Number(settings.cache_max_mb) || 0;
    const preset = CACHE_PRESETS.some((p) => p.value !== 'custom' && Number(p.value) === mb);
    cacheMode = preset ? 'preset' : 'custom';
    if (preset) return;
    const units: CacheUnit[] = ['EB', 'PB', 'TB', 'GB', 'MB'];
    for (const u of units) {
      const f = CACHE_UNIT_MB[u];
      if (mb >= f && mb % f === 0) {
        cacheCustomAmt = String(mb / f);
        cacheCustomUnit = u;
        return;
      }
    }
    cacheCustomAmt = String(mb);
    cacheCustomUnit = 'MB';
  }
  async function applyCachePreset(v: string) {
    if (v === 'custom') {
      cacheMode = 'custom';
      if (!cacheCustomAmt) {
        cacheCustomAmt = '8';
        cacheCustomUnit = 'GB';
      }
      await applyCacheCustom();
      return;
    }
    cacheMode = 'preset';
    const mb = Number(v);
    settings.cache_max_mb = mb;
    settings = { ...settings };
    await api.setSettings(settings);
    await refreshCacheStats();
  }
  async function applyCacheCustom() {
    let n = Number(String(cacheCustomAmt).replace(',', '.'));
    if (!Number.isFinite(n) || n < 0) return;
    const mb = Math.min(
      Math.round(n * CACHE_UNIT_MB[cacheCustomUnit]),
      Number.MAX_SAFE_INTEGER,
    );
    cacheMode = 'custom';
    settings.cache_max_mb = mb;
    settings = { ...settings };
    await api.setSettings(settings);
    await refreshCacheStats();
  }
  async function refreshCacheStats() {
    try {
      const [used, max] = await api.cacheStats();
      cacheUsed = used;
      cacheMax = max;
    } catch {}
  }
  let analysisCount = $state(0);
  async function refreshAnalysisCount() {
    try {
      analysisCount = await api.analysisCount();
    } catch {}
  }
  async function clearAnalysis() {
    try {
      await api.clearAnalysis();
    } catch {}
    await refreshAnalysisCount();
  }
  $effect(() => {
    if (view.id !== 'settings') return;
    void refreshCacheStats();
    void refreshAnalysisCount();
  });

  // Audio output devices (desktop picker in Settings → Sound).
  let outputs = $state<{ devices: string[]; default: string | null; current: string | null }>({ devices: [], default: null, current: null });
  async function refreshOutputs() {
    try { outputs = await api.outputDevices(); } catch {}
  }
  $effect(() => {
    if (view.id !== 'settings' || isPhone) return;
    void refreshOutputs();
    const t = setInterval(refreshOutputs, 5000);
    return () => clearInterval(t);
  });

  let navOn = (id: string) => view.id === id;

  let winFocused = $state(true);

  function armNpHide() {
    if (npHideTimer) clearTimeout(npHideTimer);
    // Unfocused window: keep fullscreen chrome hidden (same as idle fade).
    if (!winFocused) {
      npShow = false;
      return;
    }
    npShow = true;
    // Phones: keep the controls on screen (no hover to bring them back).
    if (typeof matchMedia === 'function' && matchMedia('(max-width: 700px)').matches) return;
    // Hide after the mouse has been still for a while, even when it rests on
    // the lyrics or the player bar. Any movement shows it again.
    if (expanded) {
      npHideTimer = setTimeout(() => {
        if (expanded && winFocused) npShow = false;
      }, 2500);
    }
  }

  let lastMove = { x: NaN, y: NaN };
  function onAppMove(e: MouseEvent) {
    // When the chrome fades out the layout under the cursor changes and the
    // webview fires a mousemove without the mouse moving, which used to bring
    // the controls straight back. Only real movement counts.
    const x = e.screenX;
    const y = e.screenY;
    const moved = !(Math.abs(x - lastMove.x) < 3 && Math.abs(y - lastMove.y) < 3);
    lastMove = { x, y };
    if (!moved) return;
    if (expanded && winFocused) armNpHide();
  }

  $effect(() => {
    if (expanded) armNpHide();
    else {
      npShow = true;
      if (npHideTimer) clearTimeout(npHideTimer);
    }
  });

  /** Real OS fullscreen for the whole window (F11). */
  async function toggleWindowFullscreen() {
    try {
      const w = getCurrentWindow();
      await w.setFullscreen(!(await w.isFullscreen()));
    } catch { /* not permitted / unsupported */ }
  }

  onMount(() => {
    const win = getCurrentWindow();
    const unsubs: Array<() => void> = [];
    listen<{ x: number; y: number }>('tray-mini', (e) => void openMini(e.payload))
      .then((u) => unsubs.push(u))
      .catch(() => {});
    win
      .onFocusChanged(({ payload: focused }) => {
        winFocused = focused;
        if (!expanded) return;
        if (focused) armNpHide();
        else {
          npShow = false;
          if (npHideTimer) clearTimeout(npHideTimer);
        }
      })
      .then((u) => unsubs.push(u))
      .catch(() => {});
    win.isFocused().then((f) => {
      winFocused = f;
      if (expanded && !f) npShow = false;
    }).catch(() => {});
    return () => unsubs.forEach((u) => u());
  });

  $effect(() => {
    const t = player.track;
    const idx = player.index;
    const id = t?.id ?? '';
    if (!expanded || !id) {
      npPrevId = id;
      npPrevIndex = idx;
      return;
    }
    if (npPrevId && id !== npPrevId) {
      morphDir = idx < npPrevIndex ? 'prev' : 'next';
      npSlide = xfading || (settings.crossfade || settings.automix) ? null : morphDir;
    }
    npPrevId = id;
    npPrevIndex = idx;
  });
</script>

{#snippet karaoke()}
  <span class="kw" style:--p={lineProgress} style:--n={activeWords.n}>
    {#each activeWords.words as w}<span class="kword">{#each w.chars as ch, ci}<span class="kc" style:--i={w.off + ci}>{ch}</span>{/each}</span>{' '}{/each}
  </span>
{/snippet}

{#snippet lineSub(i: number)}
  {#if lySubs?.[i]?.roman}<span class="ly-tr ro">{lySubs[i].roman}</span>{/if}
  {#if lySubs?.[i]?.text}<span class="ly-tr">{lySubs[i].text}</span>{/if}
{/snippet}

{#snippet gapDots(i: number)}
  {#if lyGaps[i] && settings.lyrics_dots}
    <div class="ly-gap" class:on={gapNow === i} data-g={i} style:--gp={gapNow === i ? gapP : 0} aria-hidden="true"><i></i><i></i><i></i></div>
  {/if}
{/snippet}


<div
  class="app"
  class:np-open={npLayer}
  class:np-idle={npLayer && expanded && !npShow}
  style="--player: 104px; --side: 240px; --titlebar: 36px;"
  role="application"
  onmousemove={onAppMove}
>
  <div
    class="tb-wrap"
    role="presentation"
    onpointerenter={() => { if (expanded) npHoverChrome = true; }}
    onpointerleave={() => { if (expanded) npHoverChrome = false; }}
  >
    <!-- Drag strip stays outside the opacity layer (WebView2). -->
    <div
      class="tb-drag-hit"
      class:mac={isMac}
      class:off={expanded && !npShow}
      data-tauri-drag-region
    ></div>
    <div class="tb-fade">
      <TitleBar canBack={backStack.length > 0} canFwd={fwdStack.length > 0} onBack={goBack} onFwd={goFwd}>
        {#snippet search()}
          <GlobalSearch
            bind:value={searchQ}
            recent={searchHist}
            onSeeAll={(q) => runSearch(q)}
            onPlay={(t, queue) => playSong(queue, Math.max(0, queue.findIndex((x) => x.id === t.id)))}
            onOpen={openItem}
            onContext={contextItem}
            onRemoveRecent={dropSearchHist}
            onRecord={noteSearch}
          />
        {/snippet}
        {#snippet actions()}
          {#if acctTop}
            <button class="tb-acct {acctMenu ? 'on' : ''}" type="button"
              title={auth.signed_in ? (auth.account?.name ?? tr('Account')) : tr('Sign in')}
              aria-label={tr('Account')} aria-haspopup="menu" aria-expanded={!!acctMenu}
              onclick={toggleAcctMenu}>
              {#if auth.signed_in && auth.account?.photo}
                <Cover src={auth.account.photo} size={26} round class="tb-acct-av" alt="" />
              {:else}
                <span class="tb-acct-av ph"><Hi icon={UserCircle02Icon} size={18} /></span>
              {/if}
            </button>
          {/if}
        {/snippet}
      </TitleBar>
    </div>
  </div>
  <aside class="sidebar" class:is-hidden={npLayer}>
    <div class="brand">
      <img src="/logo.png" width="36" height="36" alt="" />
      <span class="word">Tarn</span>
    </div>
    <nav class="nav">
      <button class="nav-item {navOn('home') ? 'on' : ''}" onclick={() => void goHome()} type="button">
        <span class="ic"><Hi icon={Home01Icon} size={20} /></span> {tr('Home')}
      </button>
      <button class="nav-item {navOn('explore') || view.id === 'charts' || view.id === 'new-releases' || view.id === 'genre' ? 'on' : ''}" onclick={() => go({ id: 'explore' })} type="button">
        <span class="ic"><Hi icon={Compass01Icon} size={20} /></span> {tr('Explore')}
      </button>
      <button class="nav-item nav-desk-hide {navOn('search') ? 'on' : ''}" onclick={() => openSearch()} type="button">
        <span class="ic"><Hi icon={Search01Icon} size={20} /></span> {tr('Search')}
      </button>
      <button class="nav-item {navOn('library') || view.id === 'history' ? 'on' : ''}" onclick={() => go({ id: 'library' })} type="button">
        <span class="ic"><Hi icon={LibraryIcon} size={20} /></span> {tr('Library')}
      </button>
      <button class="nav-item {navOn('downloads') ? 'on' : ''}" onclick={() => go({ id: 'downloads' })} type="button">
        <span class="ic"><Hi icon={Download04Icon} size={20} /></span> {tr('Downloads')}
        {#if dlBusy}<span class="nav-dot" title={tr('Downloading')}></span>{/if}
      </button>
    </nav>
    <div class="side-scroll">
      {#if auth.signed_in && !off.offline && !library?.playlists?.length && libLoading && !libPartial}
        <div class="side-head">
          <div class="side-label">{tr('Playlists')}</div>
        </div>
        <div class="side-pls">
          {#each { length: 7 } as _, i (i)}
            <div class="side-pl-sk" aria-hidden="true">
              <div class="shimmer sk-sq"></div>
              <div class="shimmer sk-ln" style="width:{[70, 55, 80, 62, 48, 74, 58][i]}%"></div>
            </div>
          {/each}
        </div>
      {:else if auth.signed_in && (sidePlaylists.length > 0 || sideQ || (!off.offline && library?.playlists?.length))}
        <div class="side-head">
          <div class="side-label">{tr('Playlists')}</div>
          {#if (library?.playlists?.length ?? 0) > 7}
            <FilterBar compact id="side-filter" bind:value={sideQ} placeholder={tr('Filter playlists')} />
          {/if}
        </div>
        <div class="side-pls">
          {#each sidePlaylists as p, i (p.id)}
            <button class="side-pl pl-in" style="--i:{Math.min(i, 12)}" type="button" onclick={() => go({ id: 'playlist', playlistId: p.id })} oncontextmenu={(e) => ctxColl(e, { kind: 'playlist', id: p.id, title: p.name, cover: p.cover })}>
              <PlaylistCover id={p.id} name={p.name} cover={p.cover} covers={p.covers} size={32} alt="" />
              <span class="clamp one">{p.name}</span>
            </button>
          {/each}
        </div>
      {/if}
    </div>
    {#if !acctTop || isPhone}
    <div class="side-foot">
      <div class="acct-row">
        {#if auth.signed_in}
          <button class="acct {acctMenu ? 'on' : ''}" type="button" title={tr('Account')} aria-haspopup="menu" aria-expanded={!!acctMenu}
            onclick={toggleAcctMenu}>
            {#if auth.account?.photo}
              <Cover src={auth.account.photo} size={32} round class="av" alt="" />
            {:else}
              <span class="av"><Hi icon={UserCircle02Icon} size={20} /></span>
            {/if}
            <div style="min-width:0">
              <div class="nm clamp one">
                {auth.account?.name ?? tr('Signed in')}
                {#if auth.mock}<span class="badge">{tr('Preview')}</span>{/if}
              </div>
              {#if auth.account?.handle}<div class="hd">{auth.account.handle}</div>{/if}
            </div>
          </button>
        {:else}
          <button class="acct {acctMenu ? 'on' : ''}" type="button" aria-haspopup="menu" aria-expanded={!!acctMenu}
            onclick={toggleAcctMenu}>
            <span class="av"><Hi icon={Login03Icon} size={20} /></span>
            <div class="nm">{tr('Sign in')}</div>
          </button>
        {/if}
        <button
          class="acct-set {navOn('settings') ? 'on' : ''}"
          type="button"
          title={tr('Settings')}
          aria-label={tr('Settings')}
          onclick={() => go({ id: 'settings' })}
        >
          <Hi icon={Settings02Icon} size={18} />
        </button>
      </div>
    </div>
    {/if}
  </aside>

  <main class="main {sidePanelOn && !npLayer ? 'with-panel' : ''}" class:is-hidden={npLayer} bind:this={mainEl}>
    <div class="page">
      {#if off.offline}
        <div class="off-banner" role="status">
          <Hi icon={WifiOff01Icon} size={18} />
          <span>{off.mode ? tr('Offline mode is on. Only downloaded songs play.') : tr("You're offline. Only downloaded songs play.")}</span>
          {#if off.mode}
            <button class="btn ghost sm" type="button" onclick={() => api.setOfflineMode(false)}>{tr('Go online')}</button>
          {/if}
        </div>
      {/if}

      {#if view.id === 'home'}
        <div
          class="home-feed"
          class:home-out={homeAnim === 'out'}
          class:home-in={homeAnim === 'in'}
        >
          {#if home?.chips?.length}
            <div class="chips">
              {#each home.chips as c}
                <button class="chip {chip === c.title || c.selected ? 'on' : ''}" type="button" onclick={() => openChip(c)}>{c.title}</button>
              {/each}
            </div>
          {/if}
          {#if !home && (loading || homeBoot)}
            <HomeBuilding />
          {/if}
          {#if home && !chip && shownMixes.length}
            <MixShelf mixes={shownMixes} onPlay={playMix} onOpen={openMix} onContext={ctxColl} />
          {/if}
          {#each home?.shelves ?? [] as s (s.id || s.title)}
            <ShelfRow shelf={s} onPlayItems={playSong} onOpen={openItem} onContext={contextItem} onPlayCollection={(it) => playCollection(it, false)} />
          {/each}
        </div>

      {:else if view.id === 'explore'}
        <h1 class="page-title">{tr('Explore')}</h1>
        <div class="explore-links">
          <button type="button" onclick={() => go({ id: 'new-releases' })}><Hi icon={Album02Icon} size={24} /> {tr('New releases')}</button>
          <button type="button" onclick={() => go({ id: 'charts' })}><Hi icon={MusicNote01Icon} size={24} /> {tr('Charts')}</button>
          <button type="button" onclick={() => document.getElementById('moods')?.scrollIntoView({ behavior: 'smooth' })}><Hi icon={Compass01Icon} size={24} /> {tr('Moods & genres')}</button>
        </div>
        {#if loading && !explore}<Skeleton kind="explore" />{/if}
        {#each (explore?.shelves ?? []).filter((s) => s.kind !== 'moods' && !s.title.toLowerCase().includes('mood')) as s}
          <ShelfRow shelf={s} onPlayItems={playSong} onOpen={openItem} onContext={contextItem} onPlayCollection={(it) => playCollection(it, false)} />
        {/each}
        {#if explore?.moods?.length}
          <section class="shelf" id="moods">
            <div class="shelf-head"><h2 class="shelf-title">{tr('Moods & genres')}</h2></div>
            <div class="mood-grid">
              {#each explore.moods as m}
                <button class="mood" style="background:{m.color || '#3a4a5c'}" type="button" onclick={() => openItem(m)}>{m.title}</button>
              {/each}
            </div>
          </section>
        {/if}

      {:else if view.id === 'charts' || view.id === 'new-releases'}
        <h1 class="page-title">{view.id === 'charts' ? tr('Charts') : tr('New releases')}</h1>
        {#if loading && !(view.id === 'charts' ? charts : releases)}<Skeleton kind="home" />{/if}
        {#each (view.id === 'charts' ? charts : releases)?.shelves ?? [] as s}
          <ShelfRow shelf={s} onPlayItems={view.id === 'charts' ? playTracks : playSong} onOpen={openItem} onContext={contextItem} onPlayCollection={(it) => playCollection(it, false)} />
        {/each}

      {:else if view.id === 'search'}
        {#if searchQ}
          <h1 class="page-title search-page-title">{tr('Results for “{q}”', { q: searchQ })}</h1>
        {/if}
        {#if loading && !results}<Skeleton kind="search" />{/if}
        {#if !loading && !results}
          <div class="search-empty">
            <span class="search-empty-ico"><Hi icon={Search01Icon} size={28} /></span>
            <p class="search-empty-title">{tr('Find songs, artists, albums')}</p>
            <p class="search-empty-sub">{tr('Type above, or press / from anywhere.')}</p>
          </div>
        {/if}
        {#if results}
          <div class="tabs">
            {#each [
              ['top', 'Top'],
              ['songs', 'Songs'],
              ['videos', 'Videos'],
              ['albums', 'Albums'],
              ['artists', 'Artists'],
              ['playlists', 'Playlists'],
              ['community', 'Community'],
            ] as [id, label]}
              <button class="tab {searchTab === id ? 'on' : ''}" type="button" onclick={() => (searchTab = id as typeof searchTab)}>{label}</button>
            {/each}
          </div>
          {#if (searchTab === 'top') && results.top}
            {@const top = results.top}
            <!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
            <div
              class="top-card {top.kind === 'artist' ? 'artist' : ''}"
              oncontextmenu={(e) => contextItem(e, top)}
              role="group"
            >
              <button
                class="top-art"
                type="button"
                title={tr('Play')}
                onclick={() => {
                  if (top.kind === 'track' || top.kind === 'video') playOne(itemToTrack(top));
                  else playCollection(top, false);
                }}
              >
                <Cover src={top.cover} size={160} round={top.kind === 'artist'} alt="" />
                <span class="play-ov"><Hi icon={PlayIcon} size={40} /></span>
              </button>
              <div>
                <button class="top-meta" type="button" onclick={() => openItem(top)}>
                  <div class="k">{top.kind}</div>
                  <div class="ttl">{top.title}</div>
                  <div class="sub">{top.subtitle || artistsLine(top.artists)}</div>
                </button>
                <div class="acts">
                  {#if top.kind === 'track' || top.kind === 'video'}
                    <button class="btn" type="button" onclick={() => playOne(itemToTrack(top))}><Hi icon={PlayIcon} size={18} /> {tr('Play')}</button>
                    <button class="btn ghost" type="button" onclick={() => playTopShuffled(top)}><Hi icon={ShuffleIcon} size={18} /> {tr('Shuffle')}</button>
                    <button class="btn ghost" type="button" onclick={() => startRadio(top.id)}><Hi icon={Radio02Icon} size={18} /> {tr('Radio')}</button>
                  {:else}
                    <button class="btn" type="button" onclick={() => playCollection(top, false)}><Hi icon={PlayIcon} size={18} /> {tr('Play')}</button>
                    <button class="btn ghost" type="button" onclick={() => playCollection(top, true)}><Hi icon={ShuffleIcon} size={18} /> {tr('Shuffle')}</button>
                    <button class="btn ghost" type="button" onclick={() => openItem(top)}>{tr('Open')}</button>
                  {/if}
                </div>
              </div>
            </div>
          {/if}
          {#if searchTab === 'top' || searchTab === 'songs'}
            {#if searchTab === 'top'}<h2 class="shelf-title" style="margin-bottom:12px">{tr('Songs')}</h2>{/if}
            <TrackTable
              tracks={results.songs}
              currentId={player.track?.id}
              playing={player.playing}
              onPlay={(t, i) => playSong(results!.songs, i)}
              onArtist={(id, n) => goArtist(id, n)}
              onAlbum={(id) => go({ id: 'album', albumId: id })}
              onContext={(e, t) => contextTrack(e, t)}
            />
          {/if}
          {#if searchTab === 'videos'}
            <TrackTable tracks={results.videos} currentId={player.track?.id} playing={player.playing} showAlbum={false}
              onPlay={(t, i) => playSong(results!.videos, i)}
              onArtist={(id, n) => goArtist(id, n)}
              onAlbum={(id) => go({ id: 'album', albumId: id })}
              onContext={(e, t) => contextTrack(e, t)} />
          {/if}
          {#if searchTab === 'top' || searchTab === 'albums'}
            {#if results.albums.length}
              {#if searchTab === 'top'}<h2 class="shelf-title" style="margin:28px 0 12px">{tr('Albums')}</h2>{/if}
              <div class="row">
                {#each results.albums as a}
                  <div class="card" role="group">
                    <button class="art" type="button" title={tr('Play')} onclick={() => playAlbumId(a.id, a.cover)}>
                      <Cover src={a.cover} size={152} alt="" />
                      <span class="play-ov"><Hi icon={PlayIcon} size={36} /></span>
                    </button>
                    <button class="c-a" type="button" onclick={() => go({ id: 'album', albumId: a.id })}>
                      <div class="title">{a.name}</div>
                      <div class="sub">{a.subtitle || a.album_type || ''}{a.year ? ` · ${a.year}` : ''}</div>
                    </button>
                  </div>
                {/each}
              </div>
            {/if}
          {/if}
          {#if searchTab === 'top' || searchTab === 'artists'}
            {#if results.artists.length}
              {#if searchTab === 'top'}<h2 class="shelf-title" style="margin:28px 0 12px">{tr('Artists')}</h2>{/if}
              <div class="row">
                {#each results.artists as a}
                  <div class="card artist" role="group">
                    <button class="art" type="button" title={tr('Play')} onclick={() => playArtistId(a.id, a.cover)}>
                      <Cover src={a.cover} size={132} round alt="" />
                      <span class="play-ov"><Hi icon={PlayIcon} size={28} /></span>
                    </button>
                    <button class="c-a" type="button" onclick={() => go({ id: 'artist', artistId: a.id })}>
                      <div class="title">{a.name}</div>
                    </button>
                  </div>
                {/each}
              </div>
            {/if}
          {/if}
          {#if searchTab === 'top' || searchTab === 'playlists'}
            {#if results.playlists.length}
              {#if searchTab === 'top'}<h2 class="shelf-title" style="margin:28px 0 12px">{tr('Playlists')}</h2>{/if}
              <div class="row">
                {#each results.playlists as p}
                  <div class="card" role="group">
                    <button class="art" type="button" title={tr('Play')} onclick={() => playPlaylistId(p.id, p.cover, p.covers)}>
                      <PlaylistCover id={p.id} name={p.name} cover={p.cover} covers={p.covers} size={152} alt="" />
                      <span class="play-ov"><Hi icon={PlayIcon} size={36} /></span>
                    </button>
                    <button class="c-a" type="button" onclick={() => go({ id: 'playlist', playlistId: p.id })}>
                      <div class="title">{p.name}</div>
                      <div class="sub">{p.subtitle || ''}</div>
                    </button>
                  </div>
                {/each}
              </div>
            {/if}
          {/if}
          {#if searchTab === 'community'}
            <div class="row">
              {#each results.community as p}
                <div class="card" role="group">
                  <button class="art" type="button" title={tr('Play')} onclick={() => playPlaylistId(p.id, p.cover, p.covers)}>
                    <PlaylistCover id={p.id} name={p.name} cover={p.cover} covers={p.covers} size={152} alt="" />
                    <span class="play-ov"><Hi icon={PlayIcon} size={36} /></span>
                  </button>
                  <button class="c-a" type="button" onclick={() => go({ id: 'playlist', playlistId: p.id })}>
                    <div class="title">{p.name}</div>
                    <div class="sub">{p.subtitle || ''}</div>
                  </button>
                </div>
              {/each}
            </div>
          {/if}
        {/if}

      {:else if view.id === 'library'}
        <div class="lib-head">
          <h1 class="page-title">{tr('Library')} {#if auth.mock}<span class="badge">{tr('Preview')}</span>{/if}</h1>
          {#if auth.signed_in}
            <div class="lib-tools">
              {#if library && (library.liked.length || library.playlists.length || library.albums.length || library.artists.length)}
                <FilterBar
                  bind:value={filterQ}
                  placeholder={tr('Search your library  (Ctrl+F)')}
                  count={`${fLiked.length + fPlaylists.length + fAlbums.length + fArtists.length} results`}
                />
              {/if}
              <IconBtn
                icon={HistoryIcon}
                size={18}
                title={tr('History')}
                onclick={() => go({ id: 'history' })}
              />
              {#if !off.offline}
                <IconBtn
                  icon={Add01Icon}
                  size={18}
                  title={tr('New playlist')}
                  onclick={(e) => {
                    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
                    libAddMenu = { x: r.left, y: r.bottom + 6 };
                  }}
                />
              {/if}
            </div>
          {/if}
        </div>
        {#if !auth.signed_in}
          <div class="lib-guest">
            <img src="/logo.png" width="80" height="80" alt="" />
            <p>{tr('Sign in to see your playlists, likes and albums')}</p>
            <button class="btn" type="button" onclick={() => api.openLogin()}>{tr('Sign in')}</button>
          </div>
          {#if recents.length}
            <h2 class="shelf-title" style="margin:12px 0 12px">{tr('Recently played')}</h2>
            <TrackTable
              tracks={recents}
              currentId={player.track?.id}
              playing={player.playing}
              onPlay={(t, i) => playTracks(recents, i)}
              onArtist={(id, n) => goArtist(id, n)}
              onAlbum={(id) => go({ id: 'album', albumId: id })}
              onContext={(e, t) => contextTrack(e, t)}
            />
          {/if}
          {#if likes.length}
            <h2 class="shelf-title" style="margin:28px 0 12px">{tr('Liked songs')}</h2>
            <TrackTable
              tracks={likes}
              currentId={player.track?.id}
              playing={player.playing}
              onPlay={(t, i) => playTracks(likes, i)}
              onArtist={(id, n) => goArtist(id, n)}
              onAlbum={(id) => go({ id: 'album', albumId: id })}
              onContext={(e, t) => contextTrack(e, t)}
            />
          {/if}
        {:else}
          {#if (libLoading && !library) || (libPartial && !library?.liked?.length)}
            <Skeleton kind="page" />
          {/if}
          {#if filterQ && !fLiked.length && !fPlaylists.length && !fAlbums.length && !fArtists.length && library}
            <div class="no-match">Nothing in your library matches “{filterQ}”</div>
          {/if}
          {#if fPlaylists.length}
            <LibShelf title={tr('Playlists')}>
              {#each fPlaylists as p (p.id)}
                <div class="card" role="group" oncontextmenu={(e) => ctxColl(e, { kind: 'playlist', id: p.id, title: p.name, cover: p.cover })}>
                  <button class="art" type="button" title={tr('Play')} onclick={() => playPlaylistId(p.id, p.cover, p.covers)}>
                    <PlaylistCover id={p.id} name={p.name} cover={p.cover} covers={p.covers} size={152} alt="" />
                    <span class="play-ov"><Hi icon={PlayIcon} size={36} /></span>
                  </button>
                  <button class="c-a" type="button" onclick={() => go({ id: 'playlist', playlistId: p.id })}>
                    <div class="title">{p.name}</div>
                    <div class="sub">{p.track_count ? `${p.track_count}` : ''}</div>
                  </button>
                </div>
              {/each}
            </LibShelf>
          {/if}
          {#if fAlbums.length}
            <LibShelf title={tr('Albums')}>
              {#each fAlbums as a (a.id)}
                <div class="card" role="group" oncontextmenu={(e) => ctxColl(e, { kind: 'album', id: a.id, title: a.name, cover: a.cover, subtitle: a.subtitle })}>
                  <button class="art" type="button" title={tr('Play')} onclick={() => playAlbumId(a.id, a.cover)}>
                    <Cover src={a.cover} size={152} alt="" />
                    <span class="play-ov"><Hi icon={PlayIcon} size={36} /></span>
                  </button>
                  <button class="c-a" type="button" onclick={() => go({ id: 'album', albumId: a.id })}>
                    <div class="title">{a.name}</div>
                    <div class="sub">{a.subtitle || ''}</div>
                  </button>
                </div>
              {/each}
            </LibShelf>
          {/if}
          {#if fArtists.length}
            <LibShelf title={tr('Artists')}>
              {#each fArtists as a (a.id)}
                <div class="card artist" role="group" oncontextmenu={(e) => ctxColl(e, { kind: 'artist', id: a.id, title: a.name, cover: a.cover })}>
                  <button class="art" type="button" title={tr('Play')} onclick={() => playArtistId(a.id, a.cover)}>
                    <Cover src={a.cover} size={132} round alt="" />
                    <span class="play-ov"><Hi icon={PlayIcon} size={28} /></span>
                  </button>
                  <button class="c-a" type="button" onclick={() => go({ id: 'artist', artistId: a.id })}>
                    <div class="title">{a.name}</div>
                  </button>
                </div>
              {/each}
            </LibShelf>
          {/if}
          {#if fLiked.length}
            <div class="liked-h">
              <h2 class="shelf-title" style="margin:0">{tr('Liked')}{filterQ ? ` · ${tr('{a} of {b}', { a: fLiked.length, b: library?.liked.length ?? 0 })}` : ''}</h2>
              {#if !off.offline || sourceInfo('liked')}
                {@const ls = sourceInfo('liked')}
                <button class="btn ghost sm" type="button" onclick={() => toggleLikedDownload()}>
                  {#if !ls}<Hi icon={Download04Icon} size={16} /> {tr('Download')}
                  {:else if ls.done >= ls.total}<Hi icon={CheckmarkCircle02Icon} size={16} /> {tr('Downloaded')}
                  {:else}<Hi icon={Cancel01Icon} size={16} /> Cancel · {ls.done}/{ls.total}{/if}
                </button>
              {/if}
              {#if canExport && (!off.offline || sourceInfo('liked'))}
                <button class="btn ghost sm" type="button" title={exp?.running ? tr('Cancel MP3 export') : tr('Save every song as an MP3 file in your Music folder')}
                  onclick={() => exp?.running ? cancelExport() : exportMp3(library?.liked ?? [], 'Liked songs')}>
                  <Hi icon={exp?.running ? Cancel01Icon : MusicNote01Icon} size={16} /> {exportLabel()}
                </button>
              {/if}
            </div>
            <TrackTable tracks={likedShown} currentId={player.track?.id} playing={player.playing}
              onPlay={(t, i) => playTracks(fLiked, i)}
              onArtist={(id, n) => goArtist(id, n)}
              onAlbum={(id) => go({ id: 'album', albumId: id })}
              onContext={(e, t) => contextTrack(e, t)} />
            {#if fLiked.length > LIKED_PREVIEW}
              <button class="btn ghost more-btn" type="button" onclick={() => (likedAll = !likedAll)}>
                {likedAll ? tr('Show fewer') : tr('Show all {n} songs', { n: fLiked.length })}
              </button>
            {/if}
          {/if}
        {/if}

      {:else if view.id === 'stats'}
        <Stats
          enabled={settings.listening_stats}
          onPlay={(tracks, i) => playTracks(tracks, i)}
          onArtist={(id) => go({ id: 'artist', artistId: id })}
          onAlbum={(id) => go({ id: 'album', albumId: id })}
          onEnable={() => { settings.listening_stats = true; api.setSettings(settings); }}
        />

      {:else if view.id === 'downloads'}
        <h1 class="page-title">{tr('Downloads')}</h1>
        {#if off.status?.sources.length}
          <p class="dl-sub">{dlDone} of {dlTotal} songs on this device · {fmtBytes(off.status?.bytes ?? 0)}</p>
        {/if}
        {#if dlBusy || (off.status?.failed ?? 0) > 0}
          <div class="dl-card">
            <div class="dl-card-top">
              <div class="dl-card-t">
                {#if dlBusy}
                  {off.status?.paused ? 'Paused' : off.offline ? tr('Waiting for a connection') : tr('Downloading')}
                  · {(off.status?.queued ?? 0) + (off.status?.active.length ?? 0)} left
                {:else}
                  {off.status?.failed} couldn't be downloaded
                {/if}
              </div>
              <div class="dl-card-a">
                {#if dlBusy}
                  <button class="btn ghost sm" type="button" onclick={() => api.offlinePause(!off.status?.paused)}>{off.status?.paused ? tr('Resume') : tr('Pause')}</button>
                  <button class="btn ghost sm" type="button" onclick={() => { api.offlineCancel(); toast(tr('Downloads cancelled'), 'info', 2200); }}>{tr('Cancel all')}</button>
                {/if}
                {#if (off.status?.failed ?? 0) > 0}
                  <button class="btn ghost sm" type="button" onclick={() => api.offlineRetry()}>{tr('Retry failed')}</button>
                {/if}
              </div>
            </div>
            {#if off.status?.active.length}
              <div class="dl-now clamp one">{off.status.active.map((a) => a.title).filter(Boolean).join(' · ')}</div>
            {/if}
            <div class="dl-bar"><span style="width:{dlTotal ? Math.round((dlDone / dlTotal) * 100) : 0}%"></span></div>
          </div>
        {/if}
        {#if off.status?.sources.length}
          <h2 class="shelf-title" style="margin:20px 0 12px">{tr('Collections')}</h2>
          <div class="row">
            {#each off.status.sources as src (src.id)}
              <div class="card" role="group" oncontextmenu={(e) => src.kind !== 'liked' && ctxColl(e, { kind: src.kind === 'album' ? 'album' : 'playlist', id: src.id, title: src.name, cover: src.cover })}>
                <button class="art" type="button" title={tr('Play')} onclick={async () => {
                  const c = await api.offlineCollection(src.id);
                  if (c?.tracks.length) playTracks(c.tracks, 0, c.cover);
                }}>
                  {#if src.kind === 'liked'}
                    <PlaylistCover id="LM" name={src.name} cover={null} covers={[]} size={152} alt="" />
                  {:else}
                    <Cover src={src.cover} size={152} alt="" />
                  {/if}
                  <span class="play-ov"><Hi icon={PlayIcon} size={36} /></span>
                  {#if src.done < src.total && !src.failed}
                    <span class="dl-chip">{src.done}/{src.total}</span>
                  {:else if src.done >= src.total}
                    <span class="dl-chip ok"><Hi icon={CheckmarkCircle02Icon} size={14} /></span>
                  {:else}
                    <span class="dl-chip warn">{src.done}/{src.total}</span>
                  {/if}
                </button>
                <div class="c-a">
                  <button class="c-open" type="button" onclick={() => go(src.kind === 'album' ? { id: 'album', albumId: src.id } : src.kind === 'liked' ? { id: 'library' } : { id: 'playlist', playlistId: src.id })}>
                    <div class="title">{src.name}</div>
                    <div class="sub">{src.kind === 'liked' ? 'Liked songs' : src.kind === 'album' ? tr('Album') : tr('Playlist')} · {src.total}</div>
                  </button>
                  {#if src.done < src.total}
                    <button class="dl-rm show" type="button" title={tr('Cancel download')} onclick={() => api.offlineCancel(src.id)}>{tr('Cancel')}</button>
                  {/if}
                  <button class="dl-rm" class:armed={confirmRm === src.id} type="button" title={tr('Remove download')}
                    onclick={() => { if (confirmRm === src.id) { api.offlineRemove(src.id); confirmRm = null; } else { confirmRm = src.id; } }}
                    onblur={() => { if (confirmRm === src.id) confirmRm = null; }}>
                    {#if confirmRm === src.id}Remove?{:else}<Hi icon={Delete02Icon} size={16} />{/if}
                  </button>
                </div>
              </div>
            {/each}
          </div>
        {/if}
        {#if dlTracks.length}
          <div class="liked-h" style="margin:28px 0 12px">
            <h2 class="shelf-title" style="margin:0">{tr('Songs')}</h2>
            {#if canExport}
              <button class="btn ghost sm" type="button" title={exp?.running ? tr('Cancel MP3 export') : tr('Save every song as an MP3 file in your Music folder')}
                onclick={() => exp?.running ? cancelExport() : exportMp3(dlTracks, 'Downloads')}>
                <Hi icon={exp?.running ? Cancel01Icon : MusicNote01Icon} size={16} /> {exportLabel()}
              </button>
              {#if exp?.dir && !exp.running}
                <button class="btn ghost sm" type="button" onclick={() => api.exportReveal(exp?.dir).catch((e) => fail(e, "Couldn't open the folder"))}>
                  {tr('Open MP3 folder')}
                </button>
              {/if}
            {/if}
          </div>
          <div class="lib-filter">
            <FilterBar bind:value={filterQ} placeholder={tr('Search downloads  (Ctrl+F)')} count={`${fDl.length} of ${dlTracks.length}`} />
          </div>
          {#if filterQ && !fDl.length}<div class="no-match">No downloaded songs match “{filterQ}”</div>{/if}
          <TrackTable tracks={fDl} currentId={player.track?.id} playing={player.playing}
            onPlay={(t, i) => playTracks(fDl, i)}
            onArtist={(id, n) => goArtist(id, n)}
            onAlbum={(id) => go({ id: 'album', albumId: id })}
            onContext={(e, t) => contextTrack(e, t)} />
        {:else if !off.status?.sources.length}
          <div class="dl-empty">
            <span class="dl-empty-ico"><Hi icon={Download04Icon} size={34} /></span>
            <h2>{tr('No downloads yet')}</h2>
            <p>{tr('Press the download button on any playlist or album and it will play here without a connection.')}</p>
            <div class="dl-empty-acts">
              {#if auth.signed_in && !off.offline}
                <button class="btn" type="button" onclick={() => go({ id: 'playlist', playlistId: 'LM' })}>
                  <Hi icon={FavouriteIcon} size={18} /> {tr('Open Liked Music')}
                </button>
              {/if}
              <button class="btn ghost" type="button" onclick={() => go({ id: 'library' })}>
                <Hi icon={LibraryIcon} size={18} /> {tr('Browse your library')}
              </button>
            </div>
          </div>
        {/if}

      {:else if view.id === 'history'}
        <h1 class="page-title">{tr('History')}</h1>
        {#if history?.length}
          <div class="lib-filter">
            <FilterBar bind:value={filterQ} placeholder={tr('Search history  (Ctrl+F)')} count={`${fHistory.length} of ${history.length}`} />
          </div>
          <TrackTable tracks={fHistory} currentId={player.track?.id} playing={player.playing}
            onPlay={(t, i) => playTracks(fHistory, i)}
            onArtist={(id, n) => goArtist(id, n)}
            onAlbum={(id) => go({ id: 'album', albumId: id })}
            onContext={(e, t) => contextTrack(e, t)} />
        {/if}

      {:else if view.id === 'artist'}
        {#if loading && !artist}<Skeleton kind="artist" />{/if}
        {#if artist}
        <div class="hero" style="min-height:320px">
          {#if artist.header}
            <Cover src={artist.header} banner width={1240} height={320} class="hero-bg" alt="" />
          {:else if artist.cover}
            <Cover src={artist.cover} width={1240} height={320} class="hero-bg" alt="" />
          {/if}
          <div class="hero-shade"></div>
          <div class="hero-in">
            <div class="cover round"><Cover src={artist.cover} size={200} round alt="" /></div>
            <div class="hero-meta">
              <div class="k">{tr('Artist')}</div>
              <h1>{artist.name}</h1>
              {#if artist.subscribers}
                <div class="sub">{tr('{n} subscribers', { n: fmtCount(artist.subscribers) })}</div>
              {/if}
              <div class="hero-acts">
                <button class="btn" type="button" onclick={() => playTracks(artist!.tracks, 0)}><Hi icon={PlayIcon} size={18} /> {tr('Play')}</button>
                <button class="btn ghost" type="button" onclick={async () => { await playTracks(artist!.tracks, 0); api.setShuffle(true); }}><Hi icon={ShuffleIcon} size={18} /> {tr('Shuffle')}</button>
                {#if artist.radio_id}
                  <button class="btn ghost" type="button" onclick={() => api.artistRadio(artist!.radio_id!)}><Hi icon={Radio02Icon} size={18} /> {tr('Radio')}</button>
                {/if}
                {#if auth.signed_in}
                  <button class="btn ghost {artist.subscribed ? 'on' : ''}" type="button" onclick={async () => { if (needAccount('subscribe')) return; const a0 = artist!; const on = !a0.subscribed; artist = { ...a0, subscribed: on }; try { await api.subscribe(a0.id, on); } catch (e) { if (artist?.id === a0.id) artist = { ...artist!, subscribed: !on }; fail(e, "Couldn't subscribe", 'subscribe'); } }}>
                    {artist.subscribed ? tr('Subscribed') : tr('Subscribe')}
                  </button>
                {/if}
              </div>
            </div>
          </div>
        </div>
        {#if artist.tracks.length}
          <h2 class="shelf-title" style="margin-bottom:12px">{tr('Top songs')}</h2>
          <TrackTable tracks={artist.tracks} currentId={player.track?.id} playing={player.playing} showAlbum={true}
            onPlay={(t, i) => playTracks(artist!.tracks, i)}
            onArtist={(id, n) => goArtist(id, n)}
            onAlbum={(id) => go({ id: 'album', albumId: id })}
            onContext={(e, t) => contextTrack(e, t)} />
        {/if}
        {#if artist.albums.length}
          <h2 class="shelf-title" style="margin:28px 0 12px">{tr('Albums')}</h2>
          <div class="row">
            {#each artist.albums as a}
              <div class="card" role="group" oncontextmenu={(e) => ctxColl(e, { kind: 'album', id: a.id, title: a.name, cover: a.cover, subtitle: a.subtitle })}>
                <button class="art" type="button" title={tr('Play')} onclick={() => playAlbumId(a.id, a.cover)}>
                  <Cover src={a.cover} size={152} alt="" />
                  <span class="play-ov"><Hi icon={PlayIcon} size={36} /></span>
                </button>
                <button class="c-a" type="button" onclick={() => go({ id: 'album', albumId: a.id })}>
                  <div class="title">{a.name}</div>
                  <div class="sub">{a.year || a.album_type || ''}</div>
                </button>
              </div>
            {/each}
          </div>
        {/if}
        {#if artist.singles.length}
          <h2 class="shelf-title" style="margin:28px 0 12px">{tr('Singles')}</h2>
          <div class="row">
            {#each artist.singles as a}
              <div class="card" role="group" oncontextmenu={(e) => ctxColl(e, { kind: 'album', id: a.id, title: a.name, cover: a.cover, subtitle: a.subtitle })}>
                <button class="art" type="button" title={tr('Play')} onclick={() => playAlbumId(a.id, a.cover)}>
                  <Cover src={a.cover} size={152} alt="" />
                  <span class="play-ov"><Hi icon={PlayIcon} size={36} /></span>
                </button>
                <button class="c-a" type="button" onclick={() => go({ id: 'album', albumId: a.id })}>
                  <div class="title">{a.name}</div>
                  <div class="sub">{a.year || a.album_type || ''}</div>
                </button>
              </div>
            {/each}
          </div>
        {/if}
        {#if artist.videos.length}
          <h2 class="shelf-title" style="margin:28px 0 12px">{tr('Videos')}</h2>
          <TrackTable tracks={artist.videos} currentId={player.track?.id} playing={player.playing} showAlbum={false}
            onPlay={(t, i) => playTracks(artist!.videos, i)}
            onArtist={(id, n) => goArtist(id, n)}
            onAlbum={(id) => go({ id: 'album', albumId: id })}
            onContext={(e, t) => contextTrack(e, t)} />
        {/if}
        {#if artist.playlists.length}
          <h2 class="shelf-title" style="margin:28px 0 12px">{tr('Featured')}</h2>
          <div class="row">
            {#each artist.playlists as p}
              <button class="card" type="button" onclick={() => go({ id: 'playlist', playlistId: p.id })} oncontextmenu={(e) => ctxColl(e, { kind: 'playlist', id: p.id, title: p.name, cover: p.cover })}>
                <div class="art"><PlaylistCover id={p.id} name={p.name} cover={p.cover} covers={p.covers} size={152} alt="" /></div>
                <div class="c-a"><div class="title">{p.name}</div></div>
              </button>
            {/each}
          </div>
        {/if}
        {#if artist.similar.length}
          <h2 class="shelf-title" style="margin:28px 0 12px">{tr('Similar artists')}</h2>
          <div class="row">
            {#each artist.similar as a}
              <button class="card artist" type="button" onclick={() => go({ id: 'artist', artistId: a.id })} oncontextmenu={(e) => ctxColl(e, { kind: 'artist', id: a.id, title: a.name, cover: a.cover })}>
                <div class="art"><Cover src={a.cover} size={132} round alt="" /></div>
                <div class="c-a"><div class="title">{a.name}</div></div>
              </button>
            {/each}
          </div>
        {/if}

        {/if}
      {:else if view.id === 'album' || view.id === 'playlist'}
        {#if loading && !collection}<Skeleton kind="album" />{/if}
        {#if collection}
        <div class="hero" style="min-height:260px;background:var(--bg-elev)">
          <div class="hero-shade"></div>
          <div class="hero-in">
            <div class="cover"><Cover src={(collection.kind === 'playlist' && customCover(collection.playlist_id || collection.id)) || collection.cover} size={200} alt="" /></div>
            <div class="hero-meta">
              <div class="k">{collection.album_type || (collection.kind === 'album' ? tr('Album') : tr('Playlist'))}</div>
              {#if colOwned && !off.offline}
                <h1><button class="hero-title-btn" type="button" title={tr('Click to rename')} onclick={() => void openEditPlaylist(collection!.playlist_id || collection!.id, collection!.name, collection!.cover)}>{collection.name}</button></h1>
              {:else}
                <h1>{collection.name}</h1>
              {/if}
              <div class="sub">
                {[
                  collection.author || artistsLine(collection.artists),
                  collection.year,
                  collection.track_count ? tr('{n} songs', { n: collection.track_count }) : '',
                  collection.tracks.length ? totalLength(collection.tracks) : '',
                ].filter((x) => x && String(x).trim()).join(' · ')}
                {#if colOwned && plPrivacy && !off.offline}
                  <button class="vis-badge" type="button" disabled={plPrivacy.busy} title={tr('Who can see this playlist')}
                    onclick={(e) => { const r = (e.currentTarget as HTMLElement).getBoundingClientRect(); visMenu = { x: r.left, y: r.bottom + 6 }; }}>
                    <Hi icon={visIcon(plPrivacy.value)} size={14} /> {tr(VIS_LABEL[plPrivacy.value])}
                  </button>
                {/if}
              </div>
              {#if collection.kind === 'playlist' && collection.description}
                <p class="hero-desc" title={collection.description}>{collection.description}</p>
              {/if}
              <div class="hero-acts">
                <button class="btn" type="button" onclick={() => playTracks(collection!.tracks, 0, collection!.cover)}><Hi icon={PlayIcon} size={18} /> {tr('Play')}</button>
                <button class="btn ghost" type="button" onclick={async () => { await playTracks(collection!.tracks, 0, collection!.cover); api.setShuffle(true); }}><Hi icon={ShuffleIcon} size={18} /> {tr('Shuffle')}</button>
                {#if auth.signed_in && !off.offline && !colOwned && !isAccountList(collection.playlist_id || collection.id)}
                  <button class="btn ghost icon {collection.saved ? 'on' : ''}" type="button"
                    title={collection.saved ? tr('Remove from library') : tr('Save to library')} aria-label={collection.saved ? tr('Remove from library') : tr('Save to library')}
                    onclick={toggleSaveCollection}>
                    <Hi icon={collection.saved ? PlayListSavedIcon : Bookmark02Icon} size={19} />
                  </button>
                {/if}
                {#if colSourceId && (!off.offline || colSrc)}
                  {#if colSrc && colSrc.done < colSrc.total}
                    <button class="btn ghost sm-pill" type="button" title={tr('Cancel download')} onclick={() => toggleDownload()}>
                      <Hi icon={Cancel01Icon} size={16} /> {colSrc.done}/{colSrc.total}
                    </button>
                  {:else}
                    <button class="btn ghost icon {colSrc ? 'on' : ''}" type="button"
                      title={colSrc ? tr('Remove download') : tr('Download for offline listening')} aria-label={colSrc ? tr('Remove download') : tr('Download')}
                      onclick={() => toggleDownload()}>
                      <Hi icon={colSrc ? CheckmarkCircle02Icon : Download04Icon} size={19} />
                    </button>
                  {/if}
                {/if}
                {#if colOwned && !off.offline}
                  <button class="btn ghost icon" type="button" title={tr('Edit playlist')} aria-label={tr('Edit playlist')}
                    onclick={() => void openEditPlaylist(collection!.playlist_id || collection!.id, collection!.name, collection!.cover)}>
                    <Hi icon={PencilEdit01Icon} size={19} />
                  </button>
                {/if}
                {#if canExport && exp?.running}
                  <button class="btn ghost sm-pill" type="button" title={tr('Cancel MP3 export')} onclick={() => cancelExport()}>
                    <Hi icon={Cancel01Icon} size={16} /> {exportLabel()}
                  </button>
                {/if}
                <button class="btn ghost icon" type="button" title={tr('More')} aria-label={tr('More')} aria-haspopup="menu"
                  onclick={(e) => { const r = (e.currentTarget as HTMLElement).getBoundingClientRect(); heroMenu = { x: r.left, y: r.bottom + 6 }; }}>
                  <Hi icon={MoreHorizontalIcon} size={19} />
                </button>
              </div>
            </div>
          </div>
        </div>
        {#if !collection.tracks.length}
          <div class="no-match">{off.offline ? tr('Nothing from this is downloaded yet.') : tr('This playlist has no songs yet (YouTube Music reports it as empty).')}</div>
        {/if}
        {#if collection.tracks.length > 6}
          <div class="lib-filter">
            <FilterBar bind:value={filterQ} placeholder="Find in this {collection.kind === 'album' ? 'album' : 'playlist'}  (Ctrl+F)" count={`${fCollection.length} of ${collection.tracks.length}`} />
          </div>
        {/if}
        {#if filterQ && !fCollection.length}
          <div class="no-match">No songs match “{filterQ}”</div>
        {/if}
        <TrackTable tracks={fCollection} currentId={player.track?.id} playing={player.playing} showAlbum={collection.kind === 'playlist'} fallbackCover={collection.cover}
          sortable sortId={collection.id}
          onPlay={(t, i, list) => playTracks(list, i, collection!.cover)}
          onArtist={(id, n) => goArtist(id, n)}
          onAlbum={(id) => go({ id: 'album', albumId: id })}
          onContext={(e, t) => contextTrack(e, t)} />
        {#if collection.related.length}
          <h2 class="shelf-title" style="margin:28px 0 12px">{tr('Related')}</h2>
          <div class="row">
            {#each collection.related as p}
              <button class="card" type="button" onclick={() => go({ id: collection!.kind === 'album' ? 'album' : 'playlist', albumId: p.id, playlistId: p.id } as View)} oncontextmenu={(e) => ctxColl(e, { kind: collection!.kind === 'album' ? 'album' : 'playlist', id: p.id, title: p.name, cover: p.cover })}>
                <div class="art"><Cover src={p.cover} size={152} alt="" /></div>
                <div class="c-a"><div class="title">{p.name}</div></div>
              </button>
            {/each}
          </div>
        {/if}

        {/if}
      {:else if view.id === 'genre'}
        {#if loading && !genre}<Skeleton kind="page" />{/if}
        <h1 class="page-title">{genre?.name || (view as { title?: string }).title || ''}</h1>
        {#each genre?.sections ?? [] as s}
          <ShelfRow shelf={s} onPlayItems={playSong} onOpen={openItem} onContext={contextItem} onPlayCollection={(it) => playCollection(it, false)} />
        {/each}

      {:else if view.id === 'settings'}
        <div class="set-wrap">
        <div class="set" bind:this={setEl}>
          <div class="set-head">
            <h1 class="page-title">{tr('Settings')}</h1>
            <div class="set-search">
              <Hi icon={Search01Icon} size={18} />
              <input type="search" placeholder={tr('Search settings')} aria-label={tr('Search settings')} bind:value={setQuery} />
              {#if setQuery}
                <button type="button" class="set-clear" aria-label={tr('Clear search')} onclick={() => (setQuery = '')}>×</button>
              {/if}
            </div>
            {#if setEmpty}
              <p class="set-none">No settings match “{setQuery}”.</p>
            {/if}
          </div>
          <nav class="set-nav" aria-label={tr('Settings sections')}>
            {#each SET_SECS as [sid, sl]}
              <button type="button" class="set-chip" class:on={setSec === sid} aria-current={setSec === sid ? 'true' : undefined} onclick={() => jumpSetSec(sid)}>{tr(sl)}</button>
            {/each}
          </nav>
          <div class="set-body">
          <section class="set-sec" id="set-general">
            <div class="set-h"><h2>{tr('General')}</h2><p>{tr('Language, region and sound quality')}</p></div>
            <div class="set-card">
          <div class="set-row">
            <span class="lb"><Hi icon={LanguageCircleIcon} size={20} /> {tr('Interface language')}
              <span class="set-meta">{tr('Menus and buttons in Tarn (song info stays in the YouTube Music language)')}</span>
            </span>
            <Dropdown value={settings.ui_language || 'system'} options={localeOptions()} onchange={(v) => { settings.ui_language = v; api.setSettings(settings); setLocale(v); }} />
          </div>
          <div class="set-row">
            <span class="lb"><Hi icon={LanguageCircleIcon} size={20} /> {tr('Content language')}</span>
            <Dropdown bind:value={settings.language} options={[
              { value: 'en', label: 'English' },
              { value: 'ro', label: 'Română' },
              { value: 'de', label: 'Deutsch' },
              { value: 'fr', label: 'Français' },
              { value: 'es', label: 'Español' },
              { value: 'pt', label: 'Português' },
              { value: 'it', label: 'Italiano' },
              { value: 'ja', label: '日本語' },
              { value: 'ko', label: '한국어' },
              { value: 'zh-CN', label: '中文' },
            ]} onchange={() => api.setSettings(settings)} />
          </div>
          <div class="set-row">
            <span class="lb"><Hi icon={Globe02Icon} size={20} /> {tr('Region')}</span>
            <Dropdown bind:value={settings.region} options={['US','RO','GB','DE','FR','ES','IT','CA','AU','BR','JP','KR','IN','MX','NL','SE','PL'].map((r) => ({ value: r, label: r }))} onchange={() => { api.setSettings(settings); home = null; if (view.id === 'home') loadHome(); }} />
          </div>
          <div class="set-row">
            <span class="lb"><Hi icon={MusicNote01Icon} size={20} /> {tr('Audio quality')}</span>
            <Dropdown bind:value={settings.quality} options={[
              { value: 'high', label: tr('High') },
              { value: 'medium', label: tr('Medium') },
              { value: 'low', label: tr('Low') },
            ]} onchange={() => api.setSettings(settings)} />
          </div>
          <div class="set-row">
            <span class="lb"><Hi icon={PaintBoardIcon} size={20} /> {tr('Theme')}</span>
            <Dropdown value={settings.theme ?? 'dark'} options={[
              { value: 'dark', label: tr('Dark') },
              { value: 'light', label: tr('Light') },
              { value: 'oled', label: tr('OLED black') },
              { value: 'system', label: tr('Match system') },
            ]} onchange={(v) => { settings.theme = v as Theme; api.setSettings(settings); }} />
          </div>
          {#if !isPhone}
            <div class="set-row">
              <span class="lb"><Hi icon={PaintBoardIcon} size={20} /> {tr('Transparency')}
                <span class="set-meta">{tr('Frosted glass strength. 0 = off. Works best on Windows 11')}</span>
              </span>
              <div class="set-ctl glass-ctl">
                <Slider
                  value={Number(settings.transparency) || 0}
                  max={100}
                  live
                  showTip
                  format={(v) => `${Math.round(v)}%`}
                  oninput={(v) => { settings.transparency = Math.round(v); void applyTransparency(settings.transparency); }}
                  onchange={(v) => { settings.transparency = Math.round(v); api.setSettings(settings); void applyTransparency(settings.transparency); }}
                />
                <span class="glass-pct">{Math.round(Number(settings.transparency) || 0)}%</span>
              </div>
            </div>
            <div class="set-row">
              <span class="lb"><Hi icon={PaintBoardIcon} size={20} /> {tr('Floating UI')}
                <span class="set-meta">{tr('Inset sidebar, player and title bar with rounded corners')}</span>
              </span>
              <Toggle
                checked={!!settings.floating_ui}
                label={tr('Floating UI')}
                onchange={(v) => { settings.floating_ui = v; api.setSettings(settings); applyFloating(v); }}
              />
            </div>
          {/if}
          <div class="set-row">
            <span class="lb"><Hi icon={PaintBoardIcon} size={20} /> {tr('Accent colour')}
              <span class="set-meta">{settings.accent_color ? tr('Fixed colour') : tr('From the cover of the song playing')}</span>
            </span>
            <div class="accent-pick" role="radiogroup" aria-label={tr('Accent colour')}>
              <button class="acc-sw auto" class:on={!settings.accent_color} title={tr('From cover art')} aria-label={tr('From cover art')}
                onclick={() => { settings.accent_color = null; api.setSettings(settings); }}></button>
              {#each ACCENTS as c (c)}
                <button class="acc-sw" class:on={settings.accent_color === c} style:background={c} title={c} aria-label={c}
                  onclick={() => { settings.accent_color = c; api.setSettings(settings); }}></button>
              {/each}
              <label class="acc-sw custom" class:on={!!settings.accent_color && !ACCENTS.includes(settings.accent_color)} title={tr('Custom colour')}
                style:background={settings.accent_color && !ACCENTS.includes(settings.accent_color) ? settings.accent_color : null}>
                <input type="color" value={settings.accent_color ?? '#e0a45a'}
                  onchange={(e) => { settings.accent_color = (e.currentTarget as HTMLInputElement).value; api.setSettings(settings); }} />
              </label>
            </div>
          </div>
          <div class="set-row">
            <span class="lb"><Hi icon={UserCircle02Icon} size={20} /> {tr('Account in the title bar')}
              <span class="set-meta">{tr('Experimental: show your avatar at the top right, like YouTube Music')}</span>
            </span>
            <Toggle checked={acctTop} label={tr('Account in the title bar')} onchange={(v) => setAcctTop(v)} />
          </div>
          <div class="set-row">
            <span class="lb"><Hi icon={Notification01Icon} size={20} /> {tr('Notifications')}</span>
            <Toggle bind:checked={settings.notifications} label={tr('Notifications')} onchange={() => api.setSettings(settings)} />
          </div>
            </div>
          </section>
          <section class="set-sec" id="set-playback">
            <div class="set-h"><h2>{tr('Playback')}</h2><p>{tr('What happens when songs start and end')}</p></div>
            <div class="set-card">
          <div class="set-row">
            <span class="lb"><Hi icon={Radio02Icon} size={20} /> {tr('Autoplay')}
              <span class="set-meta">{tr('Continue with similar music when the queue ends')}</span>
            </span>
            <Toggle bind:checked={settings.autoplay} label={tr('Autoplay')} onchange={() => api.setSettings(settings)} />
          </div>
          <div class="set-row">
            <span class="lb"><Hi icon={Forward01Icon} size={20} /> {tr('Skip non-music sections')}
              <span class="set-meta">{tr('Jump over skits, talking and credits using SponsorBlock community data')}</span>
            </span>
            <Toggle checked={settings.sponsorblock ?? false} label={tr('Skip non-music sections')} onchange={(v) => { settings.sponsorblock = v; api.setSettings(settings); }} />
          </div>
          <div class="set-row">
            <span class="lb"><Hi icon={PlayIcon} size={20} /> {tr('Resume on start')}
              <span class="set-meta">{tr('Start playing the last session when Tarn opens')}</span>
            </span>
            <Toggle bind:checked={settings.resume_on_start} label={tr('Resume on start')} onchange={() => api.setSettings(settings)} />
          </div>
          <div class="set-row">
            <span class="lb"><Hi icon={AudioWave01Icon} size={20} /> {tr('Waveform seek bar')}
              <span class="set-meta">{tr('Show the shape of the song in the seek bar (analysed once on this device)')}</span>
            </span>
            <Toggle checked={!!settings.seek_waveform} label={tr('Waveform seek bar')} onchange={(v) => { settings.seek_waveform = v; api.setSettings(settings); }} />
          </div>
            </div>
          </section>
          <section class="set-sec" id="set-transitions">
            <div class="set-h"><h2>{tr('Transitions')}</h2><p>{tr('Crossfade, tempo matching and Auto-DJ')}</p></div>
            <div class="set-card">
          <div class="set-row">
            <span class="lb"><Hi icon={AutoMixIcon} size={20} /> {tr('AutoMix')}
              <span class="set-meta">{tr('Blends songs like a DJ: picks the moment (outro, bar lines) and length for every song, matches tempo without changing the key, lines up the beats and swaps the bass. Overrides the crossfade settings below while on')}</span>
            </span>
            <Toggle checked={!!settings.automix} label={tr('AutoMix')} onchange={(v) => { settings.automix = v; api.setSettings(settings); }} />
          </div>
          {#if settings.automix}
          <div class="set-row">
            <span class="lb">{tr('AutoMix style')}
              <span class="set-meta">{settings.automix_mode === 'dj'
                ? tr("Like a club DJ: picks a move for every song. Builds up and drops straight into the next song's hook, blends on the beat with a bass swap, or echoes out right on the phrase")
                : tr('Smooth blends timed to every song')}</span>
            </span>
            <Dropdown value={settings.automix_mode ?? 'normal'} options={[
              { value: 'normal', label: tr('Normal') },
              { value: 'dj', label: tr('DJ') },
            ]} onchange={(v) => { settings.automix_mode = v as 'normal' | 'dj'; api.setSettings(settings); }} />
          </div>
          {/if}
          <div class="set-row">
            <span class="lb"><Hi icon={MusicNote01Icon} size={20} /> {tr('Crossfade')}</span>
            <Toggle bind:checked={settings.crossfade} label={tr('Crossfade')} onchange={() => api.setSettings(settings)} />
          </div>
          {#if settings.crossfade}
          <div class="set-row">
            <span class="lb">{tr('Crossfade duration')}
              <span class="set-meta">{settings.crossfade_seconds.toFixed(1)}s</span>
            </span>
            <div class="set-ctl">
              <Slider
                value={settings.crossfade_seconds}
                max={20}
                live={true}
                showTip={true}
                format={(v) => `${v.toFixed(1)}s`}
                oninput={(v) => { settings.crossfade_seconds = Math.round(v * 10) / 10; }}
                onchange={(v) => { settings.crossfade_seconds = Math.round(v * 10) / 10; api.setSettings(settings); }}
              />
            </div>
          </div>
          <div class="set-row">
            <span class="lb">{tr('Fade-out curve')}
              <span class="set-meta">{tr('How the ending track fades away')}</span>
            </span>
            <Dropdown bind:value={settings.crossfade_curve_out} options={XF_CURVES} onchange={() => api.setSettings(settings)} />
          </div>
          <div class="set-row">
            <span class="lb">{tr('Fade-in curve')}
              <span class="set-meta">{tr('How the next track comes in')}</span>
            </span>
            <Dropdown bind:value={settings.crossfade_curve_in} options={XF_CURVES} onchange={() => api.setSettings(settings)} />
          </div>
          <div class="set-row">
            <span class="lb">{tr('Fade-out length')}
              <span class="set-meta">{Math.round(settings.crossfade_out_len)}% of the crossfade, at the end</span>
            </span>
            <div class="set-ctl">
              <Slider
                value={settings.crossfade_out_len - 10}
                max={90}
                live={true}
                showTip={true}
                format={(v) => `${Math.round(v + 10)}%`}
                oninput={(v) => { settings.crossfade_out_len = Math.round(v + 10); }}
                onchange={(v) => { settings.crossfade_out_len = Math.round(v + 10); api.setSettings(settings); }}
              />
            </div>
          </div>
          <div class="set-row">
            <span class="lb">{tr('Fade-in length')}
              <span class="set-meta">{Math.round(settings.crossfade_in_len)}% of the crossfade, from the start</span>
            </span>
            <div class="set-ctl">
              <Slider
                value={settings.crossfade_in_len - 10}
                max={90}
                live={true}
                showTip={true}
                format={(v) => `${Math.round(v + 10)}%`}
                oninput={(v) => { settings.crossfade_in_len = Math.round(v + 10); }}
                onchange={(v) => { settings.crossfade_in_len = Math.round(v + 10); api.setSettings(settings); }}
              />
            </div>
          </div>
          <div class="set-row">
            <span class="lb">{tr('Filter sweep')}
              <span class="set-meta">{tr('DJ-style EQ movement during the blend')}</span>
            </span>
            <Dropdown bind:value={settings.crossfade_filter} options={[
              { value: 'off', label: tr('Off') },
              { value: 'lowpass', label: tr('Low-pass out') },
              { value: 'highpass', label: tr('High-pass in') },
              { value: 'sweep', label: tr('Bass swap (both)') },
            ]} onchange={() => api.setSettings(settings)} />
          </div>
          <div class="set-row">
            <span class="lb">{tr('Smart start')}
              <span class="set-meta">{tr('Skip silence at the end and start of tracks')}</span>
            </span>
            <Toggle bind:checked={settings.crossfade_smart} label={tr('Smart start')} onchange={() => api.setSettings(settings)} />
          </div>
          <div class="set-row">
            <span class="lb">{tr('Also on skip')}
              <span class="set-meta">{tr('Same fade when you skip or pick another song')}</span>
            </span>
            <Toggle
              bind:checked={settings.crossfade_manual}
              label={tr('Also on skip')}
              disabled={!settings.crossfade}
              onchange={() => api.setSettings(settings)}
            />
          </div>
          <div class="set-row">
            <span class="lb">{tr('Album continuity')}
              <span class="set-meta">{tr('No crossfade between tracks on the same album')}</span>
            </span>
            <Toggle bind:checked={settings.album_continuity} label={tr('Album continuity')} onchange={() => api.setSettings(settings)} />
          </div>
          <div class="set-row">
            <span class="lb">{tr('BPM matching')}
              <span class="set-meta">{tr('Detect tempo and match the next track to the current one')}</span>
            </span>
            <Toggle bind:checked={settings.bpm_match} label={tr('BPM matching')} onchange={() => api.setSettings(settings)} />
          </div>
          {#if settings.bpm_match}
            <div class="set-row">
              <span class="lb">{tr('Max tempo change')}
                <span class="set-meta">±{settings.bpm_max_change.toFixed(1)}%. Larger gaps blend without matching</span>
              </span>
              <div class="set-ctl">
                <Slider
                  value={settings.bpm_max_change}
                  max={16}
                  live={true}
                  showTip={true}
                  format={(v) => `±${Math.max(0.5, v).toFixed(1)}%`}
                  oninput={(v) => { settings.bpm_max_change = Math.max(0.5, Math.round(v * 2) / 2); }}
                  onchange={(v) => { settings.bpm_max_change = Math.max(0.5, Math.round(v * 2) / 2); api.setSettings(settings); }}
                />
              </div>
            </div>
            <div class="set-row">
              <span class="lb">{tr('Beat-aligned start')}
                <span class="set-meta">{tr('Start the blend on a beat so kicks line up')}</span>
              </span>
              <Toggle bind:checked={settings.bpm_beat_align} label={tr('Beat-aligned start')} onchange={() => api.setSettings(settings)} />
            </div>
            <div class="set-row">
              <span class="lb">{tr('Keep pitch')}
                <span class="set-meta">{tr('Time-stretch instead of speeding up, so vocals don\'t change key')}</span>
              </span>
              <Toggle bind:checked={settings.bpm_keylock} label={tr('Keep pitch')} onchange={() => api.setSettings(settings)} />
            </div>
            <div class="set-row">
              <span class="lb">{tr('Tempo return')}
                <span class="set-meta">{tr("Glide back to the track's own tempo over {s}s", { s: settings.bpm_return_seconds.toFixed(0) })}</span>
              </span>
              <div class="set-ctl">
                <Slider
                  value={settings.bpm_return_seconds}
                  max={30}
                  live={true}
                  showTip={true}
                  format={(v) => `${Math.max(1, Math.round(v))}s`}
                  oninput={(v) => { settings.bpm_return_seconds = Math.max(1, Math.round(v)); }}
                  onchange={(v) => { settings.bpm_return_seconds = Math.max(1, Math.round(v)); api.setSettings(settings); }}
                />
              </div>
            </div>
          {/if}
          <div class="set-row">
            <span class="lb">{tr('Crossfade defaults')}
              <span class="set-meta">{tr('Restore every crossfade option above')}</span>
            </span>
            <button class="btn ghost" type="button" onclick={resetCrossfade}>{tr('Reset')}</button>
          </div>
          {/if}
          <div class="set-row">
            <span class="lb">{tr('Auto-DJ')}
              <span class="set-meta">{player.shuffle ? tr('Reorder upcoming songs by tempo so transitions flow (paused while shuffle is on). Works best with BPM matching') : tr('Reorder upcoming songs by tempo so transitions flow. Works best with BPM matching')}</span>
            </span>
            <Toggle bind:checked={settings.auto_dj} label={tr('Auto-DJ')} onchange={() => { api.setSettings(settings); void refreshAnalysisCount(); }} />
          </div>
          {#if settings.auto_dj}
            <div class="set-row">
              <span class="lb">Harmonic mixing
                <span class="set-meta">Also detect each song's key and prefer ones that blend in key (Camelot wheel)</span>
              </span>
              <Toggle checked={!!settings.harmonic_mix} label="Harmonic mixing" onchange={(v) => { settings.harmonic_mix = v; api.setSettings(settings); }} />
            </div>
          {/if}
          {#if settings.normalize || settings.bpm_match || settings.auto_dj}
            <div class="set-row">
              <span class="lb">{tr('Track analysis')}
                <span class="set-meta">{analysisCount === 1 ? tr('Loudness and tempo saved for 1 track') : tr('Loudness and tempo saved for {n} tracks', { n: analysisCount })}</span>
              </span>
              <button class="btn ghost" type="button" onclick={clearAnalysis} disabled={analysisCount === 0}>{tr('Clear')}</button>
            </div>
          {/if}
            </div>
          </section>
          <section class="set-sec" id="set-sound">
            <div class="set-h"><h2>{tr('Sound')}</h2><p>{tr('Loudness and equalizer')}</p></div>
            <div class="set-card">
          {#if !isPhone}
            <div class="set-row">
              <span class="lb">Output device
                <span class="set-meta">{outputs.current ? `Playing through ${outputs.current}` : (outputs.default ? `Following system default · ${outputs.default}` : 'Following system default')}</span>
              </span>
              <Dropdown value={settings.output_device ?? ''} options={[
                { value: '', label: 'System default' },
                ...[...new Set([...outputs.devices, ...(settings.output_device ? [settings.output_device] : [])])].map((d) => ({ value: d, label: outputs.devices.includes(d) ? d : `${d} (not connected)` })),
              ]} onchange={(v) => { settings.output_device = v || null; api.setSettings(settings); setTimeout(refreshOutputs, 600); }} />
            </div>
            <div class="set-row">
              <span class="lb">Switch automatically
                <span class="set-meta">Move to headphones or Bluetooth when they connect, and back when they come back</span>
              </span>
              <Toggle checked={!!settings.output_auto_switch} label="Switch output automatically" onchange={(v) => { settings.output_auto_switch = v; api.setSettings(settings); }} />
            </div>
          {/if}
          <div class="set-row">
            <span class="lb">{tr('Volume normalization')}
              <span class="set-meta">{tr('Measure each track and play them all at about the same loudness')}</span>
            </span>
            <Toggle bind:checked={settings.normalize} label={tr('Volume normalization')} onchange={() => { api.setSettings(settings); void refreshAnalysisCount(); }} />
          </div>
          {#if settings.normalize}
            <div class="set-row">
              <span class="lb">{tr('Target loudness')}
                <span class="set-meta">{settings.normalize_target} LUFS. Lower is quieter with more headroom</span>
              </span>
              <div class="set-ctl">
                <Slider
                  value={settings.normalize_target + 23}
                  max={15}
                  live={true}
                  showTip={true}
                  format={(v) => `${Math.round(v - 23)} LUFS`}
                  oninput={(v) => { settings.normalize_target = Math.round(v - 23); }}
                  onchange={(v) => { settings.normalize_target = Math.round(v - 23); api.setSettings(settings); }}
                />
              </div>
            </div>
          {/if}
          <div class="set-row">
            <span class="lb">Speed & effects
              <span class="set-meta">Nightcore, slowed + reverb, or your own mix</span>
            </span>
            <Dropdown value={fxPreset} options={[
              { value: 'normal', label: 'Normal' },
              { value: 'nightcore', label: 'Nightcore' },
              { value: 'slowed', label: 'Slowed + reverb' },
              { value: 'custom', label: 'Custom' },
            ]} onchange={(v) => applyFxPreset(v)} />
          </div>
          {#if fxPreset !== 'normal'}
            <div class="set-row">
              <span class="lb">Speed
                <span class="set-meta">{fmtSpeed(settings.speed ?? 1)}</span>
              </span>
              <div class="set-ctl">
                <Slider
                  value={Math.round(((settings.speed ?? 1) - 0.5) * 100)}
                  max={150}
                  live={true}
                  showTip={true}
                  step={5}
                  format={(v) => fmtSpeed(0.5 + Math.round(v) / 100)}
                  oninput={(v) => { settings.speed = 0.5 + Math.round(v) / 100; api.setSettings(settings); }}
                  onchange={(v) => { settings.speed = 0.5 + Math.round(v) / 100; api.setSettings(settings); }}
                />
              </div>
            </div>
            <div class="set-row">
              <span class="lb">Keep pitch
                <span class="set-meta">Off: pitch follows the speed, like a record (nightcore / slowed)</span>
              </span>
              <Toggle checked={!!settings.speed_keep_pitch} label="Keep pitch" onchange={(v) => { settings.speed_keep_pitch = v; api.setSettings(settings); }} />
            </div>
            <div class="set-row">
              <span class="lb">Reverb
                <span class="set-meta">{Math.round((settings.reverb ?? 0) * 100)}%</span>
              </span>
              <div class="set-ctl">
                <Slider
                  value={Math.round((settings.reverb ?? 0) * 100)}
                  max={100}
                  live={true}
                  showTip={true}
                  format={(v) => `${Math.round(v)}%`}
                  oninput={(v) => { settings.reverb = Math.round(v) / 100; api.setSettings(settings); }}
                  onchange={(v) => { settings.reverb = Math.round(v) / 100; api.setSettings(settings); }}
                />
              </div>
            </div>
          {/if}
          <div class="set-row">
            <span class="lb"><Hi icon={Mic01Icon} size={20} /> {tr('Karaoke')}
              <span class="set-meta">{tr('Adds a microphone button to the player that turns the singer down')}. {tr('Works best on studio recordings. Backing vocals and echo can stay')}</span>
            </span>
            <Toggle checked={!!settings.karaoke_show} label={tr('Karaoke')} onchange={(v) => { settings.karaoke_show = v; if (!v) settings.karaoke = false; api.setSettings(settings); }} />
          </div>
          {#if settings.karaoke_show}
            <div class="set-row">
              <span class="lb">{tr('Voice')}
                <span class="set-meta">{(settings.karaoke_voice ?? 0) < 0.01 ? tr('Gone') : tr('{n}% left', { n: Math.round((settings.karaoke_voice ?? 0) * 100) })}</span>
              </span>
              <div class="set-ctl">
                <Slider
                  value={Math.round((settings.karaoke_voice ?? 0) * 100)}
                  max={100}
                  live={true}
                  showTip={true}
                  format={(v) => `${Math.round(v)}%`}
                  oninput={(v) => { settings.karaoke_voice = Math.round(v) / 100; api.setSettings(settings); }}
                  onchange={(v) => { settings.karaoke_voice = Math.round(v) / 100; api.setSettings(settings); }}
                />
              </div>
            </div>
          {/if}
          <div class="set-row set-eq">
            <div class="set-eq-head">
              <span class="lb"><Hi icon={SlidersHorizontalIcon} size={20} /> {tr('Equalizer')}
                <span class="set-meta">{tr('Five bands, −12 to +12 dB')}</span>
              </span>
              <Toggle bind:checked={settings.eq_enabled} label={tr('Equalizer')} onchange={() => api.setSettings(settings)} />
            </div>
            <div class="eq-presets" role="listbox" aria-label={tr('Equalizer presets')}>
              {#each EQ_PRESETS as p}
                <button
                  class="eq-preset"
                  class:on={eqPresetId === p.id}
                  type="button"
                  role="option"
                  aria-selected={eqPresetId === p.id}
                  onclick={() => applyEqPreset(p.bands)}
                >{p.label}</button>
              {/each}
            </div>
            <div class="eq-bands" class:off={!settings.eq_enabled}>
              {#each settings.eq_bands as gain, i}
                <div class="eq-band">
                  <span class="eq-gain">{gain > 0 ? '+' : ''}{gain.toFixed(1)}</span>
                  <div class="eq-sl">
                    <Slider
                      value={gain + 12}
                      max={24}
                      step={0.5}
                      live
                      showTip
                      format={(v) => `${(v - 12) > 0 ? '+' : ''}${(v - 12).toFixed(1)} dB`}
                      oninput={(v) => {
                        const bands = [...settings.eq_bands] as EqBands;
                        bands[i] = Math.round((v - 12) * 10) / 10;
                        settings.eq_bands = bands;
                      }}
                      onchange={(v) => setEqBand(i, v - 12)}
                    />
                  </div>
                  <span class="eq-hz">{EQ_LABELS[i]}</span>
                </div>
              {/each}
            </div>
          </div>
            </div>
          </section>
          <section class="set-sec" id="set-lyrics">
            <div class="set-h"><h2>{tr('Lyrics & visuals')}</h2><p>{tr('Synced lyrics and the fullscreen player')}</p></div>
            <div class="set-card">
              <div class="set-row">
                <span class="lb">{tr('Letter-by-letter fill')}
                  <span class="set-meta">{tr('Shows where in the line the singer is')}</span>
                </span>
                <Toggle bind:checked={settings.lyrics_karaoke} label={tr('Letter-by-letter fill')} onchange={() => api.setSettings(settings)} />
              </div>
              <div class="set-row">
                <span class="lb">{tr('Synced lyrics from LRCLIB')}
                  <span class="set-meta">{tr('When YouTube Music has no timed lyrics, look the song up on lrclib.net')}</span>
                </span>
                <Toggle checked={settings.lyrics_lrclib !== false} label={tr('Synced lyrics from LRCLIB')} onchange={(v) => { settings.lyrics_lrclib = v; api.setSettings(settings); }} />
              </div>
              <div class="set-row">
                <span class="lb">{tr('Translate lyrics')}
                  <span class="set-meta">{tr('Shows a translation under each line. Sends the lyrics of songs you open to Google Translate')}</span>
                </span>
                <Toggle checked={!!settings.lyrics_translate} label={tr('Translate lyrics')} onchange={(v) => { settings.lyrics_translate = v; api.setSettings(settings); }} />
              </div>
              {#if settings.lyrics_translate}
                <div class="set-row">
                  <span class="lb">{tr('Translate to')}</span>
                  <Dropdown value={settings.lyrics_translate_to ?? ''} options={LY_LANGS} onchange={(v) => { settings.lyrics_translate_to = v; api.setSettings(settings); }} />
                </div>
              {/if}
              <div class="set-row">
                <span class="lb">{tr('Show how it reads')}
                  <span class="set-meta">{tr('Korean, Japanese and other scripts in Latin letters under each line. Also uses Google Translate')}</span>
                </span>
                <Toggle checked={!!settings.lyrics_romanize} label={tr('Show how it reads')} onchange={(v) => { settings.lyrics_romanize = v; api.setSettings(settings); }} />
              </div>
              <div class="set-row">
                <span class="lb">{tr('Glow')}
                  <span class="set-meta">{tr('Soft light on the letters being sung')}</span>
                </span>
                <Toggle bind:checked={settings.lyrics_glow} label={tr('Glow')} onchange={() => api.setSettings(settings)} />
              </div>
              <div class="set-row">
                <span class="lb">{tr('Blur distant lines')}
                  <span class="set-meta">{tr('Fullscreen only: lines fade out of focus the further they are')}</span>
                </span>
                <Toggle bind:checked={settings.lyrics_blur} label={tr('Blur distant lines')} onchange={() => api.setSettings(settings)} />
              </div>
              <div class="set-row">
                <span class="lb">{tr('Instrumental dots')}
                  <span class="set-meta">{tr('Three dots fill up during long gaps between lines')}</span>
                </span>
                <Toggle bind:checked={settings.lyrics_dots} label={tr('Instrumental dots')} onchange={() => api.setSettings(settings)} />
              </div>
              <div class="set-row">
                <span class="lb">{tr('Visualizer')}
                  <span class="set-meta">{tr("Fullscreen only: the music's spectrum, live, in the cover's colour")}</span>
                </span>
                <Dropdown value={settings.visualizer ?? 'off'} options={[
                  { value: 'off', label: tr('Off') },
                  { value: 'bars', label: tr('Bars') },
                  { value: 'wave', label: tr('Wave') },
                ]} onchange={(v) => { settings.visualizer = v as 'off' | 'bars' | 'wave'; api.setSettings(settings); }} />
              </div>
              <div class="set-row">
                <span class="lb">{tr('Text size')}
                  <span class="set-meta">{Math.round(settings.lyrics_size)}%</span>
                </span>
                <div class="set-ctl">
                  <Slider
                    value={settings.lyrics_size - 70}
                    max={80}
                    live={true}
                    showTip={true}
                    label={tr('Text size')}
                    format={(v) => `${Math.round(v) + 70}%`}
                    oninput={(v) => { settings.lyrics_size = Math.round(v) + 70; }}
                    onchange={(v) => { settings.lyrics_size = Math.round(v) + 70; api.setSettings(settings); }}
                  />
                </div>
              </div>
              <div class="set-row">
                <span class="lb">{tr('Fullscreen lyrics style')}
                  <span class="set-meta">{tr(LYRICS_STYLES.find((x) => x.id === (settings.lyrics_style ?? 'classic'))?.hint ?? '')}</span>
                </span>
                <Dropdown value={settings.lyrics_style ?? 'classic'} options={LYRICS_STYLES.map((x) => ({ value: x.id, label: tr(x.name) }))}
                  onchange={(v) => { settings.lyrics_style = v as LyricsStyle; api.setSettings(settings); }} />
              </div>
              <div class="set-row">
                <span class="lb">{tr('Lyrics font')}
                  <span class="set-meta">{tr('Fullscreen only. Terminal always uses a monospace font')}</span>
                </span>
                <Dropdown value={settings.lyrics_font ?? 'sans'} options={LYRICS_FONTS.map((x) => ({ value: x.id, label: tr(x.name) }))}
                  onchange={(v) => { settings.lyrics_font = v as LyricsFont; api.setSettings(settings); }} />
              </div>
              <div class="set-row">
                <span class="lb">{tr('Alignment')}
                  <span class="set-meta">{tr('Auto uses what suits each style')}</span>
                </span>
                <Dropdown value={settings.lyrics_align ?? 'auto'} options={[
                  { value: 'auto', label: tr('Auto') },
                  { value: 'left', label: tr('Left') },
                  { value: 'center', label: tr('Center') },
                ]} onchange={(v) => { settings.lyrics_align = v as 'auto' | 'left' | 'center'; api.setSettings(settings); }} />
              </div>
              <div class="set-row">
                <span class="lb">{tr('Uppercase')}
                  <span class="set-meta">{tr('Fullscreen lyrics in capital letters')}</span>
                </span>
                <Toggle checked={!!settings.lyrics_upper} label={tr('Uppercase')} onchange={(v) => { settings.lyrics_upper = v; api.setSettings(settings); }} />
              </div>
              <div class="set-row">
                <span class="lb">{tr('Lyrics colour')}
                  <span class="set-meta">{settings.lyrics_color ? tr('Fixed colour') : tr('From the cover of the song playing')}</span>
                </span>
                <div class="accent-pick" role="radiogroup" aria-label={tr('Lyrics colour')}>
                  <button class="acc-sw auto" class:on={!settings.lyrics_color} title={tr('From cover art')} aria-label={tr('From cover art')}
                    onclick={() => { settings.lyrics_color = null; api.setSettings(settings); }}></button>
                  {#each LYRICS_COLORS as c (c)}
                    <button class="acc-sw" class:on={settings.lyrics_color === c} style:background={c} title={c} aria-label={c}
                      onclick={() => { settings.lyrics_color = c; api.setSettings(settings); }}></button>
                  {/each}
                  <label class="acc-sw custom" class:on={!!settings.lyrics_color && !LYRICS_COLORS.includes(settings.lyrics_color)} title={tr('Custom colour')}
                    style:background={settings.lyrics_color && !LYRICS_COLORS.includes(settings.lyrics_color) ? settings.lyrics_color : null}>
                    <input type="color" value={settings.lyrics_color ?? '#ff4fa3'}
                      onchange={(e) => { settings.lyrics_color = (e.currentTarget as HTMLInputElement).value; api.setSettings(settings); }} />
                  </label>
                </div>
              </div>
              <div class="set-row">
                <span class="lb">{tr('Music video in the background')}
                  <span class="set-meta">{tr('Fullscreen only: plays the song\'s music video behind the player, not blurred, when it has one. Downloads the video (no sound)')}</span>
                </span>
                <Toggle checked={!!settings.bg_video} label={tr('Music video in the background')} onchange={(v) => { settings.bg_video = v; api.setSettings(settings); }} />
              </div>
              {#if settings.bg_video}
                <div class="set-row">
                  <span class="lb">{tr('Darken video')}
                    <span class="set-meta">{Math.round(settings.bg_video_dim ?? 35)}%</span>
                  </span>
                  <div class="set-ctl">
                    <Slider
                      value={settings.bg_video_dim ?? 35}
                      max={80}
                      live={true}
                      showTip={true}
                      label={tr('Darken video')}
                      format={(v) => `${Math.round(v)}%`}
                      oninput={(v) => { settings.bg_video_dim = Math.round(v); }}
                      onchange={(v) => { settings.bg_video_dim = Math.round(v); api.setSettings(settings); }}
                    />
                  </div>
                </div>
                <div class="set-row">
                  <span class="lb">{tr('Video cache')}
                    <span class="set-meta">{fmtBytes(videoCache)}</span>
                  </span>
                  <button class="btn ghost sm" type="button" onclick={async () => { await api.bgVideoCacheClear(); videoCache = 0; }}>{tr('Clear')}</button>
                </div>
              {/if}
            </div>
          </section>
          <section class="set-sec" id="set-storage">
            <div class="set-h"><h2>{tr('Offline & storage')}</h2><p>{tr('Downloads and cache on this device')}</p></div>
            <div class="set-card">
          <div class="set-row">
            <span class="lb"><Hi icon={WifiOff01Icon} size={20} /> {tr('Offline mode')}
              <span class="set-meta">{off.netDown && !off.mode ? tr('Play only downloaded songs and never touch the network (no connection detected right now)') : tr('Play only downloaded songs and never touch the network')}</span>
            </span>
            <Toggle checked={off.mode} label={tr('Offline mode')} onchange={(v) => api.setOfflineMode(v)} />
          </div>
          <div class="set-row">
            <span class="lb"><Hi icon={Download04Icon} size={20} /> {tr('Downloads')}
              <span class="set-meta">{tr('{n} collections · {size} on this device', { n: off.status?.sources.length ?? 0, size: fmtBytes(off.status?.bytes ?? 0) })}</span>
            </span>
            <span class="set-actions">
              <button class="btn ghost sm" type="button" onclick={() => go({ id: 'downloads' })}>{tr('Manage')}</button>
              {#if off.status?.sources.length}
                <button class="btn ghost sm" type="button" class:on={confirmRm === 'all'} onclick={() => { if (confirmRm === 'all') { api.offlineRemoveAll(); confirmRm = null; } else { confirmRm = 'all'; setTimeout(() => { if (confirmRm === 'all') confirmRm = null; }, 3000); } }}>{confirmRm === 'all' ? tr('Really remove all?') : tr('Remove all')}</button>
              {/if}
            </span>
          </div>
          <div class="set-row set-cache">
            <span class="lb"><Hi icon={Bookmark02Icon} size={20} /> {tr('Offline cache')}
              <span class="set-meta">{fmtCache(cacheUsed)} of {fmtCache(cacheMax)}</span>
            </span>
            <div class="cache-ctl">
              <Dropdown
                value={cacheMode === 'custom' ? 'custom' : cacheSelect}
                options={CACHE_PRESETS}
                onchange={(v) => { void applyCachePreset(v); }}
              />
              {#if cacheMode === 'custom' || cacheSelect === 'custom'}
                <div class="cache-custom">
                  <input
                    type="number"
                    min="0"
                    step="any"
                    inputmode="decimal"
                    aria-label={tr('Cache size')}
                    bind:value={cacheCustomAmt}
                    onchange={() => { void applyCacheCustom(); }}
                    onkeydown={(e) => { if (e.key === 'Enter') void applyCacheCustom(); }}
                  />
                  <Dropdown
                    value={cacheCustomUnit}
                    options={[
                      { value: 'MB', label: tr('MB') },
                      { value: 'GB', label: tr('GB') },
                      { value: 'TB', label: tr('TB') },
                      { value: 'PB', label: tr('PB') },
                      { value: 'EB', label: tr('EB') },
                    ]}
                    onchange={(v) => { cacheCustomUnit = v as CacheUnit; void applyCacheCustom(); }}
                  />
                </div>
              {/if}
            </div>
          </div>
          <div class="set-row">
            <span class="lb"><Hi icon={Delete02Icon} size={20} /> {tr('Home feed cache')}
              <span class="set-meta">{tr('Cached shelves shown instantly on launch while Tarn refreshes from YouTube Music')}</span>
            </span>
            <button class="btn ghost sm" type="button" onclick={clearHomeFeedCache}>{tr('Clear home cache')}</button>
          </div>
            </div>
          </section>
          <section class="set-sec" id="set-connect">
            <div class="set-h"><h2>{tr('Connections & privacy')}</h2><p>{tr('Discord, scrobbling and your history')}</p></div>
            <div class="set-card">
          <div class="set-row">
            <span class="lb"><Hi icon={DiscordIcon} size={20} /> {tr('Discord presence')}
              <span class="set-meta">{tr('Show the track and cover on your Discord profile')}</span>
            </span>
            <Toggle bind:checked={settings.discord_presence} label={tr('Discord presence')} onchange={() => api.setSettings(settings)} />
          </div>
          <Scrobbling onChange={() => scrobbler.reload()} />
          <div class="set-row">
            <span class="lb">{tr('Listening stats')}
              <span class="set-meta">{tr('Keep a private history on this device for the Stats page')}</span>
            </span>
            <Toggle bind:checked={settings.listening_stats} label={tr('Listening stats')} onchange={() => api.setSettings(settings)} />
          </div>
          <div class="set-row">
            <span class="lb">{tr('Daily mixes')}
              <span class="set-meta">{tr('Playlists on Home made from what you listen to. Made on this device, needs Listening stats')}</span>
            </span>
            <Toggle checked={settings.daily_mixes !== false} label={tr('Daily mixes')} onchange={(v) => { settings.daily_mixes = v; api.setSettings(settings); }} />
          </div>
          <div class="set-row">
            <span class="lb">{tr('Anonymous statistics')}
              <span class="set-meta">{tr('Which screens are used, on which system and version. No songs, searches or account. Helps decide what to improve. A daily anonymous count of how many people use Tarn stays on.')}</span>
            </span>
            <Toggle bind:checked={settings.analytics} label={tr('Anonymous statistics')} onchange={() => api.setSettings(settings)} />
          </div>
          {#if !isPhone}
            <PhoneRemote />
            <ListenTogether />
          {/if}
            </div>
          </section>
          <section class="set-sec" id="set-system">
            <div class="set-h"><h2>{tr('Shortcuts & system')}</h2><p>{tr('Keyboard and tray')}</p></div>
            <div class="set-card">
          <Shortcuts
            shortcuts={settings.shortcuts}
            globalHotkeys={settings.global_hotkeys}
            desktop={!/Android|iPhone|iPad/i.test(navigator.userAgent)}
            mac={isMac}
            onChange={(sc, gh) => { void saveShortcuts(sc, gh); }}
          />
          {#if !isPhone}
            <div class="set-row">
              <span class="lb">{tr('Tray icon')}
                <span class="set-meta">Play/pause, next, previous and like from the {isMac ? 'menu bar' : 'system tray'}</span>
              </span>
              <Toggle bind:checked={settings.tray_icon} label={tr('Tray icon')} onchange={() => { if (!settings.tray_icon) settings.close_to_tray = false; api.setSettings(settings); }} />
            </div>
            {#if settings.tray_icon}
              <div class="set-row">
                <span class="lb">{tr('Close to tray')}
                  <span class="set-meta">{tr('Closing the window keeps the music playing; quit from the tray menu')}</span>
                </span>
                <Toggle bind:checked={settings.close_to_tray} label={tr('Close to tray')} onchange={() => api.setSettings(settings)} />
              </div>
            {/if}
          {/if}
            </div>
          </section>
          <section class="set-sec" id="set-about">
            <div class="set-h"><h2>{tr('About')}</h2><p>{tr('Updates, diagnostics and account')}</p></div>
            <div class="set-card">
          <div class="set-row">
            <span class="lb">{tr('Updates')}
              <span class="set-meta">Tarn {appVersion}</span>
            </span>
            <button class="upd-check" type="button" onclick={() => (updateCheck += 1)}>{tr('Check for updates')}</button>
          </div>
          <div class="set-row">
            <span class="lb">{tr('Diagnostics')}
              <span class="set-meta">{tr('Auth, library, and recent logs. No cookie values.')}</span>
            </span>
            <button class="btn ghost" type="button" onclick={copyDiagnostics}>{tr('Copy diagnostics')}</button>
          </div>
          {#if diagText !== null}
            <div style="position:fixed;inset:0;z-index:9999;background:rgba(0,0,0,.85);display:flex;flex-direction:column;gap:8px;padding:calc(env(safe-area-inset-top) + 12px) 12px calc(env(safe-area-inset-bottom) + 12px)">
              <textarea readonly style="flex:1;width:100%;box-sizing:border-box;font:11px/1.35 monospace;background:#121212;color:#eee;border:1px solid #444;border-radius:8px;padding:8px" onfocus={(e) => e.currentTarget.select()}>{diagText}</textarea>
              <button class="btn ghost" type="button" onclick={() => (diagText = null)}>{tr('Close')}</button>
            </div>
          {/if}
          {#if auth.signed_in}
            <div class="set-row">
              <span class="lb"><Hi icon={Logout03Icon} size={20} /> {auth.account?.name || 'Account'}</span>
              <button class="btn ghost" type="button" onclick={() => void signOutNow()}>{tr('Sign out')}</button>
            </div>
          {/if}
            </div>
          </section>
          </div>
        </div>
        </div>
      {/if}
    </div>
  </main>

  {#if sidePanelOn && !npLayer && sidePanelView}
    <aside class="panel" transition:sideReveal={{ duration: 320, x: 20 }}>
      <div class="panel-h">
        <div class="ptabs" role="tablist" aria-label={tr('Queue')}>
          <button class="ptab" class:on={sidePanelView === 'queue'} type="button" role="tab" aria-selected={sidePanelView === 'queue'} onclick={() => showPanel('queue')}>{tr('Queue')}</button>
          <button class="ptab" class:on={sidePanelView === 'lyrics'} type="button" role="tab" aria-selected={sidePanelView === 'lyrics'} disabled={lyricsReady && !lyricsOk} onclick={() => showPanel('lyrics')}>{tr('Lyrics')}</button>
          <button class="ptab" class:on={sidePanelView === 'related'} type="button" role="tab" aria-selected={sidePanelView === 'related'} onclick={() => showPanel('related')}>{tr('Related')}</button>
        </div>
        <IconBtn icon={Cancel01Icon} size={22} btnSize="lg" onclick={closePanels} title={tr('Close')} />
      </div>
      <div class="panel-b">
        {#if sidePanelView === 'queue'}
          {#if player.queue.length}
            <div class="q-bar">
              <span class="q-count">{tr('{n} up next', { n: Math.max(0, player.queue.length - player.index - 1) })}</span>
              <IconBtn
                icon={MoreHorizontalIcon}
                size={18}
                title={tr('More')}
                onclick={(e) => {
                  const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
                  queueMenu = { x: Math.max(8, r.right - 220), y: r.bottom + 6 };
                }}
              />
            </div>
          {/if}
          <QueueList
            tracks={player.queue}
            index={player.index}
            onPlay={(i) => playTracks(player.queue, i)}
            onRemove={(i) => api.queueRemove(i)}
            onMove={(f, t) => api.queueMove(f, t)}
            onContext={(e, t) => contextTrack(e, t)}
            onHover={(t) => t.id && api.prefetch(t.id)}
          />
        {:else if sidePanelView === 'lyrics'}
          <div class="lyrics" class:no-glow={!settings.lyrics_glow} style:--ly-scale={settings.lyrics_size / 100}>
            {#if lyrics && lyrics.lines.length}
              {#if !lyrics.synced}
                <div class="ly-note">{tr('Lyrics for this aren\'t synced yet')}</div>
              {/if}
              {#each lyrics.lines as ln, i}
                {@render gapDots(i)}
                <button
                  type="button"
                  class="ly {i === activeLyric && gapNow < 0 ? 'on' : ''}"
                  class:static={!lyrics.synced || ln.start_ms == null}
                  data-i={i}
                  onclick={() => lyrics?.synced && ln.start_ms != null && api.seek(ln.start_ms / 1000)}
                >{#if i === activeLyric && gapNow < 0 && settings.lyrics_karaoke}{@render karaoke()}{:else}{ln.text}{/if}{@render lineSub(i)}</button>
              {/each}
              {#if lyrics.source}<div class="ly-src">{lyrics.source}</div>{/if}
            {:else}
              <div class="empty"></div>
            {/if}
          </div>
        {:else if sidePanelView === 'related'}
          {#if !related}
            <div class="rel-skel" aria-busy="true" aria-hidden="true">
              {#each { length: 8 } as _, i (i)}
                <div class="skel-track">
                  <div class="shimmer skel-sq"></div>
                  <div class="skel-tmeta">
                    <div class="shimmer skel-ln"></div>
                    <div class="shimmer skel-ln short"></div>
                  </div>
                </div>
              {/each}
            </div>
          {:else if !related.tracks.length && !(related.versions?.length) && !related.artists.length && !related.albums.length && !related.playlists.length}
            <div class="empty">{tr('Nothing related for this track')}</div>
          {:else}
            {#if related.tracks.length}
              {#each related.tracks as t, i (t.id || i)}
                <button class="q-item" type="button" onclick={() => playTracks(related!.tracks, i)} oncontextmenu={(e) => contextTrack(e, t)}>
                  <Cover src={t.cover} size={40} alt="" />
                  <div class="tx"><div class="tn">{t.title}</div><div class="ta">{artistsLine(t.artists)}</div></div>
                </button>
              {/each}
            {/if}
            {#if related.versions?.length}
              <div class="shelf-title" style="font-size:16px;margin:16px 8px 8px">{tr('Other versions')}</div>
              {#each related.versions as t, i (t.id || i)}
                <button class="q-item" type="button" onclick={() => playTracks(related!.versions, i)} oncontextmenu={(e) => contextTrack(e, t)}>
                  <Cover src={t.cover} size={40} alt="" />
                  <div class="tx"><div class="tn">{t.title}</div><div class="ta">{artistsLine(t.artists)}</div></div>
                </button>
              {/each}
            {/if}
            {#if related.artists.length}
              <div class="shelf-title" style="font-size:16px;margin:16px 8px 8px">{tr('Artists')}</div>
              <div class="row">
                {#each related.artists as a (a.id)}
                  <button class="card artist" type="button" onclick={() => go({ id: 'artist', artistId: a.id })} oncontextmenu={(e) => ctxColl(e, { kind: 'artist', id: a.id, title: a.name, cover: a.cover })}>
                    <div class="art"><Cover src={a.cover} size={132} round alt="" /></div>
                    <div class="c-a"><div class="title">{a.name}</div></div>
                  </button>
                {/each}
              </div>
            {/if}
            {#if related.albums.length}
              <div class="shelf-title" style="font-size:16px;margin:16px 8px 8px">{tr('Albums')}</div>
              <div class="row">
                {#each related.albums as a (a.id)}
                  <div class="card" role="group" oncontextmenu={(e) => ctxColl(e, { kind: 'album', id: a.id, title: a.name, cover: a.cover, subtitle: a.subtitle })}>
                    <button class="art" type="button" title={tr('Play')} onclick={() => playAlbumId(a.id, a.cover)}>
                      <Cover src={a.cover} size={132} alt="" />
                      <span class="play-ov"><Hi icon={PlayIcon} size={28} /></span>
                    </button>
                    <button class="c-a" type="button" onclick={() => go({ id: 'album', albumId: a.id })}>
                      <div class="title">{a.name}</div>
                      <div class="sub">{a.subtitle || ''}</div>
                    </button>
                  </div>
                {/each}
              </div>
            {/if}
            {#if related.playlists.length}
              <div class="shelf-title" style="font-size:16px;margin:16px 8px 8px">{tr('Playlists')}</div>
              <div class="row">
                {#each related.playlists as p (p.id)}
                  <div class="card" role="group" oncontextmenu={(e) => ctxColl(e, { kind: 'playlist', id: p.id, title: p.name, cover: p.cover })}>
                    <button class="art" type="button" title={tr('Play')} onclick={() => playPlaylistId(p.id, p.cover, p.covers)}>
                      <PlaylistCover id={p.id} name={p.name} cover={p.cover} covers={p.covers} size={132} alt="" />
                      <span class="play-ov"><Hi icon={PlayIcon} size={28} /></span>
                    </button>
                    <button class="c-a" type="button" onclick={() => go({ id: 'playlist', playlistId: p.id })}>
                      <div class="title">{p.name}</div>
                      <div class="sub">{p.subtitle || ''}</div>
                    </button>
                  </div>
                {/each}
              </div>
            {/if}
          {/if}
        {/if}
      </div>
    </aside>
  {/if}

  {#if expanded}
    <div
      class="np"
      class:entering={npEntering}
      class:has-lyrics={npLyricsOn}
      class:has-queue={npQueueOn}
      class:lyx-on={lyImmersive}
      class:has-video={bgVideoOn}
      transition:npReveal
      onoutroend={onNpOutroEnd}
      onwheel={nudgeVolume}
    >
      <button
        class="ibtn lg np-close"
        type="button"
        onclick={closeExpanded}
        title={tr('Close')}
        onpointerenter={() => { npHoverChrome = true; }}
        onpointerleave={() => { npHoverChrome = false; }}
      >
        <Hi icon={Cancel01Icon} size={26} />
      </button>
      {#if player.track}
        <!-- Outside the keyed stage: stays put on a skip and only swaps its image,
             so the blurred backdrop never flashes empty/half-painted. -->
        <!-- Single blurred backdrop only — dual-fading blur(56px) layers froze WebView2. -->
        <div class="np-bg-stack" class:under-video={bgVideoOn}>
          <div class="np-bg-wrap">
            <Cover src={nowCover} videoId={player.track?.id} width={320} height={200} class="np-bg" eager alt="" />
          </div>
        </div>
        {#if settings.bg_video}
          <BgVideo
            trackId={player.track?.id ?? null}
            isVideo={!!player.track?.is_video}
            position={player.position}
            playing={player.playing}
            rate={settings.speed ?? 1}
            dim={settings.bg_video_dim ?? 35}
            onshow={(on) => (bgVideoOn = on)}
          />
        {/if}
        <div class="np-shade"></div>
        {#if settings.visualizer === 'bars' || settings.visualizer === 'wave'}
          <Visualizer mode={settings.visualizer} playing={player.playing} />
        {/if}
        <div
          class="np-stage"
          class:slide-next={!morphing && npSlide === 'next'}
          class:slide-prev={!morphing && npSlide === 'prev'}
        >
          <div class="np-in">
              {#if lyImmersive && lyrics && player.track}
                <div class="lyx-head" role="presentation" oncontextmenu={(e) => { if (player.track) contextTrack(e, player.track); }}>
                  <div class="lyx-art"><Cover src={nowCover} videoId={player.track.id} size={120} eager alt="" /></div>
                  <div class="lyx-meta">
                    <b>{player.track.title}</b>
                    <span>{player.track.artists.join(', ')}</span>
                  </div>
                </div>
                <LyricsStage
                  lines={lyrics.lines}
                  active={activeLyric}
                  gap={gapNow}
                  {gapP}
                  progress={lineProgress}
                  style={lyStyle === 'classic' ? 'spotlight' : lyStyle}
                  font={settings.lyrics_font ?? 'sans'}
                  upper={!!settings.lyrics_upper}
                  align={settings.lyrics_align ?? 'auto'}
                  color={settings.lyrics_color ?? null}
                  scale={settings.lyrics_size / 100}
                  karaoke={settings.lyrics_karaoke}
                  glow={settings.lyrics_glow}
                  title={player.track.title}
                  artist={player.track.artists.join(', ')}
                  subs={lySubs}
                  onseek={(ms) => api.seek(ms / 1000)}
                />
              {:else}
              <div class="np-main" role="presentation" oncontextmenu={(e) => { if (player.track) contextTrack(e, player.track); }}>
                <div class="np-art" class:xfading={morphing}>
                  {#if morphing && morphFrom}
                    <div class="xf-layer out" aria-hidden="true" style="opacity:{1 - morphP}">
                      <Cover src={morphFromCover} videoId={morphFrom.id} size={560} eager alt="" />
                    </div>
                  {/if}
                  <div class="xf-layer in" class:xf-start={morphP < 0.03} style={morphing ? `opacity:${morphP}` : undefined}>
                    <Cover src={nowCover} videoId={player.track?.id} size={560} eager alt="" />
                  </div>
                  {#if volHud != null}
                    <div class="vol-hud lg" aria-live="polite">{volHud}%</div>
                  {/if}
                </div>
                <div class="np-meta-stack" class:xfading={morphing}>
                  {#if morphing && morphFrom}
                    <div class="np-meta xf-out" aria-hidden="true" style="opacity:{1 - morphP}">
                      <h1>{morphFrom.title}</h1>
                      <div class="ar">{morphFrom.artists.join(', ')}</div>
                    </div>
                  {/if}
                  <div class="np-meta xf-in" class:xf-start={morphP < 0.03} style={morphing ? `opacity:${morphP}` : undefined}>
                    <h1>{player.track.title}</h1>
                    <div class="ar">
                      {#each player.track.artists as a, k}
                        {#if k > 0}<span>, </span>{/if}
                        <button class="linkish" type="button" onclick={() => goArtist(player.track!.artist_ids[k], a)}>{a}</button>
                      {/each}
                    </div>
                    {#if npLyricsMode && lyricsReady && !npLyricsOn}
                      <div class="np-ly-miss">{tr('No synced lyrics for this track')}</div>
                    {/if}
                  </div>
                </div>
              </div>
              {#if npLyricsOn && lyrics}
                <div
                  class="np-lyrics"
                  class:no-glow={!settings.lyrics_glow}
                  class:no-blur={!settings.lyrics_blur}
                  class:upper={!!settings.lyrics_upper}
                  class:center={settings.lyrics_align === 'center'}
                  class:custom={!!settings.lyrics_color}
                  data-font={settings.lyrics_font ?? 'sans'}
                  style:--ly-scale={settings.lyrics_size / 100}
                  style:--ly-hl={settings.lyrics_color ?? null}
                  aria-label={tr('Lyrics')}
                  bind:this={npLyricsEl}
                  onwheel={(e) => e.stopPropagation()}
                >
                  {#each lyrics.lines as ln, i}
                    {@render gapDots(i)}
                    <button
                      type="button"
                      class="ly"
                      class:on={i === activeLyric && gapNow < 0}
                      class:past={activeLyric >= 0 && (i < activeLyric || (i === activeLyric && gapNow >= 0))}
                      class:static={ln.start_ms == null}
                      data-i={i}
                      style:--d={activeLyric < 0 ? 3 : Math.min(4, Math.abs(i - activeLyric))}
                      onclick={() => ln.start_ms != null && api.seek(ln.start_ms / 1000)}
                    >{#if i === activeLyric && gapNow < 0 && settings.lyrics_karaoke}{@render karaoke()}{:else}{ln.text || ' '}{/if}{@render lineSub(i)}</button>
                  {/each}
                </div>
              {/if}
              {/if}
            </div>
          </div>
      {/if}
      {#if npQueueOn}
        <aside
          class="np-queue"
          class:dim={!npShow}
          aria-label={tr('Up next')}
          transition:sideReveal={{ duration: 420, x: 32 }}
          onwheel={(e) => e.stopPropagation()}
          onpointerenter={() => { npHoverChrome = true; }}
          onpointerleave={() => { npHoverChrome = false; }}
        >
          <div class="np-queue-h">{tr('Up next')}</div>
          <div class="np-queue-list">
            <QueueList
              variant="np"
              tracks={player.queue}
              index={player.index}
              onPlay={(i) => playTracks(player.queue, i)}
              onRemove={(i) => api.queueRemove(i)}
              onMove={(f, t) => api.queueMove(f, t)}
              onContext={(e, t) => contextTrack(e, t)}
              onHover={(t) => t.id && api.prefetch(t.id)}
            />
            {#if player.queue.length - player.index <= 1}
              <div class="np-queue-empty">{tr('Nothing else in the queue')}</div>
            {/if}
          </div>
        </aside>
      {/if}

      <!-- Dedicated fullscreen transport — shared footer stays out of this mode. -->
      <div
        class="np-dock"
        class:dim={!npShow}
        onpointerenter={() => { npHoverChrome = true; }}
        onpointerleave={() => { npHoverChrome = false; }}
        onwheel={nudgeVolume}
      >
        <div class="np-seek">
          <span class="np-t">{fmtTime(player.position)}</span>
          <Slider
            value={player.position}
            max={player.duration || 0}
            buffered={player.buffered}
            {wave}
            disabled={!player.track || !(player.duration > 0)}
            showTip
            format={fmtTime}
            onchange={commitSeek}
          />
          <span class="np-t">{fmtTime(player.duration || 0)}</span>
          {#if (settings.speed ?? 1) !== 1 || (settings.reverb ?? 0) > 0}
            <button class="speed-chip np-speed" title="Back to normal speed" onclick={() => applyFxPreset('normal')}>{fxPreset === 'slowed' ? 'slowed' : fxPreset === 'nightcore' ? 'nightcore' : fmtSpeed(settings.speed ?? 1)}</button>
          {/if}
        </div>
        <div class="np-ctrls">
          <div class="np-side">
            <IconBtn
              class="np-like"
              icon={FavouriteIcon}
              altIcon={FavouriteFilledIcon}
              showAlt={player.liked}
              size={22}
              on={player.liked}
              onclick={toggleLike}
              title={tr('Like')}
              btnSize="lg"
            />
            <IconBtn class="np-dislike" icon={ThumbsDownIcon} size={22} on={player.disliked} danger onclick={toggleDislike} title={tr('Dislike')} btnSize="lg" />
            <IconBtn class="np-save" icon={PlayListAddIcon} altIcon={PlayListSavedIcon} showAlt={curSaved} on={curSaved} size={22} disabled={!player.track || off.offline} onclick={openSaveMenu} title={curSaved ? tr('Saved in a playlist') : tr('Save to playlist')} btnSize="lg" />
            <IconBtn
              class="np-radio"
              icon={Radio02Icon}
              size={22}
              disabled={!player.track}
              onclick={() => void startRadio()}
              title={tr('Radio')}
              btnSize="lg"
            />
            <IconBtn
              class="np-automix automix-btn {autoMixing ? 'mixing' : ''}"
              icon={AutoMixIcon}
              size={22}
              on={!!settings.automix}
              onclick={toggleAutoMix}
              title={autoMixing ? tr('AutoMix: mixing…') : tr('AutoMix')}
              btnSize="lg"
            />
            <span class="np-x np-look"><LyricsLook {settings} onsave={() => api.setSettings(settings)} /></span>
            {#if settings.karaoke_show}
              <IconBtn
                class="np-sing"
                icon={Mic01Icon}
                size={22}
                on={!!settings.karaoke}
                onclick={toggleKaraoke}
                title={tr('Karaoke: turn the voice down')}
                btnSize="lg"
              />
            {/if}
            <span class="np-x np-sleep">
              <SleepTimer
                trackId={player.track?.id ?? null}
                position={player.position}
                duration={player.duration}
                onStop={() => { api.pause().catch(() => {}); toast(tr('Sleep timer: paused'), 'info', 2600); }}
              />
            </span>
          </div>
          <div class="np-transport">
            <IconBtn icon={ShuffleIcon} size={22} on={player.shuffle} onclick={toggleShuffle} title={tr('Shuffle')} btnSize="lg" />
            <IconBtn icon={PreviousIcon} size={28} btnSize="lg" onclick={() => api.prev()} title={tr('Previous')} />
            <IconBtn
              icon={PlayIcon}
              altIcon={PauseIcon}
              showAlt={player.playing && !player.buffering}
              size={30}
              btnSize="xl"
              spinning={player.buffering || (player.loading && !player.playing)}
              onclick={() => api.toggle()}
              title={player.buffering ? 'Buffering' : player.playing ? tr('Pause') : tr('Play')}
              disabled={!player.track && !player.loading}
            />
            <IconBtn icon={NextIcon} size={28} btnSize="lg" onclick={() => api.next()} title={tr('Next')} />
            <IconBtn
              icon={RepeatIcon}
              altIcon={RepeatOne01Icon}
              showAlt={player.repeat === 'one'}
              size={22}
              on={player.repeat !== 'off'}
              btnSize="lg"
              onclick={cycleRepeatUi}
              title={tr('Repeat')}
            />
          </div>
          <div class="np-side end">
            {#if player.error}<span class="err">{friendlyError(player.error, "Can't play this track")}</span>{/if}
            <IconBtn
              icon={MicVocalIcon}
              size={22}
              on={lyricsOn}
              disabled={lyricsReady && !lyricsOk}
              onclick={() => void openPanel('lyrics')}
              title={tr('Lyrics')}
              btnSize="lg"
            />
            <IconBtn
              icon={Queue02Icon}
              size={22}
              on={queueOn}
              onclick={() => void openPanel('queue')}
              title={tr('Queue')}
              btnSize="lg"
            />
            {#if isAndroid || cast.available}
              <IconBtn
                class="rc-cast"
                icon={CastIcon}
                size={20}
                on={cast.connected}
                onclick={() => void api.castOpen()}
                title={cast.connected && cast.device ? `Casting to ${cast.device}` : 'Cast to device'}
                btnSize="lg"
              />
            {/if}
            {#if !isPhone}
              <span class="rc-phone np-remote"><RemoteQuick placement="up" bind:this={remoteQuick} /></span>
              <span class="rc-phone np-jam"><JamQuick placement="up" {settings} onsave={() => api.setSettings(settings)} /></span>
            {/if}
            <div class="np-vol" onwheel={nudgeVolume}>
              <IconBtn
                icon={VolumeHighIcon}
                altIcon={VolumeMute01Icon}
                showAlt={player.volume < 0.01}
                size={20}
                btnSize="lg"
                onclick={toggleMute}
                title={player.volume < 0.01 ? tr('Unmute') : tr('Mute')}
              />
              <Slider
                value={player.volume}
                max={1}
                step={0.01}
                live
                wheel
                showTip
                scrubTip={false}
                tipPortal
                format={(v) => `${Math.round(v * 100)}%`}
                oninput={(v) => setVolumePrecise(v)}
              />
            </div>
            {#if !isPhone}
              <IconBtn
                class="np-mini"
                icon={MiniPlayerIcon}
                size={22}
                btnSize="lg"
                onclick={() => void openMini()}
                title={tr('Mini player')}
              />
            {/if}
          </div>
        </div>
      </div>
    </div>
  {/if}

  {#if !npLayer}
    <footer class="player">
      <div class="seek">
        <Slider
          value={player.position}
          max={player.duration || 0}
          buffered={player.buffered}
          {wave}
          disabled={!player.track || !(player.duration > 0)}
          showTip
          format={fmtTime}
          onchange={commitSeek}
        />
        {#if (settings.speed ?? 1) !== 1 || (settings.reverb ?? 0) > 0}
          <button class="speed-chip" title="Back to normal speed" onclick={() => applyFxPreset('normal')}>{fxPreset === 'slowed' ? 'slowed' : fxPreset === 'nightcore' ? 'nightcore' : fmtSpeed(settings.speed ?? 1)}</button>
        {/if}
      </div>
      <div class="player-in">
        <div class="now" role="presentation" onwheel={nudgeVolume} oncontextmenu={(e) => { if (player.track) contextTrack(e, player.track); }}>
          {#if player.track}
            <button
              class="cov"
              class:xfading={morphing}
              type="button"
              onclick={toggleExpanded}
              title={tr('Now playing')}
            >
              {#if morphing && morphFrom}
                <span class="xf-layer out" aria-hidden="true" style="opacity:{1 - morphP}">
                  <Cover src={morphFromCover} videoId={morphFrom.id} size={64} alt="" />
                </span>
              {/if}
              <span class="xf-layer in" class:xf-start={morphP < 0.03} style={morphing ? `opacity:${morphP}` : undefined}>
                <Cover src={nowCover} videoId={player.track?.id} size={64} alt="" />
              </span>
              {#if volHud != null}
                <div class="vol-hud" aria-live="polite">{volHud}%</div>
              {/if}
            </button>
            <div class="meta meta-stack" class:xfading={morphing}>
              {#if morphing && morphFrom}
                <div class="meta-layer out" aria-hidden="true" style="opacity:{1 - morphP}">
                  <div class="title">{morphFrom.title}</div>
                  <div class="artist">{morphFrom.artists.join(', ')}</div>
                </div>
              {/if}
              <div class="meta-layer in" class:xf-start={morphP < 0.03} style={morphing ? `opacity:${morphP}` : undefined}>
                <div class="title-clip" class:scrolling={titleOverflow} bind:this={titleClipEl}>
                  <div class="title" bind:this={titleEl}>{player.track.title}</div>
                </div>
                <div class="artist">
                  {#each player.track.artists as a, k}
                    {#if k > 0}<span>, </span>{/if}
                    <button type="button" onclick={() => goArtist(player.track!.artist_ids[k], a)}>{a}</button>
                  {/each}
                </div>
              </div>
            </div>
            <div class="likes">
              <IconBtn
                class="lk-like"
                icon={FavouriteIcon}
                altIcon={FavouriteFilledIcon}
                showAlt={player.liked}
                size={22}
                on={player.liked}
                onclick={toggleLike}
                title={tr('Like')}
              />
              <IconBtn icon={ThumbsDownIcon} size={22} on={player.disliked} danger onclick={toggleDislike} title={tr('Dislike')} />
              <IconBtn icon={PlayListAddIcon} altIcon={PlayListSavedIcon} showAlt={curSaved} on={curSaved} size={22} disabled={off.offline} onclick={openSaveMenu} title={curSaved ? tr('Saved in a playlist') : tr('Save to playlist')} />
              <IconBtn
                icon={Radio02Icon}
                size={22}
                disabled={!player.track}
                onclick={() => void startRadio()}
                title={tr('Radio')}
              />
            </div>
          {/if}
        </div>
        <div class="ctrls">
          <div class="row-c">
            <IconBtn icon={ShuffleIcon} size={22} on={player.shuffle} onclick={toggleShuffle} title={tr('Shuffle')} btnSize="lg" />
            <IconBtn icon={PreviousIcon} size={26} btnSize="lg" onclick={() => api.prev()} title={tr('Previous')} />
            <IconBtn
              icon={PlayIcon}
              altIcon={PauseIcon}
              showAlt={player.playing && !player.buffering}
              size={28}
              btnSize="xl"
              spinning={player.buffering || (player.loading && !player.playing)}
              onclick={() => api.toggle()}
              title={player.buffering ? 'Buffering' : player.playing ? tr('Pause') : tr('Play')}
              disabled={!player.track && !player.loading}
            />
            <IconBtn icon={NextIcon} size={26} btnSize="lg" onclick={() => api.next()} title={tr('Next')} />
            <IconBtn
              icon={RepeatIcon}
              altIcon={RepeatOne01Icon}
              showAlt={player.repeat === 'one'}
              size={22}
              on={player.repeat !== 'off'}
              btnSize="lg"
              onclick={cycleRepeatUi}
              title={tr('Repeat')}
            />
            {#if isAndroid || cast.available}
              <IconBtn
                class="rc-cast-mob"
                icon={CastIcon}
                size={20}
                on={cast.connected}
                onclick={() => void api.castOpen()}
                title={cast.connected && cast.device ? `Casting to ${cast.device}` : 'Cast to device'}
                btnSize="lg"
              />
            {/if}
          </div>
        </div>
        <div class="right-c">
          {#if player.error}<span class="err">{friendlyError(player.error, "Can't play this track")}</span>{/if}
          {#if player.loading && !player.playing}<div class="spin"></div>{/if}
          <IconBtn
            class="rc-mid rc-automix automix-btn {autoMixing ? 'mixing' : ''}"
            icon={AutoMixIcon}
            size={22}
            on={!!settings.automix}
            onclick={toggleAutoMix}
            title={autoMixing ? tr('AutoMix: mixing…') : tr('AutoMix')}
            btnSize="lg"
          />
          <IconBtn
            class="rc-mid rc-queue"
            icon={Queue02Icon}
            size={22}
            on={queueOn}
            onclick={() => void openPanel('queue')}
            title={tr('Queue')}
            btnSize="lg"
          />
          {#if isAndroid || cast.available}
            <IconBtn
              class="rc-cast"
              icon={CastIcon}
              size={20}
              on={cast.connected}
              onclick={() => void api.castOpen()}
              title={cast.connected && cast.device ? `Casting to ${cast.device}` : 'Cast to device'}
              btnSize="lg"
            />
          {/if}
          <span class="rc-sleep">
            <SleepTimer
              trackId={player.track?.id ?? null}
              position={player.position}
              duration={player.duration}
              onStop={() => { api.pause().catch(() => {}); toast(tr('Sleep timer: paused'), 'info', 2600); }}
            />
          </span>
          {#if !isPhone}
            <span class="rc-phone rc-remote"><RemoteQuick placement="up" bind:this={remoteQuick} /></span>
            <span class="rc-phone rc-jam"><JamQuick placement="up" {settings} onsave={() => api.setSettings(settings)} /></span>
          {/if}
          <div class="vol" onwheel={nudgeVolume}>
            <IconBtn
              icon={VolumeHighIcon}
              altIcon={VolumeMute01Icon}
              showAlt={player.volume < 0.01}
              size={20}
              btnSize="lg"
              onclick={toggleMute}
              title={player.volume < 0.01 ? tr('Unmute') : tr('Mute')}
            />
            <Slider
              value={player.volume}
              max={1}
              step={0.01}
              live
              wheel
              showTip
              scrubTip={false}
              tipPortal
              format={(v) => `${Math.round(v * 100)}%`}
              oninput={(v) => setVolumePrecise(v)}
            />
          </div>
          {#if !isPhone}
            <IconBtn
              class="rc-mini"
              icon={MiniPlayerIcon}
              size={22}
              btnSize="lg"
              onclick={() => void openMini()}
              title={tr('Mini player')}
            />
          {/if}
        </div>
      </div>
    </footer>
  {/if}
</div>

<Toast />
{#if newPl}
  <NewPlaylist onClose={() => (newPl = null)} onCreate={(t, o) => { void createPlaylist(t, newPl?.vid, o); }} />
{/if}
{#if editPl}
  {@const ep = editPl}
  <EditPlaylist
    id={ep.id} name={ep.name} description={ep.description} privacy={ep.privacy}
    cover={ep.cover} covers={ep.covers} startDelete={ep.startDelete}
    onClose={() => (editPl = null)}
    onSaved={(n) => afterPlaylistEdit(ep.id, n)}
    onDeleted={() => afterPlaylistDelete(ep.id)}
  />
{/if}
{#if acctMenu}
  <AccountMenu
    anchor={acctMenu}
    signedIn={auth.signed_in}
    name={auth.account?.name ?? null}
    handle={auth.account?.handle ?? null}
    photo={auth.account?.photo ?? null}
    onClose={() => (acctMenu = null)}
    onNavigate={acctNavigate}
    onSignIn={() => api.openLogin()}
    onSignOut={() => void signOutNow()}
  />
{/if}
{#if visMenu && plPrivacy}
  <ContextMenu x={visMenu.x} y={visMenu.y} entries={visEntries()} onClose={() => (visMenu = null)} />
{/if}
{#if heroMenu && collection}
  <ContextMenu x={heroMenu.x} y={heroMenu.y} entries={heroMenuEntries()} onClose={() => (heroMenu = null)} />
{/if}
{#if importOpen}
  <ImportPlaylist
    onClose={() => (importOpen = false)}
    onDone={(n, a, t) => { toast(tr('Imported {a} of {t} songs into {name}', { a, t, name: n }), 'info', 3200); loadLibrary(); }}
  />
{/if}
{#if paletteOpen}
  <CommandPalette
    commands={paletteCommands()}
    online={!off.offline}
    onPlay={(list, i) => void playSong(list, i)}
    onSearch={(q) => { noteSearch(q); void runSearch(q); }}
    onClose={() => (paletteOpen = false)}
  />
{/if}
<UpdatePrompt bind:request={updateCheck} />

{#if ctx}
  <ContextMenu x={ctx.x} y={ctx.y} entries={buildMenu(ctx)} onClose={() => (ctx = null)} />
{/if}
{#if saveMenu}
  <ContextMenu x={saveMenu.x} y={saveMenu.y} entries={saveMenuEntries()} onClose={() => (saveMenu = null)} />
{/if}
{#if libAddMenu}
  <ContextMenu
    x={libAddMenu.x}
    y={libAddMenu.y}
    entries={[
      { label: tr('New playlist'), icon: PlayListAddIcon, onclick: () => (newPl = {}) },
      { label: tr('Import playlist'), icon: Link01Icon, onclick: () => (importOpen = true) },
    ]}
    onClose={() => (libAddMenu = null)}
  />
{/if}
{#if queueMenu}
  <ContextMenu
    x={queueMenu.x}
    y={queueMenu.y}
    entries={[
      { label: tr('Save as playlist'), icon: PlayListAddIcon, onclick: () => void saveQueueAsPlaylist() },
      ...(player.queue.length - player.index > 1
        ? [{ label: tr('Clear'), icon: Delete02Icon, danger: true, onclick: () => void api.queueClear() }]
        : []),
    ]}
    onClose={() => (queueMenu = null)}
  />
{/if}
