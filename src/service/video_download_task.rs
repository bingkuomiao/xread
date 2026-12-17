//! 视频转换下载任务表：支撑真实进度百分比与取消操作。
//!
//! 设计：
//! - 每个转换任务一个 task_id（UUID），状态存在内存表里；任务完成后结果文件保留一段时间供下载，
//!   之后由清理任务删除临时目录，避免磁盘泄漏。
//! - 后台 ffmpeg 进程把 `-progress pipe:1` 的进度逐行上报到任务表，前端轮询 progress 接口即可
//!   拿到真实百分比（out_time_us / 总时长）。总时长来自解析 m3u8 的 EXTINF 之和。
//! - 取消：置 cancelled 标志，后台任务在进度循环里检测到后 kill ffmpeg 子进程并清理。

use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock, RwLock},
    time::Instant,
};

/// 任务状态。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    /// 正在解析源/启动 ffmpeg
    Pending,
    /// 正在转换
    Running,
    /// 转换完成，可下载
    Done,
    /// 转换失败
    Failed,
    /// 用户取消
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct TaskEntry {
    pub status: TaskStatus,
    /// 任务归属用户命名空间，用于隔离，防止他人凭 taskId 下载
    pub owner: String,
    /// 0-100 的真实进度
    pub percent: u8,
    pub error: String,
    /// 结果文件名（已清洗，含 .mp4）
    pub file_name: String,
    /// 结果文件路径（仅 Done 有）
    pub out_path: Option<std::path::PathBuf>,
    /// 临时工作目录（用于清理）
    pub work_dir: Option<std::path::PathBuf>,
    /// 取消标志：后台任务据此判定是否已取消（先置标志再发通知，避免竞态丢失）
    pub cancel_flag: Arc<std::sync::atomic::AtomicBool>,
    /// 取消信号：后台任务用 select! 监听，收到后立即 kill ffmpeg，无需轮询等待进度行
    pub cancel_notify: Arc<tokio::sync::Notify>,
    /// 创建时间，用于 TTL 清理
    pub created_at: Instant,
    /// 上次状态更新时间，用于超时判定
    pub updated_at: Instant,
}

impl TaskEntry {
    fn new(file_name: String, owner: String) -> Self {
        let now = Instant::now();
        Self {
            status: TaskStatus::Pending,
            owner,
            percent: 0,
            error: String::new(),
            file_name,
            out_path: None,
            work_dir: None,
            cancel_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            cancel_notify: Arc::new(tokio::sync::Notify::new()),
            created_at: now,
            updated_at: now,
        }
    }
}

/// 任务表（全局单例）。
#[derive(Debug, Default)]
pub struct TaskTable {
    tasks: RwLock<HashMap<String, TaskEntry>>,
}

static TABLE: OnceLock<Arc<TaskTable>> = OnceLock::new();

pub fn task_table() -> Arc<TaskTable> {
    TABLE.get_or_init(|| Arc::new(TaskTable::default())).clone()
}

impl TaskTable {
    /// 新建任务，返回 task_id。
    pub fn create(&self, file_name: String, owner: String) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.tasks
            .write()
            .unwrap()
            .insert(id.clone(), TaskEntry::new(file_name, owner));
        id
    }

    pub fn get(&self, id: &str) -> Option<TaskEntry> {
        self.tasks.read().unwrap().get(id).cloned()
    }

    /// 取任务并校验归属，防止跨用户凭 taskId 下载/取消。
    pub fn get_owned(&self, id: &str, owner: &str) -> Option<TaskEntry> {
        self.get(id).filter(|e| e.owner == owner)
    }

    fn update<F: FnOnce(&mut TaskEntry)>(&self, id: &str, f: F) {
        if let Some(entry) = self.tasks.write().unwrap().get_mut(id) {
            entry.updated_at = Instant::now();
            f(entry);
        }
    }

    pub fn set_status(&self, id: &str, status: TaskStatus) {
        self.update(id, |e| e.status = status);
    }

    pub fn set_work_dir(&self, id: &str, dir: std::path::PathBuf) {
        self.update(id, |e| e.work_dir = Some(dir));
    }

    pub fn set_progress(&self, id: &str, percent: u8) {
        self.update(id, |e| {
            // 进度单调递增，避免 ffmpeg 输出抖动导致回退
            if percent > e.percent {
                e.percent = percent.min(99); // 100 仅在 Done 时置
            }
            e.status = TaskStatus::Running;
        });
    }

    pub fn finish(&self, id: &str, out_path: std::path::PathBuf) {
        self.update(id, |e| {
            e.status = TaskStatus::Done;
            e.percent = 100;
            e.out_path = Some(out_path);
        });
    }

    pub fn fail(&self, id: &str, error: String) {
        self.update(id, |e| {
            e.status = TaskStatus::Failed;
            e.error = error;
        });
    }

    pub fn cancel(&self, id: &str) -> bool {
        let flag = {
            let tasks = self.tasks.read().unwrap();
            match tasks.get(id) {
                Some(e) => {
                    if matches!(e.status, TaskStatus::Done | TaskStatus::Failed | TaskStatus::Cancelled) {
                        return false;
                    }
                    e.cancel_flag.clone()
                }
                None => return false,
            }
        };
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        self.update(id, |e| e.status = TaskStatus::Cancelled);
        true
    }

    pub fn cancel_flag(&self, id: &str) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        self.tasks.read().unwrap().get(id).map(|e| e.cancel_flag.clone())
    }

    /// 取消句柄：拿到取消标志与通知，供取消接口置位 + 唤醒后台任务。
    pub fn cancel_handles(
        &self,
        id: &str,
    ) -> Option<(
        Arc<std::sync::atomic::AtomicBool>,
        Arc<tokio::sync::Notify>,
    )> {
        self.tasks
            .read()
            .unwrap()
            .get(id)
            .map(|e| (e.cancel_flag.clone(), e.cancel_notify.clone()))
    }

    /// 清理超时/过期任务的结果文件与临时目录。
    /// - **已完成**：保留 1 小时。转码本身只要一两分钟，用户往往还要看完这一集才来点保存，
    ///   太久以前是 10 分钟就删，导致「明明转好了，再点下载又从头转一遍」。
    /// - 失败/取消：保留 10 分钟（仅用于回看错误信息）。
    /// - 一直卡在 Pending/Running 超过 10 分钟：强制删除（异常兜底）。
    pub fn cleanup_expired(&self) {
        let now = Instant::now();
        let mut to_remove: Vec<String> = Vec::new();
        let mut dirs_to_delete: Vec<std::path::PathBuf> = Vec::new();
        {
            let tasks = self.tasks.read().unwrap();
            for (id, e) in tasks.iter() {
                let ttl = match e.status {
                    TaskStatus::Done => std::time::Duration::from_secs(3600),
                    TaskStatus::Failed | TaskStatus::Cancelled => {
                        std::time::Duration::from_secs(600)
                    }
                    _ => std::time::Duration::from_secs(600),
                };
                let ttl_from = match e.status {
                    TaskStatus::Done | TaskStatus::Failed | TaskStatus::Cancelled => e.updated_at,
                    _ => e.created_at,
                };
                let expired = now.duration_since(ttl_from) > ttl;
                if expired {
                    if let Some(dir) = &e.work_dir {
                        dirs_to_delete.push(dir.clone());
                    }
                    to_remove.push(id.clone());
                }
            }
        }
        if !to_remove.is_empty() {
            let mut tasks = self.tasks.write().unwrap();
            for id in &to_remove {
                tasks.remove(id);
            }
        }
        for dir in dirs_to_delete {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// 从 m3u8 文本解析总时长（秒）：累加所有 #EXTINF 的数值。
/// 兼容 master playlist：若含 #EXT-X-STREAM-INF，调用方应先用 resolve_media_playlist 取子列表。
pub fn parse_m3u8_duration(text: &str) -> f64 {
    let mut total = 0.0;
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            // 形如 "2.400000," 或 "2.4,标题"
            let num = rest.split(',').next().unwrap_or("").trim();
            if let Ok(v) = num.parse::<f64>() {
                if v > 0.0 && v.is_finite() {
                    total += v;
                }
            }
        }
    }
    total
}

/// 解析 `#EXT-X-STREAM-INF` 后的属性列表（逗号分隔的 `KEY=VALUE`，值可带引号且引号内可含逗号）。
fn parse_stream_inf_attrs(rest: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut parts: Vec<String> = Vec::new();
    for ch in rest.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                cur.push(ch);
            }
            ',' if !in_quotes => {
                parts.push(std::mem::take(&mut cur));
            }
            _ => cur.push(ch),
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur);
    }
    for part in parts {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_uppercase();
        let val = v.trim().trim_matches('"').to_string();
        if !key.is_empty() && !val.is_empty() {
            out.push((key, val));
        }
    }
    out
}

struct VariantCandidate {
    url: String,
    /// 排序键：(是否带分辨率, 高度, 宽度, 码率)
    key: (u8, u64, u64, u64),
}

/// 从 master playlist 中选出**最高清晰度**的子 playlist 绝对 URL。
///
/// 规则：
/// 1. 解析所有 `#EXT-X-STREAM-INF` 的 `RESOLUTION=WxH` 与 `BANDWIDTH`（缺失时用
///    `AVERAGE-BANDWIDTH` 兜底）；
/// 2. 带 `RESOLUTION` 的优先，按 高度 → 宽度 → 码率 排序；
/// 3. 都没有 `RESOLUTION` 时按码率选最大；
/// 4. 属性完全缺失时退化为取第一个条目（保持旧行为）。
pub fn select_variant_url(master: &str, base: &url::Url) -> Option<String> {
    let mut candidates: Vec<VariantCandidate> = Vec::new();
    let mut lines = master.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("#EXT-X-STREAM-INF") else {
            continue;
        };
        let rest = rest.trim_start_matches(':').trim();
        let attrs = parse_stream_inf_attrs(rest);
        let attrs = attrs
            .into_iter()
            .map(|(k, v)| (k.trim_start_matches(':').to_string(), v))
            .collect::<Vec<_>>();
        let bandwidth = attrs
            .iter()
            .find(|(k, _)| k == "BANDWIDTH")
            .or_else(|| attrs.iter().find(|(k, _)| k == "AVERAGE-BANDWIDTH"))
            .and_then(|(_, v)| v.parse::<u64>().ok())
            .unwrap_or(0);
        let (mut width, mut height) = (0u64, 0u64);
        if let Some((_, res)) = attrs.iter().find(|(k, _)| k == "RESOLUTION") {
            if let Some((w, h)) = res.to_ascii_lowercase().split_once('x') {
                width = w.trim().parse::<u64>().unwrap_or(0);
                height = h.trim().parse::<u64>().unwrap_or(0);
            }
        }
        // 下一条非注释、非空行是子 playlist 地址
        let Some(uri) = lines
            .by_ref()
            .map(|l| l.trim())
            .find(|l| !l.is_empty() && !l.starts_with('#'))
        else {
            break;
        };
        let Ok(url) = base.join(uri) else {
            continue;
        };
        let has_res = if height > 0 || width > 0 { 1u8 } else { 0u8 };
        candidates.push(VariantCandidate {
            url: url.to_string(),
            key: (has_res, height, width, bandwidth),
        });
    }
    if candidates.is_empty() {
        return None;
    }
    // 全部无分辨率、无码率信息时稳定取第一个；否则取 key 最大的
    let all_empty = candidates.iter().all(|c| c.key == (0, 0, 0, 0));
    if all_empty {
        return candidates.into_iter().next().map(|c| c.url);
    }
    candidates
        .into_iter()
        .max_by_key(|c| c.key)
        .map(|c| c.url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_duration_sums_extinf() {
        let m3u8 = "#EXTM3U\n#EXTINF:2.4,\na.ts\n#EXTINF:1.92,\nb.ts\n#EXTINF:1.92,\nc.ts\n#EXT-X-ENDLIST\n";
        let d = parse_m3u8_duration(m3u8);
        assert!((d - 6.24).abs() < 0.001, "{}", d);
    }

    #[test]
    fn parse_duration_ignores_invalid() {
        let m3u8 = "#EXTM3U\n#EXTINF:abc,\na.ts\n#EXTINF:3,title\nb.ts\n";
        assert!((parse_m3u8_duration(m3u8) - 3.0).abs() < 0.001);
    }

    #[test]
    fn select_variant_resolves_relative() {
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1000\n720p/index.m3u8\n";
        let base = url::Url::parse("https://example.com/v/master.m3u8").unwrap();
        assert_eq!(
            select_variant_url(master, &base).as_deref(),
            Some("https://example.com/v/720p/index.m3u8")
        );
    }

    #[test]
    fn select_variant_picks_highest_resolution_regardless_of_order() {
        let master = "#EXTM3U\n\
            #EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,CODECS=\"avc1.4d401e,mp4a.40.2\"\n\
            low/index.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=2800000,RESOLUTION=1280x720,CODECS=\"avc1.4d401f,mp4a.40.2\"\n\
            mid/index.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=5200000,RESOLUTION=1920x1080,CODECS=\"avc1.640028,mp4a.40.2\"\n\
            high/index.m3u8\n";
        let base = url::Url::parse("https://example.com/v/master.m3u8").unwrap();
        assert_eq!(
            select_variant_url(master, &base).as_deref(),
            Some("https://example.com/v/high/index.m3u8")
        );
    }

    #[test]
    fn select_variant_prefers_resolution_then_bandwidth() {
        // 无 RESOLUTION：按码率选最大
        let no_res = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=500000\na.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=3000000\nb.m3u8\n";
        let base = url::Url::parse("https://example.com/v/master.m3u8").unwrap();
        assert_eq!(
            select_variant_url(no_res, &base).as_deref(),
            Some("https://example.com/v/b.m3u8")
        );
        // 带分辨率优先于无分辨率的高码率条目
        let mixed = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=9000\na.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=1000,RESOLUTION=1280x720\nb.m3u8\n";
        assert_eq!(
            select_variant_url(mixed, &base).as_deref(),
            Some("https://example.com/v/b.m3u8")
        );
        // 属性全缺：退化为第一个
        let plain = "#EXTM3U\n#EXT-X-STREAM-INF:PROGRAM-ID=1\nfirst.m3u8\n#EXT-X-STREAM-INF:PROGRAM-ID=1\nsecond.m3u8\n";
        assert_eq!(
            select_variant_url(plain, &base).as_deref(),
            Some("https://example.com/v/first.m3u8")
        );
    }

    #[test]
    fn task_lifecycle() {
        let t = TaskTable::default();
        let id = t.create("书_第1集.mp4".to_string(), "user-a".to_string());
        assert_eq!(t.get(&id).unwrap().status, TaskStatus::Pending);
        // 跨用户隔离
        assert!(t.get_owned(&id, "user-b").is_none());
        assert!(t.get_owned(&id, "user-a").is_some());
        t.set_progress(&id, 50);
        assert_eq!(t.get(&id).unwrap().percent, 50);
        t.set_progress(&id, 30); // 回退应被忽略
        assert_eq!(t.get(&id).unwrap().percent, 50);
        t.finish(&id, std::path::PathBuf::from("/tmp/x.mp4"));
        let e = t.get(&id).unwrap();
        assert_eq!(e.status, TaskStatus::Done);
        assert_eq!(e.percent, 100);
        assert!(e.out_path.is_some());
        assert!(!t.cancel(&id)); // 完成后不能再取消
    }
}
