#!/usr/bin/env python3
"""Unit + e2e tests for Celeste/tools/cut.py (stdlib unittest only)."""
from __future__ import annotations

import hashlib
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parents[1]
CUT_PY = TOOLS_DIR / "cut.py"
sys.path.insert(0, str(TOOLS_DIR))

import cut  # noqa: E402

T0 = 1_765_887_000_000  # arbitrary wall clock (ms) used as session start_wall_ms

FFMPEG, FFPROBE = cut.resolve_ffmpeg(None)


def mkevents(items: list[tuple[int, str, dict]]):
    out = []
    for i, (rel_ms, typ, fields) in enumerate(items, 1):
        ev = {"v": 1, "seq": i, "ts": T0 + rel_ms, "type": typ}
        ev.update(fields)
        out.append(ev)
    return out


def run_cut(*args: str, timeout: float = 300.0) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, str(CUT_PY), *args],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
    )


def write_session(
    root: Path,
    name: str,
    items: list[tuple[int, str, dict]],
    *,
    session_id: str | None = None,
    start_wall: int = T0,
    offset_ms: int = 0,
    partial: bool = False,
    master_name: str = "master.mkv",
    raw_lines: list[str] | None = None,
) -> Path:
    sd = root / name
    sd.mkdir(parents=True, exist_ok=True)
    session = {
        "v": 1,
        "id": session_id or name,
        "map_key": "TestMap__m0",
        "title": "Test Map",
        "start_wall_ms": start_wall,
        "offset_ms": offset_ms,
        "master": master_name,
        "partial": partial,
    }
    (sd / "session.json").write_text(json.dumps(session, ensure_ascii=False), encoding="utf-8")
    lines = []
    for i, (rel_ms, typ, fields) in enumerate(items, 1):
        ev = {"v": 1, "seq": i, "ts": start_wall + rel_ms, "type": typ}
        ev.update(fields)
        lines.append(json.dumps(ev, ensure_ascii=False))
    if raw_lines is not None:
        lines = raw_lines
    (sd / "events.jsonl").write_text("\n".join(lines) + ("\n" if lines else ""), encoding="utf-8")
    return sd


def analyze_mem(
    items,
    *,
    duration=100.0,
    offset_ms=0,
    fps=60,
    start_wall=T0,
    sid="s1",
    partial=False,
    checkpoint_splice=True,
    cp_tail=0.25,
):
    session = {"id": sid, "start_wall_ms": start_wall, "master": "master.mkv", "partial": partial}
    events = []
    for i, (rel_ms, typ, fields) in enumerate(items, 1):
        ev = {"v": 1, "seq": i, "ts": start_wall + rel_ms, "type": typ}
        ev.update(fields)
        events.append(ev)
    cutlist, internal = cut.build_analysis(
        session, events, duration, offset_ms, fps, [],
        checkpoint_splice=checkpoint_splice, cp_tail=cp_tail,
    )
    return cutlist, internal


def codes(cutlist: dict) -> set[str]:
    return {w["code"] for w in cutlist["warnings"]}


def ffprobe_duration(path: Path) -> float:
    """Measure media duration via cut.probe_media (ffprobe, else ffmpeg -i)."""
    info = cut.probe_media(path, ffmpeg=FFMPEG, ffprobe=FFPROBE)
    value = info.get("duration")
    if value is None:
        raise AssertionError(f"failed to measure duration of {path}: {info}")
    return float(value)


def make_master(path: Path, seconds: float = 20.0) -> None:
    cmd = [
        FFMPEG, "-y", "-hide_banner", "-loglevel", "error",
        "-f", "lavfi", "-i", f"testsrc2=size=640x360:rate=60:duration={seconds}",
        "-f", "lavfi", "-i", f"sine=frequency=440:sample_rate=48000:duration={seconds}",
        "-c:v", "libx264", "-preset", "ultrafast", "-crf", "30", "-pix_fmt", "yuv420p",
        "-c:a", "aac", "-b:a", "128k",
        "-shortest", str(path),
    ]
    res = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=180)
    if res.returncode != 0:
        raise RuntimeError(f"failed to generate test master: {res.stderr}")


class LogicTests(unittest.TestCase):
    def test_death_drop_and_room_order(self):
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (20, "room_enter", {"room": "1-A"}),
            (20, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (3020, "death", {"room": "1-A"}),
            (5020, "attempt_start", {"room": "1-A", "kind": "respawn"}),
            (8020, "room_clear", {"from": "1-A", "to": "2-B", "dir": [1, 0]}),
            (8120, "room_enter", {"room": "2-B"}),
            (8120, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (12020, "room_clear", {"from": "2-B", "to": "3-C", "dir": [1, 0]}),
            (12120, "room_enter", {"room": "3-C"}),
            (12120, "attempt_start", {"room": "3-C", "kind": "enter"}),
            (15020, "room_clear", {"from": "3-C", "to": "Finish"}),
            (15200, "hub_enter", {"hub_kind": "after_complete"}),
        ]
        cl, _ = analyze_mem(items, duration=100.0)

        self.assertEqual([r["room"] for r in cl["rooms"]], ["1-A", "2-B", "3-C"])
        self.assertEqual([r["order"] for r in cl["rooms"]], [0, 1, 2])
        a, b, c = cl["rooms"]
        self.assertAlmostEqual(a["start"], 5.02, places=6)
        self.assertAlmostEqual(a["end"], 8.12, places=6)
        self.assertEqual((a["attempts"], a["deaths"]), (2, 1))
        self.assertAlmostEqual(b["start"], 8.12, places=6)
        self.assertAlmostEqual(b["end"], 12.12, places=6)
        self.assertEqual((b["attempts"], b["deaths"]), (1, 0))
        self.assertAlmostEqual(c["start"], 12.12, places=6)
        self.assertAlmostEqual(c["end"], 15.5, places=6)
        self.assertEqual(c["clip"], "clips/002_3-C.mp4")
        self.assertEqual(a["src"], "master.mkv")
        self.assertFalse(a["complete_heart"])

        self.assertEqual(len(cl["drops"]), 1)
        d = cl["drops"][0]
        self.assertEqual(d["reason"], "death")
        self.assertAlmostEqual(d["start"], 3.12, places=6)
        self.assertAlmostEqual(d["end"], 4.87, places=6)

        self.assertAlmostEqual(cl["film"]["start"], 5.02, places=6)
        self.assertAlmostEqual(cl["film"]["end"], 15.5, places=6)
        self.assertEqual(len(cl["film"]["segments"]), 3)
        self.assertEqual(cl["film"]["segments"][0], {"src": "master.mkv", "start": 5.02, "end": 8.12})
        self.assertNotIn("no_room_clear", codes(cl))
        self.assertNotIn("missing_room_enter", codes(cl))

    def test_single_pass_no_drops_complete_heart(self):
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (10, "room_enter", {"room": "1-A"}),
            (10, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (4000, "room_clear", {"from": "1-A", "to": "2-B"}),
            (4010, "room_enter", {"room": "2-B"}),
            (4010, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (9000, "room_clear", {"from": "2-B", "to": "3-C"}),
            (9010, "room_enter", {"room": "3-C"}),
            (9010, "attempt_start", {"room": "3-C", "kind": "enter"}),
            (11000, "room_clear", {"from": "3-C", "to": "Finish"}),
            (11100, "map_complete", {"room": "3-C"}),
            (11200, "map_exit", {"room": "3-C", "reason": "complete"}),
            (11500, "hub_enter", {"hub_kind": "after_complete"}),
        ]
        cl, _ = analyze_mem(items, duration=20.0)

        self.assertEqual([r["room"] for r in cl["rooms"]], ["1-A", "2-B", "3-C"])
        a, b, c = cl["rooms"]
        self.assertAlmostEqual(a["start"], 0.01, places=6)
        self.assertAlmostEqual(a["end"], 4.01, places=6)
        self.assertAlmostEqual(b["start"], 4.01, places=6)
        self.assertAlmostEqual(b["end"], 9.01, places=6)
        self.assertAlmostEqual(c["start"], 9.01, places=6)
        self.assertAlmostEqual(c["end"], 11.8, places=6)
        # zero-seam contiguous ranges for one-pass rooms
        self.assertAlmostEqual(a["end"], b["start"], places=6)
        self.assertAlmostEqual(b["end"], c["start"], places=6)
        self.assertEqual(cl["drops"], [])
        self.assertTrue(c["complete_heart"])
        self.assertFalse(a["complete_heart"])
        self.assertFalse(b["complete_heart"])
        self.assertAlmostEqual(cl["film"]["end"], 11.8, places=6)
        self.assertEqual(cl["warnings"], [])
        self.assertFalse(cl["partial"])

    def test_warp_and_map_exit_abandon(self):
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (10, "room_enter", {"room": "1-A"}),
            (10, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (2000, "warp", {"from": "1-A", "to": "1-B", "dir": [0, 0], "reason": "zero_dir"}),
            (2005, "room_enter", {"room": "1-B"}),
            (2010, "attempt_start", {"room": "1-B", "kind": "enter"}),
            (5000, "room_clear", {"from": "1-B", "to": "1-C"}),
            (5010, "room_enter", {"room": "1-C"}),
            (5010, "attempt_start", {"room": "1-C", "kind": "enter"}),
            (7000, "map_exit", {"room": "1-C", "reason": "abandon"}),
        ]
        cl, _ = analyze_mem(items, duration=8.0)

        self.assertEqual([r["room"] for r in cl["rooms"]], ["1-B"])
        b = cl["rooms"][0]
        self.assertAlmostEqual(b["start"], 2.01, places=6)
        self.assertAlmostEqual(b["end"], 5.01, places=6)
        self.assertAlmostEqual(cl["film"]["end"], 8.0, places=6)
        self.assertTrue(cl["partial"])

        self.assertEqual(len(cl["drops"]), 2)
        self.assertEqual(cl["drops"][0]["reason"], "warp")
        self.assertAlmostEqual(cl["drops"][0]["start"], 2.0, places=6)
        self.assertAlmostEqual(cl["drops"][0]["end"], 2.01, places=6)
        self.assertEqual(cl["drops"][1]["reason"], "map_exit")
        self.assertAlmostEqual(cl["drops"][1]["start"], 7.0, places=6)
        self.assertAlmostEqual(cl["drops"][1]["end"], 8.0, places=6)

    def test_hub_enter_abandon_while_attempt_active(self):
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (10, "room_enter", {"room": "1-A"}),
            (10, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (3000, "room_clear", {"from": "1-A", "to": "2-B"}),
            (3010, "room_enter", {"room": "2-B"}),
            (3010, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (4000, "hub_enter", {"hub_kind": "collab_lobby"}),
        ]
        cl, _ = analyze_mem(items, duration=10.0)
        self.assertEqual([r["room"] for r in cl["rooms"]], ["1-A"])
        self.assertAlmostEqual(cl["rooms"][0]["end"], 3.01, places=6)
        self.assertAlmostEqual(cl["film"]["end"], 4.3, places=6)
        self.assertEqual(len(cl["drops"]), 1)
        self.assertEqual(cl["drops"][0]["reason"], "hub_enter")
        self.assertAlmostEqual(cl["drops"][0]["start"], 4.0, places=6)
        self.assertAlmostEqual(cl["drops"][0]["end"], 10.0, places=6)

    def test_state_restore_no_drop(self):
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (10, "room_enter", {"room": "1-A"}),
            (10, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (2000, "state_restore", {"room": "1-A", "source": "speedruntool"}),
            (5000, "room_clear", {"from": "1-A", "to": "2-B"}),
            (5010, "room_enter", {"room": "2-B"}),
            (5010, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (6500, "room_clear", {"from": "2-B", "to": "Finish"}),
            (7000, "hub_enter", {"hub_kind": "after_complete"}),
        ]
        cl, _ = analyze_mem(items, duration=20.0)
        self.assertEqual(cl["drops"], [])
        self.assertEqual([r["room"] for r in cl["rooms"]], ["1-A", "2-B"])
        a, b = cl["rooms"]
        self.assertAlmostEqual(a["start"], 2.0, places=6)
        self.assertAlmostEqual(a["end"], 5.01, places=6)
        self.assertEqual(a["attempts"], 2)
        self.assertEqual(a["deaths"], 0)
        self.assertAlmostEqual(b["start"], 5.01, places=6)
        self.assertAlmostEqual(b["end"], 7.3, places=6)

    def test_success_room_clear_without_prior_attempt_uses_room_enter(self):
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (500, "room_enter", {"room": "1-A"}),
            (3000, "room_clear", {"from": "1-A", "to": "2-B"}),
            (3010, "room_enter", {"room": "2-B"}),
            (5000, "hub_enter", {}),
        ]
        cl, _ = analyze_mem(items, duration=10.0)
        self.assertEqual(len(cl["rooms"]), 1)
        self.assertAlmostEqual(cl["rooms"][0]["start"], 0.5, places=6)
        self.assertAlmostEqual(cl["rooms"][0]["end"], 3.01, places=6)

    def test_same_room_multiple_traversals_kept_in_order(self):
        """同一房间多次通过（如 04 -> 04b -> 04）全部保留在成片序列里，按时间顺序。"""
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (10, "room_enter", {"room": "1-A"}),
            (10, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (4000, "room_clear", {"from": "1-A", "to": "2-B"}),
            (4010, "room_enter", {"room": "2-B"}),
            (4010, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (8000, "room_clear", {"from": "2-B", "to": "1-A"}),
            (8010, "room_enter", {"room": "1-A"}),
            (8010, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (9000, "death", {"room": "1-A"}),
            (10000, "attempt_start", {"room": "1-A", "kind": "respawn"}),
            (12000, "room_clear", {"from": "1-A", "to": "3-C"}),
            (12010, "room_enter", {"room": "3-C"}),
            (12010, "attempt_start", {"room": "3-C", "kind": "enter"}),
            (13500, "room_clear", {"from": "3-C", "to": "Finish"}),
            (14000, "hub_enter", {}),
        ]
        cl, _ = analyze_mem(items, duration=20.0)
        # segments = 每次成功通过（同一房间可出现多次）
        self.assertEqual([c["room"] for c in cl["segments"]], ["1-A", "2-B", "1-A", "3-C"])
        self.assertEqual([c["order"] for c in cl["segments"]], [0, 1, 2, 3])
        r0, r1, r2, r3 = cl["segments"]
        self.assertAlmostEqual(r0["start"], 0.01, places=6)
        self.assertAlmostEqual(r0["end"], 4.01, places=6)
        self.assertEqual((r0["entry"], r0["exit"]), (None, "2-B"))
        self.assertAlmostEqual(r1["start"], 4.01, places=6)
        self.assertAlmostEqual(r1["end"], 8.01, places=6)
        self.assertEqual((r1["entry"], r1["exit"]), ("1-A", "1-A"))
        self.assertAlmostEqual(r2["start"], 10.0, places=6)
        self.assertAlmostEqual(r2["end"], 12.01, places=6)
        self.assertEqual((r2["entry"], r2["exit"]), ("2-B", "3-C"))
        self.assertAlmostEqual(r3["start"], 12.01, places=6)
        self.assertAlmostEqual(r3["end"], 14.3, places=6)
        self.assertEqual((r3["entry"], r3["exit"]), ("1-A", "Finish"))
        # rooms 汇总：每房一条、order = 首次出现的片段序号，clips 含该房全部片段
        self.assertEqual([r["room"] for r in cl["rooms"]], ["1-A", "2-B", "3-C"])
        self.assertEqual([r["order"] for r in cl["rooms"]], [0, 1, 3])
        rooms_by_name = {r["room"]: r for r in cl["rooms"]}
        self.assertEqual(len(rooms_by_name["1-A"]["clips"]), 2)
        self.assertEqual([c["order"] for c in rooms_by_name["1-A"]["clips"]], [0, 2])
        self.assertEqual(rooms_by_name["1-A"]["attempts"], 3)
        self.assertEqual(rooms_by_name["1-A"]["deaths"], 1)
        self.assertAlmostEqual(rooms_by_name["1-A"]["start"], 0.01, places=6)
        self.assertAlmostEqual(rooms_by_name["1-A"]["end"], 4.01, places=6)
        self.assertEqual(len(cl["drops"]), 1)
        self.assertEqual(cl["drops"][0]["reason"], "death")
        self.assertAlmostEqual(cl["drops"][0]["start"], 9.1, places=6)
        self.assertAlmostEqual(cl["drops"][0]["end"], 9.85, places=6)
        self.assertEqual(cl["film"]["segments"][0], {"src": "master.mkv", "start": 0.01, "end": 4.01})
        self.assertEqual(cl["film"]["segments"][1], {"src": "master.mkv", "start": 4.01, "end": 8.01})
        self.assertEqual(cl["film"]["segments"][2], {"src": "master.mkv", "start": 10.0, "end": 12.01})
        self.assertEqual(len(cl["film"]["segments"]), 4)

    def test_strawberry_clips_and_bonus_berry_fail(self):
        """草莓：拿到草莓后过关标记到片段；拿到草莓后死亡额外生成 berry_fail 片段；visited/room berry。"""
        items = [
            (0, "map_enter", {"room": "04"}),
            (10, "room_enter", {"room": "04"}),
            (10, "attempt_start", {"room": "04", "kind": "enter"}),
            (3000, "room_clear", {"from": "04", "to": "04b", "dir": [-1, 0]}),
            (3010, "room_enter", {"room": "04b"}),
            (3010, "attempt_start", {"room": "04b", "kind": "enter"}),
            # 第一次尝试：拿到草莓后死掉
            (5000, "attempt_start", {"room": "04b", "kind": "enter"}),
            (6500, "strawberry", {"room": "04b", "id": 7}),
            (8000, "death", {"room": "04b"}),
            # 第二次尝试：成功离开回到 04（草莓已拿）
            (9000, "attempt_start", {"room": "04b", "kind": "respawn"}),
            (12000, "room_clear", {"from": "04b", "to": "04", "dir": [1, 0]}),
            (12010, "room_enter", {"room": "04"}),
            (12010, "attempt_start", {"room": "04", "kind": "enter"}),
            # 04 第二次通过（从 04b 回来去 05）；这次尝试内再拿一颗草莓（测试 berry_clear）
            (13500, "strawberry", {"room": "04", "id": 9}),
            (16000, "room_clear", {"from": "04", "to": "05", "dir": [0, -1]}),
            (16010, "room_enter", {"room": "05"}),
            (16010, "attempt_start", {"room": "05", "kind": "enter"}),
            (19000, "room_clear", {"from": "05", "to": "Finish"}),
            (20000, "hub_enter", {}),
        ]
        cl, _ = analyze_mem(items, duration=25.0)
        segs = cl["segments"]
        self.assertEqual([c["room"] for c in segs], ["04", "04b", "04", "05"])
        s04a, s04b, s04c, s05 = segs
        self.assertFalse(s04a["berry"])
        self.assertEqual(s04a["clip"], "clips/000_04.mp4")
        # 草莓是在前面死掉的那次尝试里拿的（永久保存），所以成功片段本身不再含草莓
        self.assertFalse(s04b["berry"])
        self.assertEqual(s04b["clip"], "clips/001_04b.mp4")
        self.assertEqual(s04b["kind"], "clear")
        self.assertEqual((s04b["entry"], s04b["exit"]), ("04", "04"))
        self.assertTrue(s04c["berry"])
        self.assertEqual(s04c["clip"], "clips/002_04_berry.mp4")
        self.assertEqual((s04c["entry"], s04c["exit"]), ("04b", "05"))
        self.assertEqual(s05["clip"], "clips/003_05.mp4")
        # 附加片段：只在拿到草莓后死亡的那次尝试生成
        extras = [c for c in cl["clips"] if not c["in_film"]]
        self.assertEqual(len(extras), 1)
        ex = extras[0]
        self.assertEqual(ex["kind"], "berry_fail")
        self.assertEqual(ex["room"], "04b")
        self.assertIsNone(ex["order"])
        self.assertTrue(ex["clip"].endswith("extra_00_04b_berryfail.mp4"))
        self.assertTrue(ex["berry"])
        self.assertAlmostEqual(ex["start"], 5.5, places=6)  # 草莓时刻 6.5s 前 1 秒
        self.assertAlmostEqual(ex["end"], 8.0, places=6)
        self.assertEqual(ex["route"], [])
        self.assertEqual(ex["pieces"], [{"start": ex["start"], "end": ex["end"]}])
        self.assertFalse(ex["spliced"])
        self.assertEqual(ex["checkpoint_count"], 0)
        rooms_by_name = {r["room"]: r for r in cl["rooms"]}
        self.assertTrue(rooms_by_name["04b"]["berry"])
        self.assertTrue(rooms_by_name["04"]["berry"])
        self.assertEqual(len(rooms_by_name["04"]["clips"]), 2)
        self.assertEqual(len(rooms_by_name["04b"]["clips"]), 2)  # 1 个成片 + 1 个 berry_fail
        visited = {v["room"]: v for v in cl["visited"]}
        self.assertTrue(visited["04b"]["berry"])
        self.assertTrue(visited["04"]["berry"])
        self.assertFalse(visited["05"]["berry"])

    def test_merge_latest_rooms_across_sessions(self):
        s1_items = [
            (0, "map_enter", {"room": "1-A"}),
            (10, "room_enter", {"room": "1-A"}),
            (10, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (4000, "room_clear", {"from": "1-A", "to": "2-B"}),
            (4010, "room_enter", {"room": "2-B"}),
            (4010, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (8000, "room_clear", {"from": "2-B", "to": "3-C"}),
            (8010, "room_enter", {"room": "3-C"}),
            (8010, "attempt_start", {"room": "3-C", "kind": "enter"}),
            (9000, "room_clear", {"from": "3-C", "to": "Finish"}),
            (9500, "hub_enter", {}),
        ]
        s2_wall = T0 + 200_000
        s2_items = [
            (0, "map_enter", {"room": "1-A"}),
            (10, "room_enter", {"room": "1-A"}),
            (10, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (3000, "room_clear", {"from": "1-A", "to": "2-B"}),
            (3010, "room_enter", {"room": "2-B"}),
            (3010, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (5000, "hub_enter", {}),
        ]
        cl1, in1 = analyze_mem(s1_items, duration=20.0, sid="s1", start_wall=T0)
        cl2, in2 = analyze_mem(s2_items, duration=20.0, sid="s2", start_wall=s2_wall)
        self.assertEqual([r["room"] for r in cl1["rooms"]], ["1-A", "2-B", "3-C"])
        self.assertEqual(len(in2["rooms"]), 1)

        a1 = {"idx": 0, "session": {"id": "s1"}, "internal": in1, "cutlist": cl1}
        a2 = {"idx": 1, "session": {"id": "s2"}, "internal": in2, "cutlist": cl2}
        merged = cut.merge_film_clips([a1, a2])
        # s1 clears: 1-A@4.0, 2-B@8.0, 3-C@9.0; s2 clears: 1-A@203.0.
        # Latest per room: 1-A -> s2, 2-B -> s1, 3-C -> s1.
        # Order by clear ts: s1 2-B, s1 3-C, s2 1-A.
        an_by_idx = {0: a1, 1: a2}
        self.assertEqual([(an_by_idx[idx]["session"]["id"], clip["room"]) for idx, clip in merged],
                         [("s1", "2-B"), ("s1", "3-C"), ("s2", "1-A")])

    def test_segments_from_render_order(self):
        s1_items = [
            (0, "map_enter", {"room": "1-A"}),
            (10, "room_enter", {"room": "1-A"}),
            (10, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (4000, "room_clear", {"from": "1-A", "to": "2-B"}),
            (4010, "room_enter", {"room": "2-B"}),
            (4010, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (8000, "room_clear", {"from": "2-B", "to": "3-C"}),
            (8010, "room_enter", {"room": "3-C"}),
            (8010, "attempt_start", {"room": "3-C", "kind": "enter"}),
            (9000, "room_clear", {"from": "3-C", "to": "Finish"}),
            (9500, "hub_enter", {}),
        ]
        s2_wall = T0 + 200_000
        s2_items = [
            (0, "map_enter", {"room": "1-A"}),
            (10, "room_enter", {"room": "1-A"}),
            (10, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (3000, "room_clear", {"from": "1-A", "to": "2-B"}),
            (3010, "room_enter", {"room": "2-B"}),
            (3010, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (5000, "hub_enter", {}),
        ]
        cl1, in1 = analyze_mem(s1_items, duration=20.0, sid="s1", start_wall=T0)
        cl2, in2 = analyze_mem(s2_items, duration=20.0, sid="s2", start_wall=s2_wall)
        cl1["clips"].append({
            "id": "c900_spliced",
            "room": "X",
            "kind": "clear",
            "order": 1,
            "in_film": True,
            "start": 1.25,
            "end": 2.5,
            "entry": "1-A",
            "exit": "2-B",
            "berry": False,
            "pieces": [{"start": 1.25, "end": 1.75}, {"start": 2.0, "end": 2.5}],
            "spliced": True,
        })
        cl1["clips"].append({
            "id": "c901_no_pieces",
            "room": "Y",
            "kind": "heart",
            "order": 2,
            "in_film": True,
            "start": 3.0,
            "end": 4.0,
            "entry": "2-B",
            "exit": None,
            "berry": True,
        })
        dir1 = Path("fake_sessions") / "s1"
        dir2 = Path("fake_sessions") / "s2"
        a1 = {
            "dir": dir1,
            "session": {"id": "s1", "start_wall_ms": T0, "offset_ms": 0},
            "cutlist": cl1,
            "internal": in1,
            "master_name": "master.mkv",
            "master_path": dir1 / "master.mkv",
        }
        a2 = {
            "dir": dir2,
            "session": {"id": "s2", "start_wall_ms": s2_wall, "offset_ms": 0},
            "cutlist": cl2,
            "internal": in2,
            "master_name": "other.mkv",
            "master_path": dir2 / "other.mkv",
        }
        clips1 = {c["id"]: c for c in cl1["clips"]}
        clips2 = {c["id"]: c for c in cl2["clips"]}
        s2_clip_id = cl2["clips"][0]["id"]
        entries = [
            {"session_id": "s2", "clip_id": s2_clip_id},
            {"session_id": "s1", "clip_id": "c002_3-C"},
            {"session_id": "s1", "clip_id": "c000_1-A"},
            {"session_id": "s1", "clip_id": "c002_3-C"},
            {"session_id": "s1", "clip_id": "c900_spliced"},
            {"session_id": "s1", "clip_id": "c901_no_pieces"},
        ]
        segs = cut.segments_from_render_order([a1, a2], entries)
        self.assertEqual(
            [(s["analysis_idx"], s["session_id"], s["room"], s["clip_id"]) for s in segs],
            [
                (1, "s2", "1-A", s2_clip_id),
                (0, "s1", "3-C", "c002_3-C"),
                (0, "s1", "1-A", "c000_1-A"),
                (0, "s1", "3-C", "c002_3-C"),
                (0, "s1", "X", "c900_spliced"),
                (0, "s1", "Y", "c901_no_pieces"),
            ],
        )
        # Cross-session fields and clip metadata/range/pieces are preserved.
        first = segs[0]
        self.assertEqual(first["session_dir"], dir2)
        self.assertEqual(first["master"], dir2 / "other.mkv")
        self.assertEqual(first["master_name"], "other.mkv")
        self.assertEqual(first["master_duration"], cl2["master_duration"])
        src2 = clips2[s2_clip_id]
        self.assertEqual((first["start"], first["end"]), (src2["start"], src2["end"]))
        self.assertEqual(first["pieces"], src2["pieces"])
        self.assertEqual((first["entry"], first["exit"], first["kind"], first["berry"]),
                         (src2["entry"], src2["exit"], src2["kind"], src2["berry"]))
        # Repeated clip stays duplicated and keeps its own pieces.
        src3c = clips1["c002_3-C"]
        self.assertEqual(segs[1]["start"], src3c["start"])
        self.assertEqual(segs[3]["start"], src3c["start"])
        self.assertEqual(segs[3]["pieces"], src3c["pieces"])
        # Spliced clip keeps both pieces; clip without pieces falls back to [start, end].
        self.assertEqual(segs[4]["pieces"],
                         [{"start": 1.25, "end": 1.75}, {"start": 2.0, "end": 2.5}])
        self.assertTrue(segs[4]["spliced"])
        self.assertEqual(segs[5]["pieces"], [{"start": 3.0, "end": 4.0}])
        self.assertEqual((segs[5]["kind"], segs[5]["berry"], segs[5]["exit"]),
                         ("heart", True, None))

    def test_segments_from_render_order_errors(self):
        cl, internal = analyze_mem([
            (0, "map_enter", {"room": "1-A"}),
            (10, "room_enter", {"room": "1-A"}),
            (10, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (1000, "room_clear", {"from": "1-A", "to": "Finish"}),
            (1500, "hub_enter", {}),
        ], duration=10.0, sid="s1")
        d = Path("fake_sessions") / "s1"
        an = {
            "dir": d,
            "session": {"id": "s1", "start_wall_ms": T0, "offset_ms": 0},
            "cutlist": cl,
            "internal": internal,
            "master_name": "master.mkv",
            "master_path": d / "master.mkv",
        }
        with self.assertRaises(cut.CutError) as cm:
            cut.segments_from_render_order([an], [])
        self.assertEqual(str(cm.exception), "render order is empty; nothing to export")
        for bad_entries in ({}, "x", [123], ["x"], [{"session_id": "s1"}],
                            [{"session_id": "s1", "clip_id": ""}],
                            [{"session_id": 1, "clip_id": "c000_1-A"}]):
            with self.assertRaises(cut.CutError):
                cut.segments_from_render_order([an], bad_entries)
        with self.assertRaises(cut.CutError) as cm:
            cut.segments_from_render_order(
                [an], [{"session_id": "unknown", "clip_id": "c000_1-A"}])
        self.assertEqual(str(cm.exception),
                         "render order clip not found: unknown:c000_1-A")
        with self.assertRaises(cut.CutError) as cm:
            cut.segments_from_render_order(
                [an], [{"session_id": "s1", "clip_id": "unknown_clip"}])
        self.assertEqual(str(cm.exception),
                         "render order clip not found: s1:unknown_clip")

    def test_load_render_order_file(self):
        with tempfile.TemporaryDirectory(prefix="cut_order_") as tmp:
            root = Path(tmp)
            good = root / "order.json"
            good.write_text(json.dumps([
                {"session_id": "s1", "clip_id": "c000_1-A"},
            ]), encoding="utf-8")
            self.assertEqual(cut.load_render_order_file(good),
                             [{"session_id": "s1", "clip_id": "c000_1-A"}])
            bad_json = root / "bad.json"
            bad_json.write_text("{not json", encoding="utf-8")
            with self.assertRaises(cut.CutError) as cm:
                cut.load_render_order_file(bad_json)
            self.assertIn("invalid render order JSON", str(cm.exception))
            non_array = root / "dict.json"
            non_array.write_text('{"session_id": "s1"}', encoding="utf-8")
            with self.assertRaises(cut.CutError) as cm:
                cut.load_render_order_file(non_array)
            self.assertIn("render order must be a JSON array", str(cm.exception))
            with self.assertRaises(cut.CutError) as cm:
                cut.load_render_order_file(root / "missing.json")
            self.assertIn("cannot read render order file", str(cm.exception))

    def test_visited_lists_uncleared_rooms(self):
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (10, "room_enter", {"room": "1-A"}),
            (10, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (3000, "room_clear", {"from": "1-A", "to": "2-B"}),
            (3010, "room_enter", {"room": "2-B"}),
            (3010, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (4000, "death", {"room": "2-B"}),
            (5000, "attempt_start", {"room": "2-B", "kind": "respawn"}),
            (6000, "death", {"room": "2-B"}),
            (7000, "attempt_start", {"room": "2-B", "kind": "respawn"}),
            (8000, "hub_enter", {}),
        ]
        cl, _ = analyze_mem(items, duration=10.0)
        self.assertEqual([r["room"] for r in cl["rooms"]], ["1-A"])
        self.assertEqual(cl["visited"], [
            {"room": "1-A", "attempts": 1, "deaths": 0, "cleared": True, "berry": False},
            {"room": "2-B", "attempts": 3, "deaths": 2, "cleared": False, "berry": False},
        ])
        # cleared room stats agree with rooms[]
        self.assertEqual(cl["visited"][0]["attempts"], cl["rooms"][0]["attempts"])
        self.assertEqual(cl["visited"][0]["deaths"], cl["rooms"][0]["deaths"])

    def test_warnings_missing_room_enter_no_clear_and_order(self):
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (10, "room_enter", {"room": "1-A"}),
            (10, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (4000, "room_clear", {"from": "1-A", "to": "2-B"}),
            # no room_enter to 2-B
            (5010, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (2000, "death", {"room": "2-B"}),  # out-of-order ts
            (6000, "attempt_start", {"room": "2-B", "kind": "respawn"}),
        ]
        cl, _ = analyze_mem(items, duration=10.0)
        c = codes(cl)
        self.assertIn("missing_room_enter", c)
        self.assertIn("ts_out_of_order", c)
        self.assertIn("unterminated_attempt", c)

        cl_empty, _ = analyze_mem([
            (0, "map_enter", {"room": "1-A"}),
            (100, "hub_enter", {}),
        ], duration=5.0)
        self.assertIn("no_room_clear", codes(cl_empty))
        self.assertEqual(cl_empty["rooms"], [])
        self.assertEqual(cl_empty["film"]["start"], 0.0)
        self.assertAlmostEqual(cl_empty["film"]["end"], 0.4, places=6)

    def test_offset_and_clamping(self):
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (10, "room_enter", {"room": "1-A"}),
            (10, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (4000, "room_clear", {"from": "1-A", "to": "2-B"}),
            (4010, "room_enter", {"room": "2-B"}),
            (4010, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (5900, "room_clear", {"from": "2-B", "to": "Finish"}),
            (6000, "hub_enter", {}),
        ]
        cl, _ = analyze_mem(items, duration=6.0, offset_ms=500)
        self.assertEqual(cl["offset_ms"], 500)
        self.assertAlmostEqual(cl["rooms"][0]["start"], 0.01 + 0.5, places=6)
        self.assertAlmostEqual(cl["rooms"][0]["end"], 4.01 + 0.5, places=6)
        # second room would end at hub+0.3+0.5 = 6.8, clamped to master duration 6.0
        self.assertAlmostEqual(cl["rooms"][1]["start"], 4.01 + 0.5, places=6)
        self.assertAlmostEqual(cl["rooms"][1]["end"], 6.0, places=6)
        self.assertAlmostEqual(cl["film"]["end"], 6.0, places=6)

        # negative offset clamps start to 0 and keeps min 0.05s span
        cl2, _ = analyze_mem([
            (0, "map_enter", {"room": "1-A"}),
            (1000, "room_enter", {"room": "1-A"}),
            (1000, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (1200, "room_clear", {"from": "1-A", "to": "2-B"}),
            (1210, "room_enter", {"room": "2-B"}),
            (1210, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (1800, "room_clear", {"from": "2-B", "to": "Finish"}),
            (2000, "hub_enter", {}),
        ], duration=5.0, offset_ms=-1000)
        self.assertAlmostEqual(cl2["rooms"][0]["start"], 0.0, places=6)
        self.assertAlmostEqual(cl2["rooms"][0]["end"], 0.21, places=6)
        self.assertGreater(cl2["rooms"][1]["end"], cl2["rooms"][1]["start"])

    def test_fade_filters_and_args(self):
        args = cut.build_parser().parse_args(
            ["export", "main", "--sessions", "d1", "d2", "--fade", "3", "--partial"]
        )
        self.assertEqual(args.command, "export")
        self.assertEqual(args.sessions, ["d1", "d2"])
        self.assertEqual(args.fade, 3)
        self.assertTrue(args.partial)

        args2 = cut.build_parser().parse_args(
            ["export", "main", "--sessions", "d1", "--sessions", "d2", "--fade", "0", "--out", "x.mp4"]
        )
        self.assertEqual(args2.sessions, ["d1", "d2"])
        self.assertEqual(args2.fade, 0)
        self.assertEqual(args2.out, "x.mp4")

        vf, af = cut.fade_filters(3, 60, 7.5, True)
        self.assertEqual(
            vf,
            "fade=t=in:st=0:d=0.050000,fade=t=out:st=7.450000:d=0.050000",
        )
        self.assertEqual(
            af,
            "afade=t=in:st=0:d=0.050000,afade=t=out:st=7.450000:d=0.050000",
        )
        vf0, af0 = cut.fade_filters(0, 60, 7.5, True)
        self.assertIsNone(vf0)
        self.assertIsNone(af0)
        vf_noa, af_noa = cut.fade_filters(5, 60, 2.0, False)
        self.assertIsNotNone(vf_noa)
        self.assertIn("fade=t=out:st=1.916667:d=0.083333", vf_noa)
        self.assertIsNone(af_noa)

    def test_sanitize_room(self):
        self.assertEqual(cut.sanitize_room("1-A"), "1-A")
        self.assertEqual(cut.sanitize_room("房间/一 二"), "______")
        self.assertEqual(len(cut.sanitize_room("x" * 200)), 80)
        self.assertEqual(cut.sanitize_room(""), "room")

    def test_checkpoint_splice_route_pieces_and_off_switch(self):
        items = [
            (0, "map_enter", {"room": "04"}),
            (10, "room_enter", {"room": "04"}),
            (10, "attempt_start", {"room": "04", "kind": "enter"}),
            (1000, "respawn_point", {
                "room": "04", "kind": "enter", "idx": 0,
                "x": 240.0, "y": 168.0, "rx": 0.5, "ry": 0.91304,
            }),
            (3500, "respawn_point", {
                "room": "04", "kind": "checkpoint", "idx": 1,
                "x": 32.0, "y": 168.0, "rx": 0.06667, "ry": 0.91304,
                "px": 40.0, "py": 164.0, "prx": 0.08333, "pry": 0.8913,
            }),
            (6000, "death", {"room": "04"}),
            (6500, "attempt_start", {"room": "04", "kind": "respawn"}),
            (8000, "room_clear", {
                "from": "04", "to": "05",
                "px": 8.0, "py": 160.0, "prx": 0.01667, "pry": 0.86957,
            }),
            (8010, "room_enter", {"room": "05"}),
            (8010, "attempt_start", {"room": "05", "kind": "enter"}),
            (10000, "room_clear", {"from": "05", "to": "Finish"}),
            (10500, "hub_enter", {}),
        ]
        cl, _ = analyze_mem(items, duration=25.0)
        clip = cl["segments"][0]
        self.assertEqual(clip["room"], "04")
        self.assertEqual(clip["start"], 0.01)
        self.assertEqual(clip["end"], 8.01)
        self.assertEqual(clip["pieces"], [
            {"start": 0.01, "end": 3.75},
            {"start": 6.5, "end": 8.01},
        ])
        self.assertTrue(clip["spliced"])
        self.assertEqual(clip["checkpoint_count"], 1)
        self.assertEqual(clip["route"], [
            {"kind": "enter", "idx": 0, "x": 240.0, "y": 168.0,
             "rx": 0.5, "ry": 0.91304, "t": 1.0},
            {"kind": "checkpoint", "idx": 1, "x": 32.0, "y": 168.0,
             "rx": 0.06667, "ry": 0.91304, "t": 3.5},
            {"kind": "exit", "idx": None, "x": 8.0, "y": 160.0,
             "rx": 0.01667, "ry": 0.86957, "t": 8.0},
        ])
        # rooms[].clips 与 ...clips 同步带新字段
        room_clip = cl["rooms"][0]["clips"][0]
        self.assertEqual(room_clip["route"], clip["route"])
        self.assertEqual(room_clip["pieces"], clip["pieces"])
        self.assertTrue(room_clip["spliced"])
        self.assertEqual(room_clip["checkpoint_count"], 1)
        self.assertTrue(all("route" in c and "pieces" in c for c in cl["clips"]))
        # 成片 segments：spliced 时带 pieces，未拼接段保持旧形状
        self.assertEqual(cl["film"]["segments"][0], {
            "src": "master.mkv", "start": 0.01, "end": 8.01,
            "pieces": [{"start": 0.01, "end": 3.75}, {"start": 6.5, "end": 8.01}],
        })
        self.assertNotIn("pieces", cl["film"]["segments"][1])

        # --cp-tail 0：失败 attempt 的 piece 止于新检查点时刻
        cl0, _ = analyze_mem(items, duration=25.0, cp_tail=0.0)
        self.assertEqual(cl0["segments"][0]["pieces"][0], {"start": 0.01, "end": 3.5})

        # --checkpoint-splice off：route 照常算，pieces 固定单条（成功段原范围）
        cl_off, _ = analyze_mem(items, duration=25.0, checkpoint_splice=False)
        off_clip = cl_off["segments"][0]
        self.assertEqual(off_clip["start"], 6.5)
        self.assertEqual(off_clip["end"], 8.01)
        self.assertEqual(off_clip["pieces"], [{"start": 6.5, "end": 8.01}])
        self.assertFalse(off_clip["spliced"])
        self.assertEqual(off_clip["checkpoint_count"], 1)
        self.assertEqual([n["kind"] for n in off_clip["route"]],
                         ["enter", "checkpoint", "exit"])
        self.assertNotIn("pieces", cl_off["film"]["segments"][0])

    def test_no_checkpoint_behavior_matches_legacy(self):
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (10, "room_enter", {"room": "1-A"}),
            (10, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (500, "respawn_point", {
                "room": "1-A", "kind": "enter", "idx": 0,
                "x": 240.0, "y": 168.0, "rx": 0.5, "ry": 0.91304,
            }),
            (2000, "death", {"room": "1-A"}),
            (3000, "attempt_start", {"room": "1-A", "kind": "respawn"}),
            (4000, "room_clear", {"from": "1-A", "to": "2-B"}),
            (4010, "room_enter", {"room": "2-B"}),
            (4010, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (6000, "room_clear", {"from": "2-B", "to": "Finish"}),
            (6500, "hub_enter", {}),
        ]
        cl, _ = analyze_mem(items, duration=20.0)
        clip = cl["segments"][0]
        # 死前无新检查点 -> 失败 attempt 丢，片段范围仍从重生 attempt 起
        self.assertEqual(clip["start"], 3.0)
        self.assertEqual(clip["end"], 4.01)
        self.assertEqual(clip["pieces"], [{"start": 3.0, "end": 4.01}])
        self.assertFalse(clip["spliced"])
        self.assertEqual(clip["checkpoint_count"], 0)
        self.assertEqual([n["kind"] for n in clip["route"]], ["enter"])
        # 旧账本（无 respawn_point）同范围
        old_items = [it for it in items if it[1] != "respawn_point"]
        cl_old, _ = analyze_mem(old_items, duration=20.0)
        old_clip = cl_old["segments"][0]
        self.assertEqual((old_clip["start"], old_clip["end"]), (3.0, 4.01))
        self.assertEqual(old_clip["route"], [])
        self.assertEqual(old_clip["pieces"], [{"start": 3.0, "end": 4.01}])
        self.assertFalse(old_clip["spliced"])
        self.assertEqual(old_clip["checkpoint_count"], 0)

    def test_progress_reset_discards_prior_route_and_pieces(self):
        items = [
            (0, "map_enter", {"room": "04"}),
            (10, "room_enter", {"room": "04"}),
            (10, "attempt_start", {"room": "04", "kind": "enter"}),
            (1000, "respawn_point", {
                "room": "04", "kind": "enter", "idx": 0,
                "x": 240.0, "y": 168.0, "rx": 0.5, "ry": 0.91304,
            }),
            (2000, "respawn_point", {
                "room": "04", "kind": "checkpoint", "idx": 1,
                "x": 32.0, "y": 168.0, "rx": 0.06667, "ry": 0.91304,
            }),
            (2500, "death", {"room": "04"}),
            (3000, "attempt_start", {"room": "04", "kind": "respawn"}),
            (3200, "progress_reset", {
                "room": "04", "reason": "state_restore", "idx": 2,
                "x": 120.0, "y": 168.0, "rx": 0.25, "ry": 0.91304,
            }),
            (3200, "state_restore", {"room": "04"}),
            (3500, "respawn_point", {
                "room": "04", "kind": "checkpoint", "idx": 3,
                "x": 60.0, "y": 168.0, "rx": 0.125, "ry": 0.91304,
            }),
            (5500, "room_clear", {
                "from": "04", "to": "05",
                "px": 8.0, "py": 160.0, "prx": 0.01667, "pry": 0.86957,
            }),
            (5510, "room_enter", {"room": "05"}),
            (5510, "attempt_start", {"room": "05", "kind": "enter"}),
            (7500, "room_clear", {"from": "05", "to": "Finish"}),
            (8000, "hub_enter", {}),
        ]
        cl, _ = analyze_mem(items, duration=20.0)
        clip = cl["segments"][0]
        self.assertEqual(clip["start"], 3.2)
        self.assertEqual(clip["end"], 5.51)
        self.assertEqual(clip["pieces"], [{"start": 3.2, "end": 5.51}])
        self.assertFalse(clip["spliced"])
        self.assertEqual(clip["checkpoint_count"], 1)
        self.assertEqual(clip["route"], [
            {"kind": "enter", "idx": 2, "x": 120.0, "y": 168.0,
             "rx": 0.25, "ry": 0.91304, "t": 3.2},
            {"kind": "checkpoint", "idx": 3, "x": 60.0, "y": 168.0,
             "rx": 0.125, "ry": 0.91304, "t": 3.5},
            {"kind": "exit", "idx": None, "x": 8.0, "y": 160.0,
             "rx": 0.01667, "ry": 0.86957, "t": 5.5},
        ])
        self.assertNotIn(1, [n["idx"] for n in clip["route"]])

    def test_heart_complete_has_no_exit_node(self):
        items = [
            (0, "map_enter", {"room": "08"}),
            (10, "room_enter", {"room": "08"}),
            (10, "attempt_start", {"room": "08", "kind": "enter"}),
            (500, "respawn_point", {
                "room": "08", "kind": "enter", "idx": 0,
                "x": 240.0, "y": 168.0, "rx": 0.5, "ry": 0.91304,
            }),
            (2000, "respawn_point", {
                "room": "08", "kind": "checkpoint", "idx": 1,
                "x": 32.0, "y": 168.0, "rx": 0.06667, "ry": 0.91304,
            }),
            (4000, "map_complete", {"room": "08"}),
            (4100, "map_exit", {"room": "08", "reason": "complete"}),
            (4500, "hub_enter", {"hub_kind": "after_complete"}),
        ]
        cl, _ = analyze_mem(items, duration=20.0)
        clip = cl["segments"][0]
        self.assertEqual(clip["kind"], "heart")
        self.assertEqual([n["kind"] for n in clip["route"]], ["enter", "checkpoint"])
        self.assertEqual(clip["checkpoint_count"], 1)
        self.assertFalse(clip["spliced"])
        self.assertEqual(clip["pieces"], [{"start": 0.01, "end": 4.8}])
        self.assertTrue(cl["rooms"][0]["complete_heart"])

    def test_room_teleport_basic_counts_source_room_success(self):
        items = [
            (0, "map_enter", {"room": "A"}),
            (10, "room_enter", {"room": "A"}),
            (10, "attempt_start", {"room": "A", "kind": "enter"}),
            (3000, "room_teleport", {
                "area_sid": "sid1", "from": "A", "to": "B", "reason": "teleport",
            }),
            (3010, "room_enter", {"room": "B"}),
            (3010, "attempt_start", {"room": "B", "kind": "enter"}),
            (6000, "room_clear", {"from": "B", "to": "C"}),
            (6010, "room_enter", {"room": "C"}),
            (6010, "attempt_start", {"room": "C", "kind": "enter"}),
            (8000, "room_clear", {"from": "C", "to": "Finish"}),
            (8050, "map_complete", {"room": "C"}),
            (8100, "map_exit", {"room": "C", "reason": "complete"}),
            (8300, "hub_enter", {}),
        ]
        cl, _ = analyze_mem(items, duration=20.0)
        self.assertEqual([c["room"] for c in cl["segments"]], ["A", "B", "C"])
        a, b, c = cl["segments"]
        self.assertEqual((a["entry"], a["exit"]), (None, "B"))
        self.assertFalse(a["spliced"])
        self.assertAlmostEqual(a["start"], 0.01, places=6)
        self.assertAlmostEqual(a["end"], 3.01, places=6)
        self.assertEqual((b["entry"], b["exit"]), ("A", "C"))
        self.assertFalse(b["spliced"])
        self.assertAlmostEqual(b["start"], 3.01, places=6)
        self.assertAlmostEqual(b["end"], 6.01, places=6)
        self.assertEqual((c["entry"], c["exit"]), ("B", "Finish"))
        self.assertAlmostEqual(c["start"], 6.01, places=6)
        self.assertAlmostEqual(c["end"], 8.6, places=6)
        rooms_by_name = {r["room"]: r for r in cl["rooms"]}
        self.assertTrue(rooms_by_name["C"]["complete_heart"])
        self.assertNotIn("missing_room_enter", codes(cl))
        self.assertNotIn("unterminated_attempt", codes(cl))

    def test_room_teleport_roundtrip_rooms_and_entries(self):
        items = [
            (0, "map_enter", {"room": "A"}),
            (10, "room_enter", {"room": "A"}),
            (10, "attempt_start", {"room": "A", "kind": "enter"}),
            (2000, "room_teleport", {"from": "A", "to": "B", "reason": "teleport"}),
            (2010, "room_enter", {"room": "B"}),
            (2010, "attempt_start", {"room": "B", "kind": "enter"}),
            (4000, "room_teleport", {"from": "B", "to": "A", "reason": "teleport"}),
            (4010, "room_enter", {"room": "A"}),
            (4010, "attempt_start", {"room": "A", "kind": "enter"}),
            (6000, "room_clear", {"from": "A", "to": "C"}),
            (6010, "room_enter", {"room": "C"}),
            (6010, "attempt_start", {"room": "C", "kind": "enter"}),
            (8000, "room_clear", {"from": "C", "to": "Finish"}),
            (8500, "hub_enter", {}),
        ]
        cl, _ = analyze_mem(items, duration=20.0)
        self.assertEqual([c["room"] for c in cl["segments"]], ["A", "B", "A", "C"])
        a1, b, a2, c = cl["segments"]
        self.assertEqual((a1["entry"], a1["exit"]), (None, "B"))
        self.assertEqual((b["entry"], b["exit"]), ("A", "A"))
        self.assertEqual((a2["entry"], a2["exit"]), ("B", "C"))
        self.assertEqual((c["entry"], c["exit"]), ("A", "Finish"))
        self.assertEqual([v["room"] for v in cl["visited"]], ["A", "B", "C"])
        visited = {v["room"]: v for v in cl["visited"]}
        self.assertEqual(visited["A"]["attempts"], 2)
        self.assertTrue(visited["A"]["cleared"])
        self.assertEqual(visited["B"]["attempts"], 1)
        self.assertEqual([r["room"] for r in cl["rooms"]], ["A", "B", "C"])
        self.assertEqual(len(cl["rooms"][0]["clips"]), 2)

    def test_room_teleport_same_ms_next_attempt(self):
        # 传送与下一房 attempt_start 同毫秒：片尾必须接这次尝试，而不是再接下一段。
        items = [
            (0, "map_enter", {"room": "A"}),
            (10, "room_enter", {"room": "A"}),
            (10, "attempt_start", {"room": "A", "kind": "enter"}),
            (3000, "room_teleport", {"from": "A", "to": "B", "reason": "teleport"}),
            (3000, "room_enter", {"room": "B"}),
            (3000, "attempt_start", {"room": "B", "kind": "enter"}),
            (5000, "room_teleport", {"from": "B", "to": "A", "reason": "teleport"}),
            (5000, "room_enter", {"room": "A"}),
            (5000, "attempt_start", {"room": "A", "kind": "enter"}),
            (6000, "room_clear", {"from": "A", "to": "C"}),
            (6000, "room_enter", {"room": "C"}),
            (6000, "attempt_start", {"room": "C", "kind": "enter"}),
            (8000, "room_clear", {"from": "C", "to": "Finish"}),
            (8500, "hub_enter", {}),
        ]
        cl, _ = analyze_mem(items, duration=20.0)
        segs = cl["segments"]
        self.assertEqual([c["room"] for c in segs], ["A", "B", "A", "C"])
        self.assertAlmostEqual(segs[0]["end"], 3.0, places=6)
        self.assertAlmostEqual(segs[1]["end"], 5.0, places=6)
        self.assertAlmostEqual(segs[2]["end"], 6.0, places=6)
        self.assertAlmostEqual(segs[3]["end"], 8.8, places=6)
        self.assertEqual([c["pieces"] for c in segs[:3]],
                         [[{"start": 0.01, "end": 3.0}],
                          [{"start": 3.0, "end": 5.0}],
                          [{"start": 5.0, "end": 6.0}]])

    def test_room_teleport_without_active_attempt(self):
        items = [
            (0, "map_enter", {"room": "A"}),
            (10, "room_enter", {"room": "A"}),
            (10, "attempt_start", {"room": "A", "kind": "enter"}),
            (3000, "room_clear", {"from": "A", "to": "B"}),
            (4000, "room_teleport", {"from": "B", "to": "C", "reason": "teleport"}),
            (4010, "room_enter", {"room": "C"}),
            (4010, "attempt_start", {"room": "C", "kind": "enter"}),
            (6000, "room_clear", {"from": "C", "to": "Finish"}),
            (6500, "hub_enter", {}),
        ]
        cl, _ = analyze_mem(items, duration=20.0)
        self.assertEqual([c["room"] for c in cl["segments"]], ["A", "B", "C"])
        b = cl["segments"][1]
        self.assertEqual((b["entry"], b["exit"]), ("A", "C"))
        self.assertAlmostEqual(b["start"], 3.0, places=6)
        self.assertAlmostEqual(b["end"], 4.01, places=6)
        self.assertEqual(b["pieces"], [{"start": 3.0, "end": 4.01}])

    def test_point_key_prefers_coordinates_over_idx(self):
        self.assertEqual(cut._point_key(1, 10.0, 20.0, None, None),
                         ("xy", 10.0, 20.0))
        self.assertEqual(cut._point_key(2, 10.0, 20.0, None, None),
                         cut._point_key(1, 10.0, 20.0, None, None))
        self.assertNotEqual(cut._point_key(1, 10.0, 20.0, None, None),
                            cut._point_key(1, 11.0, 20.0, None, None))
        self.assertEqual(cut._point_key(3, None, None, None, None), ("idx", 3))
        self.assertEqual(cut._point_key(-1, None, None, 0.5, 0.25),
                         ("rxry", 0.5, 0.25))
        self.assertIsNone(cut._point_key(None, None, None, None, None))

        items = [
            (0, "map_enter", {"room": "04"}),
            (10, "room_enter", {"room": "04"}),
            (10, "attempt_start", {"room": "04", "kind": "enter"}),
            (500, "respawn_point", {
                "room": "04", "kind": "enter", "idx": 0,
                "x": 240.0, "y": 168.0, "rx": 0.5, "ry": 0.91304,
            }),
            (1000, "respawn_point", {
                "room": "04", "kind": "checkpoint", "idx": 1,
                "x": 32.0, "y": 168.0, "rx": 0.06667, "ry": 0.91304,
            }),
            (1500, "death", {"room": "04"}),
            (2000, "attempt_start", {"room": "04", "kind": "respawn"}),
            (2500, "respawn_point", {
                "room": "04", "kind": "checkpoint", "idx": 1,
                "x": 64.0, "y": 168.0, "rx": 0.13333, "ry": 0.91304,
            }),
            (2700, "respawn_point", {
                "room": "04", "kind": "checkpoint", "idx": 2,
                "x": 64.0, "y": 168.0, "rx": 0.13333, "ry": 0.91304,
            }),
            (3000, "room_clear", {"from": "04", "to": "05"}),
            (3010, "room_enter", {"room": "05"}),
            (3010, "attempt_start", {"room": "05", "kind": "enter"}),
            (4000, "room_clear", {"from": "05", "to": "Finish"}),
            (4500, "hub_enter", {}),
        ]
        cl, _ = analyze_mem(items, duration=20.0)
        clip = cl["segments"][0]
        checkpoints = [n for n in clip["route"] if n["kind"] == "checkpoint"]
        self.assertEqual(len(checkpoints), 2)
        self.assertEqual(clip["checkpoint_count"], 2)
        self.assertEqual([n["x"] for n in checkpoints], [32.0, 64.0])
        self.assertEqual([n["idx"] for n in checkpoints], [1, 1])
        self.assertTrue(clip["spliced"])
        self.assertEqual(clip["pieces"], [
            {"start": 0.01, "end": 1.25},
            {"start": 2.0, "end": 3.01},
        ])

    def test_progress_reset_before_state_restore_out_of_order(self):
        items = [
            (0, "map_enter", {"room": "04"}),
            (10, "room_enter", {"room": "04"}),
            (10, "attempt_start", {"room": "04", "kind": "enter"}),
            (1000, "respawn_point", {
                "room": "04", "kind": "enter", "idx": 0,
                "x": 240.0, "y": 168.0, "rx": 0.5, "ry": 0.91304,
            }),
            (2000, "respawn_point", {
                "room": "04", "kind": "checkpoint", "idx": 1,
                "x": 32.0, "y": 168.0, "rx": 0.06667, "ry": 0.91304,
            }),
            (2500, "death", {"room": "04"}),
            (3000, "attempt_start", {"room": "04", "kind": "respawn"}),
            (3100, "respawn_point", {
                "room": "04", "kind": "checkpoint", "idx": 2,
                "x": 96.0, "y": 168.0, "rx": 0.2, "ry": 0.91304,
            }),
            (3200, "state_restore", {"room": "04"}),
            (3201, "progress_reset", {
                "room": "04", "reason": "state_restore", "idx": 5,
                "x": 120.0, "y": 168.0, "rx": 0.25, "ry": 0.91304,
            }),
            (3500, "respawn_point", {
                "room": "04", "kind": "checkpoint", "idx": 3,
                "x": 60.0, "y": 168.0, "rx": 0.125, "ry": 0.91304,
            }),
            (5500, "room_clear", {
                "from": "04", "to": "05",
                "px": 8.0, "py": 160.0, "prx": 0.01667, "pry": 0.86957,
            }),
            (5510, "room_enter", {"room": "05"}),
            (5510, "attempt_start", {"room": "05", "kind": "enter"}),
            (7500, "room_clear", {"from": "05", "to": "Finish"}),
            (8000, "hub_enter", {}),
        ]
        cl, _ = analyze_mem(items, duration=20.0)
        clip = cl["segments"][0]
        self.assertAlmostEqual(clip["start"], 3.2, places=6)
        self.assertAlmostEqual(clip["end"], 5.51, places=6)
        self.assertEqual(clip["pieces"], [{"start": 3.2, "end": 5.51}])
        self.assertFalse(clip["spliced"])
        self.assertEqual(clip["checkpoint_count"], 1)
        self.assertEqual([n["kind"] for n in clip["route"]],
                         ["enter", "checkpoint", "exit"])
        self.assertEqual(clip["route"][0]["idx"], 5)
        self.assertEqual(clip["route"][1]["idx"], 3)
        self.assertNotIn(2, [n["idx"] for n in clip["route"]])

    def test_progress_reset_before_state_restore_new_order(self):
        items = [
            (0, "map_enter", {"room": "04"}),
            (10, "room_enter", {"room": "04"}),
            (10, "attempt_start", {"room": "04", "kind": "enter"}),
            (1000, "respawn_point", {
                "room": "04", "kind": "enter", "idx": 0,
                "x": 240.0, "y": 168.0, "rx": 0.5, "ry": 0.91304,
            }),
            (2000, "respawn_point", {
                "room": "04", "kind": "checkpoint", "idx": 1,
                "x": 32.0, "y": 168.0, "rx": 0.06667, "ry": 0.91304,
            }),
            (2500, "death", {"room": "04"}),
            (3000, "attempt_start", {"room": "04", "kind": "respawn"}),
            (3100, "respawn_point", {
                "room": "04", "kind": "checkpoint", "idx": 2,
                "x": 96.0, "y": 168.0, "rx": 0.2, "ry": 0.91304,
            }),
            (3200, "progress_reset", {
                "room": "04", "reason": "state_restore", "idx": 5,
                "x": 120.0, "y": 168.0, "rx": 0.25, "ry": 0.91304,
            }),
            (3201, "state_restore", {"room": "04"}),
            (3500, "respawn_point", {
                "room": "04", "kind": "checkpoint", "idx": 3,
                "x": 60.0, "y": 168.0, "rx": 0.125, "ry": 0.91304,
            }),
            (5500, "room_clear", {
                "from": "04", "to": "05",
                "px": 8.0, "py": 160.0, "prx": 0.01667, "pry": 0.86957,
            }),
            (5510, "room_enter", {"room": "05"}),
            (5510, "attempt_start", {"room": "05", "kind": "enter"}),
            (7500, "room_clear", {"from": "05", "to": "Finish"}),
            (8000, "hub_enter", {}),
        ]
        cl, _ = analyze_mem(items, duration=20.0)
        clip = cl["segments"][0]
        self.assertAlmostEqual(clip["start"], 3.201, places=6)
        self.assertAlmostEqual(clip["end"], 5.51, places=6)
        self.assertEqual(clip["pieces"], [{"start": 3.201, "end": 5.51}])
        self.assertFalse(clip["spliced"])
        self.assertEqual(clip["checkpoint_count"], 1)
        self.assertEqual([n["kind"] for n in clip["route"]],
                         ["enter", "checkpoint", "exit"])
        self.assertEqual(clip["route"][0]["idx"], 5)
        self.assertEqual(clip["route"][1]["idx"], 3)
        self.assertNotIn(2, [n["idx"] for n in clip["route"]])

    def test_state_restore_room_change_no_extra_attempt(self):
        items = [
            (0, "map_enter", {"room": "A"}),
            (10, "room_enter", {"room": "A"}),
            (10, "attempt_start", {"room": "A", "kind": "enter"}),
            (2000, "progress_reset", {"room": "B", "reason": "state_restore"}),
            (2000, "state_restore", {"room": "B"}),
            (2000, "room_enter", {"room": "B", "kind": "restore"}),
            (5000, "room_clear", {"from": "B", "to": "Finish"}),
            (5500, "hub_enter", {}),
        ]
        cl, internal = analyze_mem(items, duration=20.0)
        self.assertEqual([c["room"] for c in cl["segments"]], ["B"])
        b = cl["segments"][0]
        self.assertAlmostEqual(b["start"], 2.0, places=6)
        self.assertEqual(b["clear_ts"], T0 + 5000)
        self.assertEqual([a["result"] for a in internal["attempts"]],
                         ["abandoned", "success"])
        self.assertEqual(internal["attempts"][0]["room"], "A")
        self.assertEqual(internal["attempts"][0]["reason"], "state_restore")
        self.assertEqual(internal["attempts"][1]["room"], "B")
        self.assertEqual(internal["attempts"][1]["start_ts"], T0 + 2000)
        self.assertEqual(len(internal["attempts"]), 2)
        visited = {v["room"]: v for v in cl["visited"]}
        self.assertFalse(visited["A"]["cleared"])
        self.assertTrue(visited["B"]["cleared"])
        self.assertNotIn("missing_room_enter", codes(cl))

    def test_old_ledger_v3_fields_defaults(self):
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (10, "room_enter", {"room": "1-A"}),
            (10, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (2000, "death", {"room": "1-A"}),
            (3000, "attempt_start", {"room": "1-A", "kind": "respawn"}),
            (4000, "room_clear", {"from": "1-A", "to": "2-B"}),
            (4010, "room_enter", {"room": "2-B"}),
            (4010, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (6000, "room_clear", {"from": "2-B", "to": "Finish"}),
            (6500, "hub_enter", {}),
        ]
        cl, _ = analyze_mem(items, duration=20.0)
        self.assertEqual(len(cl["clips"]), 2)
        for clip in cl["clips"]:
            self.assertEqual(clip["route"], [])
            self.assertEqual(clip["pieces"], [{"start": clip["start"], "end": clip["end"]}])
            self.assertFalse(clip["spliced"])
            self.assertEqual(clip["checkpoint_count"], 0)
        for room in cl["rooms"]:
            for clip in room["clips"]:
                self.assertEqual(clip["route"], [])
                self.assertEqual(clip["pieces"],
                                 [{"start": clip["start"], "end": clip["end"]}])
                self.assertFalse(clip["spliced"])
                self.assertEqual(clip["checkpoint_count"], 0)
        self.assertEqual(cl["segments"][0]["route"], [])
        self.assertEqual(cl["segments"][0]["pieces"],
                         [{"start": 3.0, "end": 4.01}])
        self.assertNotIn("pieces", cl["film"]["segments"][0])


class CliTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="cut_cli_")
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_version(self):
        res = run_cut("version")
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn(cut.VERSION, res.stdout)

    def test_analyze_cli_and_errors(self):
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (20, "room_enter", {"room": "1-A"}),
            (20, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (3020, "death", {"room": "1-A"}),
            (5020, "attempt_start", {"room": "1-A", "kind": "respawn"}),
            (8020, "room_clear", {"from": "1-A", "to": "2-B"}),
            (8120, "room_enter", {"room": "2-B"}),
            (8120, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (9500, "room_clear", {"from": "2-B", "to": "Finish"}),
            (10000, "hub_enter", {}),
        ]
        sd = write_session(self.root, "sess1", items, session_id="20261216-213000")
        res = run_cut("analyze", str(sd), "--offset-ms", "100", "--fps", "30")
        self.assertEqual(res.returncode, 0, res.stderr)
        cl_path = sd / "cutlist.json"
        self.assertTrue(cl_path.is_file())
        cl = json.loads(cl_path.read_text(encoding="utf-8"))
        self.assertEqual(cl["v"], 1)
        self.assertEqual(cl["session"], "20261216-213000")
        self.assertEqual(cl["fps"], 30)
        self.assertEqual(cl["offset_ms"], 100)
        # No master.mkv in this test session -> fallback duration = last event + 1s + offset
        self.assertAlmostEqual(cl["master_duration"], 11.1, places=3)
        self.assertIn("master_missing", codes(cl))
        self.assertIn("duration_fallback", codes(cl))
        self.assertEqual([r["room"] for r in cl["rooms"]], ["1-A", "2-B"])
        self.assertEqual(cl["visited"], [
            {"room": "1-A", "attempts": 2, "deaths": 1, "cleared": True, "berry": False},
            {"room": "2-B", "attempts": 1, "deaths": 0, "cleared": True, "berry": False},
        ])
        self.assertAlmostEqual(cl["rooms"][0]["start"], 5.12, places=6)
        self.assertAlmostEqual(cl["rooms"][0]["end"], 8.22, places=6)
        self.assertEqual(cl["drops"][0]["reason"], "death")
        self.assertEqual(
            cl["film"]["segments"][0],
            {"src": "master.mkv", "start": 5.12, "end": 8.22},
        )
        # No master -> no clips directory produced.
        self.assertFalse((sd / "clips").exists())

        # Re-running analyze overwrites cutlist.json idempotently.
        res_again = run_cut("analyze", str(sd), "--offset-ms", "100", "--fps", "30")
        self.assertEqual(res_again.returncode, 0, res_again.stderr)
        cl2 = json.loads(cl_path.read_text(encoding="utf-8"))
        self.assertEqual(cl, cl2)

        # Missing directory / files.
        res = run_cut("analyze", str(self.root / "does-not-exist"))
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("not found", res.stderr.lower())

        empty = self.root / "empty_sess"
        empty.mkdir()
        res = run_cut("analyze", str(empty))
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("session.json", res.stderr)

        bad = self.root / "bad_json"
        bad.mkdir()
        (bad / "session.json").write_text(
            json.dumps({"id": "x", "start_wall_ms": T0}), encoding="utf-8"
        )
        (bad / "events.jsonl").write_text(
            json.dumps({"ts": T0, "type": "map_enter"}) + "\n{not json}\n", encoding="utf-8"
        )
        res = run_cut("analyze", str(bad))
        self.assertEqual(res.returncode, 0, res.stderr)
        cl_bad = json.loads((bad / "cutlist.json").read_text(encoding="utf-8"))
        bad_warns = [w for w in cl_bad["warnings"] if w["code"] == "bad_event_line"]
        self.assertEqual(len(bad_warns), 1)
        self.assertIn("skipped 1", bad_warns[0]["msg"])

        # Explicitly bad --ffmpeg path is a clear error.
        res = run_cut("analyze", str(sd), "--ffmpeg", str(self.root / "no-ffmpeg.exe"))
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("ffmpeg", res.stderr.lower())

    def test_analyze_skips_truncated_tail_line(self):
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (50, "room_enter", {"room": "1-A"}),
            (50, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (4050, "room_clear", {"from": "1-A", "to": "2-B"}),
            (4100, "room_enter", {"room": "2-B"}),
            (4100, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (8100, "room_clear", {"from": "2-B", "to": "Finish"}),
            (8200, "hub_enter", {}),
        ]
        sd = write_session(self.root, "sess_trunc_tail", items, session_id="20261217-010000")
        res = run_cut("analyze", str(sd))
        self.assertEqual(res.returncode, 0, res.stderr)
        cl_before = json.loads((sd / "cutlist.json").read_text(encoding="utf-8"))
        self.assertNotIn("bad_event_line", codes(cl_before))

        with open(sd / "events.jsonl", "a", encoding="utf-8", newline="\n") as fh:
            fh.write('{"ts": 123, "type": "room_c')
        res = run_cut("analyze", str(sd))
        self.assertEqual(res.returncode, 0, res.stderr)
        cl_after = json.loads((sd / "cutlist.json").read_text(encoding="utf-8"))
        self.assertEqual(cl_after["rooms"], cl_before["rooms"])
        self.assertEqual(cl_after["clips"], cl_before["clips"])
        self.assertEqual(cl_after["rooms"][0]["room"], "1-A")
        self.assertEqual(cl_after["rooms"][1]["room"], "2-B")
        bad_warns = [w for w in cl_after["warnings"] if w["code"] == "bad_event_line"]
        self.assertEqual(len(bad_warns), 1)
        self.assertIn("skipped 1", bad_warns[0]["msg"])

    def test_analyze_pure_bad_event_lines_no_crash(self):
        sd = write_session(
            self.root,
            "sess_all_bad",
            [],
            session_id="20261217-010500",
            raw_lines=["{not json", '{"ts": "oops", "type": "map_enter"}', "[1, 2, 3]"],
        )
        res = run_cut("analyze", str(sd))
        self.assertEqual(res.returncode, 0, res.stderr)
        cl = json.loads((sd / "cutlist.json").read_text(encoding="utf-8"))
        self.assertEqual(cl["rooms"], [])
        self.assertEqual(cl["clips"], [])
        bad_warns = [w for w in cl["warnings"] if w["code"] == "bad_event_line"]
        self.assertEqual(len(bad_warns), 1)
        self.assertIn("skipped 3", bad_warns[0]["msg"])
        self.assertIn("no_map_enter", codes(cl))

    def test_live_clip_missing_raw_errors(self):
        sd = write_session(self.root, "sess_live_err", [
            (0, "map_enter", {"room": "1-A"}),
            (100, "hub_enter", {}),
        ])
        missing = self.root / "no-such-raw.mkv"
        res = run_cut("live-clip", str(sd), "--raw", str(missing))
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("raw video not found", res.stderr)
        self.assertFalse((sd / "cutlist.json").exists())

    def test_export_errors(self):
        sd = write_session(self.root, "sess", [
            (0, "map_enter", {"room": "1-A"}),
            (100, "hub_enter", {}),
        ])
        res = run_cut("export", str(sd), "--ffmpeg", str(self.root / "nope.exe"))
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("ffmpeg", res.stderr.lower())

        res = run_cut("export", str(self.root / "missing"))
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("not found", res.stderr.lower())

        if FFMPEG:
            # ffmpeg is available -> export fails because there are no rooms.
            res = run_cut("export", str(sd))
            self.assertNotEqual(res.returncode, 0)
            self.assertIn("no completed rooms", res.stderr)
            self.assertFalse((sd / "film.mp4").exists())


    def test_hwdec_options_and_av1_detection(self):
        parser = cut.build_parser()
        self.assertEqual(parser.parse_args(["analyze", "x", "--hwdec", "off"]).hwdec, "off")
        self.assertEqual(parser.parse_args(["export", "x", "--hwdec", "off"]).hwdec, "off")
        self.assertEqual(parser.parse_args(["analyze", "x"]).hwdec, "auto")
        mp4 = self.root / "h264.mp4"
        res = subprocess.run(
            [FFMPEG, "-y", "-hide_banner", "-loglevel", "error",
             "-f", "lavfi", "-i", "testsrc2=s=160x90:r=30:d=0.5",
             "-c:v", "libx264", "-pix_fmt", "yuv420p", str(mp4)],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=60,
        )
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertEqual(cut.hw_decode_args(FFMPEG, mp4, "auto"), [])
        self.assertEqual(cut.hw_decode_args(FFMPEG, mp4, "off"), [])
        # AV1 source: detected as av1, uses av1_cuvid when the build has it; off disables it.
        av1 = self.root / "av1.mkv"
        res = subprocess.run(
            [FFMPEG, "-y", "-hide_banner", "-loglevel", "error",
             "-f", "lavfi", "-i", "testsrc2=s=160x90:r=30:d=0.5",
             "-c:v", "libaom-av1", "-cpu-used", "8", "-b:v", "200k", "-pix_fmt", "yuv420p", str(av1)],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=120,
        )
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertEqual(cut.source_video_codec(FFMPEG, av1), "av1")
        args = cut.hw_decode_args(FFMPEG, av1, "auto")
        if cut._ffmpeg_has_decoder(FFMPEG, "av1_cuvid"):
            self.assertEqual(args, ["-c:v", "av1_cuvid"])
        self.assertEqual(cut.hw_decode_args(FFMPEG, av1, "off"), [])

    def test_checkpoint_cli_args_and_validation(self):
        parser = cut.build_parser()
        self.assertIsNone(parser.parse_args(["export", "x"]).render_order_file)
        self.assertNotIn("render_order_file", vars(parser.parse_args(["analyze", "x"])))
        self.assertEqual(
            parser.parse_args(["export", "x", "--render-order-file", "order.json"]).render_order_file,
            "order.json",
        )
        an = parser.parse_args(["analyze", "x"])
        self.assertEqual(an.checkpoint_splice, "on")
        self.assertEqual(an.cp_tail, 0.25)
        an2 = parser.parse_args([
            "analyze", "x", "--checkpoint-splice", "off", "--cp-tail", "0",
        ])
        self.assertEqual(an2.checkpoint_splice, "off")
        self.assertEqual(an2.cp_tail, 0.0)
        ex = parser.parse_args(["export", "x"])
        self.assertEqual(ex.checkpoint_splice, "on")
        self.assertEqual(ex.cp_tail, 0.25)
        ex2 = parser.parse_args([
            "export", "x", "--checkpoint-splice", "off", "--cp-tail", "0.5",
        ])
        self.assertEqual(ex2.checkpoint_splice, "off")
        self.assertEqual(ex2.cp_tail, 0.5)

        sd = write_session(self.root, "sess_cp_err", [
            (0, "map_enter", {"room": "1-A"}),
            (100, "hub_enter", {}),
        ])
        for argv in (
            ("analyze", str(sd), "--cp-tail", "-0.1"),
            ("export", str(sd), "--cp-tail", "-1"),
        ):
            res = run_cut(*argv)
            self.assertNotEqual(res.returncode, 0)
            self.assertIn("--cp-tail", res.stderr)


@unittest.skipUnless(FFMPEG, "ffmpeg not available")
class E2ETests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not FFMPEG:
            raise unittest.SkipTest("ffmpeg not available")
        cls._tmp = tempfile.TemporaryDirectory(prefix="cut_e2e_")
        cls.root = Path(cls._tmp.name)
        cls.master = cls.root / "master.mkv"
        make_master(cls.master, seconds=20.0)
        cls.master_dur = ffprobe_duration(cls.master)

    def test_probe_media_fallback(self):
        info = cut.probe_media(self.master, ffmpeg=FFMPEG, ffprobe=FFPROBE)
        self.assertAlmostEqual(info["duration"], self.master_dur, delta=0.05)
        self.assertTrue(info["has_audio"])
        # Explicitly without ffprobe and with a bogus ffprobe path -> ffmpeg -i fallback.
        for bogus in (None, str(self.root / "no-such-ffprobe.exe")):
            fb = cut.probe_media(self.master, ffmpeg=FFMPEG, ffprobe=bogus)
            self.assertAlmostEqual(fb["duration"], info["duration"], places=3)
            self.assertTrue(fb["has_audio"])
        # Missing file -> no duration / no audio, no crash.
        missing = cut.probe_media(self.root / "missing.mkv", ffmpeg=FFMPEG, ffprobe=FFPROBE)
        self.assertIsNone(missing["duration"])
        self.assertFalse(missing["has_audio"])

    @classmethod
    def tearDownClass(cls):
        cls._tmp.cleanup()

    def _make_session(self, name: str, items, start_wall=T0, master=True, **kw):
        sd = write_session(self.root, name, items, start_wall=start_wall, **kw)
        if master:
            shutil.copyfile(self.master, sd / "master.mkv")
        return sd

    def test_video_encoder_selection(self):
        enc = cut.resolve_video_encoder(FFMPEG, "auto")
        self.assertIn(enc, ("h264_nvenc", "libx264"))
        self.assertEqual(cut.resolve_video_encoder(FFMPEG, "x264"), "libx264")
        # 强制 nvenc 在不可用时应回退，不抛异常
        self.assertIn(cut.resolve_video_encoder(FFMPEG, "nvenc"), ("h264_nvenc", "libx264"))

    def test_retry_hold_extends_previous_segment(self):
        """通过 A 后在 B 死了才过 → A 末尾多录 1 秒；--retry-hold 0 关闭；一命连续不延长。"""
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (10, "room_enter", {"room": "1-A"}),
            (10, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (4000, "room_clear", {"from": "1-A", "to": "2-B"}),
            (4010, "room_enter", {"room": "2-B"}),
            (4010, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (6000, "death", {"room": "2-B"}),
            (7000, "attempt_start", {"room": "2-B", "kind": "respawn"}),
            (10000, "room_clear", {"from": "2-B", "to": "3-C"}),
            (10010, "room_enter", {"room": "3-C"}),
            (10010, "attempt_start", {"room": "3-C", "kind": "enter"}),
            (12000, "room_clear", {"from": "3-C", "to": "Finish"}),
            (12500, "hub_enter", {}),
        ]
        sd = self._make_session("sess_hold", items, session_id="20261216-215000")
        res = run_cut("analyze", str(sd))
        self.assertEqual(res.returncode, 0, res.stderr)
        cl = json.loads((sd / "cutlist.json").read_text(encoding="utf-8"))
        self.assertEqual([(c["room"], c["start"], c["end"]) for c in cl["segments"]],
                         [("1-A", 0.01, 4.01), ("2-B", 7.0, 10.01), ("3-C", 10.01, 12.8)])
        # 默认 retry_hold=1.0 → 1-A 末尾 4.01 → 5.01
        res = run_cut("export", str(sd))
        self.assertEqual(res.returncode, 0, res.stderr)
        cl = json.loads((sd / "cutlist.json").read_text(encoding="utf-8"))
        segs = cl["film"]["segments"]
        self.assertEqual([(s["start"], s["end"]) for s in segs],
                         [(0.01, 5.01), (7.0, 10.01), (10.01, 12.8)])
        total = sum(s["end"] - s["start"] for s in segs)
        dur = cut.probe_media(sd / "film.mp4", ffmpeg=FFMPEG, ffprobe=FFPROBE)["duration"]
        self.assertAlmostEqual(dur, total, delta=0.12)
        # --retry-hold 0 关闭：1-A 回到 4.01
        res = run_cut("export", str(sd), "--retry-hold", "0", "--out", str(sd / "film_nohold.mp4"))
        self.assertEqual(res.returncode, 0, res.stderr)
        cl = json.loads((sd / "cutlist.json").read_text(encoding="utf-8"))
        segs = cl["film"]["segments"]
        self.assertEqual([(s["start"], s["end"]) for s in segs],
                         [(0.01, 4.01), (7.0, 10.01), (10.01, 12.8)])

    def test_analyze_and_export_flow(self):
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (50, "room_enter", {"room": "1-A"}),
            (50, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (2050, "death", {"room": "1-A"}),
            (4050, "attempt_start", {"room": "1-A", "kind": "respawn"}),
            (8050, "room_clear", {"from": "1-A", "to": "2-B"}),
            (8100, "room_enter", {"room": "2-B"}),
            (8100, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (12050, "room_clear", {"from": "2-B", "to": "3-C"}),
            (12100, "room_enter", {"room": "3-C"}),
            (12100, "attempt_start", {"room": "3-C", "kind": "enter"}),
            (16050, "room_clear", {"from": "3-C", "to": "Finish"}),
            (16150, "map_complete", {"room": "3-C"}),
            (16200, "map_exit", {"room": "3-C", "reason": "complete"}),
            (16500, "hub_enter", {"hub_kind": "after_complete"}),
        ]
        sd = self._make_session("sess_e2e", items, session_id="20261216-213000")
        res = run_cut("analyze", str(sd))
        self.assertEqual(res.returncode, 0, res.stderr)
        cl_path = sd / "cutlist.json"
        cl = json.loads(cl_path.read_text(encoding="utf-8"))
        self.assertEqual([r["room"] for r in cl["rooms"]], ["1-A", "2-B", "3-C"])
        expected = {"1-A": (4.05, 8.10), "2-B": (8.10, 12.10), "3-C": (12.10, 16.8)}
        for r in cl["rooms"]:
            s, e = expected[r["room"]]
            self.assertAlmostEqual(r["start"], s, places=6)
            self.assertAlmostEqual(r["end"], e, places=6)
            clip = sd / r["clip"]
            self.assertTrue(clip.is_file(), f"missing clip {clip}")
            info = cut.probe_media(clip, ffmpeg=FFMPEG, ffprobe=FFPROBE)
            dur = info["duration"]
            self.assertIsNotNone(dur, f"cannot probe clip {clip}: {info}")
            self.assertAlmostEqual(dur, e - s, delta=0.05, msg=f"{r['room']} duration {dur}")
            self.assertTrue(info["has_audio"], f"clip {clip} lost its audio track")
        self.assertEqual(len(cl["drops"]), 1)
        self.assertAlmostEqual(cl["drops"][0]["start"], 2.15, places=6)
        self.assertAlmostEqual(cl["drops"][0]["end"], 3.90, places=6)
        self.assertAlmostEqual(cl["master_duration"], self.master_dur, delta=0.05)
        self.assertTrue(cl["rooms"][2]["complete_heart"])

        total = sum(r["end"] - r["start"] for r in cl["rooms"])

        # Hard-cut export (default output path <session_dir>/film.mp4).
        res = run_cut("export", str(sd))
        self.assertEqual(res.returncode, 0, res.stderr)
        film = sd / "film.mp4"
        self.assertTrue(film.is_file())
        finfo = cut.probe_media(film, ffmpeg=FFMPEG, ffprobe=FFPROBE)
        dur = finfo["duration"]
        self.assertIsNotNone(dur)
        self.assertAlmostEqual(dur, total, delta=0.1, msg=f"hard-cut film duration {dur} vs {total}")
        self.assertTrue(finfo["has_audio"])
        cl = json.loads(cl_path.read_text(encoding="utf-8"))
        self.assertEqual(len(cl["film"]["segments"]), 3)
        self.assertEqual(cl["film"]["sessions"], ["20261216-213000"])
        self.assertAlmostEqual(cl["film"]["start"], 4.05, places=6)
        self.assertAlmostEqual(cl["film"]["end"], 16.8, places=6)
        self.assertFalse(cl["partial"])

        # Idempotent re-run to a custom --out path with fade 3 frames.
        out_fade = sd / "film_fade.mp4"
        res = run_cut("export", str(sd), "--fade", "3", "--out", str(out_fade))
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertTrue(out_fade.is_file())
        fade_info = cut.probe_media(out_fade, ffmpeg=FFMPEG, ffprobe=FFPROBE)
        dur_fade = fade_info["duration"]
        self.assertIsNotNone(dur_fade)
        self.assertAlmostEqual(dur_fade, total, delta=0.1, msg=f"fade film duration {dur_fade} vs {total}")
        self.assertTrue(fade_info["has_audio"])
        res = run_cut("export", str(sd), "--fade", "3", "--out", str(out_fade))
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertTrue(out_fade.is_file())

        # Multi-session merge: later session overrides shared rooms.
        s2_wall = T0 + 200_000
        s2_items = [
            (0, "map_enter", {"room": "2-B"}),
            (50, "room_enter", {"room": "2-B"}),
            (50, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (3050, "room_clear", {"from": "2-B", "to": "2-C"}),
            (3100, "room_enter", {"room": "2-C"}),
            (3100, "attempt_start", {"room": "2-C", "kind": "enter"}),
            (7050, "room_clear", {"from": "2-C", "to": "Finish"}),
            (7150, "map_complete", {"room": "2-C"}),
            (7200, "map_exit", {"room": "2-C", "reason": "complete"}),
            (7500, "hub_enter", {"hub_kind": "after_complete"}),
        ]
        sd2 = self._make_session(
            "sess_e2e_2", s2_items, start_wall=s2_wall, session_id="20261216-213500"
        )
        merged_out = sd / "film_merged.mp4"
        res = run_cut("export", str(sd), "--sessions", str(sd2), "--out", str(merged_out))
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertTrue(merged_out.is_file())
        cl = json.loads((sd / "cutlist.json").read_text(encoding="utf-8"))
        film = cl["film"]
        self.assertEqual(film["sessions"], ["20261216-213000", "20261216-213500"])
        segs = film["segments"]
        self.assertEqual(len(segs), 4)
        # session order by clear wall ts: s1 1-A, s1 3-C, s2 2-B, s2 2-C
        self.assertEqual([s["session"] for s in segs],
                         ["20261216-213000", "20261216-213000",
                          "20261216-213500", "20261216-213500"])
        # 跨场次的间隔不算「房间内重试」，不延长
        self.assertEqual([(s["start"], s["end"]) for s in segs], [
            (4.05, 8.10), (12.10, 16.8), (0.05, 3.10), (3.10, 7.8),
        ])
        merged_dur = ffprobe_duration(merged_out)
        total_merged = sum(s["end"] - s["start"] for s in segs)
        self.assertAlmostEqual(merged_dur, total_merged, delta=0.12,
                               msg=f"merged film duration {merged_dur} vs {total_merged}")

        # Partial export of a session with no hub_enter still works with --partial.
        p_items = [
            (0, "map_enter", {"room": "1-A"}),
            (50, "room_enter", {"room": "1-A"}),
            (50, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (3050, "room_clear", {"from": "1-A", "to": "2-B"}),
            (3100, "room_enter", {"room": "2-B"}),
            (3100, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (5000, "map_exit", {"room": "2-B", "reason": "abandon"}),
        ]
        sd3 = self._make_session("sess_partial", p_items, session_id="20261216-214000", partial=True)
        res = run_cut("export", str(sd3), "--partial")
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertTrue((sd3 / "film.mp4").is_file())
        cl3 = json.loads((sd3 / "cutlist.json").read_text(encoding="utf-8"))
        self.assertTrue(cl3["partial"])
        self.assertAlmostEqual(cl3["master_duration"], self.master_dur, delta=0.05)
        self.assertAlmostEqual(cl3["film"]["end"], self.master_dur, delta=0.05)
        self.assertEqual(len(cl3["film"]["segments"]), 1)
        self.assertEqual(len(cl3["drops"]), 1)
        self.assertEqual(cl3["drops"][0]["reason"], "map_exit")
        self.assertAlmostEqual(cl3["drops"][0]["start"], 5.0, places=6)

    def test_export_render_order_file(self):
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (50, "room_enter", {"room": "1-A"}),
            (50, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (4050, "room_clear", {"from": "1-A", "to": "2-B"}),
            (4100, "room_enter", {"room": "2-B"}),
            (4100, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (8100, "room_clear", {"from": "2-B", "to": "3-C"}),
            (8150, "room_enter", {"room": "3-C"}),
            (8150, "attempt_start", {"room": "3-C", "kind": "enter"}),
            (12150, "room_clear", {"from": "3-C", "to": "Finish"}),
            (12200, "hub_enter", {}),
        ]
        sd = self._make_session("sess_order", items, session_id="20261217-130000")
        res = run_cut("analyze", str(sd))
        self.assertEqual(res.returncode, 0, res.stderr)
        cl = json.loads((sd / "cutlist.json").read_text(encoding="utf-8"))
        by_room = {c["room"]: c for c in cl["clips"]}
        order = [
            {"session_id": "20261217-130000", "clip_id": by_room["3-C"]["id"]},
            {"session_id": "20261217-130000", "clip_id": by_room["1-A"]["id"]},
        ]
        order_path = self.root / "render_order_sess_order.json"
        order_path.write_text(json.dumps(order), encoding="utf-8")
        out = sd / "film_order.mp4"
        res = run_cut("export", str(sd), "--render-order-file", str(order_path), "--out", str(out))
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertTrue(out.is_file())
        cl2 = json.loads((sd / "cutlist.json").read_text(encoding="utf-8"))
        segs = cl2["film"]["segments"]
        self.assertEqual(len(segs), 2)
        expected = [by_room["3-C"], by_room["1-A"]]
        self.assertEqual([(s["start"], s["end"]) for s in segs],
                         [(c["start"], c["end"]) for c in expected])
        total = sum(c["end"] - c["start"] for c in expected)
        dur = ffprobe_duration(out)
        self.assertAlmostEqual(dur, total, delta=0.12,
                               msg=f"render-order film duration {dur} vs {total}")

    def test_live_clip_incremental_and_reuse(self):
        items = [
            (0, "map_enter", {"room": "1-A"}),
            (10, "room_enter", {"room": "1-A"}),
            (10, "attempt_start", {"room": "1-A", "kind": "enter"}),
            (2000, "room_clear", {"from": "1-A", "to": "2-B"}),
            (2010, "room_enter", {"room": "2-B"}),
            (2010, "attempt_start", {"room": "2-B", "kind": "enter"}),
            (4000, "room_clear", {"from": "2-B", "to": "3-C"}),
            (4010, "room_enter", {"room": "3-C"}),
            (4010, "attempt_start", {"room": "3-C", "kind": "enter"}),
        ]
        sd = write_session(self.root, "sess_live", items, session_id="20261217-140000")
        raw = self.root / "live_raw_a.mkv"
        shutil.copyfile(self.master, raw)

        res = run_cut("live-clip", str(sd), "--raw", str(raw), "--encoder", "x264")
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn("2 new / 2 total", res.stdout)
        cl_path = sd / "cutlist.json"
        self.assertTrue(cl_path.is_file())
        cl1 = json.loads(cl_path.read_text(encoding="utf-8"))
        self.assertEqual(len(cl1["clips"]), 2)
        self.assertEqual([c["room"] for c in cl1["clips"]], ["1-A", "2-B"])
        # Live tail may contain an unfinished attempt; it must not fail live-clip.
        self.assertIn("unterminated_attempt", codes(cl1))

        def snapshot(clip: dict) -> tuple[int, str]:
            p = sd / clip["clip"]
            self.assertTrue(p.is_file(), f"missing clip {p}")
            self.assertGreater(p.stat().st_size, 0)
            digest = hashlib.sha256(p.read_bytes()).hexdigest()
            return p.stat().st_mtime_ns, digest

        before = [snapshot(c) for c in cl1["clips"]]

        # Append the third room clear plus the start of the next room.
        with open(sd / "events.jsonl", "a", encoding="utf-8", newline="\n") as fh:
            for seq, (rel_ms, typ, fields) in enumerate([
                (6000, "room_clear", {"from": "3-C", "to": "4-D"}),
                (6010, "room_enter", {"room": "4-D"}),
                (6010, "attempt_start", {"room": "4-D", "kind": "enter"}),
            ], 10):
                ev = {"v": 1, "seq": seq, "ts": T0 + rel_ms, "type": typ}
                ev.update(fields)
                fh.write(json.dumps(ev, ensure_ascii=False) + "\n")

        res2 = run_cut("live-clip", str(sd), "--raw", str(raw), "--encoder", "x264")
        self.assertEqual(res2.returncode, 0, res2.stderr)
        self.assertIn("1 new / 3 total", res2.stdout)
        cl2 = json.loads(cl_path.read_text(encoding="utf-8"))
        self.assertEqual(len(cl2["clips"]), 3)
        self.assertEqual([c["room"] for c in cl2["clips"]], ["1-A", "2-B", "3-C"])
        # Existing clips were reused untouched (not re-encoded, mtime + content same).
        self.assertEqual([snapshot(c) for c in cl2["clips"][:2]], before)
        after = snapshot(cl2["clips"][2])
        self.assertGreater(after[0], 0)
        # No stale clips removed.
        self.assertEqual(len(list((sd / "clips").glob("*.mp4"))), 3)

    def test_live_clip_checkpoint_splice(self):
        items = [
            (0, "map_enter", {"room": "04"}),
            (50, "room_enter", {"room": "04"}),
            (50, "attempt_start", {"room": "04", "kind": "enter"}),
            (1000, "respawn_point", {
                "room": "04", "kind": "enter", "idx": 0,
                "x": 240.0, "y": 168.0, "rx": 0.5, "ry": 0.91304,
            }),
            (4000, "respawn_point", {
                "room": "04", "kind": "checkpoint", "idx": 1,
                "x": 32.0, "y": 168.0, "rx": 0.06667, "ry": 0.91304,
                "px": 40.0, "py": 164.0, "prx": 0.08333, "pry": 0.8913,
            }),
            (5000, "death", {"room": "04"}),
            (6000, "attempt_start", {"room": "04", "kind": "respawn"}),
            (12000, "room_clear", {
                "from": "04", "to": "05",
                "px": 8.0, "py": 160.0, "prx": 0.01667, "pry": 0.86957,
            }),
            (12050, "room_enter", {"room": "05"}),
            (12050, "attempt_start", {"room": "05", "kind": "enter"}),
        ]
        sd = write_session(self.root, "sess_live_splice", items, session_id="20261217-141000")
        raw = self.root / "live_raw_b.mkv"
        shutil.copyfile(self.master, raw)

        res = run_cut("live-clip", str(sd), "--raw", str(raw), "--encoder", "x264")
        self.assertEqual(res.returncode, 0, res.stderr)
        cl = json.loads((sd / "cutlist.json").read_text(encoding="utf-8"))
        self.assertEqual(len(cl["clips"]), 1)
        clip = cl["clips"][0]
        self.assertEqual(clip["room"], "04")
        self.assertTrue(clip["spliced"])
        self.assertEqual(clip["pieces"], [
            {"start": 0.05, "end": 4.25},
            {"start": 6.0, "end": 12.05},
        ])
        clip_path = sd / clip["clip"]
        self.assertTrue(clip_path.is_file(), f"missing clip {clip_path}")
        info = cut.probe_media(clip_path, ffmpeg=FFMPEG, ffprobe=FFPROBE)
        self.assertIsNotNone(info["duration"], info)
        self.assertTrue(info["has_audio"])
        piece_total = sum(p["end"] - p["start"] for p in clip["pieces"])
        self.assertAlmostEqual(piece_total, 10.25, places=6)
        self.assertAlmostEqual(info["duration"], piece_total, delta=0.18,
                               msg=f"spliced live clip duration {info['duration']} vs {piece_total}")

    def test_checkpoint_splice_clip_and_export(self):
        items = [
            (0, "map_enter", {"room": "04"}),
            (50, "room_enter", {"room": "04"}),
            (50, "attempt_start", {"room": "04", "kind": "enter"}),
            (1000, "respawn_point", {
                "room": "04", "kind": "enter", "idx": 0,
                "x": 240.0, "y": 168.0, "rx": 0.5, "ry": 0.91304,
            }),
            (4000, "respawn_point", {
                "room": "04", "kind": "checkpoint", "idx": 1,
                "x": 32.0, "y": 168.0, "rx": 0.06667, "ry": 0.91304,
                "px": 40.0, "py": 164.0, "prx": 0.08333, "pry": 0.8913,
            }),
            (5000, "death", {"room": "04"}),
            (6000, "attempt_start", {"room": "04", "kind": "respawn"}),
            (12000, "room_clear", {
                "from": "04", "to": "05",
                "px": 8.0, "py": 160.0, "prx": 0.01667, "pry": 0.86957,
            }),
            (12050, "room_enter", {"room": "05"}),
            (12050, "attempt_start", {"room": "05", "kind": "enter"}),
            (15000, "room_clear", {"from": "05", "to": "Finish"}),
            (15500, "hub_enter", {}),
        ]
        sd = self._make_session("sess_v3_splice", items, session_id="20261217-120000")

        # analyze (default checkpoint-splice on): 拼接 clip 时长≈两 piece 之和
        res = run_cut("analyze", str(sd))
        self.assertEqual(res.returncode, 0, res.stderr)
        cl = json.loads((sd / "cutlist.json").read_text(encoding="utf-8"))
        clip = cl["segments"][0]
        self.assertEqual(clip["room"], "04")
        self.assertTrue(clip["spliced"])
        self.assertEqual(clip["pieces"], [
            {"start": 0.05, "end": 4.25},
            {"start": 6.0, "end": 12.05},
        ])
        self.assertEqual([n["kind"] for n in clip["route"]],
                         ["enter", "checkpoint", "exit"])
        self.assertEqual(clip["checkpoint_count"], 1)
        piece_total = sum(p["end"] - p["start"] for p in clip["pieces"])
        self.assertAlmostEqual(piece_total, 10.25, places=6)
        clip_path = sd / clip["clip"]
        self.assertTrue(clip_path.is_file(), f"missing clip {clip_path}")
        info = cut.probe_media(clip_path, ffmpeg=FFMPEG, ffprobe=FFPROBE)
        self.assertIsNotNone(info["duration"], info)
        self.assertTrue(info["has_audio"])
        self.assertAlmostEqual(info["duration"], piece_total, delta=0.18,
                               msg=f"spliced clip duration {info['duration']} vs {piece_total}")

        # export: segment carries pieces; film duration ≈ sum of piece durations
        res = run_cut("export", str(sd))
        self.assertEqual(res.returncode, 0, res.stderr)
        cl_exp = json.loads((sd / "cutlist.json").read_text(encoding="utf-8"))
        segs = cl_exp["film"]["segments"]
        self.assertEqual(len(segs), 2)
        self.assertEqual(segs[0]["pieces"], [
            {"start": 0.05, "end": 4.25},
            {"start": 6.0, "end": 12.05},
        ])
        self.assertNotIn("pieces", segs[1])
        expected_film = 0.0
        for seg in segs:
            parts = seg.get("pieces") or [seg]
            expected_film += sum(p["end"] - p["start"] for p in parts)
        self.assertAlmostEqual(expected_film, 14.0, places=6)
        finfo = cut.probe_media(sd / "film.mp4", ffmpeg=FFMPEG, ffprobe=FFPROBE)
        self.assertIsNotNone(finfo["duration"], finfo)
        self.assertAlmostEqual(finfo["duration"], expected_film, delta=0.2,
                               msg=f"spliced film duration {finfo['duration']} vs {expected_film}")

        # analyze --checkpoint-splice off: 单 piece 对照（只保留成功 attempt）
        res = run_cut("analyze", str(sd), "--checkpoint-splice", "off")
        self.assertEqual(res.returncode, 0, res.stderr)
        cl_off = json.loads((sd / "cutlist.json").read_text(encoding="utf-8"))
        off_clip = cl_off["segments"][0]
        self.assertFalse(off_clip["spliced"])
        self.assertEqual(off_clip["pieces"], [{"start": 6.0, "end": 12.05}])
        self.assertEqual([n["kind"] for n in off_clip["route"]],
                         ["enter", "checkpoint", "exit"])
        off_path = sd / off_clip["clip"]
        self.assertTrue(off_path.is_file(), f"missing clip {off_path}")
        off_info = cut.probe_media(off_path, ffmpeg=FFMPEG, ffprobe=FFPROBE)
        self.assertIsNotNone(off_info["duration"], off_info)
        self.assertAlmostEqual(off_info["duration"], 6.05, delta=0.18,
                               msg=f"single clip duration {off_info['duration']} vs 6.05")


if __name__ == "__main__":
    unittest.main(verbosity=2)
