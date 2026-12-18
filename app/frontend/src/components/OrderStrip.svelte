<script lang="ts">
  // 底部渲染顺序条：每格 = 一个成片片段（order / chain 下标）。
  // 类别标签：通关（青绿）+ 路过（琥珀）/ 折返 ↺ / 草莓 🍓 / 吃心 ❤；
  // 有检查点拼接（spliced / pieces>1）时显示拼接子段；hover 联动地图高亮对应 Visit，点击选中/预览片段。
  import { store } from '../lib/state.svelte';
  import { clearStripFocus, setStripFocus } from '../lib/focus.svelte';
  import { clearRenderDrag, renderDrag, setRenderDrag } from '../lib/renderDrag.svelte';
  import { shortRoomName } from '../lib/geometry';
  import type { ProjectRoom, ProjectVisit, RoomClip } from '../lib/types';
  import Icon from './Icon.svelte';

  const COLLAPSE_KEY = 'cc.orderStrip.collapsed';

  interface StripPiece {
    label: string;
    kind: 'first' | 'mid' | 'last';
    start: number | null;
    end: number | null;
    duration: number | null;
    title: string;
  }

  interface StripCell {
    key: string;
    index: number;
    roomName: string;
    short: string;
    clip: RoomClip | null;
    visit: ProjectVisit | null;
    pass: boolean;
    loop: boolean;
    berry: boolean;
    heart: boolean;
    live: boolean;
    nextShort: string | null;
    duration: number | null;
    checkpointCount: number;
    pieces: StripPiece[];
    active: boolean;
    focusOrder: number | null;
    title: string;
  }

  let collapsed = $state(false);
  let dropIndex = $state<number | null>(null);
  let dragSuppressUntil = 0;

  try {
    collapsed = localStorage.getItem(COLLAPSE_KEY) === '1';
  } catch {
    /* ignore */
  }

  function toggleCollapsed(): void {
    collapsed = !collapsed;
    try {
      localStorage.setItem(COLLAPSE_KEY, collapsed ? '1' : '0');
    } catch {
      /* ignore */
    }
  }

  const project = $derived(store.state.project);
  const chain = $derived(project.chain);
  const recording = $derived(store.state.recorder.state === 'recording');
  const busyRender = $derived(store.isAnyPending('render.set_order', 'render.reset'));
  const canEdit = $derived(!recording && !busyRender);
  const blockedTitle = $derived(
    recording ? '录制中不能调整渲染顺序' : busyRender ? '正在更新渲染顺序…' : '',
  );
  const hasCandidates = $derived(project.rooms.some((r) => r.clips.length > 0));
  const projectExists = $derived(
    !!project.map_key || !!project.title || project.rooms.length > 0,
  );
  const roomsByName = $derived.by(() => {
    const m = new Map<string, ProjectRoom>();
    for (const r of project.rooms) m.set(r.name, r);
    return m;
  });

  const cells = $derived.by<StripCell[]>(() => {
    const names = project.chain;
    const rooms = roomsByName;
    const selRoom = store.state.selection.room;
    const selUrl = store.state.player.url;
    const out: StripCell[] = [];
    for (let i = 0; i < names.length; i++) {
      const roomName = names[i];
      const room = rooms.get(roomName) ?? null;
      const clip =
        room?.clips.find((c) => c.in_film && c.order === i) ??
        room?.clips.find((c) => c.order === i) ??
        null;
      let visit: ProjectVisit | null = project.visits.find((v) => v.order === i) ?? null;
      if (!visit) {
        visit =
          project.visits.find((v) => v.room === roomName && v.status === 'live') ??
          project.visits.find((v) => v.room === roomName) ??
          null;
      }
      const firstIdx = names.indexOf(roomName);
      const pass = firstIdx >= 0 && firstIdx < i;
      const loop = i > 0 && i < names.length - 1 && names[i - 1] === names[i + 1];
      const isLast = i === names.length - 1;
      const live = !clip && visit?.status === 'live';
      const berry = clip
        ? clip.berry === true
        : live && room?.berry === true;
      const heart = isLast && (room?.heart === true || clip?.kind === 'heart');
      const nextShort = i < names.length - 1 ? shortRoomName(names[i + 1]) : null;

      let duration: number | null = null;
      if (clip) {
        // 拼接片段的 start/end 是外框（中间含被剪掉的死亡重试间隔），实际时长取 pieces 之和
        const pieceSum = (clip.pieces ?? []).reduce((acc, p) => acc + Math.max(0, p.end - p.start), 0);
        const d = (clip.pieces?.length ?? 0) > 0 && pieceSum > 0 ? pieceSum : clip.end - clip.start;
        if (Number.isFinite(d) && d > 0) duration = d;
      } else if (visit) {
        const ts = visit.nodes
          .map((n) => n.t)
          .filter((t): t is number => typeof t === 'number' && Number.isFinite(t));
        if (ts.length >= 2) {
          const d = Math.max(...ts) - Math.min(...ts);
          if (d > 0) duration = d;
        }
      }

      const rawPieces = clip ? clip.pieces : [];
      const nodeCps = visit
        ? visit.nodes.filter((n) => n.kind === 'checkpoint').length
        : 0;
      const checkpointCount = Math.max(clip?.checkpoint_count ?? 0, nodeCps);
      const declared = Math.max(rawPieces.length, visit?.pieces ?? 0);
      const spliced = clip?.spliced === true || visit?.spliced === true || declared > 1;
      const pieceCount = spliced ? Math.max(2, declared) : 0;
      const pieces: StripPiece[] = [];
      for (let j = 0; j < pieceCount; j++) {
        const label =
          j === 0
            ? '入口→检查点'
            : j === pieceCount - 1
              ? '重生→过关'
              : '检查点→检查点';
        const kind: StripPiece['kind'] =
          j === 0 ? 'first' : j === pieceCount - 1 ? 'last' : 'mid';
        const src = rawPieces[j];
        const start = src ? src.start : null;
        const end = src ? src.end : null;
        const pieceDur =
          start !== null && end !== null ? Math.max(0, end - start) : null;
        const timeText =
          start !== null && end !== null
            ? `${start.toFixed(2)}s–${end.toFixed(2)}s${pieceDur !== null ? `（${pieceDur.toFixed(1)}s）` : ''}`
            : '时长未知';
        pieces.push({
          label,
          kind,
          start,
          end,
          duration: pieceDur,
          title: `第 ${j + 1} 段 · ${label} · ${timeText}`,
        });
      }

      let active = false;
      if (clip?.url && selUrl) {
        active = clip.url === selUrl;
      } else if (selRoom === roomName) {
        active =
          !clip?.url ||
          !selUrl ||
          clip.url === (room?.clip_url ?? null) ||
          (!room?.clip_url && !clip?.url);
      }

      const tags: string[] = [live ? '录制中' : '通关'];
      if (pass) tags.push('路过');
      if (loop) tags.push('折返 ↺');
      if (berry) tags.push('🍓 草莓');
      if (heart) tags.push('❤ 吃心');
      const nextText = nextShort ? `→ ${nextShort}` : heart ? '❤ 收尾' : '';
      const pieceText =
        pieces.length > 0
          ? ` · 拼接×${pieces.length}：${pieces.map((p) => p.title).join('；')}`
          : '';
      const title =
        `第 ${i + 1} 段 · ${shortRoomName(roomName)}（${roomName}）· ${tags.join(' / ')}` +
        `${nextText ? ` · 去向 ${nextText}` : ''}` +
        `${duration !== null ? ` · ${duration.toFixed(1)}s` : ''}` +
        `${checkpointCount > 0 ? ` · 检查点 ${checkpointCount} 个` : ''}` +
        `${pieceText}` +
        `${clip?.url ? ' · 点击预览片段' : ' · 点击选中房间'}`;

      out.push({
        key: `${i}:${roomName}`,
        index: i,
        roomName,
        short: shortRoomName(roomName),
        clip,
        visit,
        pass,
        loop,
        berry,
        heart,
        live,
        nextShort,
        duration,
        checkpointCount,
        pieces,
        active,
        focusOrder: visit && visit.order === null ? null : i,
        title,
      });
    }
    return out;
  });

  const showStrip = $derived(
    cells.length > 0 || (projectExists && (project.render_custom || hasCandidates)),
  );

  $effect(() => {
    return () => clearStripFocus();
  });

  $effect(() => {
    if (!renderDrag.clipId && dropIndex !== null) dropIndex = null;
  });

  function focusCell(cell: StripCell): void {
    setStripFocus(cell.focusOrder, cell.roomName);
  }

  function clearFocus(): void {
    clearStripFocus();
  }

  async function clickCell(cell: StripCell): Promise<void> {
    if (Date.now() < dragSuppressUntil) return;
    if (store.isAnyPending('rooms.select', 'rooms.deselect')) return;
    if (cell.clip?.id) {
      await store.call('rooms.select', { room: cell.roomName, clip: cell.clip.id });
    } else {
      await store.call('rooms.select', { room: cell.roomName });
    }
  }

  function stripIds(list: StripCell[]): string[] {
    return list.map((c) => c.clip?.id ?? '').filter((id): id is string => id.length > 0);
  }

  function sameIds(a: string[], b: string[]): boolean {
    return a.length === b.length && a.every((id, i) => id === b[i]);
  }

  function onCellDragStart(e: DragEvent, cell: StripCell): void {
    const target = e.target as Element | null;
    if (target?.closest?.('.oc-del')) {
      e.preventDefault();
      return;
    }
    if (!canEdit || !cell.clip) {
      e.preventDefault();
      return;
    }
    setRenderDrag(cell.clip.id, 'strip');
    if (e.dataTransfer) {
      e.dataTransfer.setData('text/plain', cell.clip.id);
      e.dataTransfer.setData('application/x-cc-clip', cell.clip.id);
      e.dataTransfer.effectAllowed = 'move';
    }
  }

  function onCellDragEnd(): void {
    dragSuppressUntil = Date.now() + 160;
    clearRenderDrag();
    dropIndex = null;
  }

  function onBodyDragOver(e: DragEvent): void {
    if (!canEdit || !renderDrag.clipId || !renderDrag.source) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = 'move';
    const body = e.currentTarget as HTMLElement;
    const target = e.target as Element | null;
    const wrap = target?.closest?.('.oc-wrap') as HTMLElement | null;
    if (wrap && body.contains(wrap)) {
      const rect = wrap.getBoundingClientRect();
      const idx = Number(wrap.dataset.index ?? '0');
      dropIndex = e.clientX < rect.left + rect.width / 2 ? idx : idx + 1;
    } else {
      // 拖到顺序条空白区域（右侧/底部/空 dropzone）→ 追加到末尾
      dropIndex = cells.length;
    }
  }

  function onBodyDragLeave(e: DragEvent): void {
    const body = e.currentTarget as HTMLElement;
    const rect = body.getBoundingClientRect();
    if (
      e.clientX <= rect.left ||
      e.clientX >= rect.right ||
      e.clientY <= rect.top ||
      e.clientY >= rect.bottom
    ) {
      dropIndex = null;
    }
  }

  async function onBodyDrop(e: DragEvent): Promise<void> {
    if (!canEdit || !renderDrag.clipId || !renderDrag.source) return;
    e.preventDefault();
    const dragged = renderDrag.clipId;
    const source = renderDrag.source;
    const gapCells = dropIndex ?? cells.length;
    dropIndex = null;
    const oldIds = stripIds(cells);
    const gapId = cells.slice(0, gapCells).filter((c) => c.clip).length;
    const newIds = [...oldIds];
    const from = newIds.indexOf(dragged);
    if (source === 'strip') {
      if (from < 0) {
        clearRenderDrag();
        return;
      }
      newIds.splice(from, 1);
      const adj = gapId - (from < gapId ? 1 : 0);
      newIds.splice(Math.max(0, Math.min(adj, newIds.length)), 0, dragged);
    } else if (from >= 0) {
      newIds.splice(from, 1);
      const adj = gapId - (from < gapId ? 1 : 0);
      newIds.splice(Math.max(0, Math.min(adj, newIds.length)), 0, dragged);
    } else {
      const adj = Math.max(0, Math.min(gapId, newIds.length));
      newIds.splice(adj, 0, dragged);
    }
    if (sameIds(oldIds, newIds)) {
      clearRenderDrag();
      return;
    }
    const res = await store.call('render.set_order', { clip_ids: newIds });
    if (res.ok) {
      await store.refreshState();
      store.showToast('success', '渲染顺序已更新');
    }
    clearRenderDrag();
  }

  async function removeCell(cell: StripCell): Promise<void> {
    if (!canEdit || !cell.clip) return;
    const oldIds = stripIds(cells);
    const newIds = oldIds.filter((id) => id !== cell.clip!.id);
    if (sameIds(oldIds, newIds)) return;
    const res = await store.call('render.set_order', { clip_ids: newIds });
    if (res.ok) {
      await store.refreshState();
      store.showToast('success', '已从渲染顺序移除');
    }
  }

  async function resetOrder(): Promise<void> {
    if (!canEdit) return;
    const res = await store.call('render.reset', {});
    if (res.ok) {
      await store.refreshState();
      store.showToast('success', '已恢复智能顺序');
    }
  }
</script>

{#if showStrip}
  <section class="order-strip" class:collapsed aria-label="渲染顺序条">
    <div class="os-head">
      <span class="os-title">
        <Icon name="layers" size={13} />
        <span>渲染顺序</span>
      </span>
      {#if project.render_custom}
        <span class="os-custom-tag" title="当前使用自定义渲染顺序覆盖">自定义顺序</span>
      {/if}
      <span class="os-sub">
        {#if cells.length > 0}
          {cells.length} 段 · 拖动排序 · 悬停高亮地图 · 点击预览片段
        {:else}
          空顺序
        {/if}
      </span>
      {#if project.render_custom}
        <button
          class="os-reset"
          type="button"
          disabled={!canEdit}
          title={canEdit ? '删除自定义顺序覆盖，恢复智能默认顺序' : blockedTitle}
          onclick={() => void resetOrder()}
        >
          {#if store.isPending('render.reset')}
            <span class="spin"><Icon name="spinner" size={11} /></span>
          {/if}
          <span>重置为智能顺序</span>
        </button>
      {/if}
      <button
        class="os-toggle"
        type="button"
        title={collapsed ? '展开渲染顺序条' : '折叠渲染顺序条'}
        aria-label={collapsed ? '展开渲染顺序条' : '折叠渲染顺序条'}
        aria-expanded={!collapsed}
        onclick={toggleCollapsed}
      >
        <Icon name={collapsed ? 'chevron-up' : 'chevron-down'} size={13} />
      </button>
    </div>

    {#if !collapsed}
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div
        class="os-body"
        class:os-body-empty={cells.length === 0}
        onmouseleave={clearFocus}
        ondragover={onBodyDragOver}
        ondragleave={onBodyDragLeave}
        ondrop={(e) => void onBodyDrop(e)}
      >
        {#if cells.length === 0}
          <div class="os-empty" class:drop-active={dropIndex !== null}>
            <span class="os-empty-icon"><Icon name="layers" size={16} /></span>
            <span class="os-empty-text">
              渲染顺序为空：从右侧房间片段列表拖到这里，或点「重置为智能顺序」
            </span>
          </div>
        {:else}
          {#each cells as cell, i (cell.key)}
            <div
              class="oc-wrap"
              class:dragging={renderDrag.source === 'strip' && renderDrag.clipId === cell.clip?.id}
              class:drop-before={dropIndex === i}
              class:drop-after={i === cells.length - 1 && dropIndex === cells.length}
              data-index={i}
              draggable={canEdit && !!cell.clip}
              ondragstart={(e) => onCellDragStart(e, cell)}
              ondragend={onCellDragEnd}
            >
              <button
                type="button"
                class="order-cell"
                class:active={cell.active}
                class:pass={cell.pass}
                class:loop={cell.loop}
                class:heart={cell.heart}
                title={cell.title}
                disabled={store.isAnyPending('rooms.select', 'rooms.deselect')}
                onmouseenter={() => focusCell(cell)}
                onmouseleave={clearFocus}
                onclick={() => void clickCell(cell)}
              >
                <div class="oc-top">
                  <span class="oc-order mono" class:pass={cell.pass}>{cell.index + 1}</span>
                  <span class="oc-room" title={cell.roomName}>{cell.short}</span>
                  <span class="oc-dur mono"
                    >{cell.duration !== null ? `${cell.duration.toFixed(1)}s` : '—'}</span
                  >
                </div>

                <div class="oc-tags">
                  <span class="oc-tag clear" class:live={cell.live}
                    >{cell.live ? '录制中' : '通关'}</span
                  >
                  {#if cell.pass}<span class="oc-tag pass">路过</span>{/if}
                  {#if cell.loop}<span class="oc-tag loop">折返 ↺</span>{/if}
                  {#if cell.berry}<span class="oc-tag berry">🍓 草莓</span>{/if}
                  {#if cell.heart}<span class="oc-tag heart">❤ 吃心</span>{/if}
                </div>

                <div class="oc-next">
                  {#if cell.nextShort}
                    <span class="oc-next-label">去向</span>
                    <span class="oc-next-room mono">→ {cell.nextShort}</span>
                  {:else if cell.heart}
                    <span class="oc-next-heart">❤ 收尾</span>
                  {:else}
                    <span class="oc-next-label">终点</span>
                  {/if}
                  {#if cell.checkpointCount > 0}
                    <span class="oc-cp" title="本段经过的检查点（复活点）数量"
                      >检查点 {cell.checkpointCount}</span
                    >
                  {/if}
                </div>

                {#if cell.pieces.length > 0}
                  <div class="oc-splice">
                    <span class="oc-splice-head">拼接 ×{cell.pieces.length}</span>
                    <div class="oc-pieces">
                      {#each cell.pieces as p, j (j)}
                        <span class="oc-piece {p.kind}" title={p.title}>
                          <span class="oc-piece-dot" aria-hidden="true"></span>
                          <span class="oc-piece-label">{p.label}</span>
                          {#if p.duration !== null}
                            <span class="oc-piece-dur mono">{p.duration.toFixed(1)}s</span>
                          {/if}
                        </span>
                      {/each}
                    </div>
                  </div>
                {/if}
              </button>
              <button
                class="oc-del"
                type="button"
                draggable="false"
                disabled={!canEdit || !cell.clip}
                title={canEdit
                  ? '从渲染顺序移除（片段文件保留，可从右侧片段列表拖回）'
                  : blockedTitle}
                aria-label="从渲染顺序移除"
                onclick={(e) => {
                  e.stopPropagation();
                  void removeCell(cell);
                }}
                onmousedown={(e) => {
                  e.stopPropagation();
                  e.preventDefault();
                }}
              >
                ×
              </button>
            </div>
          {/each}
        {/if}
      </div>
    {/if}
  </section>
{/if}

<style>
  .order-strip {
    flex: none;
    display: flex;
    flex-direction: column;
    min-width: 0;
    background: var(--bg-1);
    border-top: 1px solid var(--border);
  }

  .os-head {
    flex: none;
    height: 32px;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 0 10px 0 12px;
    border-bottom: 1px solid var(--border);
    min-width: 0;
  }

  .order-strip.collapsed .os-head {
    border-bottom-color: transparent;
  }

  .os-title {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 11.5px;
    font-weight: 600;
    color: var(--text-2);
    letter-spacing: 0.02em;
    white-space: nowrap;
    flex: none;
  }

  .os-sub {
    font-size: 10.5px;
    color: var(--text-3);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
    flex: 1;
  }

  .os-custom-tag {
    flex: none;
    display: inline-flex;
    align-items: center;
    height: 19px;
    padding: 0 7px;
    border-radius: 999px;
    font-size: 10px;
    font-weight: 550;
    color: #f2bd6f;
    background: rgba(239, 159, 39, 0.1);
    border: 1px solid rgba(239, 159, 39, 0.36);
    white-space: nowrap;
  }

  .os-reset {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 22px;
    padding: 0 8px;
    border-radius: 6px;
    border: 1px solid rgba(93, 202, 165, 0.3);
    background: rgba(93, 202, 165, 0.08);
    color: var(--teal-bright);
    font-family: inherit;
    font-size: 10.5px;
    font-weight: 550;
    white-space: nowrap;
    cursor: pointer;
    transition: background 0.14s ease, border-color 0.14s ease, opacity 0.14s ease;
  }

  .os-reset:hover:not(:disabled) {
    background: rgba(93, 202, 165, 0.16);
    border-color: rgba(93, 202, 165, 0.5);
  }

  .os-reset:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .os-toggle {
    flex: none;
    width: 24px;
    height: 24px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    border: 1px solid transparent;
    border-radius: 6px;
    color: var(--text-3);
    cursor: pointer;
    transition: background 0.14s ease, color 0.14s ease, border-color 0.14s ease;
  }

  .os-toggle:hover {
    background: var(--bg-2);
    border-color: var(--border);
    color: var(--text-1);
  }

  .os-body {
    display: flex;
    align-items: stretch;
    gap: 8px;
    padding: 8px 12px 10px;
    overflow-x: auto;
    overflow-y: hidden;
    min-width: 0;
    min-height: 62px;
    box-sizing: border-box;
  }

  .os-body-empty {
    align-items: stretch;
  }

  .os-empty {
    flex: 1;
    min-width: 0;
    min-height: 62px;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    padding: 10px 16px;
    border: 1px dashed var(--border-strong);
    border-radius: 9px;
    background: rgba(255, 255, 255, 0.015);
    color: var(--text-2);
    font-size: 11.5px;
    line-height: 1.5;
    text-align: center;
    transition: background 0.14s ease, border-color 0.14s ease, color 0.14s ease;
  }

  .os-empty-icon {
    flex: none;
    display: inline-flex;
    color: var(--text-3);
  }

  .os-empty.drop-active {
    border-color: rgba(93, 202, 165, 0.62);
    background: rgba(93, 202, 165, 0.08);
    color: var(--teal-bright);
  }

  .os-empty.drop-active .os-empty-icon {
    color: var(--teal-bright);
  }

  .oc-wrap {
    position: relative;
    flex: 0 0 auto;
    min-width: 158px;
    display: flex;
    align-items: stretch;
    transition: opacity 0.14s ease;
  }

  .oc-wrap[draggable='true'] .order-cell {
    cursor: grab;
  }

  .oc-wrap.dragging {
    opacity: 0.42;
  }

  .oc-wrap.drop-before::before,
  .oc-wrap.drop-after::after {
    content: '';
    position: absolute;
    top: 3px;
    bottom: 3px;
    width: 2px;
    border-radius: 2px;
    background: var(--teal-bright);
    box-shadow: 0 0 8px rgba(93, 202, 165, 0.85);
    pointer-events: none;
    z-index: 3;
  }

  .oc-wrap.drop-before::before {
    left: -5px;
  }

  .oc-wrap.drop-after::after {
    right: -5px;
  }

  .order-cell {
    flex: 1;
    min-width: 0;
    width: 100%;
    display: flex;
    flex-direction: column;
    align-items: stretch;
    gap: 5px;
    text-align: left;
    padding: 8px 9px 9px 10px;
    background: #15201d;
    border: 1px solid rgba(93, 202, 165, 0.18);
    border-radius: 9px;
    color: var(--text-2);
    font-family: inherit;
    cursor: pointer;
    transition:
      background 0.14s ease,
      border-color 0.14s ease,
      box-shadow 0.14s ease;
  }

  .order-cell:hover:not(:disabled) {
    background: #1b2a25;
    border-color: rgba(93, 202, 165, 0.36);
  }

  .order-cell:disabled {
    opacity: 0.65;
    cursor: progress;
  }

  .order-cell.active {
    border-color: rgba(93, 202, 165, 0.55);
    background: rgba(93, 202, 165, 0.09);
    box-shadow: inset 0 0 0 1px rgba(93, 202, 165, 0.18);
  }

  .order-cell.loop {
    border-style: dashed;
  }

  .oc-top {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    padding-right: 19px;
  }

  .oc-del {
    position: absolute;
    top: 4px;
    right: 4px;
    z-index: 2;
    width: 18px;
    height: 18px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: 0;
    border-radius: 5px;
    border: 1px solid transparent;
    background: transparent;
    color: var(--text-3);
    font-family: inherit;
    font-size: 14px;
    line-height: 1;
    cursor: pointer;
    opacity: 0.72;
    transition: background 0.14s ease, color 0.14s ease, border-color 0.14s ease, opacity 0.14s ease;
  }

  .oc-del:hover:not(:disabled) {
    opacity: 1;
    color: #f4b8b8;
    background: rgba(240, 149, 149, 0.12);
    border-color: rgba(240, 149, 149, 0.34);
  }

  .oc-del:disabled {
    opacity: 0.28;
    cursor: not-allowed;
  }

  .oc-order {
    flex: none;
    min-width: 20px;
    height: 19px;
    padding: 0 5px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border-radius: 5px;
    background: rgba(93, 202, 165, 0.14);
    border: 1px solid rgba(93, 202, 165, 0.36);
    color: var(--teal-bright);
    font-size: 10.5px;
    font-weight: 700;
    line-height: 1;
  }

  .oc-order.pass {
    background: rgba(239, 159, 39, 0.13);
    border-color: rgba(239, 159, 39, 0.38);
    color: #f2bd6f;
  }

  .oc-room {
    flex: 1;
    min-width: 0;
    font-size: 12px;
    font-weight: 600;
    color: var(--text-1);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .oc-dur {
    flex: none;
    font-size: 10.5px;
    color: var(--text-3);
    white-space: nowrap;
  }

  .oc-tags {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }

  .oc-tag {
    display: inline-flex;
    align-items: center;
    height: 18px;
    padding: 0 6px;
    border-radius: 5px;
    font-size: 10px;
    font-weight: 550;
    white-space: nowrap;
    line-height: 1;
  }

  .oc-tag.clear {
    color: var(--teal-bright);
    background: rgba(93, 202, 165, 0.12);
    border: 1px solid rgba(93, 202, 165, 0.3);
  }

  .oc-tag.clear.live {
    color: #c7d3e3;
    background: rgba(154, 164, 178, 0.12);
    border-color: rgba(154, 164, 178, 0.3);
  }

  .oc-tag.pass {
    color: #f2bd6f;
    background: rgba(239, 159, 39, 0.11);
    border: 1px solid rgba(239, 159, 39, 0.34);
  }

  .oc-tag.loop {
    color: #b9b3f0;
    background: rgba(175, 169, 236, 0.11);
    border: 1px solid rgba(175, 169, 236, 0.32);
  }

  .oc-tag.berry {
    color: #f0a6a6;
    background: rgba(232, 138, 138, 0.1);
    border: 1px solid rgba(232, 138, 138, 0.32);
  }

  .oc-tag.heart {
    color: #eda7b7;
    background: rgba(232, 162, 180, 0.1);
    border: 1px solid rgba(232, 162, 180, 0.32);
  }

  .oc-next {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
    font-size: 10.5px;
    color: var(--text-2);
  }

  .oc-next-label {
    color: var(--text-3);
  }

  .oc-next-room {
    color: var(--text-1);
    font-size: 10.5px;
    font-weight: 600;
    white-space: nowrap;
  }

  .oc-next-heart {
    color: var(--rose);
    font-weight: 600;
    white-space: nowrap;
  }

  .oc-cp {
    margin-left: auto;
    font-size: 9.5px;
    color: #f2c37b;
    background: rgba(239, 159, 39, 0.1);
    border: 1px solid rgba(239, 159, 39, 0.28);
    border-radius: 4px;
    padding: 1px 5px;
    white-space: nowrap;
  }

  .oc-splice {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding-top: 5px;
    border-top: 1px dashed var(--border-strong);
  }

  .oc-splice-head {
    font-size: 9.5px;
    font-weight: 600;
    color: #f2bd6f;
    letter-spacing: 0.02em;
    white-space: nowrap;
  }

  .oc-pieces {
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .oc-piece {
    display: flex;
    align-items: center;
    gap: 5px;
    padding: 2px 5px;
    border-radius: 5px;
    background: var(--bg-1);
    border: 1px solid var(--border);
    font-size: 10px;
    color: var(--text-2);
    white-space: nowrap;
  }

  .oc-piece-dot {
    flex: none;
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: var(--teal);
  }

  .oc-piece.mid .oc-piece-dot {
    background: var(--amber);
  }

  .oc-piece.last .oc-piece-dot {
    background: var(--teal-bright);
  }

  .oc-piece-label {
    flex: 1;
    min-width: 0;
  }

  .oc-piece-dur {
    flex: none;
    font-size: 9.5px;
    color: var(--text-3);
  }

  @media (max-width: 900px) {
    .os-sub {
      display: none;
    }
  }
</style>
