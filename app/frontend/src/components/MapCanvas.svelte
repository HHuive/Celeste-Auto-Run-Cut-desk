<script lang="ts">
  // 地图画布：SVG + viewBox 自动适配整图；滚轮以指针为中心缩放、拖拽平移、房间卡片可拖动（按 map_key 记忆偏移）。
  // 分层渲染：房间底板（back）→ 单线通关路径（动态端口 + 内部穿行/折返曲线 + 方向箭头）→ 房间文字与徽标（front）。
  import { store } from '../lib/state.svelte';
  import { uiActions } from '../lib/bridge';
  import {
    buildRoute,
    buildVisitRoute,
    computeViewBox,
    type RouteCandidate,
    type RoomOffset,
    type RoomOffsets,
  } from '../lib/geometry';
  import type { Bounds, ProjectRoom, ProjectVisit } from '../lib/types';
  import { visitFocus } from '../lib/focus.svelte';
  import { clamp } from '../lib/format';
  import RoomCard from './RoomCard.svelte';
  import Icon from './Icon.svelte';

  const OFFSET_PREFIX = 'cc.roomOffsets.';

  let frameEl: HTMLDivElement | undefined = $state();
  let svgEl: SVGSVGElement | undefined = $state();
  let rectW = $state(0);
  let rectH = $state(0);

  let k = $state(1);
  let tx = $state(0);
  let ty = $state(0);
  let panning = $state(false);
  let panStart: { px: number; py: number; tx: number; ty: number; pointerId: number } | null = null;
  let viewKey = '';
  let viewTimer: ReturnType<typeof setTimeout> | null = null;

  // 房间拖动偏移（按 map_key 存 localStorage：cc.roomOffsets.<map_key>）
  let offsets = $state<RoomOffsets>({});
  let loadedOffsetKey: string | null = null;
  /** 拖动期间冻结 viewBox，避免包围盒变化导致比例/单位抖动 */
  let dragBase = $state<Bounds | null>(null);
  let draggingRoom = $state<string | null>(null);
  let cardDrag: {
    room: string;
    pointerId: number;
    startClientX: number;
    startClientY: number;
    baseDx: number;
    baseDy: number;
    moved: boolean;
  } | null = null;
  let suppressClick = false;
  let suppressTimer: ReturnType<typeof setTimeout> | null = null;

  const project = $derived(store.state.project);
  const rooms = $derived(project.rooms);
  const selectedName = $derived(store.state.selection.room);
  const liveRoom = $derived(
    store.state.game.in_map && !store.state.game.in_hub ? store.state.game.room : null,
  );
  /** 可见房间 = chain 中去重房间 + 录制中的当前房间；走错/失败/未到达/未成片房间完全隐藏 */
  const visibleSet = $derived.by(() => {
    const names = new Set(project.chain);
    if (liveRoom && rooms.some((r) => r.name === liveRoom)) names.add(liveRoom);
    return names;
  });
  const visibleRooms = $derived(rooms.filter((r) => visibleSet.has(r.name)));
  const hasMap = $derived(visibleRooms.length > 0 && !!project.map);
  const base = $derived(dragBase ?? computeViewBox(project, offsets));
  const useVisitRoute = $derived(project.visits.some((v) => v.nodes.length > 0));
  const visibleVisits = $derived(project.visits.filter((v) => visibleSet.has(v.room)));
  /** chain 中各房间出现的所有片段序号（0-based；重复出现按首次/再访着色） */
  const ordersByRoom = $derived.by(() => {
    const m = new Map<string, number[]>();
    project.chain.forEach((name, i) => {
      const arr = m.get(name);
      if (arr) arr.push(i);
      else m.set(name, [i]);
    });
    return m;
  });
  const fitScale = $derived(
    rectW > 0 && rectH > 0 && base.w > 0 && base.h > 0
      ? Math.min(rectW / base.w, rectH / base.h)
      : 0,
  );
  /** 世界单位 / CSS 像素（文字、描边保持恒定屏幕像素） */
  const unit = $derived(fitScale > 0 ? 1 / (fitScale * k) : 1);
  const lod = $derived(k >= 1.65 ? 'detailed' : 'simple');
  /** 旧数据降级：visits 为空但 chain 非空时保留原 buildRoute 单线（仅可见房间参与） */
  const legacyProject = $derived.by(() => {
    if (useVisitRoute) return project;
    const vis = new Set(visibleRooms.map((r) => r.name));
    return {
      ...project,
      rooms: visibleRooms,
      chain: project.chain.filter((n) => vis.has(n)),
      forward_path: project.forward_path.filter((f) => vis.has(f.room)),
    };
  });
  const route = $derived(useVisitRoute ? null : buildRoute(legacyProject, offsets, unit));
  const visitRoute = $derived(
    useVisitRoute ? buildVisitRoute(project, visibleVisits, offsets, unit, visibleSet) : null,
  );
  const stripFocus = $derived(
    visitFocus.source === 'strip' && (visitFocus.order !== null || visitFocus.room !== null),
  );
  /** 鼠标悬停的房间（用于旧候选路径高亮） */
  let hoveredRoom = $state<string | null>(null);

  const clearedCount = $derived(visibleRooms.filter((r) => r.state === 'cleared').length);
  const zoomPercent = $derived(`${Math.round(k * 100)}%`);

  function loadOffsets(key: string): RoomOffsets {
    if (!key) return {};
    try {
      const raw = localStorage.getItem(OFFSET_PREFIX + key);
      if (!raw) return {};
      const parsed = JSON.parse(raw) as unknown;
      if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
      const out: RoomOffsets = {};
      for (const [name, val] of Object.entries(parsed as Record<string, unknown>)) {
        if (!val || typeof val !== 'object') continue;
        const dx = Number((val as { dx?: unknown }).dx);
        const dy = Number((val as { dy?: unknown }).dy);
        if (Number.isFinite(dx) && Number.isFinite(dy)) out[name] = { dx, dy };
      }
      return out;
    } catch {
      return {};
    }
  }

  function persistOffsets(): void {
    const key = project.map_key ?? '';
    if (!key) return;
    try {
      const clean: RoomOffsets = {};
      for (const [name, o] of Object.entries(offsets)) {
        if (!o) continue;
        if (Math.abs(o.dx) > 0.01 || Math.abs(o.dy) > 0.01) clean[name] = { dx: o.dx, dy: o.dy };
      }
      if (Object.keys(clean).length === 0) localStorage.removeItem(OFFSET_PREFIX + key);
      else localStorage.setItem(OFFSET_PREFIX + key, JSON.stringify(clean));
    } catch {
      /* ignore */
    }
  }

  // 切换项目时载入该 map_key 的房间布局偏移
  $effect(() => {
    const key = project.map_key ?? '';
    if (key === loadedOffsetKey) return;
    loadedOffsetKey = key;
    offsets = loadOffsets(key);
    dragBase = null;
    draggingRoom = null;
    cardDrag = null;
  });

  // 切换项目/地图尺寸变化时重置视图（不含拖动偏移，避免拖完卡片后缩放被重置）
  $effect(() => {
    const key = `${project.map_key ?? 'none'}|${Math.round(project.map?.bounds.w ?? 0)}x${Math.round(
      project.map?.bounds.h ?? 0,
    )}`;
    if (key !== viewKey) {
      viewKey = key;
      k = 1;
      tx = 0;
      ty = 0;
    }
  });

  // 尺寸监听
  $effect(() => {
    const el = frameEl;
    if (!el) return;
    const ro = new ResizeObserver((entries) => {
      const r = entries[0]?.contentRect;
      if (!r) return;
      rectW = r.width;
      rectH = r.height;
    });
    ro.observe(el);
    rectW = el.clientWidth;
    rectH = el.clientHeight;
    return () => ro.disconnect();
  });

  // 非被动 wheel：以指针为中心缩放
  $effect(() => {
    const el = svgEl;
    if (!el) return;
    const handler = (e: WheelEvent) => onWheel(e);
    el.addEventListener('wheel', handler, { passive: false });
    return () => el.removeEventListener('wheel', handler);
  });

  // 注册给内建插件命令的视图动作
  $effect(() => {
    uiActions.fitView = fit;
    uiActions.zoomBy = zoomAtCenter;
    return () => {
      if (uiActions.fitView === fit) delete uiActions.fitView;
      if (uiActions.zoomBy === zoomAtCenter) delete uiActions.zoomBy;
    };
  });

  // 卸载清理计时器
  $effect(() => {
    return () => {
      if (viewTimer) clearTimeout(viewTimer);
      if (suppressTimer) clearTimeout(suppressTimer);
    };
  });

  function clientToWorld(clientX: number, clientY: number): { x: number; y: number } | null {
    if (!svgEl) return null;
    const ctm = svgEl.getScreenCTM();
    if (!ctm) return null;
    const pt = svgEl.createSVGPoint();
    pt.x = clientX;
    pt.y = clientY;
    const q = pt.matrixTransform(ctm.inverse());
    return { x: q.x, y: q.y };
  }

  function emitViewDebounced(): void {
    if (viewTimer) clearTimeout(viewTimer);
    viewTimer = setTimeout(() => {
      viewTimer = null;
      if (!store.loaded) return;
      void store.call(
        'view.set',
        {
          zoom: Number(k.toFixed(3)),
          pan_x: Number(tx.toFixed(2)),
          pan_y: Number(ty.toFixed(2)),
        },
        { silent: true },
      );
    }, 400);
  }

  function zoomAt(p: { x: number; y: number }, factor: number): void {
    const k2 = clamp(k * factor, 0.45, 16);
    if (Math.abs(k2 - k) < 1e-6) return;
    const cx = (p.x - tx) / k;
    const cy = (p.y - ty) / k;
    k = k2;
    tx = p.x - k2 * cx;
    ty = p.y - k2 * cy;
    emitViewDebounced();
  }

  function zoomAtCenter(factor: number): void {
    if (!svgEl) return;
    const r = svgEl.getBoundingClientRect();
    const p = clientToWorld(r.left + r.width / 2, r.top + r.height / 2);
    if (p) zoomAt(p, factor);
  }

  function onWheel(e: WheelEvent): void {
    if (!hasMap || !svgEl) return;
    e.preventDefault();
    const p = clientToWorld(e.clientX, e.clientY);
    if (!p) return;
    const unitDelta = e.deltaMode === 1 ? 0.035 : 0.0014;
    const factor = Math.exp(-clamp(e.deltaY, -240, 240) * unitDelta);
    zoomAt(p, factor);
  }

  function fit(): void {
    k = 1;
    tx = 0;
    ty = 0;
    emitViewDebounced();
  }

  function resetLayout(): void {
    const key = project.map_key ?? '';
    cardDrag = null;
    draggingRoom = null;
    dragBase = null;
    offsets = {};
    try {
      if (key) localStorage.removeItem(OFFSET_PREFIX + key);
    } catch {
      /* ignore */
    }
    fit();
  }

  function onPointerDown(e: PointerEvent): void {
    if (!hasMap || !svgEl) return;
    if (e.button !== 0 && e.button !== 1) return;
    const target = e.target as Element | null;
    // 左键按在房间卡片上：进入拖动候选（移动 > 3px 才算拖动，否则保留点击选中）
    if (e.button === 0 && target) {
      const cardEl = target.closest('.room-card');
      const roomName = cardEl?.getAttribute('data-room');
      if (cardEl && roomName) {
        const cur = offsets[roomName];
        cardDrag = {
          room: roomName,
          pointerId: e.pointerId,
          startClientX: e.clientX,
          startClientY: e.clientY,
          baseDx: cur?.dx ?? 0,
          baseDy: cur?.dy ?? 0,
          moved: false,
        };
        suppressClick = false;
        return;
      }
    }
    const p = clientToWorld(e.clientX, e.clientY);
    if (!p) return;
    panStart = { px: p.x, py: p.y, tx, ty, pointerId: e.pointerId };
    panning = true;
    try {
      svgEl.setPointerCapture(e.pointerId);
    } catch {
      /* ignore */
    }
    e.preventDefault();
  }

  function onPointerMove(e: PointerEvent): void {
    if (cardDrag) {
      if (e.pointerId !== cardDrag.pointerId) return;
      const dxPx = e.clientX - cardDrag.startClientX;
      const dyPx = e.clientY - cardDrag.startClientY;
      if (!cardDrag.moved) {
        if (Math.hypot(dxPx, dyPx) <= 3) return;
        cardDrag.moved = true;
        // 冻结当前 viewBox，拖拽期间 unit 恒定
        dragBase = { ...base };
        draggingRoom = cardDrag.room;
        try {
          svgEl?.setPointerCapture(e.pointerId);
        } catch {
          /* ignore */
        }
      }
      const u = unit;
      offsets = {
        ...offsets,
        [cardDrag.room]: {
          dx: cardDrag.baseDx + dxPx * u,
          dy: cardDrag.baseDy + dyPx * u,
        },
      };
      return;
    }
    if (!panning || !panStart || e.pointerId !== panStart.pointerId) return;
    const p = clientToWorld(e.clientX, e.clientY);
    if (!p) return;
    tx = panStart.tx + (p.x - panStart.px);
    ty = panStart.ty + (p.y - panStart.py);
  }

  function onPointerUp(e: PointerEvent): void {
    if (cardDrag) {
      if (e.pointerId !== cardDrag.pointerId) return;
      const moved = cardDrag.moved;
      cardDrag = null;
      draggingRoom = null;
      if (moved) {
        try {
          svgEl?.releasePointerCapture(e.pointerId);
        } catch {
          /* ignore */
        }
        dragBase = null;
        persistOffsets();
        // 拖动结束后浏览器仍可能派发 click，捕获阶段吞掉一次，避免触发选中切换
        suppressClick = true;
        if (suppressTimer) clearTimeout(suppressTimer);
        suppressTimer = setTimeout(() => {
          suppressClick = false;
          suppressTimer = null;
        }, 260);
      }
      return;
    }
    if (!panning) return;
    panning = false;
    panStart = null;
    try {
      svgEl?.releasePointerCapture(e.pointerId);
    } catch {
      /* ignore */
    }
    emitViewDebounced();
  }

  function onClickCapture(e: MouseEvent): void {
    if (!suppressClick) return;
    suppressClick = false;
    if (suppressTimer) {
      clearTimeout(suppressTimer);
      suppressTimer = null;
    }
    e.stopPropagation();
    e.preventDefault();
  }

  function onDoubleClick(e: MouseEvent): void {
    if (!hasMap) return;
    const target = e.target as Element | null;
    if (target && target.closest('.room-card')) return;
    fit();
  }

  async function onSelectRoom(name: string): Promise<void> {
    if (store.isAnyPending('rooms.select', 'rooms.deselect')) return;
    if (store.state.selection.room === name) {
      await store.call('rooms.deselect', {});
    } else {
      await store.call('rooms.select', { room: name });
    }
  }

  function onHoverRoom(name: string | null): void {
    if (hoveredRoom !== name) hoveredRoom = name;
  }

  /** 路径元素是否与当前选中房间有关（高亮 / 其余变暗） */
  function pieceActive(roomsInvolved: string[]): boolean {
    return !!selectedName && roomsInvolved.includes(selectedName);
  }

  function pieceDim(roomsInvolved: string[]): boolean {
    return !!selectedName && !pieceActive(roomsInvolved);
  }

  /** 候选路径：未实际走过；悬停/选中其端点房间时高亮 */
  function candActive(c: RouteCandidate): boolean {
    if (hoveredRoom && c.rooms.includes(hoveredRoom)) return true;
    return !!selectedName && c.rooms.includes(selectedName);
  }

  function candDim(c: RouteCandidate): boolean {
    return !!selectedName && !candActive(c) && !(hoveredRoom && c.rooms.includes(hoveredRoom));
  }

  function offsetOf(name: string): RoomOffset {
    return offsets[name] ?? { dx: 0, dy: 0 };
  }

  function roomOrders(room: ProjectRoom): number[] {
    const arr = ordersByRoom.get(room.name);
    if (arr && arr.length > 0) return arr;
    return room.order !== null ? [room.order] : [];
  }

  function roomVisits(name: string): ProjectVisit[] {
    return project.visits.filter((v) => v.room === name);
  }

  function visitActive(idx: number): boolean {
    const v = visibleVisits[idx];
    if (!v) return false;
    if (stripFocus) {
      if (visitFocus.order !== null) return v.order === visitFocus.order;
      return v.room === visitFocus.room;
    }
    return !!selectedName && v.room === selectedName;
  }

  function visitDim(idx: number): boolean {
    const hasFocus = stripFocus || !!selectedName;
    if (!hasFocus) return false;
    return !visitActive(idx);
  }

  function multiVisitActive(indices: number[]): boolean {
    return indices.some((i) => visitActive(i));
  }

  function multiVisitDim(indices: number[]): boolean {
    const hasFocus = stripFocus || !!selectedName;
    if (!hasFocus) return false;
    return !multiVisitActive(indices);
  }
</script>

<div class="map-area" bind:this={frameEl}>
  <div class="map-dotgrid" aria-hidden="true"></div>

  {#if hasMap}
    <svg
      class="map-svg"
      class:panning
      class:dragging-room={draggingRoom !== null}
      bind:this={svgEl}
      viewBox="{base.x} {base.y} {base.w} {base.h}"
      preserveAspectRatio="xMidYMid meet"
      role="application"
      aria-label="地图画布：{project.title ?? project.map_key ?? ''}"
      onpointerdown={onPointerDown}
      onpointermove={onPointerMove}
      onpointerup={onPointerUp}
      onpointercancel={onPointerUp}
      onclickcapture={onClickCapture}
      ondblclick={onDoubleClick}
    >
      <g class="map-viewport" transform="translate({tx} {ty}) scale({k})">
        {#if fitScale > 0}
          <!-- 1) 房间底板层：画在通关路径之下 -->
          {#each visibleRooms as room (room.name)}
            {@const off = offsetOf(room.name)}
            <RoomCard
              layer="back"
              room={room}
              dx={off.dx}
              dy={off.dy}
              {unit}
              {lod}
              selected={room.name === selectedName}
              live={room.name === liveRoom}
              orders={roomOrders(room)}
              roomVisits={roomVisits(room.name)}
              onselect={onSelectRoom}
              onhover={onHoverRoom}
            />
          {/each}

          <!-- 2) 进度线（位于底板之上、文字徽标之下）：v3 连续进度线；旧数据降级为原 buildRoute 单线 -->
          <g class="route-layer">
            {#if route}
              <!-- 候选路径（未实际走过）：低透明度细虚线；悬停/选中端点房间时高亮 -->
              {#each route.candidates as c (c.key)}
                <path class="route-candidate" class:active={candActive(c)} class:dim={candDim(c)} d={c.d} />
              {/each}

              {#each route.connectors as c (c.key)}
                <path
                  class="route-line"
                  class:active={pieceActive(c.rooms)}
                  class:dim={pieceDim(c.rooms)}
                  d={c.d}
                />
              {/each}
              {#each route.visits as v (v.key)}
                <path
                  class="route-line"
                  class:active={pieceActive(v.rooms)}
                  class:dim={pieceDim(v.rooms)}
                  d={v.d}
                />
              {/each}
              {#each route.dots as dot (dot.key)}
                <circle
                  class="route-dot {dot.kind}"
                  class:active={pieceActive(dot.rooms)}
                  class:dim={pieceDim(dot.rooms)}
                  cx={dot.x}
                  cy={dot.y}
                  r={(dot.kind === 'start' ? 2.6 : 3.1) * unit}
                />
              {/each}
              {#each route.arrows as a (a.key)}
                <polygon
                  class="route-arrow"
                  class:active={pieceActive(a.rooms)}
                  class:dim={pieceDim(a.rooms)}
                  points={a.points}
                />
              {/each}
            {:else if visitRoute}
              <!-- 未踩到的出生点：淡淡空心小点 -->
              {#each visitRoute.spawns as s (s.key)}
                <circle class="visit-spawn-dot" cx={s.x} cy={s.y} r={2.1 * unit} />
              {/each}

              <!-- 跨 Visit 连接线（让整图连成一条不断开的线） -->
              {#each visitRoute.links as l (l.key)}
                <path
                  class="visit-line"
                  class:active={multiVisitActive(l.visitIndices)}
                  class:dim={multiVisitDim(l.visitIndices)}
                  d={l.d}
                />
              {/each}

              <!-- 每次 Visit 内部：enter → checkpoint… → exit / ❤ -->
              {#each visitRoute.paths as v (v.key)}
                <path
                  class="visit-line"
                  class:active={visitActive(v.visitIndex)}
                  class:dim={visitDim(v.visitIndex)}
                  d={v.d}
                />
              {/each}

              <!-- 方向箭头：跨房连接处 / 长段内部 -->
              {#each visitRoute.arrows as a (a.key)}
                <polygon
                  class="visit-arrow"
                  class:active={multiVisitActive(a.visitIndices)}
                  class:dim={multiVisitDim(a.visitIndices)}
                  points={a.points}
                />
              {/each}

              <!-- enter / exit 小圆点 -->
              {#each visitRoute.dots as d (d.key)}
                <circle
                  class="visit-dot {d.kind}"
                  class:active={visitActive(d.visitIndex)}
                  class:dim={visitDim(d.visitIndex)}
                  cx={d.x}
                  cy={d.y}
                  r={(d.kind === 'enter' ? 2.7 : 2.8) * unit}
                />
              {/each}

              <!-- 检查点节点（琥珀圆点 + 序号） -->
              {#each visitRoute.checkpoints as c (c.key)}
                <g
                  class="visit-checkpoint"
                  class:active={visitActive(c.visitIndex)}
                  class:dim={visitDim(c.visitIndex)}
                >
                  <circle cx={c.x} cy={c.y} r={4.8 * unit} />
                  <text x={c.x} y={c.y + 2.3 * unit} text-anchor="middle" font-size={6.8 * unit}
                    >{c.no}</text
                  >
                </g>
              {/each}
            {/if}
          </g>

          <!-- 3) 房间文字与状态徽标层：画在通关路径之上，pointer-events: none -->
          {#each visibleRooms as room (room.name)}
            {@const off = offsetOf(room.name)}
            <RoomCard
              layer="front"
              room={room}
              dx={off.dx}
              dy={off.dy}
              {unit}
              {lod}
              selected={room.name === selectedName}
              live={room.name === liveRoom}
              orders={roomOrders(room)}
              roomVisits={roomVisits(room.name)}
              onselect={onSelectRoom}
            />
          {/each}
        {/if}
      </g>
    </svg>

    <!-- 左上：项目信息 -->
    <div class="map-chip map-title-chip">
      <span class="chip-icon"><Icon name="map" size={13} /></span>
      <div class="chip-text">
        <span class="chip-title" title={project.map_key ?? ''}>
          {project.title ?? project.map_key ?? '未命名地图'}
        </span>
        <span class="chip-sub mono">
          {visibleRooms.length} 可见 / {rooms.length} 房间 · {clearedCount} 已通过
          {#if project.map_key}<span class="chip-dot">·</span>{project.map_key}{/if}
        </span>
      </div>
    </div>

    <!-- 左下：图例（颜色 + 文字双编码） -->
    <div class="map-chip map-legend" aria-label="图例">
      <span class="legend-item"><span class="lg-line"></span>连续进度线</span>
      <span class="legend-item"><span class="lg-cp">1</span>检查点·复活点</span>
      <span class="legend-item"><span class="lg-spawn"></span>未踩出生点</span>
      <span class="legend-item"
        ><span class="lg-badge">4</span><span class="lg-badge pass">6</span>段号（再访琥珀）</span
      >
      <span class="legend-item"><span class="lg-ring"></span>当前</span>
      <span class="legend-item legend-note">仅显示成片链 + 当前房；走错/失败/未到达/未成片房隐藏</span>
    </div>

    <!-- 右下：缩放控件 -->
    <div class="map-controls" role="group" aria-label="画布缩放">
      <button
        class="ctrl-btn"
        title="缩小"
        aria-label="缩小"
        disabled={k <= 0.45}
        onclick={() => zoomAtCenter(1 / 1.25)}
      >
        <Icon name="zoom-out" size={15} />
      </button>
      <span class="ctrl-zoom mono" title="相对适配整图的缩放">{zoomPercent}</span>
      <button
        class="ctrl-btn"
        title="放大"
        aria-label="放大"
        disabled={k >= 16}
        onclick={() => zoomAtCenter(1.25)}
      >
        <Icon name="zoom-in" size={15} />
      </button>
      <span class="ctrl-sep" aria-hidden="true"></span>
      <button class="ctrl-btn wide" title="适配整图（双击空白画布同样生效）" onclick={fit}>
        <Icon name="fit" size={14} />
        <span>适配整图</span>
      </button>
      <button
        class="ctrl-btn wide"
        title="清除拖动偏移并恢复适配整图"
        onclick={resetLayout}
      >
        <Icon name="refresh" size={13} />
        <span>重置布局</span>
      </button>
    </div>
  {:else}
    <div class="map-empty">
      {#if !store.loaded && !store.mock && !store.showOffline}
        <div class="empty-card">
          <div class="empty-illus connecting">
            <span class="spin big"><Icon name="spinner" size={22} /></span>
          </div>
          <h3>正在连接控制台后端…</h3>
          <p>尝试连接 <code>127.0.0.1:8765</code></p>
        </div>
      {:else}
        <div class="empty-card">
          <svg class="empty-illus" viewBox="0 0 220 130" width="220" height="130" aria-hidden="true">
            <defs>
              <pattern id="empty-dots" width="12" height="12" patternUnits="userSpaceOnUse">
                <circle cx="1" cy="1" r="1" fill="rgba(255,255,255,0.09)" />
              </pattern>
            </defs>
            <rect x="6" y="6" width="208" height="118" rx="14" fill="url(#empty-dots)" />
            <rect x="22" y="64" width="52" height="30" rx="6" fill="#1a2028" stroke="rgba(255,255,255,0.1)" />
            <rect x="86" y="38" width="62" height="36" rx="6" fill="rgba(93,202,165,0.08)" stroke="rgba(93,202,165,0.35)" />
            <rect x="160" y="66" width="40" height="26" rx="6" fill="#1a2028" stroke="rgba(255,255,255,0.08)" stroke-dasharray="3 3" />
            <path
              d="M74 79 C 78 79, 80 58, 86 56 M148 56 C 156 56, 154 77, 160 79"
              fill="none"
              stroke="rgba(93,202,165,0.55)"
              stroke-width="1.8"
              stroke-linecap="round"
            />
            <circle cx="117" cy="56" r="3.4" fill="#5dcaa5" />
            <circle cx="48" cy="79" r="3" fill="#6b7480" />
            <circle cx="180" cy="79" r="3" fill="none" stroke="#6b7480" stroke-width="1.4" />
            <path d="M100 20 l6 -6 6 6" fill="none" stroke="rgba(255,255,255,0.22)" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" />
          </svg>

          {#if store.showOffline && !store.loaded}
            <h3>无法连接控制台后端</h3>
            <p>
              请确认 Rust 后端已在 <code>127.0.0.1:8765</code> 启动并监听。
              {#if store.bootError}<span class="empty-err">{store.bootError}</span>{/if}
            </p>
            <button class="btn btn-primary" onclick={() => store.retry()}>
              <Icon name="refresh" size={13} />
              <span>重试连接</span>
            </button>
          {:else if store.showOffline}
            <h3>后端暂时离线</h3>
            <p>界面保留最后一次状态；当前无法获取新数据，连接恢复后会自动同步。</p>
            <button class="btn" onclick={() => store.retry()}>
              <Icon name="refresh" size={13} />
              <span>立即重试</span>
            </button>
          {:else}
            <h3>还没有可展示的地图</h3>
            <p>
              {#if project.map_key}
                当前项目还没有房间卡片，录制一场后这里会自动出现。
              {:else}
                点击顶部「开始录制」并进入一张非大厅地图；或先在右上角选择一个已有项目。
              {/if}
            </p>
            <button class="btn" onclick={() => store.call('system.refresh', {})}>
              <Icon name="refresh" size={13} />
              <span>刷新状态</span>
            </button>
          {/if}

          {#if store.mock}
            <p class="empty-hint">演示模式（?mock=1）不会连接后端</p>
          {/if}
        </div>
      {/if}
    </div>
  {/if}
</div>

<style>
  .map-area {
    position: relative;
    flex: 1;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    background: var(--bg-0);
    user-select: none;
  }

  .map-dotgrid {
    position: absolute;
    inset: 0;
    pointer-events: none;
    background-image: radial-gradient(rgba(255, 255, 255, 0.055) 1px, transparent 1px);
    background-size: 22px 22px;
    background-position: 11px 11px;
    mask-image: radial-gradient(ellipse at center, #000 55%, rgba(0, 0, 0, 0.55) 100%);
    -webkit-mask-image: radial-gradient(ellipse at center, #000 55%, rgba(0, 0, 0, 0.55) 100%);
  }

  .map-svg {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    display: block;
    cursor: grab;
    touch-action: none;
  }

  .map-svg.panning,
  .map-svg.dragging-room {
    cursor: grabbing;
  }

  .map-chip {
    position: absolute;
    display: flex;
    align-items: center;
    gap: 8px;
    background: rgba(18, 22, 28, 0.86);
    border: 1px solid var(--border);
    border-radius: 10px;
    padding: 8px 12px;
    backdrop-filter: blur(6px);
    pointer-events: none;
    max-width: min(440px, calc(100% - 32px));
  }

  .map-title-chip {
    top: 14px;
    left: 14px;
  }

  .chip-icon {
    width: 26px;
    height: 26px;
    border-radius: 7px;
    display: grid;
    place-items: center;
    background: var(--bg-2);
    border: 1px solid var(--border);
    color: var(--text-2);
    flex: none;
  }

  .chip-text {
    display: flex;
    flex-direction: column;
    min-width: 0;
    line-height: 1.3;
  }

  .chip-title {
    font-size: 13px;
    font-weight: 600;
    color: var(--text-1);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .chip-sub {
    font-size: 10.5px;
    color: var(--text-3);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .chip-dot {
    margin: 0 4px;
    opacity: 0.6;
  }

  .map-legend {
    left: 14px;
    bottom: 14px;
    gap: 10px 12px;
    padding: 7px 12px;
    flex-wrap: wrap;
    max-width: min(470px, calc(100% - 28px));
  }

  .legend-item {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 11px;
    color: var(--text-2);
    white-space: nowrap;
  }

  .lg-dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    display: inline-block;
  }

  .lg-dot.cleared {
    background: var(--teal);
  }

  .lg-dot.tried {
    border: 1.5px solid var(--amber);
    background: transparent;
  }

  .lg-dot.unvisited {
    background: #4c5562;
  }

  .lg-ring {
    width: 9px;
    height: 9px;
    border-radius: 3px;
    border: 1.5px solid var(--teal-bright);
    display: inline-block;
  }

  /* 连续进度线图例：亮青绿短线 + 箭头 */
  .lg-line {
    position: relative;
    width: 22px;
    height: 0;
    display: inline-block;
    border-top: 2.4px solid #7fe3c2;
    border-radius: 2px;
  }

  .lg-line::after {
    content: '';
    position: absolute;
    right: -2px;
    top: -4.8px;
    width: 0;
    height: 0;
    border-left: 5px solid #b8f5e1;
    border-top: 3.6px solid transparent;
    border-bottom: 3.6px solid transparent;
  }

  .lg-cp {
    width: 14px;
    height: 14px;
    display: inline-grid;
    place-items: center;
    border-radius: 50%;
    background: #221a0d;
    border: 1.5px solid #ffc76b;
    color: #ffd58d;
    font-family: var(--font-mono);
    font-size: 8.5px;
    font-weight: 600;
    line-height: 1;
  }

  .lg-spawn {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    display: inline-block;
    background: rgba(18, 22, 28, 0.25);
    border: 1px solid rgba(255, 255, 255, 0.3);
  }

  .lg-badge {
    min-width: 15px;
    height: 15px;
    padding: 0 4px;
    display: inline-grid;
    place-items: center;
    border-radius: 4px;
    background: rgba(14, 17, 22, 0.75);
    border: 1px solid rgba(255, 255, 255, 0.12);
    color: var(--teal-bright);
    font-family: var(--font-mono);
    font-size: 8.5px;
    font-weight: 600;
    line-height: 1;
  }

  .lg-badge.pass {
    background: rgba(34, 26, 12, 0.8);
    border-color: rgba(239, 159, 39, 0.44);
    color: #f2bd6f;
  }

  .legend-note {
    color: var(--text-3);
    font-size: 10.5px;
    white-space: normal;
    line-height: 1.45;
  }

  .map-controls {
    position: absolute;
    right: 14px;
    bottom: 14px;
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 4px;
    background: rgba(18, 22, 28, 0.9);
    border: 1px solid var(--border);
    border-radius: 10px;
    backdrop-filter: blur(6px);
  }

  .ctrl-btn {
    height: 28px;
    min-width: 28px;
    padding: 0 6px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 5px;
    background: transparent;
    border: 1px solid transparent;
    border-radius: 7px;
    color: var(--text-2);
    font-family: inherit;
    font-size: 11.5px;
    cursor: pointer;
    transition: background 0.14s ease, color 0.14s ease, border-color 0.14s ease;
  }

  .ctrl-btn:hover:not(:disabled) {
    background: var(--bg-3);
    color: var(--text-1);
  }

  .ctrl-btn:disabled {
    opacity: 0.35;
    cursor: not-allowed;
  }

  .ctrl-btn.wide {
    padding: 0 9px;
  }

  .ctrl-zoom {
    min-width: 46px;
    text-align: center;
    font-size: 11px;
    color: var(--text-2);
  }

  .ctrl-sep {
    width: 1px;
    height: 18px;
    background: var(--border);
    margin: 0 3px;
  }

  .map-empty {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    padding: 24px;
  }

  .empty-card {
    max-width: 420px;
    text-align: center;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
  }

  .empty-illus {
    margin-bottom: 2px;
  }

  .empty-illus.connecting {
    height: 72px;
    display: grid;
    place-items: center;
  }

  .empty-card h3 {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
    color: var(--text-1);
  }

  .empty-card p {
    margin: 0;
    font-size: 12.5px;
    line-height: 1.6;
    color: var(--text-2);
    max-width: 380px;
  }

  .empty-card code {
    font-family: var(--font-mono);
    font-size: 11.5px;
    color: var(--text-1);
    background: var(--bg-2);
    border: 1px solid var(--border);
    border-radius: 5px;
    padding: 1px 5px;
  }

  .empty-err {
    display: block;
    margin-top: 4px;
    color: var(--text-3);
    font-size: 11.5px;
    font-family: var(--font-mono);
    word-break: break-all;
  }

  .empty-card .btn {
    margin-top: 8px;
  }

  .empty-hint {
    font-size: 11px !important;
    color: var(--text-3) !important;
  }

  .spin.big {
    color: var(--teal);
  }
</style>
