<script lang="ts">
  // 片段播放器：绑定 player.url（/files/... 相对路径），切房自动加载并从头播放；空格/逐帧/关闭由 App 全局快捷键驱动。
  import { store } from '../lib/state.svelte';
  import { uiActions } from '../lib/bridge';
  import { formatPlayerTime } from '../lib/format';
  import Icon from './Icon.svelte';

  let videoEl: HTMLVideoElement | undefined = $state();
  let videoTime = $state(0);
  let videoDur = $state(0);
  let failed = $state(false);
  let playing = $state(false);
  let lastKey = '';

  const selectedName = $derived(store.state.selection.room ?? store.state.player.room);
  const player = $derived(store.state.player);
  const url = $derived(player.url);
  const hasUrl = $derived(!!url);
  const room = $derived(store.state.project.rooms.find((r) => r.name === selectedName) ?? null);
  const duration = $derived(
    videoDur > 0 && Number.isFinite(videoDur) ? videoDur : Math.max(0, player.duration || 0),
  );

  const placeholderSub = $derived.by(() => {
    if (!room) return '未选中房间';
    if (room.state === 'unvisited') return '未到达的房间没有录制片段';
    if (room.state === 'tried' && !room.clip_url) return '练习中尚未通过，暂无保留片段';
    if (room.state === 'cleared' && !room.clip_url) return '录制中：本房已通过，停录并完成分析后可回放片段';
    return '录制流程完成后会在这里出现片段';
  });

  // 切换房间 / URL 变化：重新加载并从 0 播放（自动播放被浏览器拦截时忽略）
  $effect(() => {
    const u = url;
    const el = videoEl;
    const key = `${selectedName ?? ''}|${u ?? ''}`;
    if (key === lastKey) return;
    failed = false;
    videoTime = 0;
    videoDur = 0;
    playing = false;
    if (!u) {
      lastKey = key;
      return;
    }
    if (!el) return; // 等待 <video> 绑定完成，el 变化会再次触发本 effect
    lastKey = key;
    try {
      el.pause();
      el.currentTime = 0;
      el.load();
      const p = el.play();
      if (p && typeof p.catch === 'function') p.catch(() => {});
    } catch {
      /* ignore */
    }
  });

  // 暴露动作给内建插件命令（ui.player.toggle / ui.player.step）
  $effect(() => {
    uiActions.togglePlayer = togglePlay;
    uiActions.stepPlayer = stepFrame;
    return () => {
      if (uiActions.togglePlayer === togglePlay) delete uiActions.togglePlayer;
      if (uiActions.stepPlayer === stepFrame) delete uiActions.stepPlayer;
    };
  });

  function onTimeUpdate(): void {
    if (videoEl) videoTime = videoEl.currentTime;
  }

  function onMeta(): void {
    if (!videoEl) return;
    videoDur = Number.isFinite(videoEl.duration) ? videoEl.duration : 0;
    videoTime = videoEl.currentTime;
  }

  function onPlay(): void {
    playing = true;
    void store.call('player.play', {}, { silent: true });
  }

  function onPause(): void {
    playing = false;
    void store.call('player.pause', {}, { silent: true });
  }

  function onError(): void {
    failed = true;
    playing = false;
  }

  function togglePlay(): void {
    const el = videoEl;
    if (!el || !url || failed) return;
    if (el.paused) {
      const p = el.play();
      if (p && typeof p.catch === 'function') {
        p.catch(() => {
          failed = true;
        });
      }
    } else {
      el.pause();
    }
  }

  function stepFrame(dir: number): void {
    const el = videoEl;
    if (!el || !url || failed) return;
    el.pause();
    const max = Number.isFinite(el.duration) && el.duration > 0 ? el.duration : Infinity;
    const next = Math.min(Math.max(0, el.currentTime + dir / 60), max);
    try {
      el.currentTime = next;
    } catch {
      /* ignore */
    }
    videoTime = next;
  }
</script>

<div class="player">
  <div class="player-frame" class:empty={!hasUrl}>
    {#if hasUrl}
      <!-- svelte-ignore a11y_media_has_caption -->
      <video
        bind:this={videoEl}
        src={url}
        controls
        playsinline
        preload="metadata"
        ontimeupdate={onTimeUpdate}
        onloadedmetadata={onMeta}
        ondurationchange={onMeta}
        onplay={onPlay}
        onpause={onPause}
        onended={onPause}
        onerror={onError}
      ></video>
      {#if failed}
        <div class="player-overlay">
          <span class="ov-icon"><Icon name="alert" size={18} /></span>
          <span class="ov-title">片段无法播放</span>
          <code class="ov-url">{url}</code>
          <span class="ov-sub">可能是文件尚未生成，或演示模式下的占位地址</span>
        </div>
      {/if}
    {:else}
      <div class="player-placeholder">
        <span class="ph-icon"><Icon name="film" size={22} /></span>
        <span class="ph-title">该房间暂无片段</span>
        <span class="ph-sub">{placeholderSub}</span>
      </div>
    {/if}
  </div>

  <div class="player-bar">
    <div class="transport">
      <button
        class="icon-btn"
        title="上一帧（←）"
        aria-label="上一帧"
        disabled={!hasUrl || failed}
        onclick={() => stepFrame(-1)}
      >
        <Icon name="step-back" size={13} />
      </button>
      <button
        class="icon-btn primary"
        title="播放 / 暂停（空格）"
        aria-label="播放或暂停"
        disabled={!hasUrl || failed}
        onclick={togglePlay}
      >
        <Icon name={playing ? 'pause' : 'play'} size={14} />
      </button>
      <button
        class="icon-btn"
        title="下一帧（→）"
        aria-label="下一帧"
        disabled={!hasUrl || failed}
        onclick={() => stepFrame(1)}
      >
        <Icon name="step-forward" size={13} />
      </button>
    </div>
    <span class="player-time mono">
      {formatPlayerTime(videoTime)}
      <span class="sep">/</span>
      {duration > 0 ? formatPlayerTime(duration) : '--:--'}
    </span>
    <span class="fps-tag mono">60 fps</span>
  </div>

  <div class="player-hint">
    <kbd>空格</kbd> 播放/暂停 <span class="hint-dot">·</span>
    <kbd>←</kbd><kbd>→</kbd> 逐帧 ±1/60s <span class="hint-dot">·</span>
    <kbd>Esc</kbd> 取消选中
  </div>
</div>

<style>
  .player {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .player-frame {
    position: relative;
    width: 100%;
    aspect-ratio: 16 / 9;
    background: #090c10;
    border: 1px solid var(--border);
    border-radius: 10px;
    overflow: hidden;
  }

  .player-frame video {
    width: 100%;
    height: 100%;
    display: block;
    object-fit: contain;
    background: #090c10;
  }

  .player-overlay {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 5px;
    padding: 16px;
    text-align: center;
    background: rgba(9, 12, 16, 0.9);
    color: var(--text-2);
  }

  .ov-icon {
    color: var(--amber);
    display: inline-flex;
  }

  .ov-title {
    font-size: 12.5px;
    color: var(--text-1);
    font-weight: 550;
  }

  .ov-url {
    font-family: var(--font-mono);
    font-size: 10px;
    color: var(--text-3);
    word-break: break-all;
    line-height: 1.45;
    max-width: 100%;
  }

  .ov-sub {
    font-size: 10.5px;
    color: var(--text-3);
  }

  .player-placeholder {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 6px;
    padding: 14px;
    text-align: center;
    background-image: radial-gradient(rgba(255, 255, 255, 0.05) 1px, transparent 1px);
    background-size: 14px 14px;
    color: var(--text-2);
  }

  .ph-icon {
    width: 36px;
    height: 36px;
    border-radius: 10px;
    display: grid;
    place-items: center;
    background: var(--bg-2);
    border: 1px solid var(--border);
    color: var(--text-3);
  }

  .ph-title {
    font-size: 12.5px;
    color: var(--text-1);
    font-weight: 550;
  }

  .ph-sub {
    font-size: 11px;
    color: var(--text-3);
    line-height: 1.5;
  }

  .player-bar {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .transport {
    display: inline-flex;
    align-items: center;
    gap: 3px;
  }

  .icon-btn {
    width: 28px;
    height: 28px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-radius: 7px;
    color: var(--text-2);
    cursor: pointer;
    transition: background 0.14s ease, color 0.14s ease, border-color 0.14s ease;
  }

  .icon-btn:hover:not(:disabled) {
    background: var(--bg-3);
    color: var(--text-1);
    border-color: var(--border-strong);
  }

  .icon-btn:disabled {
    opacity: 0.38;
    cursor: not-allowed;
  }

  .icon-btn.primary {
    color: var(--teal-bright);
    border-color: rgba(93, 202, 165, 0.3);
    background: rgba(93, 202, 165, 0.1);
  }

  .icon-btn.primary:hover:not(:disabled) {
    background: rgba(93, 202, 165, 0.16);
  }

  .player-time {
    margin-left: auto;
    font-size: 11.5px;
    color: var(--text-2);
    white-space: nowrap;
  }

  .player-time .sep {
    color: var(--text-3);
    margin: 0 2px;
  }

  .fps-tag {
    font-size: 10px;
    color: var(--text-3);
    border: 1px solid var(--border);
    border-radius: 5px;
    padding: 1px 5px;
    white-space: nowrap;
  }

  .player-hint {
    font-size: 10.5px;
    color: var(--text-3);
    line-height: 1.9;
  }

  .player-hint kbd {
    font-family: var(--font-mono);
    font-size: 9.5px;
    color: var(--text-2);
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-bottom-color: rgba(255, 255, 255, 0.14);
    border-radius: 4px;
    padding: 1px 4px;
    margin-right: 2px;
  }

  .hint-dot {
    margin: 0 3px;
    opacity: 0.6;
  }
</style>
