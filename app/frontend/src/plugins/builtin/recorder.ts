import type { PluginContext } from '../../lib/plugins';

// 内建插件：录制开关相关命令（与外部插件同构，使用 ctx.commands / ctx.api.call）。
export const manifest = {
  id: 'builtin.recorder',
  name: '录制开关',
  version: '1.0.0',
  description: '录制启停命令与快捷键入口',
};

export function activate(ctx: PluginContext): void {
  ctx.commands.register(
    'ui.recorder.toggle',
    '切换录制开关',
    '待机时开始录制（就绪），就绪/录制中时停止录制',
    { type: 'object', properties: {} },
    async () => {
      const s = ctx.getState();
      const phase = s.recorder.state;
      const name = phase === 'idle' || phase === 'error' ? 'recorder.arm' : 'recorder.disarm';
      return ctx.api.call(name, {});
    },
  );

  ctx.commands.register(
    'ui.recorder.arm',
    '开始录制',
    '调用 recorder.arm 进入就绪状态',
    { type: 'object', properties: {} },
    () => ctx.api.call('recorder.arm', {}),
  );

  ctx.commands.register(
    'ui.recorder.disarm',
    '停止录制',
    '调用 recorder.disarm 停止并回到待机',
    { type: 'object', properties: {} },
    () => ctx.api.call('recorder.disarm', {}),
  );
}
