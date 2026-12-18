// 最小示例插件：证明外部插件与内建插件使用同一套 ctx 契约，可被后端热重载。
// 用法：目录变化后后端广播 plugins_changed → 前端卸载旧插件并重新 import。

export function activate(ctx) {
  // 1) 注册一条命令（前端本地命令，可在 window.__cc.call('hello.say', {name:'Celeste'}) 调用）
  ctx.commands.register(
    'hello.say',
    'Hello World 打招呼',
    '示例插件命令：返回一条问候语',
    {
      type: 'object',
      properties: {
        name: { type: 'string', description: '称呼', default: 'Celeste' },
      },
    },
    (args) => {
      const name = args && typeof args.name === 'string' && args.name ? args.name : 'Celeste';
      return {
        message: `Hello, ${name}!`,
        plugin: 'hello-world',
        version: '1.0.0',
        at: new Date().toISOString(),
      };
    },
  );

  // 2) 在工具栏右侧挂一个 DOM 小组件：显示「插件已加载」
  ctx.panels.register({
    id: 'badge',
    title: 'Hello World',
    slot: 'toolbar-right',
    mount(el, api) {
      el.replaceChildren();
      const badge = document.createElement('div');
      badge.title = '示例插件 hello-world · 点击调用 hello.say 写入控制台';
      Object.assign(badge.style, {
        display: 'inline-flex',
        alignItems: 'center',
        gap: '6px',
        height: '28px',
        padding: '0 10px',
        borderRadius: '8px',
        border: '1px solid rgba(175,169,236,0.28)',
        background: 'rgba(175,169,236,0.08)',
        color: '#cfcbff',
        fontSize: '11.5px',
        lineHeight: '1',
        fontFamily: 'inherit',
        userSelect: 'none',
        whiteSpace: 'nowrap',
      });

      const dot = document.createElement('span');
      Object.assign(dot.style, {
        width: '6px',
        height: '6px',
        borderRadius: '50%',
        background: '#afa9ec',
        flex: 'none',
      });
      const text = document.createElement('span');
      text.textContent = '插件已加载';

      badge.append(dot, text);
      badge.addEventListener('click', async () => {
        try {
          const res = await api.call('hello.say', { name: 'Console' });
          // eslint-disable-next-line no-console
          console.info('[hello-world]', res);
          text.textContent = res && res.ok ? '插件已加载 ✓' : '插件调用失败';
          setTimeout(() => {
            text.textContent = '插件已加载';
          }, 1200);
        } catch {
          /* ignore */
        }
      });

      el.append(badge);

      // 订阅状态：把当前项目标题放到 tooltip 里
      const off = ctx.on('state', (s) => {
        const title = s && s.project && s.project.title ? s.project.title : '未选择项目';
        badge.title = `hello-world 示例插件 · 当前项目：${title}`;
      });

      return () => {
        off();
        el.replaceChildren();
      };
    },
  });
}

export function deactivate() {
  // 内核会负责清理本插件注册的命令、面板与订阅；这里可按需释放自己的资源。
}
