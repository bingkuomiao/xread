use serde::Deserialize;
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize)]
pub struct AppConfig {
    pub server_host: String,
    pub server_port: u16,
    pub database_url: String,
    pub storage_dir: String,
    /// 本地备份根目录（可选），由飞牛安装/配置向导 BACKUP_DIR 指定（绝对路径或相对 storage_dir）。
    /// 仅当填写的路径位于飞牛「可访问文件夹」授权列表（TRIM_DATA_ACCESSIBLE_PATHS）内时才生效；
    /// 留空或未授权时回退到 storage_dir/local-backups。用于「本地目录备份」方式。
    pub backup_dir: String,
    pub web_root: String,
    pub assets_dir: String,
    pub log_level: String,
    pub request_timeout_secs: u64,
    pub secure: bool,
    pub secure_key: String,
    /// 游客可见管理员的书源/书架等数据（只读公开模式）
    pub public_read: bool,
    pub invite_code: String,
    pub user_limit: u32,
    pub user_book_limit: u32,
    pub user_local_book_limit: u32,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            server_host: "0.0.0.0".to_string(),
            server_port: 7777,
            database_url: "sqlite:storage/reader.db?mode=rwc".to_string(),
            storage_dir: "storage".to_string(),
            backup_dir: String::new(),
            web_root: "frontend/dist".to_string(),
            assets_dir: "storage/assets".to_string(),
            log_level: "info".to_string(),
            request_timeout_secs: 15,
            secure: false,
            secure_key: "".to_string(),
            public_read: false,
            invite_code: "".to_string(),
            user_limit: 50,
            user_book_limit: 2000,
            user_local_book_limit: 0,
        }
    }
}

/// 飞牛宿主在应用进程启动时注入的「可访问文件夹」授权路径（`TRIM_DATA_ACCESSIBLE_PATHS`，
/// 多个路径以 `:` 分隔）。仅用于判断用户填写的备份目录是否已获授权，不直接作为备份根。
/// 非飞牛环境（WSL2 / 直接运行）没有该变量，此时视为「无授权列表」。
pub fn accessible_backup_paths() -> Vec<PathBuf> {
    let raw = std::env::var("TRIM_DATA_ACCESSIBLE_PATHS").unwrap_or_default();
    raw.split(':')
        .map(str::trim)
        .filter(|p| p.starts_with('/') && !p.is_empty())
        .map(PathBuf::from)
        .collect()
}

pub fn load() -> anyhow::Result<AppConfig> {
    dotenvy::dotenv().ok();
    let defaults = AppConfig::default();
    let cfg = config::Config::builder()
        .set_default("server_host", defaults.server_host)?
        .set_default("server_port", defaults.server_port as i64)?
        .set_default("database_url", defaults.database_url)?
        .set_default("storage_dir", defaults.storage_dir)?
        .set_default("backup_dir", defaults.backup_dir)?
        .set_default("web_root", defaults.web_root)?
        .set_default("assets_dir", defaults.assets_dir)?
        .set_default("log_level", defaults.log_level)?
        .set_default("request_timeout_secs", defaults.request_timeout_secs as i64)?
        .set_default("secure", defaults.secure)?
        .set_default("secure_key", defaults.secure_key)?
        .set_default("public_read", defaults.public_read)?
        .set_default("invite_code", defaults.invite_code)?
        .set_default("user_limit", defaults.user_limit as i64)?
        .set_default("user_book_limit", defaults.user_book_limit as i64)?
        .set_default(
            "user_local_book_limit",
            defaults.user_local_book_limit as i64,
        )?
        .add_source(config::Environment::default().try_parsing(true))
        .build()?;
    Ok(cfg.try_deserialize()?)
}
