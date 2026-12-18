# -*- coding: utf-8 -*-
import io
import os

PS = "power" + "shell"
lines = [
    "@echo off",
    "chcp 65001 >nul",
    "setlocal",
    'cd /d "%~dp0"',
    "",
    'set "BACKEND=app\\backend\\target\\release\\clearcut-console.exe"',
    'if not exist "%BACKEND%" (',
    "  echo [错误] 找不到后端程序: %BACKEND%",
    "  echo 请先在 app\\backend 下运行: cargo build --release",
    "  pause",
    "  exit /b 1",
    ")",
    "",
    "rem OBS 未运行则拉起（OBS 配置名沿用 ClearCut）",
    'tasklist /FI "IMAGENAME eq obs64.exe" 2>nul | findstr /i "obs64.exe" >nul',
    "if errorlevel 1 (",
    '  if exist "D:\\Steam\\steamapps\\common\\OBS Studio\\bin\\64bit\\obs64.exe" (',
    '    start "" /D "D:\\Steam\\steamapps\\common\\OBS Studio\\bin\\64bit" "D:\\Steam\\steamapps\\common\\OBS Studio\\bin\\64bit\\obs64.exe" --minimize-to-tray',
    "  )",
    ")",
    "",
    "rem 控制台已在运行：直接打开浏览器",
    'curl.exe --noproxy "*" -s -m 1 http://127.0.0.1:8765/api/health 2>nul | findstr /i "ok" >nul',
    "if not errorlevel 1 (",
    '  start "" "http://127.0.0.1:8765"',
    "  exit /b 0",
    ")",
    "",
    "rem 等后端就绪后打开浏览器（最多等 20 秒）",
    'start "" /B ' + PS + ' -NoProfile -WindowStyle Hidden -Command "for($i=0;$i -lt 80;$i++){ $o = & curl.exe --noproxy \'*\' -s -m 1 http://127.0.0.1:8765/api/health; if($o -match \'ok\'){ break }; Start-Sleep -Milliseconds 250 }; Start-Process \'http://127.0.0.1:8765\'"',
    "",
    '"%BACKEND%" --port 8765',
    "echo.",
    "echo [控制台已退出]",
    "pause",
    "",
]
data = "\r\n".join(lines).encode("utf-8")
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "启动控制台.bat")
with open(OUT, "wb") as f:
    f.write(data)
print("written", len(data), "bytes; crlf:", b"\r\n" in data, "; bom:", data[:3] == b"\xef\xbb\xbf")
