// 纯函数格式化 / 文本裁剪工具。

export function pad2(n: number): string {
  return n < 10 ? `0${n}` : String(n);
}

/** 秒 → mm:ss 或 h:mm:ss（用于录制计时，等宽字体显示）。 */
export function formatClock(totalSec: number): string {
  const s = Math.max(0, Math.floor(Number.isFinite(totalSec) ? totalSec : 0));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  if (h > 0) return `${h}:${pad2(m)}:${pad2(sec)}`;
  return `${pad2(m)}:${pad2(sec)}`;
}

/** 秒 → m:ss.d（播放器时间显示）。 */
export function formatPlayerTime(totalSec: number): string {
  const v = Number.isFinite(totalSec) && totalSec > 0 ? totalSec : 0;
  const m = Math.floor(v / 60);
  const s = v - m * 60;
  const sStr = s < 10 ? `0${s.toFixed(1)}` : s.toFixed(1);
  return `${m}:${sStr}`;
}

/** ISO 时间 → 本地 HH:MM:SS（带日期时附 MM-DD）。 */
export function formatIso(iso: string | null | undefined): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const now = new Date();
  const hms = `${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`;
  const sameDay =
    d.getFullYear() === now.getFullYear() && d.getMonth() === now.getMonth() && d.getDate() === now.getDate();
  return sameDay ? hms : `${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${hms}`;
}

/** Date.now() 毫秒 → HH:MM:SS。 */
export function formatLogTime(ms: number): string {
  const d = new Date(ms);
  return `${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`;
}

export function formatPercent(v: number): string {
  const n = Math.min(100, Math.max(0, Number.isFinite(v) ? v : 0));
  return `${Math.round(n)}%`;
}

/** 按像素宽度粗略截断文本，超出加省略号。 */
export function truncateToPx(text: string, maxPx: number, charPx: number): string {
  if (!text || maxPx <= 0) return '';
  const cw = Math.max(1, charPx);
  const maxChars = Math.floor(maxPx / cw);
  if (maxChars <= 0) return '';
  if (text.length <= maxChars) return text;
  if (maxChars === 1) return '…';
  return `${text.slice(0, maxChars - 1)}…`;
}

export function clamp(v: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, v));
}

export function warningText(w: unknown): string {
  if (typeof w === 'string') return w;
  if (w && typeof w === 'object') {
    const o = w as Record<string, unknown>;
    const code = typeof o.code === 'string' ? o.code : '';
    const msg = typeof o.msg === 'string' ? o.msg : typeof o.message === 'string' ? o.message : '';
    if (code && msg) return `${code}: ${msg}`;
    return msg || code || JSON.stringify(o);
  }
  return String(w);
}
