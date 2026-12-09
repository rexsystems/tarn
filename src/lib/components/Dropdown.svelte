<script lang="ts">
  import { onMount } from 'svelte';

  type Opt = { value: string; label: string };
  let {
    value = $bindable(),
    options,
    onchange,
    disabled = false,
    align = 'right',
  }: {
    value: string;
    options: Opt[];
    onchange?: (v: string) => void;
    disabled?: boolean;
    align?: 'left' | 'right';
  } = $props();

  let open = $state(false);
  let root: HTMLDivElement | undefined = $state();
  let active = $state(-1);
  const label = $derived(options.find((o) => o.value === value)?.label ?? value);

  function close() {
    open = false;
    active = -1;
  }
  function pick(v: string) {
    value = v;
    close();
    onchange?.(v);
  }
  function toggle() {
    if (disabled) return;
    open = !open;
    if (open) active = Math.max(0, options.findIndex((o) => o.value === value));
  }
  // The menu lives on <body> (floating UI panels clip with overflow + blur),
  // positioned against the button and flipped up when there's no room below.
  let menu: HTMLUListElement | undefined = $state();
  let pos = $state<{ left: number; top: number; width: number; maxH: number; up: boolean }>({
    left: 0, top: 0, width: 0, maxH: 280, up: false,
  });
  function place() {
    const btn = root?.querySelector('.dd-btn') as HTMLElement | null;
    if (!btn) return;
    const r = btn.getBoundingClientRect();
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const gap = 6;
    const margin = 8;
    const want = Math.min(280, options.length * 36 + 14);
    const below = vh - r.bottom - gap - margin;
    const above = r.top - gap - margin;
    const up = below < Math.min(want, 160) && above > below;
    const maxH = Math.max(96, Math.min(280, up ? above : below));
    const width = Math.max(r.width, menu?.offsetWidth ?? 0);
    let left = align === 'left' ? r.left : r.right - width;
    left = Math.min(Math.max(margin, left), Math.max(margin, vw - width - margin));
    const top = up ? r.top - gap - Math.min(want, maxH) : r.bottom + gap;
    pos = { left, top, width: r.width, maxH, up };
  }
  function portal(node: HTMLElement) {
    document.body.appendChild(node);
    return { destroy() { node.remove(); } };
  }
  function onDoc(e: PointerEvent) {
    const t = e.target as Node;
    if (root && !root.contains(t) && !(menu && menu.contains(t))) close();
  }
  function onKey(e: KeyboardEvent) {
    if (disabled) return;
    if (!open) {
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp' || e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        open = true;
        active = Math.max(0, options.findIndex((o) => o.value === value));
      }
      return;
    }
    if (e.key === 'Escape') {
      e.preventDefault();
      close();
      (root?.querySelector('.dd-btn') as HTMLButtonElement | null)?.focus();
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      active = (active + 1) % options.length;
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      active = (active - 1 + options.length) % options.length;
    } else if (e.key === 'Home') {
      e.preventDefault();
      active = 0;
    } else if (e.key === 'End') {
      e.preventDefault();
      active = options.length - 1;
    } else if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      if (active >= 0 && options[active]) pick(options[active].value);
    }
  }

  $effect(() => {
    if (!open) return;
    document.addEventListener('pointerdown', onDoc, true);
    place();
    requestAnimationFrame(place);
    // A body-level menu has to follow its button when the page scrolls
    // (focusing the button can scroll a little by itself); close it only
    // once the button is out of sight.
    const onMove = (e: Event) => {
      if (menu && e.target instanceof Node && menu.contains(e.target)) return;
      const btn = root?.querySelector('.dd-btn') as HTMLElement | null;
      const r = btn?.getBoundingClientRect();
      if (!r || r.bottom < 0 || r.top > window.innerHeight) close();
      else place();
    };
    window.addEventListener('resize', close);
    window.addEventListener('scroll', onMove, true);
    return () => {
      document.removeEventListener('pointerdown', onDoc, true);
      window.removeEventListener('resize', close);
      window.removeEventListener('scroll', onMove, true);
    };
  });

  $effect(() => {
    if (!open || active < 0) return;
    const el = menu?.querySelector(`[data-i="${active}"]`) as HTMLElement | null;
    el?.scrollIntoView({ block: 'nearest' });
  });

  onMount(() => () => close());
</script>

<div class="dd {open ? 'open' : ''}" bind:this={root}>
  <button
    class="dd-btn"
    type="button"
    {disabled}
    aria-haspopup="listbox"
    aria-expanded={open}
    onclick={toggle}
    onkeydown={onKey}
  >
    <span class="dd-val">{label}</span>
    <svg class="dd-caret" width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
      <path d="M6 9l6 6 6-6" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>
    </svg>
  </button>
  {#if open}
    <ul
      class="dd-menu dd-float {align} {pos.up ? 'up' : ''}"
      role="listbox"
      tabindex="-1"
      use:portal
      bind:this={menu}
      style="left:{pos.left}px;top:{pos.top}px;min-width:{pos.width}px;max-height:{pos.maxH}px"
      aria-activedescendant={active >= 0 ? `dd-${options[active]?.value}` : undefined}
    >
      {#each options as o, i}
        <li role="presentation">
          <button
            id="dd-{o.value}"
            class="dd-opt {o.value === value ? 'sel' : ''} {i === active ? 'act' : ''}"
            type="button"
            role="option"
            data-i={i}
            aria-selected={o.value === value}
            onpointerenter={() => (active = i)}
            onclick={() => pick(o.value)}
          >
            {o.label}
          </button>
        </li>
      {/each}
    </ul>
  {/if}
</div>
