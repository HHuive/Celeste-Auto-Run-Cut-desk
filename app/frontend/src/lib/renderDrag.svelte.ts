// 渲染顺序拖拽共享状态（Svelte 5 runes）。
// Sidebar 的候选/已入片段与 OrderStrip 的渲染顺序格共用；因为 dragover 期间无法读取
// dataTransfer 内容，必须用共享状态判断拖动来源与 clip id。

export type RenderDragSource = 'strip' | 'candidate';

export interface RenderDragState {
  clipId: string | null;
  source: RenderDragSource | null;
}

export const renderDrag = $state<RenderDragState>({
  clipId: null,
  source: null,
});

export function setRenderDrag(clipId: string, source: RenderDragSource): void {
  renderDrag.clipId = clipId;
  renderDrag.source = source;
}

export function clearRenderDrag(): void {
  if (renderDrag.clipId === null && renderDrag.source === null) return;
  renderDrag.clipId = null;
  renderDrag.source = null;
}
