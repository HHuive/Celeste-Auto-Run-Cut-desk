<script lang="ts">
  // 房间卡片（SVG，双层渲染）：
  // - layer="back"：卡片底板（不透明矩形 + 选中/当前描边），承载点击选中、拖动与 hover 事件；
  // - layer="front"：文字与状态徽标（#序号、房间名、🍓、状态点、尝试/死亡、❤️ 大心），
  //   由 MapCanvas 画在通关路径之上、且 pointer-events: none，保证线条位于文字/徽标之下。
  // 房间卡片按真实坐标/尺寸（屏幕空间内缩 1.5px 防粘连），文字与描边保持屏幕像素恒定。
  import type { ProjectRoom, ProjectVisit } from '../lib/types';
  import { heartPathAt, shortRoomName, stateLabel } from '../lib/geometry';
  import { truncateToPx } from '../lib/format';

  let {
    room,
    layer = 'back',
    dx = 0,
    dy = 0,
    unit,
    lod = 'simple',
    selected = false,
    live = false,
    orders = [],
    roomVisits = [],
    onselect,
    onhover,
  }: {
    room: ProjectRoom;
    layer?: 'back' | 'front';
    /** 用户拖动产生的偏移（地图坐标） */
    dx?: number;
    dy?: number;
    /** 世界单位 / CSS 像素 */
    unit: number;
    lod?: 'simple' | 'detailed';
    selected?: boolean;
    live?: boolean;
    /** 该房间在 chain 中的所有片段序号（0-based；重复出现→首次青绿、再访琥珀） */
    orders?: number[];
    /** 该房间的 Visit（用于 title 中检查点/拼接信息） */
    roomVisits?: ProjectVisit[];
    onselect: (name: string) => void;
    onhover?: (name: string | null) => void;
  } = $props();

  const b = $derived({ x: room.bounds.x + dx, y: room.bounds.y + dy, w: room.bounds.w, h: room.bounds.h });
  // 屏幕空间内缩约 1.5px：真实地图里相邻房间 Bounds 会贴合，避免卡片边框粘在一起
  const pad = $derived(Math.min(unit * 1.5, b.w * 0.1, b.h * 0.1));
  const bx = $derived(b.x + pad);
  const by = $derived(b.y + pad);
  const bw = $derived(Math.max(1, b.w - pad * 2));
  const bh = $derived(Math.max(1, b.h - pad * 2));

  const pxW = $derived(unit > 0 ? bw / unit : 9999);
  const pxH = $derived(unit > 0 ? bh / unit : 9999);
  const short = $derived(shortRoomName(room.name));
  const BADGE_H = 14.5;
  const BADGE_GAP = 3;
  const BADGE_FONT = 10.4;
  const badgeEntries = $derived.by(() => {
    const src = orders.length > 0 ? orders : room.order !== null ? [room.order] : [];
    return src.map((order, i) => ({ order, label: String(order + 1), pass: i > 0 }));
  });
  const visitCount = $derived(roomVisits.length);
  const checkpointCount = $derived(
    roomVisits.reduce(
      (n, v) => n + v.nodes.filter((node) => node.kind === 'checkpoint').length,
      0,
    ),
  );
  const splicedVisits = $derived(roomVisits.filter((v) => v.spliced || v.pieces > 1).length);
  const badgeTitle = $derived(
    badgeEntries.length > 0
      ? ` · 段号 ${badgeEntries.map((b) => `#${b.label}${b.pass ? '(再访)' : ''}`).join(' ')}`
      : '',
  );

  // 吃心大心：尺寸 = min(w,h) * 0.32（地图坐标），中心位于卡片中心
  const heartSize = $derived(Math.min(bw, bh) * 0.32);
  const heartPx = $derived(unit > 0 ? heartSize / unit : 0);
  const heartD = $derived(heartPathAt(bx + bw / 2, by + bh / 2, heartSize));

  // 两档 LOD（全景简卡 / 放大详卡），极小尺寸退化为纯状态点
  const mode = $derived.by((): 'detailed' | 'simple' | 'dot' => {
    if (lod === 'detailed' && pxW >= 136 && pxH >= 50) return 'detailed';
    if (pxW >= 27 && pxH >= 16) return 'simple';
    return 'dot';
  });

  const showBerryDetailed = $derived(room.berry);
  const showBerrySimple = $derived(room.berry && pxW >= 46 && pxH >= 24);

  // 段号徽章：屏幕尺寸恒定（用 unit 换算世界坐标），任何 LOD 下都绘制，首个青绿、再访琥珀
  const badgeLayout = $derived.by(() => {
    let x = 0;
    const items = badgeEntries.map((b) => {
      const w = Math.max(BADGE_H, 7 + b.label.length * 6.4);
      const item = { ...b, x, w };
      x += w + BADGE_GAP;
      return item;
    });
    const totalW = items.length > 0 ? x - BADGE_GAP : 0;
    return { items, totalW };
  });
  const badgePos = $derived.by(() => {
    const wWorld = u(badgeLayout.totalW);
    const hWorld = u(BADGE_H);
    if (mode === 'detailed') {
      return { x: bx + u(8), y: by + u(8) };
    }
    const insetX = mode === 'simple' ? 4 : 2;
    const x =
      pxW < badgeLayout.totalW + insetX * 2
        ? bx + (bw - wWorld) / 2
        : bx + u(insetX);
    const topInset = mode === 'simple' ? 4 : 2;
    const y =
      mode === 'dot' || pxH < BADGE_H + topInset * 2
        ? by + (bh - hWorld) / 2
        : by + u(topInset);
    return { x, y };
  });
  const detailedNameOffsetPx = $derived(
    badgeEntries.length > 0 ? 8 + badgeLayout.totalW + 6 : 11,
  );
  const liveRightPx = $derived(10 + (showBerryDetailed ? 16 : 0));
  const detailedRightReservePx = $derived(
    10 + (showBerryDetailed ? 16 : 0) + (live ? 28 : 0) + (room.heart ? 6 : 0),
  );
  const detailedName = $derived.by(() => {
    let avail = pxW - detailedNameOffsetPx - detailedRightReservePx;
    if (room.heart) {
      // 给卡片正中的 ❤️ 让位，避免文字压在心上
      const beforeHeart = pxW / 2 - heartPx / 2 - detailedNameOffsetPx - 8;
      avail = Math.min(avail, beforeHeart);
    }
    return truncateToPx(short, Math.max(0, avail), 12.2 * 0.62);
  });
  const simpleName = $derived(
    truncateToPx(
      short,
      Math.max(0, pxW - 16.5 - 5 - (room.berry ? 12 : 0)),
      10.4 * 0.62,
    ),
  );

  const hasOrder = $derived(badgeEntries.length > 0);
  // simple：有段号徽章时需额外垂直空间，过矮卡片省略房间名/状态文字避免重叠
  const showSimpleText = $derived(
    !room.heart &&
      pxW >= 40 &&
      (hasOrder ? pxH >= 30 : pxH >= 16) &&
      simpleName.length > 0,
  );
  const showDotHeart = $derived(room.heart && Math.min(pxW, pxH) >= 14);
  const simpleCenterY = $derived(
    hasOrder && showSimpleText
      ? (BADGE_H + 8 + pxH) / 2
      : 0.5 * pxH,
  );

  function u(px: number): number {
    return px * unit;
  }

  function select(e: Event) {
    e.stopPropagation();
    onselect(room.name);
  }

  function hoverIn() {
    onhover?.(room.name);
  }

  function hoverOut() {
    onhover?.(null);
  }
</script>

{#if layer === 'back'}
  <!-- 底板层：画在通关路径之下 -->
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <g
    class="room-card s-{room.state} lod-{mode}"
    class:is-selected={selected}
    class:is-live={live}
    class:has-berry={room.berry}
    class:has-heart={room.heart}
    data-room={room.name}
    onclick={select}
    onmouseenter={hoverIn}
    onmouseleave={hoverOut}
  >
    <title>
      {room.name} · {stateLabel(room.state)}{badgeTitle}{badgeEntries.length === 0 && room.order !== null ? ` · 第 ${room.order + 1} 个过关` : ''}{room.attempts > 0 ? ` · 尝试 ${room.attempts} 次` : ''}{room.deaths > 0 ? ` · 死亡 ${room.deaths} 次` : ''}{room.heart ? ' · ♥ 吃心' : ''}{room.berry ? ' · 🍓 草莓' : ''}{visitCount > 0 ? ` · ${visitCount} 次到访` : ''}{checkpointCount > 0 ? ` · 检查点 ${checkpointCount} 个` : ''}{splicedVisits > 0 ? ` · 拼接 ${splicedVisits} 段成片` : ''}{room.clips.length > 0 ? ` · 片段 ${room.clips.length}` : ''}
    </title>

    {#if mode === 'detailed'}
      {@const d = 9}
      <rect class="room-rect s-{room.state}" x={bx} y={by} width={bw} height={bh} rx={u(d)} />
      {#if live}
        <rect
          class="live-ring"
          x={bx + u(1.5)}
          y={by + u(1.5)}
          width={bw - u(3)}
          height={bh - u(3)}
          rx={u(d - 1)}
        />
      {/if}
      {#if selected}
        <rect
          class="room-ring"
          x={bx - u(3.5)}
          y={by - u(3.5)}
          width={bw + u(7)}
          height={bh + u(7)}
          rx={u(d + 3)}
        />
      {/if}
    {:else if mode === 'simple'}
      <rect class="room-rect s-{room.state}" x={bx} y={by} width={bw} height={bh} rx={u(8)} />
      {#if live}
        <rect
          class="live-ring"
          x={bx + u(1.5)}
          y={by + u(1.5)}
          width={bw - u(3)}
          height={bh - u(3)}
          rx={u(7)}
        />
      {/if}
      {#if selected}
        <rect
          class="room-ring"
          x={bx - u(3.5)}
          y={by - u(3.5)}
          width={bw + u(7)}
          height={bh + u(7)}
          rx={u(11)}
        />
      {/if}
    {:else}
      <rect class="room-rect s-{room.state}" x={bx} y={by} width={bw} height={bh} rx={u(6)} />
      {#if selected}
        <rect
          class="room-ring"
          x={bx - u(3)}
          y={by - u(3)}
          width={bw + u(6)}
          height={bh + u(6)}
          rx={u(9)}
        />
      {/if}
      {#if live}
        <rect
          class="live-ring"
          x={bx + u(1.5)}
          y={by + u(1.5)}
          width={bw - u(3)}
          height={bh - u(3)}
          rx={u(6)}
        />
      {/if}
    {/if}
  </g>
{:else}
  <!-- 内容层：文字与状态徽标，画在通关路径之上（pointer-events: none，不拦截点击/拖动/hover） -->
  <g class="room-fg lod-{mode}" class:has-heart={room.heart} aria-hidden="true">
    {#if mode === 'detailed'}
      {@const nameX = bx + u(detailedNameOffsetPx)}
      <!-- 房间名 -->
      <text class="room-name" x={nameX} y={by + u(19.5)} font-size={u(12.2)}>{detailedName}</text>

      <!-- 🍓 草莓（右上角） -->
      {#if room.berry}
        <text
          class="berry-glyph"
          x={bx + bw - u(8)}
          y={by + u(16.5)}
          text-anchor="end"
          font-size={u(12.5)}>🍓</text
        >
      {/if}

      <!-- 当前实时房间 -->
      {#if live}
        <text
          class="live-chip"
          x={bx + bw - u(liveRightPx)}
          y={by + u(19.5)}
          text-anchor="end"
          font-size={u(10)}>当前</text
        >
      {/if}

      <!-- 第二行：状态点 + 状态文字 / 尝试·死亡 -->
      <circle
        class="state-dot dot-{room.state}"
        cx={bx + u(15.5)}
        cy={by + u(37.5)}
        r={u(3.1)}
        stroke-width={u(1.5)}
      />
      <text
        class="state-text s-{room.state}"
        x={bx + u(23.5)}
        y={by + u(41)}
        font-size={u(10.6)}>{stateLabel(room.state)}</text
      >
      {#if room.state !== 'unvisited'}
        <text
          class="room-meta"
          x={bx + bw - u(10)}
          y={by + u(41)}
          text-anchor="end"
          font-size={u(10.4)}>试 {room.attempts} · 亡 {room.deaths}</text
        >
      {:else}
        <text
          class="room-meta dim"
          x={bx + bw - u(10)}
          y={by + u(41)}
          text-anchor="end"
          font-size={u(10.2)}>未探索</text
        >
      {/if}
    {:else if mode === 'simple'}
      {@const cyPx = simpleCenterY}
      {#if showBerrySimple}
        <text
          class="berry-glyph simple"
          x={bx + bw - u(4.5)}
          y={by + u(12.5)}
          text-anchor="end"
          font-size={u(10.5)}>🍓</text
        >
      {/if}

      {#if !room.heart}
        <circle
          class="state-dot dot-{room.state}"
          cx={bx + u(showSimpleText ? 9.5 : pxW / 2)}
          cy={by + u(cyPx)}
          r={u(3.1)}
          stroke-width={u(1.5)}
        />
        {#if showSimpleText}
          <text
            class="room-name simple"
            x={bx + u(16.5)}
            y={by + u(cyPx + 3.6)}
            font-size={u(10.4)}>{simpleName}</text
          >
        {/if}
      {/if}
    {:else}
      {#if !showDotHeart}
        <circle
          class="state-dot dot-{room.state}"
          cx={bx + bw / 2}
          cy={by + bh / 2}
          r={Math.min(u(4), bw * 0.18, bh * 0.18)}
          stroke-width={u(1.6)}
        />
      {/if}
    {/if}

    <!-- 常显段号徽章：chain 中该房每次出现（首过青绿 / 再访琥珀），任何缩放下固定屏幕尺寸 -->
    {#if hasOrder}
      {#each badgeLayout.items as bg (bg.order)}
        <rect
          class="order-pill"
          class:pass={bg.pass}
          x={badgePos.x + u(bg.x)}
          y={badgePos.y}
          width={u(bg.w)}
          height={u(BADGE_H)}
          rx={u(4)}
        />
        <text
          class="order-text"
          class:pass={bg.pass}
          x={badgePos.x + u(bg.x + bg.w / 2)}
          y={badgePos.y + u(BADGE_H / 2 + BADGE_FONT * 0.36)}
          text-anchor="middle"
          font-size={u(BADGE_FONT)}>{bg.label}</text
        >
      {/each}
    {/if}

    <!-- ❤️ 吃心大心（画在卡片内容之上，位于卡片正中；路径终点停在 ❤️ 边缘） -->
    {#if room.heart && mode !== 'dot'}
      <path class="heart-big" d={heartD} />
    {:else if room.heart && showDotHeart}
      <path class="heart-big" d={heartD} />
    {/if}
  </g>
{/if}
