// Mock 模式（?mock=1）：无后端时提供一份逼真的状态树与本地命令模拟，
// 方便单独审阅前端视觉与交互。

import type {
  Bounds,
  ClipPiece,
  ForwardNode,
  PluginInfo,
  ProjectRoom,
  ProjectState,
  ProjectVisit,
  RoomClip,
  RoomSpawn,
  RoomState,
  SessionInfo,
  StateTree,
  VisitNode,
} from './types';
import { createEmptyState, emptyProject, unionBounds } from './types';
import { shortRoomName } from './geometry';

const MAIN_MAP_KEY = 'StrawberryJam2021-1-Beginner-1-Beginner__m0';
const MAIN_AREA_SID = 'StrawberryJam2021/1-Beginner/1-Beginner';
const MAIN_TITLE = 'Strawberry Jam · 1-Beginner';
const ALT_MAP_KEY = 'Celeste-1-ForsakenCity__m0';
const ALT_AREA_SID = 'Celeste/1-ForsakenCity';
const ALT_TITLE = 'Forsaken City';

export const MOCK_PROJECT_KEYS = [MAIN_MAP_KEY, ALT_MAP_KEY];

const ROOM_WORDS = [
  'start', 'wake-up', 'first-dash', 'spikes', 'gap', 'climb', 'bridge', 'cavern',
  'tower', 'spring', 'feather', 'crystal', 'stairwell', 'narrow', 'overhang', 'shrine',
  'echo', 'lantern', 'drift', 'pocket', 'mirror', 'thorns', 'pillars', 'vault',
  'gate', 'ember', 'cascade', 'summit', 'fracture', 'hollow', 'pulse', 'prism',
  'ripple', 'shard', 'spire', 'tangle', 'undercroft', 'vertex', 'whisper', 'heart-of-the-mountain',
];

const ALT_WORDS = [
  'Start', 'Uphill', 'Crossing', 'Chasm', 'Old Site', 'Bridge', 'Dash', 'Resort', 'Summit',
];

function mulberry32(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

interface Cell {
  c: number;
  r: number;
}

/** 在 8×5 网格上找一条覆盖 count 个不重复格子的路径（确定性种子，带度数启发式剪枝）。 */
function latticePath(count: number, seed: number): Cell[] {
  const rng = mulberry32(seed);
  const COLS = 8;
  const ROWS = 5;
  const used = new Set<string>();
  const path: Cell[] = [];
  const key = (c: number, r: number) => `${c},${r}`;
  const DIRS: Array<[number, number]> = [
    [0, -1],
    [1, 0],
    [0, 1],
    [-1, 0],
  ];

  const forwardDegree = (c: number, r: number): number => {
    let d = 0;
    for (const [dc, dr] of DIRS) {
      const nc = c + dc;
      const nr = r + dr;
      if (nc >= 0 && nc < COLS && nr >= 0 && nr < ROWS && !used.has(key(nc, nr))) d++;
    }
    return d;
  };

  let steps = 0;
  const dfs = (c: number, r: number): boolean => {
    if (++steps > 400000) return false;
    used.add(key(c, r));
    path.push({ c, r });
    if (path.length >= count) return true;
    const nbrs = DIRS.map(([dc, dr]) => ({ c: c + dc, r: r + dr }))
      .filter((n) => n.c >= 0 && n.c < COLS && n.r >= 0 && n.r < ROWS && !used.has(key(n.c, n.r)))
      .map((n) => ({ ...n, score: forwardDegree(n.c, n.r) + rng() * 0.9 }))
      .sort((a, b) => a.score - b.score);
    for (const n of nbrs) {
      if (dfs(n.c, n.r)) return true;
    }
    path.pop();
    used.delete(key(c, r));
    return false;
  };

  if (!dfs(0, 2)) {
    // 兜底：蛇形填充
    path.length = 0;
    for (let r = 0; r < ROWS && path.length < count; r++) {
      for (let i = 0; i < COLS && path.length < count; i++) {
        path.push({ c: r % 2 === 0 ? i : COLS - 1 - i, r });
      }
    }
  }
  return path;
}

const SIZES: Array<[number, number]> = [
  [320, 184],
  [320, 184],
  [360, 184],
  [420, 184],
  [300, 230],
  [320, 280],
  [380, 220],
  [240, 180],
];

interface ProjectRecipe {
  map_key: string;
  title: string;
  area_sid: string;
  mode: number;
  prefix: string;
  words: string[];
  seed: number;
  cleared: number;
  tried: number;
  heartAt: number;
  sessionId: string;
  cols?: number;
  offsetX?: number;
  /** 收集到草莓的房间下标（cleared 内） */
  berryIdx: number[];
  /** 地图草莓总数（map.strawberries_total） */
  totalStrawberries: number;
  /** 单出口折返草莓支线：chain 里插入 A → B(loop) → A */
  loopAt?: number;
}

function round1(n: number): number {
  return Math.round(n * 10) / 10;
}

function buildProject(recipe: ProjectRecipe): ProjectState {
  const count = recipe.words.length;
  const rng = mulberry32(recipe.seed);
  const cells = latticePath(count, recipe.seed);
  const PITCH_X = 500;
  const PITCH_Y = 380;
  const BASE_X = recipe.offsetX ?? -300;
  const BASE_Y = -360;

  const raw: Array<{ name: string; bounds: Bounds }> = [];
  for (let i = 0; i < count; i++) {
    const cell = cells[i] ?? { c: i % 8, r: Math.floor(i / 8) };
    const [w, h] = SIZES[Math.floor(rng() * SIZES.length)];
    const jx = Math.floor((rng() - 0.5) * 24);
    const jy = Math.floor((rng() - 0.5) * 20);
    raw.push({
      name: `${recipe.prefix}${recipe.words[i]}`,
      bounds: {
        x: BASE_X + cell.c * PITCH_X + jx,
        y: BASE_Y + cell.r * PITCH_Y + jy,
        w,
        h,
      },
    });
  }
  const allBounds = unionBounds(raw.map((r) => r.bounds));
  const pad = 150;
  const mapBounds: Bounds = {
    x: allBounds.x - pad,
    y: allBounds.y - pad,
    w: allBounds.w + pad * 2,
    h: allBounds.h + pad * 2,
  };

  // 成片渲染顺序（chain 可含重复房名：折返 A → B → A 让绿线出现来回两段）
  const chain: string[] = [];
  const firstOrder = new Map<string, number>();
  const pushChain = (name: string) => {
    if (!firstOrder.has(name)) firstOrder.set(name, chain.length);
    chain.push(name);
  };
  for (let i = 0; i < recipe.cleared; i++) {
    const name = raw[i].name;
    if (recipe.loopAt !== undefined && recipe.loopAt > 0 && i === recipe.loopAt) {
      pushChain(name);
      pushChain(raw[i - 1].name);
    } else {
      pushChain(name);
    }
  }

  // 玩家前进方向（去重）；loop=true 当且仅当 chain 里呈 X, room, X 形态
  const forward_path: ForwardNode[] = [];
  const seenFp = new Set<string>();
  for (const name of chain) {
    if (seenFp.has(name)) continue;
    seenFp.add(name);
    forward_path.push({ room: name, loop: false });
  }
  for (const node of forward_path) {
    for (let i = 1; i < chain.length - 1; i++) {
      if (chain[i] === node.room && chain[i - 1] === chain[i + 1]) {
        node.loop = true;
        break;
      }
    }
  }

  const berrySet = new Set(recipe.berryIdx.filter((i) => i >= 0 && i < recipe.cleared));
  const baseUrl = `/files/${recipe.map_key}/${recipe.sessionId}/clips`;
  const rooms: ProjectRoom[] = [];

  for (let i = 0; i < count; i++) {
    const r = raw[i];
    const short = shortRoomName(r.name);
    if (i < recipe.cleared) {
      const attempts = 1 + Math.floor(rng() * 3);
      const deaths = Math.max(0, attempts - 1 - Math.floor(rng() * 2));
      const heart = i === recipe.heartAt;
      const berry = berrySet.has(i);
      const hasCheckpoint = i % 7 === 3;
      const extraSpawn = !hasCheckpoint && i % 5 === 2;
      const spawns: RoomSpawn[] = hasCheckpoint
        ? [
            { rx: 0.5, ry: 0.913 },
            { rx: 0.1, ry: 0.913 },
          ]
        : extraSpawn
          ? [
              { rx: 0.5, ry: 0.913 },
              { rx: 0.9, ry: 0.18 },
            ]
          : [{ rx: 0.5, ry: 0.913 }];
      const isLoopRoom = recipe.loopAt === i;

      const occ: number[] = [];
      chain.forEach((n, idx) => {
        if (n === r.name) occ.push(idx);
      });

      const clips: RoomClip[] = [];
      occ.forEach((order, k) => {
        const dur = 8.6 + ((i * 7 + k * 5) % 13) + 0.37;
        const start = round1(12.4 + order * 19.3 + k * 2.1);
        const end = round1(start + dur);
        const clipBerry = berry && k === 0;
        const kind = heart ? 'heart' : clipBerry ? 'berry_clear' : 'clear';
        const label = heart
          ? clipBerry
            ? '吃心通关 · 带草莓'
            : '吃心通关'
          : k === 0
            ? clipBerry
              ? '首次通过 · 带草莓'
              : '首次通过'
            : clipBerry
              ? '折返再通过 · 带草莓'
              : i % 5 === 0
                ? '重试后通过'
                : '折返后再通过';
        const padOrder = String(order).padStart(3, '0');
        const berrySuffix = clipBerry ? '_berry' : '';
        const passSuffix = k > 0 ? `_p${k + 1}` : '';
        const enterSpawn = spawns[Math.min(k, spawns.length - 1)];
        const isCpVisit = hasCheckpoint && k === 0 && !heart;
        let route: VisitNode[];
        if (heart) {
          route = [
            {
              kind: 'enter',
              idx: 0,
              rx: enterSpawn.rx,
              ry: enterSpawn.ry,
              t: round1(start + 0.1),
            },
          ];
        } else if (isLoopRoom) {
          route = [
            { kind: 'enter', idx: 0, rx: 0.5, ry: 0.08, t: round1(start + 0.1) },
            { kind: 'exit', idx: null, rx: 0.5, ry: 0.14, t: round1(end - 0.1) },
          ];
        } else {
          route = [
            {
              kind: 'enter',
              idx: k === 0 ? 0 : Math.min(k, spawns.length - 1),
              rx: enterSpawn.rx,
              ry: enterSpawn.ry,
              t: round1(start + 0.1),
            },
          ];
          if (isCpVisit) {
            route.push({
              kind: 'checkpoint',
              idx: 1,
              rx: spawns[1].rx,
              ry: spawns[1].ry,
              t: round1(start + dur * 0.42),
            });
          }
          route.push({
            kind: 'exit',
            idx: null,
            rx: 0.93,
            ry: 0.5,
            t: round1(end - 0.1),
          });
        }
        const pieces: ClipPiece[] = isCpVisit
          ? [
              { start, end: round1(start + dur * 0.42) },
              { start: round1(start + dur * 0.42 + 0.7), end },
            ]
          : [{ start, end }];
        clips.push({
          id: `c${padOrder}_${short}${passSuffix}`,
          kind,
          label,
          url: `${baseUrl}/${padOrder}_${short}${berrySuffix}${passSuffix}.mp4`,
          start,
          end,
          order,
          in_film: true,
          berry: clipBerry,
          entry: order > 0 ? chain[order - 1] : null,
          exit: order < chain.length - 1 ? chain[order + 1] : null,
          route,
          pieces,
          spliced: pieces.length > 1,
          checkpoint_count: route.filter((n) => n.kind === 'checkpoint').length,
        });
      });

      // 草莓后失败：附加片段（不进成片），演示 berry_fail + 「附加」标记
      if (berry) {
        const padX = String(i).padStart(2, '0');
        const failStart = round1(12.4 + i * 17.3 + 3.6);
        const failEnd = round1(failStart + 4.2 + (i % 4) * 0.9);
        clips.push({
          id: `x${padX}_${short}`,
          kind: 'berry_fail',
          label: '草莓后失败',
          url: `${baseUrl}/extra_${padX}_${short}_berryfail.mp4`,
          start: failStart,
          end: failEnd,
          order: null,
          in_film: false,
          berry: true,
          entry: null,
          exit: null,
          route: [],
          pieces: [{ start: failStart, end: failEnd }],
          spliced: false,
          checkpoint_count: 0,
        });
      }

      const main =
        clips.find((c) => c.in_film && c.berry) ?? clips.find((c) => c.in_film) ?? clips[0] ?? null;
      rooms.push({
        name: r.name,
        bounds: r.bounds,
        state: 'cleared',
        attempts,
        deaths,
        order: firstOrder.get(r.name) ?? null,
        heart,
        clip_url: main?.url ?? null,
        berry,
        spawns,
        clips,
      });
    } else if (i < recipe.cleared + recipe.tried) {
      const attempts = 1 + Math.floor(rng() * 4);
      const deaths = Math.floor(rng() * 3);
      rooms.push({
        name: r.name,
        bounds: r.bounds,
        state: 'tried',
        attempts,
        deaths,
        order: null,
        heart: false,
        clip_url: null,
        berry: false,
        spawns: [{ rx: 0.5, ry: 0.913 }],
        clips: [],
      });
    } else {
      rooms.push({
        name: r.name,
        bounds: r.bounds,
        state: 'unvisited',
        attempts: 0,
        deaths: 0,
        order: null,
        heart: false,
        clip_url: null,
        berry: false,
        spawns: [{ rx: 0.5, ry: 0.913 }],
        clips: [],
      });
    }
  }

  const visits: ProjectVisit[] = [];
  chain.forEach((name, order) => {
    const room = rooms.find((r) => r.name === name);
    const clip = room?.clips.find((c) => c.order === order) ?? null;
    if (!clip) return;
    visits.push({
      room: name,
      order,
      status: 'done',
      nodes: clip.route.map((n) => ({ ...n })),
      spliced: clip.spliced,
      pieces: clip.pieces.length,
    });
  });

  return {
    map_key: recipe.map_key,
    title: recipe.title,
    area_sid: recipe.area_sid,
    mode: recipe.mode,
    map: {
      bounds: mapBounds,
      start: rooms[0]?.name ?? null,
      strawberries_total: recipe.totalStrawberries,
    },
    rooms,
    chain,
    visits,
    forward_path,
    sessions: [recipe.sessionId],
    warnings: [],
    render_custom: false,
  };
}

function mkSessions(): SessionInfo[] {
  const now = Date.now();
  const iso = (msAgo: number) => new Date(now - msAgo).toISOString();
  return [
    {
      id: '20261216-213000',
      map_key: MAIN_MAP_KEY,
      title: MAIN_TITLE,
      started_iso: iso(14 * 60 * 1000 + 12_000),
      status: 'recording',
      complete: false,
      has_film: false,
      rooms: 24,
      has_cutlist: false,
      analyzing: false,
      analyze_error: null,
      merged: false,
      isolated: false,
    },
    {
      id: '20261216-204512',
      map_key: MAIN_MAP_KEY,
      title: MAIN_TITLE,
      started_iso: iso(48 * 60 * 1000),
      status: 'stopped',
      complete: true,
      has_film: true,
      rooms: 18,
      has_cutlist: true,
      analyzing: false,
      analyze_error: null,
      merged: false,
      isolated: false,
    },
    {
      id: '20261216-193845',
      map_key: MAIN_MAP_KEY,
      title: MAIN_TITLE,
      started_iso: iso(95 * 60 * 1000),
      status: 'stopped',
      complete: false,
      has_film: false,
      rooms: 12,
      has_cutlist: false,
      analyzing: false,
      analyze_error: '示例：上次自动分析失败（mock）',
      merged: false,
      isolated: false,
    },
    {
      id: '20261215-221033',
      map_key: MAIN_MAP_KEY,
      title: MAIN_TITLE,
      started_iso: iso(17 * 3600 * 1000),
      status: 'crashed',
      complete: false,
      has_film: false,
      rooms: 7,
      has_cutlist: false,
      analyzing: false,
      analyze_error: null,
      merged: false,
      isolated: false,
    },
    {
      id: '20261214-193012',
      map_key: ALT_MAP_KEY,
      title: ALT_TITLE,
      started_iso: iso(2 * 24 * 3600 * 1000),
      status: 'stopped',
      complete: true,
      has_film: true,
      rooms: 9,
      has_cutlist: true,
      analyzing: false,
      analyze_error: null,
      merged: false,
      isolated: false,
    },
    {
      id: '20261214-191240',
      map_key: ALT_MAP_KEY,
      title: ALT_TITLE,
      started_iso: iso(2 * 24 * 3600 * 1000 + 18 * 60 * 1000),
      status: 'stopped',
      complete: false,
      has_film: false,
      rooms: 4,
      has_cutlist: false,
      analyzing: false,
      analyze_error: null,
      merged: false,
      isolated: false,
    },
    {
      id: '20261217-101500',
      map_key: MAIN_MAP_KEY,
      title: MAIN_TITLE,
      started_iso: iso(26 * 60 * 1000),
      status: 'stopped',
      complete: false,
      has_film: false,
      rooms: 1,
      has_cutlist: true,
      analyzing: false,
      analyze_error: null,
      merged: false,
      isolated: true,
    },
    {
      id: '20261217-102000',
      map_key: MAIN_MAP_KEY,
      title: MAIN_TITLE,
      started_iso: iso(36 * 60 * 1000),
      status: 'stopped',
      complete: false,
      has_film: false,
      rooms: 1,
      has_cutlist: true,
      analyzing: false,
      analyze_error: null,
      merged: true,
      isolated: false,
    },
  ];
}


/**
 * v3 真实样例地图（主 mock 项目）：
 * chain = 01 → 02 → 03 → 04 → 04b → 04 → 05 → 06 → 07 → 08
 * - 04 两次到访（段号 4 / 6；首段含检查点且 spliced 2 段）；
 * - 04b 单出口折返（X → 04b → X，段号 5）；
 * - 05 有检查点但未拼接（进入成功尝试内到达，spliced=false / checkpoint_count=1）；
 * - 08 吃心收尾（无 exit，线收在 ❤ 中心）；
 * - 02 / 08 有未踩到的额外出生点（空心小点）；02b / 05b 为练习中、09 未到达（地图排除，02b 作为当前房显示）。
 */
function buildV3SampleProject(): ProjectState {
  const P = '1-Beginner/';
  const nm = (s: string) => `${P}${s}`;
  const baseUrl = `/files/${MAIN_MAP_KEY}/20261216-213000/clips`;
  const chainShort = ['01', '02', '03', '04', '04b', '04', '05', '06', '07', '08'];
  const chain = chainShort.map(nm);

  const node = (
    kind: string,
    rx: number,
    ry: number,
    t: number,
    idx: number | null = null,
  ): VisitNode => ({ kind, idx, x: null, y: null, rx, ry, t });

  const nodeSpecs: Record<number, VisitNode[]> = {
    0: [node('enter', 0.5, 0.91304, 12.5, 0), node('exit', 0.95, 0.5, 20.9)],
    1: [node('enter', 0.5, 0.91304, 22.7, 0), node('exit', 0.95, 0.5, 31.7)],
    2: [node('enter', 0.5, 0.91304, 33.2, 0), node('exit', 0.95, 0.5, 42.8)],
    3: [
      node('enter', 0.5, 0.91304, 44.3, 0),
      node('checkpoint', 0.06667, 0.91304, 49.0, 1),
      node('exit', 0.2, 0.97, 56.4),
    ],
    4: [node('enter', 0.5, 0.08, 57.9, 0), node('exit', 0.5, 0.13, 64.0)],
    5: [node('enter', 0.06667, 0.91304, 65.4, 1), node('exit', 0.95, 0.5, 73.3)],
    6: [
      node('enter', 0.5, 0.91304, 74.7, 0),
      node('checkpoint', 0.06667, 0.25, 80.2, 1),
      node('exit', 0.95, 0.5, 84.1),
    ],
    7: [node('enter', 0.5, 0.91304, 85.6, 0), node('exit', 0.5, 0.95, 92.9)],
    8: [node('enter', 0.5, 0.08, 94.3, 0), node('exit', 0.95, 0.5, 103.9)],
    9: [node('enter', 0.5, 0.91304, 105.3, 0)],
  };

  const starts = [12.4, 22.6, 33.1, 44.2, 57.8, 65.3, 74.6, 85.5, 94.2, 105.2];
  const ends = [21.0, 31.8, 42.9, 56.5, 64.1, 73.4, 84.2, 93.0, 104.0, 114.8];
  const labelByOrder: Record<number, string> = {
    0: '首次通过',
    1: '首次通过',
    2: '首次通过 · 带草莓',
    3: '首次通过（检查点拼接）',
    4: '折返通过',
    5: '折返后再通过',
    6: '首次通过',
    7: '首次通过',
    8: '首次通过 · 带草莓',
    9: '吃心通关',
  };

  const clipsByOrder: RoomClip[] = chainShort.map((shortName, i) => {
    const start = starts[i];
    const end = ends[i];
    const berry = i === 2 || i === 8;
    const heart = i === 9;
    const padOrder = String(i).padStart(3, '0');
    const passSuffix = i === 5 ? '_p2' : '';
    const berrySuffix = berry ? '_berry' : '';
    const route = nodeSpecs[i].map((n) => ({ ...n }));
    let pieces: ClipPiece[];
    if (i === 3) {
      const midEnd = round1(start + (end - start) * 0.42);
      const secondStart = round1(midEnd + 0.8);
      pieces = [
        { start, end: midEnd },
        { start: secondStart, end },
      ];
    } else {
      pieces = [{ start, end }];
    }
    return {
      id: `c${padOrder}_${shortName}${passSuffix}`,
      kind: heart ? 'heart' : berry ? 'berry_clear' : 'clear',
      label: labelByOrder[i] ?? '通过',
      url: `${baseUrl}/${padOrder}_${shortName}${berrySuffix}${passSuffix}.mp4`,
      start,
      end,
      order: i,
      in_film: true,
      berry,
      entry: i > 0 ? chain[i - 1] : null,
      exit: i < chain.length - 1 ? chain[i + 1] : null,
      route,
      pieces,
      spliced: pieces.length > 1,
      checkpoint_count: route.filter((n) => n.kind === 'checkpoint').length,
    };
  });

  const failClip = (
    shortName: string,
    tag: string,
    start: number,
    end: number,
  ): RoomClip => ({
    id: `x${tag}_${shortName}`,
    kind: 'berry_fail',
    label: '草莓后失败',
    url: `${baseUrl}/extra_${tag}_${shortName}_berryfail.mp4`,
    start,
    end,
    order: null,
    in_film: false,
    berry: true,
    entry: null,
    exit: null,
    route: [],
    pieces: [{ start, end }],
    spliced: false,
    checkpoint_count: 0,
  });

  const SP_BOTTOM: RoomSpawn = { rx: 0.5, ry: 0.91304 };
  const S02: RoomSpawn[] = [
    { rx: 0.5, ry: 0.91304 },
    { rx: 0.9, ry: 0.18 },
  ];
  const S04: RoomSpawn[] = [
    { rx: 0.5, ry: 0.91304 },
    { rx: 0.06667, ry: 0.91304 },
  ];
  const S05: RoomSpawn[] = [
    { rx: 0.5, ry: 0.91304 },
    { rx: 0.06667, ry: 0.25 },
  ];
  const S08: RoomSpawn[] = [
    { rx: 0.5, ry: 0.91304 },
    { rx: 0.1, ry: 0.15 },
  ];

  const B01: Bounds = { x: 0, y: 0, w: 320, h: 184 };
  const B02: Bounds = { x: 420, y: 0, w: 320, h: 184 };
  const B02B: Bounds = { x: 420, y: 300, w: 320, h: 184 };
  const B03: Bounds = { x: 840, y: 0, w: 360, h: 184 };
  const B04: Bounds = { x: 1260, y: 0, w: 480, h: 184 };
  const B04B: Bounds = { x: 1260, y: 320, w: 360, h: 184 };
  const B05: Bounds = { x: 1880, y: 0, w: 360, h: 184 };
  const B05B: Bounds = { x: 1880, y: 340, w: 300, h: 180 };
  const B06: Bounds = { x: 2360, y: 0, w: 320, h: 184 };
  const B07: Bounds = { x: 2360, y: 340, w: 380, h: 230 };
  const B08: Bounds = { x: 2800, y: 340, w: 400, h: 280 };
  const B09: Bounds = { x: 2800, y: 760, w: 300, h: 180 };

  const fail03 = failClip('03', '03', 43.4, 47.1);
  const fail07 = failClip('07', '07', 104.4, 108.9);

  const candidateFrom = (
    src: RoomClip,
    id: string,
    label: string,
    start: number,
    end: number,
  ): RoomClip => ({
    ...src,
    id,
    kind: 'clear',
    label,
    url: `${baseUrl}/extra_${id}.mp4`,
    start,
    end,
    order: null,
    in_film: false,
    berry: false,
    entry: null,
    exit: null,
    route: src.route.map((n) => ({ ...n })),
    pieces: [{ start, end }],
    spliced: false,
    checkpoint_count: src.route.filter((n) => n.kind === 'checkpoint').length,
  });
  const cand04 = candidateFrom(clipsByOrder[3], 'x04_cand_04', '候选片段 · 检查点重试', 48.2, 55.1);
  const cand05 = candidateFrom(clipsByOrder[6], 'x05_cand_05', '候选片段 · 备用通过', 76.4, 86.0);

  const rooms: ProjectRoom[] = [
    {
      name: nm('01'),
      bounds: B01,
      state: 'cleared',
      attempts: 1,
      deaths: 0,
      order: 0,
      heart: false,
      clip_url: clipsByOrder[0].url,
      berry: false,
      spawns: [SP_BOTTOM],
      clips: [clipsByOrder[0]],
    },
    {
      name: nm('02'),
      bounds: B02,
      state: 'cleared',
      attempts: 1,
      deaths: 0,
      order: 1,
      heart: false,
      clip_url: clipsByOrder[1].url,
      berry: false,
      spawns: S02,
      clips: [clipsByOrder[1]],
    },
    {
      name: nm('02b'),
      bounds: B02B,
      state: 'tried',
      attempts: 3,
      deaths: 2,
      order: null,
      heart: false,
      clip_url: null,
      berry: false,
      spawns: [SP_BOTTOM],
      clips: [],
    },
    {
      name: nm('03'),
      bounds: B03,
      state: 'cleared',
      attempts: 2,
      deaths: 1,
      order: 2,
      heart: false,
      clip_url: clipsByOrder[2].url,
      berry: true,
      spawns: [SP_BOTTOM],
      clips: [clipsByOrder[2], fail03],
    },
    {
      name: nm('04'),
      bounds: B04,
      state: 'cleared',
      attempts: 3,
      deaths: 2,
      order: 3,
      heart: false,
      clip_url: clipsByOrder[3].url,
      berry: false,
      spawns: S04,
      clips: [clipsByOrder[3], clipsByOrder[5], cand04],
    },
    {
      name: nm('04b'),
      bounds: B04B,
      state: 'cleared',
      attempts: 1,
      deaths: 0,
      order: 4,
      heart: false,
      clip_url: clipsByOrder[4].url,
      berry: false,
      spawns: [{ rx: 0.5, ry: 0.08 }],
      clips: [clipsByOrder[4]],
    },
    {
      name: nm('05'),
      bounds: B05,
      state: 'cleared',
      attempts: 2,
      deaths: 0,
      order: 6,
      heart: false,
      clip_url: clipsByOrder[6].url,
      berry: false,
      spawns: S05,
      clips: [clipsByOrder[6], cand05],
    },
    {
      name: nm('05b'),
      bounds: B05B,
      state: 'tried',
      attempts: 2,
      deaths: 1,
      order: null,
      heart: false,
      clip_url: null,
      berry: false,
      spawns: [SP_BOTTOM],
      clips: [],
    },
    {
      name: nm('06'),
      bounds: B06,
      state: 'cleared',
      attempts: 1,
      deaths: 0,
      order: 7,
      heart: false,
      clip_url: clipsByOrder[7].url,
      berry: false,
      spawns: [SP_BOTTOM],
      clips: [clipsByOrder[7]],
    },
    {
      name: nm('07'),
      bounds: B07,
      state: 'cleared',
      attempts: 2,
      deaths: 1,
      order: 8,
      heart: false,
      clip_url: clipsByOrder[8].url,
      berry: true,
      spawns: [{ rx: 0.5, ry: 0.08 }],
      clips: [clipsByOrder[8], fail07],
    },
    {
      name: nm('08'),
      bounds: B08,
      state: 'cleared',
      attempts: 1,
      deaths: 0,
      order: 9,
      heart: true,
      clip_url: clipsByOrder[9].url,
      berry: false,
      spawns: S08,
      clips: [clipsByOrder[9]],
    },
    {
      name: nm('09'),
      bounds: B09,
      state: 'unvisited',
      attempts: 0,
      deaths: 0,
      order: null,
      heart: false,
      clip_url: null,
      berry: false,
      spawns: [SP_BOTTOM],
      clips: [],
    },
  ];

  const allBounds = unionBounds(rooms.map((r) => r.bounds));
  const pad = 150;
  const mapBounds: Bounds = {
    x: allBounds.x - pad,
    y: allBounds.y - pad,
    w: allBounds.w + pad * 2,
    h: allBounds.h + pad * 2,
  };

  const forward_path: ForwardNode[] = [];
  const seen = new Set<string>();
  for (const name of chain) {
    if (seen.has(name)) continue;
    seen.add(name);
    forward_path.push({ room: name, loop: false });
  }
  for (const fp of forward_path) {
    for (let i = 1; i < chain.length - 1; i++) {
      if (chain[i] === fp.room && chain[i - 1] === chain[i + 1]) {
        fp.loop = true;
        break;
      }
    }
  }

  const visits: ProjectVisit[] = chain.map((roomName, order) => {
    const clip = clipsByOrder[order];
    return {
      room: roomName,
      order,
      status: 'done',
      nodes: clip.route.map((n) => ({ ...n })),
      spliced: clip.spliced,
      pieces: clip.pieces.length,
    };
  });

  return {
    map_key: MAIN_MAP_KEY,
    title: MAIN_TITLE,
    area_sid: MAIN_AREA_SID,
    mode: 0,
    map: {
      bounds: mapBounds,
      start: rooms[0]?.name ?? null,
      strawberries_total: 5,
    },
    rooms,
    chain,
    visits,
    forward_path,
    sessions: ['20261216-213000'],
    warnings: [],
    render_custom: false,
  };
}

const mainProject = buildV3SampleProject();

const altProject = buildProject({
  map_key: ALT_MAP_KEY,
  title: ALT_TITLE,
  area_sid: ALT_AREA_SID,
  mode: 0,
  prefix: '',
  words: ALT_WORDS,
  seed: 0xf0e5,
  cleared: 6,
  tried: 2,
  heartAt: 5,
  sessionId: '20261214-193012',
  offsetX: -200,
  loopAt: 2,
  berryIdx: [2],
  totalStrawberries: 3,
});

function sessionsFor(mapKey: string): string[] {
  return mkSessions()
    .filter((s) => s.map_key === mapKey)
    .map((s) => s.id);
}

export function getMockProject(mapKey: string): ProjectState {
  const src = mapKey === ALT_MAP_KEY ? altProject : mainProject;
  return {
    ...src,
    rooms: src.rooms.map((r) => ({
      ...r,
      bounds: { ...r.bounds },
      spawns: r.spawns.map((s) => ({ ...s })),
      clips: r.clips.map((c) => ({
        ...c,
        route: c.route.map((n) => ({ ...n })),
        pieces: c.pieces.map((p) => ({ ...p })),
      })),
    })),
    map: src.map ? { ...src.map, bounds: { ...src.map.bounds } } : null,
    chain: [...src.chain],
    visits: src.visits.map((v) => ({
      ...v,
      nodes: v.nodes.map((n) => ({ ...n })),
    })),
    forward_path: src.forward_path.map((f) => ({ ...f })),
    sessions: sessionsFor(mapKey ?? ''),
    warnings: [...src.warnings],
  };
}

export function createMockState(): StateTree {
  const state = createEmptyState();
  const project = getMockProject(MAIN_MAP_KEY);
  const liveRoom =
    project.rooms.find((r) => shortRoomName(r.name) === '02b') ??
    project.rooms.find((r) => r.state === 'tried') ??
    project.rooms[0];
  // 默认选中折返草莓支线房（含多片段），便于直接审阅片段列表与 loop/草莓标记
  const loopNode = project.forward_path.find((f) => f.loop) ?? null;
  const loopRoom = loopNode ? project.rooms.find((r) => r.name === loopNode.room && r.clips.length > 0) : null;
  const selectedName = loopRoom?.name ?? project.rooms[3]?.name ?? null;
  const selected = project.rooms.find((r) => r.name === selectedName) ?? null;

  state.app = { version: '0.1.0-mock', out_root: 'C:\\Celeste\\videos', port: 8765 };
  state.settings = {
    software_root: 'C:\\Celeste',
    out_root: 'C:\\Celeste\\videos',
    ledger_root: 'C:\\Celeste\\ClearCut',
    out_root_default: 'C:\\Celeste\\videos',
    ledger_root_default: 'C:\\Celeste\\ClearCut',
    recording: true,
  };
  state.recorder = {
    state: 'recording',
    obs: { connected: true, error: null },
    celeste: { running: true },
    current: {
      session_id: '20261216-213000',
      map_key: MAIN_MAP_KEY,
      title: MAIN_TITLE,
      area_sid: MAIN_AREA_SID,
      started_ms: Date.now() - 754_000,
      elapsed_s: 754,
    },
    disk_free_bytes: 128 * 1024 ** 3,
    disk_low: false,
  };
  state.game = {
    in_map: true,
    in_hub: false,
    room: liveRoom?.name ?? null,
    map: MAIN_TITLE,
    attempt: 3,
    deaths: 2,
  };
  state.project = project;
  state.session_list = mkSessions();
  state.selection = { room: selectedName };
  const selectedClip = selected?.clips.find((c) => c.url === selected.clip_url) ?? null;
  state.player = {
    room: selectedName,
    url: selected?.clip_url ?? null,
    playing: false,
    duration: selectedClip ? Math.max(0, selectedClip.end - selectedClip.start) : selected ? 41.6 : 0,
    time: 12.4,
  };
  state.export = { status: 'idle', progress: 0, message: '', output: null, error: null };
  state.plugins = [];
  return state;
}

function clone<T>(v: T): T {
  return JSON.parse(JSON.stringify(v)) as T;
}

export interface MockCommandResult {
  ok: boolean;
  result?: unknown;
  error?: string;
  state?: StateTree;
}

/** 纯同步的 mock 命令模拟；export.film 由 store 单独以计时器模拟进度。 */
export function mockCommand(state: StateTree, name: string, args: Record<string, unknown> = {}): MockCommandResult {
  const next = clone(state);
  const now = new Date();
  const pad = (n: number) => (n < 10 ? `0${n}` : String(n));
  const newSessionId = `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(
    now.getHours(),
  )}${pad(now.getMinutes())}${pad(now.getSeconds())}`;

  switch (name) {
    case 'recorder.arm': {
      if (next.recorder.state === 'recording') return { ok: true, result: { state: 'recording' } };
      next.recorder.state = 'armed';
      next.recorder.obs.error = null;
      if (next.game.in_map && !next.game.in_hub && next.project.map_key) {
        const sessionId = newSessionId;
        next.recorder.state = 'recording';
        next.recorder.current = {
          session_id: sessionId,
          map_key: next.project.map_key,
          title: next.project.title ?? '',
          area_sid: next.project.area_sid ?? undefined,
          started_ms: Date.now(),
          elapsed_s: 0,
        };
        next.project.sessions = [sessionId, ...next.project.sessions.filter((s) => s !== sessionId)];
        if (!next.session_list.some((s) => s.id === sessionId)) {
          next.session_list = [
            {
              id: sessionId,
              map_key: next.project.map_key,
              title: next.project.title ?? '',
              started_iso: now.toISOString(),
              status: 'recording',
              complete: false,
              has_film: false,
              rooms: next.project.rooms.filter((r) => r.state === 'cleared').length,
              has_cutlist: false,
              analyzing: false,
              analyze_error: null,
              merged: false,
              isolated: false,
            },
            ...next.session_list,
          ];
        }
      }
      next.settings.recording = next.recorder.state === 'recording';
      return { ok: true, result: { state: next.recorder.state }, state: next };
    }
    case 'recorder.disarm': {
      next.recorder.state = 'idle';
      next.recorder.current = null;
      next.settings.recording = false;
      next.session_list = next.session_list.map((s) =>
        s.status === 'recording' ? { ...s, status: 'stopped' } : s,
      );
      return { ok: true, result: { state: 'idle' }, state: next };
    }
    case 'recorder.status':
      return { ok: true, result: { state: next.recorder.state } };
    case 'project.select': {
      const key = typeof args.map_key === 'string' ? args.map_key : '';
      if (key !== MAIN_MAP_KEY && key !== ALT_MAP_KEY) {
        return { ok: false, error: `mock: 未知项目 ${key}` };
      }
      next.project = getMockProject(key);
      next.selection = { room: null };
      next.player = { room: null, url: null, playing: false, duration: 0, time: 0 };
      return { ok: true, result: { map_key: key }, state: next };
    }
    case 'session.open': {
      const id = typeof args.id === 'string' ? args.id : '';
      const sess = next.session_list.find((s) => s.id === id);
      if (!sess) return { ok: false, error: `mock: 未知场次 ${id}` };
      next.project = getMockProject(sess.map_key);
      next.selection = { room: null };
      next.player = { room: null, url: null, playing: false, duration: 0, time: 0 };
      return { ok: true, result: { id, map_key: sess.map_key }, state: next };
    }
    case 'rooms.select': {
      const roomName = typeof args.room === 'string' ? args.room : '';
      const clipId = typeof args.clip === 'string' ? args.clip : '';
      const room = next.project.rooms.find((r) => r.name === roomName);
      if (!room) return { ok: false, error: `mock: 未知房间 ${roomName}` };
      const clip = clipId ? room.clips.find((c) => c.id === clipId) : undefined;
      if (clipId && !clip) return { ok: false, error: `mock: 未知片段 ${clipId}` };
      const url = clip ? clip.url : room.clip_url;
      const duration = clip ? Math.max(0, clip.end - clip.start) : url ? 41.6 : 0;
      next.selection = { room: roomName };
      next.player = {
        room: roomName,
        url,
        playing: false,
        duration,
        time: 0,
      };
      return {
        ok: true,
        result: clip ? { room: roomName, clip: clip.id } : { room: roomName },
        state: next,
      };
    }
    case 'rooms.deselect': {
      next.selection = { room: null };
      next.player = { room: null, url: null, playing: false, duration: 0, time: 0 };
      return { ok: true, result: {}, state: next };
    }
    case 'rooms.delete': {
      const roomName = typeof args.room === 'string' ? args.room : '';
      if (!roomName) return { ok: false, error: 'mock: 缺少房间名' };
      if (next.recorder.state === 'recording') return { ok: false, error: '录制中不能删除' };
      const room = next.project.rooms.find((r) => r.name === roomName);
      if (!room) return { ok: false, error: `mock: 未知房间 ${roomName}` };
      const filesRemoved = room.clips.length;
      const sessionsTouched = next.project.sessions.length;
      const oldChain = next.project.chain;
      const newChain = oldChain.filter((n) => n !== roomName);
      const orderMap = new Map<number, number>();
      let cursor = 0;
      oldChain.forEach((n, oldIdx) => {
        if (n === roomName) return;
        orderMap.set(oldIdx, cursor++);
      });

      // 房间本身保留，恢复为未到达
      room.state = 'unvisited';
      room.order = null;
      room.heart = false;
      room.clip_url = null;
      room.berry = false;
      room.attempts = 0;
      room.deaths = 0;
      room.clips = [];
      room.spawns = [];
      next.project.chain = newChain;

      // 其它房间重排 order，并同步片段的段序 / 前后衔接
      for (const r of next.project.rooms) {
        if (r.name === roomName) continue;
        const firstIdx = newChain.indexOf(r.name);
        r.order = firstIdx >= 0 ? firstIdx : null;
        for (const c of r.clips) {
          if (c.order === null) continue;
          const mapped = orderMap.get(c.order);
          if (mapped === undefined) {
            c.order = null;
            c.in_film = false;
            c.entry = null;
            c.exit = null;
          } else {
            c.order = mapped;
            c.entry = mapped > 0 ? newChain[mapped - 1] : null;
            c.exit = mapped < newChain.length - 1 ? newChain[mapped + 1] : null;
          }
        }
      }

      // 删除该房 visits，重排其余 visit 的 order
      const visits: ProjectVisit[] = [];
      for (const v of next.project.visits) {
        if (v.room === roomName) continue;
        if (v.order === null) continue;
        const mapped = orderMap.get(v.order);
        if (mapped === undefined) continue;
        visits.push({ ...v, order: mapped });
      }
      visits.sort((a, b) => (a.order ?? 0) - (b.order ?? 0));
      next.project.visits = visits;

      // 重新计算前进方向（去重 + 折返 loop 判定）
      const forward_path: ForwardNode[] = [];
      const seenFp = new Set<string>();
      for (const n of newChain) {
        if (seenFp.has(n)) continue;
        seenFp.add(n);
        forward_path.push({ room: n, loop: false });
      }
      for (const fp of forward_path) {
        for (let i = 1; i < newChain.length - 1; i++) {
          if (newChain[i] === fp.room && newChain[i - 1] === newChain[i + 1]) {
            fp.loop = true;
            break;
          }
        }
      }
      next.project.forward_path = forward_path;
      if (next.project.map && next.project.map.start === roomName) {
        next.project.map.start = newChain[0] ?? null;
      }

      if (next.selection.room === roomName || next.player.room === roomName) {
        next.selection = { room: null };
        next.player = { room: null, url: null, playing: false, duration: 0, time: 0 };
      }
      return {
        ok: true,
        result: {
          room: roomName,
          map_key: next.project.map_key,
          sessions_touched: sessionsTouched,
          files_removed: filesRemoved,
        },
        state: next,
      };
    }
    case 'project.delete': {
      const mapKey = typeof args.map_key === 'string' ? args.map_key : '';
      if (!mapKey) return { ok: false, error: 'mock: 缺少 map_key' };
      if (next.recorder.state === 'recording') return { ok: false, error: '录制中不能删除' };
      const before = next.session_list.length;
      next.session_list = next.session_list.filter((s) => s.map_key !== mapKey);
      const sessionsRemoved = before - next.session_list.length;
      if (next.project.map_key === mapKey) {
        const remainingKeys = [...new Set(next.session_list.map((s) => s.map_key))];
        const nextKey = remainingKeys.find((k) => MOCK_PROJECT_KEYS.includes(k)) ?? null;
        next.project = nextKey ? getMockProject(nextKey) : emptyProject();
        next.selection = { room: null };
        next.player = { room: null, url: null, playing: false, duration: 0, time: 0 };
      }
      return {
        ok: true,
        result: { map_key: mapKey, sessions_removed: sessionsRemoved },
        state: next,
      };
    }
    case 'render.set_order': {
      if (next.recorder.state === 'recording') {
        return { ok: false, error: '录制中不能调整渲染顺序' };
      }
      const rawIds = args.clip_ids;
      if (!Array.isArray(rawIds)) {
        return { ok: false, error: 'mock: clip_ids 必须为数组' };
      }
      const ids = rawIds.filter((x): x is string => typeof x === 'string' && x.length > 0);
      if (ids.length !== rawIds.length) {
        return { ok: false, error: 'mock: clip_ids 含非法 id' };
      }
      if (new Set(ids).size !== ids.length) {
        return { ok: false, error: 'mock: clip_ids 含重复 id' };
      }
      const pool = new Map<string, { room: ProjectRoom; clip: RoomClip }>();
      for (const room of next.project.rooms) {
        for (const clip of room.clips) pool.set(clip.id, { room, clip });
      }
      for (const id of ids) {
        if (!pool.has(id)) return { ok: false, error: `mock: 未知片段 ${id}` };
      }
      for (const room of next.project.rooms) {
        for (const clip of room.clips) {
          clip.order = null;
          clip.in_film = false;
        }
      }
      const chain: string[] = [];
      const visits: ProjectVisit[] = [];
      ids.forEach((id, i) => {
        const found = pool.get(id)!;
        found.clip.order = i;
        found.clip.in_film = true;
        chain.push(found.room.name);
        visits.push({
          room: found.room.name,
          order: i,
          status: 'done',
          nodes: found.clip.route.map((n) => ({ ...n })),
          spliced: found.clip.spliced,
          pieces: found.clip.pieces.length,
        });
      });
      for (const room of next.project.rooms) {
        const idx = chain.indexOf(room.name);
        room.order = idx >= 0 ? idx : null;
      }
      const forward_path: ForwardNode[] = [];
      const seenFp = new Set<string>();
      for (const name of chain) {
        if (seenFp.has(name)) continue;
        seenFp.add(name);
        forward_path.push({ room: name, loop: false });
      }
      for (const fp of forward_path) {
        for (let i = 1; i < chain.length - 1; i++) {
          if (chain[i] === fp.room && chain[i - 1] === chain[i + 1]) {
            fp.loop = true;
            break;
          }
        }
      }
      next.project.chain = chain;
      next.project.visits = visits;
      next.project.forward_path = forward_path;
      next.project.render_custom = true;
      return {
        ok: true,
        result: { map_key: next.project.map_key, count: ids.length, custom: true },
        state: next,
      };
    }
    case 'render.reset': {
      if (next.recorder.state === 'recording') {
        return { ok: false, error: '录制中不能调整渲染顺序' };
      }
      const key = next.project.map_key ?? '';
      if (!key) return { ok: false, error: 'mock: 当前没有项目' };
      if (key !== MAIN_MAP_KEY && key !== ALT_MAP_KEY) {
        return { ok: false, error: `mock: 未知项目 ${key}` };
      }
      const fresh = getMockProject(key);
      fresh.sessions = [...next.project.sessions];
      next.project = fresh;
      return { ok: true, result: { map_key: key, custom: false }, state: next };
    }
    case 'player.play':
      next.player.playing = true;
      return { ok: true, result: {}, state: next };
    case 'player.pause':
      next.player.playing = false;
      return { ok: true, result: {}, state: next };
    case 'player.toggle':
      next.player.playing = !next.player.playing;
      return { ok: true, result: { playing: next.player.playing }, state: next };
    case 'player.seek': {
      const t = typeof args.time === 'number' ? args.time : 0;
      next.player.time = Math.max(0, t);
      return { ok: true, result: {}, state: next };
    }
    case 'session.analyze': {
      if (next.recorder.state === 'recording') {
        return { ok: false, error: '录制中不能分析' };
      }
      const id = typeof args.id === 'string' ? args.id : '';
      const sess = next.session_list.find((s) => s.id === id);
      if (!sess) return { ok: false, error: `mock: 未知场次 ${id}` };
      if (sess.analyzing) return { ok: false, error: '该场次正在分析中' };
      sess.has_cutlist = true;
      sess.analyzing = false;
      sess.analyze_error = null;
      return { ok: true, result: { id }, state: next };
    }
    case 'settings.get':
      return { ok: true, result: next.settings, state: next };
    case 'settings.set': {
      if (next.recorder.state === 'recording' || next.settings.recording) {
        return { ok: false, error: '录制中不能修改保存位置' };
      }
      if (typeof args.out_root === 'string') {
        const v = args.out_root.trim();
        next.settings.out_root = v || next.settings.out_root_default;
      }
      if (typeof args.ledger_root === 'string') {
        const v = args.ledger_root.trim();
        next.settings.ledger_root = v || next.settings.ledger_root_default;
      }
      next.settings.recording = false;
      next.app.out_root = next.settings.out_root;
      return { ok: true, result: next.settings, state: next };
    }
    case 'session.merge': {
      if (next.recorder.state === 'recording') {
        return { ok: false, error: '录制中不能合并场次' };
      }
      const id = typeof args.id === 'string' ? args.id : '';
      const sess = next.session_list.find((s) => s.id === id);
      if (!sess) return { ok: false, error: `找不到场次: ${id}` };
      if (sess.merged) return { ok: false, error: '该场次已合并' };
      if (!sess.isolated) return { ok: false, error: '该场次属于项目基准，无需合并' };
      sess.merged = true;
      sess.isolated = false;
      return {
        ok: true,
        result: { map_key: sess.map_key, session_id: id, merged: true },
        state: next,
      };
    }
    case 'session.unmerge': {
      if (next.recorder.state === 'recording') {
        return { ok: false, error: '录制中不能合并场次' };
      }
      const id = typeof args.id === 'string' ? args.id : '';
      const sess = next.session_list.find((s) => s.id === id);
      if (!sess) return { ok: false, error: `找不到场次: ${id}` };
      if (!sess.merged) return { ok: false, error: '该场次未合并' };
      sess.merged = false;
      sess.isolated = true;
      return {
        ok: true,
        result: { map_key: sess.map_key, session_id: id, merged: false },
        state: next,
      };
    }
    case 'session.recover': {
      if (next.recorder.state === 'recording') {
        return { ok: false, error: '录制中不能恢复扫描' };
      }
      return {
        ok: true,
        result: { recovered: 0, interrupted: 0, orphans: 0, analyzed: 0 },
        state: next,
      };
    }
    case 'view.set':
    case 'view.fit':
    case 'system.refresh':
      return { ok: true, result: {} };
    case 'plugin.reload':
      return { ok: true, result: {} };
    default:
      return { ok: false, error: `mock: 未模拟的命令 ${name}` };
  }
}

export function mockPluginFallback(): PluginInfo[] {
  return [];
}
