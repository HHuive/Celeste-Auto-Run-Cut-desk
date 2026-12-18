use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::state::{
    forward_path_from_chain, Bounds, ClipPiece, ExportState, LiveSession, LiveTrigger,
    PlayerState, ProjectMap, ProjectRoom, ProjectView, RoomClip, SessionSummary, Shared,
    SpawnPoint, Visit, VisitNode,
};
use crate::util::{
    file_mtime_ms, local_session_stamp, ms_to_local_iso, now_ms, tail_chars, write_file_atomic,
};

// ---------------------------------------------------------------------------
// session.json
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionFile {
    pub v: u32,
    pub id: String,
    pub map_key: String,
    pub area_sid: String,
    pub area_id: i64,
    pub mode: i64,
    pub title: String,
    pub status: String,
    pub start_wall_ms: u64,
    #[serde(default)]
    pub stop_wall_ms: Option<u64>,
    #[serde(default)]
    pub offset_ms: i64,
    #[serde(default = "default_master")]
    pub master: String,
    #[serde(default)]
    pub partial: bool,
    #[serde(default)]
    pub room_count: u32,
    #[serde(default)]
    pub has_film: bool,
    #[serde(default)]
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_path: Option<String>,
}

fn default_master() -> String {
    "master.mkv".to_string()
}

pub fn write_session_file(dir: &Path, sf: &SessionFile) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(sf)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
    fs::create_dir_all(dir)?;
    write_file_atomic(&dir.join("session.json"), &bytes)
}

/// 只更新 session.json 的 status/stop/note 等已有字段用不到；
/// 读完 cutlist / film 后回写 room_count / has_film。
pub fn update_session_meta_from_dir(dir: &Path) {
    let sf_path = dir.join("session.json");
    let text = match fs::read_to_string(&sf_path) {
        Ok(t) => t,
        Err(_) => return,
    };
    let mut v: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => return,
    };
    let (rooms, _warns) = read_cutlist_counts(dir);
    if let Some(obj) = v.as_object_mut() {
        obj.insert("room_count".into(), json!(rooms));
        obj.insert("has_film".into(), json!(dir.join("film.mp4").is_file()));
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(&v) {
        let _ = write_file_atomic(&sf_path, &bytes);
    }
}

/// 返回 (cutlist.rooms.len(), warnings.len())
pub fn read_cutlist_counts(dir: &Path) -> (usize, usize) {
    let p = dir.join("cutlist.json");
    let text = match fs::read_to_string(&p) {
        Ok(t) => t,
        Err(_) => return (0, 0),
    };
    let v: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => return (0, 0),
    };
    let cl = parse_cutlist(&v);
    (cl.rooms.len(), cl.warnings.len())
}

// ---------------------------------------------------------------------------
// 场次扫描
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct SessionMeta {
    pub dir: PathBuf,
    pub id: String,
    pub map_key: String,
    pub title: String,
    pub area_sid: String,
    pub area_id: i64,
    pub mode: i64,
    pub status: String,
    pub start_wall_ms: u64,
    pub stop_wall_ms: u64,
    pub started_iso: String,
    pub has_film: bool,
    pub complete: bool,
    pub rooms: usize,
    pub has_map_complete: bool,
    pub has_hub: bool,
}

impl SessionMeta {
    pub fn summary(&self) -> SessionSummary {
        SessionSummary {
            id: self.id.clone(),
            map_key: self.map_key.clone(),
            title: self.title.clone(),
            started_iso: self.started_iso.clone(),
            status: self.status.clone(),
            complete: self.complete,
            has_film: self.has_film,
            rooms: self.rooms,
            has_cutlist: self.dir.join("cutlist.json").is_file(),
            analyzing: false,
            analyze_error: None,
            merged: false,
            isolated: false,
        }
    }
}

// ---------------------------------------------------------------------------
// 补录/重录隔离与手动合并（v3.3 §4）
// ---------------------------------------------------------------------------

/// 读取 `<out_root>/<map_key>/merge.json` 的 extra_sessions。
/// 文件不存在 / 解析失败（记日志）→ 空。
pub fn load_extra_sessions(out_root: &Path, map_key: &str) -> Vec<String> {
    let path = out_root.join(map_key).join("merge.json");
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(_) => return Vec::new(),
    };
    let v: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[merge] 解析 merge.json 失败，按空处理 {}: {e}", path.display());
            return Vec::new();
        }
    };
    let mut out: Vec<String> = Vec::new();
    if let Some(arr) = v.get("extra_sessions").and_then(|x| x.as_array()) {
        for x in arr {
            if let Some(s) = x.as_str() {
                if !s.is_empty() && !out.iter().any(|y| y == s) {
                    out.push(s.to_string());
                }
            }
        }
    }
    out
}

/// 原子写 `<out_root>/<map_key>/merge.json`：{"v":1,"extra_sessions":[...]}。
pub fn save_extra_sessions(out_root: &Path, map_key: &str, extra: &[String]) -> Result<(), String> {
    let map_dir = out_root.join(map_key);
    fs::create_dir_all(&map_dir).map_err(|e| format!("创建地图目录失败: {e}"))?;
    let path = map_dir.join("merge.json");
    let content = json!({"v": 1, "extra_sessions": extra});
    let bytes = serde_json::to_vec_pretty(&content).map_err(|e| e.to_string())?;
    write_file_atomic(&path, &bytes).map_err(|e| format!("写入 merge.json 失败: {e}"))
}

/// 根据同一 map_key 的场次列表计算角色：
/// - base：按 (start_wall_ms, id) 升序，到第一个 has_map_complete 场次（含）；
///   若没有任何 map_complete → 全部为 base。
/// - extras：merge.json 中列出的、属于该 map_key 且不在 base 的场次 id。
pub fn roles_from_metas(
    metas: &[SessionMeta],
    out_root: &Path,
    map_key: &str,
) -> (HashSet<String>, HashSet<String>) {
    let mut same: Vec<&SessionMeta> = metas.iter().filter(|m| m.map_key == map_key).collect();
    same.sort_by(|a, b| {
        (a.start_wall_ms, a.id.as_str()).cmp(&(b.start_wall_ms, b.id.as_str()))
    });
    let mut base_ids: HashSet<String> = HashSet::new();
    if let Some(cut_idx) = same.iter().position(|m| m.has_map_complete) {
        for m in same.iter().take(cut_idx + 1) {
            base_ids.insert(m.id.clone());
        }
    } else {
        for m in &same {
            base_ids.insert(m.id.clone());
        }
    }
    let known: HashSet<String> = same.iter().map(|m| m.id.clone()).collect();
    let mut extra_ids: HashSet<String> = HashSet::new();
    for id in load_extra_sessions(out_root, map_key) {
        if known.contains(&id) && !base_ids.contains(&id) {
            extra_ids.insert(id);
        }
    }
    (base_ids, extra_ids)
}

/// 从磁盘扫描计算某 map_key 的 (base_ids, extra_ids)。
pub fn compute_roles(out_root: &Path, map_key: &str) -> (HashSet<String>, HashSet<String>) {
    let metas = scan_metas(out_root);
    roles_from_metas(&metas, out_root, map_key)
}

/// 扫描 events.jsonl，返回 (是否出现 map_complete, 是否出现 hub_enter/back_to_overworld)。
/// 后者与 cut.py 的 internal.has_hub 等价，用来判定「完整通关」场次。
fn events_flags(dir: &Path) -> (bool, bool) {
    let Ok(text) = fs::read_to_string(dir.join("events.jsonl")) else {
        return (false, false);
    };
    let mut map_complete = false;
    let mut hub = false;
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(l) {
            match v.get("type").and_then(|x| x.as_str()) {
                Some("map_complete") => map_complete = true,
                Some("hub_enter") | Some("back_to_overworld") => hub = true,
                _ => {}
            }
        } else {
            if l.contains("\"map_complete\"") {
                map_complete = true;
            }
            if l.contains("\"hub_enter\"") || l.contains("\"back_to_overworld\"") {
                hub = true;
            }
        }
    }
    (map_complete, hub)
}

/// 扫描 `<out_root>/<map_key>/<session_id>/session.json`。返回按 start_wall_ms 升序。
pub fn scan_metas(out_root: &Path) -> Vec<SessionMeta> {
    let mut metas = Vec::new();
    let Ok(map_dirs) = fs::read_dir(out_root) else {
        return metas;
    };
    for map_ent in map_dirs.flatten() {
        let map_dir = map_ent.path();
        if !map_dir.is_dir() {
            continue;
        }
        let map_dir_name = map_ent.file_name().to_string_lossy().to_string();
        let Ok(sess_dirs) = fs::read_dir(&map_dir) else {
            continue;
        };
        for sess_ent in sess_dirs.flatten() {
            let dir = sess_ent.path();
            if !dir.is_dir() {
                continue;
            }
            let sf_path = dir.join("session.json");
            if !sf_path.is_file() {
                continue;
            }
            let Ok(text) = fs::read_to_string(&sf_path) else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            let dir_name = sess_ent.file_name().to_string_lossy().to_string();
            let sget = |k: &str| v.get(k).and_then(|x| x.as_str()).map(|s| s.to_string());
            let id = sget("id").unwrap_or_else(|| dir_name.clone());
            let map_key = sget("map_key").unwrap_or_else(|| map_dir_name.clone());
            let title = sget("title").unwrap_or_default();
            let area_sid = sget("area_sid").unwrap_or_default();
            let area_id = v.get("area_id").and_then(|x| x.as_i64()).unwrap_or(0);
            let mode = v.get("mode").and_then(|x| x.as_i64()).unwrap_or(0);
            let status = sget("status").unwrap_or_else(|| "stopped".to_string());
            let start_wall_ms = v.get("start_wall_ms").and_then(|x| x.as_u64()).unwrap_or(0);
            let stop_wall_ms = v.get("stop_wall_ms").and_then(|x| x.as_u64()).unwrap_or(0);
            let has_film = dir.join("film.mp4").is_file();
            let (has_map_complete, has_hub) = events_flags(&dir);
            let cut_counts = read_cutlist_counts(&dir);
            let (cut_rooms, rooms) = if dir.join("cutlist.json").is_file() {
                (true, cut_counts.0)
            } else {
                (false, v.get("room_count").and_then(|x| x.as_u64()).unwrap_or(0) as usize)
            };
            let _ = cut_rooms;
            metas.push(SessionMeta {
                dir,
                id,
                map_key,
                title,
                area_sid,
                area_id,
                mode,
                status,
                start_wall_ms,
                stop_wall_ms,
                started_iso: ms_to_local_iso(start_wall_ms),
                has_film,
                complete: has_film || has_map_complete,
                rooms,
                has_map_complete,
                has_hub,
            });
        }
    }
    metas.sort_by(|a, b| a.start_wall_ms.cmp(&b.start_wall_ms).then(a.id.cmp(&b.id)));
    metas
}

// ---------------------------------------------------------------------------
// map.json / cutlist.json 解析（容错）
// ---------------------------------------------------------------------------

fn parse_bounds(v: Option<&Value>) -> Bounds {
    let b = match v {
        Some(x) => x,
        None => return Bounds::default(),
    };
    let g = |k: &str| b.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0);
    Bounds { x: g("x"), y: g("y"), w: g("w"), h: g("h") }
}

#[derive(Debug, Default)]
struct MapJson {
    bounds: Bounds,
    start: Option<String>,
    strawberries_total: Option<i64>,
    rooms: Vec<(String, Bounds, Vec<SpawnPoint>)>,
}

fn parse_spawns(v: Option<&Value>) -> Vec<SpawnPoint> {
    let Some(arr) = v.and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter(|s| s.is_object())
        .map(|s| SpawnPoint {
            rx: s.get("rx").and_then(|x| x.as_f64()).unwrap_or(0.0),
            ry: s.get("ry").and_then(|x| x.as_f64()).unwrap_or(0.0),
        })
        .collect()
}

fn parse_visit_node(v: &Value) -> Option<VisitNode> {
    let kind = nonempty_str(v, "kind")?;
    Some(VisitNode {
        kind,
        idx: v.get("idx").and_then(|x| x.as_i64()),
        x: v.get("x").and_then(|x| x.as_f64()),
        y: v.get("y").and_then(|x| x.as_f64()),
        rx: v.get("rx").and_then(|x| x.as_f64()).unwrap_or(0.0),
        ry: v.get("ry").and_then(|x| x.as_f64()).unwrap_or(0.0),
        t: v.get("t").and_then(|x| x.as_f64()),
    })
}

fn parse_visit_nodes(v: Option<&Value>) -> Vec<VisitNode> {
    let Some(arr) = v.and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    arr.iter().filter_map(parse_visit_node).collect()
}

fn parse_pieces(v: Option<&Value>) -> Vec<ClipPiece> {
    let Some(arr) = v.and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter(|p| p.is_object())
        .map(|p| ClipPiece {
            start: p.get("start").and_then(|x| x.as_f64()).unwrap_or(0.0),
            end: p.get("end").and_then(|x| x.as_f64()).unwrap_or(0.0),
        })
        .collect()
}

fn read_map_json(path: &Path) -> Option<MapJson> {
    let text = fs::read_to_string(path).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let mut mj = MapJson {
        bounds: parse_bounds(v.get("bounds")),
        start: None,
        strawberries_total: v.get("strawberries_total").and_then(|x| x.as_i64()),
        rooms: Vec::new(),
    };
    mj.start = v.get("start").and_then(|x| x.as_str()).map(|s| s.to_string());
    if let Some(arr) = v.get("rooms").and_then(|x| x.as_array()) {
        for r in arr {
            let name = r.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
            if name.is_empty() {
                continue;
            }
            mj.rooms.push((
                name,
                parse_bounds(r.get("bounds")),
                parse_spawns(r.get("spawns")),
            ));
        }
    }
    if mj.rooms.is_empty() {
        // 无房间的 map.json 仍可用于 bounds/title
    }
    Some(mj)
}

#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub struct CutRoom {
    pub room: String,
    pub order: i64,
    pub attempts: i64,
    pub deaths: i64,
    pub complete_heart: bool,
    pub start: f64,
    pub end: f64,
    pub clip: Option<String>,
    pub berry: bool,
}

#[derive(Clone, Debug, Default)]
pub struct CutClip {
    pub id: String,
    pub room: String,
    pub kind: String,
    pub order: Option<i64>,
    pub in_film: bool,
    pub start: f64,
    pub end: f64,
    pub clip: Option<String>,
    pub berry: bool,
    pub entry: Option<String>,
    pub exit: Option<String>,
    /// 清关时间（场次内秒，来自 cutlist clip.clear_ts）；缺省时用 start 兜底
    pub clear_ts: Option<f64>,
    pub route: Vec<VisitNode>,
    pub pieces: Vec<ClipPiece>,
    pub spliced: bool,
    pub checkpoint_count: i64,
}

#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub struct CutVisited {
    pub room: String,
    pub attempts: i64,
    pub deaths: i64,
    pub cleared: bool,
    pub berry: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Cutlist {
    pub rooms: Vec<CutRoom>,
    pub visited: Vec<CutVisited>,
    pub warnings: Vec<String>,
    pub film_sessions: Vec<String>,
    pub clips: Vec<CutClip>,
    /// cutlist 是否采用 v2 多片段模型（存在 clips / segments 字段）
    pub has_new_model: bool,
}

fn nonempty_str(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

fn parse_clip_obj(c: &Value, idx: usize, fallback_room: Option<&str>) -> Option<CutClip> {
    let room = nonempty_str(c, "room")
        .or_else(|| fallback_room.map(|s| s.to_string()))?;
    let kind = nonempty_str(c, "kind").unwrap_or_else(|| "clear".to_string());
    let start = c.get("start").and_then(|x| x.as_f64()).unwrap_or(0.0);
    let end = c.get("end").and_then(|x| x.as_f64()).unwrap_or(0.0);
    let order = c.get("order").and_then(|x| x.as_i64());
    let in_film = c
        .get("in_film")
        .and_then(|x| x.as_bool())
        .unwrap_or(kind != "berry_fail");
    let berry = c.get("berry").and_then(|x| x.as_bool()).unwrap_or(false);
    let clip = nonempty_str(c, "clip");
    let id = nonempty_str(c, "id").unwrap_or_else(|| {
        let ord = order
            .map(|o| format!("{o:03}"))
            .unwrap_or_else(|| format!("{idx:02}"));
        format!("{}_{}", if in_film { "c" } else { "x" }, ord)
    });
    let route = parse_visit_nodes(c.get("route"));
    let pieces = parse_pieces(c.get("pieces"));
    let spliced = c
        .get("spliced")
        .and_then(|x| x.as_bool())
        .unwrap_or(pieces.len() > 1);
    let checkpoint_count = c
        .get("checkpoint_count")
        .and_then(|x| x.as_i64())
        .unwrap_or_else(|| {
            route
                .iter()
                .filter(|n| n.kind == "checkpoint")
                .count() as i64
        });
    Some(CutClip {
        id,
        room,
        kind,
        order,
        in_film,
        start,
        end,
        clip,
        berry,
        entry: nonempty_str(c, "entry"),
        exit: nonempty_str(c, "exit"),
        clear_ts: c.get("clear_ts").and_then(|x| x.as_f64()),
        route,
        pieces,
        spliced,
        checkpoint_count,
    })
}

fn parse_clip_array(v: Option<&Value>, fallback_room: Option<&str>) -> Vec<CutClip> {
    let Some(arr) = v.and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .enumerate()
        .filter_map(|(i, c)| parse_clip_obj(c, i, fallback_room))
        .collect()
}

pub fn parse_cutlist(v: &Value) -> Cutlist {
    let mut cl = Cutlist::default();
    let mut room_clips: Vec<CutClip> = Vec::new();
    if let Some(arr) = v.get("rooms").and_then(|x| x.as_array()) {
        for r in arr {
            let room = r.get("room").and_then(|x| x.as_str()).unwrap_or("").to_string();
            if room.is_empty() {
                continue;
            }
            if let Some(cs) = r.get("clips").and_then(|x| x.as_array()) {
                for (i, c) in cs.iter().enumerate() {
                    if let Some(clip) = parse_clip_obj(c, i, Some(&room)) {
                        room_clips.push(clip);
                    }
                }
            }
            cl.rooms.push(CutRoom {
                room,
                order: r.get("order").and_then(|x| x.as_i64()).unwrap_or(0),
                attempts: r.get("attempts").and_then(|x| x.as_i64()).unwrap_or(0),
                deaths: r.get("deaths").and_then(|x| x.as_i64()).unwrap_or(0),
                complete_heart: r.get("complete_heart").and_then(|x| x.as_bool()).unwrap_or(false),
                start: r.get("start").and_then(|x| x.as_f64()).unwrap_or(0.0),
                end: r.get("end").and_then(|x| x.as_f64()).unwrap_or(0.0),
                clip: r.get("clip").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string()),
                berry: r.get("berry").and_then(|x| x.as_bool()).unwrap_or(false),
            });
        }
    }
    let has_clips_key = v.get("clips").and_then(|x| x.as_array()).is_some();
    let has_segments_key = v.get("segments").and_then(|x| x.as_array()).is_some();
    cl.has_new_model = has_clips_key || has_segments_key;
    if has_clips_key {
        cl.clips = parse_clip_array(v.get("clips"), None);
    }
    if has_segments_key {
        let segs = parse_clip_array(v.get("segments"), None);
        // 顶层 segments 是 in_film 片段（带 clip 字段）；clips 缺失时作为主数据源
        if cl.clips.is_empty() {
            cl.clips = segs;
        } else {
            // 补齐 clips 中未提供的 in_film 顺序信息（通常二者一致）
            for s in segs {
                if !cl.clips.iter().any(|c| c.room == s.room && c.id == s.id && c.in_film) {
                    let exists_same = cl.clips.iter().any(|c| {
                        c.room == s.room
                            && c.in_film
                            && (c.start - s.start).abs() < 1e-6
                            && (c.end - s.end).abs() < 1e-6
                    });
                    if !exists_same {
                        cl.clips.push(s);
                    }
                }
            }
        }
    }
    if cl.has_new_model {
        if cl.clips.is_empty() && !room_clips.is_empty() {
            cl.clips = room_clips;
        }
        // rooms[] 里有但 clips 漏掉的房间：按旧字段补一条合成片段
        let mut extra: Vec<CutClip> = Vec::new();
        for r in &cl.rooms {
            if cl.clips.iter().any(|c| c.room == r.room) {
                continue;
            }
            extra.push(CutClip {
                id: format!("c{:03}_{}", r.order, r.room),
                room: r.room.clone(),
                kind: if r.complete_heart { "heart".to_string() } else { "clear".to_string() },
                order: Some(r.order),
                in_film: true,
                start: r.start,
                end: r.end,
                clip: r.clip.clone(),
                berry: r.berry,
                entry: None,
                exit: None,
                clear_ts: None,
                route: Vec::new(),
                pieces: Vec::new(),
                spliced: false,
                checkpoint_count: 0,
            });
        }
        cl.clips.extend(extra);
    } else {
        // 旧 cutlist 兼容：每个房间一条成片片段
        cl.clips = cl
            .rooms
            .iter()
            .map(|r| CutClip {
                id: format!("c{:03}_{}", r.order, r.room),
                room: r.room.clone(),
                kind: if r.complete_heart { "heart".to_string() } else { "clear".to_string() },
                order: Some(r.order),
                in_film: true,
                start: r.start,
                end: r.end,
                clip: r.clip.clone(),
                berry: false,
                entry: None,
                exit: None,
                clear_ts: None,
                route: Vec::new(),
                pieces: Vec::new(),
                spliced: false,
                checkpoint_count: 0,
            })
            .collect();
    }
    let visited_key = if v.get("visited").is_some() { "visited" } else { "tried" };
    if let Some(arr) = v.get(visited_key).and_then(|x| x.as_array()) {
        for r in arr {
            let room = r
                .get("room")
                .or_else(|| r.get("name"))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            if room.is_empty() {
                continue;
            }
            cl.visited.push(CutVisited {
                room,
                attempts: r.get("attempts").and_then(|x| x.as_i64()).unwrap_or(0),
                deaths: r.get("deaths").and_then(|x| x.as_i64()).unwrap_or(0),
                cleared: r.get("cleared").and_then(|x| x.as_bool()).unwrap_or(false),
                berry: r.get("berry").and_then(|x| x.as_bool()).unwrap_or(false),
            });
        }
    }
    if let Some(arr) = v.get("warnings").and_then(|x| x.as_array()) {
        for w in arr {
            match w {
                Value::String(s) => cl.warnings.push(s.clone()),
                Value::Object(_) => {
                    let code = w.get("code").and_then(|x| x.as_str()).unwrap_or("");
                    let msg = w
                        .get("msg")
                        .or_else(|| w.get("message"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("");
                    let text = if code.is_empty() {
                        msg.to_string()
                    } else if msg.is_empty() {
                        code.to_string()
                    } else {
                        format!("[{}] {}", code, msg)
                    };
                    if !text.is_empty() {
                        cl.warnings.push(text);
                    }
                }
                _ => {}
            }
        }
    }
    let fs_key = if v.pointer("/film/sessions").is_some() { "/film/sessions" } else { "/sessions" };
    if let Some(arr) = v.pointer(fs_key).and_then(|x| x.as_array()) {
        for s in arr {
            if let Some(id) = s.as_str() {
                cl.film_sessions.push(id.to_string());
            }
        }
    }
    cl
}

fn read_cutlist(dir: &Path) -> Option<Cutlist> {
    let text = fs::read_to_string(dir.join("cutlist.json")).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    Some(parse_cutlist(&v))
}

// ---------------------------------------------------------------------------
// 项目合并
// ---------------------------------------------------------------------------

fn clip_sort_key(c: &CutClip) -> (i64, f64) {
    (c.order.unwrap_or(i64::MAX), c.start)
}

#[derive(Clone, Debug)]
struct RenderCandidate {
    session_idx: usize,
    session_id: String,
    clip: CutClip,
    abs_clear: f64,
}

impl RenderCandidate {
    fn key(&self) -> String {
        format!("{}:{}", self.session_id, self.clip.id)
    }
}

fn abs_clear_ts(meta: &SessionMeta, c: &CutClip) -> f64 {
    meta.start_wall_ms as f64 + c.clear_ts.unwrap_or(c.start) * 1000.0
}

/// 契约 §6.1 智能默认顺序：按 (abs_clear, session_id, 原 order) 排序 visits，
/// 首次出现的房间为 discovery；在有向图 room→exit 上 BFS 还原路径并选片。
/// 候选缺少 entry/exit 信息、没有可用边或不足两个房间时返回 None（走旧逻辑回退）。
fn smart_render_order(visits: &[RenderCandidate]) -> Option<Vec<String>> {
    if visits.is_empty() {
        return None;
    }
    if visits
        .iter()
        .any(|v| v.clip.entry.is_none() && v.clip.exit.is_none())
    {
        return None;
    }
    let mut discovery: Vec<&RenderCandidate> = Vec::new();
    let mut discovered_rooms: Vec<String> = Vec::new();
    for v in visits {
        if !discovered_rooms.iter().any(|r| r == &v.clip.room) {
            discovered_rooms.push(v.clip.room.clone());
            discovery.push(v);
        }
    }
    if discovered_rooms.len() <= 1 {
        return None;
    }
    let mut graph: HashMap<String, Vec<String>> = HashMap::new();
    let mut any_edge = false;
    for v in visits {
        if let Some(exit) = &v.clip.exit {
            if discovered_rooms.iter().any(|r| r == exit) {
                let nb = graph.entry(v.clip.room.clone()).or_default();
                if !nb.iter().any(|x| x == exit) {
                    nb.push(exit.clone());
                }
                any_edge = true;
            }
        }
    }
    if !any_edge {
        return None;
    }
    let bfs = |start: &str, target: &str| -> Option<Vec<String>> {
        if start == target {
            return Some(vec![start.to_string()]);
        }
        let mut visited: HashSet<String> = HashSet::new();
        let mut q: VecDeque<Vec<String>> = VecDeque::new();
        visited.insert(start.to_string());
        q.push_back(vec![start.to_string()]);
        while let Some(path) = q.pop_front() {
            let last = path.last().unwrap().clone();
            if let Some(nbs) = graph.get(&last) {
                for n in nbs {
                    if visited.contains(n) {
                        continue;
                    }
                    let mut np = path.clone();
                    np.push(n.clone());
                    if n == target {
                        return Some(np);
                    }
                    visited.insert(n.clone());
                    q.push_back(np);
                }
            }
        }
        None
    };

    let mut nodes: Vec<String> = vec![discovery[0].clip.room.clone()];
    for d in discovery.iter().skip(1) {
        let target = d.clip.room.clone();
        let start = nodes.last().unwrap().clone();
        let entry_known = d
            .clip
            .entry
            .as_ref()
            .map(|e| e != &target && discovered_rooms.iter().any(|r| r == e))
            .unwrap_or(false);
        let path: Vec<String> = if entry_known {
            let entry = d.clip.entry.as_ref().unwrap();
            let mut p = bfs(&start, entry).unwrap_or_else(|| vec![start.clone()]);
            p.push(target.clone());
            p
        } else {
            match bfs(&start, &target) {
                Some(p) => p,
                None => vec![start.clone(), target.clone()],
            }
        };
        for r in path.into_iter().skip(1) {
            if nodes.last() != Some(&r) {
                nodes.push(r);
            }
        }
    }

    let mut selected: Vec<String> = Vec::with_capacity(nodes.len());
    let mut prev_abs: Option<f64> = None;
    for i in 0..nodes.len() {
        let room = &nodes[i];
        let room_visits: Vec<&RenderCandidate> =
            visits.iter().filter(|v| &v.clip.room == room).collect();
        let chosen: &RenderCandidate = if i + 1 == nodes.len() {
            *room_visits.first()?
        } else {
            let next = &nodes[i + 1];
            let matching: Vec<&RenderCandidate> = room_visits
                .iter()
                .copied()
                .filter(|v| v.clip.exit.as_deref() == Some(next.as_str()))
                .collect();
            let pick = match prev_abs {
                Some(p) => matching
                    .iter()
                    .copied()
                    .find(|v| v.abs_clear >= p - 1e-6)
                    .or_else(|| matching.first().copied()),
                None => matching.first().copied(),
            };
            pick.or_else(|| room_visits.first().copied())?
        };
        selected.push(chosen.key());
        prev_abs = Some(chosen.abs_clear);
    }
    Some(selected)
}

/// 解析 `<map_key>/render_order.json`；返回 None 表示文件不存在或解析失败。
fn parse_render_order_file(path: &Path) -> Option<Vec<String>> {
    let text = fs::read_to_string(path).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let arr = v.get("clips")?.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for x in arr {
        out.push(x.as_str()?.to_string());
    }
    Some(out)
}

/// 从当前项目视图收集按 order 升序的 (session_id, clip_id)，去重。
pub fn collect_render_order(project: &ProjectView) -> Vec<(String, String)> {
    let mut items: Vec<(i64, usize, String, String)> = Vec::new();
    for room in &project.rooms {
        for c in &room.clips {
            if let Some(order) = c.order {
                if let Some((sid, cid)) = c.id.split_once(':') {
                    if !sid.is_empty() && !cid.is_empty() {
                        items.push((order, items.len(), sid.to_string(), cid.to_string()));
                    }
                }
            }
        }
    }
    items.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut out: Vec<(String, String)> = Vec::new();
    for (_, _, sid, cid) in items {
        let key = (sid.clone(), cid.clone());
        if seen.insert(key) {
            out.push((sid, cid));
        }
    }
    out
}

fn render_order_payload(pairs: &[(String, String)]) -> Value {
    Value::Array(
        pairs
            .iter()
            .map(|(sid, cid)| json!({"session_id": sid, "clip_id": cid}))
            .collect(),
    )
}

fn write_temp_render_order(pairs: &[(String, String)]) -> Result<PathBuf, String> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let path = std::env::temp_dir().join(format!(
        "clearcut_render_order_{}_{}_{}.json",
        std::process::id(),
        now_ms(),
        seq
    ));
    let bytes = serde_json::to_vec(&render_order_payload(pairs))
        .map_err(|e| format!("序列化渲染顺序失败: {e}"))?;
    fs::write(&path, bytes).map_err(|e| format!("写入临时渲染顺序文件失败: {e}"))?;
    Ok(path)
}

fn clip_label_selected(c: &CutClip, is_first_plain: bool) -> String {
    match c.kind.as_str() {
        "berry_fail" => "拿草莓时死亡".to_string(),
        "heart" => {
            if c.berry {
                "吃心（含草莓）".to_string()
            } else {
                "吃心".to_string()
            }
        }
        "clear" => {
            if c.berry {
                "草莓后通过".to_string()
            } else if is_first_plain {
                "首次通过".to_string()
            } else {
                "通过".to_string()
            }
        }
        other => other.to_string(),
    }
}

fn clip_label(c: &CutClip, seen_plain_clear: &mut bool) -> String {
    match c.kind.as_str() {
        "berry_fail" => "拿草莓时死亡".to_string(),
        "heart" => {
            if c.berry {
                "吃心（含草莓）".to_string()
            } else {
                "吃心".to_string()
            }
        }
        "clear" => {
            if c.berry {
                "草莓后通过".to_string()
            } else if !*seen_plain_clear {
                *seen_plain_clear = true;
                "首次通过".to_string()
            } else {
                "通过".to_string()
            }
        }
        other => other.to_string(),
    }
}

/// 纯函数：合并某 map_key 的全部场次，生成 project 状态。
pub fn build_project_for(out_root: &Path, map_key: &str) -> Result<ProjectView, String> {
    let metas: Vec<SessionMeta> = scan_metas(out_root)
        .into_iter()
        .filter(|m| m.map_key == map_key)
        .collect();
    if metas.is_empty() {
        return Err(format!("没有找到该地图的场次: {map_key}"));
    }
    let latest = metas.last().unwrap();

    // map.json：较新的场次覆盖较旧的；房间顺序按首次出现
    let mut room_bounds: Vec<(String, Bounds)> = Vec::new();
    let mut room_spawns: HashMap<String, Vec<SpawnPoint>> = HashMap::new();
    let mut bounds_idx: HashMap<String, usize> = HashMap::new();
    let mut proj_map: Option<ProjectMap> = None;
    for m in metas.iter() {
        if let Some(mj) = read_map_json(&m.dir.join("map.json")) {
            for (name, b, sp) in mj.rooms {
                if let Some(&i) = bounds_idx.get(&name) {
                    room_bounds[i].1 = b;
                    room_spawns.insert(name, sp);
                } else {
                    bounds_idx.insert(name.clone(), room_bounds.len());
                    room_bounds.push((name.clone(), b));
                    room_spawns.insert(name, sp);
                }
            }
            let st = mj
                .strawberries_total
                .or_else(|| proj_map.as_ref().and_then(|p| p.strawberries_total));
            proj_map = Some(ProjectMap {
                bounds: mj.bounds,
                start: mj.start.unwrap_or_default(),
                strawberries_total: st,
            });
        }
    }

    // 读取全部场次 cutlist
    let mut cuts: Vec<Option<Cutlist>> = Vec::with_capacity(metas.len());
    for m in metas.iter() {
        cuts.push(read_cutlist(&m.dir));
    }

    // v3.3 §4.1 场次角色：
    // base = 按 (start,id) 升序到第一个 has_map_complete 场次（含）；无 complete → 全部。
    // extras = merge.json.extra_sessions 中属于本 map 且不在 base 的场次；isolated 不参与。
    let base_indices: Vec<usize> = match metas.iter().position(|m| m.has_map_complete) {
        Some(cidx) => (0..=cidx).collect(),
        None => (0..metas.len()).collect(),
    };
    let base_id_set: HashSet<String> =
        base_indices.iter().map(|&i| metas[i].id.clone()).collect();
    let known_ids: HashSet<String> = metas.iter().map(|m| m.id.clone()).collect();
    let mut extra_indices: Vec<usize> = Vec::new();
    for id in load_extra_sessions(out_root, map_key) {
        if base_id_set.contains(&id) || !known_ids.contains(&id) {
            continue;
        }
        if let Some(idx) = metas
            .iter()
            .enumerate()
            .rev()
            .find(|(_, m)| m.id == id)
            .map(|(i, _)| i)
        {
            if !extra_indices.contains(&idx) {
                extra_indices.push(idx);
            }
        }
    }
    // extras 始终按时间顺序处理
    extra_indices.sort_by(|&a, &b| {
        (metas[a].start_wall_ms, metas[a].id.as_str())
            .cmp(&(metas[b].start_wall_ms, metas[b].id.as_str()))
    });
    let mut participant_indices: Vec<usize> = base_indices.clone();
    for &ei in &extra_indices {
        if !participant_indices.contains(&ei) {
            participant_indices.push(ei);
        }
    }

    // visited / any_map_complete / warnings 只统计参与场次（base + extras）
    let mut any_map_complete = false;
    let mut warnings: Vec<String> = Vec::new();
    // room -> (attempts, deaths, berry)
    let mut visited: HashMap<String, (i64, i64, bool)> = HashMap::new();
    for &i in &participant_indices {
        let m = &metas[i];
        if m.has_map_complete {
            any_map_complete = true;
        }
        let Some(cl) = &cuts[i] else { continue };
        for w in &cl.warnings {
            warnings.push(format!("{}: {}", m.id, w));
        }
        for v in &cl.visited {
            let ent = visited.entry(v.room.clone()).or_insert((0, 0, false));
            ent.0 += v.attempts.max(0);
            ent.1 += v.deaths.max(0);
            ent.2 |= v.berry;
        }
        for r in &cl.rooms {
            if r.berry {
                visited.entry(r.room.clone()).or_insert((0, 0, false)).2 = true;
            }
        }
    }

    // base 内每个房间取「成片片段清关时间最晚」的那一场（winner）；同场重复通过保留
    let mut room_session: HashMap<String, usize> = HashMap::new();
    let mut room_session_ts: HashMap<String, f64> = HashMap::new();
    for &mi in &base_indices {
        let Some(cl) = &cuts[mi] else { continue };
        for c in cl.clips.iter().filter(|c| c.in_film) {
            let ts = metas[mi].start_wall_ms as f64 + c.start * 1000.0;
            let replace = match room_session_ts.get(&c.room) {
                None => true,
                Some(prev) => ts >= *prev,
            };
            if replace {
                room_session.insert(c.room.clone(), mi);
                room_session_ts.insert(c.room.clone(), ts);
            }
        }
    }

    // base 候选池：每个房间 base winner 的该房全部 clips（含 in_film=false）
    let mut base_candidates: HashMap<String, RenderCandidate> = HashMap::new();
    for (room, &mi) in &room_session {
        let Some(cl) = &cuts[mi] else { continue };
        for c in cl.clips.iter().filter(|c| &c.room == room) {
            let rc = RenderCandidate {
                session_idx: mi,
                session_id: metas[mi].id.clone(),
                clip: c.clone(),
                abs_clear: abs_clear_ts(&metas[mi], c),
            };
            base_candidates.entry(rc.key()).or_insert(rc);
        }
    }

    // 全量候选池 = base 候选 + 所有 extras 场次全部 clips（含 berry_fail 等）
    let mut merged_candidates: HashMap<String, RenderCandidate> = base_candidates.clone();
    for &ei in &extra_indices {
        let Some(cl) = &cuts[ei] else { continue };
        for c in &cl.clips {
            let rc = RenderCandidate {
                session_idx: ei,
                session_id: metas[ei].id.clone(),
                clip: c.clone(),
                abs_clear: abs_clear_ts(&metas[ei], c),
            };
            merged_candidates.entry(rc.key()).or_insert(rc);
        }
    }

    // 旧回退顺序：base 原 in_film clips 按绝对时间（用 clip.start）排序
    let mut old_selected: Vec<(f64, usize, i64, f64, String, RenderCandidate)> = base_candidates
        .values()
        .filter(|c| c.clip.in_film)
        .map(|c| {
            let abs_ts = metas[c.session_idx].start_wall_ms as f64 + c.clip.start * 1000.0;
            let ord = c.clip.order.unwrap_or(i64::MAX);
            (
                abs_ts,
                c.session_idx,
                ord,
                c.clip.start,
                c.clip.id.clone(),
                c.clone(),
            )
        })
        .collect();
    old_selected.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(&b.2))
            .then(a.3.partial_cmp(&b.3).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.4.cmp(&b.4))
    });

    // 智能默认顺序候选：base 原 in_film=true，按 (abs_clear, session_id, 原 order) 升序
    let mut film_visits: Vec<RenderCandidate> = base_candidates
        .values()
        .filter(|c| c.clip.in_film)
        .cloned()
        .collect();
    film_visits.sort_by(|a, b| {
        a.abs_clear
            .partial_cmp(&b.abs_clear)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.session_id.cmp(&b.session_id))
            .then_with(|| {
                a.clip
                    .order
                    .unwrap_or(i64::MAX)
                    .cmp(&b.clip.order.unwrap_or(i64::MAX))
            })
            .then_with(|| {
                a.clip
                    .start
                    .partial_cmp(&b.clip.start)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.clip.id.cmp(&b.clip.id))
    });

    let render_order_path = out_root.join(map_key).join("render_order.json");
    let mut render_custom = false;
    let mut final_ids: Vec<String> = Vec::new();
    if render_order_path.exists() {
        match parse_render_order_file(&render_order_path) {
            Some(ids) => {
                render_custom = true;
                let mut seen: HashSet<String> = HashSet::new();
                for id in ids {
                    if base_candidates.contains_key(&id) && seen.insert(id.clone()) {
                        final_ids.push(id);
                    }
                }
            }
            None => {
                eprintln!(
                    "[project] 渲染顺序文件解析失败，按无文件处理: {}",
                    render_order_path.display()
                );
            }
        }
    }
    if !render_custom {
        match smart_render_order(&film_visits) {
            Some(ids) => final_ids = ids,
            None => {
                final_ids = old_selected
                    .iter()
                    .map(|x| format!("{}:{}", x.5.session_id, x.5.clip.id))
                    .collect();
            }
        }
    }
    let mut sequence: Vec<RenderCandidate> = Vec::with_capacity(final_ids.len());
    let mut seq_seen: HashSet<String> = HashSet::new();
    for id in final_ids {
        if let Some(c) = base_candidates.get(&id) {
            if seq_seen.insert(id) {
                sequence.push(c.clone());
            }
        }
    }

    // base 无候选（极端兜底）且存在 extras：extras 整体走智能/旧顺序，跳过 overlay
    let skip_overlay = !render_custom && base_candidates.is_empty() && !extra_indices.is_empty();
    if skip_overlay {
        let mut extra_visits: Vec<RenderCandidate> = Vec::new();
        for &ei in &extra_indices {
            let Some(cl) = &cuts[ei] else { continue };
            let mut fc: Vec<&CutClip> = cl.clips.iter().filter(|c| c.in_film).collect();
            if fc.is_empty() {
                fc = cl
                    .clips
                    .iter()
                    .filter(|c| c.kind == "clear" || c.kind == "heart")
                    .collect();
            }
            for c in fc {
                extra_visits.push(RenderCandidate {
                    session_idx: ei,
                    session_id: metas[ei].id.clone(),
                    clip: c.clone(),
                    abs_clear: abs_clear_ts(&metas[ei], c),
                });
            }
        }
        extra_visits.sort_by(|a, b| {
            a.abs_clear
                .partial_cmp(&b.abs_clear)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.session_id.cmp(&b.session_id))
                .then_with(|| {
                    a.clip
                        .order
                        .unwrap_or(i64::MAX)
                        .cmp(&b.clip.order.unwrap_or(i64::MAX))
                })
                .then_with(|| {
                    a.clip
                        .start
                        .partial_cmp(&b.clip.start)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| a.clip.id.cmp(&b.clip.id))
        });
        let ids = match smart_render_order(&extra_visits) {
            Some(ids) => ids,
            None => extra_visits.iter().map(|c| c.key()).collect(),
        };
        sequence.clear();
        let mut seen: HashSet<String> = HashSet::new();
        for id in ids {
            if let Some(c) = merged_candidates.get(&id) {
                if seen.insert(id) {
                    sequence.push(c.clone());
                }
            }
        }
    }

    // v3.3 §4.2 extras overlay：按时间顺序逐片按房间/出入口配对替换槽位；
    // 配对槽位位置不变，新房间按 entry 插入，无匹配追加末尾。
    if !skip_overlay {
        let mut used_slots: HashSet<usize> = HashSet::new();
        for &ei in &extra_indices {
            let Some(cl) = &cuts[ei] else { continue };
            let meta = &metas[ei];
            let mut film_clips: Vec<&CutClip> = cl.clips.iter().filter(|c| c.in_film).collect();
            if film_clips.is_empty() {
                film_clips = cl
                    .clips
                    .iter()
                    .filter(|c| c.kind == "clear" || c.kind == "heart")
                    .collect();
            }
            film_clips.sort_by(|a, b| {
                let at = a.clear_ts.unwrap_or(a.start);
                let bt = b.clear_ts.unwrap_or(b.start);
                at.partial_cmp(&bt)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| {
                        a.start
                            .partial_cmp(&b.start)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| {
                        a.order
                            .unwrap_or(i64::MAX)
                            .cmp(&b.order.unwrap_or(i64::MAX))
                    })
                    .then_with(|| a.id.cmp(&b.id))
            });
            for c in film_clips {
                let new_cand = RenderCandidate {
                    session_idx: ei,
                    session_id: meta.id.clone(),
                    clip: c.clone(),
                    abs_clear: abs_clear_ts(meta, c),
                };
                let room_unused: Vec<usize> = sequence
                    .iter()
                    .enumerate()
                    .filter(|(i, s)| !used_slots.contains(i) && s.clip.room == c.room)
                    .map(|(i, _)| i)
                    .collect();
                // a. exit 相等（双方非空）且 entry 相等或任一方为空 → 最后一个
                let mut pick: Option<usize> = None;
                if c.exit.is_some() {
                    pick = room_unused.iter().rev().copied().find(|&idx| {
                        let sc = &sequence[idx].clip;
                        sc.exit.is_some()
                            && sc.exit == c.exit
                            && (sc.entry == c.entry
                                || sc.entry.is_none()
                                || c.entry.is_none())
                    });
                }
                // b. entry 非空相等 → 最后一个
                if pick.is_none() && c.entry.is_some() {
                    pick = room_unused.iter().rev().copied().find(|&idx| {
                        let sc = &sequence[idx].clip;
                        sc.entry.is_some() && sc.entry == c.entry
                    });
                }
                // c. 该房未配对槽恰好 1 个；d. 否则该房最后一个未配对槽
                if pick.is_none() && !room_unused.is_empty() {
                    pick = Some(*room_unused.last().unwrap());
                }
                match pick {
                    Some(idx) => {
                        sequence[idx] = new_cand;
                        used_slots.insert(idx);
                    }
                    None => {
                        // e. 插入：entry 非空 → 最后一个同 entry 房之后；否则末尾
                        let mut insert_at = sequence.len();
                        if let Some(entry) = &c.entry {
                            if let Some(j) = sequence.iter().rposition(|s| &s.clip.room == entry) {
                                insert_at = j + 1;
                            }
                        }
                        sequence.insert(insert_at, new_cand);
                        let mut shifted: HashSet<usize> = HashSet::new();
                        for u in used_slots.drain() {
                            shifted.insert(if u >= insert_at { u + 1 } else { u });
                        }
                        shifted.insert(insert_at);
                        used_slots = shifted;
                    }
                }
            }
        }
    }

    let chain: Vec<String> = sequence.iter().map(|c| c.clip.room.clone()).collect();
    // 旧 cutlist / 无 respawn_point 的账本 route 为空：按契约保持 visits=[]，
    // 前端会降级到旧的 buildRoute 单线（有真实坐标的进度节点才用 visits）。
    let visits: Vec<Visit> = sequence
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.clip.route.is_empty())
        .map(|(i, c)| Visit {
            room: c.clip.room.clone(),
            order: Some(i as i64),
            status: "done".to_string(),
            nodes: c.clip.route.clone(),
            spliced: c.clip.spliced,
            pieces: if c.clip.pieces.is_empty() { 1 } else { c.clip.pieces.len() as i64 },
        })
        .collect();
    let mut first_order: HashMap<String, i64> = HashMap::new();
    for (i, room) in chain.iter().enumerate() {
        first_order.entry(room.clone()).or_insert(i as i64);
    }
    let last_room = chain.last().cloned();
    let forward_path = forward_path_from_chain(&chain);
    let mut order_by_id: HashMap<String, i64> = HashMap::new();
    for (i, c) in sequence.iter().enumerate() {
        order_by_id.entry(c.key()).or_insert(i as i64);
    }
    let mut first_plain_by_room: HashMap<String, String> = HashMap::new();
    for c in &sequence {
        if c.clip.kind == "clear" && !c.clip.berry {
            first_plain_by_room
                .entry(c.clip.room.clone())
                .or_insert_with(|| c.key());
        }
    }

    // 每房候选池：base winner 该房全部 clips + 各 extra 场次该房全部 clips（复合 id 去重）
    let mut room_candidates: HashMap<String, Vec<(usize, CutClip)>> = HashMap::new();
    let mut cand_seen: HashSet<String> = HashSet::new();
    for (room, &mi) in &room_session {
        if let Some(cl) = &cuts[mi] {
            for c in cl.clips.iter().filter(|c| &c.room == room) {
                let key = format!("{}:{}", metas[mi].id, c.id);
                if cand_seen.insert(key) {
                    room_candidates
                        .entry(room.clone())
                        .or_default()
                        .push((mi, c.clone()));
                }
            }
        }
    }
    for &ei in &extra_indices {
        if let Some(cl) = &cuts[ei] {
            for c in &cl.clips {
                let key = format!("{}:{}", metas[ei].id, c.id);
                if cand_seen.insert(key) {
                    room_candidates
                        .entry(c.room.clone())
                        .or_default()
                        .push((ei, c.clone()));
                }
            }
        }
    }
    // 每房统计 CutRoom：优先 base winner 的 CutRoom，否则 extras 中该房最后一个
    let mut base_cutrooms: HashMap<String, CutRoom> = HashMap::new();
    for (room, &mi) in &room_session {
        if let Some(cl) = &cuts[mi] {
            if let Some(r) = cl.rooms.iter().find(|r| &r.room == room) {
                base_cutrooms.insert(room.clone(), r.clone());
            }
        }
    }
    let mut room_win_room: HashMap<String, CutRoom> = base_cutrooms.clone();
    for &ei in &extra_indices {
        if let Some(cl) = &cuts[ei] {
            for r in &cl.rooms {
                if !base_cutrooms.contains_key(&r.room) {
                    room_win_room.insert(r.room.clone(), r.clone());
                }
            }
        }
    }

    // 房间全集 = map.json 全集 + cutlist/visited/候选池里额外出现的房间
    let extra_names: Vec<String> = room_candidates
        .keys()
        .chain(visited.keys())
        .chain(room_win_room.keys())
        .chain(room_session.keys())
        .cloned()
        .collect();
    for name in extra_names {
        if !bounds_idx.contains_key(&name) {
            bounds_idx.insert(name.clone(), room_bounds.len());
            room_bounds.push((name, Bounds::default()));
        }
    }

    let mut rooms: Vec<ProjectRoom> = Vec::with_capacity(room_bounds.len());
    for (name, b) in &room_bounds {
        let mut clips_out: Vec<RoomClip> = Vec::new();
        let room_spawns_list = room_spawns.get(name).cloned().unwrap_or_default();
        let winner_room: Option<&CutRoom> = room_win_room.get(name);
        let mut has_heart_clip = false;
        let mut main_url: Option<String> = None;
        let mut room_berry = visited.get(name).map(|v| v.2).unwrap_or(false);

        let mut cands: Vec<(usize, CutClip)> = room_candidates
            .get(name)
            .cloned()
            .unwrap_or_default();
        cands.sort_by(|a, b| {
            clip_sort_key(&a.1)
                .partial_cmp(&clip_sort_key(&b.1))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let cleared = !cands.is_empty();

        if cleared {
            let mut seen_plain_unselected = false;
            for (mi, c) in &cands {
                let sid = metas[*mi].id.clone();
                let composite = format!("{}:{}", sid, c.id);
                let eff_order = order_by_id.get(&composite).copied();
                let in_seq = eff_order.is_some();
                room_berry |= c.berry;
                if in_seq && c.kind == "heart" {
                    has_heart_clip = true;
                }
                let url = c.clip.as_ref().map(|p| {
                    format!("/files/{}/{}/{}", map_key, sid, p.trim_start_matches('/'))
                });
                let label = if in_seq {
                    let is_first = first_plain_by_room
                        .get(name)
                        .map(|id| id == &composite)
                        .unwrap_or(false);
                    clip_label_selected(c, is_first)
                } else {
                    clip_label(c, &mut seen_plain_unselected)
                };
                clips_out.push(RoomClip {
                    id: composite,
                    kind: c.kind.clone(),
                    label,
                    url,
                    start: c.start,
                    end: c.end,
                    order: eff_order,
                    in_film: in_seq,
                    berry: c.berry,
                    entry: c.entry.clone(),
                    exit: c.exit.clone(),
                    route: c.route.clone(),
                    pieces: c.pieces.clone(),
                    spliced: c.spliced,
                    checkpoint_count: c.checkpoint_count,
                });
            }
            let main = cands
                .iter()
                .find(|(mi, c)| {
                    order_by_id.contains_key(&format!("{}:{}", metas[*mi].id, c.id)) && c.berry
                })
                .or_else(|| {
                    cands.iter().find(|(mi, c)| {
                        order_by_id.contains_key(&format!("{}:{}", metas[*mi].id, c.id))
                    })
                });
            main_url = main.and_then(|(mi, c)| {
                let sid = &metas[*mi].id;
                c.clip
                    .as_ref()
                    .map(|p| format!("/files/{}/{}/{}", map_key, sid, p.trim_start_matches('/')))
            });
        }

        if cleared {
            let (att, dea) = match winner_room {
                Some(r) => (r.attempts, r.deaths),
                None => visited.get(name).map(|v| (v.0, v.1)).unwrap_or((0, 0)),
            };
            let heart = has_heart_clip
                || winner_room.map(|r| r.complete_heart).unwrap_or(false)
                || (Some(name) == last_room.as_ref() && any_map_complete);
            rooms.push(ProjectRoom {
                name: name.clone(),
                bounds: *b,
                state: "cleared".to_string(),
                attempts: att,
                deaths: dea,
                order: first_order.get(name).copied(),
                heart,
                clip_url: main_url,
                berry: room_berry,
                clips: clips_out,
                spawns: room_spawns_list.clone(),
            });
        } else if let Some((att, dea, _b)) = visited.get(name) {
            if *att > 0 || *dea > 0 {
                rooms.push(ProjectRoom {
                    name: name.clone(),
                    bounds: *b,
                    state: "tried".to_string(),
                    attempts: *att,
                    deaths: *dea,
                    order: None,
                    heart: false,
                    clip_url: None,
                    berry: room_berry,
                    clips: clips_out,
                    spawns: room_spawns_list,
                });
            } else {
                rooms.push(ProjectRoom {
                    name: name.clone(),
                    bounds: *b,
                    state: "unvisited".to_string(),
                    attempts: 0,
                    deaths: 0,
                    order: None,
                    heart: false,
                    clip_url: None,
                    berry: room_berry,
                    clips: clips_out,
                    spawns: room_spawns_list,
                });
            }
        } else {
            rooms.push(ProjectRoom {
                name: name.clone(),
                bounds: *b,
                state: "unvisited".to_string(),
                attempts: 0,
                deaths: 0,
                order: None,
                heart: false,
                clip_url: None,
                berry: room_berry,
                clips: clips_out,
                spawns: room_spawns_list,
            });
        }
    }

    let sessions: Vec<String> = metas.iter().map(|m| m.id.clone()).collect();
    Ok(ProjectView {
        map_key: Some(map_key.to_string()),
        title: Some(latest.title.clone()),
        area_sid: Some(latest.area_sid.clone()),
        mode: Some(latest.mode),
        map: proj_map,
        rooms,
        chain,
        visits,
        sessions,
        warnings,
        forward_path,
        render_custom,
    })
}

// ---------------------------------------------------------------------------
// 与 Shared 协作
// ---------------------------------------------------------------------------

pub async fn refresh_sessions(shared: &Arc<Shared>) {
    let out_root = shared.out_root();
    let mut metas = scan_metas(&out_root);
    // 按 map_key 计算 base/extras 角色（只算一次）
    let map_keys: HashSet<String> = metas.iter().map(|m| m.map_key.clone()).collect();
    let mut roles: HashMap<String, (HashSet<String>, HashSet<String>)> = HashMap::new();
    for mk in map_keys {
        roles.insert(mk.clone(), roles_from_metas(&metas, &out_root, &mk));
    }
    metas.sort_by(|a, b| b.start_wall_ms.cmp(&a.start_wall_ms).then(b.id.cmp(&a.id)));
    let list: Vec<SessionSummary> = metas
        .iter()
        .map(|m| {
            let mut s = m.summary();
            s.has_cutlist = m.dir.join("cutlist.json").is_file();
            s.analyzing = shared.is_analyzing(&m.dir);
            s.analyze_error = if s.has_cutlist {
                None
            } else {
                shared.analyze_error(&m.dir)
            };
            if let Some((base_ids, extra_ids)) = roles.get(&m.map_key) {
                s.merged = extra_ids.contains(&m.id);
                s.isolated = !base_ids.contains(&m.id) && !s.merged;
            }
            s
        })
        .collect();
    let settings = shared.settings_view().await;
    shared
        .with_state(|s| {
            s.session_list = list;
            s.settings = settings;
        })
        .await;
}

pub async fn rebuild_project(shared: &Arc<Shared>, map_key: &str) -> Result<ProjectView, String> {
    let out_root = shared.out_root();
    let proj = build_project_for(&out_root, map_key)?;
    let sel_room = { shared.state.read().await.selection.room.clone() };
    let sel_ok = match &sel_room {
        Some(r) => proj.rooms.iter().any(|x| &x.name == r),
        None => true,
    };
    let p2 = proj.clone();
    shared
        .with_state(|s| {
            s.project = p2;
            if !sel_ok {
                s.selection.room = None;
                s.player = PlayerState::default();
            }
        })
        .await;
    Ok(proj)
}

/// 启动时从磁盘恢复最近场次的项目（带 clips/clip_url/visits），
/// 避免空闲态/首次打开控制台时 project 为空或停留在 live 快照。
pub async fn load_latest_project(shared: &Arc<Shared>) {
    let out_root = shared.out_root();
    let metas = scan_metas(&out_root);
    let chosen = metas
        .iter()
        .rev()
        .find(|m| m.dir.join("cutlist.json").is_file())
        .or_else(|| metas.last());
    let Some(meta) = chosen else {
        return;
    };
    if let Err(e) = rebuild_project(shared, &meta.map_key).await {
        eprintln!("[project] 启动恢复项目失败 {}: {e}", meta.map_key);
    }
}

pub async fn refresh_project_if_current(shared: &Arc<Shared>, map_key: &str) {
    let cur = { shared.state.read().await.project.map_key.clone() };
    // 当前没选中任何项目时（刚开控制台录第一张图）：自动切到刚分析完成的这张图。
    if cur.is_none() || cur.as_deref() == Some(map_key) {
        if cur.is_none() {
            shared
                .with_state(|s| {
                    s.selection.room = None;
                    s.player = PlayerState::default();
                })
                .await;
        }
        if let Err(e) = rebuild_project(shared, map_key).await {
            eprintln!("[project] 刷新失败 {map_key}: {e}");
        }
    }
}

fn arg_str(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| format!("缺少参数: {key}"))
}

pub async fn select_project(shared: &Arc<Shared>, args: &Value) -> Result<Value, String> {
    let map_key = arg_str(args, "map_key")?;
    shared
        .with_state(|s| {
            s.selection.room = None;
            s.player = PlayerState::default();
        })
        .await;
    let proj = rebuild_project(shared, &map_key).await?;
    serde_json::to_value(proj).map_err(|e| e.to_string())
}

pub async fn open_session(shared: &Arc<Shared>, args: &Value) -> Result<Value, String> {
    let id = arg_str(args, "id")?;
    let out_root = shared.out_root();
    let metas = scan_metas(&out_root);
    let meta = metas
        .into_iter()
        .filter(|m| m.id == id)
        .max_by_key(|m| m.start_wall_ms)
        .ok_or_else(|| format!("找不到场次: {id}"))?;
    shared
        .with_state(|s| {
            s.selection.room = None;
            s.player = PlayerState::default();
        })
        .await;
    let proj = rebuild_project(shared, &meta.map_key).await?;
    serde_json::to_value(proj).map_err(|e| e.to_string())
}

pub async fn select_room(shared: &Arc<Shared>, args: &Value) -> Result<Value, String> {
    let room = arg_str(args, "room")?;
    let clip_id = args
        .get("clip")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    let target = {
        let s = shared.state.read().await;
        s.project.rooms.iter().find(|r| r.name == room).cloned()
    };
    let Some(pr) = target else {
        return Err(format!("房间不存在: {room}"));
    };
    let url = match clip_id {
        Some(cid) => {
            let clip = pr
                .clips
                .iter()
                .find(|c| c.id == cid)
                .ok_or_else(|| format!("片段不存在: {room} / {cid}"))?;
            clip.url.clone()
        }
        None => pr.clip_url.clone(),
    };
    let player = PlayerState {
        room: Some(room.clone()),
        url,
        playing: false,
        duration: 0.0,
        time: 0.0,
    };
    let p2 = player.clone();
    shared
        .with_state(|s| {
            s.selection.room = Some(room.clone());
            s.player = p2;
        })
        .await;
    serde_json::to_value(player).map_err(|e| e.to_string())
}

pub async fn deselect_room(shared: &Arc<Shared>) -> Result<Value, String> {
    shared
        .with_state(|s| {
            s.selection.room = None;
            s.player = PlayerState::default();
        })
        .await;
    let p = shared.state.read().await.player.clone();
    serde_json::to_value(p).map_err(|e| e.to_string())
}

pub async fn player_command(shared: &Arc<Shared>, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "player.play" => {
            let has = { shared.state.read().await.player.url.is_some() };
            if !has {
                return Err("未选中可播放的片段".to_string());
            }
            shared.with_state(|s| s.player.playing = true).await;
        }
        "player.pause" => {
            shared.with_state(|s| s.player.playing = false).await;
        }
        "player.toggle" => {
            let has = { shared.state.read().await.player.url.is_some() };
            if !has {
                return Err("未选中可播放的片段".to_string());
            }
            shared.with_state(|s| s.player.playing = !s.player.playing).await;
        }
        "player.seek" => {
            let t = args
                .get("time")
                .or_else(|| args.get("sec"))
                .and_then(|v| v.as_f64())
                .ok_or_else(|| "缺少参数: time".to_string())?;
            shared.with_state(|s| s.player.time = t).await;
        }
        _ => return Err(format!("未知播放器命令: {name}")),
    }
    let p = shared.state.read().await.player.clone();
    serde_json::to_value(p).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// cut.py 子进程
// ---------------------------------------------------------------------------

/// 秒数格式化：不使用科学计数法（如 1、0.5、1.25）。
fn format_seconds(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        let s = v.to_string();
        if s.contains('e') || s.contains('E') {
            format!("{:.6}", v).trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s
        }
    }
}

fn tail_msg(out: &str, err: &str) -> String {
    let e = err.trim();
    let o = out.trim();
    let raw = if !e.is_empty() {
        e.to_string()
    } else if !o.is_empty() {
        o.to_string()
    } else {
        "无输出".to_string()
    };
    tail_chars(&raw, 400)
}

/// 运行 `python cut.py <args...>`，返回 (是否成功, stdout, stderr)。
pub async fn run_cut(
    shared: &Arc<Shared>,
    args: &[String],
    dur: Duration,
) -> Result<(bool, String, String), String> {
    let mut cmd = tokio::process::Command::new(&shared.cfg.python);
    cmd.arg(&shared.cfg.cut_py)
        .args(args)
        .current_dir(&shared.cfg.project_root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = tokio::time::timeout(dur, cmd.output())
        .await
        .map_err(|_| format!("cut.py 超时 ({}s): {}", dur.as_secs(), shared.cfg.cut_py.display()))?
        .map_err(|e| format!("无法启动 cut.py ({}): {e}", shared.cfg.cut_py.display()))?;
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    ))
}

/// 停录后异步跑 analyze；完成后刷新 session.json 元数据、session_list 与当前 project。
/// 同一场次目录已在分析中则直接返回；失败等 3 秒重试 1 次（共最多 2 次）。
pub fn spawn_analyze(shared: Arc<Shared>, session_dir: PathBuf, map_key: String) {
    if !shared.begin_analyze(&session_dir) {
        return;
    }
    tokio::spawn(async move {
        let t0 = std::time::Instant::now();
        let mut last_err = String::new();
        let mut ok = false;
        let dir_str = session_dir.to_string_lossy().to_string();
        let args = vec!["analyze".to_string(), dir_str.clone()];
        let timeout = Duration::from_secs(6 * 3600);
        for attempt in 0..2u32 {
            shared.log(&format!("analyze 开始 {} (第{}次)", dir_str, attempt + 1));
            let res = {
                // 与即时切片互斥；失败重试的 sleep 不持锁（每次 attempt 各自拿 gate）
                let _gate = shared.live_clip_gate.lock().await;
                let res = run_cut(&shared, &args, timeout).await;
                if let Ok((true, _, err)) = &res {
                    if !err.trim().is_empty() {
                        shared.log(&format!(
                            "analyze stderr {}: {}",
                            dir_str,
                            tail_chars(err.trim(), 300)
                        ));
                    }
                    update_session_meta_from_dir(&session_dir);
                    shared.set_analyze_error(&session_dir, None);
                    shared.end_analyze(&session_dir);
                    shared.log(&format!(
                        "analyze ok {} in {:.1}s",
                        dir_str,
                        t0.elapsed().as_secs_f64()
                    ));
                    refresh_sessions(&shared).await;
                    refresh_project_if_current(&shared, &map_key).await;
                }
                res
            };
            match res {
                Ok((true, _out, _err)) => {
                    ok = true;
                    break;
                }
                Ok((false, out, err)) => {
                    last_err = tail_msg(&out, &err);
                    shared.log(&format!(
                        "analyze 失败(第{}次) {}: {}",
                        attempt + 1,
                        dir_str,
                        last_err
                    ));
                }
                Err(e) => {
                    last_err = e;
                    shared.log(&format!(
                        "analyze 失败(第{}次) {}: {}",
                        attempt + 1,
                        dir_str,
                        last_err
                    ));
                }
            }
            if attempt == 0 {
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
        if !ok {
            shared.end_analyze(&session_dir);
            shared.set_analyze_error(&session_dir, Some(last_err.clone()));
            shared.log(&format!("analyze 最终失败 {}: {}", dir_str, last_err));
            refresh_sessions(&shared).await;
            shared.touch();
        }
    });
}

/// 找 live 场次的 raw 录像：优先 live.raw_path（若仍是文件），否则扫 `<out_root>/raw/`
/// 下 mtime >= start_wall_ms-5000 的最新 `.mkv`。
pub fn find_live_raw(out_root: &Path, live: &LiveSession) -> Option<PathBuf> {
    if let Some(rp) = &live.raw_path {
        let p = PathBuf::from(rp);
        if p.is_file() {
            return Some(p);
        }
    }
    let threshold = live.start_wall_ms.saturating_sub(5000);
    let mut best: Option<(u64, PathBuf)> = None;
    if let Ok(rd) = fs::read_dir(out_root.join("raw")) {
        for ent in rd.flatten() {
            let p = ent.path();
            if !p.is_file() {
                continue;
            }
            let is_mkv = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("mkv"))
                .unwrap_or(false);
            if !is_mkv {
                continue;
            }
            let mt = file_mtime_ms(&p);
            if mt < threshold {
                continue;
            }
            if best.as_ref().map_or(true, |(bm, bp)| mt > *bm || (mt == *bm && p > *bp)) {
                best = Some((mt, p));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// 即时切片 worker：收到 trigger 后等 1.2s（等 OBS flush/事件落盘），确认仍同一 live 场次，
/// 找 raw 并加锁调用 `cut.py live-clip <session_dir> --raw <raw>`。
pub async fn live_clip_loop(
    shared: Arc<Shared>,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<LiveTrigger>,
) {
    while let Some(trigger) = rx.recv().await {
        // 触发时先捕获 live 场次：即使 1.2 秒等待期间刚好停录（live 清空），
        // 仍允许把刚过关的最后房间切完（停录全量 analyze 与这里用同一把 gate 串行）。
        let live = {
            shared
                .live
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        };
        let Some(live) = live else { continue };
        if live.session_dir != trigger.session_dir {
            continue;
        }
        tokio::time::sleep(Duration::from_millis(1200)).await;
        // 若等待期间又开了新场次（另一个 session_dir），丢弃旧 trigger，避免写错目录
        let now_live = {
            shared
                .live
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        };
        if let Some(other) = &now_live {
            if other.session_dir != live.session_dir {
                continue;
            }
        }
        let _g = shared.live_clip_gate.lock().await;
        // 拿锁后再确认：只允许同一场次仍 live，或已停录（live=None）
        let cur_live = {
            shared
                .live
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        };
        if let Some(other) = &cur_live {
            if other.session_dir != live.session_dir {
                continue;
            }
        }
        let out_root = shared.out_root();
        // 停录后 raw 可能已被 move 成 master.mkv：fallback 用 master
        let raw = find_live_raw(&out_root, &live).or_else(|| {
            let m = live.session_dir.join("master.mkv");
            if m.is_file() { Some(m) } else { None }
        });
        let Some(raw) = raw else {
            shared.log(&format!(
                "live-clip 跳过：找不到 raw 录像 room={} {}",
                trigger.room.as_deref().unwrap_or("?"),
                live.session_dir.display()
            ));
            continue;
        };
        let dir_str = live.session_dir.to_string_lossy().to_string();
        let raw_str = raw.to_string_lossy().to_string();
        let args = vec![
            "live-clip".to_string(),
            dir_str.clone(),
            "--raw".to_string(),
            raw_str,
        ];
        let room = trigger.room.as_deref().unwrap_or("?");
        match run_cut(&shared, &args, Duration::from_secs(300)).await {
            Ok((true, _out, _err)) => {
                shared.log(&format!("live-clip ok {} {}", room, dir_str));
            }
            Ok((false, out, err)) => {
                shared.log(&format!(
                    "live-clip 失败 {} {}: {}",
                    room,
                    dir_str,
                    tail_msg(&out, &err)
                ));
            }
            Err(e) => {
                shared.log(&format!("live-clip 失败 {} {}: {}", room, dir_str, e));
            }
        }
    }
}

/// 查找场次目录里的成片文件：优先 film.mp4，其次 film*.mp4。
pub fn find_film_file(dir: &Path) -> Option<PathBuf> {
    let primary = dir.join("film.mp4");
    if primary.is_file() {
        return Some(primary);
    }
    let mut best: Option<(u64, PathBuf)> = None;
    if let Ok(rd) = fs::read_dir(dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if !p.is_file() {
                continue;
            }
            let name = ent.file_name().to_string_lossy().to_ascii_lowercase();
            if name.starts_with("film") && name.ends_with(".mp4") {
                let mt = file_mtime_ms(&p);
                if best.as_ref().map_or(true, |(m, _)| mt > *m) {
                    best = Some((mt, p));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

// ---------------------------------------------------------------------------
// export.film / session.analyze
// ---------------------------------------------------------------------------

pub async fn start_export(shared: &Arc<Shared>, args: &Value) -> Result<Value, String> {
    {
        let s = shared.state.read().await;
        if s.export.status == "running" {
            return Err("已有导出任务在运行".to_string());
        }
    }
    let metas = scan_metas(&shared.cfg.out_root);
    let main_meta: SessionMeta = if let Some(id) = args.get("session_id").and_then(|v| v.as_str()) {
        metas
            .iter()
            .filter(|m| m.id == id)
            .max_by_key(|m| m.start_wall_ms)
            .cloned()
            .ok_or_else(|| format!("找不到场次: {id}"))?
    } else {
        let proj_key = { shared.state.read().await.project.map_key.clone() };
        let pick = |only_stopped: bool, only_proj: bool| -> Option<SessionMeta> {
            metas
                .iter()
                .filter(|m| {
                    (!only_stopped || m.status == "stopped")
                        && (!only_proj || proj_key.as_deref() == Some(m.map_key.as_str()))
                })
                .max_by_key(|m| m.start_wall_ms)
                .cloned()
        };
        pick(true, true)
            .or_else(|| pick(true, false))
            .or_else(|| pick(false, false))
            .ok_or_else(|| "没有可导出的场次".to_string())?
    };

    if main_meta.status == "recording" {
        return Err("该场次正在录制，停录后再导出".to_string());
    }
    let mut others: Vec<SessionMeta> = metas
        .iter()
        .filter(|m| {
            m.map_key == main_meta.map_key
                && m.status == "stopped"
                && !(m.id == main_meta.id && m.dir == main_meta.dir)
        })
        .cloned()
        .collect();
    others.sort_by_key(|m| m.start_wall_ms);

    let fade = args.get("fade_frames").and_then(|v| v.as_i64()).unwrap_or(0).max(0);
    let partial = args.get("partial").and_then(|v| v.as_bool()).unwrap_or(false);
    let retry_hold: Option<f64> = match args.get("retry_hold") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let x = v
                .as_f64()
                .ok_or_else(|| "retry_hold 必须是数字（秒）".to_string())?;
            if !x.is_finite() || x < 0.0 {
                return Err("retry_hold 必须 >= 0".to_string());
            }
            Some(x)
        }
    };

    let mut cmd_args: Vec<String> = vec![
        "export".to_string(),
        main_meta.dir.to_string_lossy().to_string(),
        "--fade".to_string(),
        fade.to_string(),
    ];
    if let Some(rh) = retry_hold {
        cmd_args.push("--retry-hold".to_string());
        cmd_args.push(format_seconds(rh));
    }
    if partial {
        cmd_args.push("--partial".to_string());
    }
    if !others.is_empty() {
        cmd_args.push("--sessions".to_string());
        for o in &others {
            cmd_args.push(o.dir.to_string_lossy().to_string());
        }
    }
    let mut render_order_tmp: Option<PathBuf> = None;
    {
        let st = shared.state.read().await;
        if st.project.map_key.as_deref() == Some(main_meta.map_key.as_str()) {
            let pairs = collect_render_order(&st.project);
            if pairs.is_empty() {
                return Err("渲染顺序为空，无法生成成片".to_string());
            }
            let path = write_temp_render_order(&pairs)?;
            cmd_args.push("--render-order-file".to_string());
            cmd_args.push(path.to_string_lossy().to_string());
            render_order_tmp = Some(path);
        }
    }

    shared
        .with_state(|s| {
            s.export = ExportState {
                status: "running".to_string(),
                progress: 0.05,
                message: format!("导出中：{} ({})", main_meta.id, main_meta.title),
                output: None,
                error: None,
            };
        })
        .await;

    let shared2 = shared.clone();
    let main_dir = main_meta.dir.clone();
    let map_key = main_meta.map_key.clone();
    tokio::spawn(async move {
        let res = run_cut(&shared2, &cmd_args, Duration::from_secs(1800)).await;
        if let Some(p) = &render_order_tmp {
            let _ = fs::remove_file(p);
        }
        match res {
            Ok((true, _out, _err)) => {
                update_session_meta_from_dir(&main_dir);
                let film = find_film_file(&main_dir);
                let output = film.map(|p| p.to_string_lossy().to_string());
                let msg = match &output {
                    Some(p) => format!("导出完成: {p}"),
                    None => "cut.py 退出成功，但未找到 film.mp4".to_string(),
                };
                shared2
                    .with_state(|s| {
                        s.export = ExportState {
                            status: "done".to_string(),
                            progress: 1.0,
                            message: msg,
                            output,
                            error: None,
                        };
                    })
                    .await;
                refresh_sessions(&shared2).await;
                refresh_project_if_current(&shared2, &map_key).await;
            }
            Ok((false, out, err)) => {
                let m = tail_msg(&out, &err);
                shared2
                    .with_state(|s| {
                        s.export = ExportState {
                            status: "error".to_string(),
                            progress: 0.0,
                            message: "导出失败".to_string(),
                            output: None,
                            error: Some(m),
                        };
                    })
                    .await;
            }
            Err(e) => {
                shared2
                    .with_state(|s| {
                        s.export = ExportState {
                            status: "error".to_string(),
                            progress: 0.0,
                            message: "导出失败".to_string(),
                            output: None,
                            error: Some(e),
                        };
                    })
                    .await;
            }
        }
    });

    let e = shared.state.read().await.export.clone();
    serde_json::to_value(e).map_err(|e| e.to_string())
}

pub async fn analyze_session(shared: &Arc<Shared>, args: &Value) -> Result<Value, String> {
    let out_root = shared.out_root();
    let metas = scan_metas(&out_root);
    let meta: SessionMeta = if let Some(id) = args.get("id").and_then(|v| v.as_str()) {
        metas
            .iter()
            .filter(|m| m.id == id)
            .max_by_key(|m| m.start_wall_ms)
            .cloned()
            .ok_or_else(|| format!("找不到场次: {id}"))?
    } else {
        let proj_key = { shared.state.read().await.project.map_key.clone() };
        metas
            .iter()
            .filter(|m| proj_key.as_deref().map_or(true, |k| m.map_key == k))
            .max_by_key(|m| m.start_wall_ms)
            .cloned()
            .ok_or_else(|| "没有可分析的场次".to_string())?
    };

    let cmd_args = vec!["analyze".to_string(), meta.dir.to_string_lossy().to_string()];
    if shared.is_analyzing(&meta.dir) || !shared.begin_analyze(&meta.dir) {
        return Err("该场次正在分析中".to_string());
    }
    let t0 = std::time::Instant::now();
    // 与即时切片互斥（整段 analyze + 更新期间持锁，返回时释放）
    let _gate = shared.live_clip_gate.lock().await;
    let run = run_cut(shared, &cmd_args, Duration::from_secs(6 * 3600)).await;
    shared.end_analyze(&meta.dir);
    match run {
        Ok((true, _out, err)) => {
            if !err.trim().is_empty() {
                shared.log(&format!(
                    "analyze stderr {}: {}",
                    meta.dir.display(),
                    tail_chars(err.trim(), 300)
                ));
            }
            update_session_meta_from_dir(&meta.dir);
            shared.set_analyze_error(&meta.dir, None);
            shared.log(&format!(
                "analyze ok {} in {:.1}s",
                meta.dir.display(),
                t0.elapsed().as_secs_f64()
            ));
            refresh_sessions(shared).await;
            refresh_project_if_current(shared, &meta.map_key).await;
            let (rooms, warns) = read_cutlist_counts(&meta.dir);
            Ok(json!({
                "session_id": meta.id,
                "map_key": meta.map_key,
                "rooms": rooms,
                "warnings": warns,
            }))
        }
        Ok((false, out, err)) => {
            let reason = format!("cut.py analyze 失败: {}", tail_msg(&out, &err));
            shared.set_analyze_error(&meta.dir, Some(reason.clone()));
            shared.log(&format!("analyze 失败 {}: {}", meta.dir.display(), reason));
            refresh_sessions(shared).await;
            Err(reason)
        }
        Err(e) => {
            shared.set_analyze_error(&meta.dir, Some(e.clone()));
            shared.log(&format!("analyze 失败 {}: {}", meta.dir.display(), e));
            refresh_sessions(shared).await;
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------------
// rooms.delete / project.delete
// ---------------------------------------------------------------------------

fn valid_map_key(s: &str) -> bool {
    if s.is_empty() || s == "." || s == ".." || s.contains("..") {
        return false;
    }
    s.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

/// 只允许 `<session_dir>/clips/` 下的相对路径，拒绝绝对路径、`..`、反斜杠、盘符。
fn safe_clip_path(session_dir: &Path, rel: &str) -> Option<PathBuf> {
    if rel.is_empty()
        || rel.contains('\\')
        || rel.contains('\0')
        || rel.contains(':')
        || rel.starts_with('/')
    {
        return None;
    }
    let mut comps = Path::new(rel).components();
    match comps.next()? {
        std::path::Component::Normal(c) if c == "clips" => {}
        _ => return None,
    }
    let mut out = session_dir.join("clips");
    let mut has_file = false;
    for comp in comps {
        match comp {
            std::path::Component::Normal(part) => {
                out.push(part);
                has_file = true;
            }
            _ => return None,
        }
    }
    if !has_file {
        return None;
    }
    Some(out)
}

fn parse_opt_map_key(args: &Value) -> Option<String> {
    match args.get("map_key") {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

pub async fn delete_room(shared: &Arc<Shared>, args: &Value) -> Result<Value, String> {
    let room = arg_str(args, "room")?;
    let map_key = match parse_opt_map_key(args) {
        Some(k) => k,
        None => {
            shared
                .state
                .read()
                .await
                .project
                .map_key
                .clone()
                .ok_or_else(|| "缺少参数: map_key".to_string())?
        }
    };
    if !valid_map_key(&map_key) {
        return Err(format!("非法 map_key: {map_key}"));
    }
    let out_root = shared.out_root();
    let map_dir = out_root.join(&map_key);
    if !map_dir.is_dir() {
        return Err(format!("找不到该地图的输出目录: {map_key}"));
    }
    if shared.state.read().await.recorder.state == "recording" {
        return Err("录制中不能删除房间".to_string());
    }
    {
        let s = shared.state.read().await;
        if !s.project.rooms.iter().any(|r| r.name == room) {
            return Err(format!("房间不存在: {room}"));
        }
    }

    let mut sessions_touched = 0usize;
    let mut files_removed = 0usize;
    let Ok(rd) = fs::read_dir(&map_dir) else {
        return Err("该房间当前没有可删除的片段记录".to_string());
    };
    for ent in rd.flatten() {
        let dir = ent.path();
        if !dir.is_dir() {
            continue;
        }
        let cl_path = dir.join("cutlist.json");
        if !cl_path.is_file() {
            continue;
        }
        let Ok(text) = fs::read_to_string(&cl_path) else {
            continue;
        };
        let Ok(mut v) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let mut removed_any = false;
        let mut clip_paths: Vec<String> = Vec::new();
        for key in ["clips", "segments", "rooms", "visited"] {
            let Some(arr) = v.get_mut(key).and_then(|x| x.as_array_mut()) else {
                continue;
            };
            let old = std::mem::take(arr);
            for item in old {
                let item_room = item
                    .get("room")
                    .or_else(|| if key == "visited" { item.get("name") } else { None })
                    .and_then(|x| x.as_str())
                    .unwrap_or("");
                if item_room == room {
                    removed_any = true;
                    if let Some(cp) = item.get("clip").and_then(|x| x.as_str()) {
                        if !cp.is_empty() {
                            clip_paths.push(cp.to_string());
                        }
                    }
                } else {
                    arr.push(item);
                }
            }
        }
        if !removed_any {
            continue;
        }
        let bytes = serde_json::to_vec_pretty(&v)
            .map_err(|e| format!("序列化 cutlist 失败: {e}"))?;
        let tmp = dir.join("cutlist.json.tmp");
        fs::write(&tmp, bytes).map_err(|e| format!("写入 cutlist 临时文件失败: {e}"))?;
        fs::rename(&tmp, &cl_path).map_err(|e| format!("写回 cutlist 失败: {e}"))?;
        sessions_touched += 1;

        for rel in clip_paths {
            let Some(p) = safe_clip_path(&dir, &rel) else {
                continue;
            };
            if p.is_file() && fs::remove_file(&p).is_ok() {
                files_removed += 1;
            }
        }
        let film = dir.join("film.mp4");
        if film.is_file() && fs::remove_file(&film).is_ok() {
            files_removed += 1;
        }
    }

    if sessions_touched == 0 {
        return Err("该房间当前没有可删除的片段记录".to_string());
    }

    let was_current = {
        let s = shared.state.read().await;
        s.project.map_key.as_deref() == Some(map_key.as_str())
    };
    shared
        .with_state(|s| {
            if s.selection.room.as_deref() == Some(room.as_str())
                || s.player.room.as_deref() == Some(room.as_str())
            {
                s.selection.room = None;
                s.player = PlayerState::default();
            }
        })
        .await;
    refresh_sessions(shared).await;
    if was_current {
        rebuild_project(shared, &map_key).await?;
    }
    Ok(json!({
        "room": room,
        "map_key": map_key,
        "sessions_touched": sessions_touched,
        "files_removed": files_removed,
    }))
}

pub async fn delete_project(shared: &Arc<Shared>, args: &Value) -> Result<Value, String> {
    let map_key = match parse_opt_map_key(args) {
        Some(k) => k,
        None => {
            shared
                .state
                .read()
                .await
                .project
                .map_key
                .clone()
                .ok_or_else(|| "缺少参数: map_key".to_string())?
        }
    };
    if !valid_map_key(&map_key) {
        return Err(format!("非法 map_key: {map_key}"));
    }
    let out_root = shared.out_root();
    let target = out_root.join(&map_key);
    if target.parent() != Some(out_root.as_path()) {
        return Err(format!("非法 map_key: {map_key}"));
    }
    if !target.is_dir() {
        return Err(format!("找不到该地图的输出目录: {map_key}"));
    }
    if shared.state.read().await.recorder.state == "recording" {
        return Err("录制中不能删除地图".to_string());
    }

    let mut sessions_removed = 0usize;
    if let Ok(rd) = fs::read_dir(&target) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() && p.join("session.json").is_file() {
                sessions_removed += 1;
            }
        }
    }
    fs::remove_dir_all(&target).map_err(|e| format!("删除地图输出目录失败: {e}"))?;

    let was_current = {
        let s = shared.state.read().await;
        s.project.map_key.as_deref() == Some(map_key.as_str())
    };
    refresh_sessions(shared).await;
    if was_current {
        shared
            .with_state(|s| {
                s.selection.room = None;
                s.player = PlayerState::default();
            })
            .await;
        let metas = scan_metas(&out_root);
        let chosen = metas
            .iter()
            .rev()
            .find(|m| m.dir.join("cutlist.json").is_file())
            .or_else(|| metas.last())
            .cloned();
        let rebuilt = match chosen {
            Some(meta) => rebuild_project(shared, &meta.map_key).await.is_ok(),
            None => false,
        };
        if !rebuilt {
            shared
                .with_state(|s| {
                    s.project = ProjectView::default();
                    s.selection.room = None;
                    s.player = PlayerState::default();
                })
                .await;
        }
    }
    Ok(json!({
        "map_key": map_key,
        "sessions_removed": sessions_removed,
    }))
}

// ---------------------------------------------------------------------------
// render.set_order / render.reset
// ---------------------------------------------------------------------------

pub async fn set_render_order(shared: &Arc<Shared>, args: &Value) -> Result<Value, String> {
    if shared.state.read().await.recorder.state == "recording" {
        return Err("录制中不能调整渲染顺序".to_string());
    }
    let map_key = shared
        .state
        .read()
        .await
        .project
        .map_key
        .clone()
        .ok_or_else(|| "当前没有打开项目".to_string())?;
    match args.get("map_key") {
        None | Some(Value::Null) => {}
        Some(Value::String(k)) => {
            if k != &map_key {
                return Err(format!("只能调整当前项目的渲染顺序: {k}"));
            }
        }
        Some(_) => return Err("map_key 必须是字符串".to_string()),
    }
    let arr = args
        .get("clip_ids")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "clip_ids 必须是字符串数组".to_string())?;
    let mut clip_ids: Vec<String> = Vec::with_capacity(arr.len());
    for v in arr {
        let id = v
            .as_str()
            .ok_or_else(|| "clip_ids 必须是字符串数组".to_string())?;
        clip_ids.push(id.to_string());
    }
    let known: HashSet<String> = {
        let s = shared.state.read().await;
        s.project
            .rooms
            .iter()
            .flat_map(|r| r.clips.iter().map(|c| c.id.clone()))
            .collect()
    };
    let mut seen: HashSet<String> = HashSet::new();
    for id in &clip_ids {
        if !known.contains(id) {
            return Err(format!("未知片段: {id}"));
        }
        if !seen.insert(id.clone()) {
            return Err(format!("片段重复: {id}"));
        }
    }
    let out_root = shared.out_root();
    let map_dir = out_root.join(&map_key);
    fs::create_dir_all(&map_dir).map_err(|e| format!("创建地图目录失败: {e}"))?;
    let content = json!({
        "v": 1,
        "clips": clip_ids,
        "updated_iso": ms_to_local_iso(now_ms()),
    });
    let bytes = serde_json::to_vec_pretty(&content).map_err(|e| e.to_string())?;
    let tmp = map_dir.join("render_order.json.tmp");
    let path = map_dir.join("render_order.json");
    fs::write(&tmp, bytes).map_err(|e| format!("写入渲染顺序临时文件失败: {e}"))?;
    fs::rename(&tmp, &path).map_err(|e| format!("写回渲染顺序失败: {e}"))?;
    rebuild_project(shared, &map_key).await?;
    Ok(json!({
        "map_key": map_key,
        "count": clip_ids.len(),
        "custom": true,
    }))
}

pub async fn reset_render_order(shared: &Arc<Shared>, _args: &Value) -> Result<Value, String> {
    if shared.state.read().await.recorder.state == "recording" {
        return Err("录制中不能调整渲染顺序".to_string());
    }
    let map_key = shared
        .state
        .read()
        .await
        .project
        .map_key
        .clone()
        .ok_or_else(|| "当前没有打开项目".to_string())?;
    let out_root = shared.out_root();
    let path = out_root.join(&map_key).join("render_order.json");
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("删除渲染顺序文件失败: {e}")),
    }
    rebuild_project(shared, &map_key).await?;
    Ok(json!({
        "map_key": map_key,
        "custom": false,
    }))
}

// ---------------------------------------------------------------------------
// session.merge / session.unmerge（v3.3 §4.3）
// ---------------------------------------------------------------------------

pub async fn merge_session(shared: &Arc<Shared>, args: &Value) -> Result<Value, String> {
    if shared.state.read().await.recorder.state == "recording" {
        return Err("录制中不能合并场次".to_string());
    }
    let id = arg_str(args, "id")?;
    let out_root = shared.out_root();
    let metas = scan_metas(&out_root);
    let meta = metas
        .iter()
        .filter(|m| m.id == id)
        .max_by(|a, b| {
            (a.start_wall_ms, a.id.as_str()).cmp(&(b.start_wall_ms, b.id.as_str()))
        })
        .cloned()
        .ok_or_else(|| format!("找不到场次: {id}"))?;
    let map_key = meta.map_key.clone();
    let cur_mk = shared.state.read().await.project.map_key.clone();
    if cur_mk.as_deref() != Some(map_key.as_str()) {
        return Err("场次不属于当前项目".to_string());
    }
    let (base_ids, extra_ids) = roles_from_metas(&metas, &out_root, &map_key);
    if base_ids.contains(&meta.id) {
        return Err("该场次属于项目基准，无需合并".to_string());
    }
    if extra_ids.contains(&meta.id) {
        return Err("该场次已合并".to_string());
    }
    let mut extra = load_extra_sessions(&out_root, &map_key);
    extra.retain(|x| x != &meta.id);
    extra.push(meta.id.clone());
    save_extra_sessions(&out_root, &map_key, &extra)?;
    rebuild_project(shared, &map_key).await?;
    refresh_sessions(shared).await;
    shared.log(&format!("已合并补录场次 {} -> {}", meta.id, map_key));
    Ok(json!({
        "map_key": map_key,
        "session_id": meta.id,
        "merged": true,
    }))
}

pub async fn unmerge_session(shared: &Arc<Shared>, args: &Value) -> Result<Value, String> {
    if shared.state.read().await.recorder.state == "recording" {
        return Err("录制中不能撤销合并".to_string());
    }
    let id = arg_str(args, "id")?;
    let out_root = shared.out_root();
    let metas = scan_metas(&out_root);
    let Some(meta) = metas
        .iter()
        .filter(|m| m.id == id)
        .max_by(|a, b| {
            (a.start_wall_ms, a.id.as_str()).cmp(&(b.start_wall_ms, b.id.as_str()))
        })
        .cloned()
    else {
        return Err("该场次未合并".to_string());
    };
    let map_key = meta.map_key.clone();
    let cur_mk = shared.state.read().await.project.map_key.clone();
    if cur_mk.as_deref() != Some(map_key.as_str()) {
        return Err("场次不属于当前项目".to_string());
    }
    let (_, extra_ids) = roles_from_metas(&metas, &out_root, &map_key);
    if !extra_ids.contains(&meta.id) {
        return Err("该场次未合并".to_string());
    }
    let mut extra = load_extra_sessions(&out_root, &map_key);
    extra.retain(|x| x != &meta.id);
    save_extra_sessions(&out_root, &map_key, &extra)?;
    rebuild_project(shared, &map_key).await?;
    refresh_sessions(shared).await;
    shared.log(&format!("已撤销合并场次 {} <- {}", meta.id, map_key));
    Ok(json!({
        "map_key": map_key,
        "session_id": meta.id,
        "merged": false,
    }))
}

// ---------------------------------------------------------------------------
// 异常中断恢复（断电 / 崩溃）
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize)]
pub struct RecoverReport {
    pub recovered: usize,
    pub interrupted: usize,
    pub orphans: usize,
    pub analyzed: usize,
}

struct InterruptedSession {
    dir: PathBuf,
    map_key: String,
    start_wall_ms: u64,
    raw_path: Option<String>,
    old: Value,
}

struct RawCand {
    path: PathBuf,
    mtime_ms: u64,
    extra: bool,
}

/// 把 raw 录像收编为 `<session_dir>/master.mkv`。
/// 优先 ffmpeg remux（修断电损坏的 mkv），失败回退直接 move（mkv 本身通常可读）。
async fn salvage_to_master(raw: &Path, session_dir: &Path, ffmpeg: Option<&Path>) -> bool {
    let master = session_dir.join("master.mkv");
    if let Some(ff) = ffmpeg {
        if ff.is_file() {
            let tmp = session_dir.join("master.recover.tmp.mkv");
            let _ = fs::create_dir_all(session_dir);
            let mut cmd = tokio::process::Command::new(ff);
            cmd.arg("-hide_banner")
                .arg("-loglevel")
                .arg("error")
                .arg("-y")
                .arg("-err_detect")
                .arg("ignore_err")
                .arg("-i")
                .arg(raw)
                .arg("-map")
                .arg("0")
                .arg("-c")
                .arg("copy")
                .arg("-f")
                .arg("matroska")
                .arg(&tmp)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            #[cfg(windows)]
            {
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            let ok = match tokio::time::timeout(Duration::from_secs(3600), cmd.output()).await {
                Ok(Ok(out)) => out.status.success(),
                _ => false,
            };
            let tmp_ok = ok
                && fs::metadata(&tmp)
                    .map(|m| m.len() > 0)
                    .unwrap_or(false);
            if tmp_ok {
                let _ = fs::remove_file(&master);
                if fs::rename(&tmp, &master).is_ok() {
                    let _ = fs::remove_file(raw);
                    return true;
                }
            }
            let _ = fs::remove_file(&tmp);
        }
    }
    crate::util::move_file(raw, &master).is_ok()
}

async fn probe_duration_ms(raw: &Path, ffmpeg: Option<&Path>) -> u64 {
    let Some(ff) = ffmpeg else {
        return 0;
    };
    if !ff.is_file() {
        return 0;
    }
    let mut cmd = tokio::process::Command::new(ff);
    cmd.arg("-i")
        .arg(raw)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    match tokio::time::timeout(Duration::from_secs(60), cmd.output()).await {
        Ok(Ok(out)) => {
            let err = String::from_utf8_lossy(&out.stderr);
            crate::util::parse_ffmpeg_duration_ms(&err).unwrap_or(0)
        }
        _ => 0,
    }
}

fn write_events_file(dir: &Path, ledger_root: &Path, start_ms: u64, stop_ms: u64) {
    let (_name, lines) = crate::ledger::collect_ledger_lines(ledger_root, start_ms, stop_ms);
    let mut text = String::new();
    for l in &lines {
        text.push_str(l);
        text.push('\n');
    }
    let _ = write_file_atomic(&dir.join("events.jsonl"), text.as_bytes());
}

fn copy_map_for_session(ledger_root: &Path, map_key: &str, dir: &Path) {
    let src = ledger_root
        .join("maps")
        .join(format!("{map_key}.json"));
    if src.is_file() {
        let _ = fs::create_dir_all(dir);
        let _ = fs::copy(src, dir.join("map.json"));
    }
}

/// live-clip 即时保存的 cutlist 中可复用的片段数（`clips[].clip` 文件存在的数量）。
/// 无 cutlist / 无有效片段返回 None。
fn live_clip_reuse_count(dir: &Path) -> Option<usize> {
    let text = fs::read_to_string(dir.join("cutlist.json")).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let clips = v.get("clips")?.as_array()?;
    let mut n = 0usize;
    for c in clips {
        let Some(rel) = c.get("clip").and_then(|x| x.as_str()) else {
            continue;
        };
        if !rel.starts_with("clips/") || rel.contains("..") {
            continue;
        }
        let Some(p) = safe_clip_path(dir, rel) else {
            continue;
        };
        if p.is_file() {
            n += 1;
        }
    }
    if n > 0 {
        Some(n)
    } else {
        None
    }
}

fn events_file_nonempty(dir: &Path) -> bool {
    fs::metadata(dir.join("events.jsonl"))
        .map(|m| m.len() > 0)
        .unwrap_or(false)
}

/// 离线恢复核心（不依赖 Shared/OBS，便于测试）：
/// 1) 把 `status=="recording"` 的场次配上 raw 并收编为 master；
/// 2) 把剩余（非最近 30 秒内新写入）的孤儿 raw 归档为 recovered 场次。
pub async fn recover_offline(
    out_root: &Path,
    ledger_root: &Path,
    ffmpeg: Option<&Path>,
    now_ms: u64,
    extra_raws: &[PathBuf],
) -> (RecoverReport, Vec<(PathBuf, String)>) {
    let mut sessions: Vec<InterruptedSession> = Vec::new();
    if let Ok(map_dirs) = fs::read_dir(out_root) {
        for map_ent in map_dirs.flatten() {
            let map_path = map_ent.path();
            if !map_path.is_dir() {
                continue;
            }
            let map_dir_name = map_ent.file_name().to_string_lossy().to_string();
            if map_dir_name == "raw" || map_dir_name == "_logs" {
                continue;
            }
            let Ok(sess_dirs) = fs::read_dir(&map_path) else {
                continue;
            };
            for sess_ent in sess_dirs.flatten() {
                let dir = sess_ent.path();
                if !dir.is_dir() {
                    continue;
                }
                let sf_path = dir.join("session.json");
                if !sf_path.is_file() {
                    continue;
                }
                let Ok(text) = fs::read_to_string(&sf_path) else {
                    continue;
                };
                let Ok(old) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                if old.get("status").and_then(|x| x.as_str()) != Some("recording") {
                    continue;
                }
                let map_key = old
                    .get("map_key")
                    .and_then(|x| x.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| map_dir_name.clone());
                let start_wall_ms = old
                    .get("start_wall_ms")
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0);
                let raw_path = old
                    .get("raw_path")
                    .and_then(|x| x.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string());
                sessions.push(InterruptedSession {
                    dir,
                    map_key,
                    start_wall_ms,
                    raw_path,
                    old,
                });
            }
        }
    }
    sessions.sort_by(|a, b| {
        a.start_wall_ms
            .cmp(&b.start_wall_ms)
            .then(a.dir.cmp(&b.dir))
    });

    let mut cands: Vec<RawCand> = Vec::new();
    if let Ok(rd) = fs::read_dir(out_root.join("raw")) {
        for ent in rd.flatten() {
            let p = ent.path();
            if !p.is_file() {
                continue;
            }
            let is_mkv = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("mkv"))
                .unwrap_or(false);
            if !is_mkv {
                continue;
            }
            let mtime_ms = file_mtime_ms(&p);
            cands.push(RawCand {
                path: p,
                mtime_ms,
                extra: false,
            });
        }
    }
    for p in extra_raws {
        if !p.is_file() {
            continue;
        }
        if let Some(c) = cands.iter_mut().find(|c| c.path == *p) {
            c.extra = true;
            continue;
        }
        let mtime_ms = file_mtime_ms(p);
        cands.push(RawCand {
            path: p.clone(),
            mtime_ms,
            extra: true,
        });
    }
    let fresh_cutoff = now_ms.saturating_sub(30_000);
    cands.retain(|c| c.extra || c.mtime_ms <= fresh_cutoff);
    cands.sort_by(|a, b| a.mtime_ms.cmp(&b.mtime_ms).then(a.path.cmp(&b.path)));

    let mut used: Vec<PathBuf> = Vec::new();
    let mut report = RecoverReport::default();
    let mut queued: Vec<(PathBuf, String)> = Vec::new();

    for s in &sessions {
        let master = s.dir.join("master.mkv");
        let mut has_master = master.is_file();
        if !has_master {
            let mut chosen_raw: Option<PathBuf> = None;
            if let Some(rp) = &s.raw_path {
                let p = PathBuf::from(rp);
                if p.is_file() && !used.iter().any(|u| u == &p) {
                    chosen_raw = Some(p);
                }
            }
            if chosen_raw.is_none() {
                let threshold = s.start_wall_ms.saturating_sub(5000);
                if let Some(c) = cands.iter().find(|c| {
                    c.mtime_ms >= threshold && !used.iter().any(|u| u == &c.path)
                }) {
                    chosen_raw = Some(c.path.clone());
                }
            }
            if let Some(raw) = chosen_raw {
                used.push(raw.clone());
                if salvage_to_master(&raw, &s.dir, ffmpeg).await {
                    has_master = true;
                }
            }
        }
        let reuse_clips = if has_master {
            None
        } else {
            live_clip_reuse_count(&s.dir)
        };
        let (status, note, recovered, queued_this) = if has_master {
            write_events_file(&s.dir, ledger_root, s.start_wall_ms, now_ms);
            (
                "recovered",
                "从异常中断恢复（断电/崩溃）".to_string(),
                true,
                true,
            )
        } else if let Some(n) = reuse_clips {
            // 保留即时保存的片段/实时 events：已有非空 events.jsonl 时不覆盖
            if !events_file_nonempty(&s.dir) {
                write_events_file(&s.dir, ledger_root, s.start_wall_ms, now_ms);
            }
            (
                "recovered",
                format!("master 录像未能修复，保留即时保存的片段（{} 段）", n),
                true,
                false,
            )
        } else {
            write_events_file(&s.dir, ledger_root, s.start_wall_ms, now_ms);
            (
                "interrupted",
                "未找到 master 录像，无法恢复（断电/崩溃中断）".to_string(),
                false,
                false,
            )
        };
        copy_map_for_session(ledger_root, &s.map_key, &s.dir);
        let mut newv = s.old.clone();
        if let Some(obj) = newv.as_object_mut() {
            obj.insert("map_key".into(), json!(s.map_key));
            obj.insert("status".into(), json!(status));
            obj.insert("stop_wall_ms".into(), json!(now_ms));
            obj.insert("partial".into(), json!(true));
            obj.insert("note".into(), json!(note));
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&newv) {
            let _ = write_file_atomic(&s.dir.join("session.json"), &bytes);
        }
        if recovered {
            report.recovered += 1;
        } else {
            report.interrupted += 1;
        }
        if queued_this {
            queued.push((s.dir.clone(), s.map_key.clone()));
        }
    }

    let remaining: Vec<RawCand> = cands
        .into_iter()
        .filter(|c| c.path.is_file() && !used.iter().any(|u| u == &c.path))
        .collect();
    for cand in remaining {
        let raw = cand.path;
        let mtime_ms = cand.mtime_ms;
        let duration_ms = probe_duration_ms(&raw, ffmpeg).await;
        let start_est = mtime_ms.saturating_sub(duration_ms);
        let (_name, lines) = crate::ledger::collect_ledger_lines(
            ledger_root,
            start_est.saturating_sub(60_000),
            start_est.saturating_add(60_000),
        );
        let mut hit: Option<(u64, Value)> = None;
        for l in &lines {
            if let Ok(v) = serde_json::from_str::<Value>(l) {
                if v.get("type").and_then(|x| x.as_str()) == Some("map_enter") {
                    let ts = v.get("ts").and_then(|x| x.as_u64()).unwrap_or(0);
                    if hit.as_ref().map_or(true, |(t, _)| ts < *t) {
                        hit = Some((ts, v));
                    }
                }
            }
        }
        let (mk, area_sid, area_id, mode, title) = match hit {
            Some((_, v)) => {
                let area_sid = v
                    .get("area_sid")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                let mode = v.get("mode").and_then(|x| x.as_i64()).unwrap_or(0);
                let area_id = v.get("area_id").and_then(|x| x.as_i64()).unwrap_or(0);
                let title = v
                    .get("title")
                    .and_then(|x| x.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("恢复的录像")
                    .to_string();
                (
                    crate::util::map_key(&area_sid, mode),
                    area_sid,
                    area_id,
                    mode,
                    title,
                )
            }
            None => (
                "recovered".to_string(),
                String::new(),
                0i64,
                0i64,
                "恢复的录像".to_string(),
            ),
        };
        let map_dir = out_root.join(&mk);
        let base_id = local_session_stamp(start_est);
        let mut id = base_id.clone();
        let mut n = 1u32;
        while map_dir.join(&id).exists() {
            n += 1;
            id = format!("{}-{}", base_id, n);
            if n > 9999 {
                break;
            }
        }
        let dir = map_dir.join(&id);
        if fs::create_dir_all(&dir).is_err() {
            continue;
        }
        if !salvage_to_master(&raw, &dir, ffmpeg).await {
            let _ = fs::remove_dir(&dir);
            continue;
        }
        let sf = SessionFile {
            v: 1,
            id: id.clone(),
            map_key: mk.clone(),
            area_sid,
            area_id,
            mode,
            title,
            status: "recovered".to_string(),
            start_wall_ms: start_est,
            stop_wall_ms: Some(mtime_ms),
            offset_ms: 0,
            master: "master.mkv".to_string(),
            partial: true,
            room_count: 0,
            has_film: false,
            note: "从 raw 孤儿录像恢复".to_string(),
            raw_path: None,
        };
        let _ = write_session_file(&dir, &sf);
        write_events_file(&dir, ledger_root, start_est, now_ms);
        copy_map_for_session(ledger_root, &mk, &dir);
        queued.push((dir, mk));
        report.orphans += 1;
    }
    report.analyzed = queued.len();
    (report, queued)
}

/// 在线恢复入口：处理 OBS 遗留录制，再跑离线恢复，随后排队分析并刷新状态。
pub async fn recover_interrupted(shared: &Arc<Shared>) -> Result<RecoverReport, String> {
    {
        let rec_state = shared.state.read().await.recorder.state.clone();
        if rec_state == "recording" {
            return Err("录制中不能恢复扫描".to_string());
        }
    }
    let mut extra_raws: Vec<PathBuf> = Vec::new();
    // 启动恢复时 OBS 连接可能尚未建立（run_obs 刚 spawn）：最多等 5 秒再判断
    // “OBS 是否仍在录制”，避免把崩溃后仍在写的 raw 当成离线文件提前收编。
    let wait_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !shared.is_obs_connected() && tokio::time::Instant::now() < wait_deadline {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    if shared.is_obs_connected() {
        match shared
            .obs_request("GetRecordStatus", json!({}), Duration::from_secs(2))
            .await
        {
            Ok(v) => {
                let active = v
                    .get("outputActive")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false);
                if active {
                    let mut ev_rx = shared.obs_events.subscribe();
                    match shared
                        .obs_request("StopRecord", json!({}), Duration::from_secs(10))
                        .await
                    {
                        Ok(_) => {
                            match crate::obs::wait_record_state(
                                &mut ev_rx,
                                false,
                                Duration::from_secs(15),
                            )
                            .await
                            {
                                Some(crate::obs::ObsEvent::RecordStateChanged {
                                    output_path: Some(p),
                                    ..
                                }) => {
                                    shared.log(&format!("恢复扫描：停止遗留录制，raw={p}"));
                                    extra_raws.push(PathBuf::from(p));
                                }
                                _ => {
                                    shared.log("恢复扫描：停止遗留录制后未收到 outputPath")
                                }
                            }
                        }
                        Err(e) => {
                            shared.log(&format!("恢复扫描：停止遗留录制失败: {e}"));
                        }
                    }
                }
            }
            Err(e) => {
                shared.log(&format!("恢复扫描：查询 OBS 录制状态失败: {e}"));
            }
        }
    }
    let ffmpeg = shared
        .cfg
        .cut_py
        .parent()
        .map(|p| {
            p.join("ffmpeg")
                .join("bin")
                .join(if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" })
        })
        .filter(|p| p.is_file());
    let now = crate::util::now_ms();
    let out_root = shared.out_root();
    let ledger_root = shared.ledger_root();
    let (report, queued) = recover_offline(
        &out_root,
        &ledger_root,
        ffmpeg.as_deref(),
        now,
        &extra_raws,
    )
    .await;
    for (dir, mk) in &queued {
        spawn_analyze(shared.clone(), dir.clone(), mk.clone());
    }
    refresh_sessions(shared).await;
    let mut seen_mk: HashSet<String> = HashSet::new();
    for (_dir, mk) in &queued {
        if seen_mk.insert(mk.clone()) {
            refresh_project_if_current(shared, mk).await;
        }
    }
    shared.log(&format!(
        "恢复扫描完成：recovered={} interrupted={} orphans={} analyzed={}",
        report.recovered, report.interrupted, report.orphans, report.analyzed
    ));
    shared.touch();
    Ok(report)
}

/// 启动时后台执行一次恢复扫描，不阻塞启动。
pub fn spawn_startup_recovery(shared: Arc<Shared>) {
    tokio::spawn(async move {
        if let Err(e) = recover_interrupted(&shared).await {
            shared.log(&format!("启动恢复扫描失败: {e}"));
        }
    });
}

// ---------------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_root(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("cc_sessions_{}_{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn project_merges_multi_sessions() {
        let root = tmp_root("merge");
        let mk = "Celeste-1-ForsakenCity__m0";
        let s1 = root.join(mk).join("20261216-100000");
        let s2 = root.join(mk).join("20261216-110000");
        fs::create_dir_all(&s1).unwrap();
        fs::create_dir_all(&s2).unwrap();

        let map = json!({
            "v":1,"area_sid":"Celeste/1-ForsakenCity","area_id":1,"mode":0,"title":"Forsaken City",
            "bounds":{"x":-400,"y":-600,"w":4200,"h":3000},
            "start":"1-ForsakenCity",
            "rooms":[
                {"name":"1-ForsakenCity","bounds":{"x":-40,"y":-200,"w":320,"h":184}},
                {"name":"2-B","bounds":{"x":300,"y":-200,"w":200,"h":100}},
                {"name":"3-C","bounds":{"x":500,"y":-200,"w":200,"h":100}}
            ]
        });
        fs::write(s1.join("map.json"), map.to_string()).unwrap();
        fs::write(s2.join("map.json"), map.to_string()).unwrap();

        let sf1 = json!({"v":1,"id":"20261216-100000","map_key":mk,"area_sid":"Celeste/1-ForsakenCity","area_id":1,"mode":0,"title":"Forsaken City","status":"stopped","start_wall_ms":1000,"stop_wall_ms":500000});
        let sf2 = json!({"v":1,"id":"20261216-110000","map_key":mk,"area_sid":"Celeste/1-ForsakenCity","area_id":1,"mode":0,"title":"Forsaken City","status":"stopped","start_wall_ms":1000000,"stop_wall_ms":1500000});
        fs::write(s1.join("session.json"), sf1.to_string()).unwrap();
        fs::write(s2.join("session.json"), sf2.to_string()).unwrap();

        let cl1 = json!({
            "v":1,"session":"20261216-100000","fps":60,"offset_ms":0,"master_duration":100.0,
            "warnings":[{"code":"sig_mismatch","msg":"room_clear 无 room_enter","t_ms":100}],
            "rooms":[
                {"room":"1-A","order":0,"attempts":2,"deaths":1,"complete_heart":false,"start":1.0,"end":5.0,"src":"master.mkv","clip":"clips/000_1-A.mp4"},
                {"room":"2-B","order":1,"attempts":3,"deaths":2,"complete_heart":false,"start":10.0,"end":15.0,"src":"master.mkv","clip":"clips/001_2-B.mp4"}
            ],
            "drops":[], "film":{"session":"20261216-100000","start":1.0,"end":100.0,"segments":[]}
        });
        let cl2 = json!({
            "v":1,"session":"20261216-110000","fps":60,"offset_ms":0,"master_duration":50.0,
            "warnings":[],
            "rooms":[
                {"room":"2-B","order":0,"attempts":1,"deaths":0,"complete_heart":false,"start":0.5,"end":3.0,"src":"master.mkv","clip":"clips/000_2-B.mp4"}
            ],
            "visited":[
                {"room":"2-B","attempts":1,"deaths":0,"cleared":true},
                {"room":"3-C","attempts":4,"deaths":3,"cleared":false}
            ],
            "drops":[], "film":{"session":"20261216-110000","start":0.5,"end":50.0,"segments":[]}
        });
        fs::write(s1.join("cutlist.json"), cl1.to_string()).unwrap();
        fs::write(s2.join("cutlist.json"), cl2.to_string()).unwrap();
        fs::write(s2.join("events.jsonl"), "{\"v\":1,\"ts\":1100000,\"type\":\"map_complete\",\"room\":\"2-B\"}\n").unwrap();

        let proj = build_project_for(&root, mk).unwrap();
        assert_eq!(proj.map_key.as_deref(), Some(mk));
        assert_eq!(proj.title.as_deref(), Some("Forsaken City"));
        assert_eq!(proj.area_sid.as_deref(), Some("Celeste/1-ForsakenCity"));
        assert_eq!(proj.mode, Some(0));
        assert_eq!(proj.sessions, vec!["20261216-100000".to_string(), "20261216-110000".to_string()]);
        assert_eq!(proj.chain, vec!["1-A".to_string(), "2-B".to_string()]);
        assert_eq!(proj.warnings.len(), 1);
        assert!(proj.warnings[0].contains("20261216-100000"));
        assert!(proj.warnings[0].contains("sig_mismatch"));
        let mp = proj.map.as_ref().unwrap();
        assert_eq!(mp.start, "1-ForsakenCity");
        assert_eq!(mp.bounds.w, 4200.0);

        let r1a = proj.rooms.iter().find(|r| r.name == "1-A").unwrap();
        assert_eq!(r1a.state, "cleared");
        assert_eq!(r1a.order, Some(0));
        assert_eq!((r1a.attempts, r1a.deaths), (2, 1));
        assert_eq!(
            r1a.clip_url.as_deref(),
            Some("/files/Celeste-1-ForsakenCity__m0/20261216-100000/clips/000_1-A.mp4")
        );
        assert!(!r1a.heart);

        // 2-B：取第二场（更晚成功）
        let r2b = proj.rooms.iter().find(|r| r.name == "2-B").unwrap();
        assert_eq!(r2b.state, "cleared");
        assert_eq!(r2b.order, Some(1));
        assert_eq!((r2b.attempts, r2b.deaths), (1, 0));
        assert_eq!(
            r2b.clip_url.as_deref(),
            Some("/files/Celeste-1-ForsakenCity__m0/20261216-110000/clips/000_2-B.mp4")
        );
        // 最后成功房 + 存在 map_complete → heart
        assert!(r2b.heart);
        assert_eq!(r2b.bounds.x, 300.0);

        // 3-C：visited 有尝试 → tried
        let r3c = proj.rooms.iter().find(|r| r.name == "3-C").unwrap();
        assert_eq!(r3c.state, "tried");
        assert_eq!((r3c.attempts, r3c.deaths), (4, 3));
        assert!(r3c.order.is_none());
        assert!(r3c.clip_url.is_none());

        // 1-ForsakenCity：未出现 → unvisited
        let rf = proj.rooms.iter().find(|r| r.name == "1-ForsakenCity").unwrap();
        assert_eq!(rf.state, "unvisited");

        // 不存在的项目
        assert!(build_project_for(&root, "nope__m0").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cutlist_missing_visited_is_tolerated() {
        let v = json!({"rooms":[{"room":"A","order":0,"attempts":1,"deaths":0,"start":0.0,"clip":"clips/a.mp4"}]});
        let cl = parse_cutlist(&v);
        assert_eq!(cl.rooms.len(), 1);
        assert!(cl.visited.is_empty());
        assert!(cl.warnings.is_empty());
        assert!(!cl.has_new_model);
        assert_eq!(cl.clips.len(), 1);
        assert_eq!(cl.clips[0].room, "A");
        assert_eq!(cl.clips[0].kind, "clear");
        assert!(cl.clips[0].in_film);
        assert!(!cl.clips[0].berry);
    }

    #[test]
    fn format_seconds_avoids_scientific() {
        assert_eq!(format_seconds(0.0), "0");
        assert_eq!(format_seconds(1.0), "1");
        assert_eq!(format_seconds(0.5), "0.5");
        assert_eq!(format_seconds(1.25), "1.25");
        assert!(!format_seconds(1e-7).contains('e'));
        assert!(!format_seconds(1e-7).contains('E'));
    }

    fn write_session(root: &Path, mk: &str, id: &str, start_ms: u64, map: &Value, cut: &Value, events: Option<&str>) -> PathBuf {
        let dir = root.join(mk).join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("map.json"), map.to_string()).unwrap();
        let sf = json!({
            "v":1,"id":id,"map_key":mk,"area_sid":"Celeste/Test","area_id":1,"mode":0,
            "title":"Test","status":"stopped","start_wall_ms":start_ms,"stop_wall_ms":start_ms + 60000
        });
        fs::write(dir.join("session.json"), sf.to_string()).unwrap();
        fs::write(dir.join("cutlist.json"), cut.to_string()).unwrap();
        if let Some(ev) = events {
            fs::write(dir.join("events.jsonl"), ev).unwrap();
        }
        dir
    }

    #[test]
    fn project_new_cutlist_multi_clips_and_loop() {
        let root = tmp_root("newmodel");
        let mk = "Map-Berry__m0";
        let id = "20261216-120000";
        let map = json!({
            "v":1,"area_sid":"Celeste/Test","area_id":1,"mode":0,"title":"Berry",
            "bounds":{"x":0,"y":0,"w":1300,"h":400},
            "start":"01",
            "strawberries_total":3,
            "rooms":[
                {"name":"01","bounds":{"x":0,"y":0,"w":320,"h":180}},
                {"name":"02","bounds":{"x":320,"y":0,"w":320,"h":180}},
                {"name":"04","bounds":{"x":640,"y":0,"w":320,"h":180}},
                {"name":"04b","bounds":{"x":640,"y":200,"w":320,"h":180}},
                {"name":"05","bounds":{"x":960,"y":0,"w":320,"h":180}}
            ]
        });
        let clips = json!([
            {"id":"c000_01","room":"01","kind":"clear","order":0,"in_film":true,"start":1.0,"end":3.0,"src":"master.mkv","clip":"clips/000_01.mp4","entry":null,"exit":"02","berry":false},
            {"id":"c001_02","room":"02","kind":"clear","order":1,"in_film":true,"start":5.0,"end":8.0,"src":"master.mkv","clip":"clips/001_02.mp4","entry":"01","exit":"04","berry":false},
            {"id":"c002_04","room":"04","kind":"clear","order":2,"in_film":true,"start":10.0,"end":12.0,"src":"master.mkv","clip":"clips/002_04.mp4","entry":"02","exit":"04b","berry":false},
            {"id":"c003_04b","room":"04b","kind":"clear","order":3,"in_film":true,"start":13.0,"end":16.0,"src":"master.mkv","clip":"clips/003_04b_berry.mp4","entry":"04","exit":"04","berry":true},
            {"id":"c004_04","room":"04","kind":"clear","order":4,"in_film":true,"start":20.0,"end":22.0,"src":"master.mkv","clip":"clips/004_04.mp4","entry":"04b","exit":"05","berry":false},
            {"id":"c005_05","room":"05","kind":"heart","order":5,"in_film":true,"start":23.0,"end":26.0,"src":"master.mkv","clip":"clips/005_05_berry.mp4","entry":"04","exit":null,"berry":true},
            {"id":"x000_04b","room":"04b","kind":"berry_fail","order":null,"in_film":false,"start":17.0,"end":18.5,"src":"master.mkv","clip":"clips/extra_00_04b_berryfail.mp4","entry":"04","exit":null,"berry":true}
        ]);
        let cut = json!({
            "v":2,"session":id,"fps":60,"offset_ms":0,"master_duration":60.0,
            "warnings":[],
            "clips": clips,
            "segments": [clips[0].clone(), clips[1].clone(), clips[2].clone(), clips[3].clone(), clips[4].clone(), clips[5].clone()],
            "rooms": [
                {"room":"01","order":0,"attempts":2,"deaths":1,"complete_heart":false,"start":1.0,"end":3.0,"src":"master.mkv","clip":"clips/000_01.mp4","berry":false},
                {"room":"02","order":1,"attempts":3,"deaths":2,"complete_heart":false,"start":5.0,"end":8.0,"src":"master.mkv","clip":"clips/001_02.mp4","berry":false},
                {"room":"04","order":2,"attempts":4,"deaths":3,"complete_heart":false,"start":10.0,"end":12.0,"src":"master.mkv","clip":"clips/002_04.mp4","berry":false},
                {"room":"04b","order":3,"attempts":3,"deaths":2,"complete_heart":false,"start":13.0,"end":16.0,"src":"master.mkv","clip":"clips/003_04b_berry.mp4","berry":true},
                {"room":"05","order":5,"attempts":2,"deaths":1,"complete_heart":true,"start":23.0,"end":26.0,"src":"master.mkv","clip":"clips/005_05_berry.mp4","berry":true}
            ],
            "visited": [
                {"room":"01","attempts":2,"deaths":1,"cleared":true,"berry":false},
                {"room":"02","attempts":3,"deaths":2,"cleared":true,"berry":false},
                {"room":"04","attempts":4,"deaths":3,"cleared":true,"berry":false},
                {"room":"04b","attempts":3,"deaths":2,"cleared":true,"berry":true},
                {"room":"05","attempts":2,"deaths":1,"cleared":true,"berry":true}
            ],
            "drops":[],
            "film":{"session":id,"start":1.0,"end":26.3,"segments":[]}
        });
        write_session(&root, mk, id, 1000, &map, &cut, None);

        let proj = build_project_for(&root, mk).unwrap();
        assert_eq!(proj.chain, vec!["01", "02", "04", "04b", "04", "05"]);
        let fp: Vec<(String, bool)> = proj.forward_path.iter().map(|n| (n.room.clone(), n.loop_node)).collect();
        assert_eq!(
            fp,
            vec![
                ("01".to_string(), false),
                ("02".to_string(), false),
                ("04".to_string(), false),
                ("04b".to_string(), true),
                ("05".to_string(), false),
            ]
        );
        assert_eq!(proj.map.as_ref().unwrap().strawberries_total, Some(3));
        assert_eq!(proj.sessions, vec![id.to_string()]);

        let r04 = proj.rooms.iter().find(|r| r.name == "04").unwrap();
        assert_eq!(r04.state, "cleared");
        assert_eq!(r04.order, Some(2));
        assert_eq!((r04.attempts, r04.deaths), (4, 3));
        assert_eq!(r04.clips.len(), 2);
        assert!(!r04.berry);
        assert_eq!(r04.clips[0].id, format!("{id}:c002_04"));
        assert_eq!(r04.clips[0].label, "首次通过");
        assert_eq!(r04.clips[1].id, format!("{id}:c004_04"));
        assert_eq!(r04.clips[1].label, "通过");
        assert!(r04.clips.iter().all(|c| c.in_film));
        assert_eq!(
            r04.clip_url.as_deref(),
            Some(format!("/files/{mk}/{id}/clips/002_04.mp4").as_str())
        );

        let r04b = proj.rooms.iter().find(|r| r.name == "04b").unwrap();
        assert_eq!(r04b.order, Some(3));
        assert!(r04b.berry);
        assert_eq!(r04b.clips.len(), 2);
        let film_clip = &r04b.clips[0];
        assert_eq!(film_clip.id, format!("{id}:c003_04b"));
        assert_eq!(film_clip.kind, "clear");
        assert_eq!(film_clip.label, "草莓后通过");
        assert_eq!(film_clip.url.as_deref(), Some(format!("/files/{mk}/{id}/clips/003_04b_berry.mp4").as_str()));
        assert_eq!(film_clip.order, Some(3));
        assert!(film_clip.in_film && film_clip.berry);
        assert_eq!(film_clip.entry.as_deref(), Some("04"));
        assert_eq!(film_clip.exit.as_deref(), Some("04"));
        let extra = &r04b.clips[1];
        assert_eq!(extra.id, format!("{id}:x000_04b"));
        assert_eq!(extra.kind, "berry_fail");
        assert_eq!(extra.label, "拿草莓时死亡");
        assert!(!extra.in_film && extra.order.is_none());
        assert_eq!(extra.url.as_deref(), Some(format!("/files/{mk}/{id}/clips/extra_00_04b_berryfail.mp4").as_str()));
        // 主片段优先带草莓的成片片段
        assert_eq!(r04b.clip_url.as_deref(), film_clip.url.as_deref());

        let r05 = proj.rooms.iter().find(|r| r.name == "05").unwrap();
        assert_eq!(r05.order, Some(5));
        assert!(r05.heart && r05.berry);
        assert_eq!(r05.clips[0].kind, "heart");
        assert_eq!(r05.clips[0].label, "吃心（含草莓）");
        assert_eq!(
            r05.clip_url.as_deref(),
            Some(format!("/files/{mk}/{id}/clips/005_05_berry.mp4").as_str())
        );

        let r02 = proj.rooms.iter().find(|r| r.name == "02").unwrap();
        assert_eq!(r02.order, Some(1));
        assert_eq!(r02.clips[0].label, "首次通过");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn project_legacy_cutlist_fallback() {
        let root = tmp_root("legacy");
        let mk = "Map-Legacy__m0";
        let id = "20261216-080000";
        let map = json!({
            "v":1,"bounds":{"x":0,"y":0,"w":800,"h":200},"start":"01",
            "rooms":[
                {"name":"01","bounds":{"x":0,"y":0,"w":320,"h":180}},
                {"name":"02","bounds":{"x":320,"y":0,"w":320,"h":180}},
                {"name":"99","bounds":{"x":640,"y":0,"w":320,"h":180}}
            ]
        });
        let cut = json!({
            "v":1,"session":id,"fps":60,"offset_ms":0,"master_duration":50.0,
            "warnings":[],
            "rooms":[
                {"room":"01","order":0,"attempts":2,"deaths":1,"complete_heart":false,"start":1.0,"end":4.0,"src":"master.mkv","clip":"clips/000_01.mp4"},
                {"room":"02","order":1,"attempts":1,"deaths":0,"complete_heart":true,"start":5.0,"end":9.0,"src":"master.mkv","clip":"clips/001_02.mp4"}
            ],
            "visited":[{"room":"01","attempts":2,"deaths":1,"cleared":true},{"room":"02","attempts":1,"deaths":0,"cleared":true}],
            "drops":[],
            "film":{"session":id,"start":1.0,"end":50.0,"segments":[]}
        });
        write_session(&root, mk, id, 1000, &map, &cut, None);

        let proj = build_project_for(&root, mk).unwrap();
        assert_eq!(proj.chain, vec!["01", "02"]);
        assert!(proj.map.as_ref().unwrap().strawberries_total.is_none());
        assert_eq!(
            proj.forward_path,
            vec![
                crate::state::ForwardNode { room: "01".to_string(), loop_node: false },
                crate::state::ForwardNode { room: "02".to_string(), loop_node: false },
            ]
        );
        let r01 = proj.rooms.iter().find(|r| r.name == "01").unwrap();
        assert_eq!(r01.clips.len(), 1);
        assert_eq!(r01.clips[0].kind, "clear");
        assert_eq!(r01.clips[0].label, "首次通过");
        assert!(!r01.clips[0].berry);
        assert!(r01.clips[0].entry.is_none() && r01.clips[0].exit.is_none());
        assert!(r01.clips[0].route.is_empty());
        assert!(r01.clips[0].pieces.is_empty());
        assert!(!r01.clips[0].spliced);
        assert_eq!(r01.clips[0].checkpoint_count, 0);
        assert!(r01.spawns.is_empty());
        assert!(!r01.berry);
        let r02 = proj.rooms.iter().find(|r| r.name == "02").unwrap();
        assert!(r02.heart);
        assert_eq!(r02.clips.len(), 1);
        assert_eq!(r02.clips[0].kind, "heart");
        assert_eq!(r02.clips[0].label, "吃心");
        let r99 = proj.rooms.iter().find(|r| r.name == "99").unwrap();
        assert_eq!(r99.state, "unvisited");
        assert!(r99.clips.is_empty());
        // 旧 cutlist 无 route → visits=[]（前端降级到旧线路）；clip 默认字段仍齐全
        assert!(proj.visits.is_empty());
        assert!(r02.clips[0].route.is_empty());
        assert!(!r02.clips[0].spliced);
        assert_eq!(r02.clips[0].checkpoint_count, 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn project_v3_clip_fields_visits_and_spawns() {
        let root = tmp_root("v3fields");
        let mk = "Map-V3__m0";
        let id = "20261217-010000";
        let map = json!({
            "v":1,"area_sid":"Celeste/Test","area_id":1,"mode":0,"title":"V3",
            "bounds":{"x":0,"y":0,"w":1280,"h":400},"start":"04",
            "rooms":[
                {"name":"04","bounds":{"x":0,"y":0,"w":480,"h":184},
                 "spawns":[{"rx":0.5,"ry":0.91304},{"rx":0.06667,"ry":0.91304}]},
                {"name":"04b","bounds":{"x":480,"y":0,"w":320,"h":184}},
                {"name":"05","bounds":{"x":800,"y":0,"w":480,"h":184},
                 "spawns":[{"rx":0.1,"ry":0.2}]}
            ]
        });
        let cut = json!({
            "v":2,"session":id,"fps":60,"offset_ms":0,"master_duration":60.0,
            "warnings":[],
            "clips":[
                {"id":"c000_04","room":"04","kind":"clear","order":0,"in_film":true,
                 "start":471.574,"end":570.589,"clip":"clips/000_04.mp4","entry":"03","exit":"04b","berry":false,
                 "route":[
                   {"kind":"enter","idx":0,"x":240.0,"y":168.0,"rx":0.5,"ry":0.91304,"t":471.574},
                   {"kind":"checkpoint","idx":1,"x":32.0,"y":168.0,"rx":0.06667,"ry":0.91304,"t":520.1},
                   {"kind":"exit","idx":null,"x":8.0,"y":160.0,"rx":0.01667,"ry":0.86957,"t":530.0}
                 ],
                 "pieces":[{"start":471.574,"end":520.4},{"start":534.3,"end":570.589}],
                 "spliced":true,"checkpoint_count":1},
                {"id":"c001_05","room":"05","kind":"heart","order":1,"in_film":true,
                 "start":600.0,"end":610.0,"clip":"clips/001_05.mp4","entry":"04","exit":null,"berry":false}
            ],
            "segments":[],
            "rooms":[
                {"room":"04","order":0,"attempts":3,"deaths":2,"complete_heart":false,"start":471.574,"end":570.589,"clip":"clips/000_04.mp4","berry":false},
                {"room":"05","order":1,"attempts":1,"deaths":0,"complete_heart":true,"start":600.0,"end":610.0,"clip":"clips/001_05.mp4","berry":false}
            ],
            "visited":[],
            "drops":[],
            "film":{"session":id,"start":471.574,"end":610.0,"segments":[]}
        });
        write_session(&root, mk, id, 1000, &map, &cut, None);

        let proj = build_project_for(&root, mk).unwrap();
        assert_eq!(proj.chain, vec!["04", "05"]);
        // 只有带 route 的片段生成 visits（05 无 route 的旧式 clip 不生成）
        assert_eq!(proj.visits.len(), 1);
        let v0 = &proj.visits[0];
        assert_eq!(v0.room, "04");
        assert_eq!(v0.order, Some(0));
        assert_eq!(v0.status, "done");
        assert!(v0.spliced);
        assert_eq!(v0.pieces, 2);
        assert_eq!(v0.nodes.len(), 3);
        assert_eq!(v0.nodes[0].kind, "enter");
        assert_eq!(v0.nodes[0].idx, Some(0));
        assert_eq!(v0.nodes[0].x, Some(240.0));
        assert_eq!(v0.nodes[0].y, Some(168.0));
        assert_eq!(v0.nodes[0].rx, 0.5);
        assert_eq!(v0.nodes[0].ry, 0.91304);
        assert_eq!(v0.nodes[0].t, Some(471.574));
        assert_eq!(v0.nodes[1].kind, "checkpoint");
        assert_eq!(v0.nodes[1].idx, Some(1));
        assert_eq!(v0.nodes[2].kind, "exit");
        assert_eq!(v0.nodes[2].idx, None);
        assert_eq!(v0.nodes[2].rx, 0.01667);
        assert_eq!(v0.nodes[2].t, Some(530.0));
        let r04 = proj.rooms.iter().find(|r| r.name == "04").unwrap();
        assert_eq!(r04.spawns.len(), 2);
        assert_eq!(r04.spawns[0], SpawnPoint { rx: 0.5, ry: 0.91304 });
        assert_eq!(r04.spawns[1], SpawnPoint { rx: 0.06667, ry: 0.91304 });
        assert_eq!(r04.clips.len(), 1);
        assert_eq!(r04.clips[0].route.len(), 3);
        assert_eq!(r04.clips[0].pieces.len(), 2);
        assert_eq!(r04.clips[0].pieces[0], ClipPiece { start: 471.574, end: 520.4 });
        assert!(r04.clips[0].spliced);
        assert_eq!(r04.clips[0].checkpoint_count, 1);

        let r04b = proj.rooms.iter().find(|r| r.name == "04b").unwrap();
        assert!(r04b.spawns.is_empty());
        let r05 = proj.rooms.iter().find(|r| r.name == "05").unwrap();
        assert_eq!(r05.spawns, vec![SpawnPoint { rx: 0.1, ry: 0.2 }]);
        assert!(r05.clips[0].route.is_empty());
        assert!(r05.clips[0].pieces.is_empty());
        assert!(!r05.clips[0].spliced);
        assert_eq!(r05.clips[0].checkpoint_count, 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn load_latest_project_restores_newest_map_with_clips() {
        let root = tmp_root("startup");
        let shared = test_shared(root.clone());
        let old_mk = "Map-Old__m0";
        let new_mk = "Map-New__m0";
        let old_map = json!({
            "v":1,"bounds":{"x":0,"y":0,"w":320,"h":180},"start":"01",
            "rooms":[{"name":"01","bounds":{"x":0,"y":0,"w":320,"h":180}}]
        });
        let old_cut = json!({
            "v":2,"session":"20261217-020000","fps":60,"offset_ms":0,"master_duration":10.0,
            "warnings":[],
            "clips":[{"id":"c000_01","room":"01","kind":"clear","order":0,"in_film":true,
                      "start":1.0,"end":2.0,"clip":"clips/000_01.mp4","berry":false}],
            "segments":[],"rooms":[],"visited":[],"drops":[],
            "film":{"session":"20261217-020000","start":1.0,"end":2.0,"segments":[]}
        });
        write_session(&root, old_mk, "20261217-020000", 1000, &old_map, &old_cut, None);

        let new_map = json!({
            "v":1,"area_sid":"Celeste/Test","area_id":1,"mode":0,"title":"New Map",
            "bounds":{"x":0,"y":0,"w":480,"h":184},"start":"04",
            "rooms":[{"name":"04","bounds":{"x":0,"y":0,"w":480,"h":184},
                      "spawns":[{"rx":0.5,"ry":0.91304}]}]
        });
        let new_cut = json!({
            "v":2,"session":"20261217-030000","fps":60,"offset_ms":0,"master_duration":20.0,
            "warnings":[],
            "clips":[{"id":"c000_04","room":"04","kind":"clear","order":0,"in_film":true,
                      "start":5.0,"end":8.0,"clip":"clips/000_04.mp4","berry":false,
                      "route":[{"kind":"enter","idx":0,"x":240.0,"y":168.0,"rx":0.5,"ry":0.91304,"t":5.0},
                               {"kind":"exit","rx":0.02,"ry":0.85,"t":7.8}],
                      "pieces":[{"start":5.0,"end":6.0},{"start":6.5,"end":8.0}],
                      "spliced":true,"checkpoint_count":0}],
            "segments":[],
            "rooms":[{"room":"04","order":0,"attempts":1,"deaths":0,"complete_heart":false,
                      "start":5.0,"end":8.0,"clip":"clips/000_04.mp4"}],
            "visited":[],"drops":[],
            "film":{"session":"20261217-030000","start":5.0,"end":8.0,"segments":[]}
        });
        write_session(&root, new_mk, "20261217-030000", 5_000_000, &new_map, &new_cut, None);

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            refresh_sessions(&shared).await;
            load_latest_project(&shared).await;
            let st = shared.state.read().await;
            let p = &st.project;
            assert_eq!(p.map_key.as_deref(), Some(new_mk));
            assert_eq!(p.sessions, vec!["20261217-030000".to_string()]);
            assert_eq!(p.chain, vec!["04"]);
            assert_eq!(p.visits.len(), 1);
            assert_eq!(p.visits[0].order, Some(0));
            assert_eq!(p.visits[0].nodes.len(), 2);
            assert!(p.visits[0].spliced);
            assert_eq!(p.visits[0].pieces, 2);
            let r04 = p.rooms.iter().find(|r| r.name == "04").unwrap();
            assert_eq!(r04.spawns.len(), 1);
            assert_eq!(r04.clips.len(), 1);
            assert_eq!(
                r04.clip_url.as_deref(),
                Some("/files/Map-New__m0/20261217-030000/clips/000_04.mp4")
            );
            assert_eq!(r04.clips[0].route.len(), 2);
            assert_eq!(r04.clips[0].pieces.len(), 2);
            assert!(r04.clips[0].spliced);
        });
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn project_multi_session_cutoff_and_repeated_rooms() {
        let root = tmp_root("cutoff");
        let mk = "Map-Multi__m0";
        let map = json!({
            "v":1,"bounds":{"x":0,"y":0,"w":1400,"h":400},"start":"01",
            "rooms":[
                {"name":"01","bounds":{"x":0,"y":0,"w":320,"h":180}},
                {"name":"02","bounds":{"x":320,"y":0,"w":320,"h":180}},
                {"name":"04","bounds":{"x":640,"y":0,"w":320,"h":180}},
                {"name":"04b","bounds":{"x":640,"y":200,"w":320,"h":180}},
                {"name":"05","bounds":{"x":960,"y":0,"w":320,"h":180}}
            ]
        });
        // s1：较早场次，只有 02 / 04b（04b 会被 s2 覆盖）
        let s1_cut = json!({
            "v":2,"session":"20261216-010000","fps":60,"offset_ms":0,"master_duration":30.0,
            "warnings":[],
            "clips":[
                {"id":"c000_02","room":"02","kind":"clear","order":0,"in_film":true,"start":1.0,"end":3.0,"clip":"clips/000_02.mp4","berry":false},
                {"id":"c001_04b","room":"04b","kind":"clear","order":1,"in_film":true,"start":2.0,"end":4.0,"clip":"clips/001_04b.mp4","berry":false}
            ],
            "segments":[],
            "rooms":[
                {"room":"02","order":0,"attempts":1,"deaths":0,"complete_heart":false,"start":1.0,"end":3.0,"clip":"clips/000_02.mp4"},
                {"room":"04b","order":1,"attempts":1,"deaths":0,"complete_heart":false,"start":2.0,"end":4.0,"clip":"clips/001_04b.mp4"}
            ],
            "visited":[],"drops":[],"film":{"session":"20261216-010000","start":1.0,"end":30.0,"segments":[]}
        });
        write_session(&root, mk, "20261216-010000", 1000, &map, &s1_cut, None);

        // s2：完整通关场次（map_complete），同一场次内 04 出现两次、04b 出现一次
        let s2_cut = json!({
            "v":2,"session":"20261216-020000","fps":60,"offset_ms":0,"master_duration":40.0,
            "warnings":[],
            "clips":[
                {"id":"c000_01","room":"01","kind":"clear","order":0,"in_film":true,"start":1.0,"end":3.0,"clip":"clips/000_01.mp4","berry":false},
                {"id":"c001_04","room":"04","kind":"clear","order":1,"in_film":true,"start":2.0,"end":4.0,"clip":"clips/001_04.mp4","berry":false},
                {"id":"c002_04b","room":"04b","kind":"clear","order":2,"in_film":true,"start":3.0,"end":5.0,"clip":"clips/002_04b_berry.mp4","entry":"04","exit":"04","berry":true},
                {"id":"c003_04","room":"04","kind":"clear","order":3,"in_film":true,"start":4.0,"end":6.0,"clip":"clips/003_04.mp4","entry":"04b","exit":"05","berry":false},
                {"id":"c004_05","room":"05","kind":"heart","order":4,"in_film":true,"start":5.0,"end":8.0,"clip":"clips/004_05.mp4","berry":false}
            ],
            "segments":[],
            "rooms":[
                {"room":"01","order":0,"attempts":1,"deaths":0,"complete_heart":false,"start":1.0,"end":3.0,"clip":"clips/000_01.mp4"},
                {"room":"04","order":1,"attempts":2,"deaths":1,"complete_heart":false,"start":2.0,"end":4.0,"clip":"clips/001_04.mp4","clips":[
                    {"id":"c001_04","room":"04","kind":"clear","order":1,"in_film":true,"start":2.0,"end":4.0,"clip":"clips/001_04.mp4","berry":false},
                    {"id":"c003_04","room":"04","kind":"clear","order":3,"in_film":true,"start":4.0,"end":6.0,"clip":"clips/003_04.mp4","berry":false}
                ]},
                {"room":"04b","order":2,"attempts":2,"deaths":1,"complete_heart":false,"start":3.0,"end":5.0,"clip":"clips/002_04b_berry.mp4","berry":true},
                {"room":"05","order":4,"attempts":1,"deaths":0,"complete_heart":true,"start":5.0,"end":8.0,"clip":"clips/004_05.mp4"}
            ],
            "visited":[],"drops":[],"film":{"session":"20261216-020000","start":1.0,"end":40.0,"segments":[]}
        });
        write_session(
            &root,
            mk,
            "20261216-020000",
            1_000_000,
            &map,
            &s2_cut,
            Some("{\"v\":1,\"ts\":1000000,\"type\":\"map_complete\",\"room\":\"lobby\"}\n"),
        );

        // s3：在完整通关之后开始，应被忽略
        let s3_cut = json!({
            "v":2,"session":"20261216-030000","fps":60,"offset_ms":0,"master_duration":20.0,
            "warnings":[],
            "clips":[
                {"id":"c000_01","room":"01","kind":"clear","order":0,"in_film":true,"start":0.5,"end":2.0,"clip":"clips/000_01.mp4","berry":false},
                {"id":"c001_04b","room":"04b","kind":"clear","order":1,"in_film":true,"start":1.0,"end":3.0,"clip":"clips/001_04b.mp4","berry":false},
                {"id":"c002_05","room":"05","kind":"heart","order":2,"in_film":true,"start":2.0,"end":4.0,"clip":"clips/002_05.mp4","berry":false}
            ],
            "segments":[],
            "rooms":[],
            "visited":[],"drops":[],"film":{"session":"20261216-030000","start":0.5,"end":20.0,"segments":[]}
        });
        write_session(&root, mk, "20261216-030000", 2_000_000, &map, &s3_cut, None);

        let proj = build_project_for(&root, mk).unwrap();
        assert_eq!(proj.sessions.len(), 3);
        // s1 的 02 保留；其余房间取 s2，且 s2 内重复的 04 全部保留；s3 被忽略
        assert_eq!(proj.chain, vec!["02", "01", "04", "04b", "04", "05"]);
        let fp: Vec<(String, bool)> = proj.forward_path.iter().map(|n| (n.room.clone(), n.loop_node)).collect();
        assert_eq!(
            fp,
            vec![
                ("02".to_string(), false),
                ("01".to_string(), false),
                ("04".to_string(), false),
                ("04b".to_string(), true),
                ("05".to_string(), false),
            ]
        );
        let r01 = proj.rooms.iter().find(|r| r.name == "01").unwrap();
        assert_eq!(r01.order, Some(1));
        assert_eq!(r01.clips.len(), 1);
        assert!(r01.clip_url.as_deref().unwrap().contains("/20261216-020000/"));
        let r04 = proj.rooms.iter().find(|r| r.name == "04").unwrap();
        assert_eq!(r04.order, Some(2));
        assert_eq!(r04.clips.len(), 2);
        assert!(r04.clips.iter().all(|c| c.id.starts_with("20261216-020000:")));
        assert!(r04.clip_url.as_deref().unwrap().contains("/20261216-020000/"));
        let r04b = proj.rooms.iter().find(|r| r.name == "04b").unwrap();
        assert_eq!(r04b.order, Some(3));
        assert!(r04b.berry);
        assert_eq!(r04b.clips.len(), 1);
        assert_eq!(r04b.clips[0].id, "20261216-020000:c002_04b");
        assert!(r04b.clips[0].url.as_deref().unwrap().contains("/20261216-020000/"));
        assert!(r04b.clips.iter().all(|c| !c.id.starts_with("20261216-030000:")));
        let r05 = proj.rooms.iter().find(|r| r.name == "05").unwrap();
        assert!(r05.heart);
        assert_eq!(r05.order, Some(5));
        assert_eq!(r05.clips.len(), 1);
        assert!(r05.clip_url.as_deref().unwrap().contains("/20261216-020000/"));
        let _ = fs::remove_dir_all(&root);
    }

    fn test_shared(out_root: PathBuf) -> Arc<Shared> {
        use std::sync::atomic::AtomicBool;
        let (ws_tx, _) = tokio::sync::broadcast::channel::<String>(4);
        let (obs_req_tx, _) = tokio::sync::mpsc::unbounded_channel::<crate::obs::ObsReq>();
        let (obs_events, _) = tokio::sync::broadcast::channel::<crate::obs::ObsEvent>(4);
        let (rec_tx, _) = tokio::sync::mpsc::unbounded_channel::<crate::recorder::RecMsg>();
        let (live_tx, _) = tokio::sync::mpsc::unbounded_channel::<LiveTrigger>();
        let ledger_root = std::env::temp_dir();
        let cfg = crate::config::Config {
            project_root: out_root.clone(),
            software_root: out_root.clone(),
            out_root: out_root.clone(),
            ledger_root: ledger_root.clone(),
            out_root_default: out_root.clone(),
            ledger_root_default: ledger_root.clone(),
            obs_ws: "ws://127.0.0.1:4455".to_string(),
            obs_password: String::new(),
            obs_scene: None,
            port: 0,
            token: String::new(),
            python: "python".to_string(),
            cut_py: PathBuf::from("cut.py"),
            plugins_root: std::env::temp_dir(),
            frontend_dist: std::env::temp_dir(),
        };
        let paths = std::sync::RwLock::new(crate::state::PathsState {
            out_root: out_root.clone(),
            ledger_root,
        });
        Arc::new(Shared {
            cfg,
            state: tokio::sync::RwLock::new(crate::state::AppState::default()),
            dirty: AtomicBool::new(false),
            state_notify: tokio::sync::Notify::new(),
            ws_tx,
            obs_req_tx,
            obs_events,
            rec_tx,
            obs_connected: AtomicBool::new(false),
            analyze: std::sync::Mutex::new(crate::state::AnalyzeRegistry::default()),
            paths,
            live: std::sync::RwLock::new(None),
            live_clip_gate: tokio::sync::Mutex::new(()),
            live_tx,
        })
    }

    #[test]
    fn select_room_with_clip_picks_clip_url() {
        let root = tmp_root("selectclip");
        let shared = test_shared(root.clone());
        let proj = ProjectView {
            rooms: vec![ProjectRoom {
                name: "04b".to_string(),
                bounds: Bounds::default(),
                state: "cleared".to_string(),
                attempts: 1,
                deaths: 0,
                order: Some(3),
                heart: false,
                clip_url: Some("/files/mk/s1/clips/003_04b_berry.mp4".to_string()),
                berry: true,
                clips: vec![
                    RoomClip {
                        id: "s1:c003_04b".to_string(),
                        kind: "clear".to_string(),
                        label: "草莓后通过".to_string(),
                        url: Some("/files/mk/s1/clips/003_04b_berry.mp4".to_string()),
                        start: 1.0,
                        end: 2.0,
                        order: Some(3),
                        in_film: true,
                        berry: true,
                        entry: Some("04".to_string()),
                        exit: Some("04".to_string()),
                        route: Vec::new(),
                        pieces: Vec::new(),
                        spliced: false,
                        checkpoint_count: 0,
                    },
                    RoomClip {
                        id: "s1:x000_04b".to_string(),
                        kind: "berry_fail".to_string(),
                        label: "拿草莓时死亡".to_string(),
                        url: None,
                        start: 3.0,
                        end: 4.0,
                        order: None,
                        in_film: false,
                        berry: true,
                        entry: Some("04".to_string()),
                        exit: None,
                        route: Vec::new(),
                        pieces: Vec::new(),
                        spliced: false,
                        checkpoint_count: 0,
                    },
                ],
                spawns: Vec::new(),
            }],
            ..ProjectView::default()
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            shared.state.write().await.project = proj;
            // 省略 clip：用房间主片段
            let p = select_room(&shared, &json!({"room":"04b"})).await.unwrap();
            assert_eq!(p["url"], "/files/mk/s1/clips/003_04b_berry.mp4");
            // 指定 clip：用对应片段 url
            let p = select_room(&shared, &json!({"room":"04b","clip":"s1:x000_04b"}))
                .await
                .unwrap();
            assert_eq!(p["room"], "04b");
            assert!(p["url"].is_null());
            let p = select_room(&shared, &json!({"room":"04b","clip":"s1:c003_04b"}))
                .await
                .unwrap();
            assert_eq!(p["url"], "/files/mk/s1/clips/003_04b_berry.mp4");
            // 不存在的 clip 报错
            assert!(select_room(&shared, &json!({"room":"04b","clip":"nope"}))
                .await
                .is_err());
        });
        let _ = fs::remove_dir_all(&root);
    }

    fn write_room_files(dir: &Path, clips: &[&str], with_film: bool) {
        fs::write(dir.join("master.mkv"), b"master").unwrap();
        let cdir = dir.join("clips");
        fs::create_dir_all(&cdir).unwrap();
        for name in clips {
            fs::write(cdir.join(name), b"clip").unwrap();
        }
        if with_film {
            fs::write(dir.join("film.mp4"), b"film").unwrap();
        }
    }

    #[test]
    fn delete_room_removes_room_from_sessions_and_project() {
        let root = tmp_root("delroom_ok");
        let shared = test_shared(root.clone());
        let mk = "Map-DelRoom__m0";
        let map = json!({
            "v":1,"area_sid":"Celeste/Test","area_id":1,"mode":0,"title":"DelRoom",
            "bounds":{"x":0,"y":0,"w":960,"h":180},"start":"01",
            "rooms":[
                {"name":"01","bounds":{"x":0,"y":0,"w":320,"h":180}},
                {"name":"02","bounds":{"x":320,"y":0,"w":320,"h":180}},
                {"name":"03","bounds":{"x":640,"y":0,"w":320,"h":180}}
            ]
        });
        let make_cut = |id: &str| json!({
            "v":2,"session":id,"fps":60,"offset_ms":0,"master_duration":30.0,"warnings":[],
            "clips":[
                {"id":"c000_01","room":"01","kind":"clear","order":0,"in_film":true,"start":1.0,"end":2.0,"clip":"clips/000_01.mp4","berry":false},
                {"id":"c001_02","room":"02","kind":"clear","order":1,"in_film":true,"start":3.0,"end":4.0,"clip":"clips/001_02.mp4","berry":false,
                 "route":[{"kind":"enter","x":1.0,"y":2.0,"rx":0.5,"ry":0.5,"t":3.0}]},
                {"id":"x000_02","room":"02","kind":"berry_fail","order":null,"in_film":false,"start":4.5,"end":5.0,"clip":"clips/extra_00_02_berryfail.mp4","berry":true}
            ],
            "segments":[
                {"id":"c000_01","room":"01","kind":"clear","order":0,"in_film":true,"start":1.0,"end":2.0,"clip":"clips/000_01.mp4","berry":false},
                {"id":"c001_02","room":"02","kind":"clear","order":1,"in_film":true,"start":3.0,"end":4.0,"clip":"clips/001_02.mp4","berry":false,
                 "route":[{"kind":"enter","x":1.0,"y":2.0,"rx":0.5,"ry":0.5,"t":3.0}]}
            ],
            "rooms":[
                {"room":"01","order":0,"attempts":2,"deaths":1,"complete_heart":false,"start":1.0,"end":2.0,"clip":"clips/000_01.mp4"},
                {"room":"02","order":1,"attempts":3,"deaths":2,"complete_heart":false,"start":3.0,"end":4.0,"clip":"clips/001_02.mp4"}
            ],
            "visited":[
                {"room":"01","attempts":2,"deaths":1,"cleared":true,"berry":false},
                {"room":"02","attempts":3,"deaths":2,"cleared":true,"berry":false}
            ],
            "drops":[],"film":{"session":id,"start":1.0,"end":5.0,"segments":[]}
        });
        let s1 = write_session(&root, mk, "20261217-100000", 1000, &map, &make_cut("20261217-100000"), None);
        let s2 = write_session(&root, mk, "20261217-110000", 2_000_000, &map, &make_cut("20261217-110000"), None);
        for d in [&s1, &s2] {
            write_room_files(d, &["000_01.mp4", "001_02.mp4", "extra_00_02_berryfail.mp4"], true);
        }

        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let proj = rebuild_project(&shared, mk).await.unwrap();
            assert!(proj.chain.contains(&"02".to_string()));
            assert!(proj.visits.iter().any(|v| v.room == "02"));
            select_room(&shared, &json!({"room":"02"})).await.unwrap();
            assert_eq!(shared.state.read().await.selection.room.as_deref(), Some("02"));

            let res = delete_room(&shared, &json!({"room":"02"})).await.unwrap();
            assert_eq!(res["room"], "02");
            assert_eq!(res["map_key"], mk);
            assert_eq!(res["sessions_touched"], 2);
            assert_eq!(res["files_removed"], 6);

            for d in [&s1, &s2] {
                let cl: Value = serde_json::from_str(&fs::read_to_string(d.join("cutlist.json")).unwrap()).unwrap();
                for key in ["clips", "segments", "rooms", "visited"] {
                    let arr = cl[key].as_array().unwrap();
                    assert!(!arr.iter().any(|x| x["room"].as_str() == Some("02")), "{key} still has 02");
                }
                assert!(cl["clips"].as_array().unwrap().iter().any(|x| x["room"].as_str() == Some("01")));
                assert!(cl["visited"].as_array().unwrap().iter().any(|x| x["room"].as_str() == Some("01")));
                assert!(!d.join("clips/001_02.mp4").exists());
                assert!(!d.join("clips/extra_00_02_berryfail.mp4").exists());
                assert!(!d.join("film.mp4").exists());
                assert!(d.join("clips/000_01.mp4").is_file());
                assert!(d.join("master.mkv").is_file());
                assert!(d.join("session.json").is_file());
                assert!(d.join("map.json").is_file());
                assert!(d.join("cutlist.json").is_file());
            }

            let st = shared.state.read().await;
            assert!(st.selection.room.is_none());
            assert!(st.player.room.is_none());
            assert_eq!(st.project.map_key.as_deref(), Some(mk));
            assert_eq!(st.project.chain, vec!["01".to_string()]);
            assert!(!st.project.visits.iter().any(|v| v.room == "02"));
            let r02 = st.project.rooms.iter().find(|r| r.name == "02").unwrap();
            assert_eq!(r02.state, "unvisited");
            assert!(r02.clips.is_empty());
            assert!(r02.clip_url.is_none());
            let r01 = st.project.rooms.iter().find(|r| r.name == "01").unwrap();
            assert_eq!(r01.state, "cleared");
            assert_eq!(st.session_list.len(), 2);
            assert!(st.session_list.iter().all(|s| s.rooms == 1));
        });
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_room_rejects_and_preserves_other_files() {
        let root = tmp_root("delroom_err");
        let mk = "Map-DelErr__m0";
        let map = json!({
            "v":1,"bounds":{"x":0,"y":0,"w":960,"h":180},"start":"01",
            "rooms":[
                {"name":"01","bounds":{"x":0,"y":0,"w":320,"h":180}},
                {"name":"02","bounds":{"x":320,"y":0,"w":320,"h":180}},
                {"name":"03","bounds":{"x":640,"y":0,"w":320,"h":180}}
            ]
        });
        let cut = json!({
            "v":2,"session":"20261217-120000","fps":60,"offset_ms":0,"master_duration":20.0,"warnings":[],
            "clips":[
                {"id":"c000_01","room":"01","kind":"clear","order":0,"in_film":true,"start":1.0,"end":2.0,"clip":"clips/000_01.mp4","berry":false},
                {"id":"x000_02","room":"02","kind":"berry_fail","order":null,"in_film":false,"start":3.0,"end":4.0,"clip":"../master.mkv","berry":true}
            ],
            "segments":[],
            "rooms":[
                {"room":"01","order":0,"attempts":1,"deaths":0,"complete_heart":false,"start":1.0,"end":2.0,"clip":"clips/000_01.mp4"},
                {"room":"02","order":1,"attempts":1,"deaths":0,"complete_heart":false,"start":3.0,"end":4.0,"clip":"../master.mkv"}
            ],
            "visited":[],
            "drops":[],"film":{"session":"20261217-120000","start":1.0,"end":4.0,"segments":[]}
        });
        let dir = write_session(&root, mk, "20261217-120000", 1000, &map, &cut, None);
        write_room_files(&dir, &["000_01.mp4"], false);
        let shared = test_shared(root.clone());
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            rebuild_project(&shared, mk).await.unwrap();
            shared.state.write().await.recorder.state = "recording".to_string();
            let e = delete_room(&shared, &json!({"room":"02"})).await.unwrap_err();
            assert!(e.contains("录制中"), "e={e}");
            let cl: Value = serde_json::from_str(&fs::read_to_string(dir.join("cutlist.json")).unwrap()).unwrap();
            assert!(cl["clips"].as_array().unwrap().iter().any(|x| x["room"] == "02"));
            shared.state.write().await.recorder.state = "idle".to_string();

            let e = delete_room(&shared, &json!({"room":"nope"})).await.unwrap_err();
            assert_eq!(e, "房间不存在: nope");
            let e = delete_room(&shared, &json!({"room":"03"})).await.unwrap_err();
            assert_eq!(e, "该房间当前没有可删除的片段记录");
            let e = delete_room(&shared, &json!({"room":"02","map_key":"../escape"})).await.unwrap_err();
            assert!(e.contains("非法 map_key"), "e={e}");

            let res = delete_room(&shared, &json!({"room":"02"})).await.unwrap();
            assert_eq!(res["sessions_touched"], 1);
            // 恶意相对路径被拒绝，master 与其他房间文件保留
            assert_eq!(res["files_removed"], 0);
            assert!(dir.join("master.mkv").is_file());
            assert!(dir.join("clips/000_01.mp4").is_file());
            assert!(dir.join("session.json").is_file());
            assert!(dir.join("map.json").is_file());
            let cl: Value = serde_json::from_str(&fs::read_to_string(dir.join("cutlist.json")).unwrap()).unwrap();
            assert!(!cl["clips"].as_array().unwrap().iter().any(|x| x["room"] == "02"));
            assert!(cl["clips"].as_array().unwrap().iter().any(|x| x["room"] == "01"));
        });
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_project_switches_and_clears() {
        let root = tmp_root("delproj_ok");
        let shared = test_shared(root.clone());
        let raw = root.join("raw");
        fs::create_dir_all(&raw).unwrap();
        fs::write(raw.join("keep.txt"), b"x").unwrap();
        let mk_a = "Map-A__m0";
        let mk_b = "Map-B__m0";
        for (mk, id, start) in [(mk_a, "20261217-130000", 1000u64), (mk_b, "20261217-140000", 2_000_000u64)] {
            let map = json!({
                "v":1,"bounds":{"x":0,"y":0,"w":640,"h":180},"start":"01",
                "rooms":[
                    {"name":"01","bounds":{"x":0,"y":0,"w":320,"h":180}},
                    {"name":"02","bounds":{"x":320,"y":0,"w":320,"h":180}}
                ]
            });
            let cut = json!({
                "v":2,"session":id,"fps":60,"offset_ms":0,"master_duration":10.0,"warnings":[],
                "clips":[{"id":"c000_01","room":"01","kind":"clear","order":0,"in_film":true,"start":1.0,"end":2.0,"clip":"clips/000_01.mp4","berry":false}],
                "segments":[],
                "rooms":[{"room":"01","order":0,"attempts":1,"deaths":0,"complete_heart":false,"start":1.0,"end":2.0,"clip":"clips/000_01.mp4"}],
                "visited":[],"drops":[],"film":{"session":id,"start":1.0,"end":2.0,"segments":[]}
            });
            let d = write_session(&root, mk, id, start, &map, &cut, None);
            write_room_files(&d, &["000_01.mp4"], true);
        }
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            rebuild_project(&shared, mk_a).await.unwrap();
            select_room(&shared, &json!({"room":"01"})).await.unwrap();
            let res = delete_project(&shared, &json!({"map_key": mk_a})).await.unwrap();
            assert_eq!(res["map_key"], mk_a);
            assert_eq!(res["sessions_removed"], 1);
            assert!(!root.join(mk_a).exists());
            {
                let st = shared.state.read().await;
                assert_eq!(st.session_list.len(), 1);
                assert_eq!(st.session_list[0].map_key, mk_b);
                assert_eq!(st.project.map_key.as_deref(), Some(mk_b));
                assert!(st.selection.room.is_none());
                assert!(st.player.room.is_none());
            }
            // 省略 map_key 取当前项目（B，最后一张）
            let res = delete_project(&shared, &json!({})).await.unwrap();
            assert_eq!(res["map_key"], mk_b);
            assert_eq!(res["sessions_removed"], 1);
            assert!(!root.join(mk_b).exists());
            let st = shared.state.read().await;
            assert!(st.project.map_key.is_none());
            assert!(st.project.rooms.is_empty());
            assert!(st.project.chain.is_empty());
            assert!(st.project.visits.is_empty());
            assert!(st.session_list.is_empty());
            assert!(st.selection.room.is_none());
            assert!(raw.join("keep.txt").is_file());
        });
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_project_rejects_invalid() {
        let root = tmp_root("delproj_err");
        let shared = test_shared(root.clone());
        let mk = "Map-Keep__m0";
        let map = json!({
            "v":1,"bounds":{"x":0,"y":0,"w":320,"h":180},"start":"01",
            "rooms":[{"name":"01","bounds":{"x":0,"y":0,"w":320,"h":180}}]
        });
        let cut = json!({
            "v":2,"session":"20261217-150000","fps":60,"offset_ms":0,"master_duration":5.0,"warnings":[],
            "clips":[],"segments":[],"rooms":[],"visited":[],"drops":[],
            "film":{"session":"20261217-150000","start":0.0,"end":5.0,"segments":[]}
        });
        let d = write_session(&root, mk, "20261217-150000", 1000, &map, &cut, None);
        write_room_files(&d, &[], false);
        let raw = root.join("raw");
        fs::create_dir_all(&raw).unwrap();
        fs::write(raw.join("keep.txt"), b"x").unwrap();

        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            // 默认项目为空且未传 map_key
            let e = delete_project(&shared, &json!({})).await.unwrap_err();
            assert!(e.contains("缺少参数"), "e={e}");
            shared.state.write().await.recorder.state = "recording".to_string();
            let e = delete_project(&shared, &json!({"map_key": mk})).await.unwrap_err();
            assert!(e.contains("录制中"), "e={e}");
            shared.state.write().await.recorder.state = "idle".to_string();

            let e = delete_project(&shared, &json!({"map_key":"Map-Nope__m0"})).await.unwrap_err();
            assert!(e.contains("找不到该地图的输出目录"), "e={e}");
            for bad in ["..", ".", "a/b", "a\\b", "../x", "a..b", ""] {
                let e = delete_project(&shared, &json!({"map_key": bad})).await.unwrap_err();
                assert!(e.contains("非法 map_key"), "bad={bad} e={e}");
            }
            assert!(root.join(mk).is_dir());
            assert!(raw.join("keep.txt").is_file());
            assert!(d.join("master.mkv").is_file());
        });
        let _ = fs::remove_dir_all(&root);
    }

    fn tofu_map() -> Value {
        json!({
            "v":1,"area_sid":"Celeste/StrawberryJam2021-5-Grandmaster","area_id":30,"mode":0,
            "title":"Strawberry Jam 2021 - Grandmaster - Tofu","bounds":{"x":0,"y":0,"w":1600,"h":600},
            "start":"Atrium",
            "rooms":[
                {"name":"Atrium","bounds":{"x":0,"y":0,"w":320,"h":180}},
                {"name":"Veranda","bounds":{"x":320,"y":0,"w":320,"h":180}},
                {"name":"Oxbow","bounds":{"x":640,"y":0,"w":320,"h":180}},
                {"name":"Pier","bounds":{"x":960,"y":0,"w":320,"h":180}},
                {"name":"Backstreet","bounds":{"x":1280,"y":0,"w":320,"h":180}},
                {"name":"Opulence","bounds":{"x":0,"y":200,"w":320,"h":180}},
                {"name":"Rat Run","bounds":{"x":320,"y":200,"w":320,"h":180}},
                {"name":"Zigzag","bounds":{"x":640,"y":200,"w":320,"h":180}},
                {"name":"Lotus","bounds":{"x":960,"y":200,"w":320,"h":180}}
            ]
        })
    }

    fn tofu_cutlist(id: &str) -> Value {
        let specs: Vec<(&str, &str, &str, Option<&str>, Option<&str>, f64, &str)> = vec![
            ("c000_Atrium", "Atrium", "clear", None, Some("Veranda"), 57.686, "clips/000_Atrium.mp4"),
            ("c001_Veranda", "Veranda", "clear", Some("Atrium"), Some("Oxbow"), 112.814, "clips/001_Veranda.mp4"),
            ("c002_Oxbow", "Oxbow", "clear", Some("Veranda"), Some("Veranda"), 152.375, "clips/002_Oxbow.mp4"),
            ("c003_Veranda", "Veranda", "clear", Some("Oxbow"), Some("Oxbow"), 183.616, "clips/003_Veranda.mp4"),
            ("c004_Oxbow", "Oxbow", "clear", Some("Veranda"), Some("Veranda"), 186.942, "clips/004_Oxbow.mp4"),
            ("c005_Veranda", "Veranda", "clear", Some("Oxbow"), Some("Oxbow"), 207.96, "clips/005_Veranda.mp4"),
            ("c006_Oxbow", "Oxbow", "clear", Some("Veranda"), Some("Veranda"), 208.992, "clips/006_Oxbow.mp4"),
            ("c007_Veranda", "Veranda", "clear", Some("Oxbow"), Some("Pier"), 220.013, "clips/007_Veranda.mp4"),
            ("c008_Pier", "Pier", "clear", Some("Veranda"), Some("Backstreet"), 297.219, "clips/008_Pier.mp4"),
            ("c009_Backstreet", "Backstreet", "clear", Some("Pier"), Some("Opulence"), 401.771, "clips/009_Backstreet.mp4"),
            ("c010_Opulence", "Opulence", "clear", Some("Backstreet"), Some("Rat Run"), 468.818, "clips/010_Opulence.mp4"),
            ("c011_Rat_Run", "Rat Run", "clear", Some("Opulence"), Some("Zigzag"), 495.554, "clips/011_Rat_Run.mp4"),
            ("c012_Zigzag", "Zigzag", "clear", Some("Rat Run"), Some("Lotus"), 537.933, "clips/012_Zigzag.mp4"),
            ("c013_Lotus", "Lotus", "heart", Some("Zigzag"), None, 558.332, "clips/013_Lotus.mp4"),
        ];
        let clips: Vec<Value> = specs
            .iter()
            .enumerate()
            .map(|(i, (cid, room, kind, entry, exit, start, clip))| {
                let route = if *cid == "c000_Atrium" || *cid == "c007_Veranda" {
                    json!([{"kind":"enter","rx":0.1,"ry":0.1,"t":start}])
                } else {
                    json!([])
                };
                json!({
                    "id": cid,
                    "room": room,
                    "kind": kind,
                    "order": i,
                    "in_film": true,
                    "start": start,
                    "end": start + 2.0,
                    "clear_ts": start,
                    "src": "master.mkv",
                    "clip": clip,
                    "berry": false,
                    "entry": entry,
                    "exit": exit,
                    "route": route,
                    "pieces": [],
                    "spliced": false,
                    "checkpoint_count": 0
                })
            })
            .collect();
        let rooms: Vec<Value> = specs
            .iter()
            .enumerate()
            .map(|(i, (_, room, _, _, _, start, clip))| {
                json!({
                    "room": room,
                    "order": i,
                    "attempts": 1,
                    "deaths": 0,
                    "complete_heart": *room == "Lotus",
                    "start": start,
                    "end": start + 2.0,
                    "src": "master.mkv",
                    "clip": clip
                })
            })
            .collect();
        json!({
            "v":2,
            "session": id,
            "fps":60,
            "offset_ms":0,
            "master_duration":600.0,
            "warnings":[],
            "clips": clips,
            "segments": [],
            "rooms": rooms,
            "visited": [],
            "drops": [],
            "film": {"session": id, "start": 57.0, "end": 580.0, "segments": []}
        })
    }

    fn tofu_fixture(root: &Path, mk: &str, id: &str) {
        write_session(root, mk, id, 1000, &tofu_map(), &tofu_cutlist(id), None);
    }

    fn sequence_clip_ids(proj: &ProjectView) -> Vec<String> {
        let mut items: Vec<(i64, String)> = proj
            .rooms
            .iter()
            .flat_map(|r| r.clips.iter())
            .filter(|c| c.in_film)
            .map(|c| (c.order.unwrap_or(i64::MAX), c.id.clone()))
            .collect();
        items.sort_by(|a, b| a.0.cmp(&b.0));
        items.into_iter().map(|x| x.1).collect()
    }

    #[test]
    fn project_smart_order_tofu_drops_retries() {
        let root = tmp_root("tofu_smart");
        let mk = "StrawberryJam2021-5-Grandmaster-tofu__m0";
        let id = "20261217-203137";
        tofu_fixture(&root, mk, id);

        let proj = build_project_for(&root, mk).unwrap();
        assert!(!proj.render_custom);
        assert_eq!(
            proj.chain,
            vec![
                "Atrium",
                "Veranda",
                "Oxbow",
                "Veranda",
                "Pier",
                "Backstreet",
                "Opulence",
                "Rat Run",
                "Zigzag",
                "Lotus"
            ]
        );
        let selected = sequence_clip_ids(&proj);
        let expected: Vec<String> = [
            "c000_Atrium",
            "c001_Veranda",
            "c002_Oxbow",
            "c007_Veranda",
            "c008_Pier",
            "c009_Backstreet",
            "c010_Opulence",
            "c011_Rat_Run",
            "c012_Zigzag",
            "c013_Lotus",
        ]
        .iter()
        .map(|cid| format!("{id}:{cid}"))
        .collect();
        assert_eq!(selected, expected);
        // 序列下标即 order 0..9
        let mut orders: Vec<i64> = proj
            .rooms
            .iter()
            .flat_map(|r| r.clips.iter())
            .filter(|c| c.in_film)
            .map(|c| c.order.unwrap())
            .collect();
        orders.sort();
        assert_eq!(orders, (0..10).collect::<Vec<i64>>());

        for excluded in ["c003_Veranda", "c004_Oxbow", "c005_Veranda", "c006_Oxbow"] {
            let cid = format!("{id}:{excluded}");
            let c = proj
                .rooms
                .iter()
                .flat_map(|r| r.clips.iter())
                .find(|c| c.id == cid)
                .expect("excluded clip should stay in rooms[].clips");
            assert!(c.order.is_none(), "{excluded} order={:?}", c.order);
            assert!(!c.in_film, "{excluded} should not be in film");
            assert!(c.url.is_some());
        }
        assert_eq!(proj.visits.len(), 2);
        assert_eq!(proj.visits[0].room, "Atrium");
        assert_eq!(proj.visits[0].order, Some(0));
        assert_eq!(proj.visits[1].room, "Veranda");
        assert_eq!(proj.visits[1].order, Some(3));
        assert_eq!(
            proj.rooms.iter().find(|r| r.name == "Veranda").unwrap().order,
            Some(1)
        );
        assert_eq!(
            proj.rooms.iter().find(|r| r.name == "Oxbow").unwrap().order,
            Some(2)
        );
        let fp: Vec<String> = proj.forward_path.iter().map(|n| n.room.clone()).collect();
        assert_eq!(
            fp,
            vec![
                "Atrium",
                "Veranda",
                "Oxbow",
                "Pier",
                "Backstreet",
                "Opulence",
                "Rat Run",
                "Zigzag",
                "Lotus"
            ]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn project_smart_order_preserves_04_04b_04_05() {
        let root = tmp_root("smart_04loop");
        let mk = "Map-SmartLoop__m0";
        let id = "20261217-210000";
        let map = json!({
            "v":1,"bounds":{"x":0,"y":0,"w":1280,"h":400},"start":"04",
            "rooms":[
                {"name":"04","bounds":{"x":0,"y":0,"w":480,"h":184}},
                {"name":"04b","bounds":{"x":480,"y":0,"w":320,"h":184}},
                {"name":"05","bounds":{"x":800,"y":0,"w":480,"h":184}}
            ]
        });
        let cut = json!({
            "v":2,"session":id,"fps":60,"offset_ms":0,"master_duration":60.0,"warnings":[],
            "clips":[
                {"id":"c000_04","room":"04","kind":"clear","order":0,"in_film":true,
                 "start":1.0,"end":3.0,"clip":"clips/000_04.mp4","berry":false,
                 "entry":"03","exit":"04b"},
                {"id":"c001_04b","room":"04b","kind":"clear","order":1,"in_film":true,
                 "start":5.0,"end":7.0,"clip":"clips/001_04b.mp4","berry":false,
                 "entry":"04","exit":"04"},
                {"id":"c002_04","room":"04","kind":"clear","order":2,"in_film":true,
                 "start":10.0,"end":12.0,"clip":"clips/002_04.mp4","berry":false,
                 "entry":"04b","exit":"05"},
                {"id":"c003_05","room":"05","kind":"heart","order":3,"in_film":true,
                 "start":15.0,"end":17.0,"clip":"clips/003_05.mp4","berry":false,
                 "entry":"04","exit":null}
            ],
            "segments":[],
            "rooms":[
                {"room":"04","order":0,"attempts":2,"deaths":1,"complete_heart":false,"start":1.0,"end":12.0,"clip":"clips/000_04.mp4"},
                {"room":"04b","order":1,"attempts":1,"deaths":0,"complete_heart":false,"start":5.0,"end":7.0,"clip":"clips/001_04b.mp4"},
                {"room":"04","order":2,"attempts":2,"deaths":1,"complete_heart":false,"start":10.0,"end":12.0,"clip":"clips/002_04.mp4"},
                {"room":"05","order":3,"attempts":1,"deaths":0,"complete_heart":true,"start":15.0,"end":17.0,"clip":"clips/003_05.mp4"}
            ],
            "visited":[],"drops":[],
            "film":{"session":id,"start":1.0,"end":17.0,"segments":[]}
        });
        write_session(&root, mk, id, 1000, &map, &cut, None);
        let proj = build_project_for(&root, mk).unwrap();
        assert_eq!(proj.chain, vec!["04", "04b", "04", "05"]);
        let expected: Vec<String> = ["c000_04", "c001_04b", "c002_04", "c003_05"]
            .iter()
            .map(|cid| format!("{id}:{cid}"))
            .collect();
        assert_eq!(sequence_clip_ids(&proj), expected);
        assert_eq!(
            proj.rooms.iter().find(|r| r.name == "04").unwrap().order,
            Some(0)
        );
        assert_eq!(
            proj.rooms.iter().find(|r| r.name == "04b").unwrap().order,
            Some(1)
        );
        let r04 = proj.rooms.iter().find(|r| r.name == "04").unwrap();
        assert_eq!(r04.clips.len(), 2);
        assert_eq!(r04.clips[0].order, Some(0));
        assert_eq!(r04.clips[1].order, Some(2));
        assert!(r04.clips.iter().all(|c| c.in_film));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cutlist_parses_clear_ts() {
        let v = json!({
            "v":2,
            "clips":[
                {"id":"c000_A","room":"A","kind":"clear","order":0,"in_film":true,
                 "start":10.0,"end":12.0,"clear_ts":2.5,"clip":"clips/000_A.mp4","berry":false}
            ],
            "segments":[], "rooms":[], "visited":[], "warnings":[]
        });
        let cl = parse_cutlist(&v);
        assert_eq!(cl.clips.len(), 1);
        assert_eq!(cl.clips[0].clear_ts, Some(2.5));
    }

    #[test]
    fn render_set_order_reorders_subset_and_adds_candidate() {
        let root = tmp_root("render_set");
        let mk = "StrawberryJam2021-5-Grandmaster-tofu__m0";
        let id = "20261217-203137";
        tofu_fixture(&root, mk, id);
        let shared = test_shared(root.clone());
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let proj = rebuild_project(&shared, mk).await.unwrap();
            assert!(!proj.render_custom);

            let ids: Vec<String> = ["c007_Veranda", "c000_Atrium", "c003_Veranda", "c013_Lotus"]
                .iter()
                .map(|cid| format!("{id}:{cid}"))
                .collect();
            let res = set_render_order(
                &shared,
                &json!({"clip_ids": ids, "map_key": mk}),
            )
            .await
            .unwrap();
            assert_eq!(res["map_key"], mk);
            assert_eq!(res["count"], 4);
            assert_eq!(res["custom"], true);

            let path = root.join(mk).join("render_order.json");
            let disk: Value =
                serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(disk["v"], 1);
            assert_eq!(disk["clips"], json!(ids));
            assert!(!disk["updated_iso"].as_str().unwrap().is_empty());

            let p = {
                let s = shared.state.read().await;
                s.project.clone()
            };
            assert!(p.render_custom);
            assert_eq!(p.chain, vec!["Veranda", "Atrium", "Veranda", "Lotus"]);
            assert_eq!(p.visits.len(), 2);
            assert_eq!(p.visits[0].room, "Veranda");
            assert_eq!(p.visits[0].order, Some(0));
            assert_eq!(p.visits[1].room, "Atrium");
            assert_eq!(p.visits[1].order, Some(1));

            let all_clips = || {
                p.rooms
                    .iter()
                    .flat_map(|r| r.clips.iter())
                    .cloned()
                    .collect::<Vec<_>>()
            };
            let veranda = p.rooms.iter().find(|r| r.name == "Veranda").unwrap();
            assert_eq!(veranda.order, Some(0));
            assert_eq!(veranda.clips.len(), 4);
            let find = |cid: &str| {
                all_clips()
                    .into_iter()
                    .find(|c| c.id == format!("{id}:{cid}"))
                    .unwrap()
            };
            assert_eq!(find("c007_Veranda").order, Some(0));
            assert!(find("c007_Veranda").in_film);
            assert_eq!(find("c001_Veranda").order, None);
            assert!(!find("c001_Veranda").in_film);
            // 原被智能排除的候选可重新加入顺序
            assert_eq!(find("c003_Veranda").order, Some(2));
            assert!(find("c003_Veranda").in_film);
            assert_eq!(find("c005_Veranda").order, None);
            assert!(!find("c005_Veranda").in_film);
            assert_eq!(find("c000_Atrium").order, Some(1));
            assert!(find("c000_Atrium").in_film);
            assert_eq!(find("c013_Lotus").order, Some(3));
            assert!(find("c013_Lotus").in_film);
            for cid in ["c002_Oxbow", "c004_Oxbow", "c006_Oxbow", "c008_Pier"] {
                assert_eq!(find(cid).order, None);
                assert!(!find(cid).in_film);
            }
            assert_eq!(
                p.rooms.iter().find(|r| r.name == "Atrium").unwrap().order,
                Some(1)
            );
            assert_eq!(
                p.rooms.iter().find(|r| r.name == "Lotus").unwrap().order,
                Some(3)
            );
            assert_eq!(
                p.rooms.iter().find(|r| r.name == "Oxbow").unwrap().order,
                None
            );
            let pairs = collect_render_order(&p);
            let expected_pairs: Vec<(String, String)> = [
                "c007_Veranda",
                "c000_Atrium",
                "c003_Veranda",
                "c013_Lotus",
            ]
            .iter()
            .map(|cid| (id.to_string(), cid.to_string()))
            .collect();
            assert_eq!(pairs, expected_pairs);

            // 重新从磁盘构建保持一致
            let again = build_project_for(&root, mk).unwrap();
            assert!(again.render_custom);
            assert_eq!(again.chain, p.chain);
            assert_eq!(collect_render_order(&again), expected_pairs);

            // 允许空数组
            let res = set_render_order(&shared, &json!({"clip_ids": []})).await.unwrap();
            assert_eq!(res["map_key"], mk);
            assert_eq!(res["count"], 0);
            assert_eq!(res["custom"], true);
            let disk: Value =
                serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(disk["clips"], json!([]));
            let p = {
                let s = shared.state.read().await;
                s.project.clone()
            };
            assert!(p.render_custom);
            assert!(p.chain.is_empty());
            assert!(p.visits.is_empty());
            for c in p.rooms.iter().flat_map(|r| r.clips.iter()) {
                assert!(c.order.is_none());
                assert!(!c.in_film);
            }
            assert_eq!(
                p.rooms.iter().find(|r| r.name == "Atrium").unwrap().state,
                "cleared"
            );
            let again = build_project_for(&root, mk).unwrap();
            assert!(again.render_custom);
            assert!(again.chain.is_empty());
        });
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn render_set_order_rejects_invalid_and_recording() {
        let root = tmp_root("render_err");
        let mk = "StrawberryJam2021-5-Grandmaster-tofu__m0";
        let id = "20261217-203137";
        tofu_fixture(&root, mk, id);
        let shared = test_shared(root.clone());
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            rebuild_project(&shared, mk).await.unwrap();
            let known = format!("{id}:c000_Atrium");
            let e = set_render_order(&shared, &json!({"clip_ids": ["nope"]}))
                .await
                .unwrap_err();
            assert_eq!(e, "未知片段: nope");
            let e = set_render_order(&shared, &json!({"clip_ids": [known, known]}))
                .await
                .unwrap_err();
            assert_eq!(e, format!("片段重复: {known}"));
            let e = set_render_order(&shared, &json!({"clip_ids": "bad"}))
                .await
                .unwrap_err();
            assert!(e.contains("clip_ids"), "e={e}");
            let e = set_render_order(
                &shared,
                &json!({"clip_ids": [known], "map_key": "OtherMap"}),
            )
            .await
            .unwrap_err();
            assert!(e.contains("当前项目"), "e={e}");
            // 错误不会写文件
            assert!(!root.join(mk).join("render_order.json").exists());

            shared.state.write().await.recorder.state = "recording".to_string();
            let e = set_render_order(&shared, &json!({"clip_ids": [known]}))
                .await
                .unwrap_err();
            assert_eq!(e, "录制中不能调整渲染顺序");
            let e = reset_render_order(&shared, &json!({})).await.unwrap_err();
            assert_eq!(e, "录制中不能调整渲染顺序");
        });
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn render_reset_and_file_filtering() {
        let root = tmp_root("render_reset");
        let mk = "StrawberryJam2021-5-Grandmaster-tofu__m0";
        let id = "20261217-203137";
        tofu_fixture(&root, mk, id);
        let shared = test_shared(root.clone());
        let path = root.join(mk).join("render_order.json");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            rebuild_project(&shared, mk).await.unwrap();
            let known = format!("{id}:c000_Atrium");
            set_render_order(&shared, &json!({"clip_ids": [known.clone()]}))
                .await
                .unwrap();
            assert!(path.is_file());
            let p = { shared.state.read().await.project.clone() };
            assert!(p.render_custom);
            assert_eq!(p.chain, vec!["Atrium"]);

            // 文件过滤失效 id、去重、不自动追加未列出的候选
            fs::write(
                &path,
                json!({"v":1,"clips":[known, format!("{id}:nope"), known]})
                    .to_string(),
            )
            .unwrap();
            let p = build_project_for(&root, mk).unwrap();
            assert!(p.render_custom);
            assert_eq!(p.chain, vec!["Atrium"]);
            for c in p.rooms.iter().flat_map(|r| r.clips.iter()) {
                if c.id == known {
                    assert_eq!(c.order, Some(0));
                    assert!(c.in_film);
                } else {
                    assert!(c.order.is_none());
                    assert!(!c.in_film);
                }
            }

            // 文件解析失败 → 警告并按无文件处理（智能默认）
            fs::write(&path, "{not-json").unwrap();
            let p = build_project_for(&root, mk).unwrap();
            assert!(!p.render_custom);
            assert_eq!(p.chain.len(), 10);
            assert_eq!(p.chain[0], "Atrium");

            set_render_order(&shared, &json!({"clip_ids": [known.clone()]}))
                .await
                .unwrap();
            assert!(path.is_file());
            let res = reset_render_order(&shared, &json!({})).await.unwrap();
            assert_eq!(res["map_key"], mk);
            assert_eq!(res["custom"], false);
            assert!(!path.exists());
            let p = { shared.state.read().await.project.clone() };
            assert!(!p.render_custom);
            assert_eq!(p.chain.len(), 10);
            assert_eq!(p.chain[0], "Atrium");
            assert_eq!(p.chain.last().map(|s| s.as_str()), Some("Lotus"));
            // 文件不存在时 reset 也成功
            let res = reset_render_order(&shared, &json!({"ignored": true}))
                .await
                .unwrap();
            assert_eq!(res["custom"], false);
            let again = build_project_for(&root, mk).unwrap();
            assert!(!again.render_custom);
            assert_eq!(again.chain, p.chain);
        });
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn collect_render_order_sorts_and_dedups() {
        let proj = ProjectView {
            rooms: vec![
                ProjectRoom {
                    name: "A".to_string(),
                    clips: vec![
                        RoomClip {
                            id: "s1:c2".to_string(),
                            order: Some(2),
                            ..RoomClip::default()
                        },
                        RoomClip {
                            id: "s1:c0".to_string(),
                            order: None,
                            ..RoomClip::default()
                        },
                        RoomClip {
                            id: "s1:c1".to_string(),
                            order: Some(0),
                            ..RoomClip::default()
                        },
                    ],
                    ..ProjectRoom::default()
                },
                ProjectRoom {
                    name: "B".to_string(),
                    clips: vec![
                        RoomClip {
                            id: "s2:x".to_string(),
                            order: Some(1),
                            ..RoomClip::default()
                        },
                        RoomClip {
                            id: "s1:c2".to_string(),
                            order: Some(2),
                            ..RoomClip::default()
                        },
                        RoomClip {
                            id: "malformed".to_string(),
                            order: Some(3),
                            ..RoomClip::default()
                        },
                    ],
                    ..ProjectRoom::default()
                },
            ],
            ..ProjectView::default()
        };
        assert_eq!(
            collect_render_order(&proj),
            vec![
                ("s1".to_string(), "c1".to_string()),
                ("s2".to_string(), "x".to_string()),
                ("s1".to_string(), "c2".to_string()),
            ]
        );
        let pairs = vec![
            ("s1".to_string(), "c1".to_string()),
            ("s2".to_string(), "x".to_string()),
        ];
        let path = write_temp_render_order(&pairs).unwrap();
        assert!(path.starts_with(std::env::temp_dir()));
        let v: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            v,
            json!([
                {"session_id":"s1","clip_id":"c1"},
                {"session_id":"s2","clip_id":"x"}
            ])
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn export_rejects_empty_render_order() {
        let root = tmp_root("export_empty");
        let mk = "StrawberryJam2021-5-Grandmaster-tofu__m0";
        let id = "20261217-203137";
        tofu_fixture(&root, mk, id);
        let shared = test_shared(root.clone());
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            rebuild_project(&shared, mk).await.unwrap();
            set_render_order(&shared, &json!({"clip_ids": []}))
                .await
                .unwrap();
            let e = start_export(&shared, &json!({"session_id": id}))
                .await
                .unwrap_err();
            assert_eq!(e, "渲染顺序为空，无法生成成片");
            assert_eq!(shared.state.read().await.export.status, "idle");
        });
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn recover_offline_interrupted_session_with_raw_path() {
        let out = tmp_root("rec1_out");
        let ledger = tmp_root("rec1_ledger");
        let mk = "Map-Rec__m0";
        let now = now_ms();
        let start = now.saturating_sub(10_000);
        let dir = out.join(mk).join("20261217-200000");
        fs::create_dir_all(&dir).unwrap();
        let events_dir = ledger.join("events");
        fs::create_dir_all(&events_dir).unwrap();
        let maps_dir = ledger.join("maps");
        fs::create_dir_all(&maps_dir).unwrap();
        fs::write(maps_dir.join(format!("{mk}.json")), b"{\"v\":1}").unwrap();
        let ev = json!({"ts": start + 500, "type":"map_enter","area_sid":"Map/Rec","area_id":1,"mode":0,"title":"Rec"});
        fs::write(events_dir.join("events_test.jsonl"), format!("{ev}\n")).unwrap();
        let raw_dir = out.join("raw");
        fs::create_dir_all(&raw_dir).unwrap();
        let raw = raw_dir.join("rec.mkv");
        fs::write(&raw, b"RAWDATA").unwrap();
        let sf = json!({
            "v":1,"id":"20261217-200000","map_key":mk,"area_sid":"Map/Rec","area_id":1,"mode":0,
            "title":"Rec","status":"recording","start_wall_ms":start,
            "raw_path": raw.to_string_lossy()
        });
        fs::write(dir.join("session.json"), sf.to_string()).unwrap();

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (report, queued) = rt.block_on(recover_offline(&out, &ledger, None, now, &[]));
        assert_eq!(report.recovered, 1);
        assert_eq!(report.interrupted, 0);
        assert_eq!(report.orphans, 0);
        assert_eq!(report.analyzed, 1);
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].0, dir);
        assert_eq!(queued[0].1, mk);
        assert!(!raw.exists());
        assert_eq!(fs::read(dir.join("master.mkv")).unwrap(), b"RAWDATA");
        assert!(fs::read_to_string(dir.join("events.jsonl"))
            .unwrap()
            .contains("map_enter"));
        assert!(dir.join("map.json").is_file());
        let v: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("session.json")).unwrap()).unwrap();
        assert_eq!(v["status"], "recovered");
        assert_eq!(v["partial"], true);
        assert_eq!(v["stop_wall_ms"], now);
        assert_eq!(v["raw_path"], json!(raw.to_string_lossy().to_string()));
        assert!(v["note"].as_str().unwrap().contains("恢复"));
        let _ = fs::remove_dir_all(&out);
        let _ = fs::remove_dir_all(&ledger);
    }

    #[test]
    fn recover_offline_interrupted_without_raw_is_interrupted() {
        let out = tmp_root("rec2_out");
        let ledger = tmp_root("rec2_ledger");
        let mk = "Map-NoRaw__m0";
        let now = now_ms();
        let start = now.saturating_sub(5000);
        let dir = out.join(mk).join("20261217-200100");
        fs::create_dir_all(&dir).unwrap();
        let sf = json!({
            "v":1,"id":"20261217-200100","map_key":mk,"area_sid":"Map/NoRaw","area_id":1,"mode":0,
            "title":"NoRaw","status":"recording","start_wall_ms":start
        });
        fs::write(dir.join("session.json"), sf.to_string()).unwrap();

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (report, queued) = rt.block_on(recover_offline(&out, &ledger, None, now, &[]));
        assert_eq!(report.recovered, 0);
        assert_eq!(report.interrupted, 1);
        assert_eq!(report.orphans, 0);
        assert_eq!(report.analyzed, 0);
        assert!(queued.is_empty());
        assert!(!dir.join("master.mkv").exists());
        assert!(dir.join("events.jsonl").is_file());
        let v: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("session.json")).unwrap()).unwrap();
        assert_eq!(v["status"], "interrupted");
        assert_eq!(v["partial"], true);
        assert_eq!(v["stop_wall_ms"], now);
        let _ = fs::remove_dir_all(&out);
        let _ = fs::remove_dir_all(&ledger);
    }

    #[test]
    fn recover_offline_orphan_raw_with_map_enter() {
        let out = tmp_root("rec3_out");
        let ledger = tmp_root("rec3_ledger");
        let actual = now_ms();
        let now = actual + 40_000;
        let events_dir = ledger.join("events");
        fs::create_dir_all(&events_dir).unwrap();
        let ev = json!({
            "ts": actual, "type":"map_enter","area_sid":"Celeste/Orphan","area_id":5,
            "mode":2,"title":"OrphanMap"
        });
        fs::write(events_dir.join("events_test.jsonl"), format!("{ev}\n")).unwrap();
        let mk = crate::util::map_key("Celeste/Orphan", 2);
        let maps_dir = ledger.join("maps");
        fs::create_dir_all(&maps_dir).unwrap();
        fs::write(maps_dir.join(format!("{mk}.json")), b"{\"v\":1}").unwrap();
        let raw_dir = out.join("raw");
        fs::create_dir_all(&raw_dir).unwrap();
        let raw = raw_dir.join("orphan.mkv");
        fs::write(&raw, b"ORPHAN").unwrap();

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (report, queued) = rt.block_on(recover_offline(&out, &ledger, None, now, &[]));
        assert_eq!(report.orphans, 1);
        assert_eq!(report.recovered, 0);
        assert_eq!(report.interrupted, 0);
        assert_eq!(report.analyzed, 1);
        assert_eq!(queued.len(), 1);
        assert!(!raw.exists());
        let (dir, qmk) = &queued[0];
        assert_eq!(qmk, &mk);
        let map_dir = out.join(&mk);
        assert_eq!(dir.parent(), Some(map_dir.as_path()));
        assert_eq!(fs::read(dir.join("master.mkv")).unwrap(), b"ORPHAN");
        assert!(dir.join("events.jsonl").is_file());
        assert!(dir.join("map.json").is_file());
        let v: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("session.json")).unwrap()).unwrap();
        assert_eq!(v["status"], "recovered");
        assert_eq!(v["map_key"], mk);
        assert_eq!(v["title"], "OrphanMap");
        assert_eq!(v["area_sid"], "Celeste/Orphan");
        assert_eq!(v["mode"], 2);
        assert_eq!(v["area_id"], 5);
        assert_eq!(v["partial"], true);
        assert_eq!(v["note"], "从 raw 孤儿录像恢复");
        let _ = fs::remove_dir_all(&out);
        let _ = fs::remove_dir_all(&ledger);
    }

    #[test]
    fn recover_offline_orphan_without_ledger_falls_back_to_recovered() {
        let out = tmp_root("rec3b_out");
        let ledger = tmp_root("rec3b_ledger");
        let actual = now_ms();
        let now = actual + 40_000;
        let raw_dir = out.join("raw");
        fs::create_dir_all(&raw_dir).unwrap();
        let raw = raw_dir.join("orphan2.mkv");
        fs::write(&raw, b"ORPHAN2").unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (report, queued) = rt.block_on(recover_offline(&out, &ledger, None, now, &[]));
        assert_eq!(report.orphans, 1);
        assert_eq!(queued.len(), 1);
        let (dir, qmk) = &queued[0];
        assert_eq!(qmk, "recovered");
        let map_dir = out.join("recovered");
        assert_eq!(dir.parent(), Some(map_dir.as_path()));
        assert!(!raw.exists());
        let v: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("session.json")).unwrap()).unwrap();
        assert_eq!(v["status"], "recovered");
        assert_eq!(v["map_key"], "recovered");
        assert_eq!(v["title"], "恢复的录像");
        assert_eq!(v["area_sid"], "");
        assert_eq!(v["note"], "从 raw 孤儿录像恢复");
        let _ = fs::remove_dir_all(&out);
        let _ = fs::remove_dir_all(&ledger);
    }

    #[test]
    fn recover_offline_skips_fresh_raw() {
        let out = tmp_root("rec4_out");
        let ledger = tmp_root("rec4_ledger");
        let raw_dir = out.join("raw");
        fs::create_dir_all(&raw_dir).unwrap();
        let raw = raw_dir.join("fresh.mkv");
        fs::write(&raw, b"FRESH").unwrap();
        let mt = file_mtime_ms(&raw);
        let now = mt + 5000;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (report, queued) = rt.block_on(recover_offline(&out, &ledger, None, now, &[]));
        assert_eq!(report.orphans, 0);
        assert_eq!(report.recovered, 0);
        assert_eq!(report.interrupted, 0);
        assert!(queued.is_empty());
        assert!(raw.is_file());
        let _ = fs::remove_dir_all(&out);
        let _ = fs::remove_dir_all(&ledger);
    }

    #[test]
    fn recover_offline_no_master_live_cutlist_clips_is_recovered_not_queued() {
        let out = tmp_root("rec5_out");
        let ledger = tmp_root("rec5_ledger");
        let mk = "Map-Live__m0";
        let now = now_ms();
        let start = now.saturating_sub(5000);
        let dir = out.join(mk).join("20261217-210000");
        fs::create_dir_all(dir.join("clips")).unwrap();
        let sf = json!({
            "v":1,"id":"20261217-210000","map_key":mk,"area_sid":"Map/Live","area_id":1,"mode":0,
            "title":"Live","status":"recording","start_wall_ms":start
        });
        fs::write(dir.join("session.json"), sf.to_string()).unwrap();
        fs::write(dir.join("clips").join("000_01.mp4"), b"CLIP0").unwrap();
        let cut = json!({
            "v":2,
            "clips":[
                {"id":"c0","room":"01","kind":"clear","order":0,"in_film":true,"clip":"clips/000_01.mp4"},
                {"id":"c1","room":"02","kind":"clear","order":1,"in_film":true,"clip":"clips/001_02.mp4"}
            ]
        });
        fs::write(dir.join("cutlist.json"), cut.to_string()).unwrap();
        let live_events =
            "{\"ts\":1,\"type\":\"map_enter\"}\n{\"ts\":2,\"type\":\"room_clear\"}\n";
        fs::write(dir.join("events.jsonl"), live_events).unwrap();

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (report, queued) = rt.block_on(recover_offline(&out, &ledger, None, now, &[]));
        assert_eq!(report.recovered, 1);
        assert_eq!(report.interrupted, 0);
        assert_eq!(report.analyzed, 0);
        assert!(queued.is_empty());
        assert!(!dir.join("master.mkv").exists());
        // 已有非空实时 events 不应被覆盖
        assert_eq!(
            fs::read_to_string(dir.join("events.jsonl")).unwrap(),
            live_events
        );
        let v: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("session.json")).unwrap()).unwrap();
        assert_eq!(v["status"], "recovered");
        assert_eq!(v["partial"], true);
        assert_eq!(v["stop_wall_ms"], now);
        let note = v["note"].as_str().unwrap();
        assert!(note.contains("即时保存"), "note={note}");
        assert!(note.contains("1 段"), "note={note}");
        let _ = fs::remove_dir_all(&out);
        let _ = fs::remove_dir_all(&ledger);
    }

    #[test]
    fn find_live_raw_uses_raw_path_or_scans_recent_mkv() {
        let root = tmp_root("liveraw");
        let raw_dir = root.join("raw");
        fs::create_dir_all(&raw_dir).unwrap();
        let now = now_ms();
        let mut live = LiveSession {
            session_dir: root.join("mk").join("sid"),
            map_key: "mk".to_string(),
            start_wall_ms: now.saturating_sub(1000),
            raw_path: Some(root.join("missing.mp4").to_string_lossy().to_string()),
        };
        fs::write(raw_dir.join("note.txt"), b"x").unwrap();
        // 只有非 mkv -> 找不到
        assert!(find_live_raw(&root, &live).is_none());
        let mkv = raw_dir.join("obs.mkv");
        fs::write(&mkv, b"mkv").unwrap();
        assert_eq!(find_live_raw(&root, &live), Some(mkv.clone()));
        // raw_path 存在时优先使用它
        let explicit = root.join("raw_explicit.mkv");
        fs::write(&explicit, b"raw").unwrap();
        live.raw_path = Some(explicit.to_string_lossy().to_string());
        assert_eq!(find_live_raw(&root, &live), Some(explicit));
        // 时间阈值之外的旧文件被忽略
        live.raw_path = None;
        live.start_wall_ms = now + 60_000;
        assert!(find_live_raw(&root, &live).is_none());
        let _ = fs::remove_dir_all(&root);
    }

    // ---- v3.3 §4 补录/重录隔离与手动合并测试 ----

    fn mk_map(rooms: &[&str]) -> Value {
        let rm: Vec<Value> = rooms
            .iter()
            .enumerate()
            .map(|(i, r)| {
                json!({
                    "name": r,
                    "bounds": {"x": (i as f64) * 320.0, "y": 0.0, "w": 320.0, "h": 180.0}
                })
            })
            .collect();
        json!({
            "v": 1, "area_sid": "Celeste/Test", "area_id": 1, "mode": 0,
            "title": "Test", "bounds": {"x": 0, "y": 0, "w": 2000, "h": 400},
            "start": rooms.first().copied().unwrap_or("01"),
            "rooms": rm
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn mk_clip(
        id: &str,
        room: &str,
        kind: &str,
        order: Option<i64>,
        in_film: bool,
        start: f64,
        entry: Option<&str>,
        exit: Option<&str>,
        berry: bool,
    ) -> Value {
        json!({
            "id": id, "room": room, "kind": kind, "order": order, "in_film": in_film,
            "start": start, "end": start + 1.5, "clear_ts": start,
            "clip": format!("clips/{id}.mp4"), "berry": berry,
            "entry": entry, "exit": exit,
            "route": [{"kind": "enter", "rx": 0.1, "ry": 0.1, "t": start}],
            "pieces": [], "spliced": false, "checkpoint_count": 0
        })
    }

    fn mk_cutlist(id: &str, clips: Vec<Value>, rooms: Vec<Value>) -> Value {
        json!({
            "v": 2, "session": id, "fps": 60, "offset_ms": 0, "master_duration": 60.0,
            "warnings": [], "clips": clips, "segments": [],
            "rooms": rooms, "visited": [], "drops": [],
            "film": {"session": id, "start": 0.0, "end": 60.0, "segments": []}
        })
    }

    fn mk_room_stat(room: &str, attempts: i64, deaths: i64, berry: bool) -> Value {
        json!({
            "room": room, "order": 0, "attempts": attempts, "deaths": deaths,
            "complete_heart": false, "start": 0.0, "end": 1.0, "berry": berry
        })
    }

    #[test]
    fn merge_json_roundtrip_and_corrupt_fallback() {
        let root = tmp_root("mergejson");
        let mk = "Map-MergeJson__m0";
        assert!(load_extra_sessions(&root, mk).is_empty());
        let ids = vec!["s2".to_string(), "s3".to_string()];
        save_extra_sessions(&root, mk, &ids).unwrap();
        assert_eq!(load_extra_sessions(&root, mk), ids);
        let v: Value = serde_json::from_str(
            &fs::read_to_string(root.join(mk).join("merge.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(v["v"], 1);
        assert_eq!(v["extra_sessions"], json!(["s2", "s3"]));
        fs::write(root.join(mk).join("merge.json"), "{not-json").unwrap();
        assert!(load_extra_sessions(&root, mk).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn project_isolates_sessions_after_first_map_complete() {
        let root = tmp_root("isolate");
        let mk = "Map-Iso__m0";
        let map = mk_map(&["01", "02", "04", "05"]);
        let base_id = "20261217-100000";
        let base_cut = mk_cutlist(
            base_id,
            vec![
                mk_clip("c000_01", "01", "clear", Some(0), true, 1.0, None, Some("02"), false),
                mk_clip("c001_02", "02", "clear", Some(1), true, 2.0, Some("01"), Some("04"), false),
                mk_clip("c002_04", "04", "clear", Some(2), true, 3.0, Some("02"), Some("05"), false),
                mk_clip("c003_05", "05", "heart", Some(3), true, 4.0, Some("04"), None, true),
            ],
            vec![
                mk_room_stat("01", 2, 1, false),
                mk_room_stat("02", 1, 0, false),
                mk_room_stat("04", 3, 2, false),
                mk_room_stat("05", 1, 0, true),
            ],
        );
        write_session(
            &root,
            mk,
            base_id,
            1000,
            &map,
            &base_cut,
            Some("{\"v\":1,\"ts\":1000,\"type\":\"map_complete\",\"room\":\"05\"}\n"),
        );

        let iso_id = "20261217-110000";
        let iso_cut = mk_cutlist(
            iso_id,
            vec![mk_clip(
                "i000_01",
                "01",
                "clear",
                Some(0),
                true,
                1.0,
                None,
                Some("02"),
                true,
            )],
            vec![mk_room_stat("01", 9, 9, true), mk_room_stat("99", 5, 4, true)],
        );
        let iso_dir = write_session(
            &root,
            mk,
            iso_id,
            5_000_000,
            &map,
            &iso_cut,
            Some("{\"v\":1,\"ts\":5000000,\"type\":\"hub_enter\",\"room\":\"lobby\"}\n"),
        );

        let (base_ids, extra_ids) = compute_roles(&root, mk);
        assert!(base_ids.contains(base_id));
        assert!(!base_ids.contains(iso_id));
        assert!(extra_ids.is_empty());

        let shared = test_shared(root.clone());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            refresh_sessions(&shared).await;
            let list = { shared.state.read().await.session_list.clone() };
            let b = list.iter().find(|s| s.id == base_id).unwrap();
            assert!(!b.isolated && !b.merged);
            let iso = list.iter().find(|s| s.id == iso_id).unwrap();
            assert!(iso.isolated && !iso.merged);
        });

        let proj_both = build_project_for(&root, mk).unwrap();
        assert_eq!(proj_both.chain, vec!["01", "02", "04", "05"]);
        assert!(!proj_both.rooms.iter().any(|r| r.name == "99"));
        let r01 = proj_both.rooms.iter().find(|r| r.name == "01").unwrap();
        assert!(r01.clips.iter().all(|c| c.id.starts_with(base_id)));
        assert_eq!((r01.attempts, r01.deaths), (2, 1));
        assert!(!r01.berry);

        let sig = |p: &ProjectView| -> Vec<(String, String, Option<i64>, Vec<(String, Option<i64>, bool, Option<String>)>)> {
            p.rooms
                .iter()
                .map(|r| {
                    (
                        r.name.clone(),
                        r.state.clone(),
                        r.order,
                        r.clips
                            .iter()
                            .map(|c| (c.id.clone(), c.order, c.in_film, c.url.clone()))
                            .collect(),
                    )
                })
                .collect()
        };
        let sig_both = sig(&proj_both);
        let fp_both = proj_both.forward_path.clone();
        let visits_both = proj_both.visits.clone();

        // 删除隔离场次后项目应与包含它时完全一致
        fs::remove_dir_all(&iso_dir).unwrap();
        let proj_base = build_project_for(&root, mk).unwrap();
        assert_eq!(proj_base.chain, proj_both.chain);
        assert_eq!(proj_base.visits, visits_both);
        assert_eq!(proj_base.forward_path, fp_both);
        assert_eq!(sig(&proj_base), sig_both);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn project_without_map_complete_merges_partial_sessions() {
        let root = tmp_root("partial");
        let mk = "Map-Partial__m0";
        let map = mk_map(&["01", "02"]);
        let s1 = "20261217-120000";
        let cut1 = mk_cutlist(
            s1,
            vec![
                mk_clip("c000_01", "01", "clear", Some(0), true, 1.0, None, Some("02"), false),
                mk_clip("c001_02", "02", "clear", Some(1), true, 2.0, Some("01"), None, false),
            ],
            vec![mk_room_stat("01", 1, 0, false), mk_room_stat("02", 1, 0, false)],
        );
        write_session(&root, mk, s1, 1000, &map, &cut1, None);

        let s2 = "20261217-130000";
        let cut2 = mk_cutlist(
            s2,
            vec![
                mk_clip("d000_01", "01", "clear", Some(0), true, 1.0, None, Some("02"), false),
                mk_clip("d001_02", "02", "clear", Some(1), true, 2.0, Some("01"), None, false),
            ],
            vec![mk_room_stat("01", 3, 2, false), mk_room_stat("02", 2, 1, false)],
        );
        write_session(&root, mk, s2, 1_000_000, &map, &cut2, None);

        let proj = build_project_for(&root, mk).unwrap();
        assert_eq!(proj.chain, vec!["01", "02"]);
        let r01 = proj.rooms.iter().find(|r| r.name == "01").unwrap();
        assert_eq!(r01.state, "cleared");
        assert_eq!((r01.attempts, r01.deaths), (3, 2));
        assert!(r01.clip_url.as_deref().unwrap().contains(s2));
        let r02 = proj.rooms.iter().find(|r| r.name == "02").unwrap();
        assert_eq!(r02.state, "cleared");
        assert_eq!((r02.attempts, r02.deaths), (2, 1));
        assert!(r02.clip_url.as_deref().unwrap().contains(s2));
        let (base_ids, extra_ids) = compute_roles(&root, mk);
        assert!(base_ids.contains(s1) && base_ids.contains(s2));
        assert!(extra_ids.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn merge_extra_replaces_matching_visit_and_unmerge_restores() {
        let root = tmp_root("merge_replace");
        let mk = "Map-MergeReplace__m0";
        let map = mk_map(&["01", "02", "04", "04b", "05"]);
        let base_id = "20261217-100000";
        let extra_id = "20261217-110000";
        let base_cut = mk_cutlist(
            base_id,
            vec![
                mk_clip("c000_01", "01", "clear", Some(0), true, 1.0, None, Some("02"), false),
                mk_clip("c001_02", "02", "clear", Some(1), true, 2.0, Some("01"), Some("04"), false),
                mk_clip("c002_04", "04", "clear", Some(2), true, 3.0, Some("02"), Some("04b"), false),
                mk_clip("c003_04b", "04b", "clear", Some(3), true, 4.0, Some("04"), Some("04"), false),
                mk_clip("c004_04", "04", "clear", Some(4), true, 5.0, Some("04b"), Some("05"), false),
                mk_clip("c005_05", "05", "heart", Some(5), true, 6.0, Some("04"), None, false),
            ],
            vec![
                mk_room_stat("01", 1, 0, false),
                mk_room_stat("02", 1, 0, false),
                mk_room_stat("04", 4, 3, false),
                mk_room_stat("04b", 1, 0, false),
                mk_room_stat("05", 1, 0, false),
            ],
        );
        write_session(
            &root,
            mk,
            base_id,
            1000,
            &map,
            &base_cut,
            Some("{\"v\":1,\"ts\":1000,\"type\":\"map_complete\",\"room\":\"05\"}\n"),
        );
        let extra_cut = mk_cutlist(
            extra_id,
            vec![mk_clip(
                "e000_04",
                "04",
                "clear",
                Some(0),
                true,
                1.0,
                Some("04b"),
                Some("05"),
                true,
            )],
            vec![mk_room_stat("04", 1, 0, true)],
        );
        write_session(
            &root,
            mk,
            extra_id,
            5_000_000,
            &map,
            &extra_cut,
            Some("{\"v\":1,\"ts\":5000000,\"type\":\"hub_enter\",\"room\":\"lobby\"}\n"),
        );

        let proj0 = build_project_for(&root, mk).unwrap();
        let chain0 = proj0.chain.clone();
        let fp0 = proj0.forward_path.clone();
        let visits0 = proj0.visits.clone();
        let r04_0 = proj0.rooms.iter().find(|r| r.name == "04").unwrap().clone();
        assert_eq!(chain0, vec!["01", "02", "04", "04b", "04", "05"]);
        assert_eq!(r04_0.clips.len(), 2);
        assert!(r04_0.clips.iter().all(|c| c.in_film));

        let shared = test_shared(root.clone());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            rebuild_project(&shared, mk).await.unwrap();
            refresh_sessions(&shared).await;
            let extra_sum = {
                let st = shared.state.read().await;
                st.session_list
                    .iter()
                    .find(|s| s.id == extra_id)
                    .unwrap()
                    .clone()
            };
            assert!(extra_sum.isolated && !extra_sum.merged);

            let res = crate::commands::call(
                &shared,
                "session.merge",
                json!({"id": extra_id}),
            )
            .await
            .unwrap();
            assert_eq!(res["map_key"], mk);
            assert_eq!(res["session_id"], extra_id);
            assert_eq!(res["merged"], true);
            assert_eq!(load_extra_sessions(&root, mk), vec![extra_id.to_string()]);

            let p = { shared.state.read().await.project.clone() };
            assert_eq!(p.chain, chain0);
            assert_eq!(p.forward_path, fp0);
            let r04 = p.rooms.iter().find(|r| r.name == "04").unwrap();
            assert!(r04.berry);
            let old_04 = r04
                .clips
                .iter()
                .find(|c| c.id == format!("{base_id}:c004_04"))
                .unwrap();
            assert!(old_04.order.is_none() && !old_04.in_film);
            let kept_04b = r04
                .clips
                .iter()
                .find(|c| c.id == format!("{base_id}:c002_04"))
                .unwrap();
            assert_eq!(kept_04b.order, Some(2));
            assert!(kept_04b.in_film);
            let new_04 = r04
                .clips
                .iter()
                .find(|c| c.id == format!("{extra_id}:e000_04"))
                .unwrap();
            assert_eq!(new_04.order, Some(4));
            assert!(new_04.in_film && new_04.berry);
            assert_eq!(new_04.exit.as_deref(), Some("05"));
            assert_eq!(
                new_04.url.as_deref(),
                Some(format!("/files/{mk}/{extra_id}/clips/e000_04.mp4").as_str())
            );
            assert!(r04.clip_url.as_deref().unwrap().contains(extra_id));
            // visits 同步替换：下标 4 的 04 使用补录片段（route t=1.0）
            assert_eq!(p.visits[4].room, "04");
            assert_eq!(p.visits[4].order, Some(4));
            assert_eq!(p.visits[4].nodes[0].t, Some(1.0));
            let extra_sum = {
                let st = shared.state.read().await;
                st.session_list
                    .iter()
                    .find(|s| s.id == extra_id)
                    .unwrap()
                    .clone()
            };
            assert!(extra_sum.merged && !extra_sum.isolated);

            let res = crate::commands::call(
                &shared,
                "session.unmerge",
                json!({"id": extra_id}),
            )
            .await
            .unwrap();
            assert_eq!(res["merged"], false);
            assert!(load_extra_sessions(&root, mk).is_empty());
            let p = { shared.state.read().await.project.clone() };
            assert_eq!(p.chain, chain0);
            assert_eq!(p.forward_path, fp0);
            assert_eq!(p.visits, visits0);
            let r04 = p.rooms.iter().find(|r| r.name == "04").unwrap();
            assert_eq!(r04.clips.len(), r04_0.clips.len());
            assert_eq!(r04.clips, r04_0.clips);
            assert_eq!(r04.berry, r04_0.berry);
            assert_eq!(r04.clip_url, r04_0.clip_url);
            let extra_sum = {
                let st = shared.state.read().await;
                st.session_list
                    .iter()
                    .find(|s| s.id == extra_id)
                    .unwrap()
                    .clone()
            };
            assert!(extra_sum.isolated && !extra_sum.merged);
        });
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn merge_preserves_custom_render_order() {
        let root = tmp_root("merge_renderorder");
        let mk = "Map-MergeOrder__m0";
        let map = mk_map(&["01", "02", "04"]);
        let base_id = "20261217-100000";
        let extra_id = "20261217-110000";
        let base_cut = mk_cutlist(
            base_id,
            vec![
                mk_clip("c000_01", "01", "clear", Some(0), true, 1.0, None, Some("02"), false),
                mk_clip("c001_02", "02", "clear", Some(1), true, 2.0, Some("01"), Some("04"), false),
                mk_clip("c002_04", "04", "clear", Some(2), true, 3.0, Some("02"), None, false),
            ],
            vec![
                mk_room_stat("01", 1, 0, false),
                mk_room_stat("02", 1, 0, false),
                mk_room_stat("04", 1, 0, false),
            ],
        );
        write_session(
            &root,
            mk,
            base_id,
            1000,
            &map,
            &base_cut,
            Some("{\"v\":1,\"ts\":1000,\"type\":\"map_complete\",\"room\":\"04\"}\n"),
        );
        let extra_cut = mk_cutlist(
            extra_id,
            vec![mk_clip(
                "e000_02",
                "02",
                "clear",
                Some(0),
                true,
                0.5,
                Some("01"),
                Some("04"),
                true,
            )],
            vec![mk_room_stat("02", 1, 0, true)],
        );
        write_session(
            &root,
            mk,
            extra_id,
            5_000_000,
            &map,
            &extra_cut,
            None,
        );

        let order_path = root.join(mk).join("render_order.json");
        let order_content = json!({
            "v": 1,
            "clips": [format!("{base_id}:c001_02"), format!("{base_id}:c000_01")],
            "updated_iso": "2026-12-17T10:00:00+08:00"
        })
        .to_string();
        fs::write(&order_path, &order_content).unwrap();

        let p0 = build_project_for(&root, mk).unwrap();
        assert!(p0.render_custom);
        assert_eq!(p0.chain, vec!["02", "01"]);

        let shared = test_shared(root.clone());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            rebuild_project(&shared, mk).await.unwrap();
            crate::commands::call(&shared, "session.merge", json!({"id": extra_id}))
                .await
                .unwrap();
            let p = { shared.state.read().await.project.clone() };
            assert!(p.render_custom);
            assert_eq!(p.chain, vec!["02", "01"]);
            let r02 = p.rooms.iter().find(|r| r.name == "02").unwrap();
            let base_clip = r02
                .clips
                .iter()
                .find(|c| c.id == format!("{base_id}:c001_02"))
                .unwrap();
            assert!(base_clip.order.is_none() && !base_clip.in_film);
            let new_clip = r02
                .clips
                .iter()
                .find(|c| c.id == format!("{extra_id}:e000_02"))
                .unwrap();
            assert_eq!(new_clip.order, Some(0));
            assert!(new_clip.in_film && new_clip.berry);
            // 文件内容未被改写
            assert_eq!(fs::read_to_string(&order_path).unwrap(), order_content);

            crate::commands::call(&shared, "session.unmerge", json!({"id": extra_id}))
                .await
                .unwrap();
            let p = { shared.state.read().await.project.clone() };
            assert!(p.render_custom);
            assert_eq!(p.chain, vec!["02", "01"]);
            let r02 = p.rooms.iter().find(|r| r.name == "02").unwrap();
            let clip = r02
                .clips
                .iter()
                .find(|c| c.id == format!("{base_id}:c001_02"))
                .unwrap();
            assert_eq!(clip.order, Some(0));
            assert!(clip.in_film);
            assert_eq!(fs::read_to_string(&order_path).unwrap(), order_content);
        });
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn merge_extra_room_inserts_after_entry_room() {
        let root = tmp_root("merge_newroom");
        let mk = "Map-MergeNewRoom__m0";
        let map = mk_map(&["01", "02", "X", "Y"]);
        let base_id = "20261217-100000";
        let extra_id = "20261217-110000";
        let base_cut = mk_cutlist(
            base_id,
            vec![
                mk_clip("c000_01", "01", "clear", Some(0), true, 1.0, None, Some("02"), false),
                mk_clip("c001_02", "02", "clear", Some(1), true, 2.0, Some("01"), None, false),
            ],
            vec![mk_room_stat("01", 1, 0, false), mk_room_stat("02", 1, 0, false)],
        );
        write_session(
            &root,
            mk,
            base_id,
            1000,
            &map,
            &base_cut,
            Some("{\"v\":1,\"ts\":1000,\"type\":\"map_complete\",\"room\":\"02\"}\n"),
        );
        let extra_cut = mk_cutlist(
            extra_id,
            vec![
                mk_clip("e000_X", "X", "clear", Some(0), true, 1.0, Some("01"), Some("02"), false),
                mk_clip("e001_Y", "Y", "clear", Some(1), true, 2.0, None, None, false),
            ],
            vec![mk_room_stat("X", 2, 1, false), mk_room_stat("Y", 1, 0, false)],
        );
        write_session(&root, mk, extra_id, 5_000_000, &map, &extra_cut, None);

        let shared = test_shared(root.clone());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            rebuild_project(&shared, mk).await.unwrap();
            crate::commands::call(&shared, "session.merge", json!({"id": extra_id}))
                .await
                .unwrap();
            let p = { shared.state.read().await.project.clone() };
            assert_eq!(p.chain, vec!["01", "X", "02", "Y"]);
            let rx = p.rooms.iter().find(|r| r.name == "X").unwrap();
            assert_eq!(rx.state, "cleared");
            assert_eq!(rx.order, Some(1));
            assert_eq!((rx.attempts, rx.deaths), (2, 1));
            assert_eq!(rx.clips.len(), 1);
            assert_eq!(rx.clips[0].id, format!("{extra_id}:e000_X"));
            assert_eq!(rx.clips[0].order, Some(1));
            assert!(rx.clips[0].in_film);
            assert_eq!(
                rx.clips[0].url.as_deref(),
                Some(format!("/files/{mk}/{extra_id}/clips/e000_X.mp4").as_str())
            );
            let ry = p.rooms.iter().find(|r| r.name == "Y").unwrap();
            assert_eq!(ry.state, "cleared");
            assert_eq!(ry.order, Some(3));
            assert_eq!(ry.clips[0].order, Some(3));
            let fp: Vec<String> = p.forward_path.iter().map(|n| n.room.clone()).collect();
            assert_eq!(fp, vec!["01", "X", "02", "Y"]);
        });
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn merge_unmerge_commands_errors_and_recording_guard() {
        let root = tmp_root("merge_cmd");
        let mk = "Map-MergeCmd__m0";
        let other_mk = "Map-Other__m0";
        let map = mk_map(&["01", "02"]);
        let base_id = "20261217-100000";
        let extra_id = "20261217-110000";
        let other_id = "20261217-120000";
        let base_cut = mk_cutlist(
            base_id,
            vec![
                mk_clip("c000_01", "01", "clear", Some(0), true, 1.0, None, Some("02"), false),
                mk_clip("c001_02", "02", "clear", Some(1), true, 2.0, Some("01"), None, false),
            ],
            vec![mk_room_stat("01", 1, 0, false), mk_room_stat("02", 1, 0, false)],
        );
        write_session(
            &root,
            mk,
            base_id,
            1000,
            &map,
            &base_cut,
            Some("{\"v\":1,\"ts\":1000,\"type\":\"map_complete\",\"room\":\"02\"}\n"),
        );
        let extra_cut = mk_cutlist(
            extra_id,
            vec![mk_clip("e000_01", "01", "clear", Some(0), true, 1.0, None, Some("02"), false)],
            vec![mk_room_stat("01", 1, 0, false)],
        );
        write_session(&root, mk, extra_id, 5_000_000, &map, &extra_cut, None);
        let other_cut = mk_cutlist(
            other_id,
            vec![mk_clip("o000_01", "01", "clear", Some(0), true, 1.0, None, None, false)],
            vec![mk_room_stat("01", 1, 0, false)],
        );
        write_session(&root, other_mk, other_id, 5_000_000, &map, &other_cut, None);

        let shared = test_shared(root.clone());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            rebuild_project(&shared, mk).await.unwrap();

            let e = crate::commands::call(&shared, "session.merge", json!({"id": base_id}))
                .await
                .unwrap_err();
            assert_eq!(e, "该场次属于项目基准，无需合并");
            let e = crate::commands::call(&shared, "session.merge", json!({"id": "nope"}))
                .await
                .unwrap_err();
            assert_eq!(e, "找不到场次: nope");
            let e = crate::commands::call(&shared, "session.merge", json!({"id": other_id}))
                .await
                .unwrap_err();
            assert_eq!(e, "场次不属于当前项目");
            let e = crate::commands::call(&shared, "session.unmerge", json!({"id": extra_id}))
                .await
                .unwrap_err();
            assert_eq!(e, "该场次未合并");
            let e = crate::commands::call(&shared, "session.unmerge", json!({"id": "nope"}))
                .await
                .unwrap_err();
            assert_eq!(e, "该场次未合并");

            crate::commands::call(&shared, "session.merge", json!({"id": extra_id}))
                .await
                .unwrap();
            let e = crate::commands::call(&shared, "session.merge", json!({"id": extra_id}))
                .await
                .unwrap_err();
            assert_eq!(e, "该场次已合并");

            shared.state.write().await.recorder.state = "recording".to_string();
            let e = crate::commands::call(&shared, "session.merge", json!({"id": extra_id}))
                .await
                .unwrap_err();
            assert_eq!(e, "录制中不能合并场次");
            let e = crate::commands::call(&shared, "session.unmerge", json!({"id": extra_id}))
                .await
                .unwrap_err();
            assert_eq!(e, "录制中不能撤销合并");
            shared.state.write().await.recorder.state = "idle".to_string();

            crate::commands::call(&shared, "session.unmerge", json!({"id": extra_id}))
                .await
                .unwrap();
            let e = crate::commands::call(&shared, "session.unmerge", json!({"id": extra_id}))
                .await
                .unwrap_err();
            assert_eq!(e, "该场次未合并");
        });
        let _ = fs::remove_dir_all(&root);
    }
}
