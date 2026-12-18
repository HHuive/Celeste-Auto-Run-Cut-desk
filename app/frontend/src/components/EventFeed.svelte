<script lang="ts">
  // 底部可折叠事件 / 判定流：由状态树 diff 与本地事件推导，最新在底部并自动滚动。
  import { store } from '../lib/state.svelte';
  import { formatLogTime } from '../lib/format';
  import Icon from './Icon.svelte';

  let expanded = $state(true);
  let bodyEl: HTMLDivElement | undefined = $state();

  const events = $derived(store.events);
  const last = $derived(events.length > 0 ? events[events.length - 1] : null);

  $effect(() => {
    const n = events.length;
    if (!expanded || !bodyEl) return;
    void n;
    bodyEl.scrollTop = bodyEl.scrollHeight;
  });
</script>

<footer class="event-feed" class:collapsed={!expanded}>
  <button
    class="ef-head"
    onclick={() => (expanded = !expanded)}
    aria-expanded={expanded}
    aria-controls="ef-body"
    title={expanded ? '收起事件流' : '展开事件流'}
  >
    <span class="ef-chev"><Icon name={expanded ? 'chevron-down' : 'chevron-up'} size={13} /></span>
    <span class="ef-label">事件 / 判定流</span>
    <span class="ef-count mono">{events.length}</span>
    {#if last}
      <span class="ef-last">
        <span class="ef-mark level-{last.level}"></span>
        <span class="ef-last-title">{last.title}</span>
        {#if last.detail}<span class="ef-last-detail">{last.detail}</span>{/if}
      </span>
    {/if}
    <span class="ef-spacer"></span>
    <span class="ef-toggle-text">{expanded ? '收起' : '展开'}</span>
  </button>

  {#if expanded}
    <div id="ef-body" class="ef-body" bind:this={bodyEl} role="log" aria-live="polite">
      {#if events.length === 0}
        <div class="ef-empty">暂无事件 · 录制启停、进房、过房、死亡与导出进度会实时出现在这里</div>
      {:else}
        {#each events as ev (ev.id)}
          <div class="ef-row level-{ev.level}">
            <span class="ef-time mono">{formatLogTime(ev.ts)}</span>
            <span class="ef-mark"></span>
            <span class="ef-row-title">{ev.title}</span>
            {#if ev.detail}
              <span class="ef-row-detail" title={ev.detail}>{ev.detail}</span>
            {/if}
          </div>
        {/each}
      {/if}
    </div>
  {/if}
</footer>

<style>
  .event-feed {
    flex: none;
    background: var(--bg-1);
    border-top: 1px solid var(--border);
    display: flex;
    flex-direction: column;
    min-height: 0;
    position: relative;
    z-index: 15;
  }

  .ef-head {
    height: 28px;
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    padding: 0 14px;
    background: transparent;
    border: 0;
    color: var(--text-2);
    font-family: inherit;
    font-size: 11.5px;
    cursor: pointer;
    text-align: left;
    transition: background 0.14s ease;
  }

  .ef-head:hover {
    background: rgba(255, 255, 255, 0.025);
  }

  .ef-chev {
    display: inline-flex;
    color: var(--text-3);
  }

  .ef-label {
    font-weight: 600;
    letter-spacing: 0.02em;
    color: var(--text-2);
    white-space: nowrap;
  }

  .ef-count {
    font-size: 10px;
    color: var(--text-3);
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-radius: 999px;
    padding: 0 6px;
    line-height: 1.55;
  }

  .ef-last {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    flex: 0 1 auto;
    overflow: hidden;
    font-size: 11px;
    color: var(--text-3);
    white-space: nowrap;
  }

  .ef-last-title {
    flex: none;
    color: var(--text-2);
  }

  .ef-last-detail {
    min-width: 0;
    color: var(--text-3);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .ef-spacer {
    flex: 1;
  }

  .ef-toggle-text {
    font-size: 10.5px;
    color: var(--text-3);
    white-space: nowrap;
  }

  .ef-body {
    min-height: 46px;
    max-height: 118px;
    overflow-y: auto;
    padding: 4px 14px 8px;
    border-top: 1px solid var(--border);
  }

  .ef-empty {
    padding: 16px 0;
    font-size: 11.5px;
    color: var(--text-3);
  }

  .ef-row {
    display: flex;
    align-items: baseline;
    gap: 8px;
    padding: 2px 0;
    font-size: 11.5px;
    line-height: 1.55;
    color: var(--text-2);
    min-width: 0;
  }

  .ef-row:hover {
    color: var(--text-1);
  }

  .ef-time {
    flex: none;
    font-size: 10.5px;
    color: var(--text-3);
    width: 58px;
  }

  .ef-mark {
    flex: none;
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--text-3);
    align-self: center;
    margin-top: 1px;
  }

  .ef-mark.level-info,
  .ef-row.level-info .ef-mark,
  .ef-last .ef-mark.level-info {
    background: #7c8796;
  }

  .ef-row.level-live .ef-mark,
  .ef-last .ef-mark.level-live {
    background: var(--teal-bright);
  }

  .ef-row.level-ok .ef-mark,
  .ef-last .ef-mark.level-ok {
    background: var(--teal);
  }

  .ef-row.level-warn .ef-mark,
  .ef-last .ef-mark.level-warn {
    background: var(--amber);
  }

  .ef-row.level-error .ef-mark,
  .ef-last .ef-mark.level-error {
    background: var(--red);
  }

  .ef-row.level-muted .ef-mark,
  .ef-last .ef-mark.level-muted {
    background: #4c5562;
  }

  .ef-row.level-ok .ef-row-title {
    color: var(--teal-bright);
  }

  .ef-row.level-error .ef-row-title {
    color: var(--red);
  }

  .ef-row.level-warn .ef-row-title {
    color: #f0b765;
  }

  .ef-row.level-muted .ef-row-title {
    color: var(--text-3);
    font-weight: 450;
  }

  .ef-row-title {
    flex: none;
    color: var(--text-1);
    font-weight: 500;
  }

  .ef-row-detail {
    color: var(--text-3);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }
</style>
