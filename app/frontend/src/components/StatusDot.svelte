<script lang="ts">
  // 状态双编码的「色点」部分：颜色由 tone 决定，文字由调用方同时给出。
  let {
    tone = 'muted',
    pulse = false,
    size = 7,
  }: {
    tone?: 'ok' | 'live' | 'warn' | 'muted' | 'error' | 'purple' | 'idle';
    pulse?: boolean;
    size?: number;
  } = $props();
</script>

<span
  class="status-dot tone-{tone}"
  class:pulse
  style="width:{size}px;height:{size}px"
  aria-hidden="true"
></span>

<style>
  .status-dot {
    display: inline-block;
    flex: none;
    border-radius: 50%;
    background: var(--text-3);
  }
  .tone-ok {
    background: var(--teal);
  }
  .tone-live {
    background: var(--teal-bright);
    box-shadow: 0 0 0 3px rgba(93, 202, 165, 0.16);
  }
  .tone-warn {
    background: var(--amber);
  }
  .tone-muted {
    background: #4c5562;
  }
  .tone-idle {
    background: #5c6673;
  }
  .tone-error {
    background: var(--red);
  }
  .tone-purple {
    background: var(--purple);
  }
  .pulse {
    animation: dot-pulse 1.5s ease-in-out infinite;
  }
  @keyframes dot-pulse {
    0%,
    100% {
      opacity: 1;
    }
    50% {
      opacity: 0.45;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .pulse {
      animation: none;
    }
  }
</style>
