mod ai_book;
mod ai_model;
mod ai_proxy;
mod book;
mod book_group;
mod book_source;
mod cover_backup;
mod local_book_data;
mod local_backup;
mod bookmark;
mod replace_rule;
mod rss;
mod update;
mod user;
mod video_download;
mod webdav;

pub use ai_book::*;
pub use ai_model::*;
pub use ai_proxy::*;
pub use book::*;
pub use book_group::*;
pub use cover_backup::{export_cover_images, import_cover_images};
pub use local_book_data::{export_local_books, import_local_books};
pub use book_source::login_book_source;
pub use book_source::*;
pub use bookmark::{
    delete_bookmark, delete_bookmarks, get_bookmarks, save_bookmark, save_bookmarks,
};
pub use replace_rule::{
    delete_replace_rule, delete_replace_rules, get_replace_rules, save_replace_rule,
    save_replace_rules,
};
pub use rss::{
    delete_rss_source, delete_rss_sources, get_rss_articles, get_rss_content, get_rss_sources,
    read_remote_rss_source_file, read_rss_source_file, save_rss_source, save_rss_sources,
};
pub use update::{dismiss_version_update, get_version_update};
pub use video_download::{
    convert_video_cancel, convert_video_progress, convert_video_result, convert_video_to_mp4,
    video_download_status,
};
pub use user::{
    add_user, change_password, delete_file, delete_users, get_user_config, get_user_info,
    get_user_list, login, logout, reset_password, save_user_config, update_user, upload_file,
};
pub use webdav::{
    create_webdav_folder, delete_webdav_file, delete_webdav_file_list, get_webdav_file,
    get_webdav_file_list, upload_file_to_webdav, webdav_handler,
};
pub use local_backup::{
    backup_local_books_to_local, create_local_backup_folder, delete_local_backup_file,
    delete_local_backup_file_list, get_local_backup_file, get_local_backup_file_list,
    get_local_backup_root, get_local_books_backup_info, restore_local_books_from_local,
    upload_file_to_local_backup,
};

use crate::error::error::ApiResponse;
use axum::response::IntoResponse;
use axum::Json;

pub async fn health() -> impl IntoResponse {
    Json(ApiResponse::ok("ok"))
}
