// 插件内核（M1）：命令注册表 / 面板挂载点 / 事件订阅 / 状态读取 / 热重载。
// 内建插件（src/plugins/builtin/*）与外部插件（/plugins/<id>/index.js）走同一套 ctx 契约。

import { fetchPlugins } from './api';
import type { CallResult, PluginInfo, StateTree } from './types';
import { createEmptyState } from './types';
import { builtinPlugins } from '../plugins/builtin';
import type { BuiltinPluginDef } from '../plugins/builtin';

export type PluginSlot = 'toolbar-right' | 'sidebar-bottom' | 'overlay';
export type PluginEventName = 'state' | 'event';

export interface PanelApi {
  call<T = unknown>(name: string, args?: unknown): Promise<CallResult<T>>;
  getState(): StateTree;
  on(event: PluginEventName, cb: (payload: unknown) => void): () => void;
}

export interface PanelDefinition {
  id: string;
  title?: string;
  slot?: PluginSlot;
  mount: (el: HTMLElement, api: PanelApi) => void | (() => void);
}

export interface PluginContext {
  commands: {
    register(
      name: string,
      title: string,
      description: string,
      inputSchema: unknown,
      handler: (args: Record<string, unknown>) => unknown,
    ): () => void;
  };
  panels: {
    register(panel: PanelDefinition): () => void;
  };
  on(event: PluginEventName, cb: (payload: unknown) => void): () => void;
  getState(): StateTree;
  api: {
    call<T = unknown>(name: string, args?: unknown): Promise<CallResult<T>>;
  };
}

export interface PluginModule {
  activate(ctx: PluginContext): void | Promise<void>;
  deactivate?(ctx: PluginContext): void | Promise<void>;
}

export interface PluginManifest {
  id: string;
  name: string;
  version?: string;
  description?: string;
  entry?: string;
}

export interface RegisteredCommand {
  name: string;
  title: string;
  description: string;
  inputSchema: unknown;
  handler: (args: Record<string, unknown>) => unknown;
  pluginId: string;
}

export interface RegisteredPanel {
  key: string;
  id: string;
  title: string;
  slot: PluginSlot;
  mount: (el: HTMLElement, api: PanelApi) => void | (() => void);
  api: PanelApi;
  pluginId: string;
  source: 'builtin' | 'external';
}

export interface PluginReport {
  pluginId: string;
  id: string;
  name: string;
  version: string;
  description?: string;
  source: 'builtin' | 'external';
  status: 'loaded' | 'error';
  error: string | null;
  commands: string[];
  panels: number;
}

export interface KernelHost {
  getState(): StateTree;
  call<T = unknown>(name: string, args?: unknown): Promise<CallResult<T>>;
  log(level: 'info' | 'warn' | 'error', message: string, detail?: string): void;
}

interface Subscription {
  event: PluginEventName;
  cb: (payload: unknown) => void;
  pluginId: string;
}

interface PluginInstance {
  pluginId: string;
  manifest: PluginManifest;
  source: 'builtin' | 'external';
  module: PluginModule;
  ctx: PluginContext;
  disposers: Array<() => void>;
  status: 'loaded' | 'error';
  error: string | null;
}

const commands = new Map<string, RegisteredCommand>();
const panels = new Map<string, RegisteredPanel>();
const subscriptions = new Set<Subscription>();
const instances = new Map<string, PluginInstance>();
const changeListeners = new Set<() => void>();

let host: KernelHost | null = null;
let builtinsLoaded = false;
let externalLoading: Promise<void> | null = null;
let revision = 0;

function notify(): void {
  revision++;
  for (const cb of [...changeListeners]) {
    try {
      cb();
    } catch {
      /* ignore listener errors */
    }
  }
}

function log(level: 'info' | 'warn' | 'error', message: string, detail?: string): void {
  host?.log(level, message, detail);
}

function emptyState(): StateTree {
  return host?.getState() ?? createEmptyState();
}

/** 调用本机已注册命令（插件命令）或转发到后端/模拟层。 */
export async function invokeCommand<T = unknown>(
  name: string,
  args: Record<string, unknown> = {},
): Promise<CallResult<T>> {
  const local = commands.get(name);
  if (local) {
    try {
      const result = (await local.handler(args ?? {})) as T;
      return { ok: true, result };
    } catch (err) {
      return { ok: false, error: err instanceof Error ? err.message : String(err) };
    }
  }
  if (!host) return { ok: false, error: '内核尚未初始化，无法调用后端命令' };
  return host.call<T>(name, args);
}

function createContext(inst: PluginInstance): { ctx: PluginContext; api: PanelApi } {
  const pluginId = inst.pluginId;
  const addSubscription = (event: PluginEventName, cb: (payload: unknown) => void): (() => void) => {
    const sub: Subscription = { event, cb, pluginId };
    subscriptions.add(sub);
    return () => {
      subscriptions.delete(sub);
    };
  };

  const api: PanelApi = {
    call: (name, args) => invokeCommand(name, args as Record<string, unknown>),
    getState: emptyState,
    on: (event, cb) => addSubscription(event, cb),
  };

  const ctx: PluginContext = {
    commands: {
      register(name, title, description, inputSchema, handler) {
        if (!name || typeof handler !== 'function') {
          throw new Error('commands.register 需要 name 与 handler');
        }
        const cmd: RegisteredCommand = {
          name,
          title: title || name,
          description: description || '',
          inputSchema: inputSchema ?? { type: 'object', properties: {} },
          handler,
          pluginId,
        };
        commands.set(name, cmd);
        const dispose = () => {
          if (commands.get(name) === cmd) commands.delete(name);
        };
        inst.disposers.push(dispose);
        notify();
        return dispose;
      },
    },
    panels: {
      register(panel) {
        if (!panel || !panel.id || typeof panel.mount !== 'function') {
          throw new Error('panels.register 需要 id 与 mount');
        }
        const slot: PluginSlot =
          panel.slot === 'sidebar-bottom' || panel.slot === 'overlay' ? panel.slot : 'toolbar-right';
        const key = `${pluginId}::${panel.id}::${revision}`;
        const reg: RegisteredPanel = {
          key,
          id: `${pluginId}.${panel.id}`,
          title: panel.title || panel.id,
          slot,
          mount: panel.mount,
          api,
          pluginId,
          source: inst.source,
        };
        panels.set(key, reg);
        const dispose = () => {
          panels.delete(key);
        };
        inst.disposers.push(dispose);
        notify();
        return dispose;
      },
    },
    on: addSubscription,
    getState: emptyState,
    api: { call: (name, args) => invokeCommand(name, args as Record<string, unknown>) },
  };

  // 插件卸载时的兜底清理（deactivate 之后调用）
  inst.disposers.push(() => {
    for (const sub of [...subscriptions]) {
      if (sub.pluginId === pluginId) subscriptions.delete(sub);
    }
    for (const [key, panel] of [...panels]) {
      if (panel.pluginId === pluginId) panels.delete(key);
    }
    for (const [name, cmd] of [...commands]) {
      if (cmd.pluginId === pluginId) commands.delete(name);
    }
  });

  return { ctx, api };
}

async function loadOne(
  manifest: PluginManifest,
  module: PluginModule,
  source: 'builtin' | 'external',
): Promise<PluginInstance | null> {
  const pluginId = manifest.id;
  const inst: PluginInstance = {
    pluginId,
    manifest,
    source,
    module,
    ctx: null as unknown as PluginContext,
    disposers: [],
    status: 'loaded',
    error: null,
  };
  const { ctx } = createContext(inst);
  inst.ctx = ctx;
  try {
    await module.activate(ctx);
    instances.set(pluginId, inst);
    return inst;
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    // 失败的插件清掉它半途注册的内容，但保留错误报告
    for (const d of inst.disposers.splice(0).reverse()) {
      try {
        d();
      } catch {
        /* ignore */
      }
    }
    for (const sub of [...subscriptions]) {
      if (sub.pluginId === pluginId) subscriptions.delete(sub);
    }
    instances.set(pluginId, { ...inst, ctx, status: 'error', error: msg, disposers: [] });
    log('error', `插件 ${manifest.name || pluginId} 激活失败`, msg);
    return null;
  } finally {
    notify();
  }
}

/** 加载内建插件（只加载一次；走与外部插件完全相同的 ctx）。 */
export async function loadBuiltins(): Promise<void> {
  if (builtinsLoaded) return;
  builtinsLoaded = true;
  for (const def of builtinPlugins as BuiltinPluginDef[]) {
    await loadOne(def.manifest, def.module, 'builtin');
  }
}

function unloadExternal(): void {
  for (const [pluginId, inst] of [...instances]) {
    if (inst.source !== 'external') continue;
    try {
      void inst.module.deactivate?.(inst.ctx);
    } catch (err) {
      log('warn', `插件 ${inst.manifest.name || pluginId} 卸载异常`, String(err));
    }
    for (const d of inst.disposers.splice(0).reverse()) {
      try {
        d();
      } catch {
        /* ignore */
      }
    }
    for (const sub of [...subscriptions]) {
      if (sub.pluginId === pluginId) subscriptions.delete(sub);
    }
    for (const [key, panel] of [...panels]) {
      if (panel.pluginId === pluginId) panels.delete(key);
    }
    for (const [name, cmd] of [...commands]) {
      if (cmd.pluginId === pluginId) commands.delete(name);
    }
    instances.delete(pluginId);
  }
}

async function loadExternalFromList(list: PluginInfo[]): Promise<void> {
  for (const info of list) {
    if (info.enabled === false) continue;
    const id = info.id;
    const entry = info.entry || 'index.js';
    const manifest: PluginManifest = {
      id,
      name: info.name || id,
      version: info.version || '',
      description: typeof info.description === 'string' ? info.description : undefined,
      entry,
    };
    const url = `/plugins/${encodeURIComponent(id)}/${entry}?v=${Date.now()}`;
    try {
      const mod = (await import(/* @vite-ignore */ url)) as {
        activate?: PluginModule['activate'];
        deactivate?: PluginModule['deactivate'];
        default?: PluginModule;
      };
      const module: PluginModule | null =
        typeof mod.activate === 'function'
          ? { activate: mod.activate, deactivate: mod.deactivate }
          : mod.default && typeof mod.default.activate === 'function'
            ? mod.default
            : null;
      if (!module) throw new Error('模块未导出 activate(ctx)');
      const inst = await loadOne(manifest, module, 'external');
      if (inst) {
        log('info', `插件已加载 · ${manifest.name}`, manifest.version ? `v${manifest.version}` : undefined);
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      const failed: PluginInstance = {
        pluginId: id,
        manifest,
        source: 'external',
        module: { activate() {} },
        ctx: null as unknown as PluginContext,
        disposers: [],
        status: 'error',
        error: msg,
      };
      instances.set(id, failed);
      log('error', `插件 ${manifest.name} 加载失败`, msg);
      notify();
    }
  }
}

/** 重新加载全部外部插件（WS plugins_changed / 手动刷新时调用）；并发调用串行化。 */
export function reloadExternalPlugins(list?: PluginInfo[]): Promise<void> {
  const prev = externalLoading;
  const run = async () => {
    if (prev) {
      try {
        await prev;
      } catch {
        /* ignore */
      }
    }
    unloadExternal();
    notify();
    const plugins = list ?? (await fetchPlugins());
    await loadExternalFromList(plugins);
    notify();
  };
  const p = run().finally(() => {
    if (externalLoading === p) externalLoading = null;
  });
  externalLoading = p;
  return p;
}

export function isReloadingPlugins(): boolean {
  return externalLoading !== null;
}

export function setKernelHost(next: KernelHost): void {
  host = next;
}

export function subscribeKernel(cb: () => void): () => void {
  changeListeners.add(cb);
  return () => {
    changeListeners.delete(cb);
  };
}

export function kernelRevision(): number {
  return revision;
}

export function getPanels(slot: PluginSlot): RegisteredPanel[] {
  return [...panels.values()].filter((p) => p.slot === slot);
}

export function getAllCommands(): RegisteredCommand[] {
  return [...commands.values()];
}

export function getPluginReports(): PluginReport[] {
  const result: PluginReport[] = [];
  for (const inst of instances.values()) {
    const cmds = [...commands.values()].filter((c) => c.pluginId === inst.pluginId).map((c) => c.name);
    const pnl = [...panels.values()].filter((p) => p.pluginId === inst.pluginId).length;
    result.push({
      pluginId: inst.pluginId,
      id: inst.pluginId,
      name: inst.manifest.name,
      version: inst.manifest.version || '',
      description: inst.manifest.description,
      source: inst.source,
      status: inst.status,
      error: inst.error,
      commands: cmds,
      panels: pnl,
    });
  }
  return result;
}

export function emitToPlugins(event: PluginEventName, payload: unknown): void {
  for (const sub of [...subscriptions]) {
    if (sub.event !== event) continue;
    try {
      sub.cb(payload);
    } catch (err) {
      log('error', '插件事件回调异常', err instanceof Error ? err.message : String(err));
    }
  }
}
