//! 封面图片批量导出/导入：供本地目录「全量备份」打包封面本身。
//!
//! - 导出：按 URL 从 public 封面缓存（或远程下载）取字节，base64 返回。
//! - 导入：按 md5(url).ext 写回 public 缓存，使 /reader3/cover 命中即可离线显示封面。
//! 单张失败不影响其余项；只处理 http(s) 远程封面，本地书内嵌封面已随正文备份。

use crate::api::auth::AuthContext;
use crate::api::AppState;
use crate::error::error::{ApiResponse, AppError};
use crate::service::book_service::CoverImageBackup;
use axum::{extract::State, Json};
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportCoverImagesRequest {
    pub urls: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCoverImagesRequest {
    pub images: Vec<CoverImageBackup>,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCoverImagesResult {
    pub imported: usize,
}

/// 批量导出封面图片字节（base64）。封面是公开缓存，不按用户命名空间隔离，
/// 但仍要求登录态，避免被当作匿名图片代理滥用。
pub async fn export_cover_images(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(req): Json<ExportCoverImagesRequest>,
) -> Result<Json<ApiResponse<Value>>, AppError> {
    let _user_ns = state
        .user_service
        .resolve_read_user_ns(auth.access_token(), auth.secure_key(), auth.user_ns())
        .await
        .map_err(|_| AppError::BadRequest("NEED_LOGIN".to_string()))?;

    if req.urls.len() > 5000 {
        return Err(AppError::BadRequest("一次导出的封面过多".to_string()));
    }
    let images = state.book_service.export_cover_images(&req.urls).await;
    Ok(Json(ApiResponse::ok(
        serde_json::to_value(images).unwrap_or_default(),
    )))
}

/// 批量写回封面图片字节到 public 缓存。要求登录态。
pub async fn import_cover_images(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(req): Json<ImportCoverImagesRequest>,
) -> Result<Json<ApiResponse<Value>>, AppError> {
    let _user_ns = state
        .user_service
        .resolve_write_user_ns(auth.access_token(), auth.secure_key(), auth.user_ns())
        .await
        .map_err(|_| AppError::BadRequest("NEED_LOGIN".to_string()))?;

    if req.images.len() > 5000 {
        return Err(AppError::BadRequest("一次恢复的封面过多".to_string()));
    }
    let imported = state.book_service.import_cover_images(&req.images).await;
    Ok(Json(ApiResponse::ok(
        serde_json::to_value(ImportCoverImagesResult { imported }).unwrap_or_default(),
    )))
}
