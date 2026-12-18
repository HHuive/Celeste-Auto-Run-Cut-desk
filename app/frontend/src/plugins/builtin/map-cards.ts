import type { PluginContext } from '../../lib/plugins';
import { uiActions } from '../../lib/bridge';

// 内建插件：地图画布视图命令（适配整图 / 缩放 / 取消选中）。
export const manifest = {
  id: 'builtin.map-cards',
  name: '地图卡片与连线',
  version: '1.0.0',
  description: '房间卡片布局、过关连线与视图控制命令',
};

export function activate(ctx: PluginContext): void {
  ctx.commands.register(
    'ui.view.fit',
    '适配整图',
    '重置缩放与平移，让整张地图适配画布',
    { type: 'object', properties: {} },
    () => {
      uiActions.fitView?.();
      return { ok: true };
    },
  );

  ctx.commands.register(
    'ui.view.zoom',
    '缩放画布',
    '按系数缩放画布（>1 放大，<1 缩小）',
    { type: 'object', properties: { factor: { type: 'number', default: 1.25 } } },
    (args) => {
      const f = typeof args.factor === 'number' && args.factor > 0 ? args.factor : 1.25;
      uiActions.zoomBy?.(f);
      return { ok: true, factor: f };
    },
  );

  ctx.commands.register(
    'ui.rooms.deselect',
    '取消选中房间',
    '关闭右侧房间详情（等同 Esc）',
    { type: 'object', properties: {} },
    () => ctx.api.call('rooms.deselect', {}),
  );
}
