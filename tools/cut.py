#!/usr/bin/env python3
"""Celeste Auto Run Cut desk (内部代号 ClearCut) offline cut script.

Pure Python 3.13 standard library.  Contract: docs/契约.md sections 3-4.

Commands:
    python cut.py analyze <session_dir> [--offset-ms N] [--fps 60] [--ffmpeg PATH]
    python cut.py export  <session_dir> [--sessions DIR ...] [--fade FRAMES]
                          [--partial] [--out PATH] [--ffmpeg PATH]
    python cut.py live-clip <session_dir> --raw <raw_mkv> [--fps 60]
                            [--checkpoint-splice on|off] [--cp-tail 0.25]
                            [--ffmpeg PATH] [--ffprobe PATH]
                            [--encoder auto|nvenc|x264] [--hwdec auto|off]
    python cut.py version
"""
from __future__ import annotations

import argparse
import json
import math
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

VERSION = "1.0.0"

# Small epsilon used for float comparisons of second-based timestamps.
_EPS = 1e-9


class CutError(Exception):
    """Fatal user/IO/tool error reported on stderr with a non-zero exit code."""


# ---------------------------------------------------------------------------
# Small helpers
# ---------------------------------------------------------------------------

def _r6(value: float) -> float:
    """Round a second-based timestamp for JSON output (micosecond precision)."""
    return round(float(value), 6)


def _opt_float(value: object) -> float | None:
    """Return a finite float for numeric JSON values, else None."""
    if value is None or isinstance(value, bool):
        return None
    if isinstance(value, (int, float)):
        v = float(value)
        if math.isfinite(v):
            return v
    return None


def _opt_idx(value: object) -> int | None:
    """Return an integer idx (JSON numbers only), else None."""
    if value is None or isinstance(value, bool):
        return None
    if isinstance(value, int):
        return int(value)
    if isinstance(value, float) and math.isfinite(value) and value.is_integer():
        return int(value)
    return None


def _point_key(
    idx: int | None,
    x: float | None,
    y: float | None,
    rx: float | None,
    ry: float | None,
) -> tuple | None:
    """Dedup key for reached spawn/checkpoint points.

    Prefer explicit world coordinates (different respawn points can share
    the nearest spawn index); fall back to the stable spawn index, then to
    normalized coordinates for old ledgers without x/y.
    """
    if x is not None and y is not None:
        return ("xy", round(float(x), 3), round(float(y), 3))
    if isinstance(idx, int) and not isinstance(idx, bool) and idx >= 0:
        return ("idx", idx)
    if rx is not None and ry is not None:
        return ("rxry", round(float(rx), 5), round(float(ry), 5))
    return None


def _fmt(value: float) -> str:
    return f"{float(value):.6f}"


def _warn(code: str, msg: str, t_ms: object = 0) -> dict:
    if isinstance(t_ms, (int, float)) and not isinstance(t_ms, bool) and math.isfinite(float(t_ms)):
        t_ms_out = int(t_ms)
    else:
        t_ms_out = 0
    return {"code": code, "msg": msg, "t_ms": t_ms_out}


def sanitize_room(room: str) -> str:
    """Clip filename component: invalid chars -> '_', truncated to 80 chars."""
    s = re.sub(r"[^A-Za-z0-9._-]", "_", str(room))
    if not s:
        s = "room"
    return s[:80]


def write_json_atomic(path: Path, data: object) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=path.name + ".", suffix=".tmp", dir=str(path.parent))
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="\n") as fh:
            json.dump(data, fh, ensure_ascii=False, indent=2)
            fh.write("\n")
        os.replace(tmp_name, str(path))
    except BaseException:
        try:
            os.unlink(tmp_name)
        except OSError:
            pass
        raise


# ---------------------------------------------------------------------------
# ffmpeg / ffprobe discovery
# ---------------------------------------------------------------------------

def _search_local_ffmpeg(tools_root: Path) -> str | None:
    base = tools_root / "ffmpeg"
    if not base.is_dir():
        return None
    # Preferred layout: tools/ffmpeg/bin/ffmpeg.exe
    for name in ("ffmpeg.exe", "ffmpeg"):
        direct = base / "bin" / name
        if direct.is_file():
            return str(direct.resolve())
    candidates: list[Path] = []
    for name in ("ffmpeg.exe", "ffmpeg"):
        candidates.extend(sorted(base.rglob(name)))
    for cand in candidates:
        if cand.is_file():
            return str(cand.resolve())
    return None


def resolve_ffmpeg(ffmpeg_arg: str | None) -> tuple[str | None, str | None]:
    """Locate ffmpeg/ffprobe.

    Order: --ffmpeg > env FFMPEG > <Celeste>/tools/ffmpeg/**/ffmpeg.exe > PATH.
    An explicitly supplied --ffmpeg that cannot be found is a fatal error.
    """
    ffmpeg: str | None = None

    if ffmpeg_arg:
        cand = Path(ffmpeg_arg)
        if cand.is_file():
            ffmpeg = str(cand.resolve())
        else:
            found = shutil.which(ffmpeg_arg)
            if found:
                ffmpeg = found
            else:
                raise CutError(f"ffmpeg not found at --ffmpeg path: {ffmpeg_arg}")

    if ffmpeg is None:
        env = os.environ.get("FFMPEG")
        if env:
            cand = Path(env)
            if cand.is_file():
                ffmpeg = str(cand.resolve())
            else:
                found = shutil.which(env)
                if found:
                    ffmpeg = found

    if ffmpeg is None:
        tools_root = Path(__file__).resolve().parent
        ffmpeg = _search_local_ffmpeg(tools_root)

    if ffmpeg is None:
        ffmpeg = shutil.which("ffmpeg")

    if ffmpeg is None:
        return None, None

    ffmpeg_path = Path(ffmpeg)
    ffprobe: str | None = None
    if ffmpeg_path.name.lower().endswith(".exe"):
        names = ("ffprobe.exe", "ffprobe")
    else:
        names = ("ffprobe", "ffprobe.exe")
    for name in names:
        sib = ffmpeg_path.with_name(name)
        if sib.is_file():
            ffprobe = str(sib)
            break
    if ffprobe is None:
        ffprobe = shutil.which("ffprobe")
    return str(ffmpeg_path), ffprobe


def _run(cmd: list[str]) -> subprocess.CompletedProcess:
    try:
        return subprocess.run(
            cmd,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
    except OSError as exc:
        raise CutError(f"failed to run {cmd[0]}: {exc}") from exc


# ---------------------------------------------------------------------------
# Video encoder selection (GPU NVENC preferred, libx264 fallback)
# ---------------------------------------------------------------------------

_ENCODER_CACHE: dict[tuple[str, str], str] = {}


def _nvenc_args() -> list[str]:
    return [
        "-c:v", "h264_nvenc",
        "-preset", "p5", "-tune", "hq",
        "-rc", "vbr", "-cq", "19", "-b:v", "0",
        "-profile:v", "high", "-pix_fmt", "yuv420p",
    ]


def _x264_args() -> list[str]:
    return ["-c:v", "libx264", "-preset", "veryfast", "-crf", "18", "-pix_fmt", "yuv420p"]


def resolve_video_encoder(ffmpeg: str, preference: str | None = "auto") -> str:
    """Pick the video encoder: h264_nvenc when it actually works, else libx264.

    ``preference``: auto / nvenc / x264.  Even an explicit nvenc request falls
    back to libx264 when NVENC is unavailable (never fail a render for that).
    """
    pref = (preference or "auto").strip().lower()
    if pref in ("x264", "libx264", "cpu"):
        pref = "x264"
    elif pref in ("nvenc", "h264_nvenc", "gpu"):
        pref = "nvenc"
    else:
        pref = "auto"
    key = (str(ffmpeg), pref)
    cached = _ENCODER_CACHE.get(key)
    if cached:
        return cached
    result = "libx264"
    if pref in ("auto", "nvenc"):
        ok = False
        enc = _run([ffmpeg, "-hide_banner", "-encoders"])
        if enc.returncode == 0 and "h264_nvenc" in (enc.stdout or ""):
            probe = _run([
                ffmpeg, "-hide_banner", "-loglevel", "error", "-y",
                "-f", "lavfi", "-i", "color=c=black:s=256x144:r=25:d=0.2",
                *_nvenc_args(), "-r", "25", "-an", "-f", "null", "-",
            ])
            ok = probe.returncode == 0
        if ok:
            result = "h264_nvenc"
    _ENCODER_CACHE[key] = result
    return result


def video_codec_args(encoder: str, fps: int) -> list[str]:
    args = _nvenc_args() if encoder == "h264_nvenc" else _x264_args()
    return [*args, "-r", str(int(fps))]


_FFMPEG_INFO_CACHE: dict[tuple, tuple[float | None, bool | None, str | None]] = {}
_FFPROBE_OK_CACHE: dict[str, bool] = {}
_PROBE_MEDIA_CACHE: dict[tuple, tuple[float | None, bool]] = {}
_DECODERS_CACHE: dict[str, set[str]] = {}
_HWDEC_FAILED: set[str] = set()


def ffprobe_usable(ffprobe: str | None) -> bool:
    """ffprobe is only used when it exists and ``-version`` exits 0."""
    if not ffprobe:
        return False
    if ffprobe in _FFPROBE_OK_CACHE:
        return _FFPROBE_OK_CACHE[ffprobe]
    ok = False
    try:
        if Path(ffprobe).is_file():
            res = _run([ffprobe, "-version"])
            ok = res.returncode == 0
    except CutError:
        ok = False
    _FFPROBE_OK_CACHE[ffprobe] = ok
    return ok


def _ffprobe_probe(ffprobe: str, media: Path) -> tuple[float | None, bool | None]:
    """Return (duration, has_audio) via ffprobe; None means probe failed."""
    duration: float | None = None
    has_audio: bool | None = None
    try:
        res = _run([
            ffprobe, "-v", "error",
            "-show_entries", "format=duration",
            "-of", "default=noprint_wrappers=1:nokey=1",
            str(media),
        ])
    except CutError:
        res = None
    if res is not None and res.returncode == 0:
        for line in res.stdout.splitlines():
            line = line.strip()
            if not line:
                continue
            try:
                value = float(line)
                if math.isfinite(value) and value > 0:
                    duration = value
            except ValueError:
                pass
            break
    try:
        res = _run([
            ffprobe, "-v", "error",
            "-select_streams", "a:0",
            "-show_entries", "stream=codec_type",
            "-of", "csv=p=0",
            str(media),
        ])
    except CutError:
        res = None
    if res is not None and res.returncode == 0:
        has_audio = "audio" in res.stdout
    return duration, has_audio


def _ffmpeg_input_info(ffmpeg: str, media: Path) -> tuple[float | None, bool | None, str | None]:
    """Parse ``ffmpeg -i media`` banner: (duration seconds, has_audio, video_codec).

    Used as a fallback when ffprobe.exe is not installed next to ffmpeg.
    video_codec is the short codec name from the Video: stream line (e.g. av1, h264, hevc).
    """
    try:
        stat = media.stat()
        key = (str(media.resolve()), stat.st_mtime_ns, stat.st_size, ffmpeg)
    except OSError:
        return None, None, None
    if key in _FFMPEG_INFO_CACHE:
        return _FFMPEG_INFO_CACHE[key]
    duration: float | None = None
    has_audio: bool | None = None
    video_codec: str | None = None
    try:
        res = _run([ffmpeg, "-hide_banner", "-i", str(media)])
    except CutError:
        _FFMPEG_INFO_CACHE[key] = (None, None, None)
        return None, None, None
    text = res.stderr or ""
    m = re.search(r"Duration:\s*(\d+):(\d+):(\d+(?:\.\d+)?)", text)
    if m:
        value = int(m.group(1)) * 3600 + int(m.group(2)) * 60 + float(m.group(3))
        if math.isfinite(value) and value > 0:
            duration = value
    mv = re.search(r"Stream #\d+:\d+[^\n]*?: Video:\s*([A-Za-z0-9_]+)", text)
    if mv:
        video_codec = mv.group(1).lower()
    if re.search(r"Stream #\d+:\d+[^\n]*?: Audio:", text):
        has_audio = True
    elif mv:
        has_audio = False
    _FFMPEG_INFO_CACHE[key] = (duration, has_audio, video_codec)
    return duration, has_audio, video_codec


def probe_media(
    media: Path | str,
    ffmpeg: str | None = None,
    ffprobe: str | None = None,
) -> dict:
    """Unified probe for duration (seconds) and audio stream presence.

    Prefers ffprobe only when it exists and ``ffprobe -version`` exits 0;
    otherwise falls back to parsing ``ffmpeg -hide_banner -i <media>``
    (Duration: HH:MM:SS.xx and Audio:/Video: stream lines).
    Returns ``{"duration": float | None, "has_audio": bool}``.
    """
    media_path = Path(media)
    result: dict = {"duration": None, "has_audio": False}
    if not media_path.is_file():
        return result
    try:
        stat = media_path.stat()
        key = (str(media_path.resolve()), stat.st_mtime_ns, stat.st_size, ffmpeg or "", ffprobe or "")
    except OSError:
        key = None
    if key is not None and key in _PROBE_MEDIA_CACHE:
        dur, aud = _PROBE_MEDIA_CACHE[key]
        return {"duration": dur, "has_audio": aud}

    duration: float | None = None
    has_audio: bool | None = None

    if ffprobe_usable(ffprobe):
        duration, has_audio = _ffprobe_probe(ffprobe, media_path)  # type: ignore[arg-type]

    if ffmpeg and (duration is None or has_audio is None):
        d2, a2, _codec = _ffmpeg_input_info(ffmpeg, media_path)
        if duration is None:
            duration = d2
        if has_audio is None and a2 is not None:
            has_audio = a2

    result["duration"] = duration
    result["has_audio"] = bool(has_audio) if has_audio is not None else False
    if key is not None:
        _PROBE_MEDIA_CACHE[key] = (result["duration"], result["has_audio"])
    return result


def probe_duration(ffprobe: str | None, media: Path, ffmpeg: str | None = None) -> float | None:
    return probe_media(media, ffmpeg=ffmpeg, ffprobe=ffprobe)["duration"]


def probe_has_audio(ffprobe: str | None, media: Path, ffmpeg: str | None = None) -> bool:
    return probe_media(media, ffmpeg=ffmpeg, ffprobe=ffprobe)["has_audio"]


def source_video_codec(ffmpeg: str | None, media: Path) -> str | None:
    """Best-effort short video codec name of a media file (av1 / h264 / hevc ...)."""
    if not ffmpeg:
        return None
    _dur, _aud, codec = _ffmpeg_input_info(ffmpeg, media)
    return codec


def _ffmpeg_has_decoder(ffmpeg: str, name: str) -> bool:
    decs = _DECODERS_CACHE.get(ffmpeg)
    if decs is None:
        decs = set()
        try:
            res = _run([ffmpeg, "-hide_banner", "-decoders"])
            text = (res.stdout or "") + "\n" + (res.stderr or "")
            for line in text.splitlines():
                m = re.match(r"^\s*[VAS\.]{6}\s+(\S+)", line)
                if m:
                    decs.add(m.group(1))
        except CutError:
            pass
        _DECODERS_CACHE[ffmpeg] = decs
    return name in decs


def hw_decode_args(ffmpeg: str, src: Path, mode: str | None = "auto") -> list[str]:
    """Optional GPU decode arguments placed before ``-i``.

    AV1 masters (OBS NVENC AV1) decode slowly in software with the bundled
    ffmpeg (libaom); use NVDEC ``av1_cuvid`` when the build and driver support it.
    H.264 / HEVC masters stay on the default decoder. ``mode='off'`` disables it.
    """
    m = (mode or "auto").strip().lower()
    if m in ("off", "none", "no", "0", "false"):
        return []
    if ffmpeg in _HWDEC_FAILED:
        return []
    try:
        codec = source_video_codec(ffmpeg, src)
    except CutError:
        return []
    if codec == "av1" and _ffmpeg_has_decoder(ffmpeg, "av1_cuvid"):
        return ["-c:v", "av1_cuvid"]
    return []


# ---------------------------------------------------------------------------
# Session / event loading
# ---------------------------------------------------------------------------

def load_session(session_dir: Path) -> dict:
    if not session_dir.exists():
        raise CutError(f"session directory not found: {session_dir}")
    if not session_dir.is_dir():
        raise CutError(f"session path is not a directory: {session_dir}")
    path = session_dir / "session.json"
    if not path.is_file():
        raise CutError(f"session.json not found: {path}")
    try:
        data = json.loads(path.read_text(encoding="utf-8-sig"))
    except Exception as exc:  # noqa: BLE001 - report any parse/read error
        raise CutError(f"failed to parse {path}: {exc}") from exc
    if not isinstance(data, dict):
        raise CutError(f"{path}: top-level JSON value must be an object")
    start_wall = data.get("start_wall_ms")
    if not isinstance(start_wall, (int, float)) or isinstance(start_wall, bool):
        raise CutError(f"{path}: missing numeric 'start_wall_ms'")
    if not isinstance(data.get("id"), str) or not data.get("id"):
        data["id"] = session_dir.name
    master = data.get("master")
    if not isinstance(master, str) or not master:
        data["master"] = "master.mkv"
    return data


def load_events(session_dir: Path) -> tuple[list[dict], int]:
    path = session_dir / "events.jsonl"
    if not path.is_file():
        raise CutError(f"events.jsonl not found: {path}")
    try:
        text = path.read_text(encoding="utf-8-sig")
    except Exception as exc:  # noqa: BLE001
        raise CutError(f"failed to read {path}: {exc}") from exc
    events: list[dict] = []
    bad_lines = 0
    for raw in text.splitlines():
        line = raw.strip()
        if not line:
            continue
        try:
            ev = json.loads(line)
        except Exception:  # noqa: BLE001
            bad_lines += 1
            continue
        if not isinstance(ev, dict):
            bad_lines += 1
            continue
        ts = ev.get("ts")
        if not isinstance(ts, (int, float)) or isinstance(ts, bool) or not math.isfinite(float(ts)):
            bad_lines += 1
            continue
        events.append(ev)
    return events, bad_lines


# ---------------------------------------------------------------------------
# Core analysis (pure logic)
# ---------------------------------------------------------------------------

def build_analysis(
    session: dict,
    events: list[dict],
    duration: float,
    offset_ms: int,
    fps: int,
    warnings: list[dict] | None = None,
    checkpoint_splice: bool = True,
    cp_tail: float = 0.25,
) -> tuple[dict, dict]:
    """Turn raw events into cutlist data + internal metadata.

    Returns (cutlist, internal).  Does not touch the filesystem.
    """
    if warnings is None:
        warnings = []
    cp_tail = float(cp_tail)
    if not math.isfinite(cp_tail) or cp_tail < 0:
        raise CutError("cp_tail must be >= 0")
    start_wall_ms = session["start_wall_ms"]
    dur = max(0.0, float(duration))
    sid = session["id"]
    master_name = session.get("master") or "master.mkv"

    def vt(ts: float) -> float:
        t = (float(ts) - float(start_wall_ms) + offset_ms) / 1000.0
        if t < 0.0:
            return 0.0
        if t > dur:
            return dur
        return t

    # Only events at/after the first map_enter belong to this map session.
    map_idx: int | None = None
    for i, ev in enumerate(events):
        if ev.get("type") == "map_enter":
            map_idx = i
            break
    if map_idx is None:
        warnings.append(_warn(
            "no_map_enter",
            "no map_enter event found; processing all events",
            events[0].get("ts", 0) if events else 0,
        ))
        work = list(events)
    else:
        work = events[map_idx:]

    attempts: list[dict] = []
    cur: dict | None = None
    hub_ts: float | None = None
    map_completes: list[dict] = []
    clear_events: list[dict] = []
    transitions: list[dict] = []
    strawberries: list[dict] = []
    respawn_points: list[dict] = []
    progress_resets: list[dict] = []
    room_enters: list[tuple[float, object]] = []
    exit_ts_list: list[float] = []
    last_ts: float | None = None
    last_activity_ts: float | None = None
    prev_ts: float | None = None
    # All state_restore timestamps in this window (used to order a paired
    # progress_reset even when the ledger logged state_restore first).
    state_restores: list[float] = [
        float(e["ts"]) for e in work if e.get("type") == "state_restore"
    ]

    def finish(att: dict, result: str, end_ts: float, reason: str) -> None:
        nonlocal cur
        att["result"] = result
        att["end_ts"] = float(end_ts)
        att["reason"] = reason
        att["_seq"] = len(attempts)
        attempts.append(att)
        cur = None

    def new_attempt(room: object, start_ts: float, kind: str, implicit: bool) -> dict:
        return {"room": room, "start_ts": float(start_ts), "kind": kind, "implicit": implicit}

    for ev_idx, ev in enumerate(work):
        typ = ev.get("type")
        ts = float(ev["ts"])

        if prev_ts is not None and ts < prev_ts:
            warnings.append(_warn(
                "ts_out_of_order",
                f"event ts {int(ts)} < previous ts {int(prev_ts)} (type={typ})",
                ts,
            ))
        prev_ts = ts
        if last_ts is None or ts > last_ts:
            last_ts = ts

        # Ignored informational events.
        if typ in ("heartbeat", "mark", "game_start"):
            continue

        if typ == "strawberry":
            # 草莓收集（一碰到就永久保存，与死亡无关）；独立于关卡尝试记录。
            strawberries.append({
                "ts": ts,
                "room": ev.get("room") or ev.get("entity_room"),
                "id": ev.get("id"),
                "golden": bool(ev.get("golden")),
                "winged": bool(ev.get("winged")),
            })
            continue

        if typ == "respawn_point":
            # v3：Session.RespawnPoint 变化（enter=进房初始点，checkpoint=房内踩点）。
            respawn_points.append({
                "ts": ts,
                "order": ev_idx,
                "room": ev.get("room"),
                "kind": ev.get("kind"),
                "idx": _opt_idx(ev.get("idx")),
                "x": _opt_float(ev.get("x")),
                "y": _opt_float(ev.get("y")),
                "rx": _opt_float(ev.get("rx")),
                "ry": _opt_float(ev.get("ry")),
                "px": _opt_float(ev.get("px")),
                "py": _opt_float(ev.get("py")),
                "prx": _opt_float(ev.get("prx")),
                "pry": _opt_float(ev.get("pry")),
            })
            continue

        if typ == "progress_reset":
            # v3：SL 读档 / 重开区域，当前房进度前沿回滚。
            reason = ev.get("reason")
            sort_ts = ts
            if isinstance(reason, str) and reason.startswith("state_restore"):
                best: tuple[float, float] | None = None
                for st in state_restores:
                    diff = abs(st - ts)
                    if diff <= 250.0 and (best is None or diff < best[0]):
                        best = (diff, st)
                if best is not None:
                    sort_ts = min(ts, best[1])
            progress_resets.append({
                "ts": ts,
                "sort_ts": sort_ts,
                "order": ev_idx,
                "room": ev.get("room"),
                "reason": reason,
                "idx": _opt_idx(ev.get("idx")),
                "x": _opt_float(ev.get("x")),
                "y": _opt_float(ev.get("y")),
                "rx": _opt_float(ev.get("rx")),
                "ry": _opt_float(ev.get("ry")),
            })
            continue

        if typ == "map_enter":
            if cur is not None:
                finish(cur, "abandoned", ts, "map_enter")
            cur = new_attempt(ev.get("room"), ts, ev.get("kind") or "enter", True)
            last_activity_ts = ts
            continue

        if typ == "room_enter":
            if ev.get("hub") is True:
                # Hub rooms never form part of an attempt.
                continue
            room_enters.append((ts, ev.get("room")))
            last_activity_ts = ts
            if cur is None:
                cur = new_attempt(ev.get("room"), ts, ev.get("kind") or "room", True)
            elif cur.get("implicit"):
                if cur.get("room") in (None, ev.get("room")):
                    cur["room"] = ev.get("room")
                    cur["start_ts"] = ts
                    cur["kind"] = ev.get("kind") or cur.get("kind")
                else:
                    finish(cur, "abandoned", ts, "room_change")
                    cur = new_attempt(ev.get("room"), ts, ev.get("kind") or "room", True)
            else:
                if cur.get("room") != ev.get("room"):
                    finish(cur, "abandoned", ts, "room_change")
                    cur = new_attempt(ev.get("room"), ts, ev.get("kind") or "room", True)
                # Same room, already in a real attempt: ignore redundant room_enter.
            continue

        if typ == "attempt_start":
            room = ev.get("room")
            kind = ev.get("kind") or "enter"
            last_activity_ts = ts
            if cur is not None and cur.get("implicit") and cur.get("room") in (None, room):
                # Upgrade the provisional attempt opened by room_enter/map_enter:
                # this is the same attempt, attempt_start just pins its start.
                cur["room"] = room if room is not None else cur.get("room")
                cur["start_ts"] = ts
                cur["kind"] = kind
                cur["implicit"] = False
            elif cur is not None:
                finish(cur, "abandoned", ts, "attempt_start")
                cur = new_attempt(room, ts, kind, False)
            else:
                cur = new_attempt(room, ts, kind, False)
            continue

        if typ == "death":
            if cur is not None:
                finish(cur, "failed", ts, "death")
            continue

        if typ == "room_clear":
            frm = ev.get("from")
            to = ev.get("to")
            if cur is None:
                start_ts = last_activity_ts if (last_activity_ts is not None and last_activity_ts <= ts) else ts
                cur = new_attempt(frm, start_ts, "implicit", True)
            att = cur
            if frm:
                att["room"] = frm
            finish(att, "success", ts, "room_clear")
            attempts[-1]["clear_from"] = frm
            attempts[-1]["clear_to"] = to
            attempts[-1]["clear_ts"] = ts
            attempts[-1]["clear_dir"] = ev.get("dir")
            for src_key, dst_key in (("px", "clear_px"), ("py", "clear_py"),
                                     ("prx", "clear_prx"), ("pry", "clear_pry")):
                if src_key in ev:
                    attempts[-1][dst_key] = ev.get(src_key)
            clear_events.append({"ts": ts, "from": frm, "to": to})
            transitions.append({"ts": ts, "from": frm, "to": to, "dir": ev.get("dir")})
            last_activity_ts = ts
            continue

        if typ == "room_teleport":
            # 房间传送：算作源房间的一次成功「通过/离开」。
            frm = ev.get("from")
            to = ev.get("to")
            if cur is None:
                start_ts = last_activity_ts if (last_activity_ts is not None and last_activity_ts <= ts) else ts
                cur = new_attempt(frm, start_ts, "implicit", True)
            att = cur
            if frm:
                att["room"] = frm
            finish(att, "success", ts, "room_teleport")
            attempts[-1]["clear_from"] = frm
            attempts[-1]["clear_to"] = to
            attempts[-1]["clear_ts"] = ts
            for src_key, dst_key in (("px", "clear_px"), ("py", "clear_py"),
                                     ("prx", "clear_prx"), ("pry", "clear_pry")):
                if src_key in ev:
                    attempts[-1][dst_key] = ev.get(src_key)
            clear_events.append({"ts": ts, "from": frm, "to": to})
            transitions.append({
                "ts": ts, "from": frm, "to": to,
                "dir": ev.get("dir"), "kind": "teleport",
            })
            last_activity_ts = ts
            continue

        if typ == "warp":
            if cur is not None:
                finish(cur, "abandoned", ts, "warp")
            continue

        if typ == "map_exit":
            exit_ts_list.append(ts)
            if cur is not None:
                finish(cur, "abandoned", ts, "map_exit")
            continue

        if typ == "state_restore":
            old_room = cur.get("room") if cur is not None else None
            if cur is not None:
                # Discarded attempt produces no drop interval; new attempt starts now.
                finish(cur, "abandoned", ts, "state_restore")
            room = ev.get("room") if ev.get("room") is not None else old_room
            cur = new_attempt(room, ts, "restore", False)
            last_activity_ts = ts
            continue

        if typ == "map_complete":
            mc_room = ev.get("room")
            map_completes.append({"ts": ts, "room": mc_room})
            # 吃心 = 当前房间通关（最后的心房不走碰边 room_clear）：把当前尝试记为 success(heart)。
            if cur is not None and cur.get("result") is None:
                att = cur
                if mc_room:
                    att["room"] = mc_room
                finish(att, "success", ts, "heart")
                attempts[-1]["clear_from"] = att.get("room")
                attempts[-1]["clear_to"] = None
                attempts[-1]["clear_ts"] = ts
                attempts[-1]["heart"] = True
            last_activity_ts = ts
            continue

        if typ in ("hub_enter", "back_to_overworld"):
            exit_ts_list.append(ts)
            if cur is not None:
                finish(cur, "abandoned", ts, typ)
            if hub_ts is None:
                hub_ts = ts
            # Session is over; later events (e.g. hub room_enter) are ignored.
            break

        # Unknown / unsupported event types are ignored.

    if cur is not None:
        end_ts = last_ts if (last_ts is not None and last_ts >= cur["start_ts"]) else cur["start_ts"]
        warnings.append(_warn(
            "unterminated_attempt",
            f"attempt in room {cur.get('room')!r} was never closed by an event",
            cur["start_ts"],
        ))
        finish(cur, "abandoned", end_ts, "end_of_events")

    film_end = dur
    if hub_ts is not None:
        film_end = min(dur, max(0.0, vt(hub_ts) + 0.3))

    # Signal consistency: every room_clear.to should be followed by room_enter(to)
    # within 5 seconds (unless the map/hub is left in that window).
    for ce in clear_events:
        to_room = ce.get("to")
        if not to_room:
            continue
        cts = ce["ts"]
        found = any(
            cts <= rts <= cts + 5000.0 and rroom == to_room
            for (rts, rroom) in room_enters
        )
        if found:
            continue
        left_map = any(cts <= ets <= cts + 5000.0 for ets in exit_ts_list)
        if left_map:
            continue
        warnings.append(_warn(
            "missing_room_enter",
            f"no room_enter to '{to_room}' within 5s after room_clear from '{ce.get('from')}'",
            cts,
        ))

    # 把草莓归到包含其收集时刻的尝试上（尝试时间区间互不重叠）。
    for att in attempts:
        att["berries"] = []
    sorted_atts = sorted(attempts, key=lambda a: (float(a["start_ts"]), a.get("_seq", 0)))
    for b in strawberries:
        bts = float(b["ts"])
        for att in sorted_atts:
            if float(att["start_ts"]) - 1e-6 <= bts <= float(att["end_ts"]) + 1e-6:
                att["berries"].append(b)
                break
        else:
            # 落在尝试间隙（如死亡动画期间）：归给最近一次已结束的尝试。
            prev_atts = [a for a in sorted_atts if float(a["end_ts"]) <= bts]
            if prev_atts:
                prev_atts[-1]["berries"].append(b)

    def entry_of(att: dict):
        """这次尝试是从哪个房间进来的（房间切换的 from；地图起点为 None）。"""
        room = att.get("room")
        best = None
        limit = float(att.get("start_ts") or 0.0) + 0.5
        for tr in transitions:
            if tr.get("to") == room and float(tr["ts"]) <= limit:
                if best is None or float(tr["ts"]) >= float(best["ts"]):
                    best = tr
        return best.get("from") if best else None

    # 每次成功过关 = 一个成片片段（同一房间可多次出现：04 -> 04b -> 04 -> 05）。
    successes = [a for a in attempts if a.get("result") == "success"]
    if not successes:
        warnings.append(_warn("no_room_clear", "no successful room_clear attempt found", start_wall_ms))
    for att in successes:
        att["room"] = att.get("room") or att.get("clear_from") or "unknown"
    successes.sort(key=lambda a: (float(a["clear_ts"]), a.get("_seq", 0)))

    all_starts = sorted(float(a["start_ts"]) for a in attempts)

    def segment_range(att: dict) -> tuple[float, float]:
        clear_ts = float(att["clear_ts"])
        start_t = min(max(vt(att["start_ts"]), 0.0), dur)

        next_start_ts = None
        # 账本里紧随其后的尝试：传送/原地切房时 room_teleport 与下一房
        # attempt_start 可能落在同一毫秒，不能用「严格大于 clear_ts」来筛。
        seq = att.get("_seq")
        if isinstance(seq, int) and not isinstance(seq, bool):
            for a in attempts:
                if a.get("_seq") == seq + 1:
                    next_start_ts = float(a["start_ts"])
                    break
        if next_start_ts is None:
            for s in all_starts:
                if s > clear_ts + _EPS:
                    next_start_ts = s
                    break

        end_t = None
        if next_start_ts is not None:
            raw_next_t = (next_start_ts - float(start_wall_ms) + offset_ms) / 1000.0
            if raw_next_t <= dur + _EPS:
                end_t = min(max(raw_next_t, 0.0), dur)
        if end_t is None:
            end_t = film_end

        end_t = min(max(end_t, 0.0), dur)

        # Guarantee strictly increasing range with at least 0.05s when possible.
        if end_t - start_t < 0.05 - _EPS:
            if start_t + 0.05 <= dur + _EPS:
                end_t = min(dur, start_t + 0.05)
            else:
                end_t = dur
                start_t = max(0.0, dur - 0.05)
        if end_t < start_t:
            start_t = end_t
        if dur > 0 and end_t <= start_t:
            end_t = min(dur, start_t)
            start_t = max(0.0, end_t - 0.05)
        if dur <= 0:
            start_t = end_t = 0.0
        return start_t, end_t

    def _same_room(ev: dict, room: str) -> bool:
        r = ev.get("room")
        return r is None or r == room

    def _route_node(
        kind: str,
        idx: int | None,
        x: float | None,
        y: float | None,
        rx: float | None,
        ry: float | None,
        t: float,
    ) -> dict:
        return {
            "kind": kind,
            "idx": idx,
            "x": x,
            "y": y,
            "rx": rx,
            "ry": ry,
            "t": _r6(t),
        }

    def visit_route_pieces(
        success_att: dict,
        order: int,
        orig_start_t: float,
        orig_end_t: float,
    ) -> tuple[list[dict], list[dict], int]:
        """v3：按检查点计算该成功 Visit 的 route / pieces / checkpoint_count。"""
        room = success_att["room"]
        clear_ts = float(success_att["clear_ts"])
        lower_ts = float(successes[order - 1]["clear_ts"]) if order > 0 else 0.0
        upper_ts = clear_ts

        def in_visit(raw_ts: float) -> bool:
            return raw_ts > lower_ts + _EPS and raw_ts <= upper_ts + _EPS

        visit_attempts = [
            a for a in attempts
            if (a.get("room") or "") == room and in_visit(float(a["start_ts"]))
        ]
        visit_attempts.sort(key=lambda a: (float(a["start_ts"]), a.get("_seq", 0)))

        enter_candidates = [
            rp for rp in respawn_points
            if rp.get("kind") == "enter" and _same_room(rp, room) and in_visit(rp["ts"])
        ]
        enter_candidates.sort(key=lambda e: (e["ts"], e["order"]))
        enter_ev = enter_candidates[0] if enter_candidates else None

        visit_checkpoints = [
            rp for rp in respawn_points
            if rp.get("kind") == "checkpoint" and _same_room(rp, room) and in_visit(rp["ts"])
        ]
        visit_checkpoints.sort(key=lambda e: (e["ts"], e["order"]))

        visit_resets = [
            r for r in progress_resets
            if _same_room(r, room) and in_visit(r["ts"])
        ]
        visit_resets.sort(key=lambda e: (e["ts"], e["order"]))

        route: list[dict] = []
        reached: set = set()
        pieces: list[tuple[float, float]] = []

        def mark_reached(idx, x, y, rx, ry) -> None:
            key = _point_key(idx, x, y, rx, ry)
            if key is not None:
                reached.add(key)

        if enter_ev is not None:
            route.append(_route_node(
                "enter", enter_ev["idx"], enter_ev["x"], enter_ev["y"],
                enter_ev["rx"], enter_ev["ry"], vt(enter_ev["ts"]),
            ))
            mark_reached(enter_ev["idx"], enter_ev["x"], enter_ev["y"],
                         enter_ev["rx"], enter_ev["ry"])

        # progress_reset 与 attempts 按时间顺序处理；同一时刻 reset 在前，
        # 使 state_restore 在该时刻新建的 attempt 属于重置后的过程。
        actions: list[tuple] = []
        for r in visit_resets:
            actions.append((float(r.get("sort_ts", r["ts"])), 0, r["order"], "reset", r))
        for a in visit_attempts:
            actions.append((float(a["start_ts"]), 1, a.get("_seq", 0), "attempt", a))
        actions.sort(key=lambda item: (item[0], item[1], item[2]))

        for _ts, _kind_order, _sub_order, action, item in actions:
            if action == "reset":
                route.clear()
                reached.clear()
                pieces.clear()
                idx = item.get("idx")
                x = item.get("x")
                y = item.get("y")
                rx = item.get("rx")
                ry = item.get("ry")
                if idx is not None or rx is not None or ry is not None:
                    route.append(_route_node("enter", idx, x, y, rx, ry, vt(item["ts"])))
                    mark_reached(idx, x, y, rx, ry)
                continue

            a = item
            a_start = float(a["start_ts"])
            is_success = a.get("result") == "success"
            end_limit = float(a.get("clear_ts", a["end_ts"])) if is_success else float(a["end_ts"])
            advanced = False
            last_new_ts: float | None = None
            for cp in visit_checkpoints:
                cp_ts = float(cp["ts"])
                if cp_ts < a_start - _EPS or cp_ts > end_limit + _EPS:
                    continue
                key = _point_key(cp["idx"], cp["x"], cp["y"], cp["rx"], cp["ry"])
                if key is None:
                    key = ("ev", cp["ts"], cp["order"])
                if key in reached:
                    continue
                reached.add(key)
                route.append(_route_node(
                    "checkpoint", cp["idx"], cp["x"], cp["y"],
                    cp["rx"], cp["ry"], vt(cp_ts),
                ))
                last_new_ts = cp_ts
                advanced = True

            if is_success:
                pieces.append((orig_start_t, orig_end_t))
            elif advanced and last_new_ts is not None:
                raw_end = min(last_new_ts + cp_tail * 1000.0, float(a["end_ts"]))
                p_start = vt(a_start)
                p_end = vt(raw_end)
                if p_end > p_start + _EPS:
                    pieces.append((p_start, p_end))

        px = _opt_float(success_att.get("clear_px"))
        py = _opt_float(success_att.get("clear_py"))
        prx = _opt_float(success_att.get("clear_prx"))
        pry = _opt_float(success_att.get("clear_pry"))
        if px is not None and py is not None and prx is not None and pry is not None:
            route.append({
                "kind": "exit",
                "idx": None,
                "x": px,
                "y": py,
                "rx": prx,
                "ry": pry,
                "t": _r6(vt(clear_ts)),
            })

        raw_pieces: list[tuple[float, float]]
        if checkpoint_splice:
            raw_pieces = list(pieces)
            if not raw_pieces:
                raw_pieces = [(orig_start_t, orig_end_t)]
        else:
            raw_pieces = [(orig_start_t, orig_end_t)]

        pieces_out: list[dict] = []
        for ps, pe in raw_pieces:
            ps_r = _r6(ps)
            pe_r = _r6(pe)
            if pe_r > ps_r:
                pieces_out.append({"start": ps_r, "end": pe_r})
        if not pieces_out:
            pieces_out = [{"start": _r6(orig_start_t), "end": _r6(orig_end_t)}]
        checkpoint_count = sum(1 for n in route if n.get("kind") == "checkpoint")
        return route, pieces_out, checkpoint_count

    film_clips: list[dict] = []
    for order, att in enumerate(successes):
        room = att["room"]
        clear_ts = float(att["clear_ts"])
        start_t, end_t = segment_range(att)
        has_berry = bool(att.get("berries"))
        kind = "heart" if (att.get("heart") or att.get("reason") == "heart") else "clear"
        route, pieces, checkpoint_count = visit_route_pieces(att, order, start_t, end_t)
        clip_start = pieces[0]["start"]
        clip_end = pieces[-1]["end"]
        spliced = len(pieces) > 1
        base = f"{order:03d}_{sanitize_room(room)}"
        suffix = "_berry" if has_berry else ""
        film_clips.append({
            "id": f"c{base}{suffix}",
            "room": room,
            "kind": kind,
            "order": order,
            "in_film": True,
            "start": clip_start,
            "end": clip_end,
            "src": master_name,
            "clip": f"clips/{base}{suffix}.mp4",
            "entry": entry_of(att),
            "exit": att.get("clear_to"),
            "berry": has_berry,
            "clear_ts": clear_ts,
            "route": route,
            "pieces": pieces,
            "spliced": spliced,
            "checkpoint_count": checkpoint_count,
        })

    # 附加片段：拿到草莓后死掉的那次尝试（从草莓前 1 秒录到死亡）。
    extra_clips: list[dict] = []
    for att in sorted_atts:
        if att.get("result") != "failed" or not att.get("berries"):
            continue
        room = att.get("room") or att.get("clear_from") or "unknown"
        berry_ts = min(float(b["ts"]) for b in att["berries"])
        start_ts = max(float(att["start_ts"]), berry_ts - 1000.0)
        start_t = min(max(vt(start_ts), 0.0), dur)
        end_t = min(max(vt(att["end_ts"]), 0.0), dur)
        if end_t - start_t < 0.05 - _EPS:
            start_t = max(0.0, end_t - 0.3)
        if end_t <= start_t:
            end_t = min(dur, start_t + 0.05)
        idx = len(extra_clips)
        sroom = sanitize_room(room)
        extra_clips.append({
            "id": f"x{idx:02d}_{sroom}_berryfail",
            "room": room,
            "kind": "berry_fail",
            "order": None,
            "in_film": False,
            "start": _r6(start_t),
            "end": _r6(end_t),
            "src": master_name,
            "clip": f"clips/extra_{idx:02d}_{sroom}_berryfail.mp4",
            "entry": entry_of(att),
            "exit": None,
            "berry": True,
            "clear_ts": float(att.get("end_ts") or start_ts),
            "route": [],
            "pieces": [{"start": _r6(start_t), "end": _r6(end_t)}],
            "spliced": False,
            "checkpoint_count": 0,
        })

    # 每房汇总（兼容旧字段；新增 berry / clips）。
    room_names_order: list[str] = []
    for c in film_clips:
        if c["room"] not in room_names_order:
            room_names_order.append(c["room"])
    rooms: list[dict] = []
    room_meta: list[dict] = []
    for room in room_names_order:
        film_room = [c for c in film_clips if c["room"] == room]
        extra_room = [c for c in extra_clips if c["room"] == room]
        room_attempts = [a for a in attempts if (a.get("room") or "") == room]
        n_attempts = len(room_attempts)
        deaths = sum(1 for a in room_attempts if a.get("result") == "failed")
        primary = next((c for c in film_room if c["berry"]), film_room[0])
        complete_heart = any(c["kind"] == "heart" for c in film_room) or any(mc.get("room") == room for mc in map_completes)
        berry_room = any(b.get("room") == room for b in strawberries) or any(c["berry"] for c in film_room + extra_room)
        rooms.append({
            "room": room,
            "order": film_room[0]["order"],
            "attempts": n_attempts,
            "deaths": deaths,
            "complete_heart": bool(complete_heart),
            "start": primary["start"],
            "end": primary["end"],
            "src": master_name,
            "clip": primary["clip"],
            "berry": bool(berry_room),
            "clips": film_room + extra_room,
        })
        room_meta.append({
            "room": room,
            "order": film_room[0]["order"],
            "clear_ts": float(film_room[-1]["clear_ts"]),
            "start": primary["start"],
            "end": primary["end"],
            "clip": primary["clip"],
        })

    # Drop intervals from failed / abandoned attempts.
    sorted_atts = sorted(attempts, key=lambda a: (float(a["start_ts"]), a.get("_seq", 0)))
    raw_drops: list[dict] = []
    for i, att in enumerate(sorted_atts):
        nxt = sorted_atts[i + 1] if i + 1 < len(sorted_atts) else None
        result = att.get("result")
        if result == "failed":
            ds = vt(att["end_ts"]) + 0.10
            de = vt(nxt["start_ts"]) - 0.15 if nxt is not None else dur
            reason = "death"
        elif result == "abandoned" and att.get("reason") != "state_restore":
            ds = vt(att["end_ts"])
            de = vt(nxt["start_ts"]) if nxt is not None else dur
            reason = att.get("reason") or "abandoned"
        else:
            continue
        ds = min(max(ds, 0.0), dur)
        de = min(max(de, 0.0), dur)
        if de - ds > 1e-6:
            raw_drops.append({"start": ds, "end": de, "reason": reason})

    raw_drops.sort(key=lambda d: (d["start"], d["end"]))
    merged_drops: list[dict] = []
    for d in raw_drops:
        if merged_drops and d["start"] - merged_drops[-1]["end"] < 0.05 - _EPS:
            merged_drops[-1]["end"] = max(merged_drops[-1]["end"], d["end"])
        else:
            merged_drops.append({"start": d["start"], "end": d["end"], "reason": d["reason"]})

    drops = [
        {"start": _r6(d["start"]), "end": _r6(d["end"]), "reason": d["reason"]}
        for d in merged_drops
        if d["end"] - d["start"] > 1e-6
    ]

    # All rooms that appeared in attempts (including uncleared ones), so the
    # console can mark "tried" cards with attempts/deaths.
    visited_order: list[str] = []
    visited_stats: dict[str, dict] = {}
    for a in sorted_atts:
        vroom = a.get("room")
        if not isinstance(vroom, str) or not vroom:
            continue
        st = visited_stats.get(vroom)
        if st is None:
            st = {"room": vroom, "attempts": 0, "deaths": 0, "cleared": False, "berry": False}
            visited_stats[vroom] = st
            visited_order.append(vroom)
        st["attempts"] += 1
        if a.get("result") == "failed":
            st["deaths"] += 1
    cleared_names = {r["room"] for r in rooms}
    berry_rooms = {b.get("room") for b in strawberries if b.get("room")} | {r["room"] for r in rooms if r.get("berry")}
    visited = []
    for vname in visited_order:
        st = visited_stats[vname]
        st["cleared"] = vname in cleared_names
        st["berry"] = vname in berry_rooms
        visited.append(st)

    all_clips = film_clips + extra_clips
    film_start = film_clips[0]["start"] if film_clips else 0.0
    film = {
        "session": sid,
        "start": _r6(film_start),
        "end": _r6(film_end),
        "segments": [
            {
                "src": r["src"],
                "start": r["start"],
                "end": r["end"],
                **({"pieces": [dict(p) for p in r["pieces"]]} if r.get("spliced") else {}),
            }
            for r in film_clips
        ],
    }

    cutlist = {
        "v": 1,
        "session": sid,
        "fps": int(fps),
        "offset_ms": int(offset_ms),
        "master_duration": _r6(dur),
        "warnings": warnings,
        "rooms": rooms,
        "clips": all_clips,
        "segments": film_clips,
        "visited": visited,
        "drops": drops,
        "film": film,
        "partial": bool((not (hub_ts is not None)) or session.get("partial")),
    }

    internal = {
        "rooms": room_meta,
        "clips": film_clips,
        "extras": extra_clips,
        "attempts": attempts,
        "strawberries": strawberries,
        "hub_ts": hub_ts,
        "film_end": film_end,
        "has_hub": hub_ts is not None,
    }
    return cutlist, internal


# ---------------------------------------------------------------------------
# ffmpeg encoding
# ---------------------------------------------------------------------------

def _fade_filters_asym(
    fade_in_frames: int,
    fade_out_frames: int,
    fps: int,
    duration: float,
    has_audio: bool,
) -> tuple[str | None, str | None]:
    """Build optional video/audio fade filters (independent in/out edges)."""
    v_parts: list[str] = []
    a_parts: list[str] = []
    if fade_in_frames and fade_in_frames > 0:
        fade_d = min(float(fade_in_frames) / float(fps), max(0.0, float(duration)))
        v_parts.append(f"fade=t=in:st=0:d={_fmt(fade_d)}")
        if has_audio:
            a_parts.append(f"afade=t=in:st=0:d={_fmt(fade_d)}")
    if fade_out_frames and fade_out_frames > 0:
        fade_d = min(float(fade_out_frames) / float(fps), max(0.0, float(duration)))
        out_st = max(0.0, float(duration) - fade_d)
        v_parts.append(f"fade=t=out:st={_fmt(out_st)}:d={_fmt(fade_d)}")
        if has_audio:
            a_parts.append(f"afade=t=out:st={_fmt(out_st)}:d={_fmt(fade_d)}")
    vf = ",".join(v_parts) or None
    af = ",".join(a_parts) or None
    return vf, af


def fade_filters(frames: int, fps: int, duration: float, has_audio: bool) -> tuple[str | None, str | None]:
    """Build video/audio fade filter strings for one segment.

    frames == 0 -> no filters at all (hard cut).  Otherwise N/fps fade-in at 0
    and fade-out starting at duration - N/fps.
    """
    if not frames or frames <= 0:
        return None, None
    return _fade_filters_asym(frames, frames, fps, duration, has_audio)


def encode_segment(
    ffmpeg: str,
    src: Path,
    start: float,
    end: float,
    fps: int,
    out_path: Path,
    fade_frames: int = 0,
    has_audio: bool = True,
    encoder: str = "auto",
    hwdec: str = "auto",
    *,
    fade_in_frames: int | None = None,
    fade_out_frames: int | None = None,
) -> None:
    """Encode [start, end] of src into out_path (H.264 yuv420p + AAC 48k stereo).

    Video encoder: h264_nvenc (GPU) when available, libx264 fallback.
    Decoder: AV1 sources use NVDEC (av1_cuvid) when available, with automatic
    fallback to software decode; ``hwdec='off'`` forces software decode.
    ``fade_in_frames`` / ``fade_out_frames`` override ``fade_frames`` for one edge.
    """
    start = max(0.0, float(start))
    end = float(end)
    dur = end - start
    if dur <= 0:
        raise CutError(f"invalid segment range [{_fmt(start)}, {_fmt(end)}] for {src}")

    if fade_in_frames is None:
        fade_in_frames = fade_frames
    if fade_out_frames is None:
        fade_out_frames = fade_frames

    enc = resolve_video_encoder(ffmpeg, encoder)
    out_path.parent.mkdir(parents=True, exist_ok=True)

    def build_cmd(dec_args: list[str]) -> list[str]:
        cmd: list[str] = [
            ffmpeg, "-y", "-hide_banner", "-loglevel", "error",
            "-ss", _fmt(start),
            *dec_args,
            "-i", str(src),
            "-t", _fmt(dur),
            "-map", "0:v:0", "-map", "0:a:0?",
            *video_codec_args(enc, fps),
        ]
        if has_audio:
            cmd += ["-c:a", "aac", "-b:a", "192k", "-ar", "48000", "-ac", "2"]
        else:
            cmd += ["-an"]

        vf, af = _fade_filters_asym(
            int(fade_in_frames or 0), int(fade_out_frames or 0), fps, dur, has_audio
        )

        if vf:
            cmd += ["-vf", vf]
        if af:
            cmd += ["-af", af]
        cmd += ["-movflags", "+faststart", "-avoid_negative_ts", "make_zero", str(out_path)]
        return cmd

    dec_args = hw_decode_args(ffmpeg, src, hwdec)
    res = _run(build_cmd(dec_args))
    if res.returncode != 0 and dec_args:
        # GPU decode init failed (no NVDEC / unsupported driver): remember and retry on software decode.
        _HWDEC_FAILED.add(ffmpeg)
        res = _run(build_cmd([]))
    if res.returncode != 0:
        detail = (res.stderr or "").strip()
        raise CutError(f"ffmpeg failed encoding {out_path.name} from {src}: {detail}")


def encode_clip_pieces(
    ffmpeg: str,
    src: Path,
    pieces: list[dict],
    fps: int,
    out_path: Path,
    *,
    fade_frames: int = 0,
    has_audio: bool = True,
    encoder: str = "auto",
    hwdec: str = "auto",
) -> None:
    """Encode a clip from one or more source pieces into out_path.

    Single piece keeps the legacy encode_segment call.  Multiple pieces are
    encoded separately (hard cut at internal seams) and concatenated; fades
    apply only to the first piece's head and the last piece's tail.
    """
    if not pieces:
        raise CutError(f"no pieces to encode for {out_path}")
    if len(pieces) == 1:
        p = pieces[0]
        encode_segment(
            ffmpeg, src, p["start"], p["end"], fps, out_path,
            fade_frames=fade_frames, has_audio=has_audio, encoder=encoder, hwdec=hwdec,
        )
        return
    out_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_dir = Path(tempfile.mkdtemp(prefix=".pieces_", dir=str(out_path.parent)))
    try:
        piece_paths: list[Path] = []
        last = len(pieces) - 1
        for j, p in enumerate(pieces):
            piece_path = tmp_dir / f"piece_{j:04d}.mp4"
            encode_segment(
                ffmpeg, src, p["start"], p["end"], fps, piece_path,
                has_audio=has_audio, encoder=encoder, hwdec=hwdec,
                fade_in_frames=fade_frames if j == 0 else 0,
                fade_out_frames=fade_frames if j == last else 0,
            )
            piece_paths.append(piece_path)
        concat_segments(ffmpeg, piece_paths, out_path)
    finally:
        shutil.rmtree(tmp_dir, ignore_errors=True)


def concat_segments(ffmpeg: str, seg_paths: list[Path], out_path: Path) -> None:
    out_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_dir = Path(tempfile.mkdtemp(prefix=".concat_", dir=str(out_path.parent)))
    try:
        lines = []
        for p in seg_paths:
            text = str(Path(p).resolve()).replace("\\", "/")
            text = text.replace("'", "'\\''")
            lines.append(f"file '{text}'")
        list_file = tmp_dir / "list.txt"
        list_file.write_text("\n".join(lines) + "\n", encoding="utf-8")
        tmp_out = tmp_dir / ("film" + (out_path.suffix or ".mp4"))
        res = _run([
            ffmpeg, "-y", "-hide_banner", "-loglevel", "error",
            "-f", "concat", "-safe", "0", "-i", str(list_file),
            "-c", "copy", "-movflags", "+faststart", str(tmp_out),
        ])
        if res.returncode != 0:
            detail = (res.stderr or "").strip()
            raise CutError(f"ffmpeg concat failed: {detail}")
        # 目标文件可能正被浏览器/播放器占用（例如上一次成片还在预览中）：重试几次再给出明确提示。
        last_exc = None
        for attempt in range(6):
            try:
                os.replace(str(tmp_out), str(out_path))
                last_exc = None
                break
            except PermissionError as exc:
                last_exc = exc
                time.sleep(0.5)
        if last_exc is not None:
            raise CutError(
                f"cannot overwrite {out_path}: file is in use by another program "
                f"(close the browser/player that is previewing it, then retry): {last_exc}"
            )
    finally:
        shutil.rmtree(tmp_dir, ignore_errors=True)


# ---------------------------------------------------------------------------
# analyze
# ---------------------------------------------------------------------------

def _checkpoint_args(args: argparse.Namespace) -> tuple[bool, float]:
    cp_tail = float(getattr(args, "cp_tail", 0.25))
    if not math.isfinite(cp_tail) or cp_tail < 0:
        raise CutError("--cp-tail must be >= 0")
    splice_opt = getattr(args, "checkpoint_splice", "on") or "on"
    return splice_opt != "off", cp_tail


def cmd_analyze(args: argparse.Namespace) -> int:
    session_dir = Path(args.session_dir)
    session = load_session(session_dir)
    events, bad_events = load_events(session_dir)

    offset_ms = args.offset_ms if args.offset_ms is not None else int(session.get("offset_ms", 0) or 0)
    fps = int(args.fps) if args.fps is not None else 60
    if fps <= 0:
        raise CutError("--fps must be > 0")
    checkpoint_splice, cp_tail = _checkpoint_args(args)

    warnings: list[dict] = []
    if bad_events > 0:
        warnings.append(_warn("bad_event_line", f"skipped {bad_events} invalid line(s) in events.jsonl", 0))
    ffmpeg, ffprobe = resolve_ffmpeg(args.ffmpeg)

    master_name = session.get("master") or "master.mkv"
    master_path = session_dir / master_name

    duration: float | None = None
    if not master_path.is_file():
        warnings.append(_warn("master_missing", f"master video not found: {master_path}; using fallback duration", 0))
    else:
        duration = probe_duration(ffprobe, master_path, ffmpeg)
        if duration is None:
            warnings.append(_warn("master_probe_failed", f"failed to probe duration of {master_path}; using fallback duration", 0))

    if duration is None:
        if events:
            last_ts = max(float(e["ts"]) for e in events)
            dt = (last_ts - float(session["start_wall_ms"]) + offset_ms) / 1000.0
            duration = max(0.0, dt) + 1.0
        else:
            duration = 1.0
        warnings.append(_warn("duration_fallback", f"master duration unavailable; fallback to last event + 1s = {_fmt(duration)}s", 0))

    if ffmpeg is None:
        warnings.append(_warn("ffmpeg_missing", "ffmpeg not found; cutlist written without clips", 0))

    cutlist, _internal = build_analysis(
        session, events, duration, offset_ms, fps, warnings,
        checkpoint_splice=checkpoint_splice, cp_tail=cp_tail,
    )

    cutlist_path = session_dir / "cutlist.json"
    write_json_atomic(cutlist_path, cutlist)

    encoder_pref = getattr(args, "encoder", None) or "auto"
    encoded = 0
    if ffmpeg is not None and master_path.is_file():
        enc = resolve_video_encoder(ffmpeg, encoder_pref)
        clips_dir = session_dir / "clips"
        if clips_dir.is_dir():
            for old in clips_dir.glob("*.mp4"):
                try:
                    old.unlink()
                except OSError:
                    pass
        clips_dir.mkdir(parents=True, exist_ok=True)
        has_audio = probe_has_audio(ffprobe, master_path, ffmpeg)
        hwdec_pref = getattr(args, "hwdec", None) or "auto"
        for clip in cutlist["clips"]:
            out_path = session_dir / clip["clip"]
            pieces = clip.get("pieces") or [{"start": clip["start"], "end": clip["end"]}]
            encode_clip_pieces(
                ffmpeg, master_path, pieces, fps, out_path,
                fade_frames=0, has_audio=has_audio, encoder=enc, hwdec=hwdec_pref,
            )
            encoded += 1
        print(f"encoder: {enc}")

    print(
        f"cutlist: {cutlist_path} rooms={len(cutlist['rooms'])} "
        f"segments={len(cutlist['segments'])} clips={encoded} "
        f"drops={len(cutlist['drops'])} warnings={len(cutlist['warnings'])}"
    )
    return 0


# ---------------------------------------------------------------------------
# export
# ---------------------------------------------------------------------------

def _analyze_for_export(
    session_dir: Path,
    fps: int,
    ffmpeg: str | None,
    ffprobe: str | None,
    checkpoint_splice: bool = True,
    cp_tail: float = 0.25,
) -> dict:
    session = load_session(session_dir)
    events, bad_events = load_events(session_dir)
    offset_ms = int(session.get("offset_ms", 0) or 0)
    master_name = session.get("master") or "master.mkv"
    master_path = session_dir / master_name
    warnings: list[dict] = []
    if bad_events > 0:
        warnings.append(_warn("bad_event_line", f"skipped {bad_events} invalid line(s) in events.jsonl", 0))

    duration: float | None = None
    if master_path.is_file():
        duration = probe_duration(ffprobe, master_path, ffmpeg)
        if duration is None:
            warnings.append(_warn("master_probe_failed", f"failed to probe duration of {master_path}; using fallback duration", 0))
    else:
        warnings.append(_warn("master_missing", f"master video not found: {master_path}; using fallback duration", 0))

    if duration is None:
        if events:
            last_ts = max(float(e["ts"]) for e in events)
            dt = (last_ts - float(session["start_wall_ms"]) + offset_ms) / 1000.0
            duration = max(0.0, dt) + 1.0
        else:
            duration = 1.0
        warnings.append(_warn("duration_fallback", f"master duration unavailable; fallback = {_fmt(duration)}s", 0))

    cutlist, internal = build_analysis(
        session, events, duration, offset_ms, fps, warnings,
        checkpoint_splice=checkpoint_splice, cp_tail=cp_tail,
    )
    return {
        "dir": session_dir,
        "session": session,
        "cutlist": cutlist,
        "internal": internal,
        "master_name": master_name,
        "master_path": master_path,
        "master_exists": master_path.is_file(),
    }


def _session_key(an: dict, i: int) -> tuple:
    sess = an["session"]
    return (float(sess.get("start_wall_ms") or 0), str(sess.get("id") or ""), i)


def merge_film_clips(analyses: list[dict]) -> list[tuple[int, dict]]:
    """跨场合并成片片段。

    - 若存在已通关场次（有 hub/back_to_overworld），以最新通关场次为基准，忽略其后开始的场次；
    - 同一房间在多个场次都过关时，只保留较晚场次里该房的片段（较早场次仅保留它独有的房间）；
    - **同一场次内的重复通过全部保留**（如 04 -> 04b -> 04 -> 05）；
    - 返回 ``(analysis_index, clip)``，按过关绝对时间升序。
    """
    complete_idxs = [i for i, an in enumerate(analyses) if an["internal"].get("has_hub")]
    include = list(range(len(analyses)))
    if complete_idxs:
        cidx = max(complete_idxs, key=lambda i: _session_key(analyses[i], i))
        cutoff = _session_key(analyses[cidx], cidx)
        include = [i for i in range(len(analyses)) if _session_key(analyses[i], i) <= cutoff]

    # 每个房间取「场次最新」的那一场所属：字典 -> (session_key, analysis_index)
    latest_sess: dict[str, tuple] = {}
    for i in include:
        sk = _session_key(analyses[i], i)
        for clip in analyses[i]["internal"].get("clips", []):
            room = clip["room"]
            cur = latest_sess.get(room)
            if cur is None or sk >= cur[0]:
                latest_sess[room] = (sk, i)

    merged: list[tuple[int, dict]] = []
    for i in include:
        sk = _session_key(analyses[i], i)
        for clip in analyses[i]["internal"].get("clips", []):
            room = clip["room"]
            owner = latest_sess.get(room)
            if owner is not None and owner[0] == sk and owner[1] == i:
                merged.append((i, clip))
    merged.sort(key=lambda pair: (
        float(pair[1].get("clear_ts") or 0),
        _session_key(analyses[pair[0]], pair[0]),
        pair[1].get("order") if pair[1].get("order") is not None else 0,
    ))
    return merged


def _export_segment(idx: int, an: dict, clip: dict) -> dict:
    master_path = Path(an["master_path"])
    seg_start = float(clip["start"])
    seg_end = float(clip["end"])
    pieces: list[dict] = []
    raw_pieces = clip.get("pieces")
    if isinstance(raw_pieces, list):
        for p in raw_pieces:
            if not isinstance(p, dict):
                continue
            try:
                ps = float(p["start"])
                pe = float(p["end"])
            except (KeyError, TypeError, ValueError):
                continue
            if pe > ps:
                pieces.append({"start": ps, "end": pe})
    if not pieces:
        pieces = [{"start": seg_start, "end": seg_end}]
    return {
        "analysis_idx": idx,
        "session_id": an["session"]["id"],
        "session_dir": an["dir"],
        "master": master_path,
        "master_name": an["master_name"],
        "master_duration": float(an["cutlist"].get("master_duration") or 0.0),
        "room": clip["room"],
        "kind": clip.get("kind", "clear"),
        "berry": bool(clip.get("berry")),
        "entry": clip.get("entry"),
        "exit": clip.get("exit"),
        "start": seg_start,
        "end": seg_end,
        "pieces": pieces,
        "spliced": bool(clip.get("spliced")) or len(pieces) > 1,
        "clip_id": clip.get("id"),
    }


def segments_from_render_order(analyses: list[dict], entries: list) -> list[dict]:
    """按渲染顺序条目（session_id/clip_id）构造导出 segments。

    允许同一 clip 重复出现及跨场次；条目格式非法、空数组或找不到 clip 时抛 CutError。
    """
    if not isinstance(entries, list):
        raise CutError("render order must be a JSON array")
    if not entries:
        raise CutError("render order is empty; nothing to export")

    segments: list[dict] = []
    for entry in entries:
        if not isinstance(entry, dict):
            raise CutError("invalid render order entry: expected {session_id, clip_id} object")
        sid = entry.get("session_id")
        cid = entry.get("clip_id")
        if not isinstance(sid, str) or not isinstance(cid, str) or not sid or not cid:
            raise CutError("invalid render order entry: session_id and clip_id must be non-empty strings")
        found = None
        for i, an in enumerate(analyses):
            if an.get("session", {}).get("id") != sid:
                continue
            for clip in (an.get("cutlist", {}).get("clips") or []):
                if isinstance(clip, dict) and clip.get("id") == cid:
                    found = (i, an, clip)
                    break
            if found is not None:
                break
        if found is None:
            raise CutError(f"render order clip not found: {sid}:{cid}")
        idx, an, clip = found
        segments.append(_export_segment(idx, an, clip))
    return segments


def load_render_order_file(path: str | Path) -> list:
    try:
        raw = Path(path).read_text(encoding="utf-8-sig")
    except OSError as exc:
        raise CutError(f"cannot read render order file {path}: {exc}") from exc
    try:
        entries = json.loads(raw)
    except ValueError as exc:
        raise CutError(f"invalid render order JSON in {path}: {exc}") from exc
    if not isinstance(entries, list):
        raise CutError("render order must be a JSON array")
    return entries


def cmd_export(args: argparse.Namespace) -> int:
    main_dir = Path(args.session_dir)
    main_session = load_session(main_dir)
    _events, _bad = load_events(main_dir)  # validate early

    fade = int(args.fade) if args.fade is not None else 0
    if fade < 0:
        raise CutError("--fade must be >= 0")
    retry_hold = float(args.retry_hold) if getattr(args, "retry_hold", None) is not None else 1.0
    if retry_hold < 0:
        raise CutError("--retry-hold must be >= 0")
    checkpoint_splice, cp_tail = _checkpoint_args(args)

    ffmpeg, ffprobe = resolve_ffmpeg(args.ffmpeg)
    if ffmpeg is None:
        raise CutError("ffmpeg not found; cannot export film (use --ffmpeg or set FFMPEG)")

    dirs: list[Path] = [main_dir]
    seen = {main_dir.resolve()}
    for extra in (args.sessions or []):
        p = Path(extra)
        try:
            rp = p.resolve()
        except OSError:
            rp = p
        if rp in seen:
            continue
        seen.add(rp)
        dirs.append(p)

    main_cut_path = main_dir / "cutlist.json"
    fps = 60
    existing_main_cut: dict | None = None
    if main_cut_path.is_file():
        try:
            loaded = json.loads(main_cut_path.read_text(encoding="utf-8-sig"))
            if isinstance(loaded, dict):
                existing_main_cut = loaded
                f = loaded.get("fps")
                if isinstance(f, (int, float)) and not isinstance(f, bool) and f > 0:
                    fps = int(f)
        except Exception:  # noqa: BLE001 - stale/broken cutlist is regenerated
            existing_main_cut = None

    analyses: list[dict] = []
    for d in dirs:
        analyses.append(_analyze_for_export(
            d, fps, ffmpeg, ffprobe,
            checkpoint_splice=checkpoint_splice, cp_tail=cp_tail,
        ))

    render_order_file = getattr(args, "render_order_file", None)
    if render_order_file is not None:
        entries = load_render_order_file(render_order_file)
        segments = segments_from_render_order(analyses, entries)
        for seg in segments:
            master_path = seg["master"]
            if not master_path.is_file():
                raise CutError(f"master video not found for session {seg['session_dir']}: {master_path}")
    else:
        merged = merge_film_clips(analyses)
        if not merged:
            raise CutError("no completed rooms found in the given sessions; nothing to export")

        segments = []
        for idx, clip in merged:
            an = analyses[idx]
            master_path = an["master_path"]
            if not master_path.is_file():
                raise CutError(f"master video not found for session {an['dir']}: {master_path}")
            segments.append(_export_segment(idx, an, clip))

    def abs_ms(an: dict, t_sec: float) -> float:
        sess = an["session"]
        return float(sess.get("start_wall_ms") or 0) + float(t_sec) * 1000.0 - float(sess.get("offset_ms", 0) or 0)

    # 重试停顿：玩家通过 A 后在下一个房间 B 死了几次才过 → 把 A 的片段末尾向后
    # 多录 retry_hold 秒（录到走进 B 的开头画面），再切到 B 的成功片段；
    # 若 A、B 是首尾相接一命连续通过（或间隔来自跨场/换图而非重试），则不延长。
    if retry_hold > 0:
        for i in range(len(segments) - 1):
            cur = segments[i]
            nxt = segments[i + 1]
            if cur["analysis_idx"] != nxt["analysis_idx"]:
                continue  # 跨场次：不是同房间内重试，不延长
            cur_an = analyses[cur["analysis_idx"]]
            cur_abs_end = abs_ms(cur_an, cur["end"])
            nxt_abs_start = abs_ms(cur_an, nxt["start"])
            if nxt_abs_start <= cur_abs_end + 0.25:
                continue  # 连续通过，不加停顿
            next_room = nxt["room"]
            retried = False
            for att in cur_an["internal"].get("attempts", []):
                if att.get("result") != "failed":
                    continue
                if (att.get("room") or "") != next_room:
                    continue
                a_start = float(att.get("start_ts") or 0.0)
                a_end = float(att.get("end_ts") or 0.0)
                if a_start >= cur_abs_end - 1.0 and a_end <= nxt_abs_start + 1.0:
                    retried = True
                    break
            if not retried:
                continue
            max_end = cur["master_duration"] if cur["master_duration"] > 0 else cur["end"] + retry_hold
            max_end = min(max_end, nxt["start"])
            new_end = min(cur["end"] + retry_hold, max_end)
            if new_end > cur["end"] + 1e-6:
                delta = new_end - cur["end"]
                cur["hold_seconds"] = _r6(delta)
                cur["end"] = new_end
                if cur.get("pieces"):
                    cur["pieces"][-1]["end"] = float(cur["pieces"][-1]["end"]) + delta

    # Output target.
    if args.out:
        out_arg = str(args.out)
        if out_arg.endswith("/") or out_arg.endswith("\\"):
            out_dir = Path(out_arg)
            out_dir.mkdir(parents=True, exist_ok=True)
            out_path = out_dir / "film.mp4"
        else:
            out_path = Path(out_arg)
            if out_path.is_dir():
                out_path = out_path / "film.mp4"
    else:
        out_path = main_dir / "film.mp4"
    out_path.parent.mkdir(parents=True, exist_ok=True)

    encoder_pref = getattr(args, "encoder", None) or "auto"
    enc = resolve_video_encoder(ffmpeg, encoder_pref)
    hwdec_pref = getattr(args, "hwdec", None) or "auto"
    tmp_dir = Path(tempfile.mkdtemp(prefix=".export_", dir=str(main_dir)))
    try:
        audio_cache: dict[str, bool] = {}
        seg_paths: list[Path] = []
        for i, seg in enumerate(segments):
            mp = Path(seg["master"])
            key = str(mp.resolve())
            if key not in audio_cache:
                audio_cache[key] = probe_has_audio(ffprobe, mp, ffmpeg)
            seg_path = tmp_dir / f"seg_{i:04d}.mp4"
            encode_clip_pieces(
                ffmpeg, mp, seg["pieces"], fps, seg_path,
                fade_frames=fade, has_audio=audio_cache[key], encoder=enc, hwdec=hwdec_pref,
            )
            seg_paths.append(seg_path)
        concat_segments(ffmpeg, seg_paths, out_path)
    finally:
        shutil.rmtree(tmp_dir, ignore_errors=True)

    # Update the main cutlist film descriptor.
    multi = len(analyses) > 1
    film_segments: list[dict] = []
    for seg in segments:
        item: dict = {
            "src": seg["master_name"],
            "start": _r6(seg["start"]),
            "end": _r6(seg["end"]),
        }
        if multi:
            item["session"] = seg["session_id"]
        if len(seg["pieces"]) > 1:
            item["pieces"] = [
                {"start": _r6(p["start"]), "end": _r6(p["end"])}
                for p in seg["pieces"]
            ]
        film_segments.append(item)

    session_ids: list[str] = []
    for an in analyses:
        sid = an["session"]["id"]
        if sid not in session_ids:
            session_ids.append(sid)

    is_partial = (
        bool(args.partial)
        or bool(main_session.get("partial"))
        or not analyses[0]["internal"].get("has_hub")
    )

    cut: dict
    if existing_main_cut is not None:
        cut = existing_main_cut
    else:
        cut = analyses[0]["cutlist"]
    if multi:
        film_start = film_segments[0]["start"] if film_segments else 0.0
        film_end = film_segments[-1]["end"] if film_segments else 0.0
    else:
        # Single-session export keeps the contract film bounds (e.g. master
        # duration when the session never returned to the hub).
        base_film = analyses[0]["cutlist"].get("film") or {}
        film_start = base_film.get("start", film_segments[0]["start"] if film_segments else 0.0)
        film_end = base_film.get("end", film_segments[-1]["end"] if film_segments else 0.0)
    cut["film"] = {
        "session": main_session["id"],
        "start": film_start,
        "end": film_end,
        "segments": film_segments,
        "sessions": session_ids,
    }
    cut["partial"] = is_partial
    cut["visited"] = analyses[0]["cutlist"].get("visited", [])
    write_json_atomic(main_cut_path, cut)

    print(
        f"film: {out_path} segments={len(segments)} "
        f"sessions={len(session_ids)} fade={fade} retry_hold={retry_hold:g} encoder={enc}"
    )
    return 0


# ---------------------------------------------------------------------------
# live-clip (incremental slices while recording)
# ---------------------------------------------------------------------------

def cmd_live_clip(args: argparse.Namespace) -> int:
    session_dir = Path(args.session_dir)
    session = load_session(session_dir)
    raw_path = Path(args.raw)
    if not raw_path.is_file():
        raise CutError(f"raw video not found: {raw_path}")

    events, bad_events = load_events(session_dir)
    fps = int(args.fps) if args.fps is not None else 60
    if fps <= 0:
        raise CutError("--fps must be > 0")
    offset_ms = int(session.get("offset_ms", 0) or 0)
    checkpoint_splice, cp_tail = _checkpoint_args(args)

    warnings: list[dict] = []
    if bad_events > 0:
        warnings.append(_warn("bad_event_line", f"skipped {bad_events} invalid line(s) in events.jsonl", 0))

    # Do not probe master: derive an upper bound from the live event tail.
    if events:
        last_ts = max(float(e["ts"]) for e in events)
        duration = max(0.0, (last_ts - float(session["start_wall_ms"]) + offset_ms) / 1000.0) + 1.0
    else:
        duration = 1.0

    cutlist, _internal = build_analysis(
        session, events, duration, offset_ms, fps, warnings,
        checkpoint_splice=checkpoint_splice, cp_tail=cp_tail,
    )
    cutlist_path = session_dir / "cutlist.json"
    write_json_atomic(cutlist_path, cutlist)

    ffmpeg, ffprobe = resolve_ffmpeg(getattr(args, "ffmpeg", None))
    if ffmpeg is None:
        raise CutError("ffmpeg not found")
    ffprobe_arg = getattr(args, "ffprobe", None)
    if ffprobe_arg:
        ffprobe = ffprobe_arg
    encoder_pref = getattr(args, "encoder", None) or "auto"
    enc = resolve_video_encoder(ffmpeg, encoder_pref)
    has_audio = probe_has_audio(ffprobe, raw_path, ffmpeg)
    hwdec_pref = getattr(args, "hwdec", None) or "auto"

    clips_dir = session_dir / "clips"
    clips_dir.mkdir(parents=True, exist_ok=True)
    new_count = 0
    for clip in cutlist["clips"]:
        out_path = session_dir / clip["clip"]
        try:
            existing_size = out_path.stat().st_size if out_path.is_file() else 0
        except OSError:
            existing_size = 0
        if existing_size > 0:
            continue
        pieces = clip.get("pieces") or [{"start": clip["start"], "end": clip["end"]}]
        out_path.parent.mkdir(parents=True, exist_ok=True)
        tmp_path = out_path.with_name(out_path.name + ".tmp.mp4")
        try:
            encode_clip_pieces(
                ffmpeg, raw_path, pieces, fps, tmp_path,
                fade_frames=0, has_audio=has_audio, encoder=enc, hwdec=hwdec_pref,
            )
            os.replace(str(tmp_path), str(out_path))
        except BaseException:
            try:
                tmp_path.unlink()
            except OSError:
                pass
            raise
        new_count += 1

    total = len(cutlist["clips"])
    print(f"live-clip: {new_count} new / {total} total → {cutlist_path}")
    return 0


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------

def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="cut.py", description="Celeste Auto Run Cut desk offline cutter")
    sub = parser.add_subparsers(dest="command", required=True)

    pa = sub.add_parser("analyze", help="analyze a session; write cutlist.json and clips/*.mp4")
    pa.add_argument("session_dir")
    pa.add_argument("--offset-ms", type=int, default=None, dest="offset_ms", metavar="N")
    pa.add_argument("--fps", type=int, default=60)
    pa.add_argument("--ffmpeg", default=None, metavar="PATH")
    pa.add_argument("--encoder", default="auto", choices=["auto", "nvenc", "x264"], help="video encoder (default auto: GPU NVENC if available)")
    pa.add_argument("--hwdec", default="auto", choices=["auto", "off"], help="AV1 source GPU decode via NVDEC (default auto; off forces software)")
    pa.add_argument("--checkpoint-splice", choices=["on", "off"], default="on", dest="checkpoint_splice",
                    help="splice checkpoint attempts into one clip (default on; off keeps last success only)")
    pa.add_argument("--cp-tail", type=float, default=0.25, dest="cp_tail", metavar="SECONDS",
                    help="extra tail after new checkpoint before hard cut (default 0.25; >= 0)")

    pe = sub.add_parser("export", help="export merged film.mp4 from one or more sessions")
    pe.add_argument("session_dir")
    pe.add_argument("--sessions", action="extend", nargs="+", default=[], metavar="DIR")
    pe.add_argument("--fade", type=int, default=0, metavar="FRAMES")
    pe.add_argument("--retry-hold", type=float, default=1.0, dest="retry_hold", metavar="SECONDS",
                    help="extend previous segment by N seconds before a retry jump (0 disables; default 1.0)")
    pe.add_argument("--partial", action="store_true")
    pe.add_argument("--out", default=None, metavar="PATH")
    pe.add_argument("--ffmpeg", default=None, metavar="PATH")
    pe.add_argument("--encoder", default="auto", choices=["auto", "nvenc", "x264"], help="video encoder (default auto: GPU NVENC if available)")
    pe.add_argument("--hwdec", default="auto", choices=["auto", "off"], help="AV1 GPU decode via NVDEC (default auto; off forces software)")
    pe.add_argument("--checkpoint-splice", choices=["on", "off"], default="on", dest="checkpoint_splice",
                    help="splice checkpoint attempts into one segment (default on; off keeps last success only)")
    pe.add_argument("--cp-tail", type=float, default=0.25, dest="cp_tail", metavar="SECONDS",
                    help="extra tail after new checkpoint before hard cut (default 0.25; >= 0)")
    pe.add_argument("--render-order-file", default=None, dest="render_order_file", metavar="PATH",
                    help="JSON array of {session_id, clip_id} defining the exact film segment order")

    pl = sub.add_parser("live-clip", help="incrementally encode newly completed room clips from live events")
    pl.add_argument("session_dir")
    pl.add_argument("--raw", required=True, metavar="PATH", help="raw recording mkv used as slice source")
    pl.add_argument("--fps", type=int, default=60)
    pl.add_argument("--ffmpeg", default=None, metavar="PATH")
    pl.add_argument("--ffprobe", default=None, metavar="PATH")
    pl.add_argument("--encoder", default="auto", choices=["auto", "nvenc", "x264"], help="video encoder (default auto: GPU NVENC if available)")
    pl.add_argument("--hwdec", default="auto", choices=["auto", "off"], help="AV1 source GPU decode via NVDEC (default auto; off forces software)")
    pl.add_argument("--checkpoint-splice", choices=["on", "off"], default="on", dest="checkpoint_splice",
                    help="splice checkpoint attempts into one clip (default on; off keeps last success only)")
    pl.add_argument("--cp-tail", type=float, default=0.25, dest="cp_tail", metavar="SECONDS",
                    help="extra tail after new checkpoint before hard cut (default 0.25; >= 0)")

    sub.add_parser("version", help="print version")
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        if args.command == "version":
            print(f"cut.py {VERSION}")
            return 0
        if args.command == "analyze":
            return cmd_analyze(args)
        if args.command == "export":
            return cmd_export(args)
        if args.command == "live-clip":
            return cmd_live_clip(args)
    except CutError as exc:
        print(f"cut.py: error: {exc}", file=sys.stderr)
        return 1
    parser.error("unknown command")
    return 2


if __name__ == "__main__":
    sys.exit(main())
