# packaging — 启动器 / 安装器 / 一键打包

这里放 Windows 原生启动器、安装器的 C 源码和打包脚本。**最终用户只需要下载 Release 里的 `CelesteAutoRunCutDesk-Setup-3.5.0.exe` 安装即可**；本目录是给维护者改界面/改打包内容用的。

## 产物

| 文件 | 说明 |
|---|---|
| `dist/CelesteAutoRunCutDesk.exe` | 独立启动器（约 25 KB，原生 Win32，无运行时依赖）。双击：OBS 没开则尝试拉起 → 启动本地后台（隐藏窗口）→ 等健康检查通过 → 打开浏览器 `http://127.0.0.1:8765`；小窗口可「打开控制台网页 / 打开视频目录 / 停止后台并退出」。也支持 `--test`（只测启动后台+健康检查，不开浏览器/窗口，测完自动停后台）。 |
| `dist/CelesteAutoRunCutDesk-Setup-<ver>.exe` | 单文件安装器（约 40 MB）。本身是 `setup_stub.exe` + `payload.zip` + 16 字节尾记录（8 字节 zip 长度小端 + 魔数 `CUTPAY01`）。安装时把 payload 解压到安装目录，按需把内置 mod zip 装进 `Celeste\Mods\ClearCut`，创建快捷方式，并尽量读取本机 OBS WebSocket 配置生成 `app\backend\obs.json`。 |

## 安装后的目录结构

```text
<安装目录>/
├─ CelesteAutoRunCutDesk.exe          启动器（桌面/开始菜单快捷方式指向它）
├─ app/backend/clearcut-console.exe   本地后台
├─ app/backend/obs.json               首次安装自动生成（已存在不覆盖）
├─ app/frontend/dist/                 网页控制台静态文件
├─ app/plugins/hello-world/           插件示例
├─ tools/cut.py                       剪辑/拼接/导出脚本
├─ tools/ffmpeg/bin/ffmpeg.exe        内置 ffmpeg
├─ tools/python/                      嵌入式 Python 运行时（用户无需自装 Python）
├─ mod/ClearCut.zip                   内置 mod（everest.yaml + bin/ClearCut.dll）
├─ docs/ README.md CHANGELOG.md LICENSE
└─ videos/ settings.json ...          运行后生成（录像、片段、成片、设置）
```

后端启动时从 exe 所在位置向上找到含 `tools/cut.py` 的目录作为 `software_root`（即安装目录），所以安装布局不需要改后端代码；`config.rs` 还会优先使用 `<software_root>/tools/python/python.exe`。

## 安装器界面与参数

图形界面可改安装目录、是否创建桌面/开始菜单快捷方式、是否同时安装 mod 到 Celeste、是否装完立即启动；Celeste 目录自动探测（环境变量 `CELESTE_DIR`、Steam 注册表、常见 Steam 路径），也可手动浏览选择（选含 `Celeste.exe` 的目录）。

静默安装（测试/批处理用）：

```bash
CelesteAutoRunCutDesk-Setup-3.5.0.exe --silent --dir "D:\Apps\CelesteAutoRunCutDesk" \
  --celeste "D:\Steam\steamapps\common\Celeste" [--no-shortcuts] [--no-mod] [--no-launch] [--launch]
```

- 默认安装目录：`%LOCALAPPDATA%\Programs\CelesteAutoRunCutDesk`（不需要管理员权限）。
- 安装日志（仅失败/阶段摘要）：`%TEMP%\CelesteAutoRunCutDesk-setup.log`。
- 解压用 Windows 自带的 `System32\tar.exe`（Win10 1803+/Win11），失败时回退 PowerShell `Expand-Archive`。
- 未选到有效 Celeste 目录时：界面会弹窗询问是否继续（继续则软件照装、mod 不装，后续可手动解压 `<安装目录>\mod\ClearCut.zip` 到 `Celeste\Mods\ClearCut`）。

## 自己打包

前置：

- Python 3.10+（跑 `build.py`；打包用 Python 只依赖标准库）
- 仓库已有 `tools/ffmpeg/bin/ffmpeg.exe`（不进 git，自行下载 ffmpeg 放入）
- `gcc`（MinGW-w64，含 `-municode` / `-mwindows`）在 PATH
- （重建组件时才需要）Rust `cargo`、Node `npm`（`app/frontend/node_modules` 已装）、.NET SDK + Celeste（重新编译 mod；不传 `--celeste-dir` 时自动探测常见 Steam 路径）
- 首次打包会下载 Python 3.13.7 embeddable 包到 `packaging/.cache/`（优先华为云镜像，再回退官方源等）

```bash
python packaging/build.py                # 完整构建：cargo/npm/dotnet + 打包
python packaging/build.py --skip-build   # 复用已编译的 backend/frontend，只重编 mod 并打包
python packaging/build.py --version 3.5.0 --celeste-dir "D:\Steam\steamapps\common\Celeste"
```

步骤：编译 `launcher.c` → `CelesteAutoRunCutDesk.exe`；编译 `installer.c` → `setup_stub.exe`；准备 Python 嵌入式运行时、ffmpeg、cut.py、前端 dist、后端 exe、mod zip、插件与文档到 `packaging/build/payload/`；压缩成 `payload.zip`；拼接 `stub + zip + len + CUTPAY01` 输出 `dist/CelesteAutoRunCutDesk-Setup-<version>.exe`。脚本会打印两个产物的 SHA-256。

## 本次已做的验证（2026-12-18）

- 静默安装到临时目录 + 假 Celeste 目录：0.6 秒完成，全部文件就位，`Celeste\Mods\ClearCut\{everest.yaml, bin\ClearCut.dll}` 写入，`obs.json` 自动写入本机 OBS 的密码/端口（不输出密码）。
- 安装后的后台启动 `/api/health` 200、`/` 返回新标题网页；安装目录内的嵌入式 Python + `tools/cut.py` + 内置 ffmpeg 能完整 analyze 合成场次并出 `clips/*.mp4`（NVENC）。
- 启动器 `--test`：1.2 秒内启动后台→健康检查通过→停止后台，退出码 0。

## 注意

- 安装器/启动器是原生 Win32 GUI 程序，只动态依赖系统 DLL（`KERNEL32/USER32/GDI32/SHELL32/COMCTL32/ole32/ADVAPI32/msvcrt`）。
- `dist/`、`packaging/build/`、`packaging/.cache/`、`tools/python/` 已加入 `.gitignore`；发布包作为 GitHub Release 资产上传，不提交进 git。
- 安装器不会覆盖已有的 `app\backend\obs.json`、`settings.json` 或 `videos/`；升级/重装只会补回缺失的组件与覆盖程序文件。
