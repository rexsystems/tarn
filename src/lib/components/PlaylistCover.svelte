<script lang="ts">
  import Cover from './Cover.svelte';
  import Hi from './Hi.svelte';
  import { sizedCover, localCover, lowerYtThumb, isYtPlaceholder } from '../cover';
  import { off } from '../offline.svelte';
  import { customCover } from '../customCovers.svelte';
  import { ThumbsUpIcon, Bookmark02Icon } from '../icons';

  let {
    id = '',
    name = '',
    cover = null,
    covers = [],
    size = 152,
    alt = '',
    class: cls = '',
  }: {
    id?: string;
    name?: string;
    cover?: string | null;
    covers?: string[] | null;
    size?: number;
    alt?: string;
    class?: string;
  } = $props();

  let kind = $derived((() => {
    const pid = (id || '').replace(/^VL/, '');
    const n = (name || '').toLowerCase();
    if (pid === 'LM' || n === 'liked music' || n === 'liked songs') return 'liked' as const;
    if (pid === 'SE' || n.includes('episodes for later')) return 'episodes' as const;
    return 'normal' as const;
  })());

  function coverKey(u: string): string {
    const vi = u.split('/vi/')[1];
    if (vi) {
      const id = vi.split('/')[0];
      if (id && id.length === 11) return id;
    }
    const base = u.split('?')[0] || u;
    const eq = base.lastIndexOf('=');
    if (
      eq > 0 &&
      (base.includes('googleusercontent') || base.includes('ggpht') || base.includes('yt3.'))
    ) {
      return base.slice(0, eq);
    }
    // Same art at two sizes: ..._226x226.png / ..._544x544.png (Recap).
    return base.replace(/_\d+x\d+(\.\w+)$/, '$1');
  }

  let tiles = $derived((() => {
    const out: string[] = [];
    const seen = new Set<string>();
    for (const u of covers ?? []) {
      if (!u || u.includes('/mixart') || u.includes('music.youtube.com/image/') || u.includes('playlist-empty-state')) continue;
      const k = coverKey(u);
      if (seen.has(k)) continue;
      seen.add(k);
      out.push(u);
      if (out.length === 4) break;
    }
    return out;
  })());
  let custom = $derived(kind === 'normal' ? customCover(id) : null);
  let mosaic = $derived(kind === 'normal' && !custom && tiles.length >= 2);
  let iconSize = $derived(Math.max(14, Math.round(size * 0.42)));
</script>

{#if kind === 'liked'}
  <div
    class="special liked {cls}"
    style="width:{size}px;height:{size}px"
    role={alt ? 'img' : undefined}
    aria-label={alt || 'Liked Music'}
    aria-hidden={alt ? undefined : true}
  >
    <Hi icon={ThumbsUpIcon} size={iconSize} />
  </div>
{:else if kind === 'episodes'}
  <div
    class="special episodes {cls}"
    style="width:{size}px;height:{size}px"
    role={alt ? 'img' : undefined}
    aria-label={alt || 'Episodes for later'}
    aria-hidden={alt ? undefined : true}
  >
    <Hi icon={Bookmark02Icon} size={iconSize} />
  </div>
{:else if custom}
  <img
    class="custom {cls}"
    src={custom}
    style="width:{size}px;height:{size}px"
    {alt}
    draggable="false"
  />
{:else if mosaic}
  <div
    class="mosaic {cls}"
    style="width:{size}px;height:{size}px"
    aria-hidden={alt ? undefined : true}
    role={alt ? 'img' : undefined}
    aria-label={alt || undefined}
  >
    {#each tiles as src, i (src + i)}
      <img
        src={off.offline ? localCover(src) : sizedCover(src, Math.max(48, Math.round(size)))}
        onerror={(e) => {
          const el = e.currentTarget as HTMLImageElement;
          const local = localCover(src);
          if (el.src !== local) el.src = local;
        }}
        onload={(e) => {
          const el = e.currentTarget as HTMLImageElement;
          if (!isYtPlaceholder(el)) return;
          const lower = lowerYtThumb(el.src);
          if (lower && el.src !== lower) el.src = lower;
        }}
        {alt}
        referrerpolicy="no-referrer"
        draggable="false"
      />
    {/each}
    {#if tiles.length === 2}
      <div class="ph"></div><div class="ph"></div>
    {:else if tiles.length === 3}
      <div class="ph"></div>
    {/if}
  </div>
{:else}
  <Cover src={cover && !cover.includes('playlist-empty-state') ? cover : tiles[0] || null} {size} {alt} class={cls} />
{/if}

<style>
  .custom { object-fit: cover; display: block; border-radius: 6px; flex-shrink: 0; }
  .mosaic {
    display: grid;
    grid-template-columns: 1fr 1fr;
    grid-template-rows: 1fr 1fr;
    gap: 1px;
    border-radius: 6px;
    overflow: hidden;
    background: var(--bg-elev);
    flex-shrink: 0;
  }
  .mosaic img,
  .mosaic .ph {
    width: 100%;
    height: 100%;
    min-width: 0;
    min-height: 0;
    object-fit: cover;
    background: var(--bg-elev);
    display: block;
  }
  .special {
    display: grid;
    place-items: center;
    border-radius: 6px;
    flex-shrink: 0;
    color: #fff;
  }
  .special.liked {
    background: linear-gradient(135deg, #4a148c 0%, #c2185b 55%, #ec407a 100%);
  }
  .special.episodes {
    background: linear-gradient(135deg, #0d47a1 0%, #00838f 100%);
  }
</style>
