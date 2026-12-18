# Changelog

本项目的版本记录（日期为本地开发日期）。

## v3.5 — 2026-12-18

- **更名**：产品名为 **Celeste Auto Run Cut desk · 蔚蓝跑图自动剪辑台**（原 ClearCut · 蔚蓝过关切片）。界面标题/顶栏、Everest 模组显示名、启动脚本标题、后端启动信息与使用说明、README 与文档同步新名称；图文介绍改名 `docs/蔚蓝跑图自动剪辑台-软件介绍.html`。
- **Windows 安装器 / 启动器**：新增原生 C 编写的启动器 `CelesteAutoRunCutDesk.exe`（拉起 OBS、启动后台、打开网页，小窗口可停后台）与单文件安装器 `CelesteAutoRunCutDesk-Setup-3.5.0.exe`（内置后台、网页控制台、`cut.py`、ffmpeg、嵌入式 Python 运行时与 `mod/ClearCut.zip`；安装时可勾选把 mod 直接装进 `Celeste\Mods\ClearCut`，自动读取 OBS WebSocket 密码写 `obs.json`，创建桌面/开始菜单快捷方式）。后端优先使用 `<软件目录>/tools/python/python.exe`，打包版用户无需自装 Python。打包脚本 `packaging/build.py`。
- **兼容**：旧名/内部代号 `ClearCut` 保留在 `mod/ClearCut/` 与 `ClearCut.dll`、游戏账本目录 `<Celeste>/ClearCut/`、后端程序 `clearcut-console.exe`、环境变量 `CELESTECUT_*`、OBS 配置示例名等内部标识中，已有录像/场次/设置无需迁移。

## v3.4 — 2026-12-18

- **跨房传送判定修复**：mod 识别 SJ 传送触发器的原地换房（`Session.Level` + `LoadLevel`，不走 `TransitionTo`），发 `room_teleport`；`cut.py`/实时视图/即时切片把 `room_teleport` 当作源房一次成功通过（`exit=to`）。传送侧房各自成片段，被传送截断的问题消失；`warp` 语义不变（仍不算过关）。
- **SL 读档（SpeedrunTool）修复**：mod 先发 `progress_reset` 再发 `state_restore`，两者 `room` 填实际房间；同图跨房读档补 `room_enter(kind="restore")` 并更新追踪；`cut.py` 对旧账本/时钟顺序竞态做 ±250ms 配对排序兜底。
- **金草莓死亡 / 重开区域修复**：`LevelExit.Mode.Restart` 与 `GoldenBerryRestart` 都不再发 `map_exit`，控制台不停录、不新开场次；同一场次发 `progress_reset(reason="restart"|"golden")` 后继续录。
- **复活点身份修正**：`respawn_point.idx` 仅在实际与出生点精确重合（≤0.5px）时为下标，否则 `-1`；`kind=enter/checkpoint` 按本次停留是否已发过判断；`cut.py` 检查点去重改为坐标优先，不同复活点不再因共享最近出生点下标而撞车。
- **片段/重置口径修正**：拼接段数 `pieces.length = 1 + 踩到过新检查点的失败尝试数`（一次尝试内连踩多个新检查点只留 1 段推进，截到最后一个新检查点 + 0.25s）；`checkpoint_count` 只是路线节点数；`progress_reset` 只清当前房当前到访窗口进度；停录后完整分析会重切校准即时片段。

## v3.3 — 2026-12-17

- **即时切片（live-clip）**：录制中每完成一个房间，约 1~2 秒后自动从当前 OBS 录像切出该房最终片段写入 `clips/`；被剪掉的死亡重试不会出片段；停录后完整分析会重切校准。
- **实时账本与断电恢复**：录制中逐行写 `events.jsonl`；异常退出/断电重启后自动扫描未完成场次与孤儿 `raw/*.mkv`，尝试重封装恢复；若 master 无法修复但已有即时片段，保留即时片段。
- **补录隔离与手动合并**：首次完整通关后的新场次默认隔离，不改变现有项目；支持「合并到项目」（按出入口配对替换对应槽位、保留原顺序）与「撤销合并」。
- **路径设置**：视频保存目录默认 `<软件目录>/videos`；游戏账本目录自动探测 Steam/Celeste；设置界面可修改与恢复默认，录制中禁止修改。

## v3.2 — 2026-12-17

- 分析任务长超时、失败自动重试 1 次、前端显示分析失败与重试。
- 断电/崩溃恢复扫描（`recovered` / `interrupted` 状态）、`session.recover`、损坏账本行容错。
- 磁盘防护：开录要求剩余 ≥4 GiB；录制中每 5 秒检查，低于 2 GiB 自动停录并备注原因。

## v3.1 — 2026-12-17

- 智能渲染顺序与顺序编辑：顺序条支持拖拽/删除/候选拖入，`render_order.json` 持久化自定义顺序。

## v3 — 2026-12-17

- 检查点进度线、段号徽章、连续进度线。
- 房间内死亡重试与检查点复活后的片段拼接（`pieces`）。

## v0.1.0 — 2026-12-16

- 初始版本：Everest mod（事件账本 + 地图导出）、Rust 本地后台 + Svelte 5 前端、`cut.py` + ffmpeg 每房切片与成片导出、OBS WebSocket 录制启停。
