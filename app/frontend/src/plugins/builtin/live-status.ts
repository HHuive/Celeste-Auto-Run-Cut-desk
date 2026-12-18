import type { PanelApi, PluginContext } from '../../lib/plugins';

// 内建插件：侧栏底部「实时判定」面板（DOM 挂载，与外部插件同构）。
export const manifest = {
  id: 'builtin.live-status',
  name: '实时判定',
  version: '1.0.0',
  description: '当前房间 / 尝试 / 死亡 / 录制状态实时摘要',
};

const PHASE_TEXT: Record<string, string> = {
  idle: '待机',
  armed: '就绪',
  recording: '录制中',
  error: '错误',
};

function mk<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className: string,
  text?: string,
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function mountLive(el: HTMLElement, api: PanelApi): () => void {
  el.replaceChildren();
  const root = mk('section', 'cc-live');

  const head = mk('div', 'cc-live-head');
  head.append(mk('span', 'cc-live-dot'), mk('span', 'cc-live-title', '实时判定'));
  const phase = mk('span', 'cc-live-phase', '待机');
  head.append(phase);

  const grid = mk('div', 'cc-live-grid');
  const roomVal = mk('span', 'cc-live-val', '—');
  const attemptVal = mk('span', 'cc-live-val mono', '0');
  const deathsVal = mk('span', 'cc-live-val mono', '0');

  const cells: Array<[string, HTMLElement]> = [
    ['当前房间', roomVal],
    ['当前尝试', attemptVal],
    ['累计死亡', deathsVal],
  ];
  for (const [label, val] of cells) {
    const cell = mk('div', 'cc-live-cell');
    cell.append(mk('span', 'cc-live-label', label), val);
    grid.append(cell);
  }

  root.append(head, grid);
  el.append(root);

  const render = () => {
    const s = api.getState();
    const phaseKey = s.recorder.state || 'idle';
    phase.textContent = PHASE_TEXT[phaseKey] ?? phaseKey;
    phase.dataset.phase = phaseKey;
    const g = s.game;
    if (g.in_hub) {
      roomVal.textContent = '大厅（不录制）';
      roomVal.title = '大厅（不录制）';
    } else if (g.in_map && g.room) {
      const short = g.room.includes('/') ? g.room.slice(g.room.lastIndexOf('/') + 1) : g.room;
      roomVal.textContent = short;
      roomVal.title = g.room;
    } else {
      roomVal.textContent = '未在地图中';
      roomVal.title = '';
    }
    attemptVal.textContent = String(g.attempt ?? 0);
    deathsVal.textContent = String(g.deaths ?? 0);
    root.classList.toggle('is-recording', phaseKey === 'recording');
    root.classList.toggle('is-error', phaseKey === 'error');
  };

  render();
  const off = api.on('state', render);
  return () => {
    off();
    el.replaceChildren();
  };
}

export function activate(ctx: PluginContext): void {
  ctx.panels.register({
    id: 'live',
    title: '实时判定',
    slot: 'sidebar-bottom',
    mount: mountLive,
  });
}
