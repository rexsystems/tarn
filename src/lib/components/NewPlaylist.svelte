<script lang="ts">
  import { t as tr } from '../i18n.svelte';
  import Hi from './Hi.svelte';
  import type { PlaylistPrivacy } from '../api';
  import { Globe02Icon, Link01Icon, SquareLock02Icon } from '../icons';

  type NewPlaylistOpts = { description: string; privacy: PlaylistPrivacy };

  let {
    onClose,
    onCreate,
  }: {
    onClose: () => void;
    onCreate: (title: string, opts: NewPlaylistOpts) => void | Promise<void>;
  } = $props();
  let name = $state('');
  let description = $state('');
  let privacy = $state<PlaylistPrivacy>('PRIVATE');
  let busy = $state(false);

  const VIS: { v: PlaylistPrivacy; label: string; icon: typeof Globe02Icon }[] = [
    { v: 'PUBLIC', label: 'Public', icon: Globe02Icon },
    { v: 'UNLISTED', label: 'Unlisted', icon: Link01Icon },
    { v: 'PRIVATE', label: 'Private', icon: SquareLock02Icon },
  ];

  async function submit() {
    const t = name.trim();
    if (!t || busy) return;
    busy = true;
    try { await onCreate(t, { description: description.trim(), privacy }); } finally { busy = false; }
    onClose();
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="np-scrim" onclick={onClose}>
  <div class="np-box" role="dialog" aria-modal="true" tabindex="-1" onclick={(e) => e.stopPropagation()}
    onkeydown={(e) => { if (e.key === 'Escape') onClose(); }}>
    <h3>{tr('New playlist')}</h3>
    <!-- svelte-ignore a11y_autofocus -->
    <input
      class="np-in"
      type="text"
      autofocus
      maxlength="150"
      placeholder={tr('Playlist name')}
      bind:value={name}
      onkeydown={(e) => { if (e.key === 'Enter') void submit(); }}
    />
    <textarea class="np-in np-ta" rows="2" maxlength="5000" placeholder={tr('Description (optional)')} bind:value={description}></textarea>
    <div class="np-seg" role="radiogroup" aria-label={tr('Visibility')}>
      {#each VIS as o (o.v)}
        <button type="button" role="radio" aria-checked={privacy === o.v} class:on={privacy === o.v} onclick={() => (privacy = o.v)}>
          <Hi icon={o.icon} size={15} /> {tr(o.label)}
        </button>
      {/each}
    </div>
    <div class="np-row">
      <button class="btn ghost" type="button" onclick={onClose}>{tr('Cancel')}</button>
      <button class="btn" type="button" disabled={!name.trim() || busy} onclick={submit}>{tr('Create')}</button>
    </div>
  </div>
</div>

<style>
  .np-scrim { position: fixed; inset: 0; z-index: 400; background: rgba(0, 0, 0, 0.5); display: grid; place-items: center; }
  .np-box { width: min(420px, 90vw); background: var(--bg-elev, #1c1c1c); color: var(--text); border-radius: 14px; padding: 20px; box-shadow: 0 20px 60px rgba(0, 0, 0, 0.5); }
  h3 { margin: 0 0 12px; font-size: 16px; }
  .np-in { width: 100%; box-sizing: border-box; padding: 10px 12px; border-radius: 8px; border: 1px solid var(--border, #444); background: var(--bg-active, #2a2a2a); color: inherit; font: inherit; }
  .np-ta { margin-top: 10px; resize: vertical; min-height: 52px; }
  .np-seg { display: flex; gap: 6px; flex-wrap: wrap; margin-top: 12px; }
  .np-seg button { display: inline-flex; align-items: center; gap: 6px; padding: 6px 11px; border-radius: 999px; border: 1px solid var(--border, #444); background: transparent; color: inherit; font: inherit; font-size: 13px; cursor: pointer; }
  .np-seg button.on { background: var(--text, #fff); color: var(--bg, #000); border-color: transparent; }
  .np-row { display: flex; justify-content: flex-end; gap: 8px; margin-top: 14px; }
</style>
