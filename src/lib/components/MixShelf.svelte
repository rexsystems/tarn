<script lang="ts">
  // "Made for you today" on Home: the daily mixes, made on this device.
  import { t as tr } from '../i18n.svelte';
  import { MIX_NAMES, MIX_PREFIX, type Mix, type MixId } from '../mixes';
  import type { CollTarget } from '../types';
  import PlaylistCover from './PlaylistCover.svelte';
  import ScrollRow from './ScrollRow.svelte';
  import Hi from './Hi.svelte';
  import { PlayIcon } from '../icons';

  let {
    mixes,
    onPlay,
    onOpen,
    onContext,
  }: {
    mixes: Mix[];
    onPlay: (m: Mix) => void;
    onOpen: (id: string) => void;
    onContext: (e: MouseEvent, c: CollTarget) => void;
  } = $props();

  const TINT: Record<MixId, string> = {
    daily: '#d3913d', morning: '#e8b04a', night: '#5b6ee1', rediscover: '#3f9d8a',
  };
  const coversOf = (m: Mix) => m.tracks.map((t) => t.cover).filter((c): c is string => !!c).slice(0, 12);
</script>

<section class="shelf">
  <div class="shelf-head">
    <div>
      <h2 class="shelf-title">{tr('Made for you today')}</h2>
    </div>
  </div>
  <ScrollRow>
    {#each mixes as m (m.id)}
      {@const covers = coversOf(m)}
      <div
        class="card"
        role="group"
        oncontextmenu={(e) => onContext(e, { kind: 'playlist', id: MIX_PREFIX + m.id, title: tr(MIX_NAMES[m.id].name), cover: covers[0] ?? null })}
      >
        <button class="art mix-art" type="button" title={tr('Play')} style:--mix={TINT[m.id]} onclick={() => onPlay(m)}>
          <PlaylistCover {covers} cover={covers[0] ?? null} size={152} alt="" />
          <span class="mix-tag">{tr(MIX_NAMES[m.id].name)}</span>
          <span class="play-ov"><Hi icon={PlayIcon} size={36} /></span>
        </button>
        <button class="c-a" type="button" onclick={() => onOpen(MIX_PREFIX + m.id)}>
          <div class="title">{tr(MIX_NAMES[m.id].name)}</div>
          <div class="sub">{tr(MIX_NAMES[m.id].hint)}</div>
        </button>
      </div>
    {/each}
  </ScrollRow>
</section>

<style>
  .mix-art { position: relative; }
  .mix-tag {
    position: absolute; left: 0; right: 0; bottom: 0;
    padding: 34px 12px 10px;
    font-size: 17px; line-height: 20px; font-weight: 750; letter-spacing: -0.01em;
    color: #fff; text-align: left;
    background: linear-gradient(transparent, color-mix(in srgb, var(--mix) 45%, #000) 78%);
    border-radius: 0 0 8px 8px;
    pointer-events: none;
  }
  .sub { white-space: normal; }
</style>
