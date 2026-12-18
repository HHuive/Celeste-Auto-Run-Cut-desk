import type { PluginContext } from '../../lib/plugins';
import { uiActions } from '../../lib/bridge';

// 内建插件：片段播放器命令（播放/暂停、逐帧）。
export const manifest = {
  id: 'builtin.player',
  name: '片段播放器',
  version: '1.0.0',
  description: '每房片段播放与逐帧步进命令',
};

export function activate(ctx: PluginContext): void {
  ctx.commands.register(
    'ui.player.toggle',
    '播放/暂停片段',
    '切换当前选中房间片段的播放状态（空格）',
    { type: 'object', properties: {} },
    () => {
      if (!ctx.getState().selection.room) return { ok: false, error: '未选中房间' };
      uiActions.togglePlayer?.();
      return { ok: true };
    },
  );

  ctx.commands.register(
    'ui.player.step',
    '逐帧步进',
    '按 1/60 秒逐帧前后移动（dir: 1 向前，-1 向后）',
    { type: 'object', properties: { dir: { type: 'number', default: 1 } } },
    (args) => {
      if (!ctx.getState().selection.room) return { ok: false, error: '未选中房间' };
      const dir = args.dir === -1 ? -1 : 1;
      uiActions.stepPlayer?.(dir);
      return { ok: true, dir };
    },
  );
}
