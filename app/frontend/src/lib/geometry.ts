// 地图几何计算：
// - 房间显示名、包围盒适配、中心点、拖动偏移；
// - 通关路径（单线）：基于真实坐标的动态进出锚点（Port）→ 房间内部 Cubic Bezier 穿行 / 同侧折返弧线
//   → 跨房间连接线 + 方向箭头；未实际走过的 forward_path 候选边单独输出为低透明度细虚线。

import type { Bounds, ProjectRoom, ProjectState, ProjectVisit } from './types';
import { unionBounds } from './types';

export interface Point {
  x: number;
  y: number;
}

export interface RoomOffset {
  dx: number;
  dy: number;
}

/** 房间拖动偏移（按房间名索引，单位=地图坐标）。 */
export type RoomOffsets = Record<string, RoomOffset>;

/** 同一条边上有多个进出端口时的屏幕像素间距（端口沿该边切线方向对称分布）。 */
export const PORT_GAP_PX = 11;
/** 方向箭头：恒定屏幕尺寸（通过 unit 换算成世界坐标）。 */
const ARROW_LEN_PX = 8.5;
const ARROW_HALF_PX = 3.8;
/** 进入目标房间后，方向箭头距入口端口的屏幕距离。 */
const ENTRY_ARROW_PX = 16;
/** 跨房间连接线长于该屏幕像素时，箭头改放连接线中点；否则放在目标房间内部近入口处。 */
const CONNECTOR_ARROW_MIN_PX = 18;

function clampNum(v: number, lo: number, hi: number): number {
  return Math.min(hi, Math.max(lo, v));
}

function fmt(n: number): string {
  return (Math.round(n * 100) / 100).toString();
}

/** 地图整图包围盒（包含地图边界与偏移后的房间包围盒，缺省时用房间并集 + 留白）。 */
export function computeViewBox(project: ProjectState, offsets: RoomOffsets = {}): Bounds {
  const roomBounds = project.rooms.map((r) => effectiveBounds(r, offsets));
  let mapBounds: Bounds | null = project.map?.bounds ?? null;
  if (mapBounds && !(mapBounds.w > 0 && mapBounds.h > 0)) mapBounds = null;

  let box: Bounds | null = null;
  if (mapBounds) {
    box = { ...mapBounds };
    if (roomBounds.length > 0) box = unionBounds([box, ...roomBounds]);
  } else if (roomBounds.length > 0) {
    box = padBounds(unionBounds(roomBounds), 0.06);
  } else {
    box = { x: 0, y: 0, w: 1000, h: 1000 };
  }
  return padBounds(box, 0.045);
}

export function padBounds(b: Bounds, ratio: number): Bounds {
  const px = Math.max(12, b.w * ratio);
  const py = Math.max(12, b.h * ratio);
  return { x: b.x - px, y: b.y - py, w: b.w + px * 2, h: b.h + py * 2 };
}

export function roomCenter(r: { bounds: Bounds }): Point {
  return { x: r.bounds.x + r.bounds.w / 2, y: r.bounds.y + r.bounds.h / 2 };
}

export function offsetBounds(b: Bounds, o?: RoomOffset | null): Bounds {
  if (!o || (!o.dx && !o.dy)) return b;
  return { x: b.x + o.dx, y: b.y + o.dy, w: b.w, h: b.h };
}

export function effectiveBounds(room: ProjectRoom, offsets: RoomOffsets = {}): Bounds {
  return offsetBounds(room.bounds, offsets[room.name]);
}

export function roomCenterShifted(room: ProjectRoom, offsets: RoomOffsets = {}): Point {
  const b = effectiveBounds(room, offsets);
  return { x: b.x + b.w / 2, y: b.y + b.h / 2 };
}

/** 房间短名：取最后一个 "/" 之后（或 "_" 分段之后）的部分。 */
export function shortRoomName(name: string): string {
  if (!name) return '';
  const slash = name.lastIndexOf('/');
  const base = slash >= 0 ? name.slice(slash + 1) : name;
  return base || name;
}

/** 状态中文标签。 */
export function stateLabel(state: string): string {
  switch (state) {
    case 'cleared':
      return '已通过';
    case 'tried':
      return '练习中';
    case 'unvisited':
      return '未到达';
    default:
      return state || '未知';
  }
}

/** 生成 SVG heart 路径（size = 心形宽度，中心位于 cx,cy）。 */
export function heartPathAt(cx: number, cy: number, size: number): string {
  const p = (fx: number, fy: number) => `${fmt(cx + (fx - 0.5) * size)} ${fmt(cy + (fy - 0.47) * size)}`;
  return [
    `M ${p(0.5, 0.88)}`,
    `C ${p(0.2, 0.64)}, ${p(0.06, 0.46)}, ${p(0.06, 0.3)}`,
    `C ${p(0.06, 0.14)}, ${p(0.19, 0.06)}, ${p(0.32, 0.06)}`,
    `C ${p(0.41, 0.06)}, ${p(0.47, 0.11)}, ${p(0.5, 0.17)}`,
    `C ${p(0.53, 0.11)}, ${p(0.59, 0.06)}, ${p(0.68, 0.06)}`,
    `C ${p(0.81, 0.06)}, ${p(0.94, 0.14)}, ${p(0.94, 0.3)}`,
    `C ${p(0.94, 0.46)}, ${p(0.8, 0.64)}, ${p(0.5, 0.88)}`,
    'Z',
  ].join(' ');
}

/* ============================================================
   通关路径（单线）：数据结构
   ============================================================ */

export interface RouteVisit {
  key: string;
  room: string;
  /** 该房间在 chain 中是第几次被访问（从 0 开始） */
  visit: number;
  /** 房间内部穿行 / 折返曲线（Cubic Bezier） */
  d: string;
  rooms: string[];
  /** 曲线近似长度（世界坐标） */
  length: number;
}

export interface RouteConnector {
  key: string;
  from: string;
  to: string;
  d: string;
  rooms: string[];
}

export interface RouteArrow {
  key: string;
  points: string;
  rooms: string[];
}

export interface RouteDot {
  key: string;
  x: number;
  y: number;
  kind: 'start' | 'end';
  rooms: string[];
}

export interface RouteCandidate {
  key: string;
  from: string;
  to: string;
  d: string;
  rooms: string[];
}

export interface RoutePlan {
  /** 房间内部穿行段（每次经过房间一段；重复经过的房间各有一段） */
  visits: RouteVisit[];
  /** 相邻房间之间的连接线（跨过卡片缝隙 / 拖动后的空隙） */
  connectors: RouteConnector[];
  /** 每段换房一个方向箭头（落在连接线中点或目标房间入口附近；吃心房落在 ❤️ 前） */
  arrows: RouteArrow[];
  /** 起点 / 终点点标记 */
  dots: RouteDot[];
  /** 未实际走过的候选路径（forward_path 中不在 chain 里的相邻对） */
  candidates: RouteCandidate[];
}

type EdgeSide = 'top' | 'right' | 'bottom' | 'left';

interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

interface Port {
  room: string;
  side: EdgeSide;
  point: Point;
  rect: Rect;
  /** 指向房间内部的单位法线 */
  inward: Point;
}

interface Cubic {
  p0: Point;
  c1: Point;
  c2: Point;
  p3: Point;
}

interface PortUse {
  tIndex: number;
  kind: 'out' | 'in';
  room: string;
  side: EdgeSide;
  base: Point;
  rect: Rect;
}

/** 卡片实际矩形：与 RoomCard 一致（Bounds 在屏幕空间内缩约 1.5px）。 */
function cardRect(room: ProjectRoom, offsets: RoomOffsets, unit: number): Rect {
  const b = effectiveBounds(room, offsets);
  const u = unit > 0 ? unit : 1;
  const pad = Math.min(u * 1.5, b.w * 0.1, b.h * 0.1);
  return { x: b.x + pad, y: b.y + pad, w: Math.max(1, b.w - pad * 2), h: Math.max(1, b.h - pad * 2) };
}

function rectCenter(r: Rect): Point {
  return { x: r.x + r.w / 2, y: r.y + r.h / 2 };
}

function inwardNormal(side: EdgeSide): Point {
  switch (side) {
    case 'top':
      return { x: 0, y: 1 };
    case 'bottom':
      return { x: 0, y: -1 };
    case 'left':
      return { x: 1, y: 0 };
    case 'right':
      return { x: -1, y: 0 };
  }
}

/**
 * 从 from（房间中心）朝 to 方向射线，命中房间矩形的哪条边（动态边选择）及命中点。
 * 对于相邻/上下左右排列的房间，命中点落在两房间中心连线上，天然对齐。
 */
function exitEdge(rect: Rect, from: Point, to: Point): { side: EdgeSide; point: Point } | null {
  const dx = to.x - from.x;
  const dy = to.y - from.y;
  if (Math.hypot(dx, dy) < 1e-6) return null;
  const tx = Math.abs(dx) > 1e-9 ? rect.w / 2 / Math.abs(dx) : Infinity;
  const ty = Math.abs(dy) > 1e-9 ? rect.h / 2 / Math.abs(dy) : Infinity;
  if (tx <= ty) {
    const side: EdgeSide = dx >= 0 ? 'right' : 'left';
    return {
      side,
      point: {
        x: side === 'right' ? rect.x + rect.w : rect.x,
        y: clampNum(from.y + dy * tx, rect.y, rect.y + rect.h),
      },
    };
  }
  const side: EdgeSide = dy >= 0 ? 'bottom' : 'top';
  return {
    side,
    point: {
      x: clampNum(from.x + dx * ty, rect.x, rect.x + rect.w),
      y: side === 'bottom' ? rect.y + rect.h : rect.y,
    },
  };
}

function linePath(p1: Point, p2: Point): string {
  return `M ${fmt(p1.x)} ${fmt(p1.y)} L ${fmt(p2.x)} ${fmt(p2.y)}`;
}

function cubicPath(cb: Cubic): string {
  return `M ${fmt(cb.p0.x)} ${fmt(cb.p0.y)} C ${fmt(cb.c1.x)} ${fmt(cb.c1.y)}, ${fmt(cb.c2.x)} ${fmt(cb.c2.y)}, ${fmt(cb.p3.x)} ${fmt(cb.p3.y)}`;
}

function cubicEval(cb: Cubic, t: number): Point {
  const mt = 1 - t;
  const a = mt * mt * mt;
  const b = 3 * mt * mt * t;
  const c = 3 * mt * t * t;
  const d = t * t * t;
  return {
    x: a * cb.p0.x + b * cb.c1.x + c * cb.c2.x + d * cb.p3.x,
    y: a * cb.p0.y + b * cb.c1.y + c * cb.c2.y + d * cb.p3.y,
  };
}

function cubicDir(cb: Cubic, t: number): Point {
  const mt = 1 - t;
  const x =
    3 * mt * mt * (cb.c1.x - cb.p0.x) +
    6 * mt * t * (cb.c2.x - cb.c1.x) +
    3 * t * t * (cb.p3.x - cb.c2.x);
  const y =
    3 * mt * mt * (cb.c1.y - cb.p0.y) +
    6 * mt * t * (cb.c2.y - cb.c1.y) +
    3 * t * t * (cb.p3.y - cb.c2.y);
  const len = Math.hypot(x, y);
  if (len < 1e-9) {
    const bx = cb.p3.x - cb.p0.x;
    const by = cb.p3.y - cb.p0.y;
    const bl = Math.hypot(bx, by);
    return bl > 1e-9 ? { x: bx / bl, y: by / bl } : { x: 1, y: 0 };
  }
  return { x: x / len, y: y / len };
}

function cubicLength(cb: Cubic): number {
  const N = 32;
  let acc = 0;
  let prev = cb.p0;
  for (let i = 1; i <= N; i++) {
    const p = cubicEval(cb, i / N);
    acc += Math.hypot(p.x - prev.x, p.y - prev.y);
    prev = p;
  }
  return acc;
}

/** 从曲线起点沿弧长前进 dist（近似）后的点与单位切向；dist 超界时取端点。 */
function cubicPointAt(cb: Cubic, dist: number): { p: Point; dir: Point } {
  const N = 48;
  const pts: Point[] = [cb.p0];
  const lens: number[] = [0];
  let acc = 0;
  for (let i = 1; i <= N; i++) {
    const p = cubicEval(cb, i / N);
    acc += Math.hypot(p.x - pts[i - 1].x, p.y - pts[i - 1].y);
    pts.push(p);
    lens.push(acc);
  }
  const target = clampNum(dist, 0, acc);
  let i = 1;
  while (i < N && lens[i] < target) i++;
  const seg = lens[i] - lens[i - 1];
  const f = seg > 1e-9 ? (target - lens[i - 1]) / seg : 0;
  const p = {
    x: pts[i - 1].x + (pts[i].x - pts[i - 1].x) * f,
    y: pts[i - 1].y + (pts[i].y - pts[i - 1].y) * f,
  };
  const t = clampNum((i - 1 + f) / N, 0, 1);
  return { p, dir: cubicDir(cb, t) };
}

/** 以 tip 为顶点、朝 (ux,uy) 方向的小三角箭头（世界坐标多边形 points 字符串）。 */
function arrowTriangle(tip: Point, ux: number, uy: number, length: number, halfWidth: number): string {
  const bx = tip.x - ux * length;
  const by = tip.y - uy * length;
  const px = -uy;
  const py = ux;
  const ax = bx + px * halfWidth;
  const ay = by + py * halfWidth;
  const cx = bx - px * halfWidth;
  const cy = by - py * halfWidth;
  return `${fmt(tip.x)},${fmt(tip.y)} ${fmt(ax)},${fmt(ay)} ${fmt(cx)},${fmt(cy)}`;
}

function clampInside(p: Point, rect: Rect, ratio = 0.04): Point {
  const mx = rect.w * ratio;
  const my = rect.h * ratio;
  return {
    x: clampNum(p.x, rect.x + mx, rect.x + rect.w - mx),
    y: clampNum(p.y, rect.y + my, rect.y + rect.h - my),
  };
}

/* ============================================================
   房间内部穿行曲线
   ============================================================ */

/**
 * 计算房间内部从入口端口到出口端口（或吃心 ❤️ / 终点中心）的平滑三次贝塞尔曲线：
 * - 直穿（对边）：轻微向“安全侧”弯曲（竖向穿行向右拱、横向穿行向下拱），避开左上角编号/房间名；
 * - 拐角（邻边）：圆角过渡；当拐角位于左上角时增大回旋半径，让路径深入房间内部远离文字；
 * - 同侧折返（180° 掉头，如单出口草莓房 04b）：朝房间内部画 U 型回转弧线，并向右/向下偏移避开左上角；
 * - 吃心终点：曲线收束到 ❤️ 边缘。
 */
function internalCurve(
  rect: Rect,
  entry: Port | null,
  exit: Port | null,
  heartTerminal: boolean,
  u: number,
): Cubic | null {
  const center = rectCenter(rect);
  const minDim = Math.min(rect.w, rect.h);

  // 首间房：从房间中心出发（或单房吃心：无曲线）
  if (!entry) {
    if (!exit) return null;
    const start = center;
    const p3 = exit.point;
    const c1 = { x: start.x + (p3.x - start.x) * 0.45, y: start.y + (p3.y - start.y) * 0.45 };
    const c2 = { x: p3.x + exit.inward.x * minDim * 0.4, y: p3.y + exit.inward.y * minDim * 0.4 };
    return { p0: start, c1, c2, p3 };
  }

  // 吃心终点房：入口 → ❤️ 边缘
  if (heartTerminal) {
    const dx = center.x - entry.point.x;
    const dy = center.y - entry.point.y;
    const len = Math.hypot(dx, dy) || 1;
    const ux = dx / len;
    const uy = dy / len;
    const heartSize = minDim * 0.32;
    const stop = heartSize * 0.4;
    const T = { x: center.x - ux * stop, y: center.y - uy * stop };
    const L1 = Math.max(minDim * 0.24, Math.hypot(T.x - entry.point.x, T.y - entry.point.y) * 0.34);
    const c1 = { x: entry.point.x + entry.inward.x * L1, y: entry.point.y + entry.inward.y * L1 };
    const L2 = minDim * 0.2;
    const c2 = { x: T.x - ux * L2, y: T.y - uy * L2 };
    return { p0: entry.point, c1: clampInside(c1, rect, 0.02), c2: clampInside(c2, rect, 0.02), p3: T };
  }

  // 末间房（非吃心）：入口 → 房间中心终点
  if (!exit) {
    const dx = center.x - entry.point.x;
    const dy = center.y - entry.point.y;
    const len = Math.hypot(dx, dy) || 1;
    const ux = dx / len;
    const uy = dy / len;
    const L1 = Math.min(minDim * 0.32, len * 0.45);
    const L2 = Math.min(minDim * 0.2, len * 0.25);
    const c1 = { x: entry.point.x + entry.inward.x * L1, y: entry.point.y + entry.inward.y * L1 };
    const c2 = { x: center.x - ux * L2, y: center.y - uy * L2 };
    return { p0: entry.point, c1, c2, p3: center };
  }

  const a = entry.point;
  const b = exit.point;
  const n1 = entry.inward;
  const n2 = exit.inward;

  // 同侧折返 / 180° 掉头：U 型回转弧线
  if (entry.side === exit.side) {
    const vertical = entry.side === 'left' || entry.side === 'right';
    const tangent = vertical ? { x: 0, y: 1 } : { x: 1, y: 0 };
    const cross = vertical ? rect.w : rect.h; // 朝房间内部的深度
    const along = vertical ? rect.h : rect.w; // 沿边长度
    const sep = (b.x - a.x) * tangent.x + (b.y - a.y) * tangent.y;
    const dirSign = sep >= 0 ? 1 : -1;
    const depth = 0.34 * cross; // 控制点内推深度（实际拱高约 0.75 * depth）
    const shiftAmt = 0.09 * along; // 朝右 / 朝下偏移，避开左上角文字
    const splay = Math.max(Math.abs(sep) * 0.3, along * 0.055);
    let c1 = {
      x: a.x + n1.x * depth + tangent.x * (shiftAmt - dirSign * splay),
      y: a.y + n1.y * depth + tangent.y * (shiftAmt - dirSign * splay),
    };
    let c2 = {
      x: b.x + n2.x * depth + tangent.x * (shiftAmt + dirSign * splay),
      y: b.y + n2.y * depth + tangent.y * (shiftAmt + dirSign * splay),
    };
    c1 = clampInside(c1, rect, 0.02);
    c2 = clampInside(c2, rect, 0.02);
    return { p0: a, c1, c2, p3: b };
  }

  // 邻边拐角（entry.side 与 exit.side 垂直）
  const e1Vertical = entry.side === 'left' || entry.side === 'right';
  const e2Vertical = exit.side === 'left' || exit.side === 'right';
  if (e1Vertical !== e2Vertical) {
    const edgeCoord = (side: EdgeSide): number => {
      switch (side) {
        case 'left':
          return rect.x;
        case 'right':
          return rect.x + rect.w;
        case 'top':
          return rect.y;
        case 'bottom':
          return rect.y + rect.h;
      }
    };
    const corner: Point = {
      x: e1Vertical ? edgeCoord(entry.side) : edgeCoord(exit.side),
      y: e1Vertical ? edgeCoord(exit.side) : edgeCoord(entry.side),
    };
    const isTopLeft = Math.abs(corner.x - rect.x) < 1e-6 && Math.abs(corner.y - rect.y) < 1e-6;
    if (isTopLeft) {
      // 左上角拐角：控制点沿内法线推深，向房间内部回旋，远离左上角 #编号 / 房间名
      const k = 0.58 * minDim;
      const c1 = clampInside({ x: a.x + n1.x * k, y: a.y + n1.y * k }, rect, 0.03);
      const c2 = clampInside({ x: b.x + n2.x * k, y: b.y + n2.y * k }, rect, 0.03);
      return { p0: a, c1, c2, p3: b };
    }
    // 其他拐角：控制点靠近拐角并沿内法线略向内缩（贴边绕角但不压住边框），避开房间中央文字带
    const pull = 0.62;
    const inset = Math.min(minDim * 0.08, 6 * u);
    const c1 = clampInside(
      {
        x: a.x + (corner.x - a.x) * pull + n1.x * inset,
        y: a.y + (corner.y - a.y) * pull + n1.y * inset,
      },
      rect,
      0.02,
    );
    const c2 = clampInside(
      {
        x: b.x + (corner.x - b.x) * pull + n2.x * inset,
        y: b.y + (corner.y - b.y) * pull + n2.y * inset,
      },
      rect,
      0.02,
    );
    return { p0: a, c1, c2, p3: b };
  }

  // 对边直穿
  const horizontalEdges = entry.side === 'top' || entry.side === 'bottom';
  if (horizontalEdges) {
    // 竖向穿行：向右轻拱，避开左上角 #编号 / 房间名
    const L = rect.h * 0.38;
    const bias = rect.w * 0.1;
    const c1 = clampInside({ x: a.x + n1.x * L + bias, y: a.y + n1.y * L }, rect, 0.04);
    const c2 = clampInside({ x: b.x + n2.x * L + bias, y: b.y + n2.y * L }, rect, 0.04);
    return { p0: a, c1, c2, p3: b };
  }
  {
    // 横向穿行：向下轻拱，避开左上角文字
    const L = rect.w * 0.38;
    const bias = rect.h * 0.09;
    const c1 = clampInside({ x: a.x + n1.x * L, y: a.y + n1.y * L + bias }, rect, 0.04);
    const c2 = clampInside({ x: b.x + n2.x * L, y: b.y + n2.y * L + bias }, rect, 0.04);
    return { p0: a, c1, c2, p3: b };
  }
}

/* ============================================================
   构建整条通关路径
   ============================================================ */

/**
 * 按 chain（实际过关顺序，可含重复房间）构建单线通关路径：
 * 1. 每次换房 A→B：根据两房间卡片中心连线动态选择 A 的出口边与 B 的入口边；
 * 2. 同一房间同一边缘上的多个端口（重复经过 / 同边进出）沿边切线方向对称错开 PORT_GAP_PX 屏幕像素；
 * 3. 每个房间每次经过：入口端口 → 出口端口（或 ❤️ / 终点）的内部 Cubic Bezier；
 * 4. 每段换房一个方向箭头（连接线中点，或目标房间近入口处；吃心房落在 ❤️ 前）。
 * 5. forward_path 中不在 chain 里的相邻对作为“候选路径”输出（前端以低透明度细虚线 / hover 高亮渲染）。
 */
export function buildRoute(project: ProjectState, offsets: RoomOffsets = {}, unit = 1): RoutePlan {
  const empty: RoutePlan = { visits: [], connectors: [], arrows: [], dots: [], candidates: [] };
  const byName = new Map<string, ProjectRoom>();
  for (const r of project.rooms) byName.set(r.name, r);

  // 实际走过顺序：过滤不存在的房间、合并相邻同名
  const names: string[] = [];
  for (const name of project.chain) {
    if (!byName.has(name)) continue;
    if (names.length > 0 && names[names.length - 1] === name) continue;
    names.push(name);
  }
  if (names.length === 0) return empty;

  const u = unit > 0 ? unit : 1;
  const rects = new Map<string, Rect>();
  for (const r of project.rooms) rects.set(r.name, cardRect(r, offsets, u));

  /* ---------- 1. 动态边选择 + 端口收集 ---------- */
  const usesByKey = new Map<string, PortUse[]>();
  const outPorts = new Map<number, Port>();
  const inPorts = new Map<number, Port>();

  const pushUse = (use: PortUse) => {
    const key = `${use.room}|${use.side}`;
    const list = usesByKey.get(key);
    if (list) list.push(use);
    else usesByKey.set(key, [use]);
  };

  for (let t = 0; t < names.length - 1; t++) {
    const ra = rects.get(names[t])!;
    const rb = rects.get(names[t + 1])!;
    const ca = rectCenter(ra);
    const cb = rectCenter(rb);
    const ea = exitEdge(ra, ca, cb);
    const eb = exitEdge(rb, cb, ca);
    if (!ea || !eb) continue;
    pushUse({ tIndex: t, kind: 'out', room: names[t], side: ea.side, base: ea.point, rect: ra });
    pushUse({ tIndex: t, kind: 'in', room: names[t + 1], side: eb.side, base: eb.point, rect: rb });
  }

  /* ---------- 2. 同一 (房间, 边) 的端口沿切线对称错位，避免重叠 ---------- */
  for (const uses of usesByKey.values()) {
    uses.sort((x, y) => x.tIndex - y.tIndex || (x.kind === 'out' ? -1 : 1));
    const n = uses.length;
    const { rect, side } = uses[0];
    const vertical = side === 'left' || side === 'right';
    const edgeLen = vertical ? rect.h : rect.w;
    const edgeStart = vertical ? rect.y : rect.x;
    const margin = Math.min(edgeLen * 0.14, 18 * u);
    let gap = PORT_GAP_PX * u;
    if (n > 1) {
      const maxSpan = Math.max(0, edgeLen - margin * 2);
      if ((n - 1) * gap > maxSpan) gap = maxSpan / (n - 1);
    }
    const lo = edgeStart + Math.min(edgeLen * 0.1, 14 * u);
    const hi = edgeStart + edgeLen - Math.min(edgeLen * 0.1, 14 * u);
    for (let i = 0; i < n; i++) {
      const use = uses[i];
      const off = (i - (n - 1) / 2) * gap;
      const baseCoord = vertical ? use.base.y : use.base.x;
      const coord = clampNum(baseCoord + off, lo, hi);
      const point: Point = vertical ? { x: use.base.x, y: coord } : { x: coord, y: use.base.y };
      const port: Port = {
        room: use.room,
        side: use.side,
        point,
        rect: use.rect,
        inward: inwardNormal(use.side),
      };
      if (use.kind === 'out') outPorts.set(use.tIndex, port);
      else inPorts.set(use.tIndex, port);
    }
  }

  /* ---------- 3. 连接线（A 出口端口 → B 入口端口） ---------- */
  const connectors: RouteConnector[] = [];
  for (let t = 0; t < names.length - 1; t++) {
    const op = outPorts.get(t);
    const ip = inPorts.get(t);
    if (!op || !ip) continue;
    connectors.push({
      key: `conn:${t}:${names[t]}→${names[t + 1]}`,
      from: names[t],
      to: names[t + 1],
      d: linePath(op.point, ip.point),
      rooms: [names[t], names[t + 1]],
    });
  }

  /* ---------- 4. 每个房间每次经过的内部穿行曲线 ---------- */
  const visits: RouteVisit[] = [];
  const dots: RouteDot[] = [];
  const visitMeta: Array<{ cubic: Cubic | null; len: number; heartTerminal: boolean }> = [];

  for (let j = 0; j < names.length; j++) {
    const name = names[j];
    const room = byName.get(name)!;
    const rect = rects.get(name)!;
    const entry = j > 0 ? inPorts.get(j - 1) ?? null : null;
    const exit = j < names.length - 1 ? outPorts.get(j) ?? null : null;
    const heartTerminal = j === names.length - 1 && room.heart === true;
    const cb = internalCurve(rect, entry, exit, heartTerminal, u);
    const len = cb ? cubicLength(cb) : 0;
    visitMeta.push({ cubic: cb, len, heartTerminal });
    if (!cb || len < 1e-6) continue;
    const visitNo = visits.filter((v) => v.room === name).length;
    visits.push({
      key: `visit:${j}:${name}`,
      room: name,
      visit: visitNo,
      d: cubicPath(cb),
      rooms: [name],
      length: len,
    });
    if (j === 0) {
      dots.push({ key: `dot:start`, x: cb.p0.x, y: cb.p0.y, kind: 'start', rooms: [name] });
    }
    if (j === names.length - 1 && !heartTerminal) {
      dots.push({ key: `dot:end`, x: cb.p3.x, y: cb.p3.y, kind: 'end', rooms: [name] });
    }
  }

  /* ---------- 5. 方向箭头：每段换房一个，靠近目标端 ---------- */
  const arrows: RouteArrow[] = [];
  const arrowLen = ARROW_LEN_PX * u;
  const arrowHalf = ARROW_HALF_PX * u;
  for (let t = 0; t < names.length - 1; t++) {
    const op = outPorts.get(t);
    const ip = inPorts.get(t);
    if (!op || !ip) continue;
    const a = names[t];
    const b = names[t + 1];
    const connDx = ip.point.x - op.point.x;
    const connDy = ip.point.y - op.point.y;
    const connLen = Math.hypot(connDx, connDy);
    const meta = visitMeta[t + 1];

    let placed = false;
    // (a) 目标为吃心房：箭头落在曲线末端、❤️ 边缘之前
    if (meta?.cubic && meta.heartTerminal && meta.len > 1e-6) {
      const dist = Math.max(meta.len * 0.25, meta.len - 9 * u);
      const at = cubicPointAt(meta.cubic, dist);
      const tip = { x: at.p.x + at.dir.x * arrowLen * 0.5, y: at.p.y + at.dir.y * arrowLen * 0.5 };
      arrows.push({
        key: `arrow:${t}:${a}→${b}`,
        points: arrowTriangle(tip, at.dir.x, at.dir.y, arrowLen, arrowHalf),
        rooms: [a, b],
      });
      placed = true;
    }
    // (b) 连接线足够长（拖动拉开）：箭头落在连接线中点
    if (!placed && connLen >= CONNECTOR_ARROW_MIN_PX * u) {
      const mid = { x: (op.point.x + ip.point.x) / 2, y: (op.point.y + ip.point.y) / 2 };
      const dx = connDx / connLen;
      const dy = connDy / connLen;
      arrows.push({
        key: `arrow:${t}:${a}→${b}`,
        points: arrowTriangle({ x: mid.x + dx * arrowLen * 0.5, y: mid.y + dy * arrowLen * 0.5 }, dx, dy, arrowLen, arrowHalf),
        rooms: [a, b],
      });
      placed = true;
    }
    // (c) 默认：目标房间内部、入口端口后 ENTRY_ARROW_PX 屏幕像素处（贴近目标端）
    if (!placed && meta?.cubic && meta.len > 1e-6) {
      const want = ENTRY_ARROW_PX * u;
      const dist = meta.len > want * 1.6 ? want : meta.len * 0.5;
      const at = cubicPointAt(meta.cubic, dist);
      const tip = { x: at.p.x + at.dir.x * arrowLen * 0.5, y: at.p.y + at.dir.y * arrowLen * 0.5 };
      arrows.push({
        key: `arrow:${t}:${a}→${b}`,
        points: arrowTriangle(tip, at.dir.x, at.dir.y, arrowLen, arrowHalf),
        rooms: [a, b],
      });
      placed = true;
    }
    if (!placed && connLen > 1e-6) {
      const mid = { x: (op.point.x + ip.point.x) / 2, y: (op.point.y + ip.point.y) / 2 };
      arrows.push({
        key: `arrow:${t}:${a}→${b}`,
        points: arrowTriangle(mid, connDx / connLen, connDy / connLen, arrowLen, arrowHalf),
        rooms: [a, b],
      });
    }
  }

  /* ---------- 6. 候选路径：forward_path 中未实际走过的相邻对 ---------- */
  const candidates: RouteCandidate[] = [];
  const chainEdges = new Set<string>();
  for (let t = 0; t < names.length - 1; t++) chainEdges.add(`${names[t]}→${names[t + 1]}`);
  if (Array.isArray(project.forward_path) && project.forward_path.length >= 2) {
    const fp = project.forward_path.filter((n) => n && typeof n.room === 'string' && byName.has(n.room));
    const seen = new Set<string>();
    for (let i = 0; i < fp.length - 1; i++) {
      const a = fp[i].room;
      const b = fp[i + 1].room;
      if (a === b) continue;
      const key = `${a}→${b}`;
      if (chainEdges.has(key) || seen.has(key)) continue;
      seen.add(key);
      const ra = rects.get(a)!;
      const rb = rects.get(b)!;
      const ea = exitEdge(ra, rectCenter(ra), rectCenter(rb));
      const eb = exitEdge(rb, rectCenter(rb), rectCenter(ra));
      if (!ea || !eb) continue;
      candidates.push({
        key: `cand:${i}:${key}`,
        from: a,
        to: b,
        d: linePath(ea.point, eb.point),
        rooms: [a, b],
      });
    }
  }

  return { visits, connectors, arrows, dots, candidates };
}

/* ============================================================
   v3 真实坐标连续进度线（project.visits）
   ============================================================ */

export interface VisitRoutePath {
  key: string;
  visitIndex: number;
  d: string;
  rooms: string[];
}

export interface VisitRouteLink {
  key: string;
  fromVisit: number;
  toVisit: number;
  d: string;
  rooms: string[];
  visitIndices: number[];
}

export interface VisitRouteArrow {
  key: string;
  points: string;
  rooms: string[];
  visitIndices: number[];
}

export interface VisitRouteDot {
  key: string;
  x: number;
  y: number;
  kind: 'enter' | 'exit';
  visitIndex: number;
  room: string;
}

export interface VisitRouteCheckpoint {
  key: string;
  x: number;
  y: number;
  visitIndex: number;
  room: string;
  no: number;
}

export interface VisitRouteSpawn {
  key: string;
  x: number;
  y: number;
  room: string;
}

export interface VisitRoutePlan {
  paths: VisitRoutePath[];
  links: VisitRouteLink[];
  arrows: VisitRouteArrow[];
  dots: VisitRouteDot[];
  checkpoints: VisitRouteCheckpoint[];
  spawns: VisitRouteSpawn[];
}

function mapVisitPoint(rect: Rect, rx: number, ry: number, dx: number, dy = 0): Point {
  const crx = clampNum(rx, -0.05, 1.05);
  const cry = clampNum(ry, -0.05, 1.05);
  return { x: rect.x + crx * rect.w + dx, y: rect.y + cry * rect.h + dy };
}

function quadEval(a: Point, c: Point, b: Point, t: number): Point {
  const mt = 1 - t;
  return {
    x: mt * mt * a.x + 2 * mt * t * c.x + t * t * b.x,
    y: mt * mt * a.y + 2 * mt * t * c.y + t * t * b.y,
  };
}

function quadDir(a: Point, c: Point, b: Point, t: number): Point {
  const dx = 2 * (1 - t) * (c.x - a.x) + 2 * t * (b.x - c.x);
  const dy = 2 * (1 - t) * (c.y - a.y) + 2 * t * (b.y - c.y);
  const len = Math.hypot(dx, dy);
  if (len < 1e-9) {
    const bx = b.x - a.x;
    const by = b.y - a.y;
    const bl = Math.hypot(bx, by);
    return bl > 1e-9 ? { x: bx / bl, y: by / bl } : { x: 1, y: 0 };
  }
  return { x: dx / len, y: dy / len };
}

interface SmoothCurve {
  d: string;
  ctrl: Point;
  dist: number;
}

function smoothCurve(
  a: Point,
  b: Point,
  ratio: number,
  capPx: number,
  unit: number,
): SmoothCurve {
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  const dist = Math.hypot(dx, dy);
  if (dist < 1e-6) return { d: '', ctrl: a, dist: 0 };
  const nx = -dy / dist;
  const ny = dx / dist;
  const bulge = Math.sign(ratio || 1) * Math.min(dist * Math.abs(ratio), capPx * unit);
  const ctrl = { x: (a.x + b.x) / 2 + nx * bulge, y: (a.y + b.y) / 2 + ny * bulge };
  return {
    d: `M ${fmt(a.x)} ${fmt(a.y)} Q ${fmt(ctrl.x)} ${fmt(ctrl.y)} ${fmt(b.x)} ${fmt(b.y)}`,
    ctrl,
    dist,
  };
}

/**
 * 按 project.visits（真实房间坐标 + 房内复活点归一化坐标）构建一条连续进度线：
 * - 每个 Visit：enter → checkpoint… → exit（吃心终点无 exit 时收在卡片中心 ❤）；
 * - Visit 之间用平滑曲线连接，整图视觉上不断开；
 * - 同一房间多次到访时按 2~3px 屏幕像素做横向 lane 偏移，避免线重合；
 * - 检查点 = 琥珀圆点 + 序号；enter/exit = 小圆点；跨房/长段带方向箭头；
 * - 未踩到的出生点 = 淡淡空心小点（靠近已有节点时省略）。
 */
export function buildVisitRoute(
  project: ProjectState,
  visits: ProjectVisit[],
  offsets: RoomOffsets = {},
  unit = 1,
  visibleRooms?: Set<string>,
): VisitRoutePlan {
  const plan: VisitRoutePlan = {
    paths: [],
    links: [],
    arrows: [],
    dots: [],
    checkpoints: [],
    spawns: [],
  };
  const u = unit > 0 ? unit : 1;
  const byName = new Map<string, ProjectRoom>();
  for (const r of project.rooms) byName.set(r.name, r);
  const rects = new Map<string, Rect>();
  for (const r of project.rooms) rects.set(r.name, cardRect(r, offsets, u));

  const totals = new Map<string, number>();
  for (const v of visits) totals.set(v.room, (totals.get(v.room) ?? 0) + 1);
  const seen = new Map<string, number>();
  const laneGap = 2.6 * u;
  const arrowLen = 7.6 * u;
  const arrowHalf = 3.3 * u;

  interface ResolvedVisit {
    vi: number;
    room: string;
    first: Point;
    last: Point;
  }
  const resolved: ResolvedVisit[] = [];
  const markersByRoom = new Map<string, Point[]>();
  const pushMarker = (room: string, p: Point) => {
    const list = markersByRoom.get(room);
    if (list) list.push(p);
    else markersByRoom.set(room, [p]);
  };

  visits.forEach((visit, vi) => {
    const room = byName.get(visit.room);
    const rect = rects.get(visit.room);
    if (!room || !rect) return;
    const total = totals.get(visit.room) ?? 1;
    const ord = seen.get(visit.room) ?? 0;
    seen.set(visit.room, ord + 1);
    const dx = total > 1 ? (ord - (total - 1) / 2) * laneGap : 0;

    const pts: Array<{ kind: string; p: Point }> = [];
    let cpNo = 0;
    for (const node of visit.nodes) {
      const kind = node.kind || 'enter';
      const isCp = kind === 'checkpoint';
      if (isCp) cpNo += 1;
      const p = mapVisitPoint(rect, node.rx, node.ry, dx);
      pts.push({ kind, p });
      pushMarker(visit.room, p);
      if (isCp) {
        plan.checkpoints.push({
          key: `cp:${vi}:${cpNo}:${visit.room}`,
          x: p.x,
          y: p.y,
          visitIndex: vi,
          room: visit.room,
          no: cpNo,
        });
      }
    }

    const lastKind = pts.length > 0 ? pts[pts.length - 1].kind : '';
    if (room.heart && lastKind !== 'exit' && lastKind !== 'heart') {
      const c = rectCenter(rect);
      pts.push({ kind: 'heart', p: c });
      pushMarker(visit.room, c);
    }
    if (pts.length === 0) return;

    pts.forEach((pt, i) => {
      if (pt.kind === 'enter') {
        plan.dots.push({
          key: `dot:enter:${vi}:${i}`,
          x: pt.p.x,
          y: pt.p.y,
          kind: 'enter',
          visitIndex: vi,
          room: visit.room,
        });
      } else if (pt.kind === 'exit') {
        plan.dots.push({
          key: `dot:exit:${vi}:${i}`,
          x: pt.p.x,
          y: pt.p.y,
          kind: 'exit',
          visitIndex: vi,
          room: visit.room,
        });
      }
    });

    let d = '';
    for (let i = 0; i < pts.length - 1; i++) {
      const a = pts[i].p;
      const b = pts[i + 1].p;
      const sign = (vi + i) % 2 === 0 ? 1 : -1;
      const curve = smoothCurve(a, b, sign * 0.075, 8, u);
      if (!curve.d) continue;
      d += (d ? ' ' : '') + curve.d;
      if (curve.dist >= 30 * u) {
        const p = quadEval(a, curve.ctrl, b, 0.58);
        const dir = quadDir(a, curve.ctrl, b, 0.58);
        const tip = { x: p.x + dir.x * arrowLen * 0.5, y: p.y + dir.y * arrowLen * 0.5 };
        plan.arrows.push({
          key: `arrow:visit:${vi}:${i}`,
          points: arrowTriangle(tip, dir.x, dir.y, arrowLen, arrowHalf),
          rooms: [visit.room],
          visitIndices: [vi],
        });
      }
    }
    if (d) {
      plan.paths.push({
        key: `visit-path:${vi}:${visit.room}`,
        visitIndex: vi,
        d,
        rooms: [visit.room],
      });
    }
    resolved.push({
      vi,
      room: visit.room,
      first: pts[0].p,
      last: pts[pts.length - 1].p,
    });
  });

  for (let j = 0; j < resolved.length - 1; j++) {
    const a = resolved[j];
    const b = resolved[j + 1];
    const sign = j % 2 === 0 ? 1 : -1;
    const curve = smoothCurve(a.last, b.first, sign * 0.12, 16, u);
    if (!curve.d || curve.dist < 0.4 * u) continue;
    const rooms = a.room === b.room ? [a.room] : [a.room, b.room];
    plan.links.push({
      key: `visit-link:${j}:${a.room}→${b.room}`,
      fromVisit: a.vi,
      toVisit: b.vi,
      d: curve.d,
      rooms,
      visitIndices: [a.vi, b.vi],
    });
    if (curve.dist >= 5 * u) {
      const p = quadEval(a.last, curve.ctrl, b.first, 0.5);
      const dir = quadDir(a.last, curve.ctrl, b.first, 0.5);
      const tip = { x: p.x + dir.x * arrowLen * 0.5, y: p.y + dir.y * arrowLen * 0.5 };
      plan.arrows.push({
        key: `arrow:link:${j}:${a.room}→${b.room}`,
        points: arrowTriangle(tip, dir.x, dir.y, arrowLen, arrowHalf),
        rooms,
        visitIndices: [a.vi, b.vi],
      });
    }
  }

  for (const room of project.rooms) {
    if (visibleRooms && !visibleRooms.has(room.name)) continue;
    const rect = rects.get(room.name);
    if (!rect) continue;
    const markers = markersByRoom.get(room.name) ?? [];
    const placed: Point[] = [];
    room.spawns.forEach((sp, si) => {
      const p = mapVisitPoint(rect, sp.rx, sp.ry, 0);
      if (markers.some((m) => Math.hypot(m.x - p.x, m.y - p.y) <= 5.2 * u)) return;
      if (placed.some((q) => Math.hypot(q.x - p.x, q.y - p.y) <= 3 * u)) return;
      placed.push(p);
      plan.spawns.push({ key: `spawn:${room.name}:${si}`, x: p.x, y: p.y, room: room.name });
    });
  }

  return plan;
}
