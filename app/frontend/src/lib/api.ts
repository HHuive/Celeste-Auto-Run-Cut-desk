import type { CallResult, PluginInfo, StateTree } from './types';

// 后端 HTTP / WebSocket 访问层：所有函数都不抛异常，失败以返回值或回调表达。

export function apiCall<T = unknown>(name: string, args: unknown = {}): Promise<CallResult<T>> {
  return postJson<T>('/api/call', { name, args });
}

export async function postJson<T = unknown>(url: string, body: unknown): Promise<CallResult<T>> {
  try {
    const res = await fetch(url, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    });
    const text = await res.text();
    let data: unknown = null;
    try {
      data = text ? JSON.parse(text) : null;
    } catch {
      data = null;
    }
    if (!res.ok) {
      const msg =
        data && typeof data === 'object' && 'error' in (data as Record<string, unknown>)
          ? String((data as Record<string, unknown>).error)
          : `HTTP ${res.status}${text ? ` · ${text.slice(0, 160)}` : ''}`;
      return { ok: false, error: msg };
    }
    if (data && typeof data === 'object' && 'ok' in (data as Record<string, unknown>)) {
      const d = data as { ok: boolean; result?: T; error?: string };
      return { ok: d.ok === true, result: d.result, error: d.error };
    }
    // 兼容直接返回 result 的实现
    return { ok: true, result: data as T };
  } catch (err) {
    return { ok: false, error: err instanceof Error ? err.message : String(err) };
  }
}

export async function fetchState(): Promise<{ ok: boolean; state?: StateTree; error?: string }> {
  try {
    const res = await fetch('/api/state', { headers: { Accept: 'application/json' } });
    if (!res.ok) return { ok: false, error: `HTTP ${res.status}` };
    const data = await res.json();
    return { ok: true, state: data as StateTree };
  } catch (err) {
    return { ok: false, error: err instanceof Error ? err.message : String(err) };
  }
}

/** 拉取插件清单；失败时返回空数组（不阻塞界面）。 */
export async function fetchPlugins(): Promise<PluginInfo[]> {
  try {
    const res = await fetch('/api/plugins', { headers: { Accept: 'application/json' } });
    if (!res.ok) return [];
    const data = await res.json();
    const list = Array.isArray(data)
      ? data
      : data && typeof data === 'object' && Array.isArray((data as Record<string, unknown>).plugins)
        ? (data as { plugins: unknown[] }).plugins
        : [];
    return list
      .filter((x): x is Record<string, unknown> => !!x && typeof x === 'object')
      .map((x) => ({
        id: String(x.id ?? x.name ?? ''),
        name: typeof x.name === 'string' ? x.name : undefined,
        version: typeof x.version === 'string' ? x.version : undefined,
        enabled: x.enabled !== false,
        error: typeof x.error === 'string' ? x.error : null,
        entry: typeof x.entry === 'string' ? x.entry : undefined,
      }))
      .filter((p) => p.id !== '');
  } catch {
    return [];
  }
}

export function wsUrl(): string {
  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  return `${proto}//${location.host}/api/ws`;
}

export interface WsHandle {
  close(): void;
}

export interface WsOptions {
  onMessage: (msg: unknown) => void;
  onOpen: () => void;
  onClose: () => void;
}

/** 带自动重连的 WebSocket 连接（重连间隔 1s → 5s 退避）。 */
export function connectWs(opts: WsOptions): WsHandle {
  let closedByUser = false;
  let socket: WebSocket | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let attempts = 0;

  const schedule = () => {
    if (closedByUser) return;
    const delay = Math.min(5000, 1000 * Math.pow(1.5, attempts));
    attempts = Math.min(attempts + 1, 8);
    timer = setTimeout(connect, delay);
  };

  const connect = () => {
    if (closedByUser) return;
    try {
      socket = new WebSocket(wsUrl());
    } catch {
      schedule();
      return;
    }
    socket.onopen = () => {
      attempts = 0;
      opts.onOpen();
    };
    socket.onmessage = (ev) => {
      if (typeof ev.data !== 'string') return;
      try {
        opts.onMessage(JSON.parse(ev.data));
      } catch {
        /* 忽略非法消息 */
      }
    };
    socket.onerror = () => {
      /* onclose 会跟随触发 */
    };
    socket.onclose = () => {
      socket = null;
      opts.onClose();
      schedule();
    };
  };

  connect();

  return {
    close() {
      closedByUser = true;
      if (timer) clearTimeout(timer);
      if (socket) {
        try {
          socket.close();
        } catch {
          /* ignore */
        }
      }
    },
  };
}
