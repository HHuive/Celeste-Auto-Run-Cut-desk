// 控制台全局响应式状态仓库（Svelte 5 runes，.svelte.ts）。
// 职责：连接后端 / WS、归一化状态树、派生事件流、命令调用（真实 / mock）、插件内核宿主。

import { apiCall, connectWs, fetchState } from './api';
import type { WsHandle } from './api';
import {
  createEmptyState,
  normalizeState,
  type CallResult,
  type ExportState,
  type StateTree,
} from './types';
import { createMockState, mockCommand } from './mockState';
import { clamp, warningText } from './format';
import {
  emitToPlugins,
  getAllCommands,
  getPluginReports,
  invokeCommand,
  loadBuiltins,
  reloadExternalPlugins,
  setKernelHost,
} from './plugins';
import { uiActions } from './bridge';

export type EventLevel = 'info' | 'ok' | 'warn' | 'error' | 'live' | 'muted';

export interface LogEvent {
  id: number;
  ts: number;
  level: EventLevel;
  title: string;
  detail?: string;
}

export interface ToastState {
  id: number;
  level: 'error' | 'info' | 'success';
  text: string;
}

interface DerivedEvent {
  level: EventLevel;
  title: string;
  detail?: string;
}

const MAX_EVENTS = 140;

function phaseTitle(state: string): string {
  switch (state) {
    case 'idle':
      return '待机';
    case 'armed':
      return '就绪';
    case 'recording':
      return '录制中';
    case 'error':
      return '错误';
    default:
      return state || '未知';
  }
}

export function recorderPhaseLabel(state: string): string {
  return phaseTitle(state);
}

function deriveEvents(prev: StateTree, next: StateTree): DerivedEvent[] {
  const out: DerivedEvent[] = [];

  // 录制状态机
  if (prev.recorder.state !== next.recorder.state) {
    const p = prev.recorder.state;
    const n = next.recorder.state;
    if (n === 'armed') {
      out.push(
        p === 'recording'
          ? { level: 'info', title: '停止录制 · 回到就绪', detail: '下次进入非大厅地图将自动开录' }
          : { level: 'info', title: '录制就绪', detail: '进入非大厅地图后自动开始录制' },
      );
    } else if (n === 'recording') {
      const cur = next.recorder.current;
      out.push({
        level: 'live',
        title: '开始录制',
        detail: cur ? `${cur.title || cur.map_key} · 场次 ${cur.session_id}` : undefined,
      });
    } else if (n === 'idle') {
      out.push({ level: 'info', title: '已停止录制 · 待机' });
    } else if (n === 'error') {
      out.push({
        level: 'error',
        title: '录制出错',
        detail: next.recorder.obs.error || '请检查 OBS 连接与录制配置',
      });
    }
  }

  if (prev.recorder.celeste.running !== next.recorder.celeste.running) {
    out.push({
      level: next.recorder.celeste.running ? 'info' : 'muted',
      title: next.recorder.celeste.running ? 'Celeste 已启动' : 'Celeste 已退出',
    });
  }

  // 实时判定
  const pg = prev.game;
  const ng = next.game;
  if (pg.room !== ng.room) {
    if (ng.in_hub && ng.room) {
      out.push({ level: 'info', title: '进入大厅', detail: ng.room });
    } else if (ng.in_map && ng.room) {
      out.push({ level: 'live', title: '进入房间', detail: ng.room });
    }
  }
  if (pg.room === ng.room && ng.attempt > pg.attempt && ng.attempt > 0) {
    out.push({
      level: 'info',
      title: `第 ${ng.attempt} 次尝试`,
      detail: ng.room ?? undefined,
    });
  }
  if (ng.deaths > pg.deaths) {
    out.push({
      level: 'warn',
      title: `死亡 · 第 ${ng.deaths} 次`,
      detail: ng.room ?? undefined,
    });
  }

  // 项目 / 警告
  if (prev.project.map_key !== next.project.map_key) {
    out.push({
      level: 'info',
      title: '切换项目',
      detail: `${next.project.title ?? next.project.map_key ?? '未选择'} · ${next.project.rooms.length} 房间`,
    });
  }
  if (next.project.warnings.length > prev.project.warnings.length) {
    const latest = next.project.warnings[next.project.warnings.length - 1];
    out.push({
      level: 'warn',
      title: '新的 cutlist 警告',
      detail: warningText(latest),
    });
  }

  // 导出
  if (prev.export.status !== next.export.status) {
    const es = next.export.status;
    if (es === 'running') {
      out.push({ level: 'info', title: '开始生成成片', detail: next.export.message || undefined });
    } else if (es === 'done') {
      out.push({ level: 'ok', title: '成片已生成', detail: next.export.output ?? undefined });
    } else if (es === 'error') {
      out.push({
        level: 'error',
        title: '成片生成失败',
        detail: next.export.error || next.export.message || undefined,
      });
    }
  }

  // 场次列表变化
  const prevSessions = new Map(prev.session_list.map((s) => [s.id, s]));
  for (const s of next.session_list) {
    const p = prevSessions.get(s.id);
    if (!p) {
      if (s.status === 'recording') {
        out.push({ level: 'live', title: '新场次开始录制', detail: `${s.title || s.map_key} · ${s.id}` });
      } else if (s.status === 'crashed') {
        out.push({ level: 'error', title: '场次异常中断（崩溃）', detail: s.id });
      }
    } else if (p.status !== s.status) {
      if (s.status === 'crashed') {
        out.push({ level: 'error', title: '场次异常中断（崩溃）', detail: s.id });
      } else if (s.status === 'error') {
        out.push({ level: 'error', title: '场次录制出错', detail: s.id });
      } else if (s.status === 'stopped') {
        out.push({ level: 'ok', title: '场次已停止', detail: `${s.title || s.map_key} · ${s.id}` });
      }
      if (!p.complete && s.complete) {
        out.push({ level: 'ok', title: '地图完成（吃心）', detail: s.title || s.map_key });
      }
    }
  }

  return out;
}

class ConsoleStore {
  state = $state<StateTree>(createEmptyState());
  /** WebSocket 是否在线（mock 模式下恒为在线语义） */
  connected = $state(false);
  mock = $state(false);
  /** 是否已拿到过至少一份状态树 */
  loaded = $state(false);
  /** 首次拉取状态失败的错误 */
  bootError = $state<string | null>(null);
  /** 正在执行中的命令计数（用于按钮 loading/disabled） */
  pending = $state<Record<string, number>>({});
  events = $state<LogEvent[]>([]);
  toast = $state<ToastState | null>(null);
  exportOpen = $state(false);
  /** 最近一次状态树同步的本地时间（用于录制计时插值） */
  stateSyncedAt = 0;

  private started = false;
  private ws: WsHandle | null = null;
  private wsEverOpened = false;
  private offlineLogged = false;
  private eventSeq = 0;
  private toastSeq = 0;
  private toastTimer: ReturnType<typeof setTimeout> | null = null;
  private mockExportTimer: ReturnType<typeof setInterval> | null = null;

  /** 是否应展示离线提示条（首次连接尝试前不闪烁）。 */
  get showOffline(): boolean {
    if (this.mock) return false;
    if (this.connected) return false;
    return this.wsEverOpened || this.bootError !== null;
  }

  async init(): Promise<void> {
    if (this.started) return;
    this.started = true;

    const params = new URLSearchParams(location.search);
    const mockFlag = params.get('mock') === '1' || params.get('mock') === 'true';

    setKernelHost({
      getState: () => this.state,
      call: (name, args) =>
        this.call(name, (args ?? {}) as Record<string, unknown>, { silent: true }),
      log: (level, message, detail) => {
        this.pushEvent(level === 'warn' ? 'warn' : level === 'error' ? 'error' : 'info', message, detail);
      },
    });
    uiActions.openExport = () => {
      this.exportOpen = true;
    };

    await loadBuiltins();

    if (mockFlag) {
      this.mock = true;
      this.connected = true;
      this.loaded = true;
      this.state = normalizeState(createMockState());
      this.stateSyncedAt = Date.now();
      this.pushEvent('info', '演示模式（mock）', '未连接后端，全部数据来自本地模拟；可用 ?mock=1 复现');
      emitToPlugins('state', this.state);
      this.exposeDebug();
      // 若同源仍提供 /api/plugins（例如 dev 服务器带后端），mock 模式也加载外部插件；失败静默为空。
      void reloadExternalPlugins();
      return;
    }

    this.setupWs();
    await this.refreshState();
    this.exposeDebug();
    // 即使 WS 暂时没连上，也先拉取一次插件清单
    void reloadExternalPlugins();
  }

  private setupWs(): void {
    if (this.ws) return;
    this.ws = connectWs({
      onMessage: (msg) => this.onWsMessage(msg),
      onOpen: () => {
        this.wsEverOpened = true;
        const was = this.connected;
        this.connected = true;
        this.bootError = null;
        if (!was && this.offlineLogged) {
          this.offlineLogged = false;
          this.pushEvent('ok', '已重新连接后端');
        }
        void this.afterOnline();
      },
      onClose: () => {
        const was = this.connected;
        this.connected = false;
        if ((was || this.wsEverOpened) && !this.offlineLogged) {
          this.offlineLogged = true;
          this.pushEvent('warn', '与后端的实时连接已断开', '正在自动重连，界面保留最后一次状态');
        }
      },
    });
  }

  private async afterOnline(): Promise<void> {
    await this.refreshState();
    void reloadExternalPlugins();
  }

  private onWsMessage(msg: unknown): void {
    if (!msg || typeof msg !== 'object') return;
    const m = msg as { type?: string; state?: unknown };
    if (m.type === 'state' && m.state) {
      this.applyState(normalizeState(m.state));
    } else if (m.type === 'plugins_changed') {
      this.pushEvent('info', '插件目录已变化', '正在卸载旧插件并重新加载…');
      void reloadExternalPlugins();
    } else if (m.type === 'event' && typeof (m as { event?: unknown }).event === 'string') {
      const ev = (m as { event?: string; detail?: unknown }).detail;
      this.pushEvent('info', String((m as { event?: string }).event), ev ? String(ev) : undefined);
    }
  }

  async refreshState(): Promise<boolean> {
    if (this.mock) return true;
    const res = await fetchState();
    if (res.ok && res.state) {
      this.bootError = null;
      this.applyState(normalizeState(res.state));
      return true;
    }
    this.bootError = res.error ?? '无法连接后端';
    if (!this.loaded) {
      // 保留空状态，由空态占位显示
    }
    return false;
  }

  /** 手动重试：刷新状态；WS 断线由内置退避重连自动恢复。 */
  async retry(): Promise<void> {
    if (this.mock) return;
    const ok = await this.refreshState();
    if (ok && !this.connected) {
      // 若 WS 尚未打开则确保连接循环在跑
      this.setupWs();
    }
    if (!ok) this.showToast('error', '仍然无法连接后端，请确认控制台服务已启动');
  }

  applyState(next: StateTree, quiet = false): void {
    const prev = this.state;
    const hadState = this.loaded;
    const events = hadState && !quiet ? deriveEvents(prev, next) : [];
    this.state = next;
    this.stateSyncedAt = Date.now();
    if (!hadState) {
      this.loaded = true;
      this.bootError = null;
      if (next.project.title || next.project.map_key) {
        this.pushEvent(
          'ok',
          `已载入项目 · ${next.project.title ?? next.project.map_key}`,
          `${next.project.rooms.length} 房间 · ${next.session_list.length} 场次`,
        );
      }
    }
    for (const ev of events) this.pushEvent(ev.level, ev.title, ev.detail);
    emitToPlugins('state', this.state);
    for (const ev of events) emitToPlugins('event', ev);
  }

  pushEvent(level: EventLevel, title: string, detail?: string): void {
    const ev: LogEvent = { id: ++this.eventSeq, ts: Date.now(), level, title, detail };
    this.events.push(ev);
    if (this.events.length > MAX_EVENTS) {
      this.events.splice(0, this.events.length - MAX_EVENTS);
    }
  }

  showToast(level: 'error' | 'info' | 'success', text: string): void {
    const id = ++this.toastSeq;
    this.toast = { id, level, text };
    if (this.toastTimer) clearTimeout(this.toastTimer);
    this.toastTimer = setTimeout(() => {
      if (this.toast && this.toast.id === id) this.toast = null;
    }, 4200);
  }

  isPending(name: string): boolean {
    return (this.pending[name] ?? 0) > 0;
  }

  isAnyPending(...names: string[]): boolean {
    return names.some((n) => (this.pending[n] ?? 0) > 0);
  }

  async call<T = unknown>(
    name: string,
    args: Record<string, unknown> = {},
    opts: { silent?: boolean } = {},
  ): Promise<CallResult<T>> {
    this.pending[name] = (this.pending[name] ?? 0) + 1;
    let res: CallResult<T>;
    try {
      res = this.mock ? await this.mockCall<T>(name, args) : await apiCall<T>(name, args);
    } catch (err) {
      res = { ok: false, error: err instanceof Error ? err.message : String(err) };
    } finally {
      const left = (this.pending[name] ?? 1) - 1;
      if (left <= 0) delete this.pending[name];
      else this.pending[name] = left;
    }

    if (res.ok) {
      this.patchSelectionAfterCall(name, args);
      // WS 偶发断线时，关键命令成功后用 HTTP 主动拉一次状态，保证界面仍然前进
      if (
        !this.mock &&
        (name === 'project.select' ||
          name === 'project.delete' ||
          name === 'session.open' ||
          name === 'system.refresh' ||
          name === 'session.analyze' ||
          name === 'session.recover' ||
          name === 'rooms.delete' ||
          name === 'render.set_order' ||
          name === 'render.reset' ||
          name === 'recorder.arm' ||
          name === 'recorder.disarm' ||
          name === 'settings.set' ||
          name === 'session.merge' ||
          name === 'session.unmerge')
      ) {
        void this.refreshState();
      }
    } else if (!opts.silent) {
      const msg = res.error || `${name} 调用失败`;
      this.pushEvent('error', `命令失败 · ${name}`, msg);
      this.showToast('error', msg);
    }
    return res;
  }

  /** 乐观更新选中态：即使 WS 暂时断线，点卡片也能立即看到反馈；WS 状态随后覆盖校准。 */
  private patchSelectionAfterCall(name: string, args: Record<string, unknown>): void {
    if (name === 'rooms.select' && typeof args.room === 'string') {
      const roomName = args.room;
      const clipId = typeof args.clip === 'string' ? args.clip : '';
      const room = this.state.project.rooms.find((r) => r.name === roomName);
      if (!room) return;
      if (!clipId && this.state.selection.room === roomName) return;
      const clip = clipId ? room.clips.find((c) => c.id === clipId) : undefined;
      const url = clipId ? (clip?.url ?? room.clip_url) : room.clip_url;
      if (this.state.selection.room === roomName && this.state.player.url === url) return;
      this.state.selection = { room: roomName };
      this.state.player = {
        room: roomName,
        url,
        playing: false,
        duration: clip ? Math.max(0, clip.end - clip.start) : 0,
        time: 0,
      };
      emitToPlugins('state', this.state);
    } else if (name === 'rooms.deselect') {
      if (this.state.selection.room === null && this.state.player.url === null) return;
      this.state.selection = { room: null };
      this.state.player = { room: null, url: null, playing: false, duration: 0, time: 0 };
      emitToPlugins('state', this.state);
    }
  }

  // ---- mock 模式命令实现 ----

  private async mockCall<T>(name: string, args: Record<string, unknown>): Promise<CallResult<T>> {
    if (name === 'export.film') {
      this.startMockExport(args);
      return { ok: true, result: { started: true } as T };
    }
    if (name === 'plugin.reload') {
      return { ok: true, result: {} as T };
    }
    const res = mockCommand(this.state, name, args);
    if (res.state) this.applyState(res.state);
    return { ok: res.ok, result: res.result as T, error: res.error };
  }

  private startMockExport(args: Record<string, unknown>): void {
    if (this.mockExportTimer) {
      clearInterval(this.mockExportTimer);
      this.mockExportTimer = null;
    }
    const fade = typeof args.fade_frames === 'number' ? Math.max(0, Math.round(args.fade_frames)) : 0;
    const hold = typeof args.retry_hold === 'number' ? Math.max(0, args.retry_hold) : 1.0;
    const holdNote = hold > 0 ? ` · 重试延长 ${hold.toFixed(1)}s` : '';
    const key = this.state.project.map_key ?? 'map';
    const output = `videos\\${key}\\film.mp4`;
    let progress = 0;
    this.setExportState({
      status: 'running',
      progress: 0,
      message:
        (fade > 0 ? `准备导出（淡入淡出 ${fade} 帧` : '准备导出（硬切') + `${holdNote}）…`,
      output: null,
      error: null,
    });
    this.mockExportTimer = setInterval(() => {
      progress = clamp(progress + 4 + Math.random() * 6, 0, 100);
      if (progress >= 100) {
        if (this.mockExportTimer) clearInterval(this.mockExportTimer);
        this.mockExportTimer = null;
        this.setExportState({
          status: 'done',
          progress: 100,
          message: '导出完成',
          output,
          error: null,
        });
        return;
      }
      const message =
        progress < 30
          ? '分析场次事件与 cutlist…'
          : progress < 70
            ? `剪辑房间片段 ${Math.round(progress * 0.3)} / ${Math.max(1, this.state.project.chain.length)}…`
            : progress < 92
              ? `拼接成片${fade > 0 ? `（淡入淡出 ${fade} 帧）` : '（硬切）'}…`
              : '封装 MP4 与音轨…';
      this.setExportState({
        status: 'running',
        progress: Math.round(progress),
        message,
        output: null,
        error: null,
      });
    }, 180);
  }

  private setExportState(next: ExportState): void {
    const prev = this.state.export;
    this.state.export = next;
    this.stateSyncedAt = Date.now();
    if (prev.status !== next.status) {
      if (next.status === 'running') {
        this.pushEvent('info', '开始生成成片', next.message);
      } else if (next.status === 'done') {
        this.pushEvent('ok', '成片已生成', next.output ?? undefined);
      } else if (next.status === 'error') {
        this.pushEvent('error', '成片生成失败', next.error ?? next.message);
      }
    }
    emitToPlugins('state', this.state);
  }

  // ---- 调试入口 ----

  private exposeDebug(): void {
    window.__cc = {
      call: (name, args = {}) => invokeCommand(name, args),
      getState: () => this.state,
      plugins: () => getPluginReports(),
      commands: () =>
        getAllCommands().map((c) => ({
          name: c.name,
          title: c.title,
          description: c.description,
          inputSchema: c.inputSchema,
          pluginId: c.pluginId,
        })),
      mock: this.mock,
    };
  }
}

export const store = new ConsoleStore();
