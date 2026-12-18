<script lang="ts">
  // 生成成片弹层：淡入淡出可选（默认关）、参与场次展示、进度条 / 结果路径 / 错误态。
  import { store } from '../lib/state.svelte';
  import { clamp, formatPercent, formatIso } from '../lib/format';
  import Icon from './Icon.svelte';
  import StatusDot from './StatusDot.svelte';

  const STORAGE_KEY = 'cc.export.fade';

  let fadeEnabled = $state(false);
  let fadeFrames = $state(5);
  let retryEnabled = $state(true);
  let retryHold = $state(1.0);
  let copied = $state(false);
  let copyTimer: ReturnType<typeof setTimeout> | null = null;
  let dialogEl: HTMLDivElement | undefined = $state();

  const project = $derived(store.state.project);
  const ex = $derived(store.state.export);
  const running = $derived(ex.status === 'running');
  const busy = $derived(store.isPending('export.film'));
  const exporting = $derived(running || busy);

  const sessions = $derived.by(() => {
    const key = project.map_key;
    const list = store.state.session_list.filter((s) => (key ? s.map_key === key : false));
    return [...list].sort((a, b) => (b.started_iso || b.id).localeCompare(a.started_iso || a.id));
  });

  const canSubmit = $derived(!exporting && sessions.length > 0);
  const progress = $derived(clamp(ex.progress || 0, 0, 100));

  const exportStatusText = $derived.by(() => {
    if (ex.status === 'running') return '导出中';
    if (ex.status === 'done') return '导出完成';
    if (ex.status === 'error') return '导出失败';
    return '等待开始';
  });

  const exportTone = $derived.by((): 'ok' | 'live' | 'warn' | 'muted' | 'error' | 'purple' | 'idle' => {
    if (ex.status === 'running') return 'live';
    if (ex.status === 'done') return 'ok';
    if (ex.status === 'error') return 'error';
    return 'idle';
  });

  // 读取上次的淡入淡出 / 重试延长选项（淡入淡出默认关，重试延长默认开 1.0s）
  $effect(() => {
    try {
      const raw = localStorage.getItem(STORAGE_KEY);
      if (raw) {
        const parsed = JSON.parse(raw) as {
          enabled?: boolean;
          frames?: number;
          retryEnabled?: boolean;
          retryHold?: number;
        };
        if (typeof parsed.enabled === 'boolean') fadeEnabled = parsed.enabled;
        if (typeof parsed.frames === 'number' && Number.isFinite(parsed.frames)) {
          fadeFrames = clamp(Math.round(parsed.frames), 1, 30);
        }
        if (typeof parsed.retryEnabled === 'boolean') retryEnabled = parsed.retryEnabled;
        if (typeof parsed.retryHold === 'number' && Number.isFinite(parsed.retryHold)) {
          retryHold = clampHold(parsed.retryHold);
        }
      }
    } catch {
      /* ignore */
    }
    return () => {
      if (copyTimer) clearTimeout(copyTimer);
    };
  });

  function clampHold(v: number): number {
    if (!Number.isFinite(v)) return 1.0;
    return clamp(Math.round(v * 2) / 2, 0.5, 3);
  }

  function setRetryHold(v: number): void {
    retryHold = clampHold(v);
    persist();
  }

  function commitHold(e: Event): void {
    const el = e.currentTarget as HTMLInputElement;
    retryHold = clampHold(Number(el.value));
    el.value = retryHold.toFixed(1);
    persist();
  }

  // 打开时聚焦弹层，便于键盘操作与 Esc 关闭
  $effect(() => {
    if (store.exportOpen && dialogEl) {
      dialogEl.focus();
    }
  });

  function persist(): void {
    try {
      localStorage.setItem(
        STORAGE_KEY,
        JSON.stringify({
          enabled: fadeEnabled,
          frames: fadeFrames,
          retryEnabled,
          retryHold,
        }),
      );
    } catch {
      /* ignore */
    }
  }

  function setFrames(n: number): void {
    fadeFrames = clamp(Math.round(n), 1, 30);
    persist();
  }

  function close(): void {
    store.exportOpen = false;
  }

  async function submit(): Promise<void> {
    if (!canSubmit) return;
    const frames = fadeEnabled ? clamp(Math.round(fadeFrames), 1, 30) : 0;
    const hold = retryEnabled ? clampHold(retryHold) : 0;
    await store.call('export.film', { fade_frames: frames, retry_hold: hold });
  }

  async function copyOutput(): Promise<void> {
    if (!ex.output) return;
    try {
      await navigator.clipboard.writeText(ex.output);
      copied = true;
      if (copyTimer) clearTimeout(copyTimer);
      copyTimer = setTimeout(() => {
        copied = false;
      }, 1600);
    } catch {
      store.showToast('error', '复制失败，请手动选择路径文本');
    }
  }

  function sessionStatus(status: string): string {
    if (status === 'recording') return '录制中';
    if (status === 'stopped') return '已停止';
    if (status === 'crashed') return '异常中断';
    if (status === 'recovered') return '已恢复';
    if (status === 'interrupted') return '中断·无录像';
    if (status === 'error') return '错误';
    return status || '未知';
  }
</script>

{#if store.exportOpen}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div
    class="dlg-backdrop"
    onclick={(e) => {
      if (e.target === e.currentTarget) close();
    }}
  >
    <div
      class="dlg"
      role="dialog"
      aria-modal="true"
      aria-labelledby="export-title"
      tabindex="-1"
      bind:this={dialogEl}
    >
      <header class="dlg-head">
        <div class="dlg-title-wrap">
          <span class="dlg-icon"><Icon name="film" size={16} /></span>
          <div class="dlg-title-text">
            <h2 id="export-title">生成成片</h2>
            <p>按过关顺序把各房间片段合并为一段成片（film.mp4）</p>
          </div>
        </div>
        <button class="dlg-close" aria-label="关闭导出面板" onclick={close}>
          <Icon name="x" size={15} />
        </button>
      </header>

      <div class="dlg-body">
        {#if project.map_key || project.title}
          <section class="dlg-section">
            <div class="dlg-label">当前项目</div>
            <div class="dlg-project">
              <div class="dp-main">
                <span class="dp-title">{project.title ?? project.map_key}</span>
                <span class="dp-key mono" title={project.map_key ?? ''}>{project.map_key}</span>
              </div>
              <div class="dp-stats">
                <span><b class="mono">{project.rooms.filter((r) => r.state === 'cleared').length}</b> 已通过</span>
                <span><b class="mono">{project.rooms.length}</b> 房间</span>
              </div>
            </div>
          </section>
        {/if}

        <section class="dlg-section">
          <div class="dlg-label">
            参与合并的场次
            <span class="count mono">{sessions.length}</span>
          </div>
          {#if sessions.length === 0}
            <div class="dlg-note">
              <span class="note-icon"><Icon name="info" size={13} /></span>
              <span>当前项目还没有录制场次，先录制一场再生成成片。</span>
            </div>
          {:else}
            <div class="sess-checks">
              {#each sessions as s (s.id)}
                <div class="sess-check" class:active={store.state.recorder.current?.session_id === s.id}>
                  <span class="chk-box"><Icon name="check" size={10} /></span>
                  <span class="sc-main">
                    <span class="sc-id mono">{s.id}</span>
                    <span class="sc-meta">
                      {sessionStatus(s.status)} · {s.rooms} 房间{#if s.complete} · 已通关{/if} · {formatIso(s.started_iso)}
                    </span>
                  </span>
                  {#if s.has_film}<span class="sc-badge">已有成片</span>{/if}
                </div>
              {/each}
            </div>
            <p class="dlg-hint">每间房取最后一次成功过关的片段；M1 合并当前项目的全部场次。</p>
          {/if}
        </section>

        <section class="dlg-section">
          <div class="dlg-label">转场效果</div>
          <div class="fade-row">
            <button
              class="switch"
              class:on={fadeEnabled}
              role="switch"
              aria-checked={fadeEnabled}
              aria-label="淡入淡出开关"
              onclick={() => {
                fadeEnabled = !fadeEnabled;
                persist();
              }}
            >
              <span class="switch-knob"></span>
            </button>
            <div class="fade-text">
              <div class="fade-title">淡入淡出</div>
              <div class="fade-sub">片段首尾淡化转场；默认关闭（硬切）</div>
            </div>
            <div class="fade-stepper" class:disabled={!fadeEnabled}>
              <button
                class="step-btn"
                aria-label="减少淡入淡出帧数"
                disabled={!fadeEnabled || fadeFrames <= 1}
                onclick={() => setFrames(fadeFrames - 1)}>−</button
              >
              <span class="step-val mono">{fadeFrames}<small> 帧</small></span>
              <button
                class="step-btn"
                aria-label="增加淡入淡出帧数"
                disabled={!fadeEnabled || fadeFrames >= 30}
                onclick={() => setFrames(fadeFrames + 1)}>+</button
              >
            </div>
          </div>
          <div class="fade-preview mono">
            {fadeEnabled
              ? `--fade ${fadeFrames} · 60fps 下约 ${(fadeFrames / 60).toFixed(2)} 秒`
              : '--fade 0 · 硬切，不做任何淡化'}
          </div>
        </section>

        <section class="dlg-section">
          <div class="dlg-label">重试停顿</div>
          <div class="fade-row">
            <button
              class="switch"
              class:on={retryEnabled}
              role="switch"
              aria-checked={retryEnabled}
              aria-label="重试后延长前一段开关"
              onclick={() => {
                retryEnabled = !retryEnabled;
                persist();
              }}
            >
              <span class="switch-knob"></span>
            </button>
            <div class="fade-text">
              <div class="fade-title">重试后延长前一段</div>
              <div class="fade-sub">下段与本段不相接时（重试过）给前段末尾多留画面；默认开启</div>
            </div>
            <div class="hold-stepper" class:disabled={!retryEnabled}>
              <button
                class="step-btn"
                aria-label="减少重试延长秒数"
                disabled={!retryEnabled || retryHold <= 0.5}
                onclick={() => setRetryHold(retryHold - 0.5)}>−</button
              >
              <input
                class="hold-input mono"
                type="number"
                min="0.5"
                max="3"
                step="0.5"
                value={retryHold.toFixed(1)}
                disabled={!retryEnabled}
                aria-label="重试后延长秒数"
                onchange={commitHold}
              />
              <span class="hold-unit">秒</span>
              <button
                class="step-btn"
                aria-label="增加重试延长秒数"
                disabled={!retryEnabled || retryHold >= 3}
                onclick={() => setRetryHold(retryHold + 0.5)}>+</button
              >
            </div>
          </div>
          <div class="fade-preview mono">
            {retryEnabled
              ? `--retry-hold ${retryHold.toFixed(1)} · 重试断档时前一段末尾多留 ${retryHold.toFixed(1)} 秒`
              : '--retry-hold 0 · 不延长前一段'}
          </div>
        </section>

        <section class="dlg-section">
          <div class="dlg-label">导出状态</div>
          <div class="export-status" data-status={ex.status}>
            <div class="es-top">
              <span class="es-state">
                <StatusDot tone={exportTone} pulse={running} size={7} />
                <span>{exportStatusText}</span>
              </span>
              <span class="es-pct mono">{formatPercent(progress)}</span>
            </div>
            <div class="es-track" role="progressbar" aria-valuenow={Math.round(progress)} aria-valuemin="0" aria-valuemax="100">
              <div class="es-fill" class:done={ex.status === 'done'} class:error={ex.status === 'error'} style="width:{progress}%"></div>
            </div>
            {#if ex.message}
              <div class="es-msg">{ex.message}</div>
            {/if}
            {#if running && store.mock}
              <div class="es-msg dim">演示模式：这是本地模拟的导出进度</div>
            {/if}
            {#if ex.status === 'done' && ex.output}
              <div class="es-output">
                <span class="out-label">成片路径</span>
                <code class="out-path">{ex.output}</code>
                <button class="btn btn-ghost btn-sm" onclick={copyOutput}>
                  <Icon name={copied ? 'check' : 'copy'} size={12} />
                  <span>{copied ? '已复制' : '复制路径'}</span>
                </button>
              </div>
            {/if}
            {#if ex.status === 'error' || (ex.error && ex.status !== 'done')}
              <div class="es-error">
                <span class="es-err-icon"><Icon name="alert" size={13} /></span>
                <span>{ex.error || ex.message || '导出失败，请检查 cut.py / ffmpeg 环境'}</span>
              </div>
            {/if}
            {#if ex.status === 'done'}
              <div class="es-done">
                <Icon name="check" size={12} />
                <span>导出完成 · 可在输出目录查看 film.mp4</span>
              </div>
            {/if}
          </div>
        </section>
      </div>

      <footer class="dlg-foot">
        <span class="foot-note"
          >{fadeEnabled ? `淡入淡出 ${fadeFrames} 帧` : '硬切'} · {retryEnabled
            ? `重试延长 ${retryHold.toFixed(1)}s`
            : '重试不延长'}</span
        >
        <span class="foot-spacer"></span>
        <button class="btn" onclick={close}>{running ? '后台运行' : '关闭'}</button>
        <button class="btn btn-primary" disabled={!canSubmit} onclick={submit}>
          {#if exporting}
            <span class="spin"><Icon name="spinner" size={13} /></span>
            <span>生成中…</span>
          {:else}
            <Icon name="film" size={13} />
            <span>{ex.status === 'done' ? '重新生成' : '开始生成'}</span>
          {/if}
        </button>
      </footer>
    </div>
  </div>
{/if}

<style>
  .dlg-backdrop {
    position: fixed;
    inset: 0;
    z-index: 60;
    background: rgba(6, 8, 11, 0.66);
    display: grid;
    place-items: center;
    padding: 24px;
    animation: fade-in 0.14s ease;
  }

  @keyframes fade-in {
    from {
      opacity: 0;
    }
    to {
      opacity: 1;
    }
  }

  .dlg {
    width: min(560px, 100%);
    max-height: calc(100vh - 48px);
    display: flex;
    flex-direction: column;
    background: var(--bg-1);
    border: 1px solid var(--border-strong);
    border-radius: 14px;
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.5);
    outline: none;
    overflow: hidden;
  }

  .dlg-head {
    flex: none;
    display: flex;
    align-items: flex-start;
    gap: 12px;
    padding: 13px 16px 11px 18px;
    border-bottom: 1px solid var(--border);
  }

  .dlg-title-wrap {
    flex: 1;
    display: flex;
    align-items: flex-start;
    gap: 11px;
    min-width: 0;
  }

  .dlg-icon {
    width: 32px;
    height: 32px;
    border-radius: 9px;
    display: grid;
    place-items: center;
    background: rgba(93, 202, 165, 0.1);
    border: 1px solid rgba(93, 202, 165, 0.24);
    color: var(--teal);
    flex: none;
  }

  .dlg-title-text {
    min-width: 0;
  }

  .dlg-title-text h2 {
    margin: 0;
    font-size: 15px;
    font-weight: 640;
    color: var(--text-1);
    line-height: 1.35;
  }

  .dlg-title-text p {
    margin: 2px 0 0;
    font-size: 11.5px;
    color: var(--text-3);
    line-height: 1.5;
  }

  .dlg-close {
    width: 28px;
    height: 28px;
    flex: none;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    border-radius: 7px;
    border: 1px solid transparent;
    color: var(--text-3);
    cursor: pointer;
    transition: background 0.14s ease, color 0.14s ease;
  }

  .dlg-close:hover {
    background: var(--bg-2);
    color: var(--text-1);
  }

  .dlg-body {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 12px 18px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .dlg-section {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .dlg-label {
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 11.5px;
    font-weight: 600;
    color: var(--text-2);
    letter-spacing: 0.02em;
  }

  .count {
    font-size: 10px;
    font-weight: 400;
    color: var(--text-3);
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-radius: 999px;
    padding: 0 6px;
    line-height: 1.6;
  }

  .dlg-project {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 9px 12px;
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-radius: 9px;
  }

  .dp-main {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .dp-title {
    font-size: 13px;
    font-weight: 550;
    color: var(--text-1);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .dp-key {
    font-size: 10px;
    color: var(--text-3);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .dp-stats {
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 2px;
    flex: none;
    font-size: 11px;
    color: var(--text-3);
    white-space: nowrap;
  }

  .dp-stats b {
    color: var(--text-1);
    font-weight: 600;
    font-size: 11.5px;
  }

  .dlg-note {
    display: flex;
    align-items: flex-start;
    gap: 7px;
    padding: 10px 12px;
    background: var(--bg-2);
    border: 1px dashed var(--border-strong);
    border-radius: 9px;
    font-size: 11.5px;
    color: var(--text-2);
    line-height: 1.55;
  }

  .note-icon {
    margin-top: 2px;
    color: var(--text-3);
    display: inline-flex;
    flex: none;
  }

  .sess-checks {
    display: flex;
    flex-direction: column;
    gap: 4px;
    max-height: 108px;
    overflow-y: auto;
  }

  .sess-check {
    display: flex;
    align-items: center;
    gap: 9px;
    padding: 7px 10px;
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-radius: 8px;
  }

  .sess-check.active {
    border-color: rgba(93, 202, 165, 0.3);
    background: rgba(93, 202, 165, 0.06);
  }

  .chk-box {
    width: 16px;
    height: 16px;
    flex: none;
    border-radius: 5px;
    display: grid;
    place-items: center;
    background: rgba(93, 202, 165, 0.14);
    border: 1px solid rgba(93, 202, 165, 0.42);
    color: var(--teal-bright);
  }

  .sc-main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }

  .sc-id {
    font-size: 11.5px;
    color: var(--text-1);
    font-weight: 550;
  }

  .sc-meta {
    font-size: 10.5px;
    color: var(--text-3);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .sc-badge {
    flex: none;
    font-size: 10px;
    color: var(--teal-bright);
    background: rgba(93, 202, 165, 0.1);
    border: 1px solid rgba(93, 202, 165, 0.26);
    border-radius: 5px;
    padding: 1px 5px;
    line-height: 1.4;
  }

  .dlg-hint {
    margin: 0;
    font-size: 10.5px;
    color: var(--text-3);
    line-height: 1.5;
  }

  .fade-row {
    display: flex;
    align-items: center;
    gap: 11px;
    padding: 8px 12px;
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-radius: 9px;
  }

  .switch {
    width: 34px;
    height: 20px;
    flex: none;
    border-radius: 999px;
    background: var(--bg-3);
    border: 1px solid var(--border-strong);
    padding: 0;
    position: relative;
    cursor: pointer;
    transition: background 0.15s ease, border-color 0.15s ease;
  }

  .switch-knob {
    position: absolute;
    top: 2px;
    left: 2px;
    width: 14px;
    height: 14px;
    border-radius: 50%;
    background: #8b95a3;
    transition: transform 0.15s ease, background 0.15s ease;
  }

  .switch.on {
    background: rgba(93, 202, 165, 0.22);
    border-color: rgba(93, 202, 165, 0.5);
  }

  .switch.on .switch-knob {
    transform: translateX(14px);
    background: var(--teal-bright);
  }

  .fade-text {
    flex: 1;
    min-width: 0;
  }

  .fade-title {
    font-size: 12.5px;
    color: var(--text-1);
    font-weight: 550;
  }

  .fade-sub {
    font-size: 10.5px;
    color: var(--text-3);
    margin-top: 1px;
    line-height: 1.4;
  }

  .fade-stepper {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 2px;
    background: var(--bg-1);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 2px;
  }

  .fade-stepper.disabled {
    opacity: 0.42;
  }

  .step-btn {
    width: 24px;
    height: 24px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    border: 0;
    border-radius: 6px;
    color: var(--text-2);
    font-size: 15px;
    line-height: 1;
    cursor: pointer;
    transition: background 0.14s ease, color 0.14s ease;
  }

  .step-btn:hover:not(:disabled) {
    background: var(--bg-3);
    color: var(--text-1);
  }

  .step-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .step-val {
    min-width: 50px;
    text-align: center;
    font-size: 11.5px;
    color: var(--text-1);
  }

  .step-val small {
    font-size: 10px;
    color: var(--text-3);
  }

  .fade-preview {
    font-size: 10.5px;
    color: var(--text-3);
    padding-left: 2px;
  }

  .hold-stepper {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 1px;
    background: var(--bg-1);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 2px;
  }

  .hold-stepper.disabled {
    opacity: 0.42;
  }

  .hold-input {
    width: 48px;
    height: 24px;
    padding: 0 3px;
    text-align: center;
    font-size: 11.5px;
    color: var(--text-1);
    background: transparent;
    border: 0;
    border-radius: 6px;
    outline: none;
    font-variant-numeric: tabular-nums;
  }

  .hold-input:focus {
    background: var(--bg-3);
  }

  .hold-input:disabled {
    cursor: not-allowed;
  }

  .hold-unit {
    font-size: 10px;
    color: var(--text-3);
    margin-right: 2px;
  }

  .export-status {
    padding: 11px 12px;
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-radius: 9px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .export-status[data-status='done'] {
    border-color: rgba(93, 202, 165, 0.28);
  }

  .export-status[data-status='error'] {
    border-color: rgba(240, 149, 149, 0.32);
  }

  .es-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .es-state {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--text-1);
    font-weight: 550;
  }

  .es-pct {
    font-size: 11.5px;
    color: var(--text-2);
  }

  .es-track {
    height: 6px;
    border-radius: 4px;
    background: rgba(255, 255, 255, 0.07);
    overflow: hidden;
  }

  .es-fill {
    height: 100%;
    border-radius: 4px;
    background: var(--teal);
    transition: width 0.15s ease;
  }

  .es-fill.error {
    background: var(--red);
  }

  .es-msg {
    font-size: 11.5px;
    color: var(--text-2);
    line-height: 1.5;
  }

  .es-msg.dim {
    color: var(--text-3);
    font-size: 10.5px;
  }

  .es-output {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 7px 9px;
    background: var(--bg-1);
    border: 1px solid var(--border);
    border-radius: 7px;
    min-width: 0;
  }

  .out-label {
    flex: none;
    font-size: 10.5px;
    color: var(--text-3);
  }

  .out-path {
    flex: 1;
    min-width: 0;
    font-family: var(--font-mono);
    font-size: 10.5px;
    color: var(--teal-bright);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .es-error {
    display: flex;
    align-items: flex-start;
    gap: 7px;
    font-size: 11.5px;
    color: var(--red);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  .es-err-icon {
    margin-top: 2px;
    flex: none;
    display: inline-flex;
  }

  .es-done {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 11px;
    color: var(--teal-bright);
  }

  .dlg-foot {
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 16px;
    border-top: 1px solid var(--border);
    background: var(--bg-1);
  }

  .foot-note {
    font-size: 11px;
    color: var(--text-3);
  }

  .foot-spacer {
    flex: 1;
  }

  .btn-ghost {
    background: transparent;
    border-color: var(--border);
    color: var(--text-2);
    height: 24px;
    padding: 0 7px;
    font-size: 10.5px;
  }

  .btn-sm {
    flex: none;
    height: 24px;
    padding: 0 7px;
    font-size: 10.5px;
    white-space: nowrap;
  }

  @media (prefers-reduced-motion: reduce) {
    .dlg-backdrop {
      animation: none;
    }
  }
</style>
