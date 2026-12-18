<script lang="ts">
  // 设置对话框：视频保存目录 / 游戏账本目录（录制中只读）；视觉沿用 ConfirmDialog 的遮罩与卡片。
  import { store } from '../lib/state.svelte';
  import Icon from './Icon.svelte';

  let { open = $bindable(false) }: { open?: boolean } = $props();

  let outRoot = $state('');
  let ledgerRoot = $state('');
  let dialogEl: HTMLDivElement | undefined = $state();
  let lastFocused: HTMLElement | null = null;
  let wasOpen = false;

  const settings = $derived(store.state.settings);
  const busy = $derived(store.isAnyPending('settings.set'));
  const recordingNow = $derived(
    store.state.recorder.state === 'recording' || settings.recording === true,
  );
  const locked = $derived(recordingNow || busy);

  // 打开时从 state.settings 初始化输入值
  $effect(() => {
    if (open && !wasOpen) {
      outRoot = store.state.settings.out_root;
      ledgerRoot = store.state.settings.ledger_root;
    }
    wasOpen = open;
  });

  // 打开时聚焦弹层，关闭后恢复原焦点
  $effect(() => {
    if (!open) {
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

  function close(): void {
    open = false;
  }

  function resetDefaults(): void {
    if (locked) return;
    outRoot = settings.out_root_default;
    ledgerRoot = settings.ledger_root_default;
  }

  async function save(): Promise<void> {
    if (locked) return;
    const res = await store.call('settings.set', {
      out_root: outRoot.trim(),
      ledger_root: ledgerRoot.trim(),
    });
    if (res.ok) {
      store.showToast('success', '保存位置已更新');
      close();
    }
  }

  function onWindowKeydown(e: KeyboardEvent): void {
    if (!open) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      close();
    }
  }
</script>

<svelte:window onkeydown={onWindowKeydown} />

{#if open}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div
    class="settings-backdrop"
    onclick={(e) => {
      if (e.target === e.currentTarget) close();
    }}
  >
    <div
      class="settings-card"
      role="dialog"
      aria-modal="true"
      aria-labelledby="settings-title"
      tabindex="-1"
      bind:this={dialogEl}
    >
      <header class="settings-head">
        <span class="settings-icon">
          <Icon name="settings" size={17} />
        </span>
        <h2 id="settings-title" class="settings-title">设置 · 保存位置</h2>
        <button class="settings-close" aria-label="关闭设置" onclick={close}>
          <Icon name="x" size={14} />
        </button>
      </header>

      <div class="settings-body">
        <p class="settings-desc">
          视频保存目录（默认在软件目录 <code>videos/</code>）与 Celeste 的游戏账本目录（内部目录名沿用 <code>ClearCut</code>）。录制中不能修改。
        </p>

        {#if recordingNow}
          <div class="settings-warn" role="status">
            <Icon name="alert" size={13} />
            <span>录制中不能修改保存位置</span>
          </div>
        {/if}

        <label class="settings-field">
          <span class="field-label">视频保存目录</span>
          <input
            class="field-input mono"
            type="text"
            spellcheck="false"
            autocomplete="off"
            bind:value={outRoot}
            disabled={locked}
            placeholder={settings.out_root_default || '默认：<软件目录>\\videos'}
          />
          <span class="field-hint">
            默认：<span class="mono">{settings.out_root_default || '—'}</span>
          </span>
        </label>

        <label class="settings-field">
          <span class="field-label">游戏账本目录</span>
          <input
            class="field-input mono"
            type="text"
            spellcheck="false"
            autocomplete="off"
            bind:value={ledgerRoot}
            disabled={locked}
            placeholder={settings.ledger_root_default || '通常是 <Celeste目录>\\ClearCut'}
          />
          <span class="field-hint">
            通常是 <span class="mono">&lt;Celeste目录&gt;\ClearCut</span>，启动一次游戏后才会出现。默认：<span
              class="mono">{settings.ledger_root_default || '—'}</span
            >
          </span>
        </label>

        <div class="settings-softdir">
          <span class="field-label">软件目录</span>
          <span class="softdir-val mono" title={settings.software_root || ''}>
            {settings.software_root || '—'}
          </span>
        </div>
      </div>

      <footer class="settings-foot">
        <button class="btn settings-reset" disabled={locked} onclick={resetDefaults}>
          恢复默认
        </button>
        <span class="foot-spacer"></span>
        <button class="btn settings-cancel" disabled={busy} onclick={close}>取消</button>
        <button
          class="btn settings-save"
          disabled={locked}
          onclick={() => {
            void save();
          }}
        >
          {#if busy}
            <span class="spin"><Icon name="spinner" size={13} /></span>
            <span>保存中…</span>
          {:else}
            <span>保存</span>
          {/if}
        </button>
      </footer>
    </div>
  </div>
{/if}

<style>
  .settings-backdrop {
    position: fixed;
    inset: 0;
    z-index: 65;
    background: rgba(6, 8, 11, 0.66);
    display: grid;
    place-items: center;
    padding: 24px;
    animation: settings-fade-in 0.14s ease;
  }

  @keyframes settings-fade-in {
    from {
      opacity: 0;
    }
    to {
      opacity: 1;
    }
  }

  .settings-card {
    width: min(540px, 100%);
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

  .settings-head {
    flex: none;
    display: flex;
    align-items: flex-start;
    gap: 11px;
    padding: 15px 14px 12px 17px;
  }

  .settings-icon {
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

  .settings-title {
    flex: 1;
    min-width: 0;
    margin: 5px 0 0;
    font-size: 14.5px;
    font-weight: 640;
    line-height: 1.4;
    color: var(--text-1);
    overflow-wrap: anywhere;
  }

  .settings-close {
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

  .settings-close:hover {
    background: var(--bg-2);
    color: var(--text-1);
  }

  .settings-body {
    padding: 0 18px 16px 17px;
    display: flex;
    flex-direction: column;
    gap: 12px;
    overflow-y: auto;
    min-height: 0;
  }

  .settings-desc {
    margin: 0;
    font-size: 12px;
    line-height: 1.65;
    color: var(--text-2);
    overflow-wrap: anywhere;
  }

  .settings-desc code {
    font-size: 11px;
    color: var(--text-1);
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-radius: 4px;
    padding: 0 4px;
  }

  .settings-warn {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 7px 10px;
    border-radius: 8px;
    border: 1px solid rgba(239, 159, 39, 0.28);
    background: rgba(239, 159, 39, 0.07);
    color: #f0bd72;
    font-size: 11.5px;
  }

  .settings-field {
    display: flex;
    flex-direction: column;
    gap: 5px;
    min-width: 0;
  }

  .field-label {
    font-size: 11.5px;
    font-weight: 550;
    color: var(--text-2);
  }

  .field-input {
    width: 100%;
    height: 32px;
    padding: 0 9px;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: var(--bg-2);
    color: var(--text-1);
    font-size: 11.5px;
    outline: none;
    transition: border-color 0.14s ease, background 0.14s ease;
  }

  .field-input:hover:not(:disabled) {
    border-color: var(--border-strong);
  }

  .field-input:focus {
    border-color: rgba(93, 202, 165, 0.5);
    background: var(--bg-3);
  }

  .field-input:disabled {
    opacity: 0.55;
    cursor: not-allowed;
  }

  .field-hint {
    font-size: 10.5px;
    line-height: 1.5;
    color: var(--text-3);
    overflow-wrap: anywhere;
  }

  .settings-softdir {
    display: flex;
    align-items: baseline;
    gap: 8px;
    padding: 7px 10px;
    border-radius: 8px;
    border: 1px dashed var(--border);
    background: var(--bg-2);
    min-width: 0;
  }

  .settings-softdir .field-label {
    flex: none;
    font-size: 10.5px;
    color: var(--text-3);
  }

  .softdir-val {
    flex: 1;
    min-width: 0;
    font-size: 10.5px;
    color: var(--text-2);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .settings-foot {
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 11px 16px;
    border-top: 1px solid var(--border);
    background: var(--bg-1);
  }

  .foot-spacer {
    flex: 1;
  }

  .settings-reset {
    height: 32px;
    padding: 0 10px;
    font-size: 12px;
    background: transparent;
    border-color: var(--border);
    color: var(--text-2);
  }

  .settings-cancel,
  .settings-save {
    min-width: 78px;
    height: 32px;
  }

  .settings-save {
    background: rgba(93, 202, 165, 0.15);
    border-color: rgba(93, 202, 165, 0.42);
    color: var(--teal-bright);
    font-weight: 600;
  }

  .settings-save:hover:not(:disabled) {
    background: rgba(93, 202, 165, 0.23);
    border-color: rgba(93, 202, 165, 0.6);
  }

  @media (prefers-reduced-motion: reduce) {
    .settings-backdrop {
      animation: none;
    }
  }
</style>
