@echo off
chcp 65001 >nul
setlocal EnableExtensions
cd /d "%~dp0"
title Celeste Auto Run Cut desk - 蔚蓝跑图自动剪辑台

set "BACKEND=app\backend\target\release\clearcut-console.exe"
if not exist "%BACKEND%" (
  echo [错误] 找不到后端程序: %BACKEND%
  echo 请先在 app\backend 下运行: cargo build --release
  pause
  exit /b 1
)

rem OBS 未运行则尝试从常见位置查找并拉起（可用环境变量 OBS_EXE 指定 obs64.exe）
tasklist /FI "IMAGENAME eq obs64.exe" 2>nul | findstr /i "obs64.exe" >nul
if not errorlevel 1 goto :obs_running

set "OBS_FOUND="
if defined OBS_EXE if exist "%OBS_EXE%" set "OBS_FOUND=%OBS_EXE%"
if not defined OBS_FOUND if exist "C:\Program Files\obs-studio\bin\64bit\obs64.exe" set "OBS_FOUND=C:\Program Files\obs-studio\bin\64bit\obs64.exe"
if not defined OBS_FOUND if exist "C:\Program Files (x86)\obs-studio\bin\64bit\obs64.exe" set "OBS_FOUND=C:\Program Files (x86)\obs-studio\bin\64bit\obs64.exe"
if not defined OBS_FOUND if exist "C:\Program Files (x86)\Steam\steamapps\common\OBS Studio\bin\64bit\obs64.exe" set "OBS_FOUND=C:\Program Files (x86)\Steam\steamapps\common\OBS Studio\bin\64bit\obs64.exe"
if not defined OBS_FOUND if exist "C:\Program Files\Steam\steamapps\common\OBS Studio\bin\64bit\obs64.exe" set "OBS_FOUND=C:\Program Files\Steam\steamapps\common\OBS Studio\bin\64bit\obs64.exe"
if not defined OBS_FOUND if exist "D:\Steam\steamapps\common\OBS Studio\bin\64bit\obs64.exe" set "OBS_FOUND=D:\Steam\steamapps\common\OBS Studio\bin\64bit\obs64.exe"
if not defined OBS_FOUND if exist "D:\SteamLibrary\steamapps\common\OBS Studio\bin\64bit\obs64.exe" set "OBS_FOUND=D:\SteamLibrary\steamapps\common\OBS Studio\bin\64bit\obs64.exe"
if not defined OBS_FOUND goto :obs_not_found

for %%I in ("%OBS_FOUND%") do set "OBS_DIR=%%~dpI"
if "%OBS_DIR:~-1%"=="\" set "OBS_DIR=%OBS_DIR:~0,-1%"
start "" /D "%OBS_DIR%" "%OBS_FOUND%" --minimize-to-tray
goto :obs_running

:obs_not_found
echo [提示] 未找到 OBS Studio（obs64.exe），请手动启动 OBS。
echo        也可设置环境变量 OBS_EXE 指向 obs64.exe 后重新运行本脚本。

:obs_running
rem 控制台已在运行：直接打开浏览器
curl.exe --noproxy "*" -s -m 1 http://127.0.0.1:8765/api/health 2>nul | findstr /i "ok" >nul
if not errorlevel 1 (
  start "" "http://127.0.0.1:8765"
  exit /b 0
)

rem 等后端就绪后打开浏览器（最多等 20 秒）
start "" /B powershell -NoProfile -WindowStyle Hidden -Command "for($i=0;$i -lt 80;$i++){ $o = & curl.exe --noproxy '*' -s -m 1 http://127.0.0.1:8765/api/health; if($o -match 'ok'){ break }; Start-Sleep -Milliseconds 250 }; Start-Process 'http://127.0.0.1:8765'"

"%BACKEND%" --port 8765
echo.
echo [控制台已退出]
pause
