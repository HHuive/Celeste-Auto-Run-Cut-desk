use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{Local, TimeZone};

/// map_key(sid, mode): 把 sid 中不属于 [A-Za-z0-9._-] 的连续字符替换为 '-'，再拼 `__m<mode>`。
/// 与 Python 端 map_key 实现必须一致（见 docs/契约.md §0）。
pub fn map_key(sid: &str, mode: i64) -> String {
    let mut out = String::with_capacity(sid.len() + 8);
    let mut in_bad_run = false;
    for c in sid.chars() {
        let allowed = c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-';
        if allowed {
            out.push(c);
            in_bad_run = false;
        } else if !in_bad_run {
            out.push('-');
            in_bad_run = true;
        }
    }
    out.push_str(&format!("__m{}", mode));
    out
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 本地时间 ISO（毫秒 + 时区偏移），例：2026-12-16T21:30:00.123+08:00
pub fn ms_to_local_iso(ms: u64) -> String {
    match Local.timestamp_millis_opt(ms as i64).single() {
        Some(dt) => dt.format("%Y-%m-%dT%H:%M:%S%.3f%:z").to_string(),
        None => String::new(),
    }
}

/// session_id 用本地时间 `yyyyMMdd-HHmmss`
pub fn local_session_stamp(ms: u64) -> String {
    match Local.timestamp_millis_opt(ms as i64).single() {
        Some(dt) => dt.format("%Y%m%d-%H%M%S").to_string(),
        None => format!("{}", ms),
    }
}

/// 安全拼接相对路径：拒绝绝对路径、盘符、`..`、NUL。
pub fn safe_join(root: &Path, rel: &str) -> Option<PathBuf> {
    if rel.contains('\0') {
        return None;
    }
    let mut out = root.to_path_buf();
    let rel_path = Path::new(rel);
    for comp in rel_path.components() {
        match comp {
            Component::Normal(c) => out.push(c),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

/// 校验单段名称（插件 id 等）：不允许路径分隔符、`..`、盘符。
pub fn safe_segment(s: &str) -> bool {
    if s.is_empty() || s == "." || s == ".." {
        return false;
    }
    if s.contains('/') || s.contains('\\') || s.contains(':') || s.contains('\0') {
        return false;
    }
    true
}

/// 跨盘移动：先 rename，失败则 copy + remove。
pub fn move_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            std::fs::copy(src, dst)?;
            std::fs::remove_file(src)?;
            Ok(())
        }
    }
}

pub fn file_mtime_ms(p: &Path) -> u64 {
    std::fs::metadata(p)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 返回指定路径所在卷的可用字节数；非 Windows 或失败时返回 None。
#[cfg(windows)]
pub fn disk_free_bytes(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            lpDirectoryName: *const u16,
            lpFreeBytesAvailableToCaller: *mut u64,
            lpTotalNumberOfBytes: *mut u64,
            lpTotalNumberOfFreeBytes: *mut u64,
        ) -> i32;
    }
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free_avail: u64 = 0;
    let mut total: u64 = 0;
    let mut total_free: u64 = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_avail, &mut total, &mut total_free)
    };
    if ok != 0 {
        Some(free_avail)
    } else {
        None
    }
}

#[cfg(not(windows))]
pub fn disk_free_bytes(_path: &Path) -> Option<u64> {
    None
}

/// 原子写文件：先写同目录临时文件，再 rename 覆盖目标。
pub fn write_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let tmp = path.with_file_name(format!("{}.tmp-{}", fname, std::process::id()));
    std::fs::write(&tmp, bytes)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) if path.exists() => {
            let _ = std::fs::remove_file(path);
            match std::fs::rename(&tmp, path) {
                Ok(()) => Ok(()),
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp);
                    Err(e)
                }
            }
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// 解析 ffmpeg 输出中的 `Duration: HH:MM:SS.xx` 为毫秒。
pub fn parse_ffmpeg_duration_ms(text: &str) -> Option<u64> {
    let marker = "Duration:";
    let idx = text.find(marker)?;
    let rest = text[idx + marker.len()..].trim_start();
    let token: String = rest
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != ',')
        .collect();
    let mut parts = token.split(':');
    let h: u64 = parts.next()?.trim().parse().ok()?;
    let m: u64 = parts.next()?.trim().parse().ok()?;
    let s_str = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let s: f64 = s_str.trim().parse().ok()?;
    if !s.is_finite() || s < 0.0 {
        return None;
    }
    let secs = h.checked_mul(3600)?.checked_add(m.checked_mul(60)?)?;
    Some(
        secs.saturating_mul(1000)
            .saturating_add((s * 1000.0).round() as u64),
    )
}

/// 取字符串末尾若干字节（避免错误信息过长）
pub fn tail_chars(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= n {
        s.to_string()
    } else {
        chars[chars.len() - n..].iter().collect()
    }
}

pub fn mime_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("ico") => "image/x-icon",
        Some("wasm") => "application/wasm",
        Some("mp4") => "video/mp4",
        Some("mkv") => "video/x-matroska",
        Some("txt") | Some("md") => "text/plain; charset=utf-8",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_key_contract_example() {
        assert_eq!(
            map_key("StrawberryJam2021/1-Beginner/1-Beginner", 0),
            "StrawberryJam2021-1-Beginner-1-Beginner__m0"
        );
        assert_eq!(map_key("Celeste/1-ForsakenCity", 2), "Celeste-1-ForsakenCity__m2");
        assert_eq!(map_key("a  b//c", 1), "a-b-c__m1");
        assert_eq!(map_key("", 0), "__m0");
        assert_eq!(map_key("A_B.c-d", 0), "A_B.c-d__m0");
        // 合法字符 '-' 不算非法连续段
        assert_eq!(map_key("x/-y", 0), "x--y__m0");
    }

    #[test]
    fn safe_join_rejects_traversal() {
        let root = Path::new("C:/root/plugins/p1");
        assert!(safe_join(root, "index.js").is_some());
        assert!(safe_join(root, "sub/a.css").is_some());
        assert!(safe_join(root, "../p2/index.js").is_none());
        assert!(safe_join(root, "sub/../../x").is_none());
        assert!(safe_join(root, "C:/Windows/win.ini").is_none());
        assert!(safe_join(root, "/etc/passwd").is_none());
        assert!(safe_join(root, "a\\..\\..\\b").is_none());
    }

    #[test]
    fn safe_segment_basics() {
        assert!(safe_segment("builtin"));
        assert!(safe_segment("my-plugin.v2"));
        assert!(!safe_segment(".."));
        assert!(!safe_segment("a/b"));
        assert!(!safe_segment("C:"));
        assert!(!safe_segment(""));
    }

    #[test]
    fn iso_and_stamp_format() {
        let iso = ms_to_local_iso(1765887000123);
        // 形如 2025-12-16T20:10:00.123+08:00
        assert_eq!(iso.len(), 29, "iso={iso}");
        assert_eq!(&iso[4..5], "-");
        assert_eq!(&iso[10..11], "T");
        assert_eq!(&iso[19..20], ".");
        assert!(iso.chars().nth(23).map_or(false, |c| c == '+' || c == '-'), "iso={iso}");
        let stamp = local_session_stamp(1765887000123);
        assert_eq!(stamp.len(), 15, "stamp={stamp}");
        assert_eq!(&stamp[8..9], "-");
        assert!(stamp[..8].chars().all(|c| c.is_ascii_digit()));
        assert!(stamp[9..].chars().all(|c| c.is_ascii_digit()));
    }

    #[test]
    fn write_file_atomic_overwrites_existing() {
        let dir = std::env::temp_dir().join(format!("cc_util_atomic_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("sub").join("a.json");
        write_file_atomic(&p, b"first").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"first");
        write_file_atomic(&p, b"second-longer").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"second-longer");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_ffmpeg_duration_basic() {
        assert_eq!(
            parse_ffmpeg_duration_ms("  Duration: 00:14:23.45, start: 0.000000, bitrate: 100 kb/s"),
            Some(863_450)
        );
        assert_eq!(parse_ffmpeg_duration_ms("Duration: 01:02:03.00,"), Some(3_723_000));
        assert!(parse_ffmpeg_duration_ms("no duration here").is_none());
        assert!(parse_ffmpeg_duration_ms("Duration: N/A").is_none());
    }

    #[test]
    #[cfg(windows)]
    fn disk_free_bytes_temp_positive() {
        let free = disk_free_bytes(&std::env::temp_dir()).expect("disk free should be available");
        assert!(free > 0, "free={free}");
    }
}
