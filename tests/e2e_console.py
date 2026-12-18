"""End-to-end scripted test for the Celeste Auto Run Cut desk console backend (uses real OBS if available).

Flow: start backend with temp ledger/out dirs -> arm recorder -> feed synthetic ledger events
(map_enter -> room_enter/death/attempts/room_clear -> map_complete/map_exit/hub_enter) ->
backend drives OBS StartRecord/StopRecord -> session dir with master.mkv/events.jsonl/session.json/map.json ->
cut.py analyze produces cutlist.json + clips -> export.film produces film.mp4 -> agent API checks.

Usage: python tests/e2e_console.py [--exe path] [--port 8788] [--skip-obs]
Exit code 0 on success.
"""
import argparse
import http.client as hc
import json
import os
import re
import shutil
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))  # Celeste/
FFMPEG = os.path.join(ROOT, "tools", "ffmpeg", "bin", "ffmpeg.exe")
if not os.path.exists(FFMPEG):
    FFMPEG = "ffmpeg"


def http(port, method, path, body=None, token=None, timeout=10):
    conn = hc.HTTPConnection("127.0.0.1", port, timeout=timeout)
    headers = {}
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        headers["Content-Type"] = "application/json"
    if token:
        headers["X-CC-Token"] = token
    conn.request(method, path, body=data if body is not None else None, headers=headers)
    r = conn.getresponse()
    raw = r.read()
    conn.close()
    try:
        js = json.loads(raw.decode("utf-8"))
    except Exception:
        js = None
    return r.status, js, raw


def get_state(port):
    st, js, _ = http(port, "GET", "/api/state")
    return js if st == 200 else None


def call(port, name, args=None, token=None):
    st, js, raw = http(port, "POST", "/api/agent/call" if token else "/api/call",
                       {"name": name, "args": args or {}}, token=token)
    return st, js


def wait_for(desc, fn, timeout=25, interval=0.25):
    t0 = time.time()
    last = None
    while time.time() - t0 < timeout:
        try:
            v = fn()
            last = v
            if v:
                return v
        except Exception as e:
            last = e
        time.sleep(interval)
    raise AssertionError(f"timeout waiting for {desc} (last={last!r})")


class Ledger:
    def __init__(self, root):
        self.dir = os.path.join(root, "events")
        os.makedirs(self.dir, exist_ok=True)
        os.makedirs(os.path.join(root, "maps"), exist_ok=True)
        self.path = os.path.join(self.dir, "events_20261216-213000.jsonl")
        self.f = open(self.path, "a", encoding="utf-8", newline="\n")
        self.seq = 0

    def emit(self, type_, **fields):
        self.seq += 1
        now_ms = int(time.time() * 1000)
        d = {"v": 1, "seq": self.seq, "ts": now_ms,
             "iso": time.strftime("%Y-%m-%dT%H:%M:%S", time.localtime()) + ".000+08:00",
             "mono": 1000 + self.seq * 100, "pid": 4242, "type": type_}
        d.update(fields)
        self.f.write(json.dumps(d, ensure_ascii=False) + "\n")
        self.f.flush()
        return now_ms

    def close(self):
        self.f.close()


def probe_duration(path):
    """Return duration seconds via ffmpeg -i stderr."""
    out = subprocess.run([FFMPEG, "-hide_banner", "-i", path], capture_output=True, text=True,
                         encoding="utf-8", errors="replace", timeout=30)
    txt = out.stderr or ""
    m = re.search(r"Duration:\s*(\d+):(\d+):(\d+(?:\.\d+)?)", txt)
    if not m:
        return None
    return int(m.group(1)) * 3600 + int(m.group(2)) * 60 + float(m.group(3))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--exe", default="")
    ap.add_argument("--port", type=int, default=8788)
    ap.add_argument("--skip-obs", action="store_true")
    ap.add_argument("--obs-exe", default=os.environ.get("OBS_EXE", ""))
    ap.add_argument("--launch-obs", action="store_true")
    args = ap.parse_args()

    exe = args.exe
    if not exe:
        for cand in ("target/release/clearcut-console.exe", "target/debug/clearcut-console.exe"):
            p = os.path.join(ROOT, "app", "backend", cand)
            if os.path.exists(p):
                exe = p
                break
    if not exe or not os.path.exists(exe):
        print("backend exe not found:", exe)
        return 2

    work = os.path.join(ROOT, "tests", ".e2e")
    if os.path.exists(work):
        shutil.rmtree(work)
    out_root = os.path.join(work, "out")
    ledger_root = os.path.join(work, "ledger")
    os.makedirs(out_root, exist_ok=True)
    os.makedirs(ledger_root, exist_ok=True)

    env = os.environ.copy()
    env.update({
        "CELESTECUT_ROOT": ROOT,
        "CELESTECUT_OUT": out_root,
        "CELESTECUT_LEDGER": ledger_root,
        "CELESTECUT_OBS_WS": "ws://127.0.0.1:4455",
        "CELESTECUT_PORT": str(args.port),
    })
    obs_proc = None
    if args.launch_obs and not args.skip_obs:
        obs_exe = args.obs_exe
        if not obs_exe:
            for cand in (
                r"C:\Program Files\obs-studio\bin\64bit\obs64.exe",
                r"C:\Program Files (x86)\obs-studio\bin\64bit\obs64.exe",
                r"D:\Steam\steamapps\common\OBS Studio\bin\64bit\obs64.exe",
            ):
                if os.path.exists(cand):
                    obs_exe = cand
                    break
        if not obs_exe or not os.path.exists(obs_exe):
            print("OBS not found; pass --obs-exe or set OBS_EXE, or use --skip-obs")
            return 2
        try:
            try:
                shutil.rmtree(os.path.join(os.environ.get("APPDATA", ""), "obs-studio", ".sentinel"), ignore_errors=True)
            except Exception:
                pass
            obs_proc = subprocess.Popen([obs_exe, "--minimize-to-tray"],
                                        cwd=os.path.dirname(obs_exe),
                                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            print("[0] launched OBS pid", obs_proc.pid)
        except Exception as e:
            print("launch OBS failed:", e)
    logf = open(os.path.join(work, "backend.log"), "w", encoding="utf-8")
    proc = subprocess.Popen([exe, "--port", str(args.port)], cwd=os.path.join(ROOT, "app", "backend"),
                            env=env, stdout=logf, stderr=subprocess.STDOUT)
    ok = False
    try:
        wait_for("health", lambda: http(args.port, "GET", "/api/health")[0] == 200, timeout=15)
        token = open(os.path.join(ROOT, "app", "backend", "token.txt"), encoding="utf-8").read().strip()
        print("[1] backend up, token ok:", bool(token))

        # agent auth: tools & call require token, state mirrors /api/state
        st, _, _ = http(args.port, "GET", "/api/agent/tools")
        assert st == 401, f"expected 401 for tools without token, got {st}"
        st, js, _ = http(args.port, "GET", "/api/agent/state", token=token)
        assert st == 200 and "recorder" in js
        st, tools, _ = http(args.port, "GET", "/api/agent/tools", token=token)
        names = [t["name"] for t in tools]
        for need in ("recorder.arm", "recorder.disarm", "export.film", "rooms.select", "project.select"):
            assert need in names, f"missing tool {need}: {names}"
        print("[2] agent API ok, tools:", len(names))

        if args.skip_obs:
            print("skip obs mode: only API smoke tested")
            ok = True
            return 0

        # wait OBS connected
        state = wait_for("obs connected", lambda: (get_state(args.port) or {}).get("recorder", {}).get("obs", {}).get("connected") and get_state(args.port), timeout=40)
        print("[3] obs connected:", state["recorder"]["obs"])

        # synthetic map.json (written by mod normally)
        sid = "Celeste/1-ForsakenCity"
        map_key = "Celeste-1-ForsakenCity__m0"
        map_json = {
            "v": 1, "area_sid": sid, "area_id": 1, "mode": 0, "title": "Forsaken City", "level_set": "Celeste",
            "bounds": {"x": 0, "y": 0, "w": 640, "h": 184}, "start": "1-A",
            "rooms": [
                {"name": "1-A", "bounds": {"x": 0, "y": 0, "w": 320, "h": 184}},
                {"name": "2-B", "bounds": {"x": 320, "y": 0, "w": 320, "h": 184}},
            ],
            "exported_iso": "2026-12-16T21:30:00.000+08:00",
        }
        os.makedirs(os.path.join(ledger_root, "maps"), exist_ok=True)
        with open(os.path.join(ledger_root, "maps", map_key + ".json"), "w", encoding="utf-8") as f:
            json.dump(map_json, f, ensure_ascii=False)

        led = Ledger(ledger_root)
        st, js = call(args.port, "recorder.arm", {})
        assert st == 200 and js.get("ok"), js
        led.emit("game_start", version="0.1.0")
        led.emit("map_enter", area_sid=sid, area_id=1, mode=0, title="Forsaken City", room="1-A", kind="enter")
        state = wait_for("recording", lambda: (get_state(args.port) or {}).get("recorder", {}).get("state") == "recording" and get_state(args.port), timeout=20)
        print("[4] recording started, bound:", state["recorder"]["current"].get("title") if state["recorder"].get("current") else state["recorder"])
        time.sleep(1.2)
        led.emit("room_enter", area_sid=sid, room="1-A", hub=False, kind="normal")
        led.emit("attempt_start", room="1-A", kind="enter")
        time.sleep(1.5)
        led.emit("death", room="1-A", area_sid=sid)
        time.sleep(0.4)
        led.emit("attempt_start", room="1-A", kind="respawn")
        time.sleep(1.6)
        led.emit("room_clear", area_sid=sid, **{"from": "1-A"}, to="2-B", dir=[1, 0])
        time.sleep(0.5)
        led.emit("room_enter", area_sid=sid, room="2-B", hub=False, kind="normal")
        led.emit("attempt_start", room="2-B", kind="enter")
        time.sleep(1.6)
        led.emit("map_complete", area_sid=sid, room="2-B")
        time.sleep(0.4)
        led.emit("map_exit", area_sid=sid, room="2-B", reason="complete", mode="Completed")
        time.sleep(1.4)
        led.emit("hub_enter", area_sid="StrawberryJam2021/0-Lobbies/0", area_id=0, mode=0, title="Lobby", room="Lobby", hub_kind="after_complete")
        state = wait_for("stopped->armed", lambda: (get_state(args.port) or {}).get("recorder", {}).get("state") in ("armed", "idle") and get_state(args.port), timeout=25)
        print("[5] auto-stopped, recorder state:", state["recorder"]["state"])
        led.close()

        # locate session dir
        sess_dirs = []
        for mk in os.listdir(out_root):
            for sid_dir in os.listdir(os.path.join(out_root, mk)):
                d = os.path.join(out_root, mk, sid_dir)
                if os.path.isdir(d):
                    sess_dirs.append((mk, sid_dir, d))
        assert sess_dirs, "no session dir created"
        mk, sess_id, sdir = sess_dirs[0]
        print("[6] session dir:", mk, sess_id)

        # wait for master + auto analyze
        def analyzed():
            if not (os.path.exists(os.path.join(sdir, "master.mkv")) and os.path.exists(os.path.join(sdir, "cutlist.json"))):
                return False
            cl = json.load(open(os.path.join(sdir, "cutlist.json"), encoding="utf-8"))
            if not cl.get("rooms"):
                return False
            clips = [os.path.exists(os.path.join(sdir, r["clip"])) for r in cl["rooms"]]
            return all(clips) and cl
        cut = wait_for("analyze + clips", analyzed, timeout=90)
        print("[7] cutlist rooms:", [(r["room"], round(r["start"], 2), round(r["end"], 2), r.get("order")) for r in cut["rooms"]])
        print("    drops:", [(round(d["start"], 2), round(d["end"], 2), d.get("reason")) for d in cut.get("drops", [])])
        print("    warnings:", cut.get("warnings"))
        dur_master = probe_duration(os.path.join(sdir, "master.mkv"))
        print("    master duration:", dur_master)
        assert dur_master and dur_master > 3.0, "master too short"

        # event ledger copied
        ev_lines = [json.loads(l) for l in open(os.path.join(sdir, "events.jsonl"), encoding="utf-8") if l.strip()]
        types = [e["type"] for e in ev_lines]
        for t in ("map_enter", "death", "room_clear", "map_complete", "map_exit", "hub_enter"):
            assert t in types, f"events.jsonl missing {t}: {types}"
        assert os.path.exists(os.path.join(sdir, "map.json")), "map.json not copied"
        print("[8] events.jsonl types ok:", len(ev_lines), "map.json copied")

        # project should be auto-selected once the first analyze finishes (no manual project.select)
        state = wait_for("auto-selected project", lambda: (get_state(args.port) or {})["project"]["map_key"] == map_key and get_state(args.port), timeout=10)
        proj = state["project"]
        assert proj["rooms"], "project has no rooms after auto-select"
        print("[9] project rooms:", [(r["name"], r["state"], r["order"], bool(r.get("clip_url"))) for r in proj["rooms"]], "chain:", proj["chain"])
        assert {r["name"] for r in proj["rooms"]} == {"1-A", "2-B"}
        assert all(r["state"] == "cleared" for r in proj["rooms"]), proj["rooms"]
        assert proj["chain"] == ["1-A", "2-B"], proj["chain"]

        st, js = call(args.port, "rooms.select", {"room": "1-A"})
        assert st == 200 and js.get("ok"), js
        state = get_state(args.port)
        print("[10] selected player url:", state["player"]["url"])
        assert state["selection"]["room"] == "1-A" and state["player"]["url"], state["player"]

        # static file serving of clip
        url = state["player"]["url"]
        conn = hc.HTTPConnection("127.0.0.1", args.port, timeout=5)
        conn.request("GET", url, headers={"Range": "bytes=0-99"})
        rr = conn.getresponse()
        body = rr.read()
        conn.close()
        print("    clip fetch:", rr.status, len(body), "bytes")
        assert rr.status in (200, 206) and len(body) > 0

        # export film via agent API
        st, js = call(args.port, "export.film", {"session_id": sess_id, "fade_frames": 0}, token=token)
        assert st == 200 and js.get("ok"), js

        def exported():
            s = get_state(args.port)
            e = s.get("export", {})
            if e.get("status") == "error":
                raise AssertionError("export error: " + str(e))
            return e.get("status") == "done" and e
        exp = wait_for("export done", exported, timeout=120)
        film = os.path.join(sdir, "film.mp4")
        assert os.path.exists(film), "film.mp4 missing"
        dur_film = probe_duration(film)
        print("[11] export done:", exp.get("message"), "film duration:", dur_film, "size:", os.path.getsize(film))
        assert dur_film and dur_film > 2.0

        # session list has film
        state = get_state(args.port)
        print("[12] session_list:", [(s["id"], s["status"], s.get("has_film")) for s in state["session_list"]])
        ok = True
        print("E2E PASS")
        return 0
    except Exception as e:
        print("E2E FAIL:", repr(e))
        try:
            time.sleep(0.5)
            print("--- backend.log tail ---")
            print(open(os.path.join(work, "backend.log"), encoding="utf-8", errors="replace").read()[-2500:])
        except Exception:
            pass
        return 1
    finally:
        try:
            proc.terminate()
        except Exception:
            pass
        try:
            logf.close()
        except Exception:
            pass
        try:
            if obs_proc is not None and obs_proc.poll() is None:
                # 优雅关闭 OBS（先 WM_CLOSE；等不到再考虑强杀——但强杀会留下 sentinel 导致下次安全模式弹窗，绝不强杀）
                subprocess.run(["taskkill", "/PID", str(obs_proc.pid)], capture_output=True, timeout=10)
                try:
                    obs_proc.wait(timeout=12)
                except Exception:
                    print("note: OBS did not exit gracefully (已发送关闭请求)")
        except Exception:
            pass


if __name__ == "__main__":
    sys.exit(main())
