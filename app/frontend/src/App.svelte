<script lang="ts">
  import { onMount } from 'svelte';
  import { store } from './lib/state.svelte';
  import { uiActions } from './lib/bridge';
  import Toolbar from './components/Toolbar.svelte';
  import MapCanvas from './components/MapCanvas.svelte';
  import OrderStrip from './components/OrderStrip.svelte';
  import Sidebar from './components/Sidebar.svelte';
  import EventFeed from './components/EventFeed.svelte';
  import ExportDialog from './components/ExportDialog.svelte';
  import ConfirmDialog from './components/ConfirmDialog.svelte';
  import SettingsDialog from './components/SettingsDialog.svelte';
  import { confirmDialog } from './lib/confirm.svelte';
  import StatusDot from './components/StatusDot.svelte';
  import Icon from './components/Icon.svelte';

  const SIDEBAR_KEY = 'cc.sidebar.collapsed';

  let sidebarCollapsed = $state(false);
  let settingsOpen = $state(false);

  onMount(() => {
    try {
      sidebarCollapsed = localStorage.getItem(SIDEBAR_KEY) === '1';
    } catch {
      /* ignore */
    }
    void store.init();
    window.addEventListener('keydown', onKeydown);
    return () => window.removeEventListener('keydown', onKeydown);
  });

  function toggleSidebar(): void {
    sidebarCollapsed = !sidebarCollapsed;
    try {
      localStorage.setItem(SIDEBAR_KEY, sidebarCollapsed ? '1' : '0');
    } catch {
      /* ignore */
    }
  }

  function isTypingTarget(t: EventTarget | null): boolean {
    if (!(t instanceof Element)) return false;
    return !!t.closest('input, textarea, select, [contenteditable="true"], [contenteditable=""]');
  }

  function onKeydown(e: KeyboardEvent): void {
    if (confirmDialog.request) return;
    if (settingsOpen) {
      if (e.key === 'Escape') {
        e.preventDefault();
        settingsOpen = false;
      }
      return;
    }
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    if (isTypingTarget(e.target)) return;

    if (e.key === 'Escape') {
      if (store.exportOpen) {
        e.preventDefault();
        store.exportOpen = false;
        return;
      }
      if (store.state.selection.room && !store.isAnyPending('rooms.select', 'rooms.deselect')) {
        e.preventDefault();
        void store.call('rooms.deselect', {});
      }
      return;
    }

    // 导出弹层打开时，其余画布/播放器快捷键不生效
    if (store.exportOpen) return;

    if (e.key === ' ' || e.code === 'Space') {
      if (store.state.selection.room && uiActions.togglePlayer) {
        e.preventDefault();
        uiActions.togglePlayer();
      }
      return;
    }

    if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
      if (store.state.selection.room && uiActions.stepPlayer) {
        e.preventDefault();
        uiActions.stepPlayer(e.key === 'ArrowRight' ? 1 : -1);
      }
      return;
    }

    if (e.key === 'r' || e.key === 'R') {
      if (store.isAnyPending('recorder.arm', 'recorder.disarm')) return;
      const phase = store.state.recorder.state;
      e.preventDefault();
      if (phase === 'idle' || phase === 'error') void store.call('recorder.arm', {});
      else void store.call('recorder.disarm', {});
    }
  }
</script>

<div class="app-shell">
  <Toolbar onsettings={() => (settingsOpen = true)} />

  {#if store.showOffline}
    <div class="offline-bar" role="status">
      <StatusDot tone="warn" pulse size={6} />
      <span class="offline-text">
        实时连接已断开 · 正在自动重连，界面保留最后一次状态
        {#if store.bootError}<span class="offline-err">（{store.bootError}）</span>{/if}
      </span>
      <button
        class="offline-retry"
        disabled={store.isPending('system.refresh')}
        onclick={() => store.retry()}>立即重试</button
      >
    </div>
  {/if}

  <main class="workspace">
    <div class="map-column">
      <MapCanvas />
      <OrderStrip />
    </div>
    <Sidebar collapsed={sidebarCollapsed} ontoggle={toggleSidebar} />
  </main>

  <EventFeed />
  <ExportDialog />
  <SettingsDialog bind:open={settingsOpen} />
  <ConfirmDialog />

  {#if store.toast}
    <div class="toast" class:error={store.toast.level === 'error'} class:success={store.toast.level === 'success'} role="status">
      <span class="toast-icon">
        <Icon name={store.toast.level === 'error' ? 'alert' : store.toast.level === 'success' ? 'check' : 'info'} size={14} />
      </span>
      <span class="toast-text">{store.toast.text}</span>
      <button class="toast-close" aria-label="关闭提示" onclick={() => (store.toast = null)}>
        <Icon name="x" size={12} />
      </button>
    </div>
  {/if}
</div>

<style>
  .app-shell {
    height: 100vh;
    height: 100dvh;
    display: flex;
    flex-direction: column;
    background: var(--bg-0);
    color: var(--text-1);
    overflow: hidden;
    min-width: 960px;
  }

  .workspace {
    flex: 1;
    min-height: 0;
    display: flex;
    position: relative;
    overflow: hidden;
  }

  .map-column {
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .offline-bar {
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 14px;
    background: rgba(239, 159, 39, 0.07);
    border-bottom: 1px solid rgba(239, 159, 39, 0.2);
    font-size: 11.5px;
    color: #dcb271;
    min-width: 0;
  }

  .offline-text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }

  .offline-err {
    color: var(--text-3);
    font-family: var(--font-mono);
    font-size: 10.5px;
  }

  .offline-retry {
    flex: none;
    margin-left: auto;
    height: 22px;
    padding: 0 8px;
    border-radius: 5px;
    border: 1px solid rgba(239, 159, 39, 0.32);
    background: rgba(239, 159, 39, 0.08);
    color: #f0bd72;
    font-family: inherit;
    font-size: 11px;
    cursor: pointer;
    transition: background 0.14s ease, border-color 0.14s ease;
  }

  .offline-retry:hover:not(:disabled) {
    background: rgba(239, 159, 39, 0.16);
    border-color: rgba(239, 159, 39, 0.5);
  }

  .offline-retry:disabled {
    opacity: 0.55;
    cursor: progress;
  }

  .toast {
    position: fixed;
    top: 64px;
    left: 50%;
    transform: translateX(-50%);
    z-index: 70;
    display: flex;
    align-items: center;
    gap: 8px;
    max-width: min(520px, calc(100vw - 48px));
    padding: 8px 10px 8px 12px;
    background: var(--bg-3);
    border: 1px solid var(--border-strong);
    border-radius: 10px;
    box-shadow: 0 10px 30px rgba(0, 0, 0, 0.4);
    color: var(--text-1);
    font-size: 12px;
    line-height: 1.45;
    animation: toast-in 0.15s ease;
  }

  .toast.error {
    border-color: rgba(240, 149, 149, 0.36);
    background: #221a1d;
  }

  .toast-icon {
    flex: none;
    display: inline-flex;
    color: var(--text-2);
  }

  .toast.error .toast-icon {
    color: var(--red);
  }

  .toast.success {
    border-color: rgba(93, 202, 165, 0.36);
    background: #15211f;
  }

  .toast.success .toast-icon {
    color: var(--teal-bright);
  }

  .toast-text {
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .toast-close {
    flex: none;
    width: 22px;
    height: 22px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    border: 0;
    border-radius: 5px;
    color: var(--text-3);
    cursor: pointer;
  }

  .toast-close:hover {
    background: rgba(255, 255, 255, 0.08);
    color: var(--text-1);
  }

  @keyframes toast-in {
    from {
      opacity: 0;
      transform: translate(-50%, -5px);
    }
    to {
      opacity: 1;
      transform: translate(-50%, 0);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .toast {
      animation: none;
    }
  }
</style>
