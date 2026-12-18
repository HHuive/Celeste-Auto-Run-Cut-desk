# Celeste Auto Run Cut desk · 蔚蓝跑图自动剪辑台

**玩《蔚蓝》（Celeste）时自动记账 + 自动录像 + 自动切片：每通过一个房间就剪出一条干净的过关片段，死亡重试全部自动剪掉；整张图打完，按合理顺序一键生成成片。**

[中文说明](#中文说明) · [English](#english) · [图文介绍（带流程图）](docs/蔚蓝跑图自动剪辑台-软件介绍.html)

仓库地址：<https://github.com/HHuive/Celeste-Auto-Run-Cut-desk>

> 旧名/内部代号 `ClearCut` 仍保留在目录、账本路径、程序名和环境变量里，用来兼容已有的录像与配置；界面和文档显示名统一为 **Celeste Auto Run Cut desk（蔚蓝跑图自动剪辑台）**。

---

## 中文说明

### 直接下载安装（普通玩家，推荐）

不懂代码、不想装 Rust / Node / Python 也能用：到 [GitHub Releases](https://github.com/HHuive/Celeste-Auto-Run-Cut-desk/releases/latest) 下载 **`CelesteAutoRunCutDesk-Setup-3.5.0.exe`**（约 40 MB，单文件已内置本地后台、网页控制台、剪辑脚本、ffmpeg、Python 运行时和 mod zip）。

1. 双击安装包，确认安装目录（默认 `%LOCALAPPDATA%\Programs\CelesteAutoRunCutDesk`，不需要管理员权限），点 **开始安装**。
2. 勾选 **「同时把 mod 安装到 Celeste \ Mods \ ClearCut」**（默认勾选），确认 Celeste 安装目录：
   - 安装器会自动探测常见 Steam 位置；探测不到就点「浏览…」选含 `Celeste.exe` 的文件夹；
   - 暂时找不到也可以继续装，之后把 `<安装目录>\mod\ClearCut.zip` 解压到 `Celeste\Mods\ClearCut` 即可（zip 内部就是 `everest.yaml` 与 `bin\ClearCut.dll`）。
3. 安装只需几秒；完成后桌面 / 开始菜单会出现 **Celeste Auto Run Cut desk** 快捷方式。
4. 双击快捷方式（`CelesteAutoRunCutDesk.exe`）：自动拉起 OBS（如果没开）、启动本地后台、打开浏览器控制台 `http://127.0.0.1:8765`；小窗口里可「打开控制台网页 / 打开视频目录 / 停止后台并退出」。
5. 前提：电脑上已装 **Celeste + Everest** 和 **OBS Studio**，并在 OBS 里开启 WebSocket 服务（OBS 菜单 **工具 → WebSocket 服务器设置** → 勾选启用，默认端口 4455）。安装器若检测到本机 OBS 的 WebSocket 配置，会自动把密码/端口写进 `<安装目录>\app\backend\obs.json`；没检测到就在那里手动填，或让 OBS 不开密码。
6. 装完回到游戏正常玩即可：进图自动开录 → 过房自动出片段 → 回大厅自动停录 → 页面里调顺序 / 生成成片。

> 也可以只下载 Release 里的独立启动器 `CelesteAutoRunCutDesk.exe`（约 25 KB）去替换已有安装目录里的同名文件。


### 一句话看懂它有什么用

你只管正常玩《蔚蓝》，**剪辑的事交给它**：它会知道你在哪一局、哪一次尝试真正过了房间，自动把死亡、等待、走错的画面剪掉，只留下每次成功过关的干净片段，并且按一张图「实际是怎么被探索出来的」顺序拼成成片。

它主要针对 **Celeste + Everest 的 mod 地图**（比如草莓酱 Strawberry Jam、各种 Custom Map），也支持原版章节。适合做通关/跑图视频的玩家和 UP 主。

### 它帮你解决哪些痛点

| 平时录制/剪辑的烦恼 | 这个软件怎么做 |
|---|---|
| 一局死几十次，手动找「真正过关那次」很累 | 自动剔除失败尝试；每个房间只保留成功通过的那条片段 |
| 踩了检查点后死掉，前一段进度白录了 | **检查点拼接**：保留「进房/重生 → 踩到检查点」推进段 + 「从检查点重生 → 过关」成功段，硬切拼成一条 |
| 同一房间反复路过（04→04b→04→05），分不清哪段是哪段 | 每次成功通过各算一段；地图卡片显示段号，顺序条每格有去向 |
| 走错、掉头、反复横跳混进成片 | 智能顺序：按「首次发现的房间 + 最短过渡路」重排，剪掉多余往返，保留真实折返 |
| 地图有传送房、侧房（金草莓房/隐藏房），画面容易漏 | 跨房传送离开也算通过；传送侧房会各自产出片段 |
| 录完一张图，想补一颗草莓/补一个房间 | 新录的场次默认「未并入」不动旧成片；点「合并到项目」按房间替换，可撤销 |
| 电脑断电/崩溃，几小时进度没了 | 录制中实时写账本、每过一房立即存片段；重启自动恢复中断录像/即时片段 |
| 不想上传、不想开账号 | 全部在本机 `127.0.0.1` 运行，不上传任何数据 |

### 它长什么样、怎么工作

它不是修改游戏的外挂，而是一个「观察员 + 剪辑助理」：

```text
《蔚蓝》+ Celeste Auto Run Cut desk mod
        │  只记账，不改游戏：进图/进房/尝试/死亡/踩检查点/通过房间/传送/读档/金草莓重开/吃心…
        ▼
<Celeste 安装目录>/ClearCut/events/events_*.jsonl   ← 游戏事件账本
<Celeste 安装目录>/ClearCut/maps/<地图>.json        ← 房间坐标与出生点
        │
        ▼
本地控制台（Rust 后端，127.0.0.1:8765）
        │  控制 OBS 开始/停止录像 · 实时接收事件 · 每过一房触发即时切片 · 停录后完整分析
        ├──► OBS Studio ──► <软件目录>/videos/raw/*.mkv（原始录像）
        ▼
tools/cut.py + ffmpeg
        │  按账本把录像剪成干净片段、拼检查点、导出整图成片
        ▼
<软件目录>/videos/<地图>/<场次>/
        ├─ master.mkv      整场原始录像
        ├─ events.jsonl    该场次账本
        ├─ cutlist.json    保留/丢弃区间、片段列表
        ├─ clips/*.mp4     每个房间的干净片段
        └─ film.mp4        整张图的成片
        │
        ▼
浏览器控制台（http://127.0.0.1:8765）
        地图进度线 / 房间卡片 / 片段预览 / 底部渲染顺序条 / 导出成片
```

### 主要功能

- **实时每房切片**：录制中每通过一个房间，约 1~2 秒后该房片段就出现在 `clips/`，不用等整场打完。
- **死亡自动剪掉 + 检查点拼接**：同一检查点死多少次都只保留第一次到达的那段推进；成功后自动接上。
- **吃心/通关收尾**：最后一个房间（吃心房）单独标「吃心」，片段保留到回大厅。
- **草莓处理**：拿到草莓后过关会标记在片段上；拿到草莓后死掉会生成一条不进正片的「草莓·失败」附加片段，提醒你值得补录。
- **跨房传送 / 侧房**：传送离开算源房一次成功通过，侧房各自出片段，不会漏画面。
- **SL 读档与金草莓**：支持 SpeedrunTool 读档、暂停菜单「重开区域」、金草莓死亡重开；不会因此停录或新开场次，只重置当前房当前到访进度。
- **地图连续进度线**：按真实房间坐标显示地图卡片、段号徽章、检查点/未踩出生点；悬停/选中与顺序条联动。
- **渲染顺序条**：可拖动排序、删除、从候选拖回；默认智能顺序，也可重置为智能顺序。
- **一键生成成片**：按当前顺序拼接片段导出 `film.mp4`，可选淡入淡出、重试处多留缓冲。
- **补录隔离与合并**：通关后再录的场次默认不影响现有项目；手动合并按房间/出口替换，可撤销。
- **断电/崩溃恢复**：启动自动扫描未完成场次与孤儿 raw 录像，尝试重封装修复；修不好也尽量保住即时片段。
- **本地、隐私**：只监听 `127.0.0.1`，不上传；仓库不包含任何录像、游戏文件或密钥。

### 你需要准备什么

| 需要 | 用途 | 备注 |
|---|---|---|
| Windows 10/11 | 运行环境 | 目前以 Windows 为主 |
| Celeste + Everest（mod 加载器） | 游戏本体 + 加载本 mod | 能正常进带 mod 的地图即可 |
| OBS Studio（30+，自带 WebSocket 服务） | 录像 | 需开启 WebSocket 服务器 |
| Python 3.10+ | 运行 `tools/cut.py` | 推荐 3.13；`python` 在命令行可用 |
| .NET 8 SDK | 只有**自己编译 mod** 才需要 | 编译一次后不用再装 |
| Rust 工具链 | 只有**自己编译后端**才需要 | `cargo build --release` |
| Node.js 18+ | 只有**自己编译网页前端**才需要 | `npm install && npm run build` |
| ffmpeg | 切片/转码/拼接 | 仓库不包含，需自行下载（步骤见下） |

> 如果你只是在改了源码后重新用：只重新编译你改的那一部分即可（改 mod 只跑第 2 步，改剪辑脚本只需第 3 步的 ffmpeg，改网页只跑第 4 步）。

### 方式二：从源码构建运行（开发者 / 想自己编译）

> 普通玩家用上面的安装包就行；下面是给开发者、或想自己改代码后重新打包的步骤。

#### 第 1 步：下载代码

```bash
git clone https://github.com/HHuive/Celeste-Auto-Run-Cut-desk.git
cd Celeste-Auto-Run-Cut-desk
```

也可以在 GitHub 页面点 **Code → Download ZIP**，解压到任意目录（例如 `D:\Tools\Celeste-Auto-Run-Cut-desk`）。建议路径用英文、不要放在桌面/系统盘受保护目录。

#### 第 2 步：编译并安装游戏内 mod

先把 Celeste 关掉，然后在仓库根目录运行（把路径换成你的 Celeste 安装目录）：

```bash
dotnet build mod/ClearCut/ClearCut.csproj -p:CelesteDir="C:\Program Files (x86)\Steam\steamapps\common\Celeste"
```

- 编译成功会自动把 `everest.yaml` 和 `bin/ClearCut.dll` 复制到 `<Celeste>\Mods\ClearCut\`，报错为 0 就装好了。
- 如果 Celeste 不在默认位置，也可以设置环境变量 `CELESTE_DIR` 后再运行 `dotnet build mod/ClearCut/ClearCut.csproj`。
- 不想自动部署可加 `-p:DeployToMods=false`，然后手动把 `mod/ClearCut/everest.yaml` 与 `mod/ClearCut/bin/Debug/net8.0/` 下的文件放进 `<Celeste>\Mods\ClearCut\`（保持 `everest.yaml` 里 `DLL: bin/ClearCut.dll` 的相对位置）。

#### 第 3 步：准备 ffmpeg

仓库不附带 ffmpeg，需要你下载一个 Windows 版（推荐 [gyan.dev](https://www.gyan.dev/ffmpeg/builds/) 的 `ffmpeg-release-essentials.zip` 或 `ffmpeg-git-full`）：

1. 解压后找到 `bin\ffmpeg.exe`；
2. 在仓库里新建目录 `tools\ffmpeg\bin\`，把 `ffmpeg.exe` 放进去：

```text
Celeste-Auto-Run-Cut-desk/
└─ tools/
   └─ ffmpeg/
      └─ bin/
         └─ ffmpeg.exe
```

（`ffprobe.exe` 可选，放在同一目录即可；没有也能工作，会自动回退解析 `ffmpeg -i`。）

验证一下：`tools\ffmpeg\bin\ffmpeg.exe -version` 能输出版本号就 OK。

#### 第 4 步：编译本地后台和网页控制台

只做一次即可（首次需要联网下载依赖）：

```bash
cd app/backend
cargo build --release

cd ../frontend
npm install
npm run build
```

完成后应该能看到：

- `app\backend\target\release\clearcut-console.exe`
- `app\frontend\dist\`（网页控制台构建产物）

#### 第 5 步：设置 OBS

1. 打开 OBS，新建或选择一个配置（名字随意，例如 `ClearCut`）。
2. **设置 → 输出**：
   - 录像格式选 **MKV**（抗断电最友好）；
   - 录像路径设为 **`<本软件目录>\videos\raw`**（绝对路径，例如 `D:\Tools\Celeste-Auto-Run-Cut-desk\videos\raw`；目录不存在就新建一下）；
   - 编码器推荐 NVENC H.264 或 x264，帧率 60，音频 AAC。
3. **设置 → 直播**（老版本在「设置 → 推流」）不需要填；在顶部菜单 **工具 → WebSocket 服务器设置** 里勾选「启用 WebSocket 服务器」，端口默认 `4455`，可以留空密码或设置一个密码（记下来）。
4. 在场景里添加一个来源，采集 Celeste 游戏画面（「游戏采集」或「窗口采集 → Celeste」），音量正常即可。
5. 回到本软件的 `app\backend\` 目录，把 `obs.json.example` 复制改名成 `obs.json`，然后编辑：

```json
{
  "password": "你在 OBS 里设的 WebSocket 密码",
  "port": 4455,
  "scene": "你的 OBS 场景名（可留空，留空就不自动切场景）"
}
```

`obs.json` 已被 `.gitignore` 忽略，不会被上传；也可以用环境变量 `CELESTECUT_OBS_WS` / `CELESTECUT_OBS_PASSWORD` / `CELESTECUT_OBS_SCENE` 覆盖。

#### 第 6 步：第一次启动

1. 先正常启动一次 Celeste，进入主菜单即可——让 mod 生成账本目录 `<Celeste>\ClearCut\`，同时在游戏里确认 mod 列表里能看到 **Celeste Auto Run Cut desk** 且已启用。
2. 双击软件根目录的 **`启动控制台.bat`**。它会自动拉起 OBS（如果没开）、启动本地后台，并打开浏览器 `http://127.0.0.1:8765`。
3. 点页面右上角 **设置（齿轮）**，确认两个目录：
   - **视频保存目录**：默认是 `<软件目录>\videos`（和 OBS 的 `<软件目录>\videos\raw` 对应）；
   - **游戏账本目录**：默认自动探测 Celeste 目录下的 `ClearCut`；探测不到可以手动选；
   - 点保存（录制中不能改）。
4. 点击页面顶部 **开始录制**，状态变成「就绪」。

#### 第 7 步：录一场并出成片

1. 回到游戏，进入一张地图（非大厅）。顶部状态会自动变成「录制中」，OBS 开始录像，网页上立刻出现整张地图的房间卡片。
2. 正常玩：可以死、重试、拿草莓、传送、SL 读档。每通过一个房间，约 1~2 秒后网页上就会出现该房间的干净片段；地图进度线也会跟着延伸。
3. 打完回到大厅或选关画面（会自动停录），或手动点 **停止录制**。停录后会自动做一次完整分析（场次行短暂显示「分析中…」）。
4. 在网页里：
   - 点地图卡片可预览该房间片段；
   - 底部**渲染顺序条**可拖动排序、点 ×移出、从右侧候选拖回；
   - 觉得顺序乱了可点「重置为智能顺序」；
   - 点 **生成成片**，完成后得到 `<视频保存目录>\<地图>\<场次>\film.mp4`。
5. 示例输出结构：

```text
videos/
├─ raw/                                  OBS 正在录制的原始 mkv
└─ StrawberryJam2021-5-Grandmaster-tofu__m0/
   └─ 20261217-203137/
      ├─ master.mkv                      整场录像
      ├─ events.jsonl / session.json
      ├─ cutlist.json                    片段/顺序/丢弃区间
      ├─ clips/                          每房干净片段 mp4
      └─ film.mp4                        成片
```

#### 常用操作

- **补草莓 / 补一个房间**：打完一张图后，再进图只补那一个房（顺便停录）。新场次默认标为「未并入」，不会改旧成片；在左侧「录制场次」里点 **合并到项目**，同位置的片段会被替换，旧片段留作候选；点 **撤销合并** 可还原。
- **自定义顺序**：拖动顺序条后就是自定义顺序，之后导出严格按你的列表；点「重置为智能顺序」可恢复智能排序。
- **断电/崩溃后**：重新启动控制台，会自动扫描未完成场次与 raw 录像并尝试恢复；也可手动点场次列表里的 **恢复中断录像**。
- **忘了点开始录制**：如果整段都用 OBS 手动录了，可用抢救工具把录像和账本还原成场次（录像开始时间可在 OBS 日志的 `Recording Start` 行找到）：

```bash
python tools/salvage.py --video "D:\Tools\Celeste-Auto-Run-Cut-desk\videos\raw\你的录像.mkv" \
  --video-start "2026-12-16 22:55:07.916" --map cellularAutomaton
```

### 常见问题

**Q：网页打不开 / 一直白屏？**
先确认 `app\frontend\dist\` 和 `app\backend\target\release\clearcut-console.exe` 都存在（第 4 步编译成功）；看 `videos\_logs\backend.log` 里的报错；8765 端口被占用的话可以在命令行用 `clearcut-console.exe --port 其他端口` 启动（但 `启动控制台.bat` 固定是 8765）。

**Q：提示 OBS 未连接 / 异常？**
检查 OBS 是否打开、「工具 → WebSocket 服务器设置」是否启用、端口和密码是否与 `app\backend\obs.json` 一致。改完等 2 秒会自动重连。

**Q：一直不切片 / 报找不到 ffmpeg？**
确认 `tools\ffmpeg\bin\ffmpeg.exe` 存在；也可设环境变量 `FFMPEG` 指向 ffmpeg.exe。停录后完整分析失败时，场次行会显示失败原因并可点「重试分析」。

**Q：游戏里看不到 mod / 没有生成账本？**
确认 Celeste 装了 Everest，`<Celeste>\Mods\ClearCut\everest.yaml` 和 `bin\ClearCut.dll` 都在；启动游戏的日志里应出现 `[ClearCut] Celeste Auto Run Cut desk ... loaded`。第一次启动时如果没有账本目录，在网页设置里手动指到 Celeste 目录下的 `ClearCut` 即可。

**Q：录完没有自动生成场次？**
OBS 的设置 → 输出 → 录像路径必须是 `<软件目录>\videos\raw`（和你网页里设置「视频保存目录」对应），格式必须是 MKV。

**Q：为什么文件夹、程序名里还有 ClearCut？**
软件已改名为 **Celeste Auto Run Cut desk（蔚蓝跑图自动剪辑台）**，但为了保证你已有的录像、场次、模组和设置不用迁移，内部标识仍沿用旧代号 `ClearCut`：`mod/ClearCut/`、`ClearCut.dll`、账本目录 `<Celeste>\ClearCut\`、`clearcut-console.exe`、环境变量 `CELESTECUT_*`。这是正常的，不是旧版。

**Q：吃草莓后死亡会保留吗？**
拿到草莓后死掉不会进正片，只会多一条「草莓·失败」附加片段提示你补录；拿着草莓过关才会标在成片片段上。

**Q：磁盘空间有要求吗？**
开始录制要求剩余空间 ≥4 GiB；录制中每 5 秒检查一次，低于 2 GiB 会自动停录并写明原因。长时间一张图建议分时段停录再继续，片段会自动累积/合并。

**Q：可以录联机/多人的画面吗？**
mod 只记录本地玩家（`Player.Die` 本地实例）的事件；多人同图时其他玩家死亡不会影响你的片段判断。

**Q：会修改游戏或上传数据吗？**
mod 是纯观察者：只写本地账本和地图坐标，不改游戏逻辑；控制台只监听 `127.0.0.1`，不联网上传。仓库不含任何游戏素材、录像文件或 OBS 密码。

### 仓库里有什么

```text
Celeste-Auto-Run-Cut-desk/
├─ mod/ClearCut/                游戏内 Everest mod（只记账 + 导出地图坐标，不改游戏）
├─ app/backend/                 Rust 本地后台（HTTP/WebSocket、OBS 调度、分析、合并、设置）
├─ app/frontend/                Svelte 5 + Vite 网页控制台
├─ app/plugins/hello-world/     前端插件示例
├─ tools/cut.py                 离线切片/拼接/导出成片（Python 标准库 + ffmpeg）
├─ tools/salvage.py             从手动 OBS 录像抢救场次
├─ tools/make_launcher.py       重新生成启动脚本
├─ tools/tests/test_cut.py      cut.py 自动测试
├─ docs/                        软件介绍（图文 + Markdown）与接口契约
├─ tests/e2e_console.py         端到端测试脚本（需要 OBS，可 --skip-obs）
├─ 启动控制台.bat               Windows 一键启动
├─ README.md / CHANGELOG.md / LICENSE
└─ .gitignore                   忽略录像、构建产物、obs.json、token 等本机内容
```

### 自己打包安装包 / 启动器

仓库自带打包脚本（需要 MinGW-w64 `gcc` 在 PATH 中；并先备好 `tools/ffmpeg/bin/ffmpeg.exe`）：

```bash
python packaging/build.py
```

产物在 `dist/`：`CelesteAutoRunCutDesk.exe`（独立启动器）和 `CelesteAutoRunCutDesk-Setup-3.5.0.exe`（单文件安装包，约 40 MB）。脚本会自动编译后台、前端与 mod，下载 Python 嵌入式运行时，把全部必要组件与 `mod/ClearCut.zip` 打进安装包。开发接口契约与更多说明见 [`packaging/README.md`](packaging/README.md)。

### 更多文档与开发

- 图文版介绍（含判定流程图，推荐先看）：[`docs/蔚蓝跑图自动剪辑台-软件介绍.html`](docs/蔚蓝跑图自动剪辑台-软件介绍.html)
- 文字版规则说明：[`docs/软件介绍-功能与片段选择逻辑.md`](docs/软件介绍-功能与片段选择逻辑.md)
- 开发接口契约：[`docs/契约.md`](docs/契约.md)、[`docs/v3-接口契约.md`](docs/v3-接口契约.md)

测试命令：

```bash
python tools/tests/test_cut.py          # cut.py 逻辑 + 剪辑测试（有 ffmpeg 时含视频端到端）
cd app/backend && cargo test           # 后端测试
cd app/frontend && npm run check       # 前端类型检查
```

本机 Agent API（可选，给 AI 助手/脚本用）：`http://127.0.0.1:8765/api/agent/{tools,state,call}`，需要请求头 `X-CC-Token`，token 在首次启动后自动生成于 `app/backend/token.txt`（已被 gitignore）。界面按钮调用的是不需要 token 的 `/api/call`。

### 许可证与声明

[MIT](LICENSE) © 2026 Celeste Auto Run Cut desk contributors。本项目与 Celeste / Maddy Makes Games / Everest 官方无关联；使用需自备正版《蔚蓝》。

---

## English

**Celeste Auto Run Cut desk** (Chinese: **蔚蓝跑图自动剪辑台**) is a local recording console and automatic replay cutter for Celeste (with Everest mods, especially custom/modded maps). You play normally; it records with OBS, watches what actually happens in game through a small Everest mod, cuts a clean clip every time you clear a room (deaths and retries removed, checkpoint progress spliced back in), and finally exports a full-map film in a sensible order.

> The legacy name / internal id **ClearCut** is still used for folders, the mod DLL, the ledger directory, the console executable and environment variables to keep old recordings and configs working. The product name shown in the UI and docs is **Celeste Auto Run Cut desk**.

### Download & install (recommended for players)

No Rust / Node / Python toolchain needed: download **`CelesteAutoRunCutDesk-Setup-3.5.0.exe`** from [GitHub Releases](https://github.com/HHuive/Celeste-Auto-Run-Cut-desk/releases/latest) (~40 MB single EXE; bundles the local backend, web console, cutter script, ffmpeg, an embedded Python runtime and the mod zip).

1. Run the installer (default install dir `%LOCALAPPDATA%\Programs\CelesteAutoRunCutDesk`; no admin rights required) and click Install.
2. Keep **"Install mod into Celeste \ Mods \ ClearCut"** checked and confirm the Celeste folder (auto-detected; browse to the folder containing `Celeste.exe` if needed). If Celeste is not found you can still install and later extract `<install dir>\mod\ClearCut.zip` into `Celeste\Mods\ClearCut`.
3. Desktop / Start Menu shortcuts are created as **Celeste Auto Run Cut desk**.
4. Run `CelesteAutoRunCutDesk.exe`: it starts OBS if needed, launches the local backend, opens the web console at `http://127.0.0.1:8765`, and keeps a small window (Open console page / Open videos folder / Stop backend & exit).
5. Prerequisites: Celeste + Everest and OBS Studio with the WebSocket server enabled (**Tools → WebSocket Server Settings → Enable**, default port 4455). The installer reads your local OBS WebSocket password/port into `app\backend\obs.json` when available; otherwise edit that file or leave OBS without a password.
6. Play normally: recording starts when you enter a map, clips appear as you clear rooms, analysis runs when you return to the lobby, then reorder and export the film in the browser.

> The standalone launcher `CelesteAutoRunCutDesk.exe` (~25 KB) is also attached to the Release if you only want to update the launcher.

### What it does for you

| Pain point | What the tool does |
|---|---|
| Dying dozens of times and hunting for the "real" clear by hand | Drops failed attempts automatically; each cleared room yields one clean clip |
| Reaching a checkpoint then dying and losing all progress footage | **Checkpoint splicing**: keeps "entry/respawn → new checkpoint" + "respawn → clear" as one hard-cut clip |
| Visiting rooms repeatedly (04 → 04b → 04 → 05) and losing track | Every successful pass gets its own clip; map cards show segment numbers and order-strip entries show destinations |
| Wrong routes and retry loops polluting the film | Smart order: discovers rooms in first-visit order, routes via shortest room-to-room paths, prunes fake backtracking while keeping real detours |
| Teleport rooms / side rooms being missed | Leaving via a room teleport counts as clearing the source room; side rooms each get their own clip |
| Re-recording a map just to grab a strawberry or fix a room | New sessions stay isolated by default; click "merge into project" to replace matching rooms/positions, with undo |
| Power loss / crash during a long run | Real-time ledger, clips saved as each room is cleared; auto-recovery for interrupted sessions and orphan raw recordings |

### How it works

- **Mod (`mod/ClearCut`)**: a pure observer Everest mod. It writes a timestamped ledger (`event.jsonl`) and map layout (`maps/<map>.json`) to `<Celeste>/ClearCut/`. It never changes gameplay.
- **OBS Studio**: records the raw video (`videos/raw/*.mkv`, MKV recommended for crash safety).
- **Local console backend (`app/backend`, Rust)**: serves `127.0.0.1:8765`, drives OBS via WebSocket, watches ledger events, triggers live clips as rooms are cleared, runs full analysis when recording stops, handles recovery, merging and export.
- **Cutter (`tools/cut.py` + ffmpeg)**: decides which footage to keep, splices checkpoint pieces, encodes MP4 clips and exports `film.mp4`.
- **Web UI (`app/frontend`, Svelte 5)**: map-coordinate progress view, room cards, clip preview, draggable render-order strip and export button.

Everything runs locally on `127.0.0.1`; nothing is uploaded and the repository contains no game assets, recordings or credentials.

### Requirements

- Windows 10/11
- Celeste + Everest
- OBS Studio 30+ with the built-in WebSocket server enabled
- Python 3.10+ (recommended 3.13; standard library only for `tools/cut.py`)
- .NET 8 SDK (only to build the mod)
- Rust toolchain (only to build the local backend)
- Node.js 18+ (only to build the web UI)
- ffmpeg (not included; put `ffmpeg.exe` in `tools/ffmpeg/bin/ffmpeg.exe`; `ffprobe.exe` optional)

### Option B: Build from source (developers)

> Regular players should use the installer above; the steps below are for developers or rebuilding from source.

#### 1) Clone

```bash
git clone https://github.com/HHuive/Celeste-Auto-Run-Cut-desk.git
cd Celeste-Auto-Run-Cut-desk
```

(You can also use **Code → Download ZIP** and extract it to e.g. `D:\Tools\Celeste-Auto-Run-Cut-desk`.)

#### 2) Build and install the game mod

Close Celeste, then from the repository root:

```bash
dotnet build mod/ClearCut/ClearCut.csproj -p:CelesteDir="C:\Program Files (x86)\Steam\steamapps\common\Celeste"
```

On success it copies `everest.yaml` and `bin/ClearCut.dll` to `<Celeste>\Mods\ClearCut\` automatically. Use `-p:DeployToMods=false` to skip deployment, or set `CELESTE_DIR` instead of `-p:CelesteDir`.

#### 3) Get ffmpeg

Download a Windows build (e.g. [gyan.dev](https://www.gyan.dev/ffmpeg/builds/)), then copy `bin\ffmpeg.exe` to:

```text
Celeste-Auto-Run-Cut-desk/tools/ffmpeg/bin/ffmpeg.exe
```

`ffprobe.exe` is optional (put it next to ffmpeg if you have it). Check with `tools\ffmpeg\bin\ffmpeg.exe -version`.

#### 4) Build backend and web UI (one time)

```bash
cd app/backend
cargo build --release

cd ../frontend
npm install
npm run build
```

Expected outputs: `app\backend\target\release\clearcut-console.exe` and `app\frontend\dist\`.

#### 5) Configure OBS

1. Create/select an OBS profile (any name, e.g. `ClearCut`).
2. **Settings → Output**: recording format **MKV**; recording path **`<repo>\videos\raw`** (absolute path, create the folder if needed); encoder H.264 NVENC/x264 at 60 fps, AAC audio.
3. Enable the WebSocket server: **Tools → WebSocket Server Settings → Enable WebSocket server**, port `4455`, set a password (remember it).
4. Add a Game Capture / Window Capture source showing Celeste.
5. Copy `app\backend\obs.json.example` to `app\backend\obs.json` and fill in:

```json
{
  "password": "your OBS WebSocket password",
  "port": 4455,
  "scene": "your OBS scene name (or empty to disable auto scene switching)"
}
```

`obs.json` is git-ignored. Environment overrides: `CELESTECUT_OBS_WS`, `CELESTECUT_OBS_PASSWORD`, `CELESTECUT_OBS_SCENE`.

#### 6) First launch

1. Start Celeste once so the mod creates `<Celeste>\ClearCut\` and appears in the mod list as **Celeste Auto Run Cut desk**.
2. Double-click **`启动控制台.bat`** in the repo root. It starts OBS if needed, launches the backend and opens `http://127.0.0.1:8765`.
3. Open **Settings (gear)** in the web UI and confirm:
   - **Video output directory**: default `<repo>\videos` (must match OBS's `<repo>\videos\raw`);
   - **Game ledger directory**: auto-detected `<Celeste>\ClearCut` (change manually if needed).
4. Click **Start recording** at the top; the state becomes "armed/ready" (就绪).

#### 7) Record and export

1. Enter a map in game (not the lobby). Recording starts automatically, OBS begins recording, and the map cards appear in the browser.
2. Play normally: die, retry, grab strawberries, use teleports, SL load states, etc. About 1–2 seconds after clearing a room, its clean clip appears; the progress line extends.
3. Return to the lobby / overworld (auto-stops) or press **Stop recording**. A full analysis runs (the session briefly shows "analyzing…").
4. In the UI: click map cards to preview clips; drag the bottom **render-order strip** to reorder, remove with ×, drag candidates back from the room panel, or reset to smart order; click **Export film** to produce `<video dir>\<map>\<session>\film.mp4`.
5. Output layout:

```text
videos/
├─ raw/                                  OBS's live recording
└─ <map>__m<mode>/<session_id>/
   ├─ master.mkv  events.jsonl  session.json
   ├─ cutlist.json                      kept/dropped intervals and clip list
   ├─ clips/*.mp4                       per-room clean clips
   └─ film.mp4                          full-map film
```

#### Common operations

- **Re-record a room / grab a missed strawberry**: record a new session for that map. After a full clear exists, new sessions are marked "not merged" and do not touch the existing project; click **Merge into project** in the session list (matched by room/exit, original order preserved), and **Undo merge** if needed.
- **Crash / power loss**: restart the console; it scans unfinished sessions and orphan `raw/*.mkv` files and tries to recover. You can also click **Recover interrupted recording**.
- **Forgot to press Start recording**: if you recorded manually in OBS, salvage it from the ledger:

```bash
python tools/salvage.py --video "D:\Tools\Celeste-Auto-Run-Cut-desk\videos\raw\your-record.mkv" \
  --video-start "2026-12-16 22:55:07.916" --map cellularAutomaton
```

### FAQ

**Web UI is blank / won't open.** Make sure step 4 produced `app\frontend\dist\` and `app\backend\target\release\clearcut-console.exe`; check `videos\_logs\backend.log`; if port 8765 is busy, run `clearcut-console.exe --port 8766`.

**OBS shows disconnected / error.** Verify OBS is running, the WebSocket server is enabled, and port/password in `app\backend\obs.json` match. It retries every 2 seconds.

**No clips / ffmpeg missing.** Put `ffmpeg.exe` at `tools\ffmpeg\bin\ffmpeg.exe` (or set `FFMPEG`). Failed analyses show the reason in the session row and can be retried there.

**Mod not visible / no ledger.** Make sure Everest is installed and `<Celeste>\Mods\ClearCut\{everest.yaml,bin\ClearCut.dll}` exist; the game log should contain `[ClearCut] Celeste Auto Run Cut desk ... loaded`.

**Recordings are not picked up.** OBS's recording directory must be `<repo>\videos\raw` and format must be MKV.

**Why do folders/programs still say ClearCut?** The product was renamed to Celeste Auto Run Cut desk, but internal ids stay `ClearCut` to keep existing recordings/settings compatible: `mod/ClearCut/`, `ClearCut.dll`, `<Celeste>\ClearCut\`, `clearcut-console.exe`, `CELESTECUT_*` env vars, and the log prefix `[ClearCut]`.

**Does it modify the game or upload anything?** No. The mod only writes local ledger/map files; the console listens on `127.0.0.1` only.

### Repository layout & docs

- `mod/ClearCut/` — Everest mod (observer ledger + map exporter)
- `app/backend/` — Rust local backend (HTTP/WebSocket, OBS control, analysis, merge, settings)
- `app/frontend/` — Svelte 5 + Vite web console
- `app/plugins/hello-world/` — example frontend plugin
- `tools/` — `cut.py`, `salvage.py`, `make_launcher.py`, tests
- `packaging/` — native C launcher/installer sources + `build.py` (one-command release builder)
- `docs/` — illustrated guide + Markdown rules + interface contracts (Chinese)
  - [`docs/蔚蓝跑图自动剪辑台-软件介绍.html`](docs/蔚蓝跑图自动剪辑台-软件介绍.html) — illustrated guide with flowcharts (recommended)
  - [`docs/软件介绍-功能与片段选择逻辑.md`](docs/软件介绍-功能与片段选择逻辑.md) — rules for clip selection
  - [`docs/契约.md`](docs/契约.md), [`docs/v3-接口契约.md`](docs/v3-接口契约.md) — interface contracts
- `tests/e2e_console.py` — end-to-end test script (needs OBS; `--skip-obs` supported)

Build the release EXE / installer yourself (needs MinGW-w64 `gcc` and `tools/ffmpeg/bin/ffmpeg.exe`):

```bash
python packaging/build.py
# -> dist/CelesteAutoRunCutDesk.exe, dist/CelesteAutoRunCutDesk-Setup-3.5.0.exe
```

Tests:

```bash
python tools/tests/test_cut.py       # cut.py logic + clip tests (video e2e when ffmpeg is available)
cd app/backend && cargo test         # backend tests
cd app/frontend && npm run check     # frontend type check
```

Optional local Agent API: `http://127.0.0.1:8765/api/agent/{tools,state,call}` with header `X-CC-Token`; the token is generated at `app/backend/token.txt` on first run (git-ignored).

### License & disclaimer

[MIT](LICENSE) © 2026 Celeste Auto Run Cut desk contributors. Not affiliated with Celeste, Maddy Makes Games or Everest. You need your own copy of Celeste.
