<script lang="ts">
  import { t as tr } from '../i18n.svelte';
  import Cover from './Cover.svelte';
  import Hi from './Hi.svelte';
  import {
    UserCircle02Icon, ChartColumnIcon, HistoryIcon, Download04Icon, Settings02Icon,
    Logout03Icon, Login03Icon, LibraryIcon, FavouriteIcon,
  } from '../icons';

  let {
    anchor,
    signedIn,
    name,
    handle,
    photo,
    onClose,
    onNavigate,
    onSignIn,
    onSignOut,
  }: {
    anchor: DOMRect;
    signedIn: boolean;
    name: string | null;
    handle: string | null;
    photo: string | null;
    onClose: () => void;
    onNavigate: (id: 'stats' | 'history' | 'downloads' | 'settings' | 'library' | 'liked') => void;
    onSignIn: () => void;
    onSignOut: () => void;
  } = $props();

  let el: HTMLDivElement | undefined = $state();

  const W = 280;
  /** Anchor in the top half (title bar): open downward, right-aligned. Else open upward from the sidebar. */
  const down = $derived(anchor.top < window.innerHeight / 2);
  const left = $derived(
    down
      ? Math.max(8, Math.min(anchor.right - W, window.innerWidth - W - 8))
      : Math.max(8, Math.min(anchor.left, window.innerWidth - W - 8)),
  );
  const pos = $derived(
    down
      ? `left:${left}px;top:${anchor.bottom + 8}px`
      : `left:${left}px;bottom:${Math.max(8, window.innerHeight - anchor.top + 8)}px`,
  );

  function pick(fn: () => void) {
    onClose();
    fn();
  }

  $effect(() => {
    const onDoc = (e: PointerEvent) => {
      if (el && !el.contains(e.target as Node)) onClose();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    document.addEventListener('pointerdown', onDoc, true);
    document.addEventListener('keydown', onKey, true);
    queueMicrotask(() => el?.querySelector<HTMLElement>('button')?.focus());
    return () => {
      document.removeEventListener('pointerdown', onDoc, true);
      document.removeEventListener('keydown', onKey, true);
    };
  });
</script>

<div class="am" class:down role="menu" tabindex="-1" bind:this={el} style={pos}>
  <div class="am-head">
    {#if signedIn && photo}
      <Cover src={photo} size={44} round class="am-av" alt="" />
    {:else}
      <span class="am-av am-av-ph"><Hi icon={UserCircle02Icon} size={26} /></span>
    {/if}
    <div class="am-id">
      <div class="am-name">{signedIn ? (name ?? tr('Signed in')) : tr('Not signed in')}</div>
      {#if signedIn && handle}
        <div class="am-handle">{handle}</div>
      {:else if !signedIn}
        <div class="am-handle">{tr('Sign in to sync your likes and playlists')}</div>
      {/if}
    </div>
  </div>

  {#if !signedIn}
    <button class="am-item am-cta" type="button" role="menuitem" onclick={() => pick(onSignIn)}>
      <Hi icon={Login03Icon} size={19} /> {tr('Sign in with Google')}
    </button>
  {/if}

  <div class="am-sep"></div>
  <button class="am-item" type="button" role="menuitem" onclick={() => pick(() => onNavigate('stats'))}>
    <Hi icon={ChartColumnIcon} size={19} /> {tr('Your stats')}
  </button>
  <button class="am-item" type="button" role="menuitem" onclick={() => pick(() => onNavigate('history'))}>
    <Hi icon={HistoryIcon} size={19} /> {tr('History')}
  </button>
  {#if signedIn}
    <button class="am-item" type="button" role="menuitem" onclick={() => pick(() => onNavigate('liked'))}>
      <Hi icon={FavouriteIcon} size={19} /> {tr('Liked Music')}
    </button>
    <button class="am-item" type="button" role="menuitem" onclick={() => pick(() => onNavigate('library'))}>
      <Hi icon={LibraryIcon} size={19} /> {tr('Library')}
    </button>
  {/if}
  <button class="am-item" type="button" role="menuitem" onclick={() => pick(() => onNavigate('downloads'))}>
    <Hi icon={Download04Icon} size={19} /> {tr('Downloads')}
  </button>

  <div class="am-sep"></div>
  <button class="am-item" type="button" role="menuitem" onclick={() => pick(() => onNavigate('settings'))}>
    <Hi icon={Settings02Icon} size={19} /> {tr('Settings')}
  </button>
  {#if signedIn}
    <button class="am-item" type="button" role="menuitem" onclick={() => pick(onSignOut)}>
      <Hi icon={Logout03Icon} size={19} /> {tr('Sign out')}
    </button>
  {/if}
</div>

<style>
  .am {
    position: fixed;
    z-index: 200;
    width: 280px;
    padding: 6px;
    border-radius: 14px;
    background: color-mix(in srgb, var(--bg-elev) 97%, #000 3%);
    border: 1px solid rgba(255, 255, 255, 0.08);
    box-shadow:
      0 10px 28px rgba(0, 0, 0, 0.42),
      0 28px 64px rgba(0, 0, 0, 0.36);
    animation: am-in 150ms var(--ease);
    transform-origin: bottom left;
    outline: none;
  }
  .am.down {
    transform-origin: top right;
    animation-name: am-in-down;
  }
  @keyframes am-in-down {
    from { opacity: 0; transform: translateY(-6px) scale(0.98); }
    to { opacity: 1; transform: none; }
  }
  :global(html[data-glass='1']) .am {
    background: color-mix(in srgb, var(--bg-elev) 90%, transparent);
    backdrop-filter: blur(40px) saturate(1.35);
    -webkit-backdrop-filter: blur(40px) saturate(1.35);
  }
  :global(:root[data-theme='light']) .am { border-color: rgba(0, 0, 0, 0.1); }
  @keyframes am-in {
    from { opacity: 0; transform: translateY(6px) scale(0.98); }
    to { opacity: 1; transform: none; }
  }
  .am-head {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 10px 10px 12px;
  }
  .am-head :global(.am-av) {
    width: 44px;
    height: 44px;
    flex: 0 0 44px;
    border-radius: 50%;
    object-fit: cover;
  }
  .am-av-ph {
    display: flex;
    align-items: center;
    justify-content: center;
    background: var(--bg-active);
    color: var(--text-2);
  }
  .am-id { min-width: 0; }
  .am-name {
    font-size: 15px;
    font-weight: 650;
    line-height: 20px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .am-handle {
    font-size: 12px;
    line-height: 16px;
    color: var(--text-3);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .am-sep {
    height: 1px;
    margin: 4px 6px;
    background: var(--line);
  }
  .am-item {
    display: flex;
    align-items: center;
    gap: 14px;
    width: 100%;
    min-height: 38px;
    padding: 0 12px;
    border-radius: 8px;
    font-size: 13px;
    font-weight: 500;
    color: var(--text);
    text-align: left;
  }
  .am-item :global(svg) { color: var(--text-2); flex: 0 0 auto; }
  .am-item:hover,
  .am-item:focus-visible {
    background: var(--bg-active);
    outline: none;
  }
  .am-cta {
    justify-content: center;
    margin: 2px 0 4px;
    background: var(--text);
    color: var(--bg);
    font-weight: 600;
    border-radius: 999px;
  }
  .am-cta :global(svg) { color: inherit; }
  .am-cta:hover, .am-cta:focus-visible { background: color-mix(in srgb, var(--text) 88%, var(--bg)); }
</style>
