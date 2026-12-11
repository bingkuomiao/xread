use crate::api::auth::AuthContext;
use crate::api::AppState;
use crate::error::error::{ApiResponse, AppError};
use crate::util::time::now_ts;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{
    body::Bytes,
    extract::{Multipart, Path, Query, State},
    Json,
};
use base64::Engine;
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path as FsPath, PathBuf};
use tokio::fs;
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct WebdavPathRequest {
    pub path: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct WebdavDeleteListRequest {
    pub path: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
pub struct WebdavCreateFolderRequest {
    /// 父目录（相对于 webdav home），如 "/" 或 "/backups"
    pub parent: Option<String>,
    /// 新文件夹名称（单个路径段，不能包含 / 或 \）
    pub name: Option<String>,
}

pub async fn get_webdav_file_list(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(req): Query<WebdavPathRequest>,
) -> Result<Json<ApiResponse<Value>>, AppError> {
    let user_ns = require_webdav_user_ns(&state, auth.access_token()).await?;
    let home = webdav_home(&state, &user_ns).await?;
    let path = req.path.unwrap_or_else(|| "/".to_string());
    let parts = normalize_rel_path(&path)?;
    let full = join_parts(&home, &parts);
    if !within_webdav_home(&home, &full) {
        return Err(AppError::BadRequest("非法路径".to_string()));
    }
    if !full.exists() {
        return Ok(Json(ApiResponse::err("路径不存在")));
    }
    if !full.is_dir() {
        return Ok(Json(ApiResponse::err("路径不是目录")));
    }
    let mut list = Vec::new();
    let mut dir = fs::read_dir(full)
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
        list.push(serde_json::json!({
            "name": name,
            "size": meta.len(),
            "path": child_path,
            "lastModified": meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(now_ts()),
            "isDirectory": meta.is_dir()
        }));
    }
    Ok(Json(ApiResponse::ok(Value::from(list))))
}

pub async fn get_webdav_file(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(req): Query<WebdavPathRequest>,
) -> Result<Response, AppError> {
    let user_ns = require_webdav_user_ns(&state, auth.access_token()).await?;
    let home = webdav_home(&state, &user_ns).await?;
    let path = req.path.unwrap_or_default();
    if path.is_empty() {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    let parts = normalize_rel_path(&path)?;
    let full = join_parts(&home, &parts);
    if !within_webdav_home(&home, &full) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if !full.exists() || full.is_dir() {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let bytes = fs::read(full)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    Ok(Response::new(axum::body::Body::from(bytes)))
}

pub async fn upload_file_to_webdav(
    State(state): State<AppState>,
    auth: AuthContext,
    mut multipart: Multipart,
) -> Result<Json<ApiResponse<Value>>, AppError> {
    let user_ns = require_webdav_user_ns(&state, auth.access_token()).await?;
    let home = webdav_home(&state, &user_ns).await?;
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
        // multipart 文件名完全由客户端控制：必须校验为单个合法路径段。
        // 否则 "../../x" 或绝对路径会经 PathBuf::join 写到 webdav home 之外（任意文件写入）。
        let filename = field
            .file_name()
            .map(|s| s.to_string())
            .unwrap_or_else(|| "file".to_string());
        let file_parts = normalize_rel_path(&filename)?;
        if file_parts.len() != 1 || file_parts[0].starts_with('.') {
            return Err(AppError::BadRequest("非法文件名".to_string()));
        }
        let safe_name = file_parts[0].clone();
        let data = field
            .bytes()
            .await
            .map_err(|e| AppError::BadRequest(e.to_string()))?;
        let rel = normalize_rel_path(&path)?;
        let dir = join_parts(&home, &rel);
        if !within_webdav_home(&home, &dir) {
            return Err(AppError::BadRequest("非法路径".to_string()));
        }
        fs::create_dir_all(&dir)
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
        let target = dir.join(&safe_name);
        // 临时文件 + 原子替换：上传中断不会留下半截 JSON 覆盖同名备份。
        let tmp = dir.join(format!(
            ".{}.uploading-{}-{}",
            safe_name,
            std::process::id(),
            Uuid::new_v4()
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
        file_list.push(serde_json::json!({
            "name": safe_name,
            "size": meta.len(),
            "path": build_relative_path(&rel, &safe_name),
            "lastModified": meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(now_ts()),
            "isDirectory": meta.is_dir()
        }));
    }
    Ok(Json(ApiResponse::ok(Value::from(file_list))))
}

pub async fn delete_webdav_file(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(req): Json<WebdavPathRequest>,
) -> Result<Json<ApiResponse<Value>>, AppError> {
    let user_ns = require_webdav_user_ns(&state, auth.access_token()).await?;
    let home = webdav_home(&state, &user_ns).await?;
    let path = req.path.unwrap_or_default();
    if path.is_empty() {
        return Ok(Json(ApiResponse::err("参数错误")));
    }
    let rel = normalize_rel_path(&path)?;
    // path="/" 会解析成空段 → target==home，remove_dir_all 将清空整个用户备份目录。
    if rel.is_empty() {
        return Ok(Json(ApiResponse::err("参数错误")));
    }
    let target = join_parts(&home, &rel);
    if !within_webdav_home(&home, &target) {
        return Ok(Json(ApiResponse::err("非法路径")));
    }
    if !target.exists() {
        return Ok(Json(ApiResponse::err("路径不存在")));
    }
    if target.is_dir() {
        fs::remove_dir_all(target)
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
    } else {
        fs::remove_file(target)
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
    }
    Ok(Json(ApiResponse::ok(Value::String("".to_string()))))
}

pub async fn delete_webdav_file_list(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(req): Json<WebdavDeleteListRequest>,
) -> Result<Json<ApiResponse<Value>>, AppError> {
    let user_ns = require_webdav_user_ns(&state, auth.access_token()).await?;
    let home = webdav_home(&state, &user_ns).await?;
    let paths = req.path.unwrap_or_default();
    for p in paths {
        if p.is_empty() {
            continue;
        }
        let rel = normalize_rel_path(&p)?;
        if rel.is_empty() {
            continue; // 防止误删整个备份根目录
        }
        let target = join_parts(&home, &rel);
        if !within_webdav_home(&home, &target) {
            continue;
        }
        if target.exists() {
            if target.is_dir() {
                let _ = fs::remove_dir_all(target).await;
            } else {
                let _ = fs::remove_file(target).await;
            }
        }
    }
    Ok(Json(ApiResponse::ok(Value::String("".to_string()))))
}

/// 在指定目录下创建文件夹（走 accessToken 认证，供备份与文件管理界面使用）。
/// 与标准 WebDAV 的 MKCOL（Basic 认证）并行存在，但共用同一套路径安全校验与存储根目录。
pub async fn create_webdav_folder(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(req): Json<WebdavCreateFolderRequest>,
) -> Result<Json<ApiResponse<Value>>, AppError> {
    let user_ns = require_webdav_user_ns(&state, auth.access_token()).await?;
    let home = webdav_home(&state, &user_ns).await?;

    let parent = req.parent.unwrap_or_else(|| "/".to_string());
    let name = req.name.unwrap_or_default();
    let name = name.trim();
    if name.is_empty() {
        return Ok(Json(ApiResponse::err("文件夹名不能为空")));
    }
    // 名称必须是单个路径段：禁止路径分隔符、`.`/`..` 穿越、以及隐藏名（列表会忽略以 . 开头的项）。
    if name.contains('/') || name.contains('\\') || name == "." || name == ".." || name.starts_with('.') {
        return Ok(Json(ApiResponse::err("文件夹名不合法")));
    }

    let mut parts = normalize_rel_path(&parent)?;
    parts.push(name.to_string());
    let target = join_parts(&home, &parts);

    // 父目录必须存在且为目录，避免 create_dir 在错误位置创建或抛原始 IO 错误。
    let parent_full = join_parts(&home, &normalize_rel_path(&parent)?);
    if !within_webdav_home(&home, &target) {
        return Ok(Json(ApiResponse::err("非法路径")));
    }
    if !parent_full.exists() || !parent_full.is_dir() {
        return Ok(Json(ApiResponse::err("父目录不存在")));
    }
    if target.exists() {
        return Ok(Json(ApiResponse::err("同名文件或文件夹已存在")));
    }
    fs::create_dir(&target)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;

    Ok(Json(ApiResponse::ok(Value::String(name.to_string()))))
}

pub async fn webdav_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    method: Method,
    Path(path): Path<String>,
    body: Bytes,
) -> Response {
    let user_ns = match resolve_webdav_user(&state, &headers).await {
        Ok(ns) => ns,
        Err(status) => return status.into_response(),
    };
    let home = match webdav_home(&state, &user_ns).await {
        Ok(h) => h,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let rel_path = format!("/{}", path);
    let rel = match normalize_rel_path(&rel_path) {
        Ok(p) => p,
        Err(_) => return StatusCode::BAD_REQUEST.into_response(),
    };
    let full = join_parts(&home, &rel);
    if !within_webdav_home(&home, &full) {
        return StatusCode::FORBIDDEN.into_response();
    }
    // 根目录只允许 PROPFIND（列目录）；DELETE home 会清空该用户全部 WebDAV 数据。
    if rel.is_empty()
        && !matches!(method.as_str(), "OPTIONS" | "PROPFIND" | "LOCK" | "UNLOCK" | "GET")
    {
        return StatusCode::FORBIDDEN.into_response();
    }

    match method.as_str() {
        "OPTIONS" => StatusCode::OK.into_response(),
        "PROPFIND" => webdav_propfind(&full, &rel_path).await,
        "MKCOL" => webdav_mkcol(&full).await,
        "PUT" => webdav_put(&full, body).await,
        "GET" => webdav_get(&full).await,
        "DELETE" => webdav_delete(&full).await,
        "MOVE" => webdav_move(&home, &full, &headers).await,
        "COPY" => webdav_copy(&home, &full, &headers).await,
        "LOCK" => webdav_lock(&rel_path),
        "UNLOCK" => webdav_unlock(&headers),
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}

async fn require_webdav_user_ns(
    state: &AppState,
    access_token: Option<&str>,
) -> Result<String, AppError> {
    state.user_service.require_webdav_user(access_token).await
}

async fn resolve_webdav_user(state: &AppState, headers: &HeaderMap) -> Result<String, StatusCode> {
    if !state.user_service.secure_enabled() {
        return Err(StatusCode::FORBIDDEN);
    }
    let auth = headers
        .get("Authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !auth.to_ascii_lowercase().starts_with("basic ") {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let b64 = auth[6..].trim();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    let decoded = String::from_utf8_lossy(&decoded);
    let parts: Vec<&str> = decoded.splitn(2, ':').collect();
    if parts.len() != 2 {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let username = parts[0];
    let password = parts[1];
    match state
        .user_service
        .verify_basic_webdav(username, password)
        .await
    {
        Ok(Some(_)) => Ok(username.to_string()),
        _ => Err(StatusCode::UNAUTHORIZED),
    }
}

async fn webdav_home(state: &AppState, user_ns: &str) -> Result<PathBuf, AppError> {
    let dir = PathBuf::from(&state.config.storage_dir)
        .join("webdav")
        .join(user_ns);
    fs::create_dir_all(&dir)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    Ok(dir)
}

fn normalize_rel_path(path: &str) -> Result<Vec<String>, AppError> {
    // 反斜杠与盘符冒号在 Windows 语义下可绕过分段校验，直接拒绝。
    if path.contains('\\') || path.contains(':') {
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
        parts.push(p.to_string());
    }
    Ok(parts)
}

/// 符号链接/路径围栏：字符串级 normalize_rel_path 只挡得住字面的 ".."，
/// 挡不住 home 里指向外部的符号链接。所有读/写/删（含标准 WebDAV 方法）统一过此检查。
/// 目标可能尚不存在（PUT/MKCOL/上传），因此向上找到最近的已存在祖先再 canonicalize；
/// 若目标本身是符号链接，canonicalize 会解析到外部，同样被拒绝。
fn within_webdav_home(home: &FsPath, target: &FsPath) -> bool {
    let home_c = match home.canonicalize() {
        Ok(p) => p,
        Err(_) => return false,
    };
    let mut probe: &FsPath = target;
    while !probe.exists() {
        match probe.parent() {
            Some(p) => probe = p,
            None => return false,
        }
    }
    match probe.canonicalize() {
        Ok(p) => p.starts_with(&home_c),
        Err(_) => false,
    }
}

fn join_parts(home: &PathBuf, parts: &Vec<String>) -> PathBuf {
    let mut p = home.clone();
    for part in parts {
        p = p.join(part);
    }
    p
}

fn build_relative_path(parts: &[String], name: &str) -> String {
    if parts.is_empty() {
        format!("/{}", name)
    } else {
        format!("/{}/{}", parts.join("/"), name)
    }
}

async fn webdav_propfind(full: &PathBuf, rel: &str) -> Response {
    if !full.exists() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut response =
        String::from(r#"<?xml version="1.0" encoding="utf-8"?><D:multistatus xmlns:D="DAV:">"#);
    let add_entry = |resp: &mut String, href: String, is_dir: bool, size: u64, modified: String| {
        if is_dir {
            resp.push_str(&format!(r#"<D:response><D:href>{}</D:href><D:propstat><D:status>HTTP/1.1 200 OK</D:status><D:prop><D:getlastmodified>{}</D:getlastmodified><D:creationdate>{}</D:creationdate><D:resourcetype><D:collection /></D:resourcetype><D:displayname></D:displayname></D:prop></D:propstat></D:response>"#, href, modified, modified));
        } else {
            resp.push_str(&format!(r#"<D:response><D:href>{}</D:href><D:propstat><D:status>HTTP/1.1 200 OK</D:status><D:prop><D:getlastmodified>{}</D:getlastmodified><D:creationdate>{}</D:creationdate><D:resourcetype /><D:displayname></D:displayname><D:getcontentlength>{}</D:getcontentlength></D:prop></D:propstat></D:response>"#, href, modified, modified, size));
        }
    };
    let href_base = if rel.ends_with('/') {
        rel.to_string()
    } else {
        format!("{}/", rel)
    };
    let meta = std::fs::metadata(full).ok();
    let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let modified = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    add_entry(
        &mut response,
        href_base.clone(),
        full.is_dir(),
        size,
        modified.to_string(),
    );
    if full.is_dir() {
        if let Ok(entries) = std::fs::read_dir(full) {
            for entry in entries.flatten() {
                let file = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                let href = format!("{}{}", href_base, name);
                let meta = entry.metadata().ok();
                let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                let modified = meta
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                add_entry(
                    &mut response,
                    href,
                    file.is_dir(),
                    size,
                    modified.to_string(),
                );
            }
        }
    }
    response.push_str("</D:multistatus>");
    let mut resp = Response::new(axum::body::Body::from(response));
    *resp.status_mut() = StatusCode::MULTI_STATUS;
    resp
}

async fn webdav_mkcol(full: &PathBuf) -> Response {
    if full.exists() {
        return StatusCode::CREATED.into_response();
    }
    match fs::create_dir_all(full).await {
        Ok(_) => StatusCode::CREATED.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn webdav_put(full: &PathBuf, body: Bytes) -> Response {
    if let Some(parent) = full.parent() {
        if !parent.exists() {
            return StatusCode::CONFLICT.into_response();
        }
    }
    if full.exists() && full.is_dir() {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    if let Err(_) = fs::write(full, body).await {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    StatusCode::CREATED.into_response()
}

async fn webdav_get(full: &PathBuf) -> Response {
    if !full.exists() {
        return StatusCode::NOT_FOUND.into_response();
    }
    if full.is_dir() {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    match fs::read(full).await {
        Ok(data) => Response::new(axum::body::Body::from(data)),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn webdav_delete(full: &PathBuf) -> Response {
    if !full.exists() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let res = if full.is_dir() {
        fs::remove_dir_all(full).await
    } else {
        fs::remove_file(full).await
    };
    match res {
        Ok(_) => StatusCode::OK.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn webdav_move(home: &PathBuf, full: &PathBuf, headers: &HeaderMap) -> Response {
    let destination = headers
        .get("Destination")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if destination.is_empty() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let dest_path = destination
        .split("/reader3/webdav/")
        .nth(1)
        .unwrap_or("")
        .to_string();
    let rel = match normalize_rel_path(&format!("/{}", dest_path)) {
        Ok(p) => p,
        Err(_) => return StatusCode::BAD_REQUEST.into_response(),
    };
    if rel.is_empty() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let dest = join_parts(home, &rel);
    if !within_webdav_home(home, &dest) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if dest.exists() {
        let overwrite = headers
            .get("Overwrite")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if overwrite.is_empty() {
            return StatusCode::PRECONDITION_FAILED.into_response();
        }
        let _ = if dest.is_dir() {
            std::fs::remove_dir_all(&dest)
        } else {
            std::fs::remove_file(&dest)
        };
    }
    match std::fs::rename(full, dest) {
        Ok(_) => StatusCode::CREATED.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn webdav_copy(home: &PathBuf, full: &PathBuf, headers: &HeaderMap) -> Response {
    let destination = headers
        .get("Destination")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if destination.is_empty() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let dest_path = destination
        .split("/reader3/webdav/")
        .nth(1)
        .unwrap_or("")
        .to_string();
    let rel = match normalize_rel_path(&format!("/{}", dest_path)) {
        Ok(p) => p,
        Err(_) => return StatusCode::BAD_REQUEST.into_response(),
    };
    if rel.is_empty() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let dest = join_parts(home, &rel);
    if !within_webdav_home(home, &dest) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if dest.exists() {
        let overwrite = headers
            .get("Overwrite")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if overwrite.is_empty() {
            return StatusCode::PRECONDITION_FAILED.into_response();
        }
        let _ = if dest.is_dir() {
            std::fs::remove_dir_all(&dest)
        } else {
            std::fs::remove_file(&dest)
        };
    }
    let res = if full.is_dir() {
        copy_dir(full, &dest)
    } else {
        std::fs::copy(full, &dest).map(|_| ())
    };
    match res {
        Ok(_) => StatusCode::CREATED.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

fn copy_dir(src: &PathBuf, dst: &PathBuf) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let dest = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir(&path, &dest)?;
        } else {
            std::fs::copy(&path, &dest)?;
        }
    }
    Ok(())
}

fn webdav_lock(path: &str) -> Response {
    let lock_token = format!("urn:uuid:{}", Uuid::new_v4());
    let response = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><D:prop xmlns:D="DAV:"><D:lockdiscovery><D:activelock><D:locktype><write /></D:locktype><D:lockscope><exclusive /></D:lockscope><D:locktoken><D:href>{}</D:href></D:locktoken><D:lockroot><D:href>{}</D:href></D:lockroot><D:depth>infinity</D:depth><D:timeout>Second-3600</D:timeout></D:activelock></D:lockdiscovery></D:prop>"#,
        lock_token, path
    );
    let mut resp = Response::new(axum::body::Body::from(response));
    if let Ok(v) = lock_token.parse() {
        resp.headers_mut().insert("Lock-Token", v);
    }
    *resp.status_mut() = StatusCode::OK;
    resp
}

fn webdav_unlock(headers: &HeaderMap) -> Response {
    let lock_token = headers
        .get("Lock-Token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let mut resp = StatusCode::NO_CONTENT.into_response();
    if let Ok(v) = lock_token.parse() {
        resp.headers_mut().insert("Lock-Token", v);
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_rel_path_rejects_traversal_and_windows_semantics() {
        assert_eq!(normalize_rel_path("/backups/a.json").unwrap(), vec!["backups", "a.json"]);
        assert!(normalize_rel_path("/../etc/passwd").is_err());
        assert!(normalize_rel_path("a\\b.txt").is_err());
        assert!(normalize_rel_path("C:/x").is_err());
        // 作为上传文件名使用时，绝对路径会拆成多段，被「单段」校验拒绝。
        assert!(normalize_rel_path("/etc/passwd").unwrap().len() > 1);
        assert!(normalize_rel_path("/").unwrap().is_empty());
    }

    #[test]
    fn within_webdav_home_allows_normal_paths_and_blocks_symlink_escape() {
        let root = std::env::temp_dir().join(format!("xread-webdav-fence-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        std::fs::create_dir_all(home.join("backups")).unwrap();
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();

        // 正常路径与「尚不存在的深层目标」都允许（向上找到存在的祖先）。
        assert!(within_webdav_home(&home, &home.join("backups/a.json")));
        assert!(within_webdav_home(&home, &home.join("new/deep/a.json")));

        // home 内指向外部的符号链接必须被挡住（字符串校验挡不住这种逃逸）。
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, home.join("escape")).unwrap();
            assert!(!within_webdav_home(&home, &home.join("escape/secret.txt")));
            assert!(!within_webdav_home(&home, &home.join("escape")));
        }

        let _ = std::fs::remove_dir_all(&root);
    }
}
