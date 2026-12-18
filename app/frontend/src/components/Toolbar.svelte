<script lang="ts">
  import { store, recorderPhaseLabel } from '../lib/state.svelte';
  import { confirmDeleteMap } from '../lib/projectActions';
  import { formatClock, formatPercent } from '../lib/format';
  import Icon from './Icon.svelte';
  import StatusDot from './StatusDot.svelte';
  import PanelSlot from './PanelSlot.svelte';

  let { onsettings }: { onsettings?: () => void } = $props();

  // 录制计时：以后端 elapsed_s 为基准，前端每 0.5s 插值，避免倒计时跳动。
  let now = $state(Date.now());
  $effect(() => {
    const t = setInterval(() => {
      now = Date.now();
    }, 500);
    return () => clearInterval(t);
  });

  const rec = $derived(store.state.recorder);
  const phase = $derived(rec.state || 'idle');
  const current = $derived(rec.current);
  const isRecording = $derived(phase === 'recording');
  const isArmed = $derived(phase === 'armed');
  const isError = $derived(phase === 'error');
  const wantArm = $derived(phase === 'idle' || isError);

  const elapsed = $derived.by(() => {
    if (!current) return 0;
    const base = current.elapsed_s || 0;
    if (phase !== 'recording') return base;
    const delta = store.stateSyncedAt ? (now - store.stateSyncedAt) / 1000 : 0;
    return base + Math.max(0, delta);
  });

  const busyRec = $derived(store.isAnyPending('recorder.arm', 'recorder.disarm'));
  const busyProject = $derived(store.isPending('project.select'));
  const busyDelete = $derived(store.isAnyPending('rooms.delete', 'project.delete'));
  const hasProject = $derived(!!store.state.project.map_key);

  const phaseTone = $derived.by(():
    | 'ok'
    | 'live'
    | 'warn'
    | 'muted'
    | 'error'
    | 'purple'
    | 'idle' => {
    if (phase === 'recording') return 'live';
    if (phase === 'armed') return 'purple';
    if (phase === 'error') return 'error';
    if (phase === 'idle') return 'idle';
    return 'muted';
  });

  async function toggleRecorder() {
    if (busyRec) return;
    if (wantArm) await store.call('recorder.arm', {});
    else await store.call('recorder.disarm', {});
  }

  interface ProjectOption {
    key: string;
    title: string;
  }

  const options = $derived.by(() => {
    const map = new Map<string, ProjectOption>();
    const p = store.state.project;
    if (p.map_key) map.set(p.map_key, { key: p.map_key, title: p.title || p.map_key });
    for (const s of store.state.session_list) {
      if (!s.map_key) continue;
      const existing = map.get(s.map_key);
      if (!existing) {
        map.set(s.map_key, { key: s.map_key, title: s.title || s.map_key });
      } else if ((!existing.title || existing.title === existing.key) && s.title) {
        existing.title = s.title;
      }
    }
    return [...map.values()];
  });

  const selectedKey = $derived(store.state.project.map_key ?? '');

  async function onSelectProject(e: Event) {
    const el = e.currentTarget as HTMLSelectElement;
    const key = el.value;
    if (!key || key === store.state.project.map_key) return;
    const res = await store.call('project.select', { map_key: key });
    if (!res.ok) {
      el.value = store.state.project.map_key ?? '';
    }
  }

  const obs = $derived(rec.obs);
  const celeste = $derived(rec.celeste);
  const diskFree = $derived(rec.disk_free_bytes ?? 0);
  const diskLow = $derived(rec.disk_low === true);
  const diskGb = $derived((diskFree / 1024 ** 3).toFixed(1));
  const exportState = $derived(store.state.export);
  const exporting = $derived(exportState.status === 'running');
  const exportPercent = $derived(formatPercent(exportState.progress));
</script>

<header class="toolbar">
  <div class="tb-group tb-brand">
    <span class="brand-mark" aria-hidden="true">
      <Icon name="mountain" size={17} />
    </span>
    <div class="brand-text" title="Celeste Auto Run Cut desk · 蔚蓝跑图自动剪辑台">
      <span class="brand-name">Celeste Auto Run Cut desk</span>
      <span class="brand-sub">蔚蓝跑图自动剪辑台</span>
    </div>
    {#if store.mock}
      <span class="mock-tag" title="?mock=1 演示模式：数据来自本地模拟，未连接后端">MOCK</span>
    {/if}
  </div>

  <div class="tb-sep" aria-hidden="true"></div>

  <div class="tb-group tb-rec">
    <button
      class="btn btn-record"
      class:stop={!wantArm}
      class:busy={busyRec}
      disabled={busyRec}
      onclick={toggleRecorder}
      title={wantArm ? '开始录制（R）：进入非大厅地图后自动开录' : '停止录制（R）：停止并回到待机'}
    >
      {#if busyRec}
        <span class="spin"><Icon name="spinner" size={14} /></span>
      {:else}
        <Icon name={wantArm ? 'record' : 'stop'} size={13} />
      {/if}
      <span>{busyRec ? (wantArm ? '正在就绪…' : '正在停止…') : wantArm ? '开始录制' : '停止录制'}</span>
    </button>

    <div class="rec-status">
      <span class="rec-phase" data-phase={phase}>
        <StatusDot tone={phaseTone} pulse={isRecording} size={7} />
        <span>{recorderPhaseLabel(phase)}</span>
      </span>
      {#if isRecording && current}
        <span class="rec-timer mono" title="本场录制时长">{formatClock(elapsed)}</span>
        <span class="rec-map" title={current.title || current.map_key}>{current.title || current.map_key}</span>
      {:else if isArmed}
        <span class="rec-hint">进入地图自动开录</span>
      {:else if isError}
        <span class="rec-error" title={obs.error || ''}>{obs.error || 'OBS 连接异常'}</span>
      {:else if store.mock}
        <span class="rec-hint">演示数据</span>
      {/if}
    </div>
  </div>

  <div class="tb-sep" aria-hidden="true"></div>

  <div class="tb-group tb-env">
    <span
      class="env-item"
      class:off={!obs.connected}
      title={obs.connected
        ? 'OBS WebSocket 已连接'
        : obs.error
          ? `OBS 未连接：${obs.error}`
          : 'OBS 未连接'}
    >
      <StatusDot tone={obs.connected ? 'ok' : 'muted'} size={6} />
      <span class="env-label">OBS</span>
      <span class="env-state">{obs.connected ? '已连接' : obs.error ? '异常' : '未连接'}</span>
    </span>
    <span class="env-item" class:off={!celeste.running} title="Celeste 游戏进程状态">
      <StatusDot tone={celeste.running ? 'ok' : 'muted'} size={6} />
      <span class="env-label">Celeste</span>
      <span class="env-state">{celeste.running ? '运行中' : '未运行'}</span>
    </span>
    {#if diskFree > 0}
      <span
        class="env-item"
        class:low={diskLow}
        title={diskLow
          ? '输出盘剩余空间：不足 2 GB，录制可能自动停止/无法开始'
          : '输出盘剩余空间'}
      >
        <StatusDot tone={diskLow ? 'error' : 'ok'} size={6} />
        <span class="env-label">磁盘</span>
        <span class="env-state">{diskGb} GB</span>
      </span>
    {/if}
  </div>

  <div class="tb-spacer"></div>

  <div class="tb-group tb-project">
    <label class="project-select" class:busy={busyProject} title={selectedKey || '当前项目'}>
      <span class="project-icon"><Icon name="map" size={14} /></span>
      <select
        aria-label="选择项目"
        value={selectedKey}
        disabled={busyProject || options.length === 0}
        onchange={onSelectProject}
      >
        {#if options.length === 0}
          <option value="">暂无项目</option>
        {/if}
        {#each options as opt (opt.key)}
          <option value={opt.key}>{opt.title}</option>
        {/each}
      </select>
      <span class="select-caret"><Icon name="chevron-down" size={12} /></span>
    </label>
    <button
      class="tb-del-map"
      class:busy={store.isPending('project.delete')}
      aria-label="删除当前地图"
      disabled={!hasProject || isRecording || busyDelete || busyProject}
      title={isRecording ? '录制中不能删除' : !hasProject ? '当前没有可删除的地图' : '删除当前地图'}
      onclick={() => void confirmDeleteMap()}
    >
      {#if store.isPending('project.delete')}
        <span class="spin"><Icon name="spinner" size={13} /></span>
      {:else}
        <Icon name="trash" size={14} />
      {/if}
    </button>
  </div>

  <div class="tb-group tb-settings-group">
    <button
      class="tb-settings"
      type="button"
      aria-label="设置"
      title="设置 · 保存位置"
      onclick={() => onsettings?.()}
    >
      <Icon name="settings" size={15} />
    </button>
  </div>

  <div class="tb-group tb-plugins">
    <PanelSlot slot="toolbar-right" />
  </div>

  <button
    class="btn btn-primary btn-export"
    class:running={exporting}
    onclick={() => (store.exportOpen = true)}
    title="打开导出面板（淡入淡出可选，默认硬切）"
  >
    {#if exporting}
      <span class="spin"><Icon name="spinner" size={14} /></span>
      <span>生成中 {exportPercent}</span>
    {:else}
      <Icon name="film" size={14} />
      <span>生成成片</span>
    {/if}
  </button>
</header>

<style>
  .toolbar {
    flex: none;
    height: 52px;
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 0 14px;
    background: var(--bg-1);
    border-bottom: 1px solid var(--border);
    position: relative;
    z-index: 20;
    min-width: 0;
  }

  .tb-group {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }

  .tb-spacer {
    flex: 1 1 0;
    min-width: 0;
  }

  .tb-sep {
    width: 1px;
    height: 22px;
    background: var(--border);
    flex: none;
  }

  .tb-brand {
    gap: 9px;
    flex: none;
  }

  .brand-mark {
    width: 28px;
    height: 28px;
    border-radius: 8px;
    display: grid;
    place-items: center;
    color: var(--teal);
    background: rgba(93, 202, 165, 0.1);
    border: 1px solid rgba(93, 202, 165, 0.24);
  }

  .brand-text {
    display: flex;
    flex-direction: column;
    line-height: 1.15;
  }

  .brand-name {
    font-size: 12px;
    font-weight: 650;
    letter-spacing: 0.01em;
    color: var(--text-1);
    white-space: nowrap;
  }

  .brand-sub {
    font-size: 10.5px;
    color: var(--text-3);
    letter-spacing: 0.02em;
  }

  .mock-tag {
    font-family: var(--font-mono);
    font-size: 9.5px;
    letter-spacing: 0.06em;
    color: var(--purple);
    background: rgba(175, 169, 236, 0.1);
    border: 1px solid rgba(175, 169, 236, 0.26);
    border-radius: 5px;
    padding: 1px 5px;
    line-height: 1.3;
  }

  .tb-rec {
    gap: 10px;
    flex: none;
  }

  .rec-status {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    font-size: 12px;
    color: var(--text-2);
  }

  .rec-phase {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--text-2);
    white-space: nowrap;
  }

  .rec-phase[data-phase='recording'] {
    color: var(--teal-bright);
  }

  .rec-phase[data-phase='armed'] {
    color: var(--purple);
  }

  .rec-phase[data-phase='error'] {
    color: var(--red);
  }

  .rec-timer {
    font-size: 13px;
    color: var(--text-1);
    padding: 2px 7px;
    border-radius: 6px;
    background: var(--bg-2);
    border: 1px solid var(--border);
    line-height: 1.2;
  }

  .rec-map {
    max-width: 150px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-2);
    font-size: 12px;
  }

  .rec-hint {
    font-size: 11.5px;
    color: var(--text-3);
    white-space: nowrap;
  }

  .rec-error {
    font-size: 11.5px;
    color: var(--red);
    max-width: 190px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .tb-env {
    gap: 12px;
    flex: none;
  }

  .env-item {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 11.5px;
    color: var(--text-2);
    white-space: nowrap;
    cursor: default;
  }

  .env-item.off .env-state {
    color: var(--text-3);
  }

  .env-item.low .env-label,
  .env-item.low .env-state {
    color: var(--red);
  }

  .env-label {
    color: var(--text-2);
    font-weight: 550;
  }

  .env-state {
    color: var(--text-3);
  }

  .tb-project {
    flex: none;
    gap: 6px;
  }

  .tb-del-map {
    flex: none;
    width: 30px;
    height: 32px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    border: 1px solid var(--border);
    border-radius: 8px;
    color: var(--text-3);
    cursor: pointer;
    transition:
      background 0.14s ease,
      border-color 0.14s ease,
      color 0.14s ease;
  }

  .tb-del-map:hover:not(:disabled) {
    background: rgba(240, 149, 149, 0.09);
    border-color: rgba(240, 149, 149, 0.38);
    color: #f0a8a8;
  }

  .tb-del-map:disabled {
    opacity: 0.38;
    cursor: not-allowed;
  }

  .tb-del-map.busy:disabled {
    opacity: 0.7;
    cursor: progress;
  }

  .tb-settings-group {
    flex: none;
  }

  .tb-settings {
    flex: none;
    width: 30px;
    height: 32px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    border: 1px solid var(--border);
    border-radius: 8px;
    color: var(--text-3);
    cursor: pointer;
    transition:
      background 0.14s ease,
      border-color 0.14s ease,
      color 0.14s ease;
  }

  .tb-settings:hover {
    background: var(--bg-3);
    border-color: var(--border-strong);
    color: var(--text-1);
  }

  .project-select {
    position: relative;
    display: inline-flex;
    align-items: center;
    height: 32px;
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding-left: 9px;
    color: var(--text-2);
    transition: border-color 0.15s ease, background 0.15s ease;
  }

  .project-select:hover {
    border-color: var(--border-strong);
    background: var(--bg-3);
  }

  .project-select:focus-within {
    border-color: rgba(93, 202, 165, 0.5);
    outline: none;
  }

  .project-select.busy {
    opacity: 0.65;
  }

  .project-icon {
    display: inline-flex;
    color: var(--text-3);
    margin-right: 4px;
  }

  .project-select select {
    appearance: none;
    -webkit-appearance: none;
    background: transparent;
    border: 0;
    outline: none;
    color: var(--text-1);
    font-family: inherit;
    font-size: 12.5px;
    font-weight: 500;
    height: 100%;
    padding: 0 26px 0 2px;
    max-width: 230px;
    text-overflow: ellipsis;
    cursor: pointer;
  }

  .project-select select:disabled {
    cursor: not-allowed;
    color: var(--text-3);
  }

  .project-select select option {
    background: var(--bg-2);
    color: var(--text-1);
  }

  .select-caret {
    position: absolute;
    right: 8px;
    top: 50%;
    transform: translateY(-50%);
    pointer-events: none;
    color: var(--text-3);
    display: inline-flex;
  }

  .tb-plugins {
    flex: none;
    gap: 6px;
  }

  .tb-plugins :global(.panel-slot) {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .btn-export {
    flex: none;
    min-width: 108px;
    justify-content: center;
  }

  .btn-export.running {
    color: var(--teal-bright);
    border-color: rgba(93, 202, 165, 0.35);
    background: rgba(93, 202, 165, 0.1);
  }

  .btn-export.running:hover {
    background: rgba(93, 202, 165, 0.14);
  }

  @media (max-width: 1420px) {
    .toolbar {
      gap: 9px;
      padding: 0 11px;
    }
    .rec-map {
      max-width: 140px;
    }
    .project-select select {
      max-width: 200px;
    }
  }

  @media (max-width: 1260px) {
    .brand-sub {
      display: none;
    }
    .env-state {
      display: none;
    }
    .rec-hint {
      display: none;
    }
  }

  @media (max-width: 1100px) {
    .tb-env {
      display: none;
    }
  }
</style>
