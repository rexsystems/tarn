<script lang="ts">
  // Ctrl+K: one field for songs, playlists, pages, settings and actions.
  import { onMount } from 'svelte';
  import { t as tr } from '../i18n.svelte';
  import { search, type Command } from '../palette';
  import { cacheKey, liveSearch, peekSearch } from '../search-cache';
  import { artistsLine } from '../format';
  import type { Track } from '../types';
  import Cover from './Cover.svelte';
  import Hi from './Hi.svelte';
  import { Search01Icon } from '../icons';

  let {
    commands,
    online = true,
    onPlay,
    onSearch,
    onClose,
  }: {
    commands: Command[];
    online?: boolean;
    onPlay: (list: Track[], index: number) => void;
    onSearch: (q: string) => void;
    onClose: () => void;
  } = $props();

  const RECENT_KEY = 'tarn.palette.recent';
  const readRecent = (): string[] => {
    try {
      const v = JSON.parse(localStorage.getItem(RECENT_KEY) || '[]');
      return Array.isArray(v) ? v.filter((x) => typeof x === 'string') : [];
    } catch { return []; }
  };

  let q = $state('');
  let active = $state(0);
  let songs = $state<Track[]>([]);
  let busy = $state(false);
  let input = $state<HTMLInputElement | null>(null);
  let listEl = $state<HTMLElement | null>(null);
  const recent = readRecent();
  let timer: ReturnType<typeof setTimeout> | undefined;

  type Row =
    | { kind: 'cmd'; c: Command }
    | { kind: 'song'; t: Track; i: number }
    | { kind: 'all' };

  const cmds = $derived.by(() => {
    if (q.trim()) return search(q, commands, 7);
    // Nothing typed: what you used last, then the usual suspects.
    const last = recent.map((id) => commands.find((c) => c.id === id)).filter((c): c is Command => !!c).slice(0, 4);
    return [...last, ...search('', commands, 40).filter((c) => !last.includes(c))].slice(0, 10);
  });
  const rows = $derived.by((): Row[] => {
    const out: Row[] = cmds.map((c) => ({ kind: 'cmd', c }));
    songs.forEach((t, i) => out.push({ kind: 'song', t, i }));
    if (q.trim() && online) out.push({ kind: 'all' });
    return out;
  });
  const firstSong = $derived(cmds.length);

  function onInput() {
    active = 0;
    clearTimeout(timer);
    const s = q.trim();
    if (!s || !online) { songs = []; busy = false; return; }
    const take = (hit: { results: { songs: Track[] } | null }) => { songs = (hit.results?.songs ?? []).slice(0, 5); };
    const cached = peekSearch(s);
    if (cached) { take(cached); busy = false; return; }
    busy = true;
    timer = setTimeout(() => {
      const mine = () => cacheKey(q) === cacheKey(s);
      liveSearch(s)
        .then((hit) => { if (mine()) take(hit); })
        .catch(() => { if (mine()) songs = []; })
        .finally(() => { if (mine()) busy = false; });
    }, 200);
  }

  function run(r: Row | undefined) {
    if (!r) return;
    const text = q.trim();
    onClose();
    if (r.kind === 'cmd') {
      try { localStorage.setItem(RECENT_KEY, JSON.stringify([r.c.id, ...recent.filter((x) => x !== r.c.id)].slice(0, 8))); } catch { /* private mode */ }
      r.c.run();
    } else if (r.kind === 'song') onPlay([...songs], r.i);
    else onSearch(text);
  }

  function onKey(e: KeyboardEvent) {
    // Nothing typed here may reach the player's shortcuts.
    e.stopPropagation();
    if (e.isComposing) return;
    if (e.key === 'Escape' || ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k')) {
      e.preventDefault();
      onClose();
    } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      if (!rows.length) return;
      active = (active + (e.key === 'ArrowDown' ? 1 : -1) + rows.length) % rows.length;
      queueMicrotask(() => listEl?.querySelector(`[data-r="${active}"]`)?.scrollIntoView({ block: 'nearest' }));
    } else if (e.key === 'Enter') {
      e.preventDefault();
      run(rows[active]);
    } else if (e.key === 'Tab') e.preventDefault();
  }

  onMount(() => {
    const back = document.activeElement as HTMLElement | null;
    input?.focus();
    return () => {
      clearTimeout(timer);
      if (document.activeElement === document.body || !document.activeElement) back?.focus?.();
    };
  });
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="pal-scrim" onpointerdown={(e) => { if (e.target === e.currentTarget) onClose(); }} onkeydown={onKey}>
  <div class="pal" role="dialog" aria-modal="true" aria-label={tr('Command palette')}>
    <div class="pal-in">
      <Hi icon={Search01Icon} size={20} />
      <input
        bind:this={input}
        bind:value={q}
        oninput={onInput}
        type="text"
        role="combobox"
        aria-expanded="true"
        aria-controls="pal-list"
        aria-activedescendant={rows.length ? `pal-${active}` : undefined}
        placeholder={tr('Search songs, playlists, settings…')}
        autocomplete="off"
        spellcheck="false"
      />
      {#if busy}<span class="pal-busy" aria-hidden="true"></span>{/if}
    </div>
    <div class="pal-list" id="pal-list" role="listbox" bind:this={listEl}>
      {#each rows as r, i (r.kind === 'cmd' ? `c:${r.c.id}` : r.kind === 'song' ? `s:${r.t.id}:${r.i}` : 'all')}
        {#if r.kind === 'song' && i === firstSong}<div class="pal-h">{tr('Songs')}</div>{/if}
        <button
          type="button"
          class="pal-row"
          class:on={i === active}
          role="option"
          aria-selected={i === active}
          id="pal-{i}"
          data-r={i}
          tabindex="-1"
          onpointermove={() => (active = i)}
          onclick={() => run(r)}
        >
          {#if r.kind === 'cmd'}
            <span class="pal-ico">{#if r.c.icon}<Hi icon={r.c.icon as typeof Search01Icon} size={19} />{/if}</span>
            <span class="pal-t">{r.c.label}</span>
            {#if r.c.hint}<span class="pal-k">{r.c.hint}</span>{/if}
          {:else if r.kind === 'song'}
            <Cover src={r.t.cover} size={34} alt="" />
            <span class="pal-t">{r.t.title}<small>{artistsLine(r.t.artists)}</small></span>
          {:else}
            <span class="pal-ico"><Hi icon={Search01Icon} size={19} /></span>
            <span class="pal-t">{tr('Search “{q}” on YouTube Music', { q: q.trim() })}</span>
          {/if}
        </button>
      {:else}
        <div class="pal-none">{tr('Nothing found')}</div>
      {/each}
    </div>
  </div>
</div>

<style>
  .pal-scrim {
    position: fixed; inset: 0; z-index: 10060;
    display: flex; justify-content: center; align-items: flex-start;
    padding: min(16vh, 130px) 16px 16px;
    background: rgba(0, 0, 0, 0.5);
  }
  .pal {
    width: min(620px, 100%);
    max-height: min(560px, 74vh);
    display: flex; flex-direction: column;
    border: 1px solid var(--line-2);
    border-radius: 16px;
    background: var(--bg-elev, #1a1a1a);
    color: var(--text);
    box-shadow: 0 30px 90px rgba(0, 0, 0, 0.55);
    overflow: hidden;
    animation: pal-in 0.16s ease-out;
  }
  @keyframes pal-in { from { opacity: 0; transform: translateY(-8px) scale(0.985); } }
  .pal-in {
    flex: none;
    display: flex; align-items: center; gap: 12px;
    padding: 0 18px; height: 56px;
    border-bottom: 1px solid var(--line);
    color: var(--text-2);
  }
  .pal-in input {
    flex: 1; min-width: 0; height: 100%;
    font: inherit; font-size: 16px; color: var(--text);
    background: none; border: 0; outline: none;
  }
  .pal-busy {
    width: 16px; height: 16px; border-radius: 50%;
    border: 2px solid var(--line-2); border-top-color: var(--accent);
    animation: pal-spin 0.8s linear infinite;
  }
  @keyframes pal-spin { to { transform: rotate(360deg); } }
  .pal-list { flex: 1; min-height: 0; overflow-y: auto; padding: 8px; }
  .pal-h { padding: 10px 10px 4px; font-size: 12px; font-weight: 600; color: var(--text-3); }
  .pal-row {
    display: flex; align-items: center; gap: 12px;
    width: 100%; min-height: 44px; padding: 4px 12px;
    border-radius: 10px; text-align: left; color: var(--text);
    font-size: 14px; font-weight: 500;
  }
  .pal-row.on { background: var(--bg-hover); }
  .pal-ico { width: 34px; flex: none; display: flex; justify-content: center; color: var(--text-2); }
  .pal-t { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .pal-t small { display: block; font-size: 12px; font-weight: 400; color: var(--text-2); overflow: hidden; text-overflow: ellipsis; }
  .pal-k { flex: none; font-size: 12px; color: var(--text-3); }
  .pal-none { padding: 24px; text-align: center; color: var(--text-3); font-size: 14px; }
  @media (prefers-reduced-motion: reduce) { .pal { animation: none; } }
</style>
