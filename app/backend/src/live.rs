//! 录制中的实时地图视图：进入地图（map_enter）时用 mod 导出的 `<ledger>/maps/<map_key>.json`
//! 立刻摆出全部房间卡片，并随账本事件（attempt_start / death / room_clear / map_complete）
//! 实时更新房间状态与过关链（不依赖停录后的 cut.py analyze）。
//! 停录并完成 analyze 后，`sessions::rebuild_project` 会用带 clip_url 的版本整体替换本视图。

use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

use crate::state::{
    forward_path_from_chain, Bounds, ProjectMap, ProjectRoom, ProjectView, SpawnPoint, Visit,
    VisitNode,
};
use crate::util::map_key;

#[derive(Deserialize)]
struct MapFile {
    #[serde(default)]
    bounds: Bounds,
    #[serde(default)]
    start: Option<String>,
    #[serde(default)]
    strawberries_total: Option<i64>,
    #[serde(default)]
    rooms: Vec<MapRoom>,
}

#[derive(Deserialize)]
struct MapRoom {
    name: String,
    #[serde(default)]
    bounds: Bounds,
    #[serde(default)]
    spawns: Vec<SpawnPoint>,
}

fn ev_str(ev: &Value, key: &str) -> Option<String> {
    ev.get(key).and_then(|v| v.as_str()).map(|s| s.to_string())
}

fn ev_i64(ev: &Value, key: &str) -> i64 {
    ev.get(key).and_then(|v| v.as_i64()).unwrap_or(0)
}

fn ev_f64(ev: &Value, key: &str) -> Option<f64> {
    ev.get(key).and_then(|v| v.as_f64())
}

/// 由 `map_enter` 事件构建实时项目：房间全集来自 mod 导出的 map.json，初始全部 unvisited。
/// map.json 缺失时仍返回只含标题/空房间的项目（前端会显示等待卡片），并打日志。
pub fn build_live_project(ledger_root: &Path, ev: &Value) -> Option<ProjectView> {
    let Some(area_sid) = ev_str(ev, "area_sid") else {
        return None;
    };
    if area_sid.is_empty() {
        return None;
    }
    let mode = ev_i64(ev, "mode");
    let title = ev_str(ev, "title").unwrap_or_else(|| area_sid.clone());
    let mk = map_key(&area_sid, mode);
    let path = ledger_root.join("maps").join(format!("{mk}.json"));

    let mut view = ProjectView {
        map_key: Some(mk.clone()),
        title: Some(title),
        area_sid: Some(area_sid.clone()),
        mode: Some(mode),
        map: None,
        rooms: Vec::new(),
        chain: Vec::new(),
        visits: Vec::new(),
        sessions: Vec::new(),
        warnings: Vec::new(),
        forward_path: Vec::new(),
        render_custom: false,
    };

    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("[live] 读不到地图文件 {}: {e}（房间卡片稍后停录分析后再显示）", path.display());
            return Some(view);
        }
    };
    let text = text.trim_start_matches('\u{feff}');
    let mf: MapFile = match serde_json::from_str(text) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("[live] 解析地图文件 {} 失败: {e}", path.display());
            return Some(view);
        }
    };

    view.map = Some(ProjectMap {
        bounds: mf.bounds,
        start: mf.start.unwrap_or_default(),
        strawberries_total: mf.strawberries_total,
    });
    view.rooms = mf
        .rooms
        .into_iter()
        .filter(|r| !r.name.is_empty())
        .map(|r| ProjectRoom {
            name: r.name,
            bounds: r.bounds,
            state: "unvisited".to_string(),
            attempts: 0,
            deaths: 0,
            order: None,
            heart: false,
            clip_url: None,
            berry: false,
            clips: Vec::new(),
            spawns: r.spawns,
        })
        .collect();
    Some(view)
}

fn chain_room(project: &mut ProjectView, room: &str, skip_if_last: bool) {
    // 录制中：按实际过关顺序追加（同一房间可重复出现：04→04b→04）。
    if skip_if_last && project.chain.last().map(|s| s.as_str()) == Some(room) {
        reindex(project);
        return;
    }
    project.chain.push(room.to_string());
    reindex(project);
}

fn reindex(project: &mut ProjectView) {
    let chain = project.chain.clone();
    for room in project.rooms.iter_mut() {
        room.order = chain.iter().position(|n| n == &room.name).map(|i| i as i64);
    }
    // done visits 与 chain 一一对应（按顺序 0..k-1），live visit 的 order 为 null
    let mut done_order = 0i64;
    for v in project.visits.iter_mut() {
        if v.status == "done" {
            v.order = Some(done_order);
            done_order += 1;
        } else {
            v.order = None;
        }
    }
    project.forward_path = forward_path_from_chain(&chain);
}

fn find_live_idx(project: &ProjectView, room: &str) -> Option<usize> {
    project
        .visits
        .iter()
        .rposition(|v| v.status == "live" && v.room == room)
}

fn remove_live_visits(project: &mut ProjectView) {
    project.visits.retain(|v| v.status != "live");
}

fn ensure_live_visit(project: &mut ProjectView, room: &str) -> usize {
    if let Some(idx) = find_live_idx(project, room) {
        return idx;
    }
    // 只保留当前这一条 live visit；残留的其它房间 live（缺 room_clear）移除
    remove_live_visits(project);
    project.visits.push(Visit {
        room: room.to_string(),
        order: None,
        status: "live".to_string(),
        nodes: Vec::new(),
        spliced: false,
        pieces: 0,
    });
    project.visits.len() - 1
}

fn opt_close(a: Option<f64>, b: Option<f64>, tol: f64) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => (x - y).abs() <= tol,
        (None, None) => true,
        _ => false,
    }
}

fn node_almost_same(a: &VisitNode, b: &VisitNode) -> bool {
    if a.kind != b.kind || a.idx != b.idx {
        return false;
    }
    if (a.rx - b.rx).abs() > 1e-4 || (a.ry - b.ry).abs() > 1e-4 {
        return false;
    }
    opt_close(a.x, b.x, 0.5) && opt_close(a.y, b.y, 0.5)
}

fn exit_node_from_event(ev: &Value) -> Option<VisitNode> {
    let prx = ev_f64(ev, "prx");
    let pry = ev_f64(ev, "pry");
    if prx.is_none() && pry.is_none() {
        return None;
    }
    Some(VisitNode {
        kind: "exit".to_string(),
        idx: None,
        x: ev_f64(ev, "px"),
        y: ev_f64(ev, "py"),
        rx: prx.unwrap_or(0.0),
        ry: pry.unwrap_or(0.0),
        t: None,
    })
}

/// 把一条账本事件应用到实时项目视图（过关/尝试/死亡/吃心/复活点/进度重置）。
pub fn apply_live_event(project: &mut ProjectView, ev: &Value) {
    if project.map_key.is_none() {
        return;
    }
    let Some(ty) = ev.get("type").and_then(|v| v.as_str()) else {
        return;
    };
    match ty {
        "attempt_start" => {
            let Some(room) = ev_str(ev, "room") else { return };
            if let Some(r) = project.rooms.iter_mut().find(|r| r.name == room) {
                r.attempts += 1;
                if r.state == "unvisited" {
                    r.state = "tried".to_string();
                }
            }
            let kind = ev_str(ev, "kind").unwrap_or_default();
            let has_live_same = find_live_idx(project, &room).is_some();
            if has_live_same {
                // 已有同房 live visit 则不重复开
            } else {
                let has_live = project.visits.iter().any(|v| v.status == "live");
                let prev_room = project.visits.last().map(|v| v.room.clone());
                let room_changed = prev_room.as_deref() != Some(room.as_str());
                if kind == "enter" || (!has_live && room_changed) {
                    remove_live_visits(project);
                    project.visits.push(Visit {
                        room: room.clone(),
                        order: None,
                        status: "live".to_string(),
                        nodes: Vec::new(),
                        spliced: false,
                        pieces: 0,
                    });
                }
            }
        }
        "respawn_point" => {
            let Some(room) = ev_str(ev, "room") else { return };
            if room.is_empty() {
                return;
            }
            let idx = ensure_live_visit(project, &room);
            let node = VisitNode {
                kind: ev_str(ev, "kind").unwrap_or_else(|| "enter".to_string()),
                idx: ev.get("idx").and_then(|v| v.as_i64()),
                x: ev_f64(ev, "x"),
                y: ev_f64(ev, "y"),
                rx: ev_f64(ev, "rx").unwrap_or(0.0),
                ry: ev_f64(ev, "ry").unwrap_or(0.0),
                t: None,
            };
            let visit = &mut project.visits[idx];
            if let Some(last) = visit.nodes.last() {
                if node_almost_same(last, &node) {
                    return;
                }
            }
            visit.nodes.push(node);
        }
        "progress_reset" => {
            let Some(room) = ev_str(ev, "room") else { return };
            if room.is_empty() {
                return;
            }
            let idx = ensure_live_visit(project, &room);
            let rx = ev_f64(ev, "rx");
            let ry = ev_f64(ev, "ry");
            let enter = if rx.is_some() || ry.is_some() {
                Some(VisitNode {
                    kind: "enter".to_string(),
                    idx: ev.get("idx").and_then(|v| v.as_i64()),
                    x: ev_f64(ev, "x"),
                    y: ev_f64(ev, "y"),
                    rx: rx.unwrap_or(0.0),
                    ry: ry.unwrap_or(0.0),
                    t: None,
                })
            } else {
                None
            };
            let visit = &mut project.visits[idx];
            visit.nodes.clear();
            if let Some(node) = enter {
                visit.nodes.push(node);
            }
        }
        "death" => {
            let Some(room) = ev_str(ev, "room") else { return };
            if let Some(r) = project.rooms.iter_mut().find(|r| r.name == room) {
                r.deaths += 1;
                if r.state == "unvisited" {
                    r.state = "tried".to_string();
                }
            }
        }
        "room_clear" => {
            let Some(from) = ev_str(ev, "from") else { return };
            if let Some(r) = project.rooms.iter_mut().find(|r| r.name == from) {
                r.state = "cleared".to_string();
            }
            let exit = exit_node_from_event(ev);
            match find_live_idx(project, &from) {
                Some(idx) => {
                    let v = &mut project.visits[idx];
                    if let Some(node) = exit {
                        v.nodes.push(node);
                    }
                    v.status = "done".to_string();
                }
                None => {
                    project.visits.push(Visit {
                        room: from.clone(),
                        order: None,
                        status: "done".to_string(),
                        nodes: exit.into_iter().collect(),
                        spliced: false,
                        pieces: 0,
                    });
                }
            }
            chain_room(project, &from, false);
        }
        "room_teleport" => {
            let Some(from) = ev_str(ev, "from") else { return };
            if let Some(r) = project.rooms.iter_mut().find(|r| r.name == from) {
                r.state = "cleared".to_string();
            }
            let exit = exit_node_from_event(ev);
            match find_live_idx(project, &from) {
                Some(idx) => {
                    let v = &mut project.visits[idx];
                    if let Some(node) = exit {
                        v.nodes.push(node);
                    }
                    v.status = "done".to_string();
                }
                None => {
                    project.visits.push(Visit {
                        room: from.clone(),
                        order: None,
                        status: "done".to_string(),
                        nodes: exit.into_iter().collect(),
                        spliced: false,
                        pieces: 0,
                    });
                }
            }
            chain_room(project, &from, false);
        }
        "strawberry" => {
            let Some(room) = ev_str(ev, "room") else { return };
            if let Some(r) = project.rooms.iter_mut().find(|r| r.name == room) {
                r.berry = true;
            }
        }
        "map_complete" => {
            let Some(room) = ev_str(ev, "room") else { return };
            if let Some(r) = project.rooms.iter_mut().find(|r| r.name == room) {
                r.state = "cleared".to_string();
                r.heart = true;
            }
            let will_append = project.chain.last().map(|s| s != &room).unwrap_or(true);
            let live_idx = find_live_idx(project, &room);
            if will_append {
                if let Some(idx) = live_idx {
                    project.visits[idx].status = "done".to_string();
                } else {
                    project.visits.push(Visit {
                        room: room.clone(),
                        order: None,
                        status: "done".to_string(),
                        nodes: Vec::new(),
                        spliced: false,
                        pieces: 0,
                    });
                }
            } else if let Some(idx) = live_idx {
                // chain 因 skip_if_last 未追加，移除 live 以保持 visits 与 chain 对齐
                project.visits.remove(idx);
            }
            chain_room(project, &room, true);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("cc_live_{}_{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("maps")).unwrap();
        dir
    }

    #[test]
    fn live_project_from_map_json_and_events() {
        let dir = temp_dir("flow");
        let mk = map_key("StrawberryJam2021/1-Beginner/coffe", 0);
        let mj = json!({
            "v": 1,
            "bounds": {"x": -64, "y": -216, "w": 1024, "h": 500},
            "start": "c-01",
            "rooms": [
                {"name": "c-01", "bounds": {"x": 0, "y": 0, "w": 320, "h": 180}},
                {"name": "c-02", "bounds": {"x": 320, "y": -100, "w": 500, "h": 300}},
                {"name": "c-03", "bounds": {"x": 820, "y": -50, "w": 300, "h": 200}}
            ]
        });
        std::fs::write(dir.join("maps").join(format!("{mk}.json")), mj.to_string()).unwrap();

        let enter = json!({"type":"map_enter","area_sid":"StrawberryJam2021/1-Beginner/coffe","mode":0,"title":"Coffe","room":"c-01"});
        let mut p = build_live_project(&dir, &enter).expect("project");
        assert_eq!(p.map_key.as_deref(), Some(mk.as_str()));
        assert_eq!(p.rooms.len(), 3);
        assert!(p
            .rooms
            .iter()
            .all(|r| r.state == "unvisited"
                && r.clip_url.is_none()
                && !r.berry
                && r.clips.is_empty()));
        assert_eq!(p.map.as_ref().unwrap().start, "c-01");
        assert!(p.forward_path.is_empty());

        apply_live_event(&mut p, &json!({"type":"attempt_start","room":"c-01","kind":"enter"}));
        assert_eq!(p.rooms[0].state, "tried");
        assert_eq!(p.rooms[0].attempts, 1);

        apply_live_event(&mut p, &json!({"type":"room_clear","from":"c-01","to":"c-02"}));
        assert_eq!(p.rooms[0].state, "cleared");
        assert_eq!(p.rooms[0].order, Some(0));
        assert_eq!(p.chain, vec!["c-01"]);

        // c-02 死两次 + 重生三次（enter + 2 respawn）
        for _ in 0..2 {
            apply_live_event(&mut p, &json!({"type":"death","room":"c-02"}));
            apply_live_event(&mut p, &json!({"type":"attempt_start","room":"c-02","kind":"respawn"}));
        }
        apply_live_event(&mut p, &json!({"type":"attempt_start","room":"c-02","kind":"enter"}));
        assert_eq!((p.rooms[1].attempts, p.rooms[1].deaths), (3, 2));
        assert_eq!(p.rooms[1].state, "tried");

        apply_live_event(&mut p, &json!({"type":"room_clear","from":"c-02","to":"c-03"}));
        assert_eq!(p.rooms[1].state, "cleared");
        assert_eq!(p.rooms[1].order, Some(1));

        // 吃心（无 room_clear）：记为通关并置链末、标 ♥
        apply_live_event(&mut p, &json!({"type":"map_complete","room":"c-03"}));
        assert_eq!(p.rooms[2].state, "cleared");
        assert_eq!(p.rooms[2].order, Some(2));
        assert!(p.rooms[2].heart);

        // 重过 c-01（重开区域）：追加到链末，不挪动旧位置；order 仍为首次出现序号
        apply_live_event(&mut p, &json!({"type":"room_clear","from":"c-01","to":"c-02"}));
        assert_eq!(p.chain, vec!["c-01", "c-02", "c-03", "c-01"]);
        assert_eq!(p.rooms[0].order, Some(0));
        assert_eq!(p.rooms[1].order, Some(1));
        assert_eq!(p.rooms[2].order, Some(2));
        assert!(p.forward_path.iter().all(|n| !n.loop_node));
        assert_eq!(
            p.forward_path.iter().map(|n| n.room.as_str()).collect::<Vec<_>>(),
            vec!["c-01", "c-02", "c-03"]
        );

        // 草莓事件：对应房间 berry=true
        apply_live_event(&mut p, &json!({"type":"strawberry","room":"c-03","id":1}));
        assert!(p.rooms[2].berry);
        assert!(!p.rooms[0].berry);
        // 已在链末的 map_complete 不重复追加
        apply_live_event(&mut p, &json!({"type":"map_complete","room":"c-01"}));
        assert_eq!(p.chain, vec!["c-01", "c-02", "c-03", "c-01"]);

        // hub/未知事件不应破坏视图
        apply_live_event(&mut p, &json!({"type":"hub_enter","room":"lobby"}));
        apply_live_event(&mut p, &json!({"type":"warp","room":"x"}));
        assert_eq!(p.rooms.len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_chain_loop_forward_path_strawberry_and_total() {
        let dir = temp_dir("loop");
        let mk = map_key("StrawberryJam2021/1-Beginner/berry", 0);
        let mj = json!({
            "v": 1,
            "bounds": {"x": -64, "y": -216, "w": 1024, "h": 500},
            "start": "01",
            "strawberries_total": 3,
            "rooms": [
                {"name": "01", "bounds": {"x": 0, "y": 0, "w": 320, "h": 180}},
                {"name": "02", "bounds": {"x": 320, "y": 0, "w": 320, "h": 180}},
                {"name": "04", "bounds": {"x": 640, "y": 0, "w": 320, "h": 180}},
                {"name": "04b", "bounds": {"x": 640, "y": 200, "w": 320, "h": 180}},
                {"name": "05", "bounds": {"x": 960, "y": 0, "w": 320, "h": 180}}
            ]
        });
        std::fs::write(dir.join("maps").join(format!("{mk}.json")), mj.to_string()).unwrap();
        let enter = json!({"type":"map_enter","area_sid":"StrawberryJam2021/1-Beginner/berry","mode":0,"title":"Berry","room":"01"});
        let mut p = build_live_project(&dir, &enter).expect("project");
        assert_eq!(p.map.as_ref().unwrap().strawberries_total, Some(3));

        for (from, to) in [("01", "02"), ("02", "04"), ("04", "04b"), ("04b", "04"), ("04", "05")] {
            apply_live_event(&mut p, &json!({"type":"room_clear","from":from,"to":to}));
        }
        apply_live_event(&mut p, &json!({"type":"strawberry","room":"04b"}));
        apply_live_event(&mut p, &json!({"type":"map_complete","room":"05"}));
        assert_eq!(p.chain, vec!["01", "02", "04", "04b", "04", "05"]);
        let fp: Vec<(String, bool)> = p.forward_path.iter().map(|n| (n.room.clone(), n.loop_node)).collect();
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
        let r04 = p.rooms.iter().find(|r| r.name == "04").unwrap();
        assert_eq!(r04.order, Some(2));
        let r04b = p.rooms.iter().find(|r| r.name == "04b").unwrap();
        assert_eq!(r04b.order, Some(3));
        assert!(r04b.berry);
        let r05 = p.rooms.iter().find(|r| r.name == "05").unwrap();
        assert_eq!(r05.order, Some(5));
        assert!(r05.heart);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_project_missing_map_file_still_returns_header() {
        let dir = temp_dir("missing");
        let enter = json!({"type":"map_enter","area_sid":"Celeste/1-ForsakenCity","mode":0,"title":"Forsaken City","room":"1-A"});
        let p = build_live_project(&dir, &enter).expect("project header");
        assert_eq!(p.rooms.len(), 0);
        assert!(p.map.is_none());
        assert_eq!(p.title.as_deref(), Some("Forsaken City"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_project_reads_spawns_and_applies_v3_event_flow() {
        let dir = temp_dir("v3flow");
        let mk = map_key("StrawberryJam2021/1-Beginner/cellularAutomaton", 0);
        let mj = json!({
            "v": 1,
            "bounds": {"x": 0, "y": -552, "w": 1280, "h": 552},
            "start": "04",
            "rooms": [
                {"name": "04", "bounds": {"x": 0, "y": 0, "w": 480, "h": 184},
                 "spawns": [{"rx": 0.5, "ry": 0.91304}, {"rx": 0.06667, "ry": 0.91304}]},
                {"name": "04b", "bounds": {"x": 480, "y": 0, "w": 320, "h": 184}},
                {"name": "05", "bounds": {"x": 800, "y": 0, "w": 480, "h": 184},
                 "spawns": [{"rx": 0.1, "ry": 0.2}]}
            ]
        });
        std::fs::write(dir.join("maps").join(format!("{mk}.json")), mj.to_string()).unwrap();
        let enter = json!({"type":"map_enter","area_sid":"StrawberryJam2021/1-Beginner/cellularAutomaton","mode":0,"title":"Cellular Automaton","room":"04"});
        let mut p = build_live_project(&dir, &enter).expect("project");
        assert!(p.visits.is_empty());
        let r04 = p.rooms.iter().find(|r| r.name == "04").unwrap();
        assert_eq!(r04.spawns.len(), 2);
        assert_eq!(r04.spawns[0].rx, 0.5);
        assert_eq!(r04.spawns[0].ry, 0.91304);
        let r04b = p.rooms.iter().find(|r| r.name == "04b").unwrap();
        assert!(r04b.spawns.is_empty());

        apply_live_event(&mut p, &json!({"type":"attempt_start","room":"04","kind":"enter"}));
        assert_eq!(p.rooms[0].state, "tried");
        assert_eq!(p.rooms[0].attempts, 1);
        assert_eq!(p.visits.len(), 1);
        assert_eq!(p.visits[0].room, "04");
        assert_eq!(p.visits[0].status, "live");
        assert!(p.visits[0].order.is_none() && p.visits[0].nodes.is_empty());

        apply_live_event(&mut p, &json!({
            "type":"respawn_point","room":"04","kind":"enter","idx":0,
            "x":240.0,"y":168.0,"rx":0.5,"ry":0.91304
        }));
        apply_live_event(&mut p, &json!({
            "type":"respawn_point","room":"04","kind":"checkpoint","idx":1,
            "x":32.0,"y":168.0,"rx":0.06667,"ry":0.91304
        }));
        // 重复事件去重
        apply_live_event(&mut p, &json!({
            "type":"respawn_point","room":"04","kind":"checkpoint","idx":1,
            "x":32.0,"y":168.0,"rx":0.06667,"ry":0.91304
        }));
        assert_eq!(p.visits[0].nodes.len(), 2);
        assert_eq!(p.visits[0].nodes[0].kind, "enter");
        assert_eq!(p.visits[0].nodes[0].idx, Some(0));
        assert_eq!(p.visits[0].nodes[0].x, Some(240.0));
        assert_eq!(p.visits[0].nodes[0].t, None);
        assert_eq!(p.visits[0].nodes[1].kind, "checkpoint");
        assert_eq!(p.visits[0].nodes[1].idx, Some(1));

        // 死亡不加节点；respawn 不重复开 Visit
        apply_live_event(&mut p, &json!({"type":"death","room":"04"}));
        apply_live_event(&mut p, &json!({"type":"attempt_start","room":"04","kind":"respawn"}));
        assert_eq!(p.rooms[0].deaths, 1);
        assert_eq!(p.rooms[0].attempts, 2);
        assert_eq!(p.visits.len(), 1);
        assert_eq!(p.visits[0].nodes.len(), 2);

        // progress_reset：先清空；带 rx/ry 时补 enter 节点
        apply_live_event(&mut p, &json!({"type":"progress_reset","room":"04","reason":"state_restore"}));
        assert_eq!(p.visits.len(), 1);
        assert!(p.visits[0].nodes.is_empty());
        apply_live_event(&mut p, &json!({
            "type":"progress_reset","room":"04","reason":"restart","idx":1,
            "x":32.0,"y":168.0,"rx":0.06667,"ry":0.91304
        }));
        assert_eq!(p.visits[0].nodes.len(), 1);
        assert_eq!(p.visits[0].nodes[0].kind, "enter");
        assert_eq!(p.visits[0].nodes[0].idx, Some(1));
        assert_eq!(p.visits[0].nodes[0].rx, 0.06667);
        apply_live_event(&mut p, &json!({
            "type":"respawn_point","room":"04","kind":"checkpoint","idx":2,
            "x":120.0,"y":150.0,"rx":0.25,"ry":0.9
        }));
        assert_eq!(p.visits[0].nodes.len(), 2);

        // 04 过关：补 exit，转 done，order=0
        apply_live_event(&mut p, &json!({
            "type":"room_clear","from":"04","to":"04b","px":8.0,"py":160.0,"prx":0.01667,"pry":0.86957
        }));
        assert_eq!(p.chain, vec!["04"]);
        assert_eq!(p.visits[0].status, "done");
        assert_eq!(p.visits[0].order, Some(0));
        assert_eq!(p.visits[0].nodes.len(), 3);
        let exit0 = p.visits[0].nodes.last().unwrap();
        assert_eq!(exit0.kind, "exit");
        assert_eq!(exit0.idx, None);
        assert_eq!(exit0.x, Some(8.0));
        assert_eq!(exit0.rx, 0.01667);
        assert_eq!(exit0.t, None);
        assert_eq!(p.rooms[0].state, "cleared");

        // 进入 04b → 回 04（同房两次 Visit）
        apply_live_event(&mut p, &json!({"type":"attempt_start","room":"04b","kind":"enter"}));
        apply_live_event(&mut p, &json!({
            "type":"respawn_point","room":"04b","kind":"enter","idx":0,"rx":0.5,"ry":0.9
        }));
        assert_eq!(p.visits.len(), 2);
        assert_eq!(p.visits[1].room, "04b");
        assert_eq!(p.visits[1].status, "live");
        apply_live_event(&mut p, &json!({
            "type":"room_clear","from":"04b","to":"04","prx":0.9,"pry":0.5
        }));
        assert_eq!(p.chain, vec!["04", "04b"]);
        assert_eq!(p.visits[1].status, "done");
        assert_eq!(p.visits[1].order, Some(1));
        assert_eq!(p.visits[1].nodes.len(), 2);

        apply_live_event(&mut p, &json!({"type":"attempt_start","room":"04","kind":"enter"}));
        assert_eq!(p.visits.len(), 3);
        assert_eq!(p.visits[2].room, "04");
        assert_eq!(p.visits[2].status, "live");
        assert!(p.visits[2].order.is_none() && p.visits[2].nodes.is_empty());
        // 第一次 04 Visit 不受影响
        assert_eq!(p.visits[0].order, Some(0));
        assert_eq!(p.visits[0].nodes.len(), 3);
        apply_live_event(&mut p, &json!({
            "type":"respawn_point","room":"04","kind":"enter","idx":1,
            "x":32.0,"y":168.0,"rx":0.06667,"ry":0.91304
        }));
        apply_live_event(&mut p, &json!({
            "type":"room_clear","from":"04","to":"05","px":460.0,"py":80.0,"prx":0.95833,"pry":0.43478
        }));
        assert_eq!(p.chain, vec!["04", "04b", "04"]);
        assert_eq!(p.visits.len(), 3);
        assert_eq!(p.visits[2].status, "done");
        assert_eq!(p.visits[2].order, Some(2));
        assert_eq!(p.visits[2].nodes.len(), 2);
        assert_eq!(p.visits[2].nodes[1].kind, "exit");
        assert_eq!(p.visits[0].nodes.len(), 3);

        // 吃心：关闭 05 live visit，不追加 exit；重复 map_complete 不重复追加
        apply_live_event(&mut p, &json!({"type":"attempt_start","room":"05","kind":"enter"}));
        apply_live_event(&mut p, &json!({
            "type":"respawn_point","room":"05","kind":"enter","idx":0,"rx":0.1,"ry":0.2
        }));
        apply_live_event(&mut p, &json!({"type":"map_complete","room":"05"}));
        assert_eq!(p.chain, vec!["04", "04b", "04", "05"]);
        assert_eq!(p.visits.len(), 4);
        assert_eq!(p.visits[3].room, "05");
        assert_eq!(p.visits[3].status, "done");
        assert_eq!(p.visits[3].order, Some(3));
        assert_eq!(p.visits[3].nodes.len(), 1);
        assert!(p.rooms.iter().find(|r| r.name == "05").unwrap().heart);
        apply_live_event(&mut p, &json!({"type":"map_complete","room":"05"}));
        assert_eq!(p.chain.len(), 4);
        assert_eq!(p.visits.len(), 4);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_room_teleport_clears_source_and_chains() {
        let dir = temp_dir("teleport");
        let mk = map_key("Test/Teleport", 0);
        let mj = json!({
            "v": 1,
            "bounds": {"x": 0, "y": 0, "w": 640, "h": 180},
            "start": "A",
            "rooms": [
                {"name": "A", "bounds": {"x": 0, "y": 0, "w": 320, "h": 180}},
                {"name": "B", "bounds": {"x": 320, "y": 0, "w": 320, "h": 180}}
            ]
        });
        std::fs::write(dir.join("maps").join(format!("{mk}.json")), mj.to_string()).unwrap();
        let enter = json!({"type":"map_enter","area_sid":"Test/Teleport","mode":0,"title":"Teleport","room":"A"});
        let mut p = build_live_project(&dir, &enter).expect("project");

        apply_live_event(&mut p, &json!({"type":"attempt_start","room":"A","kind":"enter"}));
        apply_live_event(&mut p, &json!({
            "type":"room_teleport","from":"A","to":"B","reason":"teleport",
            "px":100.0,"py":120.0,"prx":0.3125,"pry":0.6667
        }));
        assert_eq!(p.rooms[0].state, "cleared");
        assert_eq!(p.chain, vec!["A"]);
        assert_eq!(p.visits.len(), 1);
        assert_eq!(p.visits[0].room, "A");
        assert_eq!(p.visits[0].status, "done");
        assert_eq!(p.visits[0].order, Some(0));
        assert_eq!(p.visits[0].nodes.len(), 1);
        assert_eq!(p.visits[0].nodes[0].kind, "exit");

        // 无 live visit 的 teleport：补 done visit（无 px/py 时 nodes 为空）
        apply_live_event(&mut p, &json!({"type":"room_teleport","from":"B","to":"A"}));
        assert_eq!(p.rooms[1].state, "cleared");
        assert_eq!(p.chain, vec!["A", "B"]);
        assert_eq!(p.visits.len(), 2);
        assert_eq!(p.visits[1].room, "B");
        assert_eq!(p.visits[1].status, "done");
        assert_eq!(p.visits[1].order, Some(1));
        assert!(p.visits[1].nodes.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_missing_live_visit_and_stale_live_stay_aligned() {
        let dir = temp_dir("align");
        let mk = map_key("Test/Align", 0);
        let mj = json!({
            "v": 1,
            "bounds": {"x": 0, "y": 0, "w": 640, "h": 180},
            "start": "A",
            "rooms": [
                {"name": "A", "bounds": {"x": 0, "y": 0, "w": 320, "h": 180}},
                {"name": "B", "bounds": {"x": 320, "y": 0, "w": 320, "h": 180}}
            ]
        });
        std::fs::write(dir.join("maps").join(format!("{mk}.json")), mj.to_string()).unwrap();
        let enter = json!({"type":"map_enter","area_sid":"Test/Align","mode":0,"title":"Align","room":"A"});
        let mut p = build_live_project(&dir, &enter).expect("project");

        // 没有 live visit 的 room_clear 也补一条 done visit
        apply_live_event(&mut p, &json!({
            "type":"room_clear","from":"A","to":"B","px":300.0,"py":100.0,"prx":0.9,"pry":0.5
        }));
        assert_eq!(p.chain, vec!["A"]);
        assert_eq!(p.visits.len(), 1);
        assert_eq!(p.visits[0].status, "done");
        assert_eq!(p.visits[0].order, Some(0));
        assert_eq!(p.visits[0].nodes.len(), 1);
        assert_eq!(p.visits[0].nodes[0].kind, "exit");

        // 没有 live visit 的 map_complete 也补 done visit
        apply_live_event(&mut p, &json!({"type":"map_complete","room":"B"}));
        assert_eq!(p.chain, vec!["A", "B"]);
        assert_eq!(p.visits.len(), 2);
        assert_eq!(p.visits[1].status, "done");
        assert_eq!(p.visits[1].order, Some(1));
        assert!(p.visits[1].nodes.is_empty());

        // 重复 map_complete 不追加 visit
        apply_live_event(&mut p, &json!({"type":"map_complete","room":"B"}));
        assert_eq!(p.chain.len(), 2);
        assert_eq!(p.visits.len(), 2);

        // 残留的异房 live visit 在新房 attempt_start(enter) 时被移除，不会出现两条 live
        apply_live_event(&mut p, &json!({"type":"attempt_start","room":"B","kind":"enter"}));
        assert_eq!(p.visits.len(), 3);
        assert_eq!(p.visits[2].room, "B");
        assert_eq!(p.visits[2].status, "live");
        assert_eq!(p.visits[0].order, Some(0));
        assert_eq!(p.visits[1].order, Some(1));
        apply_live_event(&mut p, &json!({"type":"attempt_start","room":"A","kind":"enter"}));
        assert_eq!(p.visits.len(), 3);
        assert_eq!(p.visits.iter().filter(|v| v.status == "live").count(), 1);
        assert_eq!(p.visits[2].room, "A");
        assert_eq!(p.visits[2].status, "live");
        assert!(p.visits[2].order.is_none());
        // 同房重复 attempt_start(enter) 不重复开
        apply_live_event(&mut p, &json!({"type":"attempt_start","room":"A","kind":"enter"}));
        assert_eq!(p.visits.len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
