use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::state::{PluginState, Shared};
use crate::util::{file_mtime_ms, safe_segment};

/// `GET /api/plugins` 的清单项。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PluginEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub entry: String,
    pub description: String,
    /// plugin.json / entry 文件的最新修改时间（Unix 毫秒），前端用作 `?v=` 缓存戳
    pub mtime: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl PluginEntry {
    pub fn state(&self) -> PluginState {
        PluginState {
            id: self.id.clone(),
            name: self.name.clone(),
            version: self.version.clone(),
            enabled: true,
            error: self.error.clone(),
        }
    }
}

/// 扫描 `<plugins_root>/<id>/plugin.json`。
pub fn scan_plugins(root: &Path) -> Vec<PluginEntry> {
    let mut out: Vec<PluginEntry> = Vec::new();
    let mut seen: HashMap<String, ()> = HashMap::new();
    let rd = match fs::read_dir(root) {
        Ok(r) => r,
        Err(_) => return out,
    };
    let mut dirs: Vec<(String, std::path::PathBuf)> = Vec::new();
    for ent in rd.flatten() {
        let p = ent.path();
        if !p.is_dir() {
            continue;
        }
        let name = ent.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        dirs.push((name, p));
    }
    dirs.sort_by(|a, b| a.0.cmp(&b.0));

    for (dir_name, dir) in dirs {
        let manifest = dir.join("plugin.json");
        let mtime_manifest = file_mtime_ms(&manifest);
        let text = match fs::read_to_string(&manifest) {
            Ok(t) => t,
            Err(e) => {
                out.push(PluginEntry {
                    id: dir_name.clone(),
                    name: dir_name.clone(),
                    version: String::new(),
                    entry: "index.js".to_string(),
                    description: String::new(),
                    mtime: file_mtime_ms(&dir),
                    error: Some(format!("无法读取 plugin.json: {e}")),
                });
                continue;
            }
        };
        let v: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => {
                out.push(PluginEntry {
                    id: dir_name.clone(),
                    name: dir_name.clone(),
                    version: String::new(),
                    entry: "index.js".to_string(),
                    description: String::new(),
                    mtime: mtime_manifest,
                    error: Some(format!("plugin.json 非法: {e}")),
                });
                continue;
            }
        };
        let sget = |k: &str| v.get(k).and_then(|x| x.as_str()).map(|s| s.trim().to_string());
        let id = sget("id").filter(|s| !s.is_empty()).unwrap_or_else(|| dir_name.clone());
        let name = sget("name").filter(|s| !s.is_empty()).unwrap_or_else(|| id.clone());
        let version = sget("version").unwrap_or_default();
        let entry = sget("entry").filter(|s| !s.is_empty()).unwrap_or_else(|| "index.js".to_string());
        let description = sget("description").unwrap_or_default();
        let entry_path = dir.join(&entry);
        let mtime = mtime_manifest.max(file_mtime_ms(&entry_path));
        let mut error: Option<String> = None;
        if id != dir_name {
            error = Some(format!("manifest id ({id}) 与目录名 ({dir_name}) 不一致"));
        } else if !safe_segment(&id) {
            error = Some("插件 id 非法".to_string());
        } else if !entry_path.is_file() {
            error = Some(format!("入口文件不存在: {entry}"));
        }
        if seen.contains_key(&id) {
            // 重复 id：忽略后出现者
            continue;
        }
        seen.insert(id.clone(), ());
        out.push(PluginEntry { id, name, version, entry, description, mtime, error });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

pub async fn refresh_plugins(shared: &Arc<Shared>) -> Vec<PluginEntry> {
    let entries = scan_plugins(&shared.cfg.plugins_root);
    let states: Vec<PluginState> = entries.iter().map(|e| e.state()).collect();
    shared.with_state(|s| s.plugins = states).await;
    entries
}

/// 广播 `{"type":"plugins_changed","id":...}`
pub fn broadcast_plugins_changed(shared: &Arc<Shared>, id: &str) {
    let msg = json!({"type": "plugins_changed", "id": id}).to_string();
    shared.broadcast_raw(msg);
}

pub async fn reload_plugin(shared: &Arc<Shared>, args: &Value) -> Result<Value, String> {
    let id = args
        .get("id")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| "缺少参数: id".to_string())?;
    let entries = refresh_plugins(shared).await;
    let entry = entries
        .iter()
        .find(|e| e.id == id)
        .cloned()
        .ok_or_else(|| format!("插件不存在: {id}"))?;
    broadcast_plugins_changed(shared, &id);
    shared.touch();
    Ok(json!({"id": id, "plugin": entry}))
}

fn fingerprint(entries: &[PluginEntry]) -> Vec<(String, u64, Option<String>)> {
    let mut fp: Vec<(String, u64, Option<String>)> =
        entries.iter().map(|e| (e.id.clone(), e.mtime, e.error.clone())).collect();
    fp.sort();
    fp
}

/// 每 2 秒扫描插件目录，有变化则更新 state.plugins 并广播 plugins_changed。
pub async fn run_plugin_watcher(shared: Arc<Shared>) {
    let mut last = fingerprint(&scan_plugins(&shared.cfg.plugins_root));
    loop {
        tokio::time::sleep(Duration::from_millis(2000)).await;
        let entries = scan_plugins(&shared.cfg.plugins_root);
        let fp = fingerprint(&entries);
        if fp == last {
            continue;
        }
        let old: HashMap<String, (u64, Option<String>)> =
            last.iter().map(|(id, mt, er)| (id.clone(), (*mt, er.clone()))).collect();
        let new: HashMap<String, (u64, Option<String>)> =
            fp.iter().map(|(id, mt, er)| (id.clone(), (*mt, er.clone()))).collect();
        let mut changed: Vec<String> = Vec::new();
        for (id, val) in &new {
            if old.get(id) != Some(val) {
                changed.push(id.clone());
            }
        }
        for id in old.keys() {
            if !new.contains_key(id) {
                changed.push(id.clone());
            }
        }
        last = fp;
        let states: Vec<PluginState> = entries.iter().map(|e| e.state()).collect();
        shared.with_state(|s| s.plugins = states).await;
        for id in changed {
            broadcast_plugins_changed(&shared, &id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_plugins_tolerates_bad_manifest() {
        let root = std::env::temp_dir().join(format!("cc_plugins_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let p1 = root.join("good");
        let p2 = root.join("bad");
        let p3 = root.join("missing-entry");
        fs::create_dir_all(&p1).unwrap();
        fs::create_dir_all(&p2).unwrap();
        fs::create_dir_all(&p3).unwrap();
        fs::write(
            p1.join("plugin.json"),
            r#"{"id":"good","name":"Good Plugin","version":"1.2.3","entry":"index.js","description":"hi"}"#,
        )
        .unwrap();
        fs::write(p1.join("index.js"), "export function activate(){}").unwrap();
        fs::write(p2.join("plugin.json"), "{not json").unwrap();
        fs::write(
            p3.join("plugin.json"),
            r#"{"id":"missing-entry","name":"M","version":"0.1","entry":"main.js"}"#,
        )
        .unwrap();

        let entries = scan_plugins(&root);
        assert_eq!(entries.len(), 3);
        let good = entries.iter().find(|e| e.id == "good").unwrap();
        assert_eq!(good.name, "Good Plugin");
        assert_eq!(good.version, "1.2.3");
        assert_eq!(good.entry, "index.js");
        assert!(good.error.is_none());
        assert!(good.mtime > 0);
        let bad = entries.iter().find(|e| e.id == "bad").unwrap();
        assert!(bad.error.as_ref().unwrap().contains("plugin.json"));
        let missing = entries.iter().find(|e| e.id == "missing-entry").unwrap();
        assert!(missing.error.as_ref().unwrap().contains("入口文件不存在"));
        let _ = fs::remove_dir_all(&root);
    }
}
