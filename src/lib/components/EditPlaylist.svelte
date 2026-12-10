<script lang="ts">
  import { t as tr } from '../i18n.svelte';
  import Hi from './Hi.svelte';
  import PlaylistCover from './PlaylistCover.svelte';
  import { api, type PlaylistPrivacy } from '../api';
  import { customCover, setCustomCover, clearCustomCover, fileToCover, pickImage } from '../customCovers.svelte';
  import { Globe02Icon, Link01Icon, SquareLock02Icon, ImageAdd01Icon, Delete02Icon } from '../icons';

  let {
    id,
    name,
    description = '',
    privacy = null,
    cover = null,
    covers = [],
    startDelete = false,
    onClose,
    onSaved,
    onDeleted,
  }: {
    /** Bare playlist id (no VL). */
    id: string;
    name: string;
    description?: string | null;
    /** Current visibility; null if unknown (then it is not changed). */
    privacy?: PlaylistPrivacy | null;
    cover?: string | null;
    covers?: string[];
    /** Open on the delete confirmation. */
    startDelete?: boolean;
    onClose: () => void;
    onSaved: (next: { name: string; description: string; privacy: PlaylistPrivacy | null }) => void;
    onDeleted: () => void;
  } = $props();

  // The form starts from the values the dialog opened with.
  // svelte-ignore state_referenced_locally
  let title = $state(name);
  // svelte-ignore state_referenced_locally
  let desc = $state(description ?? '');
  // svelte-ignore state_referenced_locally
  let vis = $state<PlaylistPrivacy | null>(privacy);
  let busy = $state(false);
  let err = $state('');
  // svelte-ignore state_referenced_locally
  let confirmDelete = $state(startDelete);
  let hasCustom = $derived(!!customCover(id));

  const VIS: { v: PlaylistPrivacy; label: string; icon: typeof Globe02Icon }[] = [
    { v: 'PUBLIC', label: 'Public', icon: Globe02Icon },
    { v: 'UNLISTED', label: 'Unlisted', icon: Link01Icon },
    { v: 'PRIVATE', label: 'Private', icon: SquareLock02Icon },
  ];

  let dirty = $derived(
    title.trim() !== name || desc.trim() !== (description ?? '').trim() || (vis !== null && vis !== privacy),
  );

  async function chooseCover() {
    err = '';
    try {
      const f = await pickImage();
      if (!f) return;
      setCustomCover(id, await fileToCover(f));
    } catch (e) {
      err = String((e as Error)?.message ?? e);
    }
  }

  async function save() {
    const t = title.trim();
    if (!t || busy) return;
    if (!dirty) return onClose();
    busy = true;
    err = '';
    try {
      // One call per change: YouTube rejects the whole batch if one fails.
      if (t !== name) await api.playlistRename(id, t);
      if (desc.trim() !== (description ?? '').trim()) await api.playlistSetDescription(id, desc.trim());
      if (vis && vis !== privacy) await api.playlistSetPrivacy(id, vis);
      onSaved({ name: t, description: desc.trim(), privacy: vis });
      onClose();
    } catch (e) {
      err = tr("Couldn't save: {e}", { e: String(e) });
    } finally {
      busy = false;
    }
  }

  async function del() {
    if (busy) return;
    busy = true;
    err = '';
    try {
      await api.playlistDelete(id);
      clearCustomCover(id);
      onDeleted();
      onClose();
    } catch (e) {
      err = tr("Couldn't delete: {e}", { e: String(e) });
      confirmDelete = false;
    } finally {
      busy = false;
    }
  }

  function key(e: KeyboardEvent) {
    if (e.key === 'Escape') onClose();
    else if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) void save();
  }
</script>

<svelte:window onkeydown={key} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="ep-scrim" onclick={onClose}>
  <div class="ep-box" role="dialog" aria-modal="true" aria-label={tr('Edit playlist')} tabindex="-1" onclick={(e) => e.stopPropagation()}>
    {#if confirmDelete}
      <h3>{tr('Delete playlist?')}</h3>
      <p class="ep-warn">{tr('“{name}” will be deleted from your YouTube account. This can’t be undone.', { name })}</p>
      <div class="ep-row end">
        <button class="btn ghost" type="button" disabled={busy} onclick={() => (confirmDelete = false)}>{tr('Cancel')}</button>
        <button class="btn danger" type="button" disabled={busy} onclick={del}>{busy ? tr('Deleting…') : tr('Delete')}</button>
      </div>
    {:else}
      <h3>{tr('Edit playlist')}</h3>
      <div class="ep-main">
        <div class="ep-cover">
          <PlaylistCover {id} {name} {cover} {covers} size={132} alt="" />
          <button class="ep-cover-btn" type="button" onclick={chooseCover} title={tr('Choose an image (shown in Tarn on this device)')}>
            <Hi icon={ImageAdd01Icon} size={18} /> {tr('Change')}
          </button>
          {#if hasCustom}
            <button class="ep-link" type="button" onclick={() => clearCustomCover(id)}>{tr('Use YouTube cover')}</button>
          {/if}
        </div>
        <div class="ep-fields">
          <label class="ep-lbl" for="ep-title">{tr('Title')}</label>
          <!-- svelte-ignore a11y_autofocus -->
          <input id="ep-title" class="ep-in" type="text" maxlength="150" autofocus bind:value={title} />
          <label class="ep-lbl" for="ep-desc">{tr('Description')}</label>
          <textarea id="ep-desc" class="ep-in ep-ta" maxlength="5000" rows="3" placeholder={tr('Add a description')} bind:value={desc}></textarea>
          {#if privacy}
            <div class="ep-lbl">{tr('Visibility')}</div>
            <div class="ep-seg" role="radiogroup">
              {#each VIS as o (o.v)}
                <button type="button" role="radio" aria-checked={vis === o.v} class:on={vis === o.v} onclick={() => (vis = o.v)}>
                  <Hi icon={o.icon} size={15} /> {tr(o.label)}
                </button>
              {/each}
            </div>
          {/if}
        </div>
      </div>
      {#if err}<div class="ep-err">{err}</div>{/if}
      <div class="ep-row">
        <button class="btn ghost danger-text" type="button" disabled={busy} onclick={() => (confirmDelete = true)}>
          <Hi icon={Delete02Icon} size={16} /> {tr('Delete')}
        </button>
        <span class="grow"></span>
        <button class="btn ghost" type="button" onclick={onClose}>{tr('Cancel')}</button>
        <button class="btn" type="button" disabled={!title.trim() || busy} onclick={save}>{busy ? tr('Saving…') : tr('Save')}</button>
      </div>
    {/if}
  </div>
</div>

<style>
  .ep-scrim { position: fixed; inset: 0; z-index: 400; background: rgba(0, 0, 0, 0.55); display: grid; place-items: center; }
  .ep-box { width: min(560px, 92vw); background: var(--bg-elev, #1c1c1c); color: var(--text); border-radius: 14px; padding: 20px; box-shadow: 0 20px 60px rgba(0, 0, 0, 0.5); }
  h3 { margin: 0 0 14px; font-size: 16px; }
  .ep-main { display: flex; gap: 18px; align-items: flex-start; }
  .ep-cover { display: flex; flex-direction: column; align-items: center; gap: 8px; flex-shrink: 0; }
  .ep-cover-btn { display: inline-flex; align-items: center; gap: 6px; padding: 6px 12px; border-radius: 999px; border: 1px solid var(--border, #444); background: transparent; color: inherit; font: inherit; font-size: 13px; cursor: pointer; }
  .ep-cover-btn:hover { background: var(--bg-active, #2a2a2a); }
  .ep-link { background: none; border: 0; padding: 0; color: var(--text-dim, #aaa); font: inherit; font-size: 12px; cursor: pointer; text-decoration: underline; }
  .ep-fields { flex: 1; min-width: 0; display: flex; flex-direction: column; }
  .ep-lbl { font-size: 12px; color: var(--text-dim, #aaa); margin: 10px 0 4px; }
  .ep-lbl:first-child { margin-top: 0; }
  .ep-in { width: 100%; box-sizing: border-box; padding: 9px 11px; border-radius: 8px; border: 1px solid var(--border, #444); background: var(--bg-active, #2a2a2a); color: inherit; font: inherit; }
  .ep-ta { resize: vertical; min-height: 64px; }
  .ep-seg { display: flex; gap: 6px; flex-wrap: wrap; }
  .ep-seg button { display: inline-flex; align-items: center; gap: 6px; padding: 6px 11px; border-radius: 999px; border: 1px solid var(--border, #444); background: transparent; color: inherit; font: inherit; font-size: 13px; cursor: pointer; }
  .ep-seg button.on { background: var(--text, #fff); color: var(--bg, #000); border-color: transparent; }
  .ep-row { display: flex; align-items: center; gap: 8px; margin-top: 18px; }
  .ep-row.end { justify-content: flex-end; }
  .grow { flex: 1; }
  .ep-err { margin-top: 12px; color: #ff8a80; font-size: 13px; }
  .ep-warn { margin: 0; color: var(--text-dim, #bbb); line-height: 1.45; }
  .danger-text { color: #ff8a80; }
  .btn.danger { background: #d93025; color: #fff; }
  @media (max-width: 520px) {
    .ep-main { flex-direction: column; align-items: stretch; }
  }
</style>
