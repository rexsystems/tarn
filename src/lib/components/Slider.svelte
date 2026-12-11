<script lang="ts">
  let {
    value = 0,
    max = 1,
    disabled = false,
    live = false,
    wheel = false,
    showTip = false,
    /** Tip follows cursor on hover (seek). Off = tip sticks to the real value (volume). */
    scrubTip = true,
    /** Draw the tip in the app root so a clipping player bar can't cut it off. */
    tipPortal = false,
    /** Absolute wheel/keyboard step. Defaults to 5% of max for wheel, 2% for keys. */
    step = 0,
    format = (v: number) => String(v),
    buffered = 0,
    wave = null,
    label = undefined,
    oninput,
    onchange,
    onpreview,
    class: cls = '',
  }: {
    value?: number;
    max?: number;
    disabled?: boolean;
    live?: boolean;
    wheel?: boolean;
    showTip?: boolean;
    scrubTip?: boolean;
    tipPortal?: boolean;
    step?: number;
    format?: (v: number) => string;
    /** Seconds (or same unit as max) already downloaded ahead. */
    buffered?: number;
    /** Optional waveform overview (0..255 per bar) drawn instead of the track. */
    wave?: number[] | null;
    label?: string;
    oninput?: (v: number) => void;
    onchange?: (v: number) => void;
    onpreview?: (v: number | null) => void;
    class?: string;
  } = $props();

  let root: HTMLDivElement | undefined = $state();
  let dragging = $state(false);
  let hovering = $state(false);
  let preview = $state<number | null>(null);
  let hoverPct = $state(0);
  let tipHold = $state(false);
  let tipHoldTimer: ReturnType<typeof setTimeout> | undefined;

  let shown = $derived(preview ?? value);
  let fillPct = $derived.by(() => {
    if (!max || max <= 0 || !isFinite(max)) return 0;
    return Math.max(0, Math.min(100, (shown / max) * 100));
  });
  // Seek: tip can follow the cursor. Volume: tip always matches the thumb value.
  let tipPct = $derived(
    !scrubTip || dragging || preview != null || tipHold ? fillPct : hoverPct,
  );
  let tipVal = $derived(
    !scrubTip
      ? shown
      : preview ?? (tipHold ? shown : hovering && max > 0 ? (hoverPct / 100) * max : shown),
  );
  let tipVisible = $derived(showTip && max > 0 && (hovering || dragging || tipHold));
  let tipPos = $derived.by(() => {
    if (!tipPortal || !tipVisible || !root) return null;
    const r = root.getBoundingClientRect();
    const pct = Math.max(8, Math.min(92, tipPct));
    return { x: r.left + (r.width * pct) / 100, y: r.top };
  });

  function portal(node: HTMLElement) {
    (document.querySelector('.app') ?? document.body).appendChild(node);
    return { destroy: () => node.remove() };
  }

  let bufPct = $derived.by(() => {
    if (!max || max <= 0 || !isFinite(max) || !buffered) return 0;
    return Math.max(0, Math.min(100, (buffered / max) * 100));
  });

  // Mirrored bars as one SVG path in a 0..N x 0..20 box.
  let wavePath = $derived.by(() => {
    if (!wave || !wave.length) return '';
    const n = wave.length;
    let d = '';
    for (let i = 0; i < n; i++) {
      const h = Math.max(0.8, (wave[i] / 255) * 9);
      d += `M${i + 0.15} ${10 - h}h0.7v${h * 2}h-0.7z`;
    }
    return d;
  });

  function armTipHold() {
    tipHold = true;
    clearTimeout(tipHoldTimer);
    tipHoldTimer = setTimeout(() => {
      tipHold = false;
      if (!dragging && !hovering) preview = null;
    }, 900);
  }

  function atX(clientX: number): number {
    const r = root!.getBoundingClientRect();
    const t = r.width > 0 ? (clientX - r.left) / r.width : 0;
    const ratio = Math.max(0, Math.min(1, t));
    const m = max > 0 && isFinite(max) ? max : 1;
    return ratio * m;
  }

  function apply(v: number, fireLive: boolean) {
    preview = v;
    onpreview?.(v);
    if (fireLive) oninput?.(v);
  }

  function down(e: PointerEvent) {
    if (disabled || !root || e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    dragging = true;
    try { root.setPointerCapture(e.pointerId); } catch { /* WebKitGTK may lack capture */ }
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
    window.addEventListener('pointercancel', up);
    apply(atX(e.clientX), live);
  }

  function move(e: PointerEvent) {
    if (!dragging || !root) return;
    apply(atX(e.clientX), live);
  }

  function up(e: PointerEvent) {
    if (!dragging) return;
    dragging = false;
    window.removeEventListener('pointermove', move);
    window.removeEventListener('pointerup', up);
    window.removeEventListener('pointercancel', up);
    const v = root ? atX(e.clientX) : (preview ?? value);
    hoverPct = max > 0 ? (v / max) * 100 : 0;
    if (live) oninput?.(v);
    onchange?.(v);
    preview = null;
    onpreview?.(null);
    if (root) {
      try { root.releasePointerCapture(e.pointerId); } catch { /* ignore */ }
    }
  }

  function onEnter() { hovering = true; }
  function onLeave() {
    hovering = false;
    if (!dragging) {
      preview = null;
      onpreview?.(null);
    }
  }
  function onHoverMove(e: PointerEvent) {
    if (dragging || !root || disabled || !max) return;
    const v = atX(e.clientX);
    hoverPct = max > 0 ? (v / max) * 100 : 0;
  }

  function onWheel(e: WheelEvent) {
    if (!wheel || disabled) return;
    e.preventDefault();
    e.stopPropagation();
    const s = step > 0 ? step : (max || 1) * 0.05;
    const base = preview ?? value;
    const next = Math.max(0, Math.min(max || 1, base + (e.deltaY > 0 ? -s : s)));
    preview = next;
    hoverPct = max > 0 ? (next / max) * 100 : 0;
    armTipHold();
    oninput?.(next);
    onchange?.(next);
  }

  function onKey(e: KeyboardEvent) {
    if (disabled || !max) return;
    let next: number | null = null;
    const s = step > 0 ? step * (e.shiftKey ? 5 : 1) : max * (e.shiftKey ? 0.1 : 0.02);
    if (e.key === 'ArrowRight' || e.key === 'ArrowUp') next = Math.min(max, value + s);
    else if (e.key === 'ArrowLeft' || e.key === 'ArrowDown') next = Math.max(0, value - s);
    else if (e.key === 'Home') next = 0;
    else if (e.key === 'End') next = max;
    if (next == null) return;
    e.preventDefault();
    if (live) oninput?.(next);
    onchange?.(next);
  }
</script>

<div
  bind:this={root}
  class="sbar {cls}"
  class:dragging
  class:hovering
  class:disabled
  class:has-wave={!!wavePath}
  role="slider"
  aria-label={label}
  aria-valuemin={0}
  aria-valuemax={max}
  aria-valuenow={shown}
  aria-disabled={disabled}
  tabindex={disabled ? -1 : 0}
  onpointerdown={down}
  onpointerenter={onEnter}
  onpointerleave={onLeave}
  onpointermove={onHoverMove}
  onwheel={onWheel}
  onkeydown={onKey}
>
  {#if wavePath}
    <svg class="sbar-wave" viewBox="0 0 {wave?.length ?? 1} 20" preserveAspectRatio="none" aria-hidden="true">
      <path class="rest" d={wavePath} />
      <path class="played" d={wavePath} style="clip-path: inset(0 {100 - fillPct}% 0 0)" />
      {#if bufPct > fillPct}
        <path class="buf" d={wavePath} style="clip-path: inset(0 {100 - bufPct}% 0 {fillPct}%)" />
      {/if}
    </svg>
  {/if}
  <div class="sbar-track">
    {#if bufPct > 0}
      <div class="sbar-buf" style="width:{bufPct}%"></div>
    {/if}
    <div class="sbar-fill" style="width:{fillPct}%"></div>
  </div>
  <div class="sbar-thumb" style="left:{fillPct}%"></div>
  {#if tipPos}
    <div class="sbar-tip sbar-tip-float" use:portal style="left:{tipPos.x}px;top:{tipPos.y}px">{format(tipVal)}</div>
  {:else if tipVisible && !tipPortal}
    <div class="sbar-tip" style="left:{Math.max(8, Math.min(92, tipPct))}%">{format(tipVal)}</div>
  {/if}
</div>
