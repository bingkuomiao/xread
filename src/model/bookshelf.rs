use crate::model::book::Book;
use serde::{Deserialize, Serialize};

fn default_shelf_version() -> u32 {
    2
}

/// 落盘的 `bookshelf.json` v2 结构。
///
/// `revision` 仅在结构性变更时递增（加入/删除/排序/分组/元数据更新/替换），
/// 阅读进度写入不改变 revision，从而不会让高频进度写引发结构写的 409 冲突。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BookshelfStore {
    #[serde(default = "default_shelf_version")]
    pub version: u32,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub books: Vec<Book>,
}

impl Default for BookshelfStore {
    fn default() -> Self {
        Self {
            version: 2,
            revision: 0,
            updated_at: 0,
            books: Vec::new(),
        }
    }
}

impl BookshelfStore {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn to_meta(&self) -> BookshelfMeta {
        BookshelfMeta {
            revision: self.revision,
            updated_at: self.updated_at,
            books: self.books.clone(),
        }
    }
}

/// 书架读取接口的响应载荷。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BookshelfMeta {
    pub revision: u64,
    pub updated_at: i64,
    pub books: Vec<Book>,
}

/// 读取文件时的兼容壳：旧格式是裸数组，新格式是 `BookshelfStore` 对象。
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum ShelfFile {
    V2(BookshelfStore),
    V1(Vec<Book>),
}
