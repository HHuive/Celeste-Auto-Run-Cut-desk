use std::fs;
use std::path::{Path, PathBuf};

use rand::Rng;
use serde::{Deserialize, Serialize};

/// 运行期配置（环境变量 / CLI / 文件）。
#[derive(Clone, Debug)]
pub struct Config {
    /// 项目/软件根（Celeste/；兼容旧名，等同 software_root）
    pub project_root: PathBuf,
    /// 软件根（Celeste/，启动控制台.bat 所在处）
    pub software_root: PathBuf,
    /// 输出根初始生效值（<out_root>/<map_key>/<session_id>/）
    pub out_root: PathBuf,
    /// 游戏账本根初始生效值（.../ClearCut/）
    pub ledger_root: PathBuf,
    /// 输出根默认值（<software_root>/videos）
    pub out_root_default: PathBuf,
    /// 账本根默认探测值
    pub ledger_root_default: PathBuf,
    /// OBS WebSocket 地址
    pub obs_ws: String,
    /// OBS WebSocket 密码（空则无鉴权）
    pub obs_password: String,
    /// 开录前自动切到的 OBS 场景名（空 = 不切换）
    pub obs_scene: Option<String>,
    pub port: u16,
    /// Agent token（X-CC-Token）
    pub token: String,
    pub python: String,
    pub cut_py: PathBuf,
    pub plugins_root: PathBuf,
    pub frontend_dist: PathBuf,
}

#[derive(Debug, Default)]
pub struct Cli {
    pub port: Option<u16>,
    pub show_help: bool,
}

pub fn parse_cli(args: &[String]) -> Result<Cli, String> {
    let mut cli = Cli::default();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--port" || a == "-p" {
            let v = args.get(i + 1).ok_or_else(|| "--port 需要一个端口号".to_string())?;
            cli.port = Some(v.parse::<u16>().map_err(|_| format!("无效端口: {v}"))?);
            i += 2;
        } else if let Some(v) = a.strip_prefix("--port=") {
            cli.port = Some(v.parse::<u16>().map_err(|_| format!("无效端口: {v}"))?);
            i += 1;
        } else if a == "--help" || a == "-h" {
            cli.show_help = true;
            i += 1;
        } else {
            return Err(format!("未知参数: {a}（可用: --port <port>）"));
        }
    }
    Ok(cli)
}

pub fn help_text() -> &'static str {
    "Celeste Auto Run Cut desk console backend\n用法: clearcut-console [--port <port>]\n环境变量: CELESTECUT_ROOT, CELESTECUT_OUT, CELESTECUT_LEDGER, CELESTECUT_CELESTE_DIR, CELESTECUT_OBS_WS, CELESTECUT_PYTHON, CELESTECUT_CUT_PY, CELESTECUT_PORT\n"
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name).ok().and_then(|v| {
        let t = v.trim();
        if t.is_empty() {
            None
        } else {
            Some(t.to_string())
        }
    })
}

/// 软件目录：
/// 1) env CELESTECUT_ROOT；
/// 2) 运行期 exe 路径的父目录逐级向上（最多 8 层），找含 tools/cut.py 或 app/frontend 的目录；
/// 3) 回退编译期 CARGO_MANIFEST_DIR 上两级。
pub fn resolve_software_root() -> PathBuf {
    if let Some(r) = env_nonempty("CELESTECUT_ROOT") {
        return PathBuf::from(r);
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent();
        for _ in 0..8 {
            let Some(dir) = cur else { break };
            if dir.join("tools").join("cut.py").is_file()
                || dir.join("app").join("frontend").is_dir()
            {
                return dir.to_path_buf();
            }
            cur = dir.parent();
        }
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(root) = manifest.parent().and_then(|p| p.parent()) {
        return root.to_path_buf();
    }
    manifest.to_path_buf()
}

/// 兼容旧名：项目根 = 软件根。
#[allow(dead_code)]
pub fn resolve_project_root() -> PathBuf {
    resolve_software_root()
}

/// 解析 VDF（libraryfolders.vdf）中的 `"path" "..."` 条目，处理 `\\` / `\"` 转义。
pub fn parse_library_folders_vdf(text: &str) -> Vec<PathBuf> {
    let mut tokens: Vec<String> = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut s = String::new();
        while let Some(ch) = chars.next() {
            match ch {
                '\\' => match chars.peek().copied() {
                    Some('\\') => {
                        chars.next();
                        s.push('\\');
                    }
                    Some('"') => {
                        chars.next();
                        s.push('"');
                    }
                    _ => s.push('\\'),
                },
                '"' => break,
                other => s.push(other),
            }
        }
        tokens.push(s);
    }
    let mut out: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    while i + 1 < tokens.len() {
        if tokens[i].eq_ignore_ascii_case("path") {
            let val = tokens[i + 1].trim();
            if !val.is_empty() {
                let p = PathBuf::from(val);
                if !out.iter().any(|x| x == &p) {
                    out.push(p);
                }
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

fn parse_reg_steam_path(text: &str) -> Option<PathBuf> {
    for line in text.lines() {
        if let Some(idx) = line.find("REG_SZ") {
            let val = line[idx + "REG_SZ".len()..].trim();
            if !val.is_empty() {
                return Some(PathBuf::from(val));
            }
        }
    }
    None
}

#[cfg(windows)]
fn find_steam_dir() -> Option<PathBuf> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let mut cmd = Command::new("reg");
    cmd.args(["query", r"HKCU\Software\Valve\Steam", "/v", "SteamPath"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn().ok()?;
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if start.elapsed() > Duration::from_secs(5) {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => break None,
        }
    }?;
    if !status.success() {
        return None;
    }
    let mut buf = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_end(&mut buf);
    }
    parse_reg_steam_path(&String::from_utf8_lossy(&buf))
}

#[cfg(not(windows))]
fn find_steam_dir() -> Option<PathBuf> {
    None
}

fn detect_in_steam(steam: &Path) -> Option<PathBuf> {
    let mut libs: Vec<PathBuf> = vec![steam.to_path_buf()];
    for vdf in [
        steam.join("steamapps").join("libraryfolders.vdf"),
        steam.join("config").join("libraryfolders.vdf"),
    ] {
        if let Ok(text) = fs::read_to_string(&vdf) {
            for p in parse_library_folders_vdf(&text) {
                let resolved = if p.is_absolute() { p } else { steam.join(p) };
                if !libs.iter().any(|x| x == &resolved) {
                    libs.push(resolved);
                }
            }
        }
    }
    for lib in libs {
        let cand = lib
            .join("steamapps")
            .join("common")
            .join("Celeste")
            .join("ClearCut");
        if cand.is_dir() {
            return Some(cand);
        }
    }
    None
}

/// 探测 Celeste 安装目录下的 ClearCut：
/// 1) env CELESTECUT_CELESTE_DIR -> <dir>/ClearCut；
/// 2) Windows 注册表 SteamPath + libraryfolders.vdf 各库；
/// 3) 常见路径兜底；
/// 4) 都没有 -> <software_root>/ClearCut。
pub fn detect_celeste_ledger_root(software_root: &Path) -> Option<PathBuf> {
    if let Some(dir) = env_nonempty("CELESTECUT_CELESTE_DIR") {
        return Some(PathBuf::from(dir).join("ClearCut"));
    }
    if let Some(steam) = find_steam_dir() {
        if let Some(p) = detect_in_steam(&steam) {
            return Some(p);
        }
    }
    let common = [
        r"C:\Program Files (x86)\Steam\steamapps\common\Celeste\ClearCut",
        r"C:\Program Files\Steam\steamapps\common\Celeste\ClearCut",
        r"D:\Steam\steamapps\common\Celeste\ClearCut",
        r"D:\SteamLibrary\steamapps\common\Celeste\ClearCut",
        r"C:\SteamLibrary\steamapps\common\Celeste\ClearCut",
    ];
    for c in common {
        let p = PathBuf::from(c);
        if p.is_dir() {
            return Some(p);
        }
    }
    Some(software_root.join("ClearCut"))
}

/// settings.json 结构（相对路径相对 software_root；空字符串 = 默认）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SettingsFile {
    #[serde(default)]
    pub v: u32,
    #[serde(default)]
    pub out_root: String,
    #[serde(default)]
    pub ledger_root: String,
}

pub fn load_settings_file(software_root: &Path) -> SettingsFile {
    let path = software_root.join("settings.json");
    match fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<SettingsFile>(&text) {
            Ok(mut s) => {
                s.out_root = s.out_root.trim().to_string();
                s.ledger_root = s.ledger_root.trim().to_string();
                if s.v == 0 {
                    s.v = 1;
                }
                s
            }
            Err(e) => {
                eprintln!(
                    "[config] 解析 settings.json 失败（按空设置处理） {}: {e}",
                    path.display()
                );
                SettingsFile { v: 1, ..Default::default() }
            }
        },
        Err(_) => SettingsFile { v: 1, ..Default::default() },
    }
}

pub fn save_settings_file(software_root: &Path, sf: &SettingsFile) -> std::io::Result<()> {
    let mut out = sf.clone();
    out.v = 1;
    let bytes = serde_json::to_vec_pretty(&out)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
    crate::util::write_file_atomic(&software_root.join("settings.json"), &bytes)
}

/// 把用户给出的路径解析为绝对路径：相对路径相对 software_root。
pub fn resolve_relative_path(software_root: &Path, raw: &str) -> PathBuf {
    let t = raw.trim();
    let p = PathBuf::from(t);
    if p.is_absolute() {
        p
    } else {
        software_root.join(p)
    }
}

/// 提取优先级：env 非空 > settings 非空（相对 software_root） > 默认。
pub fn resolve_paths_pure(
    env_out: Option<&str>,
    env_ledger: Option<&str>,
    settings: &SettingsFile,
    software_root: &Path,
    out_default: &Path,
    ledger_default: &Path,
) -> (PathBuf, PathBuf) {
    let out = match env_out.map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => PathBuf::from(v),
        None => {
            let s = settings.out_root.trim();
            if s.is_empty() {
                out_default.to_path_buf()
            } else {
                resolve_relative_path(software_root, s)
            }
        }
    };
    let ledger = match env_ledger.map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => PathBuf::from(v),
        None => {
            let s = settings.ledger_root.trim();
            if s.is_empty() {
                ledger_default.to_path_buf()
            } else {
                resolve_relative_path(software_root, s)
            }
        }
    };
    (out, ledger)
}

pub fn load_config(cli: &Cli) -> Config {
    let software_root = resolve_software_root();
    let project_root = software_root.clone();
    let app_dir = software_root.join("app");
    let backend_dir = app_dir.join("backend");

    let out_root_default = software_root.join("videos");
    let ledger_root_default = detect_celeste_ledger_root(&software_root)
        .unwrap_or_else(|| software_root.join("ClearCut"));
    let settings = load_settings_file(&software_root);
    let env_out = env_nonempty("CELESTECUT_OUT");
    let env_ledger = env_nonempty("CELESTECUT_LEDGER");
    let (out_root, ledger_root) = resolve_paths_pure(
        env_out.as_deref(),
        env_ledger.as_deref(),
        &settings,
        &software_root,
        &out_root_default,
        &ledger_root_default,
    );

    let obs_ws = match env_nonempty("CELESTECUT_OBS_WS") {
        Some(u) => u,
        None => {
            let (_, port, _) = load_obs_file(&backend_dir);
            format!("ws://127.0.0.1:{}", port.unwrap_or(4455))
        }
    };
    let (obs_password, _, obs_scene) = load_obs_file(&backend_dir);
    let obs_scene = env_nonempty("CELESTECUT_OBS_SCENE").or(obs_scene);
    let port = cli
        .port
        .or_else(|| env_nonempty("CELESTECUT_PORT").and_then(|v| v.parse::<u16>().ok()))
        .unwrap_or(8765);
    let token = load_or_create_token(&backend_dir);
    let python = env_nonempty("CELESTECUT_PYTHON").unwrap_or_else(|| {
        // 安装包会在 <软件目录>/tools/python 放一份嵌入式 Python：优先用它，用户无需自己装 Python。
        let bundled = software_root.join("tools").join("python").join("python.exe");
        if bundled.is_file() {
            bundled.to_string_lossy().to_string()
        } else {
            "python".to_string()
        }
    });
    let cut_py = env_nonempty("CELESTECUT_CUT_PY")
        .map(PathBuf::from)
        .unwrap_or_else(|| project_root.join("tools").join("cut.py"));
    let plugins_root = env_nonempty("CELESTECUT_PLUGINS")
        .map(PathBuf::from)
        .unwrap_or_else(|| app_dir.join("plugins"));
    let frontend_dist = env_nonempty("CELESTECUT_FRONTEND_DIST")
        .map(PathBuf::from)
        .unwrap_or_else(|| app_dir.join("frontend").join("dist"));

    Config {
        project_root,
        software_root,
        out_root,
        ledger_root,
        out_root_default,
        ledger_root_default,
        obs_ws,
        obs_password,
        obs_scene,
        port,
        token,
        python,
        cut_py,
        plugins_root,
        frontend_dist,
    }
}

#[derive(Deserialize)]
struct ObsFile {
    #[serde(default)]
    password: String,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    scene: Option<String>,
}

/// 读取 app/backend/obs.json（{"password":"...","port":4455,"scene":"蔚蓝"}）；缺失或非法则空密码。
fn load_obs_file(backend_dir: &Path) -> (String, Option<u16>, Option<String>) {
    let file = fs::read_to_string(backend_dir.join("obs.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<ObsFile>(&text).ok());
    let mut password = file.as_ref().map(|o| o.password.clone()).unwrap_or_default();
    if let Some(p) = env_nonempty("CELESTECUT_OBS_PASSWORD") {
        password = p;
    }
    let port = file.as_ref().and_then(|o| o.port);
    let scene = file
        .and_then(|o| o.scene)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    (password, port, scene)
}

/// 读取 app/backend/token.txt；不存在则生成 32 hex 随机串并写入。
fn load_or_create_token(backend_dir: &Path) -> String {
    let path = backend_dir.join("token.txt");
    if let Ok(text) = fs::read_to_string(&path) {
        let t = text.trim().to_string();
        if !t.is_empty() {
            return t;
        }
    }
    let token = gen_token();
    let _ = fs::create_dir_all(backend_dir);
    if let Err(e) = fs::write(&path, format!("{token}\n")) {
        eprintln!("[config] 无法写入 token 文件 {}: {e}（使用内存 token）", path.display());
    }
    token
}

pub fn gen_token() -> String {
    let bytes: [u8; 16] = rand::thread_rng().gen();
    let mut s = String::with_capacity(32);
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_port_parsing() {
        let a = vec!["--port".to_string(), "8799".to_string()];
        let c = parse_cli(&a).unwrap();
        assert_eq!(c.port, Some(8799));
        let b = vec!["--port=9000".to_string()];
        assert_eq!(parse_cli(&b).unwrap().port, Some(9000));
        assert!(parse_cli(&["--bogus".to_string()]).is_err());
        assert_eq!(parse_cli(&[]).unwrap().port, None);
    }

    #[test]
    fn token_hex_len() {
        let t = gen_token();
        assert_eq!(t.len(), 32);
        assert!(t.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn parse_library_folders_vdf_escaped_paths() {
        let text = r#"
"libraryfolders"
{
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"label"		""
		"apps"
		{
			"730"		"12345"
		}
	}
	"1"
	{
		"path"		"D:\\SteamLibrary"
		"label"		"games"
	}
	"2"
	{
		"path"		"E:/Games/Steam \"Quoted\""
	}
}
"#;
        let got = parse_library_folders_vdf(text);
        assert_eq!(
            got,
            vec![
                PathBuf::from(r"C:\Program Files (x86)\Steam"),
                PathBuf::from(r"D:\SteamLibrary"),
                PathBuf::from(r#"E:/Games/Steam "Quoted""#),
            ]
        );
        assert!(parse_library_folders_vdf("no paths here").is_empty());
    }

    #[test]
    fn resolve_paths_priority_env_settings_default() {
        let root = Path::new(r"D:\Celeste");
        let out_def = root.join("videos");
        let ledger_def = PathBuf::from(r"D:\Steam\steamapps\common\Celeste\ClearCut");
        let empty = SettingsFile::default();

        // 空设置 + 无 env -> 默认
        let (o, l) = resolve_paths_pure(None, None, &empty, root, &out_def, &ledger_def);
        assert_eq!(o, out_def);
        assert_eq!(l, ledger_def);

        // settings 相对/绝对路径生效
        let sf = SettingsFile {
            v: 1,
            out_root: "myvideos".to_string(),
            ledger_root: r"D:\Ledger\ClearCut".to_string(),
        };
        let (o, l) = resolve_paths_pure(None, None, &sf, root, &out_def, &ledger_def);
        assert_eq!(o, root.join("myvideos"));
        assert_eq!(l, PathBuf::from(r"D:\Ledger\ClearCut"));

        // env 优先于 settings
        let (o, l) = resolve_paths_pure(
            Some(r"E:\EnvOut"),
            Some(r"E:\EnvLedger"),
            &sf,
            root,
            &out_def,
            &ledger_def,
        );
        assert_eq!(o, PathBuf::from(r"E:\EnvOut"));
        assert_eq!(l, PathBuf::from(r"E:\EnvLedger"));

        // 空串/空白 settings 字段 = 默认
        let sf2 = SettingsFile { v: 1, out_root: "  ".to_string(), ledger_root: String::new() };
        let (o, l) = resolve_paths_pure(Some("  "), None, &sf2, root, &out_def, &ledger_def);
        assert_eq!(o, out_def);
        assert_eq!(l, ledger_def);
    }

    #[test]
    fn resolve_relative_path_handles_abs_and_rel() {
        let root = Path::new(r"D:\Celeste");
        assert_eq!(resolve_relative_path(root, "videos"), root.join("videos"));
        assert_eq!(
            resolve_relative_path(root, r"E:\Other"),
            PathBuf::from(r"E:\Other")
        );
    }
}
