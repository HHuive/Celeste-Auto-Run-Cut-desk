// 顺序条 → 地图进度线的高亮联动（Svelte 5 runes 共享状态）。
// source = 'strip' 时按 order（成片片段序号）/ room 高亮对应 Visit；清空后回落到选中房间逻辑。

export interface VisitFocusState {
  order: number | null;
  room: string | null;
  source: 'strip' | null;
}

export const visitFocus = $state<VisitFocusState>({
  order: null,
  room: null,
  source: null,
});

export function setStripFocus(order: number | null, room: string | null): void {
  visitFocus.order = order;
  visitFocus.room = room;
  visitFocus.source = 'strip';
}

export function clearStripFocus(): void {
  if (visitFocus.source === null && visitFocus.order === null && visitFocus.room === null) return;
  visitFocus.order = null;
  visitFocus.room = null;
  visitFocus.source = null;
}
