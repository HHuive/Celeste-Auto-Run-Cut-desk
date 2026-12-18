<script lang="ts">
  // 全局确认对话框：危险操作二次确认；支持 Esc / 点遮罩取消、异步执行中 loading 与禁用。
  import { confirmDialog } from '../lib/confirm.svelte';
  import Icon from './Icon.svelte';

  let dialogEl: HTMLDivElement | undefined = $state();
  let lastFocused: HTMLElement | null = null;

  const req = $derived(confirmDialog.request);
  const busy = $derived(confirmDialog.busy);
  const bodyLines = $derived.by(() => {
    const body = req?.body;
    if (!body) return [];
    if (Array.isArray(body)) return body.filter((line) => line.trim().length > 0);
    return body
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter((line) => line.length > 0);
  });

  // 打开时聚焦弹层，关闭后恢复原焦点
  $effect(() => {
    if (!req) {
      if (lastFocused?.isConnected) {
        lastFocused.focus();
      }
      lastFocused = null;
      return;
    }
    if (!lastFocused) {
      lastFocused = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    }
    if (dialogEl) dialogEl.focus();
  });

  function onWindowKeydown(e: KeyboardEvent): void {
    if (!confirmDialog.request) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      confirmDialog.cancel();
    }
  }
</script>

<svelte:window onkeydown={onWindowKeydown} />

{#if req}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div
    class="confirm-backdrop"
    onclick={(e) => {
      if (e.target === e.currentTarget) confirmDialog.cancel();
    }}
  >
    <div
      class="confirm-card"
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="confirm-title"
      aria-describedby={bodyLines.length > 0 ? 'confirm-body' : undefined}
      tabindex="-1"
      bind:this={dialogEl}
    >
      <header class="confirm-head">
        <span class="confirm-icon" class:danger={req.danger}>
          <Icon name={req.icon ?? (req.danger ? 'alert' : 'info')} size={17} />
        </span>
        <h2 id="confirm-title" class="confirm-title">{req.title}</h2>
        <button
          class="confirm-close"
          aria-label="取消并关闭"
          disabled={busy}
          onclick={() => confirmDialog.cancel()}
        >
          <Icon name="x" size={14} />
        </button>
      </header>

      {#if bodyLines.length > 0}
        <div id="confirm-body" class="confirm-body">
          {#each bodyLines as line, i (i)}
            <p>{line}</p>
          {/each}
        </div>
      {/if}

      <footer class="confirm-foot">
        <button class="btn confirm-cancel" disabled={busy} onclick={() => confirmDialog.cancel()}>
          {req.cancelLabel ?? '取消'}
        </button>
        <button
          class="btn confirm-ok"
          class:danger={req.danger}
          disabled={busy}
          onclick={() => {
            void confirmDialog.confirm();
          }}
        >
          {#if busy}
            <span class="spin"><Icon name="spinner" size={13} /></span>
            <span>处理中…</span>
          {:else}
            {#if req.icon}<Icon name={req.icon} size={13} />{/if}
            <span>{req.confirmLabel ?? '确认'}</span>
          {/if}
        </button>
      </footer>
    </div>
  </div>
{/if}

<style>
  .confirm-backdrop {
    position: fixed;
    inset: 0;
    z-index: 65;
    background: rgba(6, 8, 11, 0.66);
    display: grid;
    place-items: center;
    padding: 24px;
    animation: confirm-fade-in 0.14s ease;
  }

  @keyframes confirm-fade-in {
    from {
      opacity: 0;
    }
    to {
      opacity: 1;
    }
  }

  .confirm-card {
    width: min(440px, 100%);
    max-height: calc(100vh - 48px);
    display: flex;
    flex-direction: column;
    background: var(--bg-1);
    border: 1px solid var(--border-strong);
    border-radius: 14px;
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.55);
    outline: none;
    overflow: hidden;
  }

  .confirm-head {
    flex: none;
    display: flex;
    align-items: flex-start;
    gap: 11px;
    padding: 15px 14px 12px 17px;
  }

  .confirm-icon {
    width: 32px;
    height: 32px;
    flex: none;
    border-radius: 9px;
    display: grid;
    place-items: center;
    background: rgba(93, 202, 165, 0.1);
    border: 1px solid rgba(93, 202, 165, 0.24);
    color: var(--teal);
  }

  .confirm-icon.danger {
    background: rgba(240, 149, 149, 0.1);
    border-color: rgba(240, 149, 149, 0.3);
    color: var(--red);
  }

  .confirm-title {
    flex: 1;
    min-width: 0;
    margin: 5px 0 0;
    font-size: 14.5px;
    font-weight: 640;
    line-height: 1.4;
    color: var(--text-1);
    overflow-wrap: anywhere;
  }

  .confirm-close {
    width: 28px;
    height: 28px;
    flex: none;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    border: 1px solid transparent;
    border-radius: 7px;
    color: var(--text-3);
    cursor: pointer;
    transition:
      background 0.14s ease,
      color 0.14s ease;
  }

  .confirm-close:hover:not(:disabled) {
    background: var(--bg-2);
    color: var(--text-1);
  }

  .confirm-close:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .confirm-body {
    padding: 0 18px 14px 17px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    overflow-y: auto;
    min-height: 0;
  }

  .confirm-body p {
    margin: 0;
    font-size: 12px;
    line-height: 1.65;
    color: var(--text-2);
    overflow-wrap: anywhere;
  }

  .confirm-foot {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 8px;
    padding: 11px 16px;
    border-top: 1px solid var(--border);
    background: var(--bg-1);
  }

  .confirm-cancel,
  .confirm-ok {
    min-width: 78px;
    height: 32px;
  }

  .confirm-ok {
    background: rgba(93, 202, 165, 0.15);
    border-color: rgba(93, 202, 165, 0.42);
    color: var(--teal-bright);
    font-weight: 600;
  }

  .confirm-ok:hover:not(:disabled) {
    background: rgba(93, 202, 165, 0.23);
    border-color: rgba(93, 202, 165, 0.6);
  }

  .confirm-ok.danger {
    background: rgba(240, 149, 149, 0.14);
    border-color: rgba(240, 149, 149, 0.44);
    color: #f5b4b4;
    font-weight: 600;
  }

  .confirm-ok.danger:hover:not(:disabled) {
    background: rgba(240, 149, 149, 0.23);
    border-color: rgba(240, 149, 149, 0.62);
  }

  .confirm-ok.danger:disabled {
    opacity: 0.55;
    cursor: progress;
  }

  @media (prefers-reduced-motion: reduce) {
    .confirm-backdrop {
      animation: none;
    }
  }
</style>
