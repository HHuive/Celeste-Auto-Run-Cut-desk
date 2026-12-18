<script lang="ts">
  // 统一线条图标（16px 网格，stroke currentColor）。
  let { name, size = 14 }: { name: string; size?: number } = $props();
</script>

<svg
  class="icon"
  width={size}
  height={size}
  viewBox="0 0 16 16"
  fill="none"
  stroke="currentColor"
  stroke-width="1.5"
  stroke-linecap="round"
  stroke-linejoin="round"
  aria-hidden="true"
>
  {#if name === 'play'}
    <path d="M5 3.2v9.6l7.4-4.8z" fill="currentColor" stroke="none" />
  {:else if name === 'pause'}
    <path d="M5.2 3.4v9.2M10.8 3.4v9.2" stroke-width="2" />
  {:else if name === 'stop'}
    <rect x="4" y="4" width="8" height="8" rx="1.4" fill="currentColor" stroke="none" />
  {:else if name === 'record'}
    <circle cx="8" cy="8" r="4.2" fill="currentColor" stroke="none" />
  {:else if name === 'film'}
    <rect x="2" y="3" width="12" height="10" rx="2" />
    <path d="M5 3v10M11 3v10M2 6.4h3M11 6.4h3M2 9.6h3M11 9.6h3" />
  {:else if name === 'layers'}
    <path d="M8 2.2 13.6 5.4 8 8.6 2.4 5.4z" />
    <path d="M2.4 8.2 8 11.4l5.6-3.2" />
    <path d="M2.4 10.9 8 14l5.6-3.1" />
  {:else if name === 'chevron-down'}
    <path d="M4 6l4 4 4-4" />
  {:else if name === 'chevron-up'}
    <path d="M4 10l4-4 4 4" />
  {:else if name === 'chevron-left'}
    <path d="M10 4 6 8l4 4" />
  {:else if name === 'chevron-right'}
    <path d="M6 4l4 4-4 4" />
  {:else if name === 'zoom-in'}
    <circle cx="7" cy="7" r="4.2" />
    <path d="M10.2 10.2 13.6 13.6M7 5.2v3.6M5.2 7h3.6" />
  {:else if name === 'zoom-out'}
    <circle cx="7" cy="7" r="4.2" />
    <path d="M10.2 10.2 13.6 13.6M5.2 7h3.6" />
  {:else if name === 'fit'}
    <path d="M2.6 6V3.6a1 1 0 0 1 1-1H6M10 2.6h2.4a1 1 0 0 1 1 1V6M13.4 10v2.4a1 1 0 0 1-1 1H10M6 13.4H3.6a1 1 0 0 1-1-1V10" />
    <rect x="5.6" y="5.6" width="4.8" height="4.8" rx="1" />
  {:else if name === 'x'}
    <path d="M4 4l8 8M12 4l-8 8" />
  {:else if name === 'copy'}
    <rect x="5.4" y="5.4" width="7.6" height="7.6" rx="1.6" />
    <path d="M10.6 5.4V4.2A1.2 1.2 0 0 0 9.4 3H4.2A1.2 1.2 0 0 0 3 4.2v5.2a1.2 1.2 0 0 0 1.2 1.2h1.2" />
  {:else if name === 'check'}
    <path d="M3 8.4 6.4 11.8 13 4.6" />
  {:else if name === 'alert'}
    <path d="M8 2.4 14 13H2z" />
    <path d="M8 6.4v3.2M8 11.2v.2" />
  {:else if name === 'heart'}
    <path
      d="M8 13.2s-4.8-2.9-4.8-6.3A2.7 2.7 0 0 1 8 5.1a2.7 2.7 0 0 1 4.8 1.8c0 3.4-4.8 6.3-4.8 6.3z"
      fill="currentColor"
      stroke="none"
    />
  {:else if name === 'folder'}
    <path d="M2.2 4.4a1 1 0 0 1 1-1h3l1.4 1.6h5.2a1 1 0 0 1 1 1v5.6a1 1 0 0 1-1 1H3.2a1 1 0 0 1-1-1z" />
  {:else if name === 'gamepad'}
    <rect x="1.8" y="4.6" width="12.4" height="7" rx="3.2" />
    <path d="M4.8 7v2.2M3.7 8.1h2.2M10.4 7.6h.2M12 9h.2" />
  {:else if name === 'plug'}
    <path d="M6 2.6v3M10 2.6v3M4.2 5.6h7.6v3.2a3.8 3.8 0 0 1-7.6 0zM8 12.6v1.6" />
  {:else if name === 'refresh'}
    <path d="M13.2 8a5.2 5.2 0 1 1-1.5-3.7" />
    <path d="M13.4 2.6v3.2h-3.2" />
  {:else if name === 'panel'}
    <rect x="2.2" y="2.8" width="11.6" height="10.4" rx="2" />
    <path d="M10 2.8v10.4" />
  {:else if name === 'clock'}
    <circle cx="8" cy="8" r="5.4" />
    <path d="M8 5v3.2l2.2 1.2" />
  {:else if name === 'step-back'}
    <path d="M4.4 3.4v9.2" />
    <path d="M12 3.6v8.8L6 8z" fill="currentColor" stroke="none" />
  {:else if name === 'step-forward'}
    <path d="M11.6 3.4v9.2" />
    <path d="M4 3.6v8.8L10 8z" fill="currentColor" stroke="none" />
  {:else if name === 'map'}
    <path d="M2.4 4.2 6 2.8l4 1.6 3.6-1.4v9.2L10 13.6 6 12l-3.6 1.4z" />
    <path d="M6 2.8V12M10 4.4v9.2" />
  {:else if name === 'info'}
    <circle cx="8" cy="8" r="5.4" />
    <path d="M8 7.2v3.2M8 5.2v.2" />
  {:else if name === 'spinner'}
    <path d="M8 2.4a5.6 5.6 0 1 0 5.6 5.6" />
  {:else if name === 'mountain'}
    <path d="M1.8 12.6 6.2 5l2.8 4.2L10.6 7l3.6 5.6z" />
    <circle cx="11.6" cy="4.4" r="1.1" fill="currentColor" stroke="none" />
  {:else if name === 'settings'}
    <circle cx="8" cy="8" r="2.3" />
    <path d="M8 2.2v1.4M8 12.4v1.4M2.2 8h1.4M12.4 8h1.4M3.9 3.9l1 1M11.1 11.1l1 1M12.1 3.9l-1 1M4.9 11.1l-1 1" />
  {:else if name === 'trash'}
    <path d="M2.8 4.4h10.4M6.2 4.4V3.2a.8.8 0 0 1 .8-.8h2a.8.8 0 0 1 .8.8v1.2M4 4.4l.6 8a1 1 0 0 0 1 .9h4.8a1 1 0 0 0 1-.9l.6-8M6.6 6.8v4M9.4 6.8v4" />
  {/if}
</svg>

<style>
  .icon {
    display: inline-block;
    flex: none;
    vertical-align: -0.14em;
  }
</style>
