<script lang="ts">
  // 右侧侧栏：选中房间 → 详情 + 片段播放器；未选中 → 项目摘要 + 场次列表 + 插件面板。
  import { store } from '../lib/state.svelte';
  import { confirmDeleteMap, confirmDeleteRoom } from '../lib/projectActions';
  import { confirmDialog } from '../lib/confirm.svelte';
  import { stateLabel, shortRoomName } from '../lib/geometry';
  import { formatIso, warningText } from '../lib/format';
  import { clearRenderDrag, renderDrag, setRenderDrag } from '../lib/renderDrag.svelte';
  import type { ProjectRoom, RoomClip, SessionInfo } from '../lib/types';
  import Icon from './Icon.svelte';
  import StatusDot from './StatusDot.svelte';
  import Player from './Player.svelte';
  import PanelSlot from './PanelSlot.svelte';

  let { collapsed = false, ontoggle }: { collapsed?: boolean; ontoggle: () => void } = $props();

  const project = $derived(store.state.project);
  const selectedName = $derived(store.state.selection.room);
  const selectedRoom = $derived(
    selectedName ? (project.rooms.find((r) => r.name === selectedName) ?? null) : null,
  );
  const liveRoom = $derived(
    store.state.game.in_map && !store.state.game.in_hub ? store.state.game.room : null,
  );
  const busySel = $derived(store.isAnyPending('rooms.select', 'rooms.deselect'));
  const recording = $derived(store.state.recorder.state === 'recording');
  const busyRecover = $derived(store.isPending('session.recover'));
  const busyAnalyze = $derived(store.isPending('session.analyze'));
  const busyMerge = $derived(store.isAnyPending('session.merge', 'session.unmerge'));
  const busyDelete = $derived(store.isAnyPending('rooms.delete', 'project.delete'));
  const busyRender = $derived(store.isAnyPending('render.set_order', 'render.reset'));
  const canEditOrder = $derived(!recording && !busyRender);
  const orderBlockedTitle = $derived(
    recording ? '录制中不能调整渲染顺序' : busyRender ? '正在更新渲染顺序…' : '',
  );
  const selectedOrders = $derived.by(() => {
    if (!selectedRoom) return [] as number[];
    const out: number[] = [];
    project.chain.forEach((name, i) => {
      if (name === selectedRoom.name) out.push(i);
    });
    return out;
  });
  const overviewRooms = $derived(project.rooms.filter((r) => r.clips.length > 0));
  let dragJustEndedAt = 0;

  const total = $derived(project.rooms.length);
  const cleared = $derived(project.rooms.filter((r) => r.state === 'cleared').length);
  const tried = $derived(project.rooms.filter((r) => r.state === 'tried').length);
  const unvisited = $derived(project.rooms.filter((r) => r.state === 'unvisited').length);
  const deaths = $derived(project.rooms.reduce((sum, r) => sum + (r.deaths || 0), 0));
  const progressPct = $derived(total > 0 ? Math.round((cleared / total) * 100) : 0);
  const berriesCollected = $derived(project.rooms.filter((r) => r.berry).length);
  const berriesTotal = $derived(project.map?.strawberries_total ?? null);

  const sessions = $derived.by(() => {
    const key = project.map_key;
    const list = store.state.session_list.filter((s) => (key ? s.map_key === key : false));
    return [...list].sort((a, b) => (b.started_iso || b.id).localeCompare(a.started_iso || a.id));
  });

  function statusTone(status: string): 'ok' | 'live' | 'warn' | 'muted' | 'error' | 'purple' | 'idle' {
    if (status === 'recording') return 'live';
    if (status === 'crashed' || status === 'error' || status === 'interrupted') return 'error';
    if (status === 'stopped') return 'ok';
    if (status === 'recovered') return 'warn';
    return 'muted';
  }

  function statusText(status: string): string {
    switch (status) {
      case 'recording':
        return '录制中';
      case 'stopped':
        return '已停止';
      case 'crashed':
        return '异常中断';
      case 'recovered':
        return '已恢复';
      case 'interrupted':
        return '中断·无录像';
      case 'error':
        return '错误';
      default:
        return status || '未知';
    }
  }

  function roomTone(state: string): 'ok' | 'warn' | 'muted' {
    if (state === 'cleared') return 'ok';
    if (state === 'tried') return 'warn';
    return 'muted';
  }

  async function deselect(): Promise<void> {
    if (busySel) return;
    await store.call('rooms.deselect', {});
  }

  function deleteRoom(): void {
    if (!selectedRoom || recording || busyDelete) return;
    void confirmDeleteRoom(selectedRoom.name);
  }

  function deleteMap(): void {
    if (recording || busyDelete) return;
    void confirmDeleteMap();
  }

  async function selectClip(clip: RoomClip): Promise<void> {
    if (!selectedRoom || busySel) return;
    if (Date.now() - dragJustEndedAt < 140) return;
    await store.call('rooms.select', { room: selectedRoom.name, clip: clip.id });
  }

  async function selectRoomFromOverview(name: string): Promise<void> {
    if (busySel) return;
    await store.call('rooms.select', { room: name });
  }

  function roomOrderEntries(room: ProjectRoom): Array<{ clip: RoomClip; order: number; pass: boolean }> {
    const ordered = room.clips
      .filter((c): c is RoomClip & { order: number } => c.order !== null)
      .slice()
      .sort((a, b) => a.order - b.order);
    return ordered.map((clip, i) => ({ clip, order: clip.order, pass: i > 0 }));
  }

  function clipIsPass(clip: RoomClip): boolean {
    if (clip.order === null || !selectedRoom) return false;
    return selectedRoom.clips.some((c) => c.order !== null && c.order < clip.order!);
  }

  function currentOrderIds(): string[] {
    const ids: string[] = [];
    project.chain.forEach((name, i) => {
      const room = project.rooms.find((r) => r.name === name);
      const clip = room?.clips.find((c) => c.order === i) ?? null;
      if (clip) ids.push(clip.id);
    });
    return ids;
  }

  async function addCandidateToOrder(clip: RoomClip): Promise<void> {
    if (!canEditOrder || busySel) return;
    const ids = currentOrderIds();
    if (ids.includes(clip.id)) return;
    const res = await store.call('render.set_order', { clip_ids: [...ids, clip.id] });
    if (res.ok) {
      await store.refreshState();
      store.showToast('success', '已加入渲染顺序');
    }
  }

  function onClipDragStart(e: DragEvent, clip: RoomClip): void {
    if (!canEditOrder) {
      e.preventDefault();
      return;
    }
    setRenderDrag(clip.id, 'candidate');
    if (e.dataTransfer) {
      e.dataTransfer.setData('text/plain', clip.id);
      e.dataTransfer.setData('application/x-cc-clip', clip.id);
      e.dataTransfer.effectAllowed = 'move';
    }
  }

  function onClipDragEnd(): void {
    dragJustEndedAt = Date.now();
    clearRenderDrag();
  }

  function onClipRowKeydown(e: KeyboardEvent, clip: RoomClip): void {
    if (e.key !== 'Enter' && e.key !== ' ') return;
    e.preventDefault();
    void selectClip(clip);
  }

  function clipDuration(clip: RoomClip): string {
    const pieceSum = (clip.pieces ?? []).reduce((acc, p) => acc + Math.max(0, p.end - p.start), 0);
    const d = (clip.pieces?.length ?? 0) > 0 && pieceSum > 0 ? pieceSum : clip.end - clip.start;
    return `${Number.isFinite(d) && d > 0 ? d.toFixed(1) : '0.0'}s`;
  }

  async function openSession(s: SessionInfo): Promise<void> {
    if (store.isPending('session.open')) return;
    await store.call('session.open', { id: s.id });
  }

  function onSessionRowKeydown(e: KeyboardEvent, s: SessionInfo): void {
    if (e.target !== e.currentTarget) return;
    if (e.key !== 'Enter' && e.key !== ' ') return;
    e.preventDefault();
    void openSession(s);
  }

  async function analyzeSession(s: SessionInfo): Promise<void> {
    if (recording || s.analyzing || busyAnalyze) return;
    await store.call('session.analyze', { id: s.id });
  }

  function openMerge(s: SessionInfo): void {
    if (recording || busyMerge) return;
    void confirmDialog.ask({
      title: `合并补录场次 ${s.id}？`,
      body: '把这场次按房间并入当前项目渲染顺序：已匹配的房间按出入口替换原位置片段，保留原顺序；未匹配的新房间插在入口房之后或末尾。可随时撤销合并。',
      confirmLabel: '合并到项目',
      cancelLabel: '取消',
      icon: 'layers',
      onConfirm: async () => {
        const res = await store.call('session.merge', { id: s.id });
        if (!res.ok) return false;
        await store.refreshState();
        store.showToast('success', `已合并场次 ${s.id}`);
        return true;
      },
    });
  }

  async function unmergeSession(s: SessionInfo): Promise<void> {
    if (recording || busyMerge) return;
    const res = await store.call('session.unmerge', { id: s.id });
    if (!res.ok) return;
    await store.refreshState();
    store.showToast('success', '已撤销合并');
  }

  async function recoverSessions(): Promise<void> {
    if (recording || busyRecover) return;
    const res = await store.call<{
      recovered?: number;
      interrupted?: number;
      orphans?: number;
      analyzed?: number;
    }>('session.recover', {});
    if (res.ok) {
      const recovered = res.result?.recovered ?? 0;
      const interrupted = res.result?.interrupted ?? 0;
      const orphans = res.result?.orphans ?? 0;
      store.showToast(
        'success',
        `恢复扫描：恢复 ${recovered} 场 · 孤儿 ${orphans} 段 · 中断 ${interrupted} 场`,
      );
      await store.refreshState();
    }
  }
</script>

<aside class="sidebar" class:collapsed aria-label="房间与项目侧栏">
  {#if collapsed}
    <button class="sb-expand" title="展开侧栏" aria-label="展开侧栏" onclick={ontoggle}>
      <Icon name="panel" size={15} />
      <span class="sb-expand-label">详情</span>
    </button>
  {:else}
    {#if selectedRoom}
      <div class="sb-head">
        <button class="sb-back" disabled={busySel} onclick={deselect} title="取消选中并返回项目概览（Esc）">
          <Icon name="chevron-left" size={13} />
          <span>返回概览</span>
        </button>
        <span class="sb-head-spacer"></span>
        <button class="sb-collapse" title="折叠侧栏" aria-label="折叠侧栏" onclick={ontoggle}>
          <Icon name="chevron-right" size={15} />
        </button>
      </div>

      <div class="sb-scroll">
        <div class="room-hero">
          <div class="room-tags">
            <span class="room-state-pill state-{selectedRoom.state}">
              <StatusDot tone={roomTone(selectedRoom.state)} size={6} />
              <span>{stateLabel(selectedRoom.state)}</span>
            </span>
            {#if selectedRoom.heart}
              <span class="heart-tag" title="该房间吃心 / 通关"><Icon name="heart" size={10} /> 吃心</span>
            {/if}
            {#if selectedRoom.berry}
              <span class="berry-tag" title="本场该房间收集过草莓">🍓 草莓</span>
            {/if}
            {#if selectedRoom.name === liveRoom}
              <span class="live-tag"><StatusDot tone="live" pulse size={6} /> 当前房间</span>
            {/if}
          </div>
          <h2 class="room-title" title={selectedRoom.name}>{shortRoomName(selectedRoom.name)}</h2>
          <div class="room-fullname mono" title={selectedRoom.name}>{selectedRoom.name}</div>
        </div>

        <div class="stat-grid">
          <div class="stat">
            <span class="stat-label">过关顺序</span>
            <span
              class="stat-value mono stat-orders"
              class:small={selectedOrders.length !== 1}
              title={selectedOrders.length > 0
                ? `该房在渲染顺序中的段号：${selectedOrders.map((o) => `#${o + 1}`).join(' ')}`
                : '该房未加入渲染顺序'}
            >
              {#if selectedOrders.length > 0}
                {selectedOrders.map((o) => `#${o + 1}`).join(' ')}
              {:else}
                <span class="stat-none">未加入顺序</span>
              {/if}
            </span>
          </div>
          <div class="stat">
            <span class="stat-label">尝试次数</span>
            <span class="stat-value mono">{selectedRoom.attempts}</span>
          </div>
          <div class="stat">
            <span class="stat-label">死亡数</span>
            <span class="stat-value mono">{selectedRoom.deaths}</span>
          </div>
          <div class="stat">
            <span class="stat-label">片段</span>
            <span class="stat-value small">
              {selectedRoom.clips.length > 0
                ? `${selectedRoom.clips.length} 段`
                : selectedRoom.clip_url
                  ? '可用'
                  : '暂无'}
            </span>
          </div>
        </div>

        {#if selectedRoom.clips.length > 0}
          <div class="sb-section-title">
            <span>片段列表</span>
            <span class="sec-sub">{selectedRoom.clips.length} 个候选</span>
          </div>
          <div class="clip-list">
            {#each selectedRoom.clips as clip (clip.id)}
              {@const active = store.state.player.url === clip.url}
              <div
                class="clip-row"
                class:active
                class:extra={clip.order === null}
                class:dragging={renderDrag.source === 'candidate' && renderDrag.clipId === clip.id}
                class:disabled={busySel}
                role="button"
                tabindex={busySel ? -1 : 0}
                aria-disabled={busySel}
                draggable={canEditOrder}
                title={canEditOrder
                  ? `${clip.label || clip.kind} · ${clip.kind} · 点击播放 · 拖到渲染顺序`
                  : `${clip.label || clip.kind} · ${clip.kind} · 点击播放`}
                onclick={() => void selectClip(clip)}
                onkeydown={(e) => onClipRowKeydown(e, clip)}
                ondragstart={(e) => onClipDragStart(e, clip)}
                ondragend={onClipDragEnd}
              >
                <span class="clip-icon"><Icon name={active ? 'play' : 'film'} size={12} /></span>
                <span class="clip-main">
                  <span class="clip-label">{clip.label || clip.kind || '片段'}</span>
                  <span class="clip-meta mono">
                    <span>{clipDuration(clip)}</span>
                    {#if clip.kind}<span class="clip-kind">{clip.kind}</span>{/if}
                  </span>
                </span>
                <span class="clip-tags">
                  {#if clip.berry}<span class="clip-berry" title="该片段内拿到草莓">🍓</span>{/if}
                  {#if clip.order !== null}
                    <span
                      class="clip-order-badge"
                      class:pass={clipIsPass(clip)}
                      title={`已加入渲染顺序 · 第 ${clip.order + 1} 段`}
                      >顺序 #{clip.order + 1}</span
                    >
                  {:else}
                    <span class="clip-cand-badge" title="候选片段，尚未加入渲染顺序">候选</span>
                  {/if}
                  {#if clip.order === null}
                    <button
                      class="clip-add"
                      type="button"
                      draggable="false"
                      disabled={!canEditOrder || busySel}
                      title={canEditOrder ? '加入渲染顺序末尾' : orderBlockedTitle || '录制中不能调整渲染顺序'}
                      onclick={(e) => {
                        e.stopPropagation();
                        void addCandidateToOrder(clip);
                      }}
                      onmousedown={(e) => {
                        e.stopPropagation();
                        e.preventDefault();
                      }}
                      ondragstart={(e) => {
                        e.preventDefault();
                        e.stopPropagation();
                      }}
                      aria-label="加入渲染顺序末尾"
                      >＋</button
                    >
                  {/if}
                </span>
              </div>
            {/each}
          </div>
        {/if}

        <div class="sb-section-title">
          <span>片段预览</span>
          <span class="sec-sub">每房保留片段</span>
        </div>
        <Player />

        <div class="room-danger-row">
          <button
            class="danger-soft room-del"
            disabled={recording || busyDelete}
            title={recording ? '录制中不能删除' : '删除该房间在本地图的片段文件与成片记录'}
            onclick={deleteRoom}
          >
            {#if store.isPending('rooms.delete')}
              <span class="spin"><Icon name="spinner" size={12} /></span>
            {:else}
              <Icon name="trash" size={13} />
            {/if}
            <span>删除房间</span>
          </button>
        </div>
      </div>
    {:else}
      <div class="sb-head">
        <span class="sb-heading">项目概览</span>
        <span class="sb-head-spacer"></span>
        <button class="sb-collapse" title="折叠侧栏" aria-label="折叠侧栏" onclick={ontoggle}>
          <Icon name="chevron-right" size={15} />
        </button>
      </div>

      <div class="sb-scroll">
        {#if project.map_key || project.title}
          <div class="proj-head">
            <h2 class="proj-title" title={project.title ?? project.map_key ?? ''}>
              {project.title ?? project.map_key}
            </h2>
            {#if project.map_key}
              <div class="proj-key mono" title={project.map_key}>{project.map_key}</div>
            {/if}
          </div>

          <div class="proj-actions">
            <button
              class="danger-soft map-del"
              disabled={recording || busyDelete}
              title={recording ? '录制中不能删除' : '删除当前地图的全部输出场次（不可恢复）'}
              onclick={deleteMap}
            >
              {#if store.isPending('project.delete')}
                <span class="spin"><Icon name="spinner" size={12} /></span>
              {:else}
                <Icon name="trash" size={12} />
              {/if}
              <span>删除地图</span>
            </button>
          </div>

          <div class="summary-grid">
            <div class="stat">
              <span class="stat-label">房间总数</span>
              <span class="stat-value mono">{total}</span>
            </div>
            <div class="stat accent">
              <span class="stat-label">已通关</span>
              <span class="stat-value mono">{cleared}</span>
            </div>
            <div class="stat">
              <span class="stat-label">死亡总数</span>
              <span class="stat-value mono">{deaths}</span>
            </div>
            <div class="stat">
              <span class="stat-label">未到达</span>
              <span class="stat-value mono">{unvisited}</span>
            </div>
          </div>

          <div class="berry-strip" title="已收集草莓 / 地图草莓总数">
            <span class="berry-strip-label">草莓收集</span>
            <span class="berry-strip-val mono">
              🍓 {berriesCollected}{#if berriesTotal !== null}<span class="berry-total">{` / ${berriesTotal}`}</span>{/if}
            </span>
          </div>

          <div class="progress-wrap" title="已通过 {cleared} / {total} 房间">
            <div class="progress-head">
              <span>通过进度</span>
              <span class="mono">{cleared}/{total} · {progressPct}%</span>
            </div>
            <div class="progress-track">
              <div class="progress-fill" style="width:{progressPct}%"></div>
            </div>
            {#if tried > 0}
              <div class="progress-note">另有 {tried} 个房间练习中</div>
            {/if}
          </div>

          {#if overviewRooms.length > 0}
            <div class="sb-section-title">
              <span>房间与候选片段</span>
              <span class="sec-count">{overviewRooms.length}</span>
            </div>
            <div class="room-overview-list">
              {#each overviewRooms as r (r.name)}
                {@const entries = roomOrderEntries(r)}
                <button
                  class="rov-row"
                  type="button"
                  disabled={busySel}
                  title="选中房间 {r.name} 查看片段详情"
                  onclick={() => void selectRoomFromOverview(r.name)}
                >
                  <span class="rov-dot">
                    <StatusDot tone={roomTone(r.state)} size={6} />
                  </span>
                  <span class="rov-main">
                    <span class="rov-name-line">
                      <span class="rov-name">{shortRoomName(r.name)}</span>
                      <span class="rov-fullname mono" title={r.name}>{r.name}</span>
                    </span>
                    <span class="rov-meta">
                      {#if entries.length > 0}
                        <span class="rov-badges">
                          {#each entries as e (e.order)}
                            <span class="rov-order-badge" class:pass={e.pass}>#{e.order + 1}</span>
                          {/each}
                        </span>
                      {:else}
                        <span class="rov-none">未加入</span>
                      {/if}
                      <span class="rov-count">
                        已入 {entries.length} / 候选 {r.clips.length - entries.length}
                      </span>
                    </span>
                  </span>
                </button>
              {/each}
            </div>
          {/if}

          {#if project.warnings.length > 0}
            <div class="warn-box">
              <div class="warn-head">
                <Icon name="alert" size={13} />
                <span>cutlist 警告 · {project.warnings.length}</span>
              </div>
              {#each project.warnings as w, i (i)}
                <div class="warn-item">{warningText(w)}</div>
              {/each}
            </div>
          {/if}
        {:else}
          <div class="sb-empty">
            <span class="sb-empty-icon"><Icon name="map" size={20} /></span>
            <span class="sb-empty-title">未选择项目</span>
            <p>开始录制并进入一张地图，或在顶部下拉选择一个已有项目，查看房间卡片与录制场次。</p>
          </div>
        {/if}

        <div class="sb-section-title">
          <span>录制场次</span>
          <span class="sec-count">{sessions.length}</span>
          <button
            class="sess-recover-btn"
            type="button"
            disabled={recording || busyRecover}
            title={recording
              ? '录制中不能恢复扫描'
              : '扫描异常中断（断电/崩溃）留下的未收尾场次与 raw 目录孤立录像并恢复分析'}
            onclick={() => void recoverSessions()}
          >
            {busyRecover ? '扫描中…' : '恢复中断录像'}
          </button>
        </div>

        {#if sessions.length === 0}
          <div class="sb-empty small">
            <p>{project.map_key ? '该项目还没有录制场次' : '选择项目后显示所属场次'}</p>
          </div>
        {:else}
          <div class="session-list">
            {#each sessions as s (s.id)}
              {@const rowBusy = store.isPending('session.open')}
              <div
                class="session-row"
                class:active={store.state.recorder.current?.session_id === s.id}
                class:disabled={rowBusy}
                role="button"
                tabindex={rowBusy ? -1 : 0}
                aria-disabled={rowBusy}
                onclick={() => void openSession(s)}
                onkeydown={(e) => onSessionRowKeydown(e, s)}
                title="打开场次 {s.id} 并切换其所在项目"
              >
                <span class="sess-dot">
                  <StatusDot
                    tone={statusTone(s.status)}
                    pulse={s.status === 'recording' || s.analyzing === true}
                    size={6}
                  />
                </span>
                <span class="sess-main">
                  <span class="sess-top">
                    <span class="sess-id mono">{s.id}</span>
                    <span class="sess-time">{formatIso(s.started_iso)}</span>
                  </span>
                  <span class="sess-sub">
                    {statusText(s.status)} · {s.rooms} 房间{#if s.complete} · 已通关{/if}{#if s.has_film} · 已有成片{/if}
                  </span>
                  {#if s.analyzing}
                    <span class="sess-analysis-line">
                      <span class="sess-state analyzing">分析中…</span>
                    </span>
                  {:else if s.analyze_error}
                    <span class="sess-analysis-line">
                      <span class="sess-state err" title={s.analyze_error}>分析失败：{s.analyze_error}</span>
                      <button
                        class="sess-action"
                        type="button"
                        disabled={recording || busyAnalyze}
                        title={recording ? '录制中不能分析' : busyAnalyze ? '分析中' : '重试分析该场次'}
                        onclick={(e) => {
                          e.stopPropagation();
                          void analyzeSession(s);
                        }}
                        onkeydown={(e) => e.stopPropagation()}
                      >
                        重试分析
                      </button>
                    </span>
                  {:else if !s.has_cutlist && s.status !== 'recording'}
                    <span class="sess-analysis-line">
                      <span class="sess-state">未分析</span>
                      <button
                        class="sess-action"
                        type="button"
                        disabled={recording || busyAnalyze}
                        title={recording ? '录制中不能分析' : busyAnalyze ? '分析中' : '分析该场次并生成片段'}
                        onclick={(e) => {
                          e.stopPropagation();
                          void analyzeSession(s);
                        }}
                        onkeydown={(e) => e.stopPropagation()}
                      >
                        分析
                      </button>
                    </span>
                  {/if}
                  {#if s.merged || s.isolated}
                    <span class="sess-analysis-line sess-merge-line">
                      {#if s.merged}
                        <span class="sess-state merged">已合并补录</span>
                        <button
                          class="sess-action"
                          type="button"
                          disabled={recording || busyMerge}
                          title={recording
                            ? '录制中不能合并场次'
                            : busyMerge
                              ? '处理中…'
                              : '撤销合并，恢复为未并入场次'}
                          onclick={(e) => {
                            e.stopPropagation();
                            void unmergeSession(s);
                          }}
                          onkeydown={(e) => e.stopPropagation()}
                        >
                          撤销合并
                        </button>
                      {:else if s.isolated}
                        <span class="sess-state isolated">未并入</span>
                        <button
                          class="sess-action"
                          type="button"
                          disabled={recording || busyMerge}
                          title={recording
                            ? '录制中不能合并场次'
                            : busyMerge
                              ? '处理中…'
                              : '把这场次按房间并入当前项目渲染顺序；未匹配的新房间插在入口房之后或末尾。可随时撤销。'}
                          onclick={(e) => {
                            e.stopPropagation();
                            openMerge(s);
                          }}
                          onkeydown={(e) => e.stopPropagation()}
                        >
                          合并到项目
                        </button>
                      {/if}
                    </span>
                  {/if}
                </span>
                {#if s.has_film}
                  <span class="sess-badge">成片</span>
                {/if}
              </div>
            {/each}
          </div>
        {/if}
      </div>
    {/if}
    <div class="sb-foot">
      <PanelSlot slot="sidebar-bottom" />
    </div>
  {/if}
</aside>

<style>
  .sidebar {
    width: 342px;
    flex: none;
    display: flex;
    flex-direction: column;
    min-height: 0;
    background: var(--bg-1);
    border-left: 1px solid var(--border);
    transition: width 0.15s ease;
    position: relative;
    z-index: 10;
  }

  .sidebar.collapsed {
    width: 40px;
    align-items: center;
  }

  .sb-expand {
    margin-top: 10px;
    width: 30px;
    height: 76px;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 6px;
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-radius: 8px;
    color: var(--text-2);
    cursor: pointer;
    transition: background 0.14s ease, color 0.14s ease, border-color 0.14s ease;
  }

  .sb-expand:hover {
    background: var(--bg-3);
    color: var(--text-1);
    border-color: var(--border-strong);
  }

  .sb-expand-label {
    writing-mode: vertical-rl;
    font-size: 10.5px;
    letter-spacing: 0.14em;
    color: var(--text-3);
  }

  .sb-head {
    flex: none;
    height: 42px;
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 0 10px 0 14px;
    border-bottom: 1px solid var(--border);
  }

  .sb-heading {
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text-1);
    letter-spacing: 0.01em;
  }

  .sb-head-spacer {
    flex: 1;
  }

  .sb-back {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    height: 26px;
    padding: 0 7px 0 4px;
    background: transparent;
    border: 1px solid transparent;
    border-radius: 6px;
    color: var(--text-2);
    font-family: inherit;
    font-size: 11.5px;
    cursor: pointer;
    transition: background 0.14s ease, color 0.14s ease;
  }

  .sb-back:hover:not(:disabled) {
    background: var(--bg-2);
    color: var(--text-1);
  }

  .sb-back:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  .sb-collapse {
    width: 26px;
    height: 26px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    border: 1px solid transparent;
    border-radius: 6px;
    color: var(--text-3);
    cursor: pointer;
    transition: background 0.14s ease, color 0.14s ease;
  }

  .sb-collapse:hover {
    background: var(--bg-2);
    color: var(--text-1);
  }

  .sb-scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 14px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .room-hero {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .room-tags {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .room-state-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 22px;
    padding: 0 8px;
    border-radius: 999px;
    font-size: 11px;
    border: 1px solid var(--border);
    background: var(--bg-2);
    color: var(--text-2);
  }

  .room-state-pill.state-cleared {
    color: var(--teal-bright);
    border-color: rgba(93, 202, 165, 0.3);
    background: rgba(93, 202, 165, 0.1);
  }

  .room-state-pill.state-tried {
    color: #f3bd6b;
    border-color: rgba(239, 159, 39, 0.3);
    background: rgba(239, 159, 39, 0.08);
  }

  .heart-tag {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 22px;
    padding: 0 8px;
    border-radius: 999px;
    font-size: 11px;
    color: var(--rose);
    border: 1px solid rgba(232, 162, 180, 0.3);
    background: rgba(232, 162, 180, 0.08);
  }

  .berry-tag {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 22px;
    padding: 0 8px;
    border-radius: 999px;
    font-size: 11px;
    color: #e9a6a6;
    border: 1px solid rgba(232, 138, 138, 0.3);
    background: rgba(232, 138, 138, 0.08);
  }

  .live-tag {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 22px;
    padding: 0 8px;
    border-radius: 999px;
    font-size: 11px;
    color: var(--teal-bright);
    border: 1px solid rgba(93, 202, 165, 0.32);
    background: rgba(93, 202, 165, 0.08);
  }

  .room-title {
    margin: 2px 0 0;
    font-size: 16px;
    font-weight: 640;
    line-height: 1.35;
    color: var(--text-1);
    overflow-wrap: anywhere;
  }

  .room-fullname {
    font-size: 10.5px;
    color: var(--text-3);
    overflow-wrap: anywhere;
    line-height: 1.45;
  }

  .stat-grid,
  .summary-grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
  }

  .stat {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 8px 10px;
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-radius: 9px;
    min-width: 0;
  }

  .stat.accent {
    background: rgba(93, 202, 165, 0.06);
    border-color: rgba(93, 202, 165, 0.2);
  }

  .stat.accent .stat-value {
    color: var(--teal-bright);
  }

  .stat-label {
    font-size: 10.5px;
    color: var(--text-3);
    letter-spacing: 0.01em;
  }

  .stat-value {
    font-size: 16px;
    font-weight: 600;
    color: var(--text-1);
    line-height: 1.2;
  }

  .stat-value.small {
    font-size: 13px;
    font-weight: 550;
    line-height: 1.6;
  }

  .stat-value.stat-orders {
    font-size: 14px;
    line-height: 1.5;
    letter-spacing: 0.01em;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .stat-none {
    font-family: var(--font-sans);
    font-size: 11px;
    font-weight: 500;
    color: var(--text-3);
    white-space: nowrap;
  }

  .room-overview-list {
    display: flex;
    flex-direction: column;
    gap: 5px;
    max-height: 218px;
    overflow-y: auto;
    padding-right: 2px;
  }

  .rov-row {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    width: 100%;
    text-align: left;
    padding: 7px 8px;
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-radius: 8px;
    color: var(--text-2);
    font-family: inherit;
    cursor: pointer;
    transition: background 0.14s ease, border-color 0.14s ease;
  }

  .rov-row:hover:not(:disabled) {
    background: var(--bg-3);
    border-color: var(--border-strong);
  }

  .rov-row:disabled {
    opacity: 0.6;
    cursor: progress;
  }

  .rov-dot {
    margin-top: 5px;
    display: inline-flex;
    flex: none;
  }

  .rov-main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .rov-name-line {
    display: flex;
    align-items: baseline;
    gap: 6px;
    min-width: 0;
  }

  .rov-name {
    flex: none;
    font-size: 12px;
    font-weight: 600;
    color: var(--text-1);
  }

  .rov-fullname {
    font-size: 10px;
    color: var(--text-3);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }

  .rov-meta {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
    min-width: 0;
  }

  .rov-badges {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    flex-wrap: wrap;
  }

  .rov-order-badge {
    display: inline-flex;
    align-items: center;
    height: 17px;
    padding: 0 5px;
    border-radius: 4px;
    background: rgba(93, 202, 165, 0.14);
    border: 1px solid rgba(93, 202, 165, 0.36);
    color: var(--teal-bright);
    font-family: var(--font-mono);
    font-size: 10px;
    font-weight: 600;
    line-height: 1;
  }

  .rov-order-badge.pass {
    background: rgba(239, 159, 39, 0.13);
    border-color: rgba(239, 159, 39, 0.38);
    color: #f2bd6f;
  }

  .rov-none {
    font-size: 10px;
    color: var(--text-3);
  }

  .rov-count {
    margin-left: auto;
    font-size: 10px;
    color: var(--text-3);
    white-space: nowrap;
  }

  .proj-head {
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
  }

  .proj-actions {
    display: flex;
    justify-content: flex-end;
    margin-top: -6px;
  }

  .room-danger-row {
    display: flex;
    justify-content: flex-end;
    margin-top: 2px;
    padding-top: 10px;
    border-top: 1px dashed var(--border);
  }

  .danger-soft {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 5px;
    height: 27px;
    padding: 0 9px;
    border-radius: 7px;
    border: 1px solid rgba(240, 149, 149, 0.2);
    background: transparent;
    color: #cf9c9c;
    font-family: inherit;
    font-size: 11px;
    font-weight: 500;
    line-height: 1;
    white-space: nowrap;
    cursor: pointer;
    transition:
      background 0.14s ease,
      border-color 0.14s ease,
      color 0.14s ease;
  }

  .danger-soft:hover:not(:disabled) {
    background: rgba(240, 149, 149, 0.1);
    border-color: rgba(240, 149, 149, 0.44);
    color: #f4b8b8;
  }

  .danger-soft:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .danger-soft.room-del {
    width: 100%;
    height: 30px;
    font-size: 11.5px;
  }

  .proj-title {
    margin: 0;
    font-size: 15px;
    font-weight: 640;
    color: var(--text-1);
    line-height: 1.35;
    overflow-wrap: anywhere;
  }

  .proj-key {
    font-size: 10.5px;
    color: var(--text-3);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .berry-strip {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 8px 10px;
    background: rgba(232, 138, 138, 0.055);
    border: 1px solid rgba(232, 138, 138, 0.2);
    border-radius: 9px;
  }

  .berry-strip-label {
    font-size: 11px;
    color: var(--text-2);
  }

  .berry-strip-val {
    font-size: 12px;
    font-weight: 600;
    color: #efa9a9;
    white-space: nowrap;
  }

  .berry-total {
    color: var(--text-3);
    font-weight: 500;
  }

  .progress-wrap {
    padding: 8px 10px;
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-radius: 9px;
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .progress-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    font-size: 11px;
    color: var(--text-2);
  }

  .progress-head .mono {
    color: var(--text-2);
    font-size: 10.5px;
  }

  .progress-track {
    height: 5px;
    border-radius: 3px;
    background: rgba(255, 255, 255, 0.06);
    overflow: hidden;
  }

  .progress-fill {
    height: 100%;
    background: var(--teal);
    border-radius: 3px;
    transition: width 0.15s ease;
  }

  .progress-note {
    font-size: 10.5px;
    color: var(--text-3);
  }

  .warn-box {
    padding: 9px 11px;
    border-radius: 9px;
    border: 1px solid rgba(239, 159, 39, 0.24);
    background: rgba(239, 159, 39, 0.06);
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .warn-head {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 11.5px;
    font-weight: 550;
    color: #f0b765;
  }

  .warn-item {
    font-size: 11px;
    color: var(--text-2);
    line-height: 1.5;
    overflow-wrap: anywhere;
    padding-left: 2px;
  }

  .sb-section-title {
    margin-top: 4px;
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 11.5px;
    font-weight: 600;
    color: var(--text-2);
    letter-spacing: 0.02em;
  }

  .sb-section-title::after {
    content: '';
    flex: 1;
    height: 1px;
    background: var(--border);
  }

  .sec-sub {
    font-size: 10.5px;
    font-weight: 400;
    color: var(--text-3);
  }

  .sec-count {
    font-family: var(--font-mono);
    font-size: 10px;
    color: var(--text-3);
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-radius: 999px;
    padding: 0 6px;
    line-height: 1.6;
  }

  .clip-list {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .clip-row {
    display: flex;
    align-items: center;
    gap: 9px;
    width: 100%;
    text-align: left;
    padding: 7px 9px;
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-radius: 9px;
    color: var(--text-2);
    font-family: inherit;
    cursor: grab;
    user-select: none;
    transition:
      background 0.14s ease,
      border-color 0.14s ease,
      opacity 0.14s ease;
  }

  .clip-row:hover:not(.disabled) {
    background: var(--bg-3);
    border-color: var(--border-strong);
  }

  .clip-row:active {
    cursor: grabbing;
  }

  .clip-row.disabled {
    opacity: 0.6;
    cursor: progress;
  }

  .clip-row.dragging {
    opacity: 0.45;
    border-color: rgba(93, 202, 165, 0.5);
  }

  .clip-row.active {
    border-color: rgba(242, 193, 78, 0.5);
    background: rgba(242, 193, 78, 0.08);
  }

  .clip-row.extra {
    border-style: dashed;
  }

  .clip-icon {
    flex: none;
    width: 24px;
    height: 24px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border-radius: 6px;
    background: var(--bg-1);
    border: 1px solid var(--border);
    color: var(--text-3);
  }

  .clip-row.active .clip-icon {
    color: #f2c14e;
    border-color: rgba(242, 193, 78, 0.38);
    background: rgba(242, 193, 78, 0.12);
  }

  .clip-main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .clip-label {
    font-size: 12px;
    font-weight: 550;
    color: var(--text-1);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .clip-row.active .clip-label {
    color: #f4d488;
  }

  .clip-meta {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 10.5px;
    color: var(--text-3);
    white-space: nowrap;
  }

  .clip-kind {
    font-size: 9.5px;
    letter-spacing: 0.02em;
    color: var(--text-3);
    background: var(--bg-1);
    border: 1px solid var(--border);
    border-radius: 4px;
    padding: 0 4px;
    line-height: 1.5;
  }

  .clip-tags {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 5px;
  }

  .clip-berry {
    font-size: 12px;
    line-height: 1;
  }

  .clip-extra-tag {
    font-size: 9.5px;
    color: var(--text-3);
    border: 1px solid var(--border-strong);
    background: var(--bg-1);
    border-radius: 4px;
    padding: 1px 4px;
    line-height: 1.35;
    white-space: nowrap;
  }

  .clip-order-badge {
    display: inline-flex;
    align-items: center;
    height: 18px;
    padding: 0 5px;
    border-radius: 4px;
    background: rgba(93, 202, 165, 0.14);
    border: 1px solid rgba(93, 202, 165, 0.36);
    color: var(--teal-bright);
    font-family: var(--font-mono);
    font-size: 9.5px;
    font-weight: 600;
    line-height: 1;
    white-space: nowrap;
  }

  .clip-order-badge.pass {
    background: rgba(239, 159, 39, 0.13);
    border-color: rgba(239, 159, 39, 0.38);
    color: #f2bd6f;
  }

  .clip-cand-badge {
    display: inline-flex;
    align-items: center;
    height: 18px;
    padding: 0 5px;
    border-radius: 4px;
    background: var(--bg-1);
    border: 1px solid var(--border-strong);
    color: var(--text-3);
    font-size: 9.5px;
    line-height: 1;
    white-space: nowrap;
  }

  .clip-add {
    flex: none;
    width: 20px;
    height: 20px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: 0;
    border-radius: 5px;
    border: 1px solid rgba(93, 202, 165, 0.34);
    background: rgba(93, 202, 165, 0.1);
    color: var(--teal-bright);
    font-size: 12px;
    line-height: 1;
    cursor: pointer;
    transition: background 0.14s ease, border-color 0.14s ease, opacity 0.14s ease;
  }

  .clip-add:hover:not(:disabled) {
    background: rgba(93, 202, 165, 0.2);
    border-color: rgba(93, 202, 165, 0.55);
  }

  .clip-add:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .session-list {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .sess-recover-btn {
    flex: none;
    height: 20px;
    padding: 0 6px;
    border-radius: 5px;
    border: 1px solid var(--border);
    background: var(--bg-2);
    color: var(--text-3);
    font-family: inherit;
    font-size: 10px;
    line-height: 1;
    white-space: nowrap;
    cursor: pointer;
    transition:
      background 0.14s ease,
      border-color 0.14s ease,
      color 0.14s ease,
      opacity 0.14s ease;
  }

  .sess-recover-btn:hover:not(:disabled) {
    background: var(--bg-3);
    border-color: var(--border-strong);
    color: var(--text-1);
  }

  .sess-recover-btn:disabled {
    opacity: 0.42;
    cursor: not-allowed;
  }

  .session-row {
    display: flex;
    align-items: flex-start;
    gap: 9px;
    width: 100%;
    text-align: left;
    padding: 7px 9px;
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-radius: 9px;
    color: var(--text-2);
    font-family: inherit;
    cursor: pointer;
    outline: none;
    transition:
      background 0.14s ease,
      border-color 0.14s ease,
      opacity 0.14s ease,
      box-shadow 0.14s ease;
  }

  .session-row:hover:not(.disabled) {
    background: var(--bg-3);
    border-color: var(--border-strong);
  }

  .session-row:focus-visible {
    border-color: rgba(93, 202, 165, 0.55);
    box-shadow: 0 0 0 2px rgba(93, 202, 165, 0.16);
  }

  .session-row.disabled {
    opacity: 0.6;
    cursor: progress;
  }

  .session-row.active {
    border-color: rgba(93, 202, 165, 0.32);
    background: rgba(93, 202, 165, 0.07);
  }

  .sess-dot {
    margin-top: 6px;
    display: inline-flex;
  }

  .sess-main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .sess-top {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 8px;
  }

  .sess-id {
    font-size: 11.5px;
    color: var(--text-1);
    font-weight: 550;
  }

  .sess-time {
    font-size: 10.5px;
    color: var(--text-3);
    white-space: nowrap;
  }

  .sess-sub {
    font-size: 11px;
    color: var(--text-3);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .sess-badge {
    flex: none;
    margin-top: 1px;
    font-size: 10px;
    color: var(--teal-bright);
    background: rgba(93, 202, 165, 0.1);
    border: 1px solid rgba(93, 202, 165, 0.26);
    border-radius: 5px;
    padding: 1px 5px;
    line-height: 1.4;
  }

  .sess-analysis-line {
    display: flex;
    align-items: center;
    gap: 5px;
    min-width: 0;
    max-width: 100%;
  }

  .sess-state {
    flex: none;
    font-size: 10px;
    line-height: 1.4;
    color: var(--text-3);
    background: var(--bg-1);
    border: 1px solid var(--border);
    border-radius: 4px;
    padding: 0 4px;
    white-space: nowrap;
  }

  .sess-state.analyzing {
    color: var(--teal-bright);
    border-color: rgba(93, 202, 165, 0.3);
    background: rgba(93, 202, 165, 0.08);
  }

  .sess-state.merged {
    color: var(--purple);
    border-color: rgba(175, 169, 236, 0.32);
    background: rgba(175, 169, 236, 0.09);
  }

  .sess-state.isolated {
    color: #f0bd72;
    border-color: rgba(239, 159, 39, 0.3);
    background: rgba(239, 159, 39, 0.08);
  }

  .sess-merge-line {
    flex-wrap: wrap;
  }

  .sess-state.err {
    flex: 0 1 auto;
    min-width: 0;
    max-width: 150px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: #f0a8a8;
    border-color: rgba(240, 149, 149, 0.28);
    background: rgba(240, 149, 149, 0.07);
  }

  .sess-action {
    flex: none;
    height: 20px;
    padding: 0 6px;
    border-radius: 5px;
    border: 1px solid var(--border-strong);
    background: var(--bg-1);
    color: var(--text-2);
    font-family: inherit;
    font-size: 10px;
    line-height: 1;
    white-space: nowrap;
    cursor: pointer;
    transition:
      background 0.14s ease,
      border-color 0.14s ease,
      color 0.14s ease,
      opacity 0.14s ease;
  }

  .sess-action:hover:not(:disabled) {
    background: var(--bg-3);
    border-color: rgba(93, 202, 165, 0.45);
    color: var(--teal-bright);
  }

  .sess-action:disabled {
    opacity: 0.42;
    cursor: not-allowed;
  }

  .sb-empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    gap: 8px;
    padding: 26px 14px;
    border: 1px dashed var(--border);
    border-radius: 10px;
    color: var(--text-2);
  }

  .sb-empty.small {
    padding: 14px;
  }

  .sb-empty-icon {
    width: 40px;
    height: 40px;
    border-radius: 11px;
    display: grid;
    place-items: center;
    background: var(--bg-2);
    border: 1px solid var(--border);
    color: var(--text-3);
  }

  .sb-empty-title {
    font-size: 13px;
    font-weight: 600;
    color: var(--text-1);
  }

  .sb-empty p {
    margin: 0;
    font-size: 11.5px;
    line-height: 1.6;
    color: var(--text-3);
    max-width: 250px;
  }

  .sb-foot {
    flex: none;
    padding: 10px 14px 12px;
    border-top: 1px solid var(--border);
    background: var(--bg-1);
  }

  .sb-foot :global(.panel-slot) {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .sb-foot:empty {
    display: none;
  }

  @media (max-width: 1100px) {
    .sidebar {
      position: absolute;
      right: 0;
      top: 0;
      bottom: 0;
      box-shadow: -12px 0 28px rgba(0, 0, 0, 0.35);
    }
  }
</style>
