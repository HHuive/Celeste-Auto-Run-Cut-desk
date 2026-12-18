use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::oneshot;

use crate::config;
use crate::plugins;
use crate::recorder::RecMsg;
use crate::sessions;
use crate::state::Shared;
use crate::util::now_ms;

#[derive(Clone, Debug, Serialize)]
pub struct ToolDef {
    pub name: String,
    pub title: String,
    pub description: String,
    pub input_schema: Value,
}

fn tool(name: &str, title: &str, description: &str, input_schema: Value) -> ToolDef {
    ToolDef {
        name: name.to_string(),
        title: title.to_string(),
        description: description.to_string(),
        input_schema,
    }
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": props,
        "required": required,
        "additionalProperties": true,
    })
}

/// 内建命令清单（Agent 工具）。
pub fn tools() -> Vec<ToolDef> {
    vec![
        tool(
            "recorder.arm",
            "开始录制（就绪）",
            "录制开关置为就绪（armed）；之后进入任何非大厅图自动开录，若当前已在非大厅图内则立即开录。",
            obj(json!({}), &[]),
        ),
        tool(
            "recorder.disarm",
            "停止录制并回待机",
            "若正在录制则停录（只停录不出片），并回到待机（idle），不再自动开录。",
            obj(json!({}), &[]),
        ),
        tool(
            "recorder.status",
            "录制状态",
            "返回当前录制状态树节点（state/obs/celeste/current）。",
            obj(json!({}), &[]),
        ),
        tool(
            "session.open",
            "打开场次",
            "打开某场次所在项目（读取该项目全部场次的 map.json/cutlist.json 合并房间卡片状态）。",
            obj(json!({"id": {"type": "string", "description": "场次 id，如 20261216-213000"}}), &["id"]),
        ),
        tool(
            "project.select",
            "切换项目",
            "切换当前项目（map_key），把该项目全部场次合并分析生成房间卡片状态。",
            obj(json!({"map_key": {"type": "string", "description": "地图键，如 Celeste-1-ForsakenCity__m0"}}), &["map_key"]),
        ),
        tool(
            "rooms.select",
            "选中房间",
            "选中房间并设置播放器片段；可选 clip（片段 id）指定播放该房间的某个片段，省略时用主片段。",
            obj(
                json!({
                    "room": {"type": "string", "description": "房间名"},
                    "clip": {"type": "string", "description": "片段 id（对应 room.clips[].id），省略时用房间主片段"}
                }),
                &["room"],
            ),
        ),
        tool(
            "rooms.deselect",
            "取消选中房间",
            "清空当前选中房间与播放器状态。",
            obj(json!({}), &[]),
        ),
        tool(
            "rooms.delete",
            "删除房间",
            "删除该房间在所有场次中的片段/成片记录并恢复为未到达（master 录像与账本保留）。",
            obj(
                json!({
                    "room": {"type": "string", "description": "房间名"},
                    "map_key": {"type": "string", "description": "地图键；省略时取当前项目"}
                }),
                &["room"],
            ),
        ),
        tool(
            "project.delete",
            "删除地图",
            "删除该地图的全部输出场次目录（不可恢复；账本保留不动）。",
            obj(
                json!({
                    "map_key": {"type": "string", "description": "地图键；省略时取当前项目"}
                }),
                &[],
            ),
        ),
        tool(
            "player.play",
            "播放片段",
            "播放当前选中房间的片段（后端只回显状态，实际播放由前端控件执行）。",
            obj(json!({}), &[]),
        ),
        tool(
            "player.pause",
            "暂停片段",
            "暂停当前片段播放。",
            obj(json!({}), &[]),
        ),
        tool(
            "player.toggle",
            "播放/暂停切换",
            "切换当前片段的播放/暂停状态。",
            obj(json!({}), &[]),
        ),
        tool(
            "player.seek",
            "跳转播放位置",
            "设置播放器时间位置（秒）。",
            obj(json!({"time": {"type": "number", "description": "目标时间（秒）"}}), &["time"]),
        ),
        tool(
            "export.film",
            "生成成片",
            "异步运行 cut.py export，合并同图多场生成 film.mp4；完成后更新 state.export。",
            obj(
                json!({
                    "session_id": {"type": "string", "description": "主场次 id（缺省取当前项目最新 stopped 场次）"},
                    "fade_frames": {"type": "integer", "description": "淡入淡出帧数，默认 0（硬切）", "default": 0},
                    "retry_hold": {"type": "number", "description": "重试停顿：每段末尾额外保留秒数，>=0（0 关闭；不传用 cut.py 默认 1.0）", "minimum": 0},
                    "partial": {"type": "boolean", "description": "未完成也出片（partial），默认 false", "default": false}
                }),
                &[],
            ),
        ),
        tool(
            "render.set_order",
            "设置渲染顺序",
            "保存当前项目的自定义渲染顺序（render_order.json），按 clip_ids 顺序生成成片；允许空数组。",
            obj(
                json!({
                    "clip_ids": {
                        "type": "array",
                        "items": {"type": "string"},
                        "description": "按成片顺序排列的片段 id（rooms[].clips[].id）"
                    },
                    "map_key": {"type": "string", "description": "地图键；省略时取当前项目，若提供必须等于当前项目"}
                }),
                &["clip_ids"],
            ),
        ),
        tool(
            "render.reset",
            "重置渲染顺序",
            "删除当前项目的自定义渲染顺序（render_order.json），恢复智能默认顺序。",
            obj(json!({}), &[]),
        ),
        tool(
            "session.analyze",
            "重新分析场次",
            "重新运行 cut.py analyze，生成 cutlist.json 与各房片段 clips/。",
            obj(json!({"id": {"type": "string", "description": "场次 id（缺省取当前项目最新场次）"}}), &[]),
        ),
        tool(
            "session.recover",
            "恢复中断录像",
            "扫描异常中断（断电/崩溃）留下的未收尾场次与 raw 目录孤立录像并恢复分析；录制中拒绝。",
            json!({"type": "object", "properties": {}}),
        ),
        tool(
            "view.set",
            "设置画布视图",
            "回写画布缩放/平移状态（由前端执行渲染）。",
            obj(
                json!({
                    "zoom": {"type": "number"},
                    "pan_x": {"type": "number"},
                    "pan_y": {"type": "number"}
                }),
                &[],
            ),
        ),
        tool(
            "view.fit",
            "适配整图",
            "请求画布适配整图（fit_nonce 自增）。",
            obj(json!({}), &[]),
        ),
        tool(
            "plugin.reload",
            "重新加载插件",
            "重新扫描插件目录并广播 plugins_changed，让前端卸载旧插件并重新导入。",
            obj(json!({"id": {"type": "string", "description": "插件 id"}}), &["id"]),
        ),
        tool(
            "system.refresh",
            "刷新系统状态",
            "重新扫描输出根历史场次、插件目录，并刷新当前项目。",
            obj(json!({}), &[]),
        ),
        tool(
            "settings.get",
            "读取保存位置设置",
            "返回软件目录、视频保存目录、账本目录、默认值与是否录制中。",
            obj(json!({}), &[]),
        ),
        tool(
            "session.merge",
            "合并补录场次",
            "把默认隔离的新场次（补录/重录）按房间出入口配对并入当前地图项目的渲染顺序与房间候选；不改变原顺序位置；录制中拒绝。",
            obj(
                json!({"id": {"type": "string", "description": "要合并的隔离场次 id"}}),
                &["id"],
            ),
        ),
        tool(
            "session.unmerge",
            "撤销合并场次",
            "把已合并的补录场次从当前地图项目的 merge.json 中移除，恢复合并前的片段顺序与内容；录制中拒绝。",
            obj(
                json!({"id": {"type": "string", "description": "要撤销合并的场次 id"}}),
                &["id"],
            ),
        ),
        tool(
            "settings.set",
            "修改保存位置设置",
            "修改视频保存目录（out_root）与游戏账本目录（ledger_root）；空字符串恢复该项默认，相对路径相对软件目录；录制中拒绝。",
            obj(
                json!({
                    "out_root": {"type": "string", "description": "视频保存目录；空字符串=恢复默认，相对路径相对软件目录"},
                    "ledger_root": {"type": "string", "description": "游戏账本目录（通常为 Celeste/ClearCut）；空字符串=恢复默认"}
                }),
                &[],
            ),
        ),
    ]
}

async fn rec_command(shared: &Arc<Shared>, arm: bool) -> Result<Value, String> {
    let (tx, rx) = oneshot::channel();
    let msg = if arm { RecMsg::Arm(tx) } else { RecMsg::Disarm(tx) };
    shared
        .rec_tx
        .send(msg)
        .map_err(|_| "录制任务未运行".to_string())?;
    match tokio::time::timeout(Duration::from_secs(30), rx).await {
        Ok(Ok(r)) => r,
        Ok(Err(_)) => Err("录制任务已退出".to_string()),
        Err(_) => Err("录制命令超时".to_string()),
    }
}

async fn recorder_status(shared: &Arc<Shared>) -> Value {
    let mut rec = shared.state.read().await.recorder.clone();
    if let Some(cur) = rec.current.as_mut() {
        cur.elapsed_s = ((now_ms().saturating_sub(cur.started_ms)) as f64) / 1000.0;
    }
    serde_json::to_value(rec).unwrap_or(Value::Null)
}

async fn settings_get(shared: &Arc<Shared>) -> Result<Value, String> {
    let sv = shared.settings_view().await;
    serde_json::to_value(sv).map_err(|e| e.to_string())
}

fn optional_string_arg(args: &Value, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("{key} 必须是字符串")),
    }
}

fn setting_storage_value(software_root: &Path, input: &str, resolved: &Path) -> String {
    let t = input.trim();
    if t.is_empty() {
        return String::new();
    }
    if !Path::new(t).is_absolute() {
        return t.replace('\\', "/");
    }
    if let Ok(rel) = resolved.strip_prefix(software_root) {
        let s = rel.to_string_lossy();
        if !s.is_empty() && !s.starts_with("..") {
            return s.replace('\\', "/");
        }
    }
    t.to_string()
}

fn probe_out_root_writable(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("输出目录不可写: {} ({e})", dir.display()))?;
    let probe = dir.join(".clearcut_write_test");
    std::fs::write(&probe, b"clearcut")
        .map_err(|e| format!("输出目录不可写: {} ({e})", dir.display()))?;
    if let Err(e) = std::fs::remove_file(&probe) {
        return Err(format!("输出目录不可写: {} ({e})", dir.display()));
    }
    Ok(())
}

async fn settings_set(shared: &Arc<Shared>, args: &Value) -> Result<Value, String> {
    if shared.state.read().await.recorder.state == "recording" {
        return Err("录制中不能修改保存位置".to_string());
    }
    let out_in = optional_string_arg(args, "out_root")?;
    let ledger_in = optional_string_arg(args, "ledger_root")?;
    let software_root = shared.cfg.software_root.clone();
    let mut sf = config::load_settings_file(&software_root);
    let mut new_out: Option<PathBuf> = None;
    let mut new_ledger: Option<PathBuf> = None;

    if let Some(raw) = out_in.as_deref() {
        let t = raw.trim();
        let target = if t.is_empty() {
            shared.cfg.out_root_default.clone()
        } else {
            config::resolve_relative_path(&software_root, t)
        };
        probe_out_root_writable(&target)?;
        sf.out_root = setting_storage_value(&software_root, t, &target);
        new_out = Some(target);
    }
    if let Some(raw) = ledger_in.as_deref() {
        let t = raw.trim();
        if t.is_empty() {
            let target = shared.cfg.ledger_root_default.clone();
            sf.ledger_root = String::new();
            new_ledger = Some(target);
        } else {
            let target = config::resolve_relative_path(&software_root, t);
            if !target.exists() || !target.is_dir() {
                return Err(
                    "账本目录不存在（请先启动一次游戏或确认 Celeste 安装目录）".to_string()
                );
            }
            sf.ledger_root = setting_storage_value(&software_root, t, &target);
            new_ledger = Some(target);
        }
    }

    if new_out.is_some() || new_ledger.is_some() {
        sf.v = 1;
        config::save_settings_file(&software_root, &sf)
            .map_err(|e| format!("写入 settings.json 失败: {e}"))?;
        shared.set_paths(new_out.clone(), new_ledger.clone());
        shared
            .with_state(|s| {
                s.selection.room = None;
                s.player = crate::state::PlayerState::default();
                s.project = crate::state::ProjectView::default();
            })
            .await;
        sessions::refresh_sessions(shared).await;
        let out_root = shared.out_root();
        let has_cut = sessions::scan_metas(&out_root)
            .iter()
            .any(|m| m.dir.join("cutlist.json").is_file());
        if has_cut {
            sessions::load_latest_project(shared).await;
        }
        let sv = shared.sync_settings_view().await;
        let out_str = sv.out_root.clone();
        shared
            .with_state(|s| s.app.out_root = out_str)
            .await;
        shared.log(&format!(
            "设置已更新 out_root={} ledger_root={}",
            sv.out_root, sv.ledger_root
        ));
        return serde_json::to_value(sv).map_err(|e| e.to_string());
    }

    let sv = shared.sync_settings_view().await;
    serde_json::to_value(sv).map_err(|e| e.to_string())
}

/// 命令分发入口（HTTP /api/call 与 /api/agent/call 共用）。
pub async fn call(shared: &Arc<Shared>, name: &str, args: Value) -> Result<Value, String> {
    let args = if args.is_null() {
        json!({})
    } else if args.is_object() {
        args
    } else {
        return Err("args 必须是 JSON 对象".to_string());
    };
    match name {
        "recorder.arm" => rec_command(shared, true).await,
        "recorder.disarm" => rec_command(shared, false).await,
        "recorder.status" => Ok(recorder_status(shared).await),
        "session.open" => sessions::open_session(shared, &args).await,
        "project.select" => sessions::select_project(shared, &args).await,
        "rooms.select" => sessions::select_room(shared, &args).await,
        "rooms.deselect" => sessions::deselect_room(shared).await,
        "rooms.delete" => sessions::delete_room(shared, &args).await,
        "project.delete" => sessions::delete_project(shared, &args).await,
        "player.play" | "player.pause" | "player.toggle" | "player.seek" => {
            sessions::player_command(shared, name, &args).await
        }
        "export.film" => sessions::start_export(shared, &args).await,
        "render.set_order" => sessions::set_render_order(shared, &args).await,
        "render.reset" => sessions::reset_render_order(shared, &args).await,
        "session.analyze" => sessions::analyze_session(shared, &args).await,
        "session.recover" => {
            let report = sessions::recover_interrupted(shared).await?;
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        "session.merge" => sessions::merge_session(shared, &args).await,
        "session.unmerge" => sessions::unmerge_session(shared, &args).await,
        "view.set" => {
            let view = shared
                .with_state(|s| {
                    if let Some(z) = args.get("zoom").and_then(|v| v.as_f64()) {
                        s.view.zoom = z;
                    }
                    if let Some(x) = args.get("pan_x").and_then(|v| v.as_f64()) {
                        s.view.pan_x = x;
                    }
                    if let Some(y) = args.get("pan_y").and_then(|v| v.as_f64()) {
                        s.view.pan_y = y;
                    }
                    s.view.clone()
                })
                .await;
            serde_json::to_value(view).map_err(|e| e.to_string())
        }
        "view.fit" => {
            let view = shared
                .with_state(|s| {
                    s.view.fit_nonce = s.view.fit_nonce.wrapping_add(1);
                    s.view.clone()
                })
                .await;
            serde_json::to_value(view).map_err(|e| e.to_string())
        }
        "plugin.reload" => plugins::reload_plugin(shared, &args).await,
        "settings.get" => settings_get(shared).await,
        "settings.set" => settings_set(shared, &args).await,
        "system.refresh" => {
            sessions::refresh_sessions(shared).await;
            let entries = plugins::refresh_plugins(shared).await;
            let map_key = { shared.state.read().await.project.map_key.clone() };
            let mut project_refreshed = false;
            if let Some(ref mk) = map_key {
                match sessions::rebuild_project(shared, mk).await {
                    Ok(_) => project_refreshed = true,
                    Err(e) => eprintln!("[system.refresh] 刷新项目失败 {mk}: {e}"),
                }
            }
            let n_sessions = { shared.state.read().await.session_list.len() };
            Ok(json!({
                "sessions": n_sessions,
                "plugins": entries.len(),
                "project": map_key,
                "project_refreshed": project_refreshed,
            }))
        }
        _ => Err(format!("未知命令: {name}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_cover_contract_commands() {
        let names: Vec<String> = tools().into_iter().map(|t| t.name).collect();
        for want in [
            "recorder.arm",
            "recorder.disarm",
            "recorder.status",
            "session.open",
            "project.select",
            "rooms.select",
            "rooms.deselect",
            "rooms.delete",
            "project.delete",
            "player.play",
            "player.pause",
            "player.toggle",
            "player.seek",
            "export.film",
            "render.set_order",
            "render.reset",
            "session.analyze",
            "session.recover",
            "session.merge",
            "session.unmerge",
            "view.set",
            "view.fit",
            "plugin.reload",
            "system.refresh",
            "settings.get",
            "settings.set",
        ] {
            assert!(names.iter().any(|n| n == want), "missing tool {want}");
        }
        // 每个工具都有 input_schema
        for t in tools() {
            assert_eq!(t.input_schema["type"], "object");
            assert!(!t.title.is_empty());
            assert!(!t.description.is_empty());
        }
        // 增量参数：rooms.select 可选 clip；export.film 可选 retry_hold
        let tools = tools();
        let rs = tools.iter().find(|t| t.name == "rooms.select").unwrap();
        assert!(rs.input_schema["properties"].get("clip").is_some());
        let ef = tools.iter().find(|t| t.name == "export.film").unwrap();
        assert!(ef.input_schema["properties"].get("retry_hold").is_some());
        let rd = tools.iter().find(|t| t.name == "rooms.delete").unwrap();
        assert!(rd.input_schema["properties"].get("room").is_some());
        assert!(rd.input_schema["properties"].get("map_key").is_some());
        assert_eq!(rd.input_schema["required"], json!(["room"]));
        let pd = tools.iter().find(|t| t.name == "project.delete").unwrap();
        assert!(pd.input_schema["properties"].get("map_key").is_some());
        assert_eq!(pd.input_schema["required"], json!([]));
        let rso = tools.iter().find(|t| t.name == "render.set_order").unwrap();
        assert_eq!(rso.title, "设置渲染顺序");
        assert!(rso.input_schema["properties"].get("clip_ids").is_some());
        assert!(rso.input_schema["properties"].get("map_key").is_some());
        assert_eq!(rso.input_schema["required"], json!(["clip_ids"]));
        let rr = tools.iter().find(|t| t.name == "render.reset").unwrap();
        assert_eq!(rr.title, "重置渲染顺序");
        assert_eq!(rr.input_schema["required"], json!([]));
        let rc = tools.iter().find(|t| t.name == "session.recover").unwrap();
        assert_eq!(rc.title, "恢复中断录像");
        assert_eq!(rc.input_schema["type"], "object");
        assert_eq!(rc.input_schema["properties"], json!({}));
        let sg = tools.iter().find(|t| t.name == "settings.get").unwrap();
        assert_eq!(sg.input_schema["required"], json!([]));
        let ss = tools.iter().find(|t| t.name == "settings.set").unwrap();
        assert!(ss.input_schema["properties"].get("out_root").is_some());
        assert!(ss.input_schema["properties"].get("ledger_root").is_some());
        assert_eq!(ss.input_schema["required"], json!([]));
        let sm = tools.iter().find(|t| t.name == "session.merge").unwrap();
        assert_eq!(sm.title, "合并补录场次");
        assert_eq!(sm.input_schema["required"], json!(["id"]));
        let su = tools.iter().find(|t| t.name == "session.unmerge").unwrap();
        assert_eq!(su.title, "撤销合并场次");
        assert_eq!(su.input_schema["required"], json!(["id"]));
    }
}
