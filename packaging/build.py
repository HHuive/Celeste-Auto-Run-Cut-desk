#!/usr/bin/env python3
"""Build ClearCut / Celeste Auto Run Cut desk release artifacts.

Outputs (in dist/):
  - CelesteAutoRunCutDesk.exe                 standalone launcher (also inside installer)
  - CelesteAutoRunCutDesk-Setup-<ver>.exe     single-file installer with all runtime components

Usage:
  python packaging/build.py [--skip-build] [--version 3.5.0]

Requires (only for building, NOT for end users):
  - Rust (cargo), Node/npm (if frontend/dist missing), .NET SDK + Celeste (optional, to rebuild mod)
  - MinGW-w64 gcc in PATH
  - tools/ffmpeg/bin/ffmpeg.exe (not in git; download once)
"""
from __future__ import annotations

import argparse
import hashlib
import os
import shutil
import struct
import subprocess
import sys
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PKG = ROOT / "packaging"
BUILD = PKG / "build"
PAYLOAD = BUILD / "payload"
DIST = ROOT / "dist"

PY_VERSION = "3.13.7"
PY_FILE = f"python-{PY_VERSION}-embed-amd64.zip"
PY_URLS = [
    f"https://mirrors.huaweicloud.com/python/{PY_VERSION}/{PY_FILE}",
    f"https://www.python.org/ftp/python/{PY_VERSION}/{PY_FILE}",
    f"https://mirrors.tuna.tsinghua.edu.cn/python/{PY_VERSION}/{PY_FILE}",
    f"https://mirrors.aliyun.com/python-release/windows/{PY_FILE}",
]
PY_CACHE = PKG / ".cache" / PY_FILE
MAGIC = b"CUTPAY01"


def run(cmd: list[str], cwd: Path | None = None, check: bool = True) -> int:
    print("[build]", " ".join(str(c) for c in cmd))
    r = subprocess.run(cmd, cwd=str(cwd or ROOT))
    if check and r.returncode != 0:
        raise SystemExit(f"command failed ({r.returncode}): {' '.join(str(c) for c in cmd)}")
    return r.returncode


def which(name: str) -> str | None:
    return shutil.which(name)


def find_celeste(cli: str | None) -> Path | None:
    cands = []
    if cli:
        cands.append(cli)
    env = os.environ.get("CELESTE_DIR") or os.environ.get("CelesteDir")
    if env:
        cands.append(env)
    cands += [
        r"C:\Program Files (x86)\Steam\steamapps\common\Celeste",
        r"C:\Program Files\Steam\steamapps\common\Celeste",
        r"D:\Steam\steamapps\common\Celeste",
        r"D:\SteamLibrary\steamapps\common\Celeste",
        r"C:\SteamLibrary\steamapps\common\Celeste",
    ]
    for c in cands:
        p = Path(c)
        if (p / "Celeste.dll").is_file():
            return p
    return None


def ensure_python_embed() -> Path:
    zip_path = PY_CACHE
    if not zip_path.is_file():
        zip_path.parent.mkdir(parents=True, exist_ok=True)
        last = None
        for url in PY_URLS:
            try:
                print(f"[build] downloading {url}")
                req = urllib.request.Request(url, headers={"User-Agent": "CelesteAutoRunCutDesk-build"})
                with urllib.request.urlopen(req, timeout=45) as resp, open(zip_path, "wb") as f:
                    while True:
                        block = resp.read(65536)
                        if not block:
                            break
                        f.write(block)
                if zipfile.is_zipfile(zip_path):
                    break
            except Exception as e:  # try next mirror
                last = e
                try:
                    zip_path.unlink()
                except OSError:
                    pass
        if not zip_path.is_file():
            raise SystemExit(f"failed to download python embeddable: {last}")
    with zipfile.ZipFile(zip_path) as z:
        names = z.namelist()
        if not any(n.lower() == "python.exe" for n in names):
            raise SystemExit(f"bad python embed zip: {zip_path}")
    return zip_path


def build_backend() -> None:
    if which("cargo"):
        run(["cargo", "build", "--release"], cwd=ROOT / "app" / "backend")
    exe = ROOT / "app" / "backend" / "target" / "release" / "clearcut-console.exe"
    if not exe.is_file():
        raise SystemExit(f"backend exe not found: {exe} (install Rust and run cargo build --release)")
    dst = PAYLOAD / "app" / "backend" / "clearcut-console.exe"
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(exe, dst)


def build_frontend() -> None:
    fe = ROOT / "app" / "frontend"
    dist = fe / "dist"
    npm = which("npm")
    if npm and (fe / "node_modules").is_dir():
        run(["cmd", "/c", "npm", "run", "build"], cwd=fe)
    if not (dist / "index.html").is_file():
        raise SystemExit("frontend dist missing: run `cd app/frontend && npm install && npm run build` first")
    shutil.copytree(dist, PAYLOAD / "app" / "frontend" / "dist", dirs_exist_ok=True)


def build_mod(celeste: Path | None) -> None:
    mod_dir = ROOT / "mod" / "ClearCut"
    dll = mod_dir / "bin" / "Release" / "net8.0" / "ClearCut.dll"
    if which("dotnet") and celeste is not None:
        run(["dotnet", "build", str(mod_dir / "ClearCut.csproj"), "-c", "Release", f"-p:CelesteDir={celeste}", "-p:DeployToMods=false"])
    if not dll.is_file():
        alt = mod_dir / "bin" / "Debug" / "net8.0" / "ClearCut.dll"
        if alt.is_file():
            dll = alt
        else:
            raise SystemExit(f"mod DLL not found under mod/ClearCut/bin (build it once with dotnet)")
    stage = BUILD / "modzip"
    if stage.exists():
        shutil.rmtree(stage)
    (stage / "bin").mkdir(parents=True, exist_ok=True)
    shutil.copy2(mod_dir / "everest.yaml", stage / "everest.yaml")
    shutil.copy2(dll, stage / "bin" / "ClearCut.dll")
    out_zip = PAYLOAD / "mod" / "ClearCut.zip"
    out_zip.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(out_zip, "w", zipfile.ZIP_DEFLATED) as z:
        z.write(stage / "everest.yaml", "everest.yaml")
        z.write(stage / "bin" / "ClearCut.dll", "bin/ClearCut.dll")


def stage_payload(py_zip: Path) -> None:
    # tools/python (extractable Python runtime; no system install needed)
    py_dst = PAYLOAD / "tools" / "python"
    if py_dst.exists():
        shutil.rmtree(py_dst)
    py_dst.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(py_zip) as z:
        for info in z.infolist():
            name = info.filename
            if not name or name.endswith("/"):
                continue
            target = py_dst / name
            if not str(target.resolve()).lower().startswith(str(py_dst.resolve()).lower()):
                continue
            target.parent.mkdir(parents=True, exist_ok=True)
            with z.open(info) as src, open(target, "wb") as dst:
                shutil.copyfileobj(src, dst)
    (py_dst / "PYTHON_LICENSE.txt").write_text(
        "Bundled Python runtime: Python %s (embeddable package), distributed under the Python Software Foundation License.\n"
        "License text: https://docs.python.org/3/license.html\n" % PY_VERSION,
        encoding="utf-8",
    )
    py_exe = py_dst / "python.exe"
    if not py_exe.is_file():
        raise SystemExit("python.exe missing from embeddable package")

    # tools/cut.py + ffmpeg
    (PAYLOAD / "tools" / "ffmpeg" / "bin").mkdir(parents=True, exist_ok=True)
    shutil.copy2(ROOT / "tools" / "cut.py", PAYLOAD / "tools" / "cut.py")
    ff = ROOT / "tools" / "ffmpeg" / "bin" / "ffmpeg.exe"
    if not ff.is_file():
        raise SystemExit(f"ffmpeg not found: {ff} (download ffmpeg and place ffmpeg.exe there)")
    shutil.copy2(ff, PAYLOAD / "tools" / "ffmpeg" / "bin" / "ffmpeg.exe")
    ffp = ROOT / "tools" / "ffmpeg" / "bin" / "ffprobe.exe"
    if ffp.is_file():
        shutil.copy2(ffp, PAYLOAD / "tools" / "ffmpeg" / "bin" / "ffprobe.exe")

    # quick sanity: embedded python can run cut.py
    r = subprocess.run([str(py_exe), str(PAYLOAD / "tools" / "cut.py"), "version"],
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=60)
    if r.returncode != 0 or "cut.py" not in r.stdout:
        raise SystemExit(f"embedded python sanity check failed: {r.stdout} {r.stderr}")

    # plugins + example config + docs
    src_plugins = ROOT / "app" / "plugins" / "hello-world"
    if src_plugins.is_dir():
        shutil.copytree(src_plugins, PAYLOAD / "app" / "plugins" / "hello-world", dirs_exist_ok=True)
    (PAYLOAD / "app" / "backend").mkdir(parents=True, exist_ok=True)
    shutil.copy2(ROOT / "app" / "backend" / "obs.json.example", PAYLOAD / "app" / "backend" / "obs.json.example")
    (PAYLOAD / "docs").mkdir(parents=True, exist_ok=True)
    for rel in ("README.md", "CHANGELOG.md", "LICENSE"):
        shutil.copy2(ROOT / rel, PAYLOAD / rel)
    for rel in ("docs/软件介绍-功能与片段选择逻辑.md", "docs/蔚蓝跑图自动剪辑台-软件介绍.html"):
        shutil.copy2(ROOT / rel, PAYLOAD / rel)

    # launcher exe -> payload root
    launcher = BUILD / "CelesteAutoRunCutDesk.exe"
    shutil.copy2(launcher, PAYLOAD / "CelesteAutoRunCutDesk.exe")


def compile_c(src: Path, out: Path, libs: list[str]) -> None:
    gcc = which("gcc")
    if not gcc:
        raise SystemExit("gcc not found in PATH (install MinGW-w64 to build launcher/installer)")
    cmd = [gcc, "-O2", "-s", "-municode", "-mwindows", "-DUNICODE", "-D_UNICODE",
           "-finput-charset=UTF-8", str(src), "-o", str(out)] + libs + ["-static-libgcc"]
    run(cmd)


def make_zip(src_dir: Path, zip_path: Path) -> int:
    files = [p for p in src_dir.rglob("*") if p.is_file()]
    with zipfile.ZipFile(zip_path, "w", zipfile.ZIP_DEFLATED, compresslevel=6, allowZip64=True) as z:
        for p in sorted(files):
            z.write(p, p.relative_to(src_dir).as_posix())
    return zip_path.stat().st_size


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip-build", action="store_true", help="skip cargo/npm/dotnet builds")
    ap.add_argument("--celeste-dir", default="")
    ap.add_argument("--version", default="3.5.0")
    args = ap.parse_args()

    if BUILD.exists():
        shutil.rmtree(BUILD)
    BUILD.mkdir(parents=True, exist_ok=True)
    DIST.mkdir(parents=True, exist_ok=True)
    PAYLOAD.mkdir(parents=True, exist_ok=True)

    print("[1/7] compile launcher + installer stub")
    compile_c(PKG / "launcher.c", BUILD / "CelesteAutoRunCutDesk.exe",
              ["-lws2_32", "-lshell32", "-lole32", "-luser32", "-ladvapi32", "-lgdi32"])
    compile_c(PKG / "installer.c", BUILD / "setup_stub.exe",
              ["-lcomctl32", "-lshell32", "-lole32", "-luuid", "-lshlwapi", "-ladvapi32", "-luser32", "-lgdi32"])

    print("[2/7] python embeddable runtime")
    py_zip = ensure_python_embed()

    celeste = find_celeste(args.celeste_dir or None)
    print(f"[3/7] build components (celeste={celeste})")
    if not args.skip_build:
        build_backend()
        build_frontend()
        build_mod(celeste)
    else:
        # reuse existing built artifacts
        be = ROOT / "app" / "backend" / "target" / "release" / "clearcut-console.exe"
        (PAYLOAD / "app" / "backend").mkdir(parents=True, exist_ok=True)
        shutil.copy2(be, PAYLOAD / "app" / "backend" / "clearcut-console.exe")
        fe = ROOT / "app" / "frontend" / "dist"
        shutil.copytree(fe, PAYLOAD / "app" / "frontend" / "dist", dirs_exist_ok=True)
        build_mod(celeste)

    print("[4/7] stage payload (python, ffmpeg, cut.py, plugins, docs)")
    stage_payload(py_zip)

    print("[5/7] pack payload.zip")
    payload_zip = BUILD / "payload.zip"
    psize = make_zip(PAYLOAD, payload_zip)
    print(f"      payload.zip = {psize / 1048576:.1f} MiB")

    print("[6/7] assemble installer (stub + payload + footer)")
    stub = (BUILD / "setup_stub.exe").read_bytes()
    pzip = payload_zip.read_bytes()
    setup_path = DIST / f"CelesteAutoRunCutDesk-Setup-{args.version}.exe"
    with open(setup_path, "wb") as f:
        f.write(stub)
        f.write(pzip)
        f.write(struct.pack("<Q", len(pzip)))
        f.write(MAGIC)
    shutil.copy2(BUILD / "CelesteAutoRunCutDesk.exe", DIST / "CelesteAutoRunCutDesk.exe")

    print("[7/7] done")
    for p in (DIST / "CelesteAutoRunCutDesk.exe", setup_path):
        h = hashlib.sha256(p.read_bytes()).hexdigest()
        print(f"  {p}  ({p.stat().st_size / 1048576:.2f} MiB)  sha256={h}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
