// 控制台状态树 / 命令契约类型（对应 docs/契约.md §5）。

export type RoomState = 'cleared' | 'tried' | 'unvisited';

export interface Bounds {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface MapInfo {
  bounds: Bounds;
  start?: string | null;
  title?: string | null;
  strawberries_total: number | null;
  [k: string]: unknown;
}

/** 一次到访（成片片段）内的进度节点：enter → checkpoint… → exit（吃心段可无 exit）。 */
export interface VisitNode {
  kind: string;
  idx?: number | null;
  x?: number | null;
  y?: number | null;
  rx: number;
  ry: number;
  t?: number | null;
}

export interface ClipPiece {
  start: number;
  end: number;
}

/** 一次到访（成片片段）及其进度线节点。 */
export interface ProjectVisit {
  room: string;
  order: number | null;
  status: string;
  nodes: VisitNode[];
  spliced: boolean;
  pieces: number;
}

/** 房间出生点（归一化到房间 bounds 的 0..1 比例）。 */
export interface RoomSpawn {
  rx: number;
  ry: number;
}

/** 房间内的候选片段（多片段 / 草莓 / 附加片段，见 docs/plans/v2-片段与草莓规范.md §2；当前口径见 docs/v3-接口契约.md）。 */
export interface RoomClip {
  id: string;
  kind: string;
  label: string;
  url: string | null;
  start: number;
  end: number;
  order: number | null;
  in_film: boolean;
  berry: boolean;
  entry: string | null;
  exit: string | null;
  route: VisitNode[];
  pieces: ClipPiece[];
  spliced: boolean;
  checkpoint_count: number;
}

/** 玩家前进方向节点；loop=true 表示单出口折返房（黄线在卡片内绕圈）。 */
export interface ForwardNode {
  room: string;
  loop: boolean;
}

export interface ProjectRoom {
  name: string;
  bounds: Bounds;
  state: RoomState;
  attempts: number;
  deaths: number;
  order: number | null;
  heart: boolean;
  clip_url: string | null;
  berry: boolean;
  spawns: RoomSpawn[];
  clips: RoomClip[];
}

export interface ProjectWarning {
  code?: string;
  msg?: string;
  message?: string;
  [k: string]: unknown;
}

export interface ProjectState {
  map_key: string | null;
  title: string | null;
  area_sid?: string | null;
  mode?: number | null;
  map: MapInfo | null;
  rooms: ProjectRoom[];
  /** 成片渲染顺序（房间名可重复，可含 X→room→X 折返）。 */
  chain: string[];
  /** 进度线访问序列（与 chain 对应；实时态末尾可多一条 live Visit）。 */
  visits: ProjectVisit[];
  /** 玩家前进方向（去重后的房间序列；loop=true 表示单出口折返房）。 */
  forward_path: ForwardNode[];
  sessions: string[];
  warnings: Array<ProjectWarning | string>;
  /** 是否有用户自定义渲染顺序覆盖（render_order.json）；false = 智能默认顺序 */
  render_custom: boolean;
}

export interface SessionInfo {
  id: string;
  map_key: string;
  title: string;
  started_iso: string;
  status: string;
  complete: boolean;
  has_film: boolean;
  rooms: number;
  has_cutlist?: boolean;
  analyzing?: boolean;
  analyze_error?: string | null;
  /** 是否已通过 merge.json 并入项目（补录场次） */
  merged?: boolean;
  /** 是否属于项目基准之外、尚未并入的隔离场次 */
  isolated?: boolean;
}

export interface SettingsInfo {
  software_root: string;
  out_root: string;
  ledger_root: string;
  out_root_default: string;
  ledger_root_default: string;
  recording: boolean;
}

export interface RecorderCurrent {
  session_id: string;
  map_key: string;
  title: string;
  area_sid?: string;
  started_ms?: number;
  elapsed_s: number;
}

export type RecorderPhase = 'idle' | 'armed' | 'recording' | 'error';

export interface RecorderState {
  state: RecorderPhase | string;
  obs: { connected: boolean; error: string | null };
  celeste: { running: boolean };
  current: RecorderCurrent | null;
  disk_free_bytes?: number;
  disk_low?: boolean;
}

export interface GameState {
  in_map: boolean;
  in_hub: boolean;
  room: string | null;
  map: string | null;
  attempt: number;
  deaths: number;
}

export interface PlayerState {
  room: string | null;
  url: string | null;
  playing: boolean;
  duration: number;
  time: number;
}

export type ExportStatus = 'idle' | 'running' | 'done' | 'error';

export interface ExportState {
  status: ExportStatus | string;
  progress: number;
  message: string;
  output: string | null;
  error: string | null;
}

export interface PluginInfo {
  id: string;
  name?: string;
  version?: string;
  enabled?: boolean;
  error?: string | null;
  entry?: string;
  [k: string]: unknown;
}

export interface AppInfo {
  version: string;
  out_root: string;
  port: number;
}

export interface StateTree {
  app: AppInfo;
  settings: SettingsInfo;
  recorder: RecorderState;
  game: GameState;
  project: ProjectState;
  session_list: SessionInfo[];
  selection: { room: string | null };
  player: PlayerState;
  export: ExportState;
  plugins: PluginInfo[];
}

export interface CallResult<T = unknown> {
  ok: boolean;
  result?: T;
  error?: string;
}

export function emptyProject(): ProjectState {
  return {
    map_key: null,
    title: null,
    area_sid: null,
    mode: null,
    map: null,
    rooms: [],
    chain: [],
    visits: [],
    forward_path: [],
    sessions: [],
    warnings: [],
    render_custom: false,
  };
}

export function emptySettings(): SettingsInfo {
  return {
    software_root: '',
    out_root: '',
    ledger_root: '',
    out_root_default: '',
    ledger_root_default: '',
    recording: false,
  };
}

export function createEmptyState(): StateTree {
  return {
    app: { version: '', out_root: '', port: 0 },
    settings: emptySettings(),
    recorder: {
      state: 'idle',
      obs: { connected: false, error: null },
      celeste: { running: false },
      current: null,
      disk_free_bytes: 0,
      disk_low: false,
    },
    game: { in_map: false, in_hub: false, room: null, map: null, attempt: 0, deaths: 0 },
    project: emptyProject(),
    session_list: [],
    selection: { room: null },
    player: { room: null, url: null, playing: false, duration: 0, time: 0 },
    export: { status: 'idle', progress: 0, message: '', output: null, error: null },
    plugins: [],
  };
}

function isObj(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function num(v: unknown, fallback = 0): number {
  const n = typeof v === 'number' ? v : Number(v);
  return Number.isFinite(n) ? n : fallback;
}

function str(v: unknown, fallback = ''): string {
  return typeof v === 'string' ? v : fallback;
}

function normalizeBounds(raw: unknown): Bounds | null {
  if (!isObj(raw)) return null;
  const b = { x: num(raw.x), y: num(raw.y), w: num(raw.w), h: num(raw.h) };
  if (b.w <= 0 || b.h <= 0) return null;
  return b;
}

function normalizeVisitNode(raw: unknown): VisitNode | null {
  if (!isObj(raw)) return null;
  const kind = str(raw.kind, 'enter') || 'enter';
  const rx = num(raw.rx, 0);
  const ry = num(raw.ry, 0);
  const idxRaw = raw.idx;
  const xRaw = raw.x;
  const yRaw = raw.y;
  const tRaw = raw.t;
  const idx =
    typeof idxRaw === 'number' && Number.isFinite(idxRaw) ? Math.round(idxRaw) : null;
  const x = typeof xRaw === 'number' && Number.isFinite(xRaw) ? xRaw : typeof xRaw === 'string' && Number.isFinite(Number(xRaw)) ? Number(xRaw) : null;
  const y = typeof yRaw === 'number' && Number.isFinite(yRaw) ? yRaw : typeof yRaw === 'string' && Number.isFinite(Number(yRaw)) ? Number(yRaw) : null;
  const t = typeof tRaw === 'number' && Number.isFinite(tRaw) ? tRaw : null;
  return { kind, idx, x, y, rx, ry, t };
}

function normalizeVisitNodes(raw: unknown): VisitNode[] {
  if (!Array.isArray(raw)) return [];
  const out: VisitNode[] = [];
  for (const item of raw) {
    const node = normalizeVisitNode(item);
    if (node) out.push(node);
  }
  return out;
}

function normalizePiece(raw: unknown): ClipPiece | null {
  if (!isObj(raw)) return null;
  const a = num(raw.start, 0);
  const b = num(raw.end, a);
  return { start: Math.max(0, Math.min(a, b)), end: Math.max(0, Math.max(a, b)) };
}

function normalizePieces(raw: unknown): ClipPiece[] {
  if (!Array.isArray(raw)) return [];
  const out: ClipPiece[] = [];
  for (const item of raw) {
    const p = normalizePiece(item);
    if (p) out.push(p);
  }
  return out;
}

function normalizeSpawns(raw: unknown): RoomSpawn[] {
  if (!Array.isArray(raw)) return [];
  const out: RoomSpawn[] = [];
  for (const item of raw) {
    if (!isObj(item)) continue;
    const rx = Number(item.rx);
    const ry = Number(item.ry);
    if (!Number.isFinite(rx) || !Number.isFinite(ry)) continue;
    out.push({ rx, ry });
  }
  return out;
}

function normalizeVisit(raw: unknown): ProjectVisit | null {
  if (!isObj(raw)) return null;
  const room = str(raw.room, '');
  if (!room) return null;
  const orderRaw = raw.order;
  const order = typeof orderRaw === 'number' && Number.isFinite(orderRaw) ? Math.round(orderRaw) : null;
  const piecesRaw = raw.pieces;
  const pieces =
    typeof piecesRaw === 'number' && Number.isFinite(piecesRaw)
      ? Math.max(0, Math.round(piecesRaw))
      : Array.isArray(piecesRaw)
        ? piecesRaw.length
        : 0;
  return {
    room,
    order,
    status: str(raw.status, 'done') || 'done',
    nodes: normalizeVisitNodes(raw.nodes),
    spliced: raw.spliced === true || raw.spliced === 1,
    pieces,
  };
}

function normalizeClip(raw: unknown, index: number): RoomClip | null {
  if (!isObj(raw)) return null;
  const id = str(raw.id, `clip-${index}`);
  if (!id) return null;
  const startRaw = num(raw.start, 0);
  const endRaw = num(raw.end, startRaw);
  const start = Math.max(0, startRaw);
  const end = Math.max(start, endRaw);
  const orderRaw = raw.order;
  const order = typeof orderRaw === 'number' && Number.isFinite(orderRaw) ? orderRaw : null;
  return {
    id,
    kind: str(raw.kind, 'clear') || 'clear',
    label: str(raw.label, ''),
    url: typeof raw.url === 'string' && raw.url ? raw.url : null,
    start,
    end,
    order,
    in_film: raw.in_film !== false,
    berry: raw.berry === true || raw.berry === 1,
    entry: typeof raw.entry === 'string' && raw.entry ? raw.entry : null,
    exit: typeof raw.exit === 'string' && raw.exit ? raw.exit : null,
    route: normalizeVisitNodes(raw.route),
    pieces: normalizePieces(raw.pieces),
    spliced: raw.spliced === true || raw.spliced === 1,
    checkpoint_count: Math.max(0, Math.round(num(raw.checkpoint_count, 0))),
  };
}

function normalizeRoom(raw: unknown, index: number): ProjectRoom | null {
  if (!isObj(raw)) return null;
  const name = str(raw.name, `room-${index}`);
  const bounds = normalizeBounds(raw.bounds) ?? { x: 0, y: 0, w: 320, h: 184 };
  const stateRaw = str(raw.state, 'unvisited');
  const state: RoomState =
    stateRaw === 'cleared' || stateRaw === 'tried' || stateRaw === 'unvisited' ? stateRaw : 'unvisited';
  const orderRaw = raw.order;
  const order =
    typeof orderRaw === 'number' && Number.isFinite(orderRaw) ? orderRaw : null;
  const heartRaw = raw.heart;
  const clipsRaw = Array.isArray(raw.clips) ? raw.clips : [];
  const clips: RoomClip[] = [];
  clipsRaw.forEach((c, i) => {
    const clip = normalizeClip(c, i);
    if (clip) clips.push(clip);
  });
  return {
    name,
    bounds,
    state,
    attempts: Math.max(0, Math.round(num(raw.attempts))),
    deaths: Math.max(0, Math.round(num(raw.deaths))),
    order,
    heart: heartRaw === true || heartRaw === 1,
    clip_url: typeof raw.clip_url === 'string' && raw.clip_url ? raw.clip_url : null,
    berry: raw.berry === true || raw.berry === 1,
    spawns: normalizeSpawns(raw.spawns),
    clips,
  };
}

function normalizeForwardPath(raw: unknown, chain: string[], roomNames: Set<string>): ForwardNode[] {
  const out: ForwardNode[] = [];
  if (Array.isArray(raw)) {
    for (const item of raw) {
      let room: string | null = null;
      let loop = false;
      if (typeof item === 'string') {
        room = item;
      } else if (isObj(item)) {
        room = typeof item.room === 'string' ? item.room : null;
        loop = item.loop === true;
      }
      if (room && roomNames.has(room)) out.push({ room, loop });
    }
  }
  if (out.length > 0) return out;
  // 旧后端/旧 cutlist 缺失 forward_path：按 chain 首次出现去重兜底，并推断 X→room→X 折返。
  const seen = new Set<string>();
  for (const name of chain) {
    if (seen.has(name)) continue;
    seen.add(name);
    out.push({ room: name, loop: false });
  }
  for (const node of out) {
    for (let i = 1; i < chain.length - 1; i++) {
      if (chain[i] === node.room && chain[i - 1] === chain[i + 1]) {
        node.loop = true;
        break;
      }
    }
  }
  return out;
}

/** 容错归一化后端推送的状态树，任何字段缺失/类型错误都不会导致白屏。 */
export function normalizeState(raw: unknown): StateTree {
  const base = createEmptyState();
  if (!isObj(raw)) return base;

  const app = isObj(raw.app) ? raw.app : {};
  base.app = {
    version: str(app.version, ''),
    out_root: str(app.out_root, ''),
    port: num(app.port, 0),
  };

  const rec = isObj(raw.recorder) ? raw.recorder : {};
  const obs = isObj(rec.obs) ? rec.obs : {};
  const celeste = isObj(rec.celeste) ? rec.celeste : {};
  let current: RecorderCurrent | null = null;
  if (isObj(rec.current)) {
    const c = rec.current;
    current = {
      session_id: str(c.session_id, ''),
      map_key: str(c.map_key, ''),
      title: str(c.title, ''),
      area_sid: str(c.area_sid, ''),
      started_ms: num(c.started_ms, 0),
      elapsed_s: Math.max(0, num(c.elapsed_s, 0)),
    };
  }
  base.recorder = {
    state: str(rec.state, 'idle'),
    obs: { connected: obs.connected === true, error: typeof obs.error === 'string' ? obs.error : null },
    celeste: { running: celeste.running === true },
    current,
    disk_free_bytes: Math.max(0, num(rec.disk_free_bytes, 0)),
    disk_low: rec.disk_low === true,
  };

  const st = isObj(raw.settings) ? raw.settings : {};
  base.settings = {
    software_root: str(st.software_root, ''),
    out_root: str(st.out_root, ''),
    ledger_root: str(st.ledger_root, ''),
    out_root_default: str(st.out_root_default, ''),
    ledger_root_default: str(st.ledger_root_default, ''),
    recording: st.recording === true || base.recorder.state === 'recording',
  };

  const game = isObj(raw.game) ? raw.game : {};
  base.game = {
    in_map: game.in_map === true,
    in_hub: game.in_hub === true,
    room: typeof game.room === 'string' ? game.room : null,
    map: typeof game.map === 'string' ? game.map : null,
    attempt: Math.max(0, Math.round(num(game.attempt))),
    deaths: Math.max(0, Math.round(num(game.deaths))),
  };

  const p = isObj(raw.project) ? raw.project : {};
  const mapRaw = isObj(p.map) ? p.map : null;
  let map: MapInfo | null = null;
  if (mapRaw) {
    const b = normalizeBounds(mapRaw.bounds);
    if (b) {
      let strawberriesTotal: number | null = null;
      const stRaw = mapRaw.strawberries_total;
      if (typeof stRaw === 'number' && Number.isFinite(stRaw) && stRaw >= 0) {
        strawberriesTotal = Math.round(stRaw);
      }
      map = {
        bounds: b,
        start: typeof mapRaw.start === 'string' ? mapRaw.start : null,
        title: typeof mapRaw.title === 'string' ? mapRaw.title : null,
        strawberries_total: strawberriesTotal,
      };
    }
  }
  const rawRooms = Array.isArray(p.rooms) ? p.rooms : [];
  const rooms: ProjectRoom[] = [];
  rawRooms.forEach((r, i) => {
    const room = normalizeRoom(r, i);
    if (room) rooms.push(room);
  });
  // 若缺 map.bounds，用房间包围盒兜底；房间也按 bounds 兜底。
  if (!map && rooms.length > 0) {
    map = { bounds: unionBounds(rooms.map((r) => r.bounds)), start: null, strawberries_total: null };
  }
  const rawVisits = Array.isArray(p.visits) ? p.visits : [];
  const visits: ProjectVisit[] = [];
  for (const v of rawVisits) {
    const visit = normalizeVisit(v);
    if (visit) visits.push(visit);
  }
  const chainNames = new Set(rooms.map((r) => r.name));
  const chainRaw = Array.isArray(p.chain) ? p.chain : [];
  const chain = chainRaw.filter((x): x is string => typeof x === 'string' && chainNames.has(x));
  base.project = {
    map_key: typeof p.map_key === 'string' && p.map_key ? p.map_key : null,
    title: typeof p.title === 'string' && p.title ? p.title : null,
    area_sid: typeof p.area_sid === 'string' ? p.area_sid : null,
    mode: typeof p.mode === 'number' ? p.mode : null,
    map,
    rooms,
    chain,
    visits,
    forward_path: normalizeForwardPath(p.forward_path, chain, chainNames),
    sessions: Array.isArray(p.sessions) ? p.sessions.filter((x): x is string => typeof x === 'string') : [],
    warnings: Array.isArray(p.warnings) ? (p.warnings as Array<ProjectWarning | string>) : [],
    render_custom: p.render_custom === true,
  };

  base.session_list = (Array.isArray(raw.session_list) ? raw.session_list : [])
    .filter(isObj)
    .map((s) => ({
      id: str(s.id, ''),
      map_key: str(s.map_key, ''),
      title: str(s.title, ''),
      started_iso: str(s.started_iso, ''),
      status: str(s.status, 'stopped'),
      complete: s.complete === true,
      has_film: s.has_film === true,
      rooms: Math.max(0, Math.round(num(s.rooms))),
      has_cutlist: s.has_cutlist === true,
      analyzing: s.analyzing === true,
      analyze_error: typeof s.analyze_error === 'string' ? s.analyze_error : null,
      merged: s.merged === true,
      isolated: s.isolated === true,
    }))
    .filter((s) => s.id !== '');

  const sel = isObj(raw.selection) ? raw.selection : {};
  base.selection = { room: typeof sel.room === 'string' && sel.room ? sel.room : null };

  const pl = isObj(raw.player) ? raw.player : {};
  base.player = {
    room: typeof pl.room === 'string' ? pl.room : null,
    url: typeof pl.url === 'string' && pl.url ? pl.url : null,
    playing: pl.playing === true,
    duration: Math.max(0, num(pl.duration, 0)),
    time: Math.max(0, num(pl.time, 0)),
  };

  const ex = isObj(raw.export) ? raw.export : {};
  let progress = num(ex.progress, 0);
  if (progress > 0 && progress <= 1) progress *= 100;
  base.export = {
    status: str(ex.status, 'idle'),
    progress: Math.min(100, Math.max(0, progress)),
    message: str(ex.message, ''),
    output: typeof ex.output === 'string' && ex.output ? ex.output : null,
    error: typeof ex.error === 'string' && ex.error ? ex.error : null,
  };

  base.plugins = (Array.isArray(raw.plugins) ? raw.plugins : [])
    .filter(isObj)
    .map((plg) => ({
      id: str(plg.id, ''),
      name: str(plg.name, ''),
      version: str(plg.version, ''),
      enabled: plg.enabled !== false,
      error: typeof plg.error === 'string' ? plg.error : null,
      entry: typeof plg.entry === 'string' ? plg.entry : undefined,
    }))
    .filter((plg) => plg.id !== '');

  return base;
}

export function unionBounds(list: Bounds[]): Bounds {
  if (list.length === 0) return { x: 0, y: 0, w: 1000, h: 1000 };
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const b of list) {
    minX = Math.min(minX, b.x);
    minY = Math.min(minY, b.y);
    maxX = Math.max(maxX, b.x + b.w);
    maxY = Math.max(maxY, b.y + b.h);
  }
  return { x: minX, y: minY, w: Math.max(1, maxX - minX), h: Math.max(1, maxY - minY) };
}
