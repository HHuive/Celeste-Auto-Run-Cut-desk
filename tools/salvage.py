#!/usr/bin/env python3
# -*- coding: utf-8 -*-
r"""从「手动开始的 OBS 录制」里抢救出一场地图录像。

使用场景：忘了在控制台点「开始录制」，直接用 OBS 热键/按钮录下了整段游戏画面。
只要 Celeste Auto Run Cut desk 的 mod（内部名 ClearCut）还在正常写账本（events/*.jsonl + maps/*.json），本脚本就能把
该录像里某张图的完整过程（从进图 map_enter 到回大厅/选关）还原成一个标准场次目录：
    <out_root>/<map_key>/<session_id>/{session.json, events.jsonl, map.json, master.mkv}
并调用 cut.py analyze 生成 clips/ 与 cutlist.json；之后在控制台刷新即可看到卡片与片段。

用法：
    python tools/salvage.py --video "<视频保存目录>/raw/2026-12-16 22-55-07.mkv" \
        --video-start "2026-12-16 22:55:07.916" --map cellularAutomaton

    --video-start   OBS 日志里 "==== Recording Start ====" 那一行的时间（本机时间）。
                    （可省略：默认用视频文件创建/修改时间估算，误差可能有零点几秒）
    --map           地图 SID 或其片段（如 cellularAutomaton 或 StrawberryJam2021/1-Beginner/coffe）
    --copy          复制而不是移动 master（保留 raw 原片）；默认移动（同盘用 rename，瞬间完成）
    --no-analyze    只生成场次目录，不跑 cut.py analyze
    --out-root / --ledger 覆盖默认目录（默认 <软件目录>/videos、自动探测的 <Celeste>/ClearCut；
                    也可用环境变量 CELESTECUT_OUT / CELESTECUT_LEDGER 指定）
"""
from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
from datetime import datetime
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent


def _detect_ledger() -> str:
    env = os.environ.get("CELESTECUT_LEDGER")
    if env:
        return env
    for base in (
        r"C:\Program Files (x86)\Steam\steamapps\common\Celeste",
        r"C:\Program Files\Steam\steamapps\common\Celeste",
        r"D:\Steam\steamapps\common\Celeste",
        r"D:\SteamLibrary\steamapps\common\Celeste",
        r"C:\SteamLibrary\steamapps\common\Celeste",
    ):
        p = Path(base) / "ClearCut"
        if p.is_dir():
            return str(p)
    return str(ROOT / "ClearCut")


DEFAULT_OUT = os.environ.get("CELESTECUT_OUT") or str(ROOT / "videos")
DEFAULT_LEDGER = _detect_ledger()


def map_key(sid: str, mode: int) -> str:
    out = []
    bad_run = False
    for c in sid:
        if c.isascii() and (c.isalnum() or c in "._-"):
            out.append(c)
            bad_run = False
        else:
            if not bad_run:
                out.append("-")
                bad_run = True
    return "".join(out) + f"__m{int(mode)}"


def parse_local_iso(s: str) -> int:
    s = s.strip().replace("T", " ")
    fmts = ["%Y-%m-%d %H:%M:%S.%f", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S.%f", "%Y-%m-%dT%H:%M:%S"]
    for f in fmts:
        try:
            return int(datetime.strptime(s, f).timestamp() * 1000)
        except ValueError:
            continue
    raise SystemExit(f"--video-start 无法解析: {s!r}（示例: '2026-12-16 22:55:07.916'）")


def latest_events_file(ledger: Path) -> Path:
    ev_dir = ledger / "events"
    files = sorted(ev_dir.glob("*.jsonl"), key=lambda p: (p.stat().st_mtime, p.name))
    if not files:
        raise SystemExit(f"找不到账本 events/*.jsonl: {ev_dir}")
    return files[-1]


def load_lines(path: Path):
    lines = []
    with open(path, "r", encoding="utf-8-sig") as f:
        for raw in f:
            s = raw.strip()
            if not s:
                continue
            try:
                ev = json.loads(s)
            except Exception:
                continue
            lines.append((ev, s))
    return lines


def extract_block(lines, map_filter: str):
    """找该地图最后一次 map_enter，截取到回到大厅/选关（含）为止。"""
    target = None
    for i, (ev, _s) in enumerate(lines):
        if ev.get("type") == "map_enter" and map_filter in str(ev.get("area_sid", "")):
            target = i
    if target is None:
        raise SystemExit(f"账本里没找到匹配 {map_filter!r} 的 map_enter 事件")
    start_ev = lines[target][0]
    block = []
    end_ev = None
    for i in range(target, len(lines)):
        ev, s = lines[i]
        ty = ev.get("type")
        if i > target and ty == "map_enter":
            break  # 又进了另一张图
        block.append(s)
        if ty in ("hub_enter", "back_to_overworld"):
            end_ev = ev
            break
    return start_ev, end_ev, block


def main(argv=None):
    ap = argparse.ArgumentParser(description="从手动 OBS 录像 + Celeste Auto Run Cut desk（ClearCut）账本抢救一场地图录像")
    ap.add_argument("--video", required=True, help="OBS 录制的原始 mkv 路径")
    ap.add_argument("--video-start", default=None, help="OBS 日志 Recording Start 的本地时间")
    ap.add_argument("--map", required=True, dest="map_filter", help="地图 SID 或片段（如 cellularAutomaton）")
    ap.add_argument("--out-root", default=DEFAULT_OUT)
    ap.add_argument("--ledger", default=DEFAULT_LEDGER)
    ap.add_argument("--ledger-file", default=None, help="指定账本文件（默认取最新）")
    ap.add_argument("--copy", action="store_true", help="复制 master，保留 raw 原片")
    ap.add_argument("--no-analyze", action="store_true")
    ap.add_argument("--ffmpeg", default=None)
    args = ap.parse_args(argv)

    video = Path(args.video)
    if not video.is_file():
        raise SystemExit(f"找不到录像文件: {video}")
    ledger = Path(args.ledger)
    out_root = Path(args.out_root)
    ev_file = Path(args.ledger_file) if args.ledger_file else latest_events_file(ledger)
    lines = load_lines(ev_file)
    start_ev, end_ev, block = extract_block(lines, args.map_filter)
    if end_ev is None:
        print("[warn] 这次进入没有回到大厅/选关（可能中途退出或还在图里），仍按已到事件生成（partial）")

    sid_full = str(start_ev.get("area_sid", ""))
    mode = int(start_ev.get("mode", 0) or 0)
    title = str(start_ev.get("title") or sid_full)
    area_id = int(start_ev.get("area_id", 0) or 0)
    mk = map_key(sid_full, mode)
    start_wall = int(start_ev.get("ts"))
    stop_wall = int(end_ev.get("ts")) if end_ev else int(lines[-1][0].get("ts", start_wall))

    if args.video_start:
        video_start_ms = parse_local_iso(args.video_start)
    else:
        st = video.stat()
        video_start_ms = int(min(st.st_ctime, st.st_mtime) * 1000)
        print(f"[warn] 未给 --video-start，用文件时间估算: {video_start_ms}")
    offset_ms = start_wall - video_start_ms

    dt = datetime.fromtimestamp(start_wall / 1000.0)
    session_id = dt.strftime("%Y%m%d-%H%M%S")
    sess_dir = out_root / mk / session_id
    if sess_dir.exists():
        raise SystemExit(f"场次目录已存在: {sess_dir}")
    sess_dir.mkdir(parents=True)

    master_dst = sess_dir / "master.mkv"
    if args.copy:
        shutil.copy2(video, master_dst)
    else:
        os.replace(video, master_dst)

    map_src = ledger / "maps" / f"{mk}.json"
    if map_src.is_file():
        shutil.copy2(map_src, sess_dir / "map.json")
    else:
        print(f"[warn] 找不到 map.json: {map_src}（卡片布局要等游戏再次进这张图时导出）")

    with open(sess_dir / "events.jsonl", "w", encoding="utf-8") as f:
        f.write("\n".join(block) + "\n")

    sf = {
        "v": 1,
        "id": session_id,
        "map_key": mk,
        "area_sid": sid_full,
        "area_id": area_id,
        "mode": mode,
        "title": title,
        "status": "stopped",
        "start_wall_ms": start_wall,
        "stop_wall_ms": stop_wall,
        "offset_ms": offset_ms,
        "master": "master.mkv",
        "partial": end_ev is None,
        "room_count": 0,
        "has_film": False,
        "note": "salvaged-from-manual-obs-recording",
    }
    with open(sess_dir / "session.json", "w", encoding="utf-8") as f:
        json.dump(sf, f, ensure_ascii=False, indent=2)

    print(f"场次目录: {sess_dir}")
    print(f"  map_key      = {mk}")
    print(f"  map_enter    = {dt.isoformat()}  (ts={start_wall})")
    print(f"  stop_wall    = {datetime.fromtimestamp(stop_wall / 1000.0).isoformat()}")
    print(f"  video_start  = {datetime.fromtimestamp(video_start_ms / 1000.0).isoformat()}")
    print(f"  offset_ms    = {offset_ms}  (事件转视频时间: video_t = (ts - start_wall + offset)/1000)")
    print(f"  events       = {len(block)} 行")

    if args.no_analyze:
        print("已跳过 analyze（--no-analyze）。之后可运行: python tools/cut.py analyze \"" + str(sess_dir) + "\"")
        return 0

    cmd = [sys.executable, str(HERE / "cut.py"), "analyze", str(sess_dir)]
    if args.ffmpeg:
        cmd += ["--ffmpeg", args.ffmpeg]
    print("运行:", " ".join(cmd))
    r = subprocess.run(cmd)
    if r.returncode != 0:
        print(f"[error] cut.py analyze 失败，退出码 {r.returncode}", file=sys.stderr)
        return r.returncode
    cl = json.loads((sess_dir / "cutlist.json").read_text(encoding="utf-8-sig"))
    rooms = cl.get("rooms", [])
    print(f"analyze 完成: rooms={len(rooms)} warnings={cl.get('warnings')}")
    for rm in rooms:
        print(f"  {rm.get('order'):>2} {rm.get('room'):<10} {rm.get('start'):7.1f}s - {rm.get('end'):7.1f}s  clip={rm.get('clip')}")
    film = cl.get("film", {})
    print(f"film: start={film.get('start')} end={film.get('end')} (master_duration={cl.get('master_duration')})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
