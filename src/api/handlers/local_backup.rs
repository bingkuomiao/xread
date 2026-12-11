//! 本地目录备份：把备份 JSON 写到本地目录（可选配置 + 飞牛授权校验）。
//!
//! 与 WebDAV 备份并存：WebDAV 走「服务器自带 WebDAV 服务」，本方式走后端进程
//! 对本地文件系统的直接读写。备份目录（BACKUP_DIR）是**可选**的：
//! - 填写了且该目录位于飞牛「可访问文件夹」授权列表内 → 用它作为备份根；
//! - 留空、未授权、或非飞牛环境无授权列表时填了 → 回退到 storage/local-backups。
//! 用户需在应用设置中把填写目录授权为「读写」才有写入权限（权限由宿主授予，写入失败会报错）。
//! 根目录按用户命名空间隔离，所有外部传入路径均经段级校验，禁止 .. / 绝对路径 / 反斜杠穿越。

use crate::api::auth::AuthContext;
use crate::api::AppState;
use crate::app::config::AppConfig;
use crate::error::error::{ApiResponse, AppError};
use crate::service::book_service::CoverImageBackup;
use crate::util::hash::md5_hex;
use crate::util::time::now_ts;
use axum::{
    extract::{Multipart, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Component, Path, PathBuf};
use tokio::fs;

#[derive(Debug, Deserialize)]
pub struct LocalBackupPathRequest {
    pub path: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct LocalBackupDeleteListRequest {
    pub path: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
pub struct LocalBackupCreateFolderRequest {
    pub parent: Option<String>,
    pub name: Option<String>,
}

/// 计算本地备份根目录（可选 + 授权校验）：
/// - 未填写 BACKUP_DIR → 回退到 storage_dir/local-backups（默认，始终可写）；
/// - 填写了 BACKUP_DIR → 仅当该路径落在飞牛「可访问文件夹」授权列表
///   （TRIM_DATA_ACCESSIBLE_PATHS）内时才作为备份根；未授权则回退默认目录，
///   避免写入一个无权限的目录导致定时备份失败。
/// - 非飞牛环境（WSL2 / 直接运行）没有授权列表：填写即视为可用（保留自定义能力）。
fn backup_root(config: &AppConfig) -> PathBuf {
    backup_root_with(config, &crate::app::config::accessible_backup_paths())
}

fn backup_root_with(config: &AppConfig, granted: &[PathBuf]) -> PathBuf {
    let default_root = PathBuf::from(&config.storage_dir).join("local-backups");
    let raw = config.backup_dir.trim();
    if raw.is_empty() {
        return default_root;
    }
    let candidate = {
        let p = PathBuf::from(raw);
        if p.is_absolute() { p } else { PathBuf::from(&config.storage_dir).join(p) }
    };
    // 没有授权列表（非飞牛环境）：信任用户填写的路径。
    if granted.is_empty() {
        return candidate;
    }
    // 飞牛环境：候选路径必须等于某个授权路径或位于其下，才使用它。
    if granted.iter().any(|g| candidate.starts_with(g)) {
        candidate
    } else {
        default_root
    }
}

/// 用户名 → 安全的目录名（仅保留字母数字与 _ -，否则回退 default）。
fn safe_ns(ns: &str) -> String {
    let cleaned: String = ns
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if cleaned.is_empty() {
        "default".to_string()
    } else {
        cleaned
    }
}

/// 解析备份归属的命名空间，并做权限校验。
///
/// 本地目录备份与 WebDAV 备份一样都落在服务器磁盘上，因此权限模型保持一致：
/// 安全模式要求登录且账号开启「服务器备份」权限（与 webdav handler 同一校验函数）；
/// 非安全模式没有账号体系，保持原有的匿名可用行为。
async fn resolve_backup_ns(state: &AppState, auth: &AuthContext) -> Result<String, AppError> {
    if state.config.secure {
        return state.user_service.require_webdav_user(auth.access_token()).await;
    }
    state
        .user_service
        .resolve_write_user_ns(auth.access_token(), auth.secure_key(), auth.user_ns())
        .await
}

async fn local_backup_home(state: &AppState, auth: &AuthContext) -> Result<PathBuf, AppError> {
    let ns = resolve_backup_ns(state, auth).await?;
    let home = backup_root(&state.config).join(safe_ns(&ns));
    fs::create_dir_all(&home)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    Ok(home)
}

/// 把外部相对路径拆成纯段列表：拒绝绝对路径、..、反斜杠、盘符等。
fn normalize_rel_path(path: &str) -> Result<Vec<String>, AppError> {
    if path.contains('\\') {
        return Err(AppError::BadRequest("非法路径".to_string()));
    }
    let mut parts = Vec::new();
    for p in path.split('/') {
        if p.is_empty() || p == "." {
            continue;
        }
        if p == ".." {
            return Err(AppError::BadRequest("非法路径".to_string()));
        }
        // 拒绝含盘符冒号的段（Windows 语义），如 C:
        if p.contains(':') {
            return Err(AppError::BadRequest("非法路径".to_string()));
        }
        parts.push(p.to_string());
    }
    Ok(parts)
}

fn join_parts(home: &Path, parts: &[String]) -> PathBuf {
    let mut p = home.to_path_buf();
    for part in parts {
        p = p.join(part);
    }
    p
}

/// 最终防线：确认目标路径（canonical 后）确实位于 home（canonical 后）之内，
/// 防止符号链接把读/写/删导向备份根目录之外。要求路径已存在。
fn ensure_within_existing(home: &Path, target: &Path) -> Result<(), AppError> {
    let home_c = home.canonicalize().map_err(|e| AppError::Internal(e.into()))?;
    let target_c = target.canonicalize().map_err(|e| AppError::Internal(e.into()))?;
    if !target_c.starts_with(&home_c) {
        return Err(AppError::BadRequest("非法路径".to_string()));
    }
    Ok(())
}

/// 写文件前的边界检查：目标父目录可能尚不存在，先创建再 canonicalize 校验。
async fn ensure_within_for_write(home: &Path, parent: &Path) -> Result<(), AppError> {
    fs::create_dir_all(parent)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    let home_c = home.canonicalize().map_err(|e| AppError::Internal(e.into()))?;
    let parent_c = parent.canonicalize().map_err(|e| AppError::Internal(e.into()))?;
    if !parent_c.starts_with(&home_c) {
        return Err(AppError::BadRequest("非法路径".to_string()));
    }
    Ok(())
}

fn build_relative_path(parts: &[String], name: &str) -> String {
    if parts.is_empty() {
        format!("/{}", name)
    } else {
        format!("/{}/{}", parts.join("/"), name)
    }
}

fn file_entry_json(name: &str, meta: &std::fs::Metadata, child_path: &str) -> Value {
    serde_json::json!({
        "name": name,
        "size": meta.len(),
        "path": child_path,
        "lastModified": meta.modified().ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(now_ts()),
        "isDirectory": meta.is_dir(),
    })
}

pub async fn get_local_backup_file_list(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(req): Query<LocalBackupPathRequest>,
) -> Result<Json<ApiResponse<Value>>, AppError> {
    let home = local_backup_home(&state, &auth).await?;
    let path = req.path.unwrap_or_else(|| "/".to_string());
    let parts = normalize_rel_path(&path)?;
    let full = join_parts(&home, &parts);
    if !full.exists() {
        return Ok(Json(ApiResponse::err("路径不存在")));
    }
    if !full.is_dir() {
        return Ok(Json(ApiResponse::err("路径不是目录")));
    }
    ensure_within_existing(&home, &full)?;
    let mut list = Vec::new();
    let mut dir = fs::read_dir(&full)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    while let Some(entry) = dir
        .next_entry()
        .await
        .map_err(|e| AppError::Internal(e.into()))?
    {
        let meta = entry
            .metadata()
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let child_path = build_relative_path(&parts, &name);
        list.push(file_entry_json(&name, &meta, &child_path));
    }
    Ok(Json(ApiResponse::ok(Value::from(list))))
}

pub async fn get_local_backup_file(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(req): Query<LocalBackupPathRequest>,
) -> Result<Response, AppError> {
    let home = local_backup_home(&state, &auth).await?;
    let path = req.path.unwrap_or_default();
    if path.is_empty() {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    let parts = normalize_rel_path(&path)?;
    let full = join_parts(&home, &parts);
    if !full.exists() || full.is_dir() {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    if ensure_within_existing(&home, &full).is_err() {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    let bytes = fs::read(&full)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    Ok(Response::new(axum::body::Body::from(bytes)))
}

pub async fn upload_file_to_local_backup(
    State(state): State<AppState>,
    auth: AuthContext,
    mut multipart: Multipart,
) -> Result<Json<ApiResponse<Value>>, AppError> {
    let home = local_backup_home(&state, &auth).await?;
    let mut file_list = Vec::new();
    let mut path = "/".to_string();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(e.to_string()))?
    {
        let name = field.name().unwrap_or_default().to_string();
        if name == "path" {
            let val = field.text().await.unwrap_or_default();
            if !val.is_empty() {
                path = val;
            }
            continue;
        }
        let filename = field
            .file_name()
            .map(|s| s.to_string())
            .unwrap_or_else(|| "file".to_string());
        // 文件名也做段级校验，禁止分隔符 / 空白名
        let file_parts = normalize_rel_path(&filename)?;
        if file_parts.len() != 1 {
            return Err(AppError::BadRequest("非法文件名".to_string()));
        }
        let data = field
            .bytes()
            .await
            .map_err(|e| AppError::BadRequest(e.to_string()))?;
        let rel = normalize_rel_path(&path)?;
        let dir = join_parts(&home, &rel);
        ensure_within_for_write(&home, &dir).await?;
        let target = dir.join(&file_parts[0]);
        // 先写临时文件再原子替换：上传中途断开（超时/关页面）不会留下半截 JSON
        // 覆盖掉同名旧备份，也避免恢复时读到写了一半的文件。
        let tmp = dir.join(format!(
            ".{}.uploading-{}-{}",
            file_parts[0],
            std::process::id(),
            now_ts()
        ));
        if let Err(e) = fs::write(&tmp, &data).await {
            let _ = fs::remove_file(&tmp).await;
            return Err(AppError::Internal(e.into()));
        }
        if let Err(e) = fs::rename(&tmp, &target).await {
            let _ = fs::remove_file(&tmp).await;
            return Err(AppError::Internal(e.into()));
        }
        let meta = fs::metadata(&target)
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
        file_list.push(file_entry_json(
            &file_parts[0],
            &meta,
            &build_relative_path(&rel, &file_parts[0]),
        ));
    }
    Ok(Json(ApiResponse::ok(Value::from(file_list))))
}

pub async fn delete_local_backup_file(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(req): Json<LocalBackupPathRequest>,
) -> Result<Json<ApiResponse<Value>>, AppError> {
    let home = local_backup_home(&state, &auth).await?;
    let path = req.path.unwrap_or_default();
    if path.is_empty() {
        return Ok(Json(ApiResponse::err("参数错误")));
    }
    let rel = normalize_rel_path(&path)?;
    // 禁止删除备份根目录本身（"/" 会解析为空段列表）。
    if rel.is_empty() {
        return Ok(Json(ApiResponse::err("参数错误")));
    }
    let target = join_parts(&home, &rel);
    if !target.exists() {
        return Ok(Json(ApiResponse::err("路径不存在")));
    }
    ensure_within_existing(&home, &target)?;
    if target.is_dir() {
        fs::remove_dir_all(&target)
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
    } else {
        fs::remove_file(&target)
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
    }
    Ok(Json(ApiResponse::ok(Value::String(String::new()))))
}

pub async fn delete_local_backup_file_list(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(req): Json<LocalBackupDeleteListRequest>,
) -> Result<Json<ApiResponse<Value>>, AppError> {
    let home = local_backup_home(&state, &auth).await?;
    let paths = req.path.unwrap_or_default();
    for p in paths {
        if p.is_empty() {
            continue;
        }
        let rel = match normalize_rel_path(&p) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if rel.is_empty() {
            continue;
        }
        let target = join_parts(&home, &rel);
        if target.exists() && ensure_within_existing(&home, &target).is_ok() {
            if target.is_dir() {
                let _ = fs::remove_dir_all(&target).await;
            } else {
                let _ = fs::remove_file(&target).await;
            }
        }
    }
    Ok(Json(ApiResponse::ok(Value::String(String::new()))))
}

pub async fn create_local_backup_folder(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(req): Json<LocalBackupCreateFolderRequest>,
) -> Result<Json<ApiResponse<Value>>, AppError> {
    let home = local_backup_home(&state, &auth).await?;
    let parent = req.parent.unwrap_or_else(|| "/".to_string());
    let name = req.name.unwrap_or_default();
    let name_parts = normalize_rel_path(&name)?;
    if name_parts.len() != 1 {
        return Ok(Json(ApiResponse::err("文件夹名称不合法")));
    }
    let parent_parts = normalize_rel_path(&parent)?;
    let dir = join_parts(&home, &parent_parts);
    ensure_within_for_write(&home, &dir).await?;
    let target = dir.join(&name_parts[0]);
    if target.exists() {
        return Ok(Json(ApiResponse::err("文件夹已存在")));
    }
    fs::create_dir(&target)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    Ok(Json(ApiResponse::ok(Value::String(String::new()))))
}

/// 返回当前用户本地备份根目录（绝对路径字符串），供前端展示提示。
pub async fn get_local_backup_root(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, AppError> {
    let home = local_backup_home(&state, &auth).await?;
    let root = backup_root(&state.config);
    let default_root = PathBuf::from(&state.config.storage_dir).join("local-backups");
    Ok(Json(ApiResponse::ok(serde_json::json!({
        "home": home.to_string_lossy().to_string(),
        "root": root.to_string_lossy().to_string(),
        // 是否使用了自定义授权目录（而非默认目录），供前端提示当前实际备份位置。
        "configured": root != default_root,
    }))))
}


// ─────────────────────────────────────────────────────────────────────────────
// 本地书专用备份目录：把本地书原文件与封面作为「真实文件」直接落盘到本地备份目录，
// 不再 base64 塞进备份 JSON。这样彻底绕开 95MB 上传上限 / 70MB 正文预算 / 48MB
// 单文件截断，用户也能直接在 NAS 里看到、拷贝自己的书；恢复时按 bookUrl 把文件
// 原样写回 storage/data/<ns>/local_books/<hash>。所有 JSON 备份共用这一份仓库。
// ─────────────────────────────────────────────────────────────────────────────

/// 默认专用目录（相对各用户备份 home）。
const LOCAL_BOOKS_BACKUP_DIR: &str = "local-books";
const LOCAL_BOOKS_MANIFEST: &str = "manifest.json";
const LOCAL_BOOKS_SUBDIR_BOOKS: &str = "books";
const LOCAL_BOOKS_SUBDIR_COVERS: &str = "covers";
/// 单文件 1GB：fs::copy 流式复制不进内存，本地书再大也尽量完整备份。
const MAX_ASSET_FILE_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_ASSET_FILES: usize = 50_000;
const MAX_ASSET_BOOKS: usize = 5_000;
const MAX_ASSET_COVERS: usize = 5_000;
/// 封面单文件上限与 import_cover_images 保持一致。
const MAX_ASSET_COVER_BYTES: usize = 2 * 1024 * 1024;
/// 单次恢复读入内存的封面总字节上限：封面会被整体读进来做 base64 再交给
/// import_cover_images，若不设总量上限，海量封面会一次性撑爆内存（OOM）。
const MAX_ASSET_COVER_TOTAL_BYTES: usize = 32 * 1024 * 1024;
/// manifest.json 由本接口写出，正常只有几百字节；读取时设上限，防止被替换成超大文件拖垮服务。
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupLocalBooksRequest {
    /// 专用目录（相对备份根），缺省 /local-books。
    pub path: Option<String>,
    /// 指定要备份的本地书 bookUrl；不传则扫描当前用户全部本地书目录。
    pub book_urls: Option<Vec<String>>,
    /// 需要打包的封面 URL（一般传本地书封面）。
    pub cover_urls: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreLocalBooksRequest {
    pub path: Option<String>,
    #[serde(default)]
    pub book_urls: Vec<String>,
    #[serde(default)]
    pub cover_urls: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalBooksBackupInfoQuery {
    pub path: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalBooksBackupResult {
    pub dir: String,
    pub books: usize,
    pub covers: usize,
    pub files: usize,
    pub bytes: u64,
    pub skipped: usize,
    pub created_at: i64,
}

/// 解析专用目录：相对 home，允许任意层级但拒绝 .. / 绝对路径 / 反斜杠 / 盘符。
fn resolve_assets_dir(home: &Path, raw: Option<&str>) -> Result<(PathBuf, String), AppError> {
    let p = raw.unwrap_or("").trim();
    let p = if p.is_empty() { LOCAL_BOOKS_BACKUP_DIR } else { p };
    let parts = normalize_rel_path(p)?;
    if parts.is_empty() {
        return Err(AppError::BadRequest("备份目录不合法".to_string()));
    }
    Ok((join_parts(home, &parts), format!("/{}", parts.join("/"))))
}

/// 从 bookUrl 提取 32 位十六进制 hash（与 LocalBookDataService 一致），防止读任意路径。
fn hash_from_book_url(url: &str) -> Option<&str> {
    url.strip_prefix("local-txt:")
        .or_else(|| url.strip_prefix("local-epub:"))
        .filter(|v| v.len() == 32 && v.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn is_hex32(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// 校验从根目录 strip 出来的相对路径：只允许普通段，拒绝绝对路径 / .. / 隐藏段 / 盘符。
fn safe_asset_rel(path: &Path, base: &Path) -> Option<PathBuf> {
    let rel = path.strip_prefix(base).ok()?;
    let mut out = PathBuf::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.starts_with('.') || s.contains(':') || s.contains('\\') {
                    return None;
                }
                out.push(seg);
            }
            _ => return None,
        }
    }
    if out.as_os_str().is_empty() { None } else { Some(out) }
}

/// 原子复制单文件：先写临时文件再 rename，中断不会留下半截文件覆盖旧备份。
/// `fence` 是已 canonical 化的预期根目录，用于阻止目标目录里的符号链接把写入导向外部。
async fn copy_file_atomic(src: &Path, dst: &Path, fence: &Path) -> Result<u64, AppError> {
    let len = fs::metadata(src)
        .await
        .map_err(|e| AppError::Internal(e.into()))?
        .len();
    if len > MAX_ASSET_FILE_BYTES {
        return Err(AppError::BadRequest("单文件过大".to_string()));
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
        let parent_c = fs::canonicalize(parent)
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
        if !parent_c.starts_with(fence) {
            return Err(AppError::BadRequest("非法路径".to_string()));
        }
    }
    let tmp = dst.with_file_name(format!(
        ".{}.copying-{}-{}",
        dst.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        std::process::id(),
        now_ts()
    ));
    if let Err(e) = fs::copy(src, &tmp).await {
        let _ = fs::remove_file(&tmp).await;
        return Err(AppError::Internal(e.into()));
    }
    if let Err(e) = fs::rename(&tmp, dst).await {
        let _ = fs::remove_file(&tmp).await;
        return Err(AppError::Internal(e.into()));
    }
    Ok(len)
}

/// 递归收集目录下的普通文件（跳过符号链接，防止越出根目录读到别处）。
async fn collect_asset_files(root: &Path) -> Result<Vec<(PathBuf, PathBuf)>, AppError> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(current) = stack.pop() {
        let mut entries = fs::read_dir(&current)
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| AppError::Internal(e.into()))?
        {
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)
                .await
                .map_err(|e| AppError::Internal(e.into()))?;
            // 符号链接一律跳过：备份/恢复两端都不跟随，避免被链接导向备份目录之外。
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                if let Some(rel) = safe_asset_rel(&path, root) {
                    out.push((path, rel));
                }
                if out.len() >= MAX_ASSET_FILES {
                    return Ok(out);
                }
            }
        }
    }
    Ok(out)
}

/// 在 public 封面缓存里找 md5(url) 对应的真实文件，返回 (路径, 扩展名)。
async fn find_cached_cover(cover_cache: &Path, url: &str) -> Option<(PathBuf, String)> {
    let name = md5_hex(url);
    let prefix = format!("{}.", name);
    let mut rd = fs::read_dir(cover_cache).await.ok()?;
    while let Ok(Some(entry)) = rd.next_entry().await {
        let p = entry.path();
        let fname = entry.file_name().to_string_lossy().to_string();
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let matched = fname == name || (fname.starts_with(&prefix) && !ext.is_empty());
        if !matched {
            continue;
        }
        if !ext.is_empty()
            && (ext.len() > 8 || !ext.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            continue;
        }
        // 符号链接一律跳过：fs::copy 会跟随链接，可能把缓存目录之外的文件读进备份目录。
        // 用 symlink_metadata 判断，避免 metadata() 跟随链接造成误判。
        match fs::symlink_metadata(&p).await {
            Ok(m) if m.file_type().is_symlink() || !m.is_file() => continue,
            Ok(_) => {}
            Err(_) => continue,
        }
        return Some((p, if ext.is_empty() { "png".to_string() } else { ext }));
    }
    None
}

/// 备份：把当前用户的本地书原文件与封面复制到专用目录，并写 manifest.json。
/// 目录为「仓库」语义：同名 hash 覆盖、不删除历史书，因此多份 JSON 备份都能恢复各自的书。
pub async fn backup_local_books_to_local(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(req): Json<BackupLocalBooksRequest>,
) -> Result<Json<ApiResponse<Value>>, AppError> {
    let ns = resolve_backup_ns(&state, &auth).await?;
    let home = local_backup_home(&state, &auth).await?;
    let (dir, rel) = resolve_assets_dir(&home, req.path.as_deref())?;
    ensure_within_for_write(&home, &dir).await?;
    let books_root = dir.join(LOCAL_BOOKS_SUBDIR_BOOKS);
    let covers_root = dir.join(LOCAL_BOOKS_SUBDIR_COVERS);
    fs::create_dir_all(&books_root)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    fs::create_dir_all(&covers_root)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    // 预先 canonical 化两个写入根，作为 copy_file_atomic 的围栏基准。
    let books_root_c = fs::canonicalize(&books_root)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    let covers_root_c = fs::canonicalize(&covers_root)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;

    let storage = PathBuf::from(&state.config.storage_dir);
    let local_root = storage.join("data").join(&ns).join("local_books");
    let cover_cache = storage.join("cache").join("public").join("cover");

    // 书目录清单：显式传 bookUrls 时按 hash 取；否则扫描本地书根下全部 32 位 hex 子目录，
    // 这样即便书架条目丢失，磁盘上的本地书也照样被备份。
    let mut hashes: Vec<String> = Vec::new();
    if let Some(urls) = &req.book_urls {
        for u in urls.iter().take(MAX_ASSET_BOOKS) {
            if let Some(h) = hash_from_book_url(u) {
                if !hashes.iter().any(|x| x == h) {
                    hashes.push(h.to_string());
                }
            }
        }
    } else if let Ok(mut rd) = fs::read_dir(&local_root).await {
        while let Ok(Some(entry)) = rd.next_entry().await {
            let name = entry.file_name().to_string_lossy().to_string();
            if is_hex32(&name) && hashes.len() < MAX_ASSET_BOOKS {
                hashes.push(name);
            }
        }
    }
    hashes.sort();

    let mut books = 0usize;
    let mut files = 0usize;
    let mut bytes = 0u64;
    let mut skipped = 0usize;
    for hash in &hashes {
        let src = local_root.join(hash);
        if !src.is_dir() {
            continue;
        }
        let list = match collect_asset_files(&src).await {
            Ok(v) => v,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        if list.is_empty() {
            continue;
        }
        let dst_root = books_root.join(hash);
        let mut wrote_any = false;
        for (abs, relp) in list {
            if files >= MAX_ASSET_FILES {
                skipped += 1;
                break;
            }
            let dst = dst_root.join(&relp);
            match copy_file_atomic(&abs, &dst, &books_root_c).await {
                Ok(n) => {
                    files += 1;
                    bytes += n;
                    wrote_any = true;
                }
                Err(_) => skipped += 1,
            }
        }
        if wrote_any {
            books += 1;
        }
    }

    // 封面：只复制 public 缓存里已有的位图，不联网下载（备份是纯本地快照，
    // 不受网络波动影响；未缓存的封面恢复后由 /reader3/cover 按需重新获取）。
    let mut covers = 0usize;
    if let Some(urls) = &req.cover_urls {
        let mut seen = std::collections::HashSet::new();
        for url in urls.iter().take(MAX_ASSET_COVERS) {
            let url = url.trim();
            if url.is_empty()
                || !seen.insert(url.to_string())
                || (!url.starts_with("http://") && !url.starts_with("https://"))
            {
                continue;
            }
            if let Some((src, ext)) = find_cached_cover(&cover_cache, url).await {
                let meta = match fs::metadata(&src).await {
                    Ok(m) => m,
                    Err(_) => continue,
                };
                if meta.len() == 0 || meta.len() > MAX_ASSET_COVER_BYTES as u64 {
                    continue;
                }
                let dst = covers_root.join(format!("{}.{}", md5_hex(url), ext));
                match copy_file_atomic(&src, &dst, &covers_root_c).await {
                    Ok(n) => {
                        covers += 1;
                        files += 1;
                        bytes += n;
                    }
                    Err(_) => skipped += 1,
                }
            }
        }
    }

    let created_at = now_ts();
    let manifest = serde_json::json!({
        "version": 1,
        "createdAt": created_at,
        "dir": rel,
        "books": books,
        "covers": covers,
        "files": files,
        "bytes": bytes,
        "skipped": skipped,
        "note": "本地书原文件与封面专用备份目录；由 XRead 全量备份自动生成，请勿手工改动目录结构。",
    });
    let manifest_path = dir.join(LOCAL_BOOKS_MANIFEST);
    let tmp = dir.join(format!(".manifest-{}-{}.tmp", std::process::id(), created_at));
    let body = serde_json::to_vec_pretty(&manifest).unwrap_or_default();
    if let Err(e) = fs::write(&tmp, &body).await {
        let _ = fs::remove_file(&tmp).await;
        return Err(AppError::Internal(e.into()));
    }
    if let Err(e) = fs::rename(&tmp, &manifest_path).await {
        let _ = fs::remove_file(&tmp).await;
        return Err(AppError::Internal(e.into()));
    }

    Ok(Json(ApiResponse::ok(
        serde_json::to_value(LocalBooksBackupResult {
            dir: rel,
            books,
            covers,
            files,
            bytes,
            skipped,
            created_at,
        })
        .unwrap_or_default(),
    )))
}

/// 恢复：按 bookUrl / coverUrl 把专用目录里的文件写回用户数据目录。
/// 与 JSON 备份配合：JSON 负责书架/书源等元数据，这里负责体积大的本地书正文与封面。
/// 写回本地书属于本地存储写入，安全模式下额外校验账号「本地存储」权限。
pub async fn restore_local_books_from_local(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(req): Json<RestoreLocalBooksRequest>,
) -> Result<Json<ApiResponse<Value>>, AppError> {
    let ns = state
        .user_service
        .require_local_store_user(auth.access_token(), auth.secure_key(), auth.user_ns())
        .await?;
    let home = local_backup_home(&state, &auth).await?;
    let (dir, rel) = resolve_assets_dir(&home, req.path.as_deref())?;
    if !dir.exists() {
        return Err(AppError::BadRequest("本地书备份目录不存在".to_string()));
    }
    ensure_within_existing(&home, &dir)?;
    let books_root = dir.join(LOCAL_BOOKS_SUBDIR_BOOKS);
    let covers_root = dir.join(LOCAL_BOOKS_SUBDIR_COVERS);
    let storage = PathBuf::from(&state.config.storage_dir);
    let local_root = storage.join("data").join(&ns).join("local_books");
    let cover_cache = storage.join("cache").join("public").join("cover");
    fs::create_dir_all(&local_root)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    fs::create_dir_all(&cover_cache)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    // 写回目标根（canonical）作为复制围栏。
    let local_root_c = fs::canonicalize(&local_root)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;

    let mut books = 0usize;
    let mut files = 0usize;
    let mut bytes = 0u64;
    let mut skipped = 0usize;
    for url in req.book_urls.iter().take(MAX_ASSET_BOOKS) {
        let hash = match hash_from_book_url(url) {
            Some(h) => h,
            None => {
                skipped += 1;
                continue;
            }
        };
        let src = books_root.join(hash);
        if !src.is_dir() || ensure_within_existing(&books_root, &src).is_err() {
            skipped += 1;
            continue;
        }
        let list = match collect_asset_files(&src).await {
            Ok(v) => v,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        if list.is_empty() {
            skipped += 1;
            continue;
        }
        let dst_root = local_root.join(hash);
        let mut wrote_any = false;
        for (abs, relp) in list {
            if files >= MAX_ASSET_FILES {
                skipped += 1;
                break;
            }
            // 目标路径由受校验的 hash + 受校验的相对段拼成，始终落在本地书数据目录内。
            let dst = dst_root.join(&relp);
            match copy_file_atomic(&abs, &dst, &local_root_c).await {
                Ok(n) => {
                    files += 1;
                    bytes += n;
                    wrote_any = true;
                }
                Err(_) => skipped += 1,
            }
        }
        if wrote_any {
            books += 1;
        }
    }

    // 封面恢复复用 import_cover_images：它会做位图魔数校验、拒绝 SVG/HTML，
    // 并按 md5(url).ext 写回 public 缓存，避免手工拼文件名引入安全隐患。
    let mut cover_images: Vec<CoverImageBackup> = Vec::new();
    let mut seen_cover_urls = std::collections::HashSet::new();
    let mut total_cover_bytes: usize = 0;
    // canonical 化的 covers 根：读文件前校验目标确实落在专用目录内，且不是符号链接。
    let covers_root_c = fs::canonicalize(&covers_root).await.ok();
    for url in req.cover_urls.iter().take(MAX_ASSET_COVERS) {
        let url = url.trim();
        if url.is_empty()
            || !seen_cover_urls.insert(url.to_string())
            || (!url.starts_with("http://") && !url.starts_with("https://"))
        {
            continue;
        }
        // 达到总字节预算后停止收集，避免一次性把整库封面读进内存。
        if total_cover_bytes >= MAX_ASSET_COVER_TOTAL_BYTES {
            break;
        }
        let name = md5_hex(url);
        let prefix = format!("{}.", name);
        let mut found: Option<(PathBuf, String)> = None;
        if let Ok(mut rd) = fs::read_dir(&covers_root).await {
            while let Ok(Some(entry)) = rd.next_entry().await {
                let p = entry.path();
                let fname = entry.file_name().to_string_lossy().to_string();
                let ext = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if (fname == name || fname.starts_with(&prefix))
                    && !ext.is_empty()
                    && ext.len() <= 8
                    && ext.bytes().all(|b| b.is_ascii_alphanumeric())
                {
                    found = Some((p, ext));
                    break;
                }
            }
        }
        let (src, ext) = match found {
            Some(v) => v,
            None => continue,
        };
        // 先用 symlink_metadata 判断大小与类型，既避免 OOM 也拒绝符号链接越界读。
        let meta = match fs::symlink_metadata(&src).await {
            Ok(m)
                if !m.file_type().is_symlink()
                    && m.is_file()
                    && m.len() > 0
                    && m.len() <= MAX_ASSET_COVER_BYTES as u64 =>
            {
                m
            }
            _ => continue,
        };
        if let Some(root_c) = &covers_root_c {
            // 目标父目录 canonical 后必须仍在 covers 根内。
            if let Some(parent) = src.parent() {
                match fs::canonicalize(parent).await {
                    Ok(pc) if pc.starts_with(root_c) => {}
                    _ => continue,
                }
            }
        }
        if total_cover_bytes + meta.len() as usize > MAX_ASSET_COVER_TOTAL_BYTES {
            continue;
        }
        let raw = match fs::read(&src).await {
            Ok(b) if !b.is_empty() && b.len() <= MAX_ASSET_COVER_BYTES => b,
            _ => continue,
        };
        total_cover_bytes += raw.len();
        cover_images.push(CoverImageBackup {
            url: url.to_string(),
            ext,
            content: base64::engine::general_purpose::STANDARD.encode(&raw),
        });
    }
    let covers = if cover_images.is_empty() {
        0
    } else {
        state.book_service.import_cover_images(&cover_images).await
    };

    Ok(Json(ApiResponse::ok(
        serde_json::to_value(LocalBooksBackupResult {
            dir: rel,
            books,
            covers,
            files,
            bytes,
            skipped,
            created_at: now_ts(),
        })
        .unwrap_or_default(),
    )))
}

/// 查询专用目录的 manifest（是否存在、最近一次备份的书/封面数量与时间）。
pub async fn get_local_books_backup_info(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(req): Query<LocalBooksBackupInfoQuery>,
) -> Result<Json<ApiResponse<Value>>, AppError> {
    let home = local_backup_home(&state, &auth).await?;
    let (dir, rel) = resolve_assets_dir(&home, req.path.as_deref())?;
    let manifest_path = dir.join(LOCAL_BOOKS_MANIFEST);
    if !manifest_path.is_file() {
        return Ok(Json(ApiResponse::ok(
            serde_json::json!({ "exists": false, "dir": rel }),
        )));
    }
    if ensure_within_existing(&home, &manifest_path).is_err() {
        return Err(AppError::BadRequest("非法路径".to_string()));
    }
    // 先判大小再读取：被替换成超大文件的 manifest 不应被整读进内存。
    let meta = fs::metadata(&manifest_path)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    if meta.len() > MAX_MANIFEST_BYTES {
        return Ok(Json(ApiResponse::ok(
            serde_json::json!({ "exists": true, "dir": rel, "manifest": Value::Null }),
        )));
    }
    let bytes = fs::read(&manifest_path)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    let manifest: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Ok(Json(ApiResponse::ok(
        serde_json::json!({ "exists": true, "dir": rel, "manifest": manifest }),
    )))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_rejects_traversal_and_absolute() {
        assert!(normalize_rel_path("/a/b").is_ok());
        assert!(normalize_rel_path("a\\b").is_err());
        assert!(normalize_rel_path("/a/../b").is_err());
        assert!(normalize_rel_path("/C:/x").is_err());
        let parts = normalize_rel_path("/a//b/./c").unwrap();
        assert_eq!(parts, vec!["a", "b", "c"]);
    }

    #[test]
    fn safe_ns_keeps_alnum_only() {
        assert_eq!(safe_ns("xiao_yao-1"), "xiao_yao-1");
        assert_eq!(safe_ns("../evil"), "evil");
        assert_eq!(safe_ns("!@#"), "default");
    }

    #[test]
    fn backup_root_without_grant_trusts_config() {
        // 非飞牛环境（无授权列表）：填写即视为可用。
        let mut cfg = AppConfig::default();
        cfg.storage_dir = "storage".to_string();
        cfg.backup_dir = String::new();
        assert_eq!(backup_root_with(&cfg, &[]), PathBuf::from("storage/local-backups"));

        cfg.backup_dir = "/vol1/1000/backup".to_string();
        assert_eq!(backup_root_with(&cfg, &[]), PathBuf::from("/vol1/1000/backup"));

        cfg.backup_dir = "relative/dir".to_string();
        assert_eq!(backup_root_with(&cfg, &[]), PathBuf::from("storage/relative/dir"));
    }

    #[test]
    fn backup_root_requires_grant_on_fnnas() {
        let mut cfg = AppConfig::default();
        cfg.storage_dir = "storage".to_string();
        cfg.backup_dir = "/vol1/1000/xread-backup".to_string();
        let granted = vec![PathBuf::from("/vol1/1000")];

        // 填写目录位于授权路径内 → 使用它。
        assert_eq!(
            backup_root_with(&cfg, &granted),
            PathBuf::from("/vol1/1000/xread-backup")
        );
        // 恰好等于授权路径本身 → 使用它。
        cfg.backup_dir = "/vol1/1000".to_string();
        assert_eq!(backup_root_with(&cfg, &granted), PathBuf::from("/vol1/1000"));
        // 未授权目录 → 回退默认，避免写入无权限路径。
        cfg.backup_dir = "/vol2/other".to_string();
        assert_eq!(backup_root_with(&cfg, &granted), PathBuf::from("storage/local-backups"));
        // 未填写 → 回退默认。
        cfg.backup_dir = String::new();
        assert_eq!(backup_root_with(&cfg, &granted), PathBuf::from("storage/local-backups"));
    }

    // ── 本地书专用备份目录：路径安全与文件复制 ────────────────────────────────

    #[test]
    fn assets_dir_rejects_traversal_and_defaults_to_local_books() {
        let home = PathBuf::from("/backup/home");
        let (dir, rel) = resolve_assets_dir(&home, None).unwrap();
        assert_eq!(rel, "/local-books");
        assert_eq!(dir, home.join("local-books"));

        let (dir, rel) = resolve_assets_dir(&home, Some("/my-books/sub")).unwrap();
        assert_eq!(rel, "/my-books/sub");
        assert_eq!(dir, home.join("my-books").join("sub"));

        assert!(resolve_assets_dir(&home, Some("/../etc")).is_err());
        assert!(resolve_assets_dir(&home, Some("/a\\b")).is_err());
        assert!(resolve_assets_dir(&home, Some("/C:/x")).is_err());
        assert!(resolve_assets_dir(&home, Some("///")).is_err());
    }

    #[test]
    fn book_url_hash_is_strictly_validated() {
        let good = "local-txt:0123456789abcdef0123456789abcdef";
        assert_eq!(hash_from_book_url(good), Some("0123456789abcdef0123456789abcdef"));
        assert_eq!(
            hash_from_book_url("local-epub:0123456789ABCDEF0123456789ABCDEF"),
            Some("0123456789ABCDEF0123456789ABCDEF")
        );
        assert!(hash_from_book_url("https://evil.com/book").is_none());
        assert!(hash_from_book_url("local-txt:abc").is_none());
        assert!(hash_from_book_url("local-txt:0123456789abcdef0123456789abcdeg").is_none());
        assert!(is_hex32("0123456789abcdef0123456789abcdef"));
        assert!(!is_hex32("../etc"));
    }

    #[test]
    fn asset_rel_blocks_traversal_and_hidden_segments() {
        let base = PathBuf::from("/data/u1/local_books/abc");
        let ok = PathBuf::from("/data/u1/local_books/abc/chapters/0.json");
        assert_eq!(
            safe_asset_rel(&ok, &base),
            Some(PathBuf::from("chapters/0.json"))
        );
        let bad = PathBuf::from("/data/u1/local_books/abc/../../etc/passwd");
        assert!(safe_asset_rel(&bad, &base).is_none());
        let hidden = PathBuf::from("/data/u1/local_books/abc/.hidden.txt");
        assert!(safe_asset_rel(&hidden, &base).is_none());
    }

    #[tokio::test]
    async fn asset_files_roundtrip_with_large_file_and_symlink_skip() {
        let root = std::env::temp_dir().join(format!(
            "xread-assets-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root).await;
        let src = root.join("src");
        let dst = root.join("dst");
        fs::create_dir_all(src.join("chapters")).await.unwrap();
        // 5MB 内容：证明复制不受 48MB/64MB base64 预算之外的额外截断影响。
        let payload = vec![b'x'; 5 * 1024 * 1024];
        fs::write(src.join("《大书》.txt"), &payload).await.unwrap();
        fs::write(src.join("chapters/0.json"), "{}").await.unwrap();
        fs::write(root.join("outside.txt"), "secret").await.unwrap();
        // 符号链接必须被跳过，不能被当作普通文件复制出去。
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("outside.txt"), src.join("link.txt")).unwrap();

        let files = collect_asset_files(&src).await.unwrap();
        assert_eq!(files.len(), 2, "符号链接应被跳过");

        fs::create_dir_all(&dst).await.unwrap();
        let dst_c = fs::canonicalize(&dst).await.unwrap();
        let mut copied = 0u64;
        for (abs, rel) in &files {
            let n = copy_file_atomic(abs, &dst.join(rel), &dst_c).await.unwrap();
            copied += n;
        }
        assert!(copied >= 5 * 1024 * 1024);
        assert_eq!(
            fs::read(dst.join("《大书》.txt")).await.unwrap(),
            payload
        );
        assert_eq!(
            fs::read_to_string(dst.join("chapters/0.json")).await.unwrap(),
            "{}"
        );
        assert!(!dst.join("link.txt").exists());

        let _ = fs::remove_dir_all(&root).await;
    }

    #[tokio::test]
    async fn copy_file_atomic_replaces_existing_without_half_file() {
        let root = std::env::temp_dir().join(format!(
            "xread-atomic-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root).await;
        fs::create_dir_all(&root).await.unwrap();
        let src = root.join("src.bin");
        let dst = root.join("dst.bin");
        fs::write(&src, b"new-content").await.unwrap();
        fs::write(&dst, b"old").await.unwrap();
        let root_c = fs::canonicalize(&root).await.unwrap();
        copy_file_atomic(&src, &dst, &root_c).await.unwrap();
        assert_eq!(fs::read(&dst).await.unwrap(), b"new-content");
        // 临时文件已被 rename 掉，目录里不留 .copying 残留。
        let mut rd = fs::read_dir(&root).await.unwrap();
        while let Some(e) = rd.next_entry().await.unwrap() {
            assert!(!e.file_name().to_string_lossy().contains("copying"));
        }
        let _ = fs::remove_dir_all(&root).await;
    }

    #[tokio::test]
    async fn find_cached_cover_skips_symlink_to_outside_file() {
        let root = std::env::temp_dir().join(format!(
            "xread-cover-symlink-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root).await;
        let cache = root.join("cover");
        fs::create_dir_all(&cache).await.unwrap();
        let outside = root.join("secret.bin");
        fs::write(&outside, b"TOP-SECRET").await.unwrap();
        let url = "https://example.com/cover.png";
        // 缓存目录里放一个「名字恰好是 md5(url).png」的符号链接，指向外部文件。
        let link = cache.join(format!("{}.png", md5_hex(url)));
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        #[cfg(not(unix))]
        fs::write(&link, b"not-a-link").await.unwrap();
        // 必须跳过符号链接，否则 fs::copy 会把外部文件内容读进备份目录。
        #[cfg(unix)]
        assert!(find_cached_cover(&cache, url).await.is_none());
        let _ = fs::remove_dir_all(&root).await;
    }

    #[test]
    fn manifest_and_cover_budgets_are_bounded() {
        // 常量必须能兜住 OOM：manifest 上限远小于单文件正文上限，
        // 封面总预算远小于「封面数 × 单张上限」的最坏情况。
        assert!(MAX_MANIFEST_BYTES < MAX_ASSET_FILE_BYTES);
        assert!(MAX_ASSET_COVER_TOTAL_BYTES < MAX_ASSET_COVERS * MAX_ASSET_COVER_BYTES);
        assert!(MAX_ASSET_COVER_TOTAL_BYTES > MAX_ASSET_COVER_BYTES);
    }
}
