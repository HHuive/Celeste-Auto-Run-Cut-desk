# tools 工具脚本

> 这些脚本都只依赖 Python 3.10+ 标准库（另加本机 ffmpeg）；不需要安装第三方 Python 包。

## `cut.py` — 离线切片 / 拼接 / 导出成片

读取一个场次目录里的 `session.json`、`events.jsonl`、`master.mkv`，按账本判定保留哪些画面、把检查点推进段拼成多段片段，并导出整张图的成片。

```bash
python tools/cut.py analyze <场次目录> [--offset-ms N] [--fps 60] [--ffmpeg PATH]
                          [--encoder auto|nvenc|x264] [--hwdec auto|off]
                          [--checkpoint-splice on|off] [--cp-tail 秒]
python tools/cut.py export  <场次目录> [--sessions 其它场次目录 ...]
                          [--fade 帧数] [--retry-hold 秒] [--partial] [--out 路径]
                          [--ffmpeg PATH] [--encoder ...] [--hwdec ...]
                          [--render-order-file 顺序.json]
python tools/cut.py live-clip <场次目录> --raw <正在录的 mkv> [--fps 60] ...
python tools/cut.py version
```

- `analyze`：生成 `cutlist.json` 和 `clips/*.mp4`（有 ffmpeg 且有 `master.mkv` 时）。
- `export`：按渲染顺序把片段拼成 `film.mp4`，写回/更新场次 `cutlist.json` 的 `film` 信息。
- `live-clip`：录制中增量切出刚通过房间的片段（后台会自动调用，一般不用手动跑）。
- `--encoder auto`：优先 GPU `h264_nvenc`，不可用自动回退 `libx264`；`--hwdec auto|off` 控制 AV1 源是否用 NVDEC。
- `--retry-hold`：通过房间 A 后在房间 B 死过再通关时，A 末尾多留一点画面再切到 B；连续通过不延长（`0` 关闭）。
- `--checkpoint-splice off`：关闭检查点拼接（只保留成功那次尝试）。
- ffmpeg 查找顺序：`--ffmpeg` > 环境变量 `FFMPEG` > `tools/ffmpeg/bin/ffmpeg.exe`（或 `tools/ffmpeg/**`）> `PATH`。ffprobe 可选，缺省时自动回退解析 `ffmpeg -i` 的 Duration/Audio 行。
- 输出片段统一重编码为 H.264（yuv420p）+ AAC 48k 立体声，浏览器可直接播放；原画 `master.mkv` 始终保留。

更细的字段/行为口径见 [`../docs/v3-接口契约.md`](../docs/v3-接口契约.md) 与 [`../docs/契约.md`](../docs/契约.md)。

## `salvage.py` — 从手动 OBS 录像抢救一场

忘了在控制台点「开始录制」、直接用 OBS 录了整段时，只要 mod 还在写账本，就能把录像还原成标准场次并生成片段：

```bash
python tools/salvage.py --video "<视频保存目录>/raw/2026-12-16 22-55-07.mkv" \
  --video-start "2026-12-16 22:55:07.916" --map cellularAutomaton
```

- `--video-start` 是 OBS 日志里 `Recording Start` 那一行的本机时间（省略时用文件时间估算，可能有零点几秒误差）。
- 默认移动 raw 文件（保留原片加 `--copy`）、生成场次目录并自动跑 `cut.py analyze`；`--no-analyze` 只生成目录。
- 默认目录：输出 `<软件目录>/videos`、账本自动探测 `<Celeste>/ClearCut`；可用 `--out-root` / `--ledger` 或环境变量 `CELESTECUT_OUT` / `CELESTECUT_LEDGER` 覆盖。

## `make_launcher.py` — 重新生成 `启动控制台.bat`

修改了启动脚本模板后可运行 `python tools/make_launcher.py`，会在仓库根目录重新写出 `启动控制台.bat`（Windows CRLF）。

## 测试

```bash
python tools/tests/test_cut.py
# 或：python -m unittest discover -s tools/tests -v
```

- 逻辑/CLI 用例不依赖真实视频（没有 master 时用最后事件时间回退时长）。
- 检测到 ffmpeg 时会自动跑端到端用例（lavfi 合成带音频的 master，验证切片/拼接/成片时长、fade、多场次合并、partial 等）。
- 后端测试：`cd app/backend && cargo test`；前端类型检查：`cd app/frontend && npm run check`；界面端到端：`python tests/e2e_console.py`（需要本机 OBS，或加 `--skip-obs` 用已有录像/账本跑）。
