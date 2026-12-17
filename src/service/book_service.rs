use crate::crawler::{
    fetcher::{fetch, FetchResponse, RequestSpec, StrResponse},
    http_client::HttpClient,
    url_analyzer::analyze_url,
};
use crate::error::error::AppError;
use crate::model::{
    book::Book,
    book_chapter::BookChapter,
    book_source::{BookSource, ExploreKind},
    bookshelf::{BookshelfMeta, BookshelfStore, ShelfFile},
    search::SearchBook,
};
use crate::parser::js::{
    eval_explore_script, eval_js, eval_js_with_bindings, eval_js_with_source_bindings,
    get_js_cookie, with_js_lib,
};
use crate::parser::rule_engine::RuleEngine;
use crate::storage::cache::file_cache::FileCache;
use crate::util::hash::md5_hex;
use crate::util::image_compat::transcode_to_jpeg_if_needed;
use crate::util::text::{normalize_source_url, repair_encoded_url};
use base64::Engine;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;
use tokio::fs;
use tokio::io::AsyncWriteExt;
use tokio::sync::{Mutex as AsyncMutex, RwLock};
use tokio::time::{sleep, Duration, Instant};

/// State for background chapter fetching
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct ChapterPagination {
    pub user_ns: String,
    pub source: BookSource,
    pub toc_url: String,
    pub visited_urls: Vec<String>,
    pub pending_urls: Vec<String>,
    pub seen_chapter_urls: Vec<String>,
    pub next_index: i32,
}

/// 全量备份中的单张封面图片（base64 编码的原始字节）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverImageBackup {
    /// 封面 URL，与书架 book.coverUrl / customCoverUrl 对应，恢复后按 md5(url) 命中缓存。
    pub url: String,
    /// 缓存文件扩展名（真实字节对应的类型，如 jpg/png/webp）。
    pub ext: String,
    /// 原始图片字节的 base64 编码。
    pub content: String,
}

/// 单张封面备份字节上限（2MB 足够任何书籍封面，防异常数据撑爆备份/恢复）。
const MAX_BACKUP_COVER_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone)]
pub struct BookService {
    http: HttpClient,
    parser: RuleEngine,
    cache: FileCache,
    storage_dir: PathBuf,
    source_cookies: Arc<RwLock<HashMap<String, String>>>,
    rate_states: Arc<RwLock<HashMap<String, RateState>>>,
    /// 进程内章节列表缓存：key 为 (user_ns, toc_url)，值为已反序列化的目录 + 文件元数据。
    /// 打开书籍时 load_chapter_list_cache 命中后免于 read_to_string + serde 反序列化整个目录；
    /// 目录缓存文件被覆盖/追加/删除时通过元数据变化或显式失效保持同步。
    chapter_list_cache: Arc<RwLock<HashMap<String, CachedChapterList>>>,
    /// 按用户的书架写锁：同一 users_ns 内的书架读改写串行化，不同用户互不阻塞。
    /// 用 std::sync::Mutex 仅保护取 Arc 的瞬时操作（不跨 await），实际互斥由 tokio Mutex 完成。
    shelf_locks: Arc<std::sync::Mutex<HashMap<String, Arc<AsyncMutex<()>>>>>,
}

#[derive(Clone, Default)]
struct RateState {
    in_flight: bool,
    last_start: Option<Instant>,
    window_starts: Vec<Instant>,
}

/// 章节列表缓存条目：保存已解析的目录 + 文件元数据用于失效检测，Arc 让多次读取共享同一份目录。
#[derive(Clone)]
struct CachedChapterList {
    modified: Option<SystemTime>,
    len: u64,
    chapters: Arc<Vec<BookChapter>>,
}

/// 书架批量写入模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchBooksMode {
    /// 只新增或更新传入书籍，不删除现有书（新书按传入顺序置顶）。
    Upsert,
    /// 按 bookUrl 合并，不删除远端独有书；与 Upsert 的合并规则一致（进度 LWW）。
    Merge,
    /// 全量替换为传入书籍（删除不在列表中的书，并清理其关联缓存）。
    Replace,
}

impl BatchBooksMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            BatchBooksMode::Upsert => "upsert",
            BatchBooksMode::Merge => "merge",
            BatchBooksMode::Replace => "replace",
        }
    }
}

/// 批量写入结果（附带写入后的完整书架，前端可直接同步本地列表）。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchBooksOutcome {
    pub mode: String,
    pub revision: u64,
    pub updated_at: i64,
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub books: Vec<Book>,
}

/// 进度写入输入。
#[derive(Debug, Clone, Default)]
pub struct ProgressUpdate {
    pub index: i32,
    pub position: Option<i32>,
    pub chapter_title: Option<String>,
    pub total_chapter_num: Option<i32>,
    pub latest_chapter_title: Option<String>,
    pub client_updated_at: Option<i64>,
    pub client_id: Option<String>,
}

/// 单本书当前进度快照（响应体）。
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressPayload {
    pub dur_chapter_index: Option<i32>,
    pub dur_chapter_pos: Option<i32>,
    pub dur_chapter_time: Option<i64>,
    pub dur_chapter_title: Option<String>,
    pub progress_client_id: Option<String>,
}

/// 进度写入结果：accepted=false + reason=stale_progress 表示旧进度被忽略（HTTP 仍为 200）。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressOutcome {
    pub accepted: bool,
    pub reason: String,
    pub book_url: String,
    pub revision: u64,
    pub progress: ProgressPayload,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressBatchOutcome {
    pub revision: u64,
    pub results: Vec<ProgressOutcome>,
}

/// 客户端时间戳允许超过服务端当前时间的最大偏差（防设备时钟异常导致永远胜出）。
const PROGRESS_MAX_FUTURE_SKEW_MS: i64 = 5 * 60_000;

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BookSourceAvailability {
    pub book_source_url: String,
    pub book_source_name: String,
    pub valid: bool,
    pub search_ok: bool,
    pub explore_ok: bool,
    pub keyword: String,
    pub explore_url: Option<String>,
    pub search_error: Option<String>,
    pub explore_error: Option<String>,
}

impl BookService {
    pub fn new(http: HttpClient, parser: RuleEngine, cache: FileCache, storage_dir: &str) -> Self {
        let storage_dir = PathBuf::from(storage_dir);
        let cookies_path = storage_dir.join("source_cookies.json");
        let initial_cookies: HashMap<String, String> = std::fs::read_to_string(&cookies_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();

        Self {
            http,
            parser,
            cache,
            storage_dir,
            source_cookies: Arc::new(RwLock::new(initial_cookies)),
            rate_states: Arc::new(RwLock::new(HashMap::new())),
            chapter_list_cache: Arc::new(RwLock::new(HashMap::new())),
            shelf_locks: Arc::new(std::sync::Mutex::new(HashMap::new())),
        }
    }

    fn shelf_lock(&self, user_ns: &str) -> Arc<AsyncMutex<()>> {
        let mut map = self
            .shelf_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.entry(user_ns.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    pub fn http_client(&self) -> &reqwest::Client {
        self.http.client()
    }

    fn source_cookie_key(&self, user_ns: &str, source_url: &str) -> String {
        format!("{}::{}", user_ns, cookie_domain(source_url))
    }

    async fn apply_source_cookie(
        &self,
        user_ns: &str,
        source: &BookSource,
        headers: &mut Vec<(String, String)>,
    ) {
        let key = self.source_cookie_key(user_ns, &source.book_source_url);
        if let Some(cookie) = self.source_cookies.read().await.get(&key).cloned() {
            if !headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("cookie"))
            {
                headers.push(("Cookie".to_string(), cookie));
            }
        }
    }

    fn cookies_file_path(&self) -> PathBuf {
        self.storage_dir.join("source_cookies.json")
    }

    async fn persist_source_cookies(&self) {
        let path = self.cookies_file_path();
        if let Some(parent) = path.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        let map = self.source_cookies.read().await.clone();
        if let Ok(json_str) = serde_json::to_string_pretty(&map) {
            let _ = tokio::fs::write(&path, json_str).await;
        }
    }

    pub async fn set_source_cookie(&self, user_ns: &str, source_url: &str, cookie: &str) {
        let cookie = cookie.trim();
        if cookie.is_empty() {
            return;
        }
        let key = self.source_cookie_key(user_ns, source_url);
        self.source_cookies
            .write()
            .await
            .insert(key, cookie.to_string());
        self.persist_source_cookies().await;
    }

    pub async fn clear_source_cookie(&self, user_ns: &str, source_url: &str) {
        let key = self.source_cookie_key(user_ns, source_url);
        self.source_cookies.write().await.remove(&key);
        self.persist_source_cookies().await;
    }

    async fn fetch_source_url(
        &self,
        user_ns: &str,
        source: &BookSource,
        url_rule: &str,
        base_url: &str,
    ) -> Result<FetchResponse, AppError> {
        let mut spec = analyze_url(url_rule, "", 1, base_url, source)?;
        self.apply_source_cookie(user_ns, source, &mut spec.headers)
            .await;
        let res = self.fetch_with_rate(source, spec).await?;
        Ok(apply_login_check_js(source, res))
    }

    async fn fetch_with_rate(
        &self,
        source: &BookSource,
        spec: RequestSpec,
    ) -> anyhow::Result<FetchResponse> {
        self.wait_for_rate(source).await;
        let result = fetch(&self.http, spec).await;
        self.finish_rate(source).await;
        result
    }

    async fn wait_for_rate(&self, source: &BookSource) {
        let Some(rate) = source.concurrent_rate.as_deref().map(str::trim) else {
            return;
        };
        if rate.is_empty() || rate == "0" {
            return;
        }
        if let Some((limit, window_ms)) = parse_window_rate(rate) {
            self.wait_for_window_rate(&source.book_source_url, limit, window_ms)
                .await;
            return;
        }
        let Ok(delay_ms) = rate.parse::<u64>() else {
            return;
        };
        self.wait_for_serial_rate(&source.book_source_url, delay_ms)
            .await;
    }

    async fn wait_for_serial_rate(&self, source_key: &str, delay_ms: u64) {
        let delay = Duration::from_millis(delay_ms);
        loop {
            let wait = {
                let mut states = self.rate_states.write().await;
                let state = states.entry(source_key.to_string()).or_default();
                let now = Instant::now();
                if state.in_flight {
                    delay
                } else if let Some(last_start) = state.last_start {
                    let elapsed = now.saturating_duration_since(last_start);
                    if elapsed < delay {
                        delay - elapsed
                    } else {
                        state.in_flight = true;
                        state.last_start = Some(now);
                        return;
                    }
                } else {
                    state.in_flight = true;
                    state.last_start = Some(now);
                    return;
                }
            };
            sleep(wait).await;
        }
    }

    async fn wait_for_window_rate(&self, source_key: &str, limit: usize, window_ms: u64) {
        if limit == 0 || window_ms == 0 {
            return;
        }
        let window = Duration::from_millis(window_ms);
        loop {
            let wait = {
                let mut states = self.rate_states.write().await;
                let state = states.entry(source_key.to_string()).or_default();
                let now = Instant::now();
                state
                    .window_starts
                    .retain(|start| now.saturating_duration_since(*start) <= window);
                if state.window_starts.len() >= limit {
                    state
                        .window_starts
                        .first()
                        .map(|start| window.saturating_sub(now.saturating_duration_since(*start)))
                        .unwrap_or(window)
                } else {
                    state.window_starts.push(now);
                    return;
                }
            };
            sleep(wait).await;
        }
    }

    async fn finish_rate(&self, source: &BookSource) {
        let mut states = self.rate_states.write().await;
        if let Some(state) = states.get_mut(&source.book_source_url) {
            state.in_flight = false;
        }
    }

    pub async fn search_book(
        &self,
        user_ns: &str,
        source: &BookSource,
        key: &str,
        page: i32,
    ) -> Result<Vec<SearchBook>, AppError> {
        let search_url = source
            .search_url
            .clone()
            .ok_or_else(|| AppError::BadRequest("missing search_url".to_string()))?;
        tracing::info!(
            "searching book from {}: key={}, page={}, url={}",
            source.book_source_name,
            key,
            page,
            search_url
        );
        let mut spec = analyze_url(&search_url, key, page, &source.book_source_url, source)
            .map_err(|e| {
                tracing::error!("analyze_url failed: {:?}", e);
                e
            })?;

        self.apply_source_cookie(user_ns, source, &mut spec.headers)
            .await;

        tracing::debug!("search_book fetched spec: {:?}", spec);
        let res = self.fetch_with_rate(source, spec).await.map_err(|e| {
            tracing::error!("fetch failed: {:?}", e);
            e
        })?;
        let res = apply_login_check_js(source, res);
        tracing::debug!("fetch success, body length: {}", res.body.len());
        let books = self.parser.search_books(source, &res.body, &res.url);
        tracing::info!("found {} books", books.len());
        Ok(books)
    }

    pub async fn explore_book(
        &self,
        user_ns: &str,
        source: &BookSource,
        rule_find_url: &str,
        page: i32,
        variables: Option<&std::collections::HashMap<String, String>>,
    ) -> Result<Vec<SearchBook>, AppError> {
        if rule_find_url.trim().is_empty() {
            return Err(AppError::BadRequest("ruleFindUrl required".to_string()));
        }

        // 发现页筛选变量（线路/类型/频道/平台等）必须在解析 URL 的 JS 里生效，
        // 否则书源拿不到当前选项，会返回默认榜单而非用户选中的榜单。
        let mut spec = crate::parser::js::with_js_source_variables(variables, || {
            analyze_url(rule_find_url, "", page, &source.book_source_url, source)
        })?;

        self.apply_source_cookie(user_ns, source, &mut spec.headers)
            .await;

        let res = apply_login_check_js(source, self.fetch_with_rate(source, spec).await?);
        Ok(crate::parser::js::with_js_source_variables(variables, || {
            self.parser.explore_books(source, &res.body, &res.url)
        }))
    }

    pub fn explore_kinds(&self, source: &BookSource) -> Result<Vec<ExploreKind>, AppError> {
        parse_explore_kinds(source, None)
    }

    /// 带筛选变量的发现页控件解析：
    /// 发现页脚本会依据当前选中的线路/类型/频道/平台返回不同榜单，
    /// 因此这里需要把变量注入 JS 环境后再执行。
    pub fn explore_kinds_with_variables(
        &self,
        source: &BookSource,
        variables: Option<&std::collections::HashMap<String, String>>,
    ) -> Result<Vec<ExploreKind>, AppError> {
        parse_explore_kinds(source, variables)
    }

    pub async fn test_book_source_availability(
        &self,
        user_ns: &str,
        source: &BookSource,
        keyword: Option<&str>,
    ) -> BookSourceAvailability {
        let keyword = keyword
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or_else(|| {
                source
                    .rule_search
                    .as_ref()
                    .and_then(|rule| rule.check_key_word.as_deref())
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
            })
            .unwrap_or("斗破苍穹")
            .to_string();

        let (search_ok, search_error) = if source
            .search_url
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
            && source.rule_search.is_some()
        {
            match self.search_book(user_ns, source, &keyword, 1).await {
                Ok(books) => (!books.is_empty(), None),
                Err(err) => (false, Some(format!("{err:?}"))),
            }
        } else {
            (false, Some("missing searchUrl or ruleSearch".to_string()))
        };

        let explore_url = self.explore_kinds(source).ok().and_then(|kinds| {
            kinds
                .into_iter()
                .filter_map(|kind| kind.url)
                .map(|url| url.trim().to_string())
                .find(|url| !url.is_empty())
        });
        let (explore_ok, explore_error) = if let Some(url) = explore_url.as_deref() {
            match self.explore_book(user_ns, source, url, 1, None).await {
                Ok(books) => (!books.is_empty(), None),
                Err(err) => (false, Some(format!("{err:?}"))),
            }
        } else {
            (false, Some("missing explore category url".to_string()))
        };

        BookSourceAvailability {
            book_source_url: source.book_source_url.clone(),
            book_source_name: source.book_source_name.clone(),
            valid: search_ok || explore_ok,
            search_ok,
            explore_ok,
            keyword,
            explore_url,
            search_error,
            explore_error,
        }
    }

    pub async fn login_book_source(
        &self,
        user_ns: &str,
        source: &BookSource,
        username: Option<&str>,
        password: Option<&str>,
    ) -> Result<serde_json::Value, AppError> {
        let login_url = source
            .login_url
            .clone()
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| AppError::BadRequest("missing loginUrl".to_string()))?;

        if is_js_login_url(&login_url) {
            let username = username
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| AppError::BadRequest("该书源需要输入账号/邮箱".to_string()))?;
            let password = password
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| AppError::BadRequest("该书源需要输入密码".to_string()))?;

            let mut bindings = HashMap::new();
            bindings.insert(
                "result".to_string(),
                serde_json::json!({"邮箱": username, "用户名": username, "账号": username, "密码": password}),
            );
            let script = format!(
                "{}\n;typeof login === 'function' ? login.call(globalThis, true) : ''",
                strip_js_wrapper(&login_url)
            );
            let output = with_js_lib(source.js_lib.as_deref(), || {
                eval_js_with_source_bindings(
                    &script,
                    "",
                    &source.book_source_url,
                    &source.book_source_url,
                    &bindings,
                )
            })
            .map_err(|e| AppError::BadRequest(format!("JS 登录执行失败: {e}")))?;
            let cookie = get_js_cookie(None).or_else(|| get_js_cookie(Some(&source.book_source_url)));
            let cookie = cookie.filter(|v| !v.trim().is_empty());
            if let Some(cookie) = cookie.as_deref() {
                self.set_source_cookie(user_ns, &source.book_source_url, cookie).await;
            } else {
                return Ok(serde_json::json!({
                    "success": false,
                    "message": "登录脚本未生成 Cookie",
                    "result": output,
                }));
            }
            return Ok(serde_json::json!({
                "success": true,
                "message": "登录成功",
                "cookie": cookie,
                "result": output,
            }));
        }

        let spec = analyze_url(&login_url, "", 1, &source.book_source_url, source)?;

        let res = self.fetch_with_rate(source, spec).await?;
        let check_result = if let Some(login_check_js) = source
            .login_check_js
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            Some(with_js_lib(source.js_lib.as_deref(), || {
                eval_js(login_check_js, &res.body, &res.url).unwrap_or_default()
            }))
        } else {
            None
        };

        Ok(serde_json::json!({
            "success": true,
            "status": res.status,
            "url": res.url,
            "checkResult": check_result,
            "bodyPreview": res.body.chars().take(500).collect::<String>(),
            "bodyHtml": res.body
        }))
    }

    pub async fn get_book_info(
        &self,
        user_ns: &str,
        source: &BookSource,
        book_url: &str,
    ) -> Result<Book, AppError> {
        let res = self
            .fetch_source_url(user_ns, source, book_url, &source.book_source_url)
            .await?;
        Ok(self.parser.book_info(source, &res.body, &res.url, book_url))
    }

    pub async fn get_chapter_list(
        &self,
        user_ns: &str,
        source: &BookSource,
        toc_url: &str,
    ) -> Result<Vec<BookChapter>, AppError> {
        self.get_chapter_list_with_cache(user_ns, source, toc_url, false)
            .await
    }

    pub async fn get_chapter_list_with_cache(
        &self,
        user_ns: &str,
        source: &BookSource,
        toc_url: &str,
        force_refresh: bool,
    ) -> Result<Vec<BookChapter>, AppError> {
        // Check cache first (unless force refresh)
        if !force_refresh {
            if let Ok(Some(cached)) = self.load_chapter_list_cache(user_ns, toc_url).await {
                if !cached.is_empty() {
                    return Ok(cached);
                }
            }
        }
        let (chapters, _) = self
            .get_chapter_list_with_pagination(user_ns, source, toc_url)
            .await?;
        // Save to cache
        let _ = self
            .save_chapter_list_cache(user_ns, toc_url, &chapters)
            .await;
        Ok(chapters)
    }

    /// Get first page of chapters and pagination info for background fetching
    pub async fn get_chapter_list_first_page(
        &self,
        user_ns: &str,
        source: &BookSource,
        toc_url: &str,
    ) -> Result<(Vec<BookChapter>, ChapterPagination), AppError> {
        let res = self
            .fetch_source_url(user_ns, source, toc_url, &source.book_source_url)
            .await?;
        let (chapters, next_urls) = self.parser.chapter_list(source, &res.body, &res.url);

        let mut chapter_index = 0i32;
        let mut result = Vec::new();
        for mut ch in chapters {
            ch.index = chapter_index;
            chapter_index += 1;
            result.push(ch);
        }

        // The actual URL we fetched (after redirects) should be considered visited
        let actual_visited_url = res.url.clone();

        // Get chapter URLs from first page for deduplication
        let first_page_chapter_urls: std::collections::HashSet<String> =
            result.iter().map(|c| c.url.clone()).collect();

        // Filter out already visited URLs and the current page URL from pending_urls
        // Also filter out URLs that point to the same page (same path but different domain)
        let pending_urls: Vec<String> = next_urls
            .into_iter()
            .filter(|u| {
                // Filter out exact matches
                if u == &actual_visited_url || u == toc_url {
                    return false;
                }
                // Filter out URLs with the same path but different domain
                // This handles cases like m.22biqu.com vs m.22biqu.net
                if let (Ok(parsed_u), Ok(parsed_visited)) =
                    (url::Url::parse(u), url::Url::parse(&actual_visited_url))
                {
                    if parsed_u.path() == parsed_visited.path() {
                        return false;
                    }
                }
                true
            })
            .collect();

        let pagination = ChapterPagination {
            user_ns: user_ns.to_string(),
            source: source.clone(),
            toc_url: toc_url.to_string(),
            visited_urls: vec![toc_url.to_string(), actual_visited_url],
            pending_urls,
            seen_chapter_urls: first_page_chapter_urls.iter().cloned().collect(),
            next_index: chapter_index,
        };

        Ok((result, pagination))
    }

    /// Continue fetching remaining chapters from pagination state
    pub async fn fetch_remaining_chapters(
        &self,
        pagination: ChapterPagination,
    ) -> Result<Vec<BookChapter>, AppError> {
        let mut all_chapters = Vec::new();
        let mut visited_page_urls: std::collections::HashSet<String> =
            pagination.visited_urls.iter().cloned().collect();
        let mut seen_chapter_urls: std::collections::HashSet<String> =
            pagination.seen_chapter_urls.iter().cloned().collect();
        let mut chapter_index = pagination.next_index;

        let pending_urls: Vec<String> = pagination
            .pending_urls
            .into_iter()
            .filter(|u| !visited_page_urls.contains(u))
            .collect();

        if pending_urls.len() > 1 {
            // Multiple URLs from option dropdown - fetch all pages
            for url in pending_urls {
                if visited_page_urls.contains(&url) {
                    continue;
                }
                visited_page_urls.insert(url.clone());

                let res = self
                    .fetch_source_url(
                        &pagination.user_ns,
                        &pagination.source,
                        &url,
                        &pagination.source.book_source_url,
                    )
                    .await?;
                let (chapters, _) =
                    self.parser
                        .chapter_list(&pagination.source, &res.body, &res.url);

                // Check if this page is a duplicate (all chapters already seen)
                // This handles cases where the first page URL differs from toc_url (e.g., different domain)
                let all_seen = chapters
                    .iter()
                    .all(|ch| seen_chapter_urls.contains(&ch.url));
                if all_seen && !chapters.is_empty() {
                    tracing::debug!("Skipping duplicate page: {}", url);
                    continue;
                }

                for ch in chapters {
                    if seen_chapter_urls.contains(&ch.url) {
                        continue;
                    }
                    seen_chapter_urls.insert(ch.url.clone());

                    all_chapters.push(BookChapter {
                        title: ch.title,
                        url: ch.url,
                        index: chapter_index,
                        ..Default::default()
                    });
                    chapter_index += 1;
                }
            }
        } else if pending_urls.len() == 1 {
            // Single next page link - follow sequentially
            let mut current_url = pending_urls[0].clone();
            loop {
                if visited_page_urls.contains(&current_url) {
                    break;
                }
                visited_page_urls.insert(current_url.clone());

                let res = self
                    .fetch_source_url(
                        &pagination.user_ns,
                        &pagination.source,
                        &current_url,
                        &pagination.source.book_source_url,
                    )
                    .await?;
                let (chapters, next_urls) =
                    self.parser
                        .chapter_list(&pagination.source, &res.body, &res.url);

                // Check if this page is a duplicate
                let all_seen = chapters
                    .iter()
                    .all(|ch| seen_chapter_urls.contains(&ch.url));
                if all_seen && !chapters.is_empty() {
                    tracing::debug!("Skipping duplicate page: {}", current_url);
                    break; // Stop following pagination if we hit a duplicate page
                }

                for ch in chapters {
                    if seen_chapter_urls.contains(&ch.url) {
                        continue;
                    }
                    seen_chapter_urls.insert(ch.url.clone());

                    all_chapters.push(BookChapter {
                        title: ch.title,
                        url: ch.url,
                        index: chapter_index,
                        ..Default::default()
                    });
                    chapter_index += 1;
                }

                // Get next page
                let next = next_urls
                    .into_iter()
                    .find(|u| !visited_page_urls.contains(u));
                match next {
                    Some(url) if !url.is_empty() => current_url = url,
                    _ => break,
                }
            }
        }

        Ok(all_chapters)
    }

    async fn get_chapter_list_with_pagination(
        &self,
        user_ns: &str,
        source: &BookSource,
        toc_url: &str,
    ) -> Result<(Vec<BookChapter>, Vec<String>), AppError> {
        let mut all_chapters = Vec::new();
        let mut visited_page_urls = std::collections::HashSet::new();
        let mut seen_chapter_urls = std::collections::HashSet::new();
        let mut chapter_index = 0i32;

        // Fetch first page
        let res = self
            .fetch_source_url(user_ns, source, toc_url, &source.book_source_url)
            .await?;
        let (chapters, next_urls) = self.parser.chapter_list(source, &res.body, &res.url);

        visited_page_urls.insert(toc_url.to_string());

        // Add first page chapters with deduplication
        for ch in chapters {
            if seen_chapter_urls.contains(&ch.url) {
                continue;
            }
            seen_chapter_urls.insert(ch.url.clone());
            all_chapters.push(BookChapter {
                title: ch.title,
                url: ch.url,
                index: chapter_index,
                ..Default::default()
            });
            chapter_index += 1;
        }

        // Determine how to handle pagination
        // Filter out already visited URLs
        let pending_urls: Vec<String> = next_urls
            .into_iter()
            .filter(|u| !visited_page_urls.contains(u))
            .collect();

        if pending_urls.len() > 1 {
            // Multiple URLs from option dropdown - fetch all pages
            for url in pending_urls {
                if visited_page_urls.contains(&url) {
                    continue;
                }
                visited_page_urls.insert(url.clone());

                let res = self
                    .fetch_source_url(user_ns, source, &url, &source.book_source_url)
                    .await?;
                let (chapters, _) = self.parser.chapter_list(source, &res.body, &res.url);

                for ch in chapters {
                    if seen_chapter_urls.contains(&ch.url) {
                        continue;
                    }
                    seen_chapter_urls.insert(ch.url.clone());
                    all_chapters.push(BookChapter {
                        title: ch.title,
                        url: ch.url,
                        index: chapter_index,
                        ..Default::default()
                    });
                    chapter_index += 1;
                }
            }
        } else if pending_urls.len() == 1 {
            // Single next page link - follow sequentially
            let mut current_url = pending_urls[0].clone();
            loop {
                if visited_page_urls.contains(&current_url) {
                    break;
                }
                visited_page_urls.insert(current_url.clone());

                let res = self
                    .fetch_source_url(user_ns, source, &current_url, &source.book_source_url)
                    .await?;
                let (chapters, next_urls) = self.parser.chapter_list(source, &res.body, &res.url);

                for ch in chapters {
                    if seen_chapter_urls.contains(&ch.url) {
                        continue;
                    }
                    seen_chapter_urls.insert(ch.url.clone());
                    all_chapters.push(BookChapter {
                        title: ch.title,
                        url: ch.url,
                        index: chapter_index,
                        ..Default::default()
                    });
                    chapter_index += 1;
                }

                // Get next page
                let next = next_urls
                    .into_iter()
                    .find(|u| !visited_page_urls.contains(u));
                match next {
                    Some(url) if !url.is_empty() => current_url = url,
                    _ => break,
                }
            }
        }

        Ok((all_chapters, visited_page_urls.into_iter().collect()))
    }

    /// 联网抓取正文并回写服务端缓存（保留旧签名，供后台缓存任务与测试直接调用）。
    /// 正常阅读请改用 `get_content_with_cache`，它在非强制刷新时优先命中服务端缓存。
    pub async fn get_content(
        &self,
        user_ns: &str,
        book_url: &str,
        source: &BookSource,
        chapter_url: &str,
    ) -> Result<String, AppError> {
        self.get_content_inner(user_ns, book_url, source, chapter_url)
            .await
    }

    /// 阅读链路统一入口：非强制刷新时优先读取服务端缓存（命中即秒开），
    /// 未命中或强制刷新时才联网抓取；联网成功后总会回写缓存。
    ///
    /// - `force_refresh = false`（正常打开/翻章）：命中已缓存章节直接返回，避免每次联网等待；
    /// - `force_refresh = true`（手动刷新/换源）：跳过缓存联网取最新正文，调用方会先删缓存。
    pub async fn get_content_with_cache(
        &self,
        user_ns: &str,
        book_url: &str,
        source: &BookSource,
        chapter_url: &str,
        force_refresh: bool,
    ) -> Result<String, AppError> {
        let book_key = md5_hex(book_url);
        if !force_refresh {
            if let Ok(Some(cached)) = self.cache.get(user_ns, &book_key, chapter_url).await {
                if !cached.is_empty() {
                    tracing::debug!(
                        "get_content_with_cache server cache hit for {}, len={}",
                        chapter_url,
                        cached.len()
                    );
                    return Ok(cached);
                }
            }
        }
        self.get_content_inner(user_ns, book_url, source, chapter_url)
            .await
    }

    async fn get_content_inner(
        &self,
        user_ns: &str,
        book_url: &str,
        source: &BookSource,
        chapter_url: &str,
    ) -> Result<String, AppError> {
        let book_key = md5_hex(book_url);
        tracing::debug!(
            "get_content called, chapter_url={}, book_key={}",
            chapter_url,
            book_key
        );

        // 联网优先取最新正文；仅当联网失败或解析结果为空时，回退读取服务端已缓存章节。
        // 这样正文始终保持最新，同时在书源失效 / 断网 / 站点反爬时，之前「缓存到服务端」
        // 的章节仍可正常阅读，而不是白屏。强制刷新（refresh=1）由调用方先删缓存，
        // 因此这里读到的缓存只会是「非强制刷新」场景下的旧内容，不影响刷新语义。
        let mut all_content = String::new();
        let mut visited_urls = std::collections::HashSet::new();
        let mut current_url = chapter_url.to_string();
        let mut fetch_error: Option<AppError> = None;

        // Follow pagination to get all content pages
        loop {
            if visited_urls.contains(&current_url) {
                tracing::debug!("get_content detected loop, breaking");
                break;
            }
            visited_urls.insert(current_url.clone());

            tracing::debug!("get_content fetching: {}", current_url);
            let res = match self
                .fetch_source_url(user_ns, source, &current_url, &source.book_source_url)
                .await
            {
                Ok(res) => res,
                Err(err) => {
                    // 记下错误，稍后统一尝试缓存兜底；不再在此处直接返回。
                    tracing::warn!(
                        "get_content fetch failed for {}: {:?}; will try server cache fallback",
                        current_url,
                        err
                    );
                    fetch_error = Some(err);
                    break;
                }
            };
            tracing::debug!("get_content fetch done, body len={}", res.body.len());
            let content = self.parser.content(source, &res.body, &res.url);
            tracing::debug!("get_content parsed content len={}", content.len());

            if !content.is_empty() {
                if !all_content.is_empty() {
                    all_content.push('\n');
                }
                all_content.push_str(&content);
            }

            // Check for next page
            if let Some(next_url) = self.parser.next_content_url(source, &res.body, &res.url) {
                tracing::debug!("get_content found next_url: {}", next_url);
                if should_follow_content_page(chapter_url, &current_url, &next_url) {
                    current_url = next_url;
                } else {
                    tracing::debug!("get_content next_url appears to be next chapter, stopping");
                    break;
                }
            } else {
                tracing::debug!("get_content no more pages");
                break;
            }
        }

        tracing::debug!("get_content final network content len={}", all_content.len());
        if !all_content.is_empty() {
            let _ = self
                .cache
                .put(user_ns, &book_key, chapter_url, &all_content)
                .await;
            return Ok(all_content);
        }

        // 联网拿不到有效正文（请求失败或解析为空）：回退读取服务端缓存，避免白屏。
        if let Ok(Some(cached)) = self.cache.get(user_ns, &book_key, chapter_url).await {
            if !cached.is_empty() {
                tracing::info!(
                    "get_content falling back to server cache for {}, len={}",
                    chapter_url,
                    cached.len()
                );
                return Ok(cached);
            }
        }

        // 没有可用缓存：若联网有明确错误则原样抛出，否则返回空正文（保持旧行为）。
        if let Some(err) = fetch_error {
            return Err(err);
        }
        Ok(all_content)
    }

    /// Delete all chapter content cache for a book
    pub async fn delete_book_cache(&self, user_ns: &str, book_url: &str) -> Result<bool, AppError> {
        let book_key = md5_hex(book_url);
        self.cache
            .remove_book(user_ns, &book_key)
            .await
            .map_err(|e| AppError::Internal(e.into()))
    }

    /// Check if a specific chapter is cached
    pub async fn is_chapter_cached(
        &self,
        user_ns: &str,
        book_url: &str,
        chapter_url: &str,
    ) -> bool {
        let book_key = md5_hex(book_url);
        self.cache.exists(user_ns, &book_key, chapter_url).await
    }

    pub async fn chapter_list_cache_exists(&self, user_ns: &str, toc_url: &str) -> bool {
        let path = self.chapter_list_cache_path(user_ns, toc_url);
        path.exists()
    }

    pub async fn get_bookshelf_meta(&self, user_ns: &str) -> Result<BookshelfMeta, AppError> {
        let shelf = self.read_shelf_unlocked(user_ns).await?;
        Ok(shelf.to_meta())
    }

    pub async fn get_bookshelf(&self, user_ns: &str) -> Result<Vec<Book>, AppError> {
        Ok(self.read_shelf_unlocked(user_ns).await?.books)
    }

    pub async fn get_bookshelf_revision(&self, user_ns: &str) -> Result<u64, AppError> {
        Ok(self.read_shelf_unlocked(user_ns).await?.revision)
    }

    pub async fn get_shelf_book(
        &self,
        user_ns: &str,
        book_url: &str,
    ) -> Result<Option<Book>, AppError> {
        let list = self.read_bookshelf(user_ns).await?;
        Ok(list.into_iter().find(|b| b.book_url == book_url))
    }

    /// Find book by chapter URL (chapter URL typically shares domain with book URL)
    pub async fn get_shelf_book_by_chapter(
        &self,
        user_ns: &str,
        chapter_url: &str,
    ) -> Result<Option<Book>, AppError> {
        let list = self.read_bookshelf(user_ns).await?;

        // Extract domain from chapter_url
        let chapter_domain = url::Url::parse(chapter_url)
            .ok()
            .and_then(|u| u.host_str().map(|h| h.to_string()));

        for book in list {
            // Check if chapter URL starts with book URL (common pattern)
            if chapter_url.starts_with(&book.book_url) {
                return Ok(Some(book));
            }

            // Check if they share the same domain
            if let (Some(ref ch_domain), Ok(book_url_parsed)) =
                (&chapter_domain, url::Url::parse(&book.book_url))
            {
                if let Some(book_domain) = book_url_parsed.host_str() {
                    if ch_domain == book_domain {
                        // Check if chapter URL path contains book URL path prefix
                        if let (Ok(ch_parsed), Ok(b_parsed)) = (
                            url::Url::parse(chapter_url),
                            url::Url::parse(&book.book_url),
                        ) {
                            let ch_path = ch_parsed.path();
                            let b_path = b_parsed.path();
                            // Check if paths share a common prefix (e.g., /biqu104/)
                            if ch_path.starts_with(b_path.trim_end_matches('/'))
                                || b_path
                                    .trim_end_matches('/')
                                    .starts_with(ch_path.trim_end_matches('/'))
                            {
                                return Ok(Some(book));
                            }
                        }
                    }
                }
            }
        }
        Ok(None)
    }

    /// Find book by name and author (for cases where book_url might differ)
    pub async fn find_shelf_book_by_name_author(
        &self,
        user_ns: &str,
        name: &str,
        author: &str,
    ) -> Result<Option<Book>, AppError> {
        let list = self.read_bookshelf(user_ns).await?;
        Ok(list
            .into_iter()
            .find(|b| b.name.trim() == name.trim() && b.author.trim() == author.trim()))
    }

    pub async fn save_book(&self, user_ns: &str, mut book: Book) -> Result<Book, AppError> {
        sanitize_book_urls(&mut book);
        sanitize_book_display(&mut book);
        normalize_book_times(&mut book);
        validate_book_for_save(&book)?;

        let shelf_lock = self.shelf_lock(user_ns);
        let _guard = shelf_lock.lock().await;
        let mut shelf = self.read_shelf_unlocked(user_ns).await?;
        let now = crate::util::time::now_ms();
        let exist_idx = shelf
            .books
            .iter()
            .position(|b| books_match_for_save(b, &book));

        if let Some(i) = exist_idx {
            let exist = shelf.books[i].clone();
            merge_book_on_save(&exist, &mut book);
            book.updated_at = Some(now);
            shelf.books[i] = book.clone();
        } else {
            // 新书置顶：与前端「新加入的书排最前」语义对齐，使所有前端走单本保存时行为一致。
            book.updated_at = Some(now);
            shelf.books.insert(0, book.clone());
        }

        self.write_shelf_unlocked(user_ns, &mut shelf, true).await?;
        Ok(book)
    }

    /// 换源：把旧书（按 old_book_url 定位）原位替换为新书，一次加锁完成，不产生中间态。
    pub async fn replace_book(
        &self,
        user_ns: &str,
        old_book_url: &str,
        mut updated: Book,
    ) -> Result<Book, AppError> {
        sanitize_book_urls(&mut updated);
        sanitize_book_display(&mut updated);
        normalize_book_times(&mut updated);
        validate_book_for_save(&updated)?;

        let shelf_lock = self.shelf_lock(user_ns);
        let _guard = shelf_lock.lock().await;
        let mut shelf = self.read_shelf_unlocked(user_ns).await?;
        let now = crate::util::time::now_ms();
        if let Some(idx) = shelf
            .books
            .iter()
            .position(|b| b.book_url == old_book_url)
        {
            let old = shelf.books[idx].clone();
            merge_book_on_save(&old, &mut updated);
            updated.updated_at = Some(now);
            shelf.books[idx] = updated.clone();
        } else {
            updated.updated_at = Some(now);
            shelf.books.insert(0, updated.clone());
        }
        self.write_shelf_unlocked(user_ns, &mut shelf, true).await?;
        Ok(updated)
    }

    /// 全量替换（保留旧 saveBooks 语义），必须携带期望 revision；不匹配返回 409 冲突（data 为最新书架）。
    pub async fn save_books_expected(
        &self,
        user_ns: &str,
        books: Vec<Book>,
        expected_revision: u64,
    ) -> Result<(Vec<Book>, u64), AppError> {
        let mut normalized = Vec::with_capacity(books.len());
        for mut book in books {
            sanitize_book_urls(&mut book);
            sanitize_book_display(&mut book);
            normalize_book_times(&mut book);
            validate_book_for_save(&book)?;
            normalized.push(book);
        }
        let shelf_lock = self.shelf_lock(user_ns);
        let _guard = shelf_lock.lock().await;
        let mut shelf = self.read_shelf_unlocked(user_ns).await?;
        if shelf.revision != expected_revision {
            return Err(conflict_err(&shelf));
        }
        let now = crate::util::time::now_ms();
        for book in &mut normalized {
            book.updated_at = Some(now);
        }
        shelf.books = normalized.clone();
        self.write_shelf_unlocked(user_ns, &mut shelf, true).await?;
        Ok((normalized, shelf.revision))
    }

    /// 书架批量写入：upsert / merge（不删除现有书，按 bookUrl 合并且进度走 LWW）/ replace（全量替换）。
    pub async fn batch_save_books(
        &self,
        user_ns: &str,
        mode: BatchBooksMode,
        books: Vec<Book>,
        expected_revision: Option<u64>,
    ) -> Result<BatchBooksOutcome, AppError> {
        let mut normalized = Vec::with_capacity(books.len());
        for mut book in books {
            sanitize_book_urls(&mut book);
            sanitize_book_display(&mut book);
            normalize_book_times(&mut book);
            validate_book_for_save(&book)?;
            normalized.push(book);
        }
        let shelf_lock = self.shelf_lock(user_ns);
        let guard = shelf_lock.lock().await;
        let mut shelf = self.read_shelf_unlocked(user_ns).await?;
        if let Some(expected) = expected_revision {
            if shelf.revision != expected {
                return Err(conflict_err(&shelf));
            }
        }
        let now = crate::util::time::now_ms();
        let mut removed_books: Vec<Book> = Vec::new();
        let (added, updated) = match mode {
            BatchBooksMode::Replace => {
                let new_keys: HashSet<String> = normalized
                    .iter()
                    .map(|b| format!("{}::{}", b.book_url, b.origin))
                    .collect();
                removed_books = shelf
                    .books
                    .iter()
                    .filter(|b| !new_keys.contains(&format!("{}::{}", b.book_url, b.origin)))
                    .cloned()
                    .collect();
                let count = normalized.len();
                for book in &mut normalized {
                    book.updated_at = Some(now);
                }
                shelf.books = normalized.clone();
                (count, 0usize)
            }
            BatchBooksMode::Upsert | BatchBooksMode::Merge => {
                let mut added = 0usize;
                let mut updated = 0usize;
                let mut new_books: Vec<Book> = Vec::new();
                for mut incoming in normalized {
                    if let Some(i) = shelf
                        .books
                        .iter()
                        .position(|b| books_match_for_save(b, &incoming))
                    {
                        let exist = shelf.books[i].clone();
                        merge_book_on_save(&exist, &mut incoming);
                        incoming.updated_at = Some(now);
                        shelf.books[i] = incoming;
                        updated += 1;
                    } else if let Some(pos) =
                        new_books.iter().position(|b| books_match_for_save(b, &incoming))
                    {
                        let exist = new_books[pos].clone();
                        merge_book_on_save(&exist, &mut incoming);
                        incoming.updated_at = Some(now);
                        new_books[pos] = incoming;
                        updated += 1;
                    } else {
                        incoming.updated_at = Some(now);
                        new_books.push(incoming);
                        added += 1;
                    }
                }
                if !new_books.is_empty() {
                    let mut combined = new_books;
                    combined.extend(std::mem::take(&mut shelf.books));
                    shelf.books = combined;
                }
                (added, updated)
            }
        };
        self.write_shelf_unlocked(user_ns, &mut shelf, true).await?;
        drop(guard);
        for removed_book in &removed_books {
            let _ = self.clear_book_related_cache(user_ns, removed_book).await;
        }
        Ok(BatchBooksOutcome {
            mode: mode.as_str().to_string(),
            revision: shelf.revision,
            updated_at: shelf.updated_at,
            added,
            updated,
            removed: removed_books.len(),
            books: shelf.books.clone(),
        })
    }

    /// 书架排序：book_urls 给出优先顺序，未列出的书保持原相对顺序排在后面。
    pub async fn reorder_books(
        &self,
        user_ns: &str,
        book_urls: &[String],
        expected_revision: Option<u64>,
    ) -> Result<BookshelfMeta, AppError> {
        let shelf_lock = self.shelf_lock(user_ns);
        let _guard = shelf_lock.lock().await;
        let mut shelf = self.read_shelf_unlocked(user_ns).await?;
        if let Some(expected) = expected_revision {
            if shelf.revision != expected {
                return Err(conflict_err(&shelf));
            }
        }
        let mut remaining = std::mem::take(&mut shelf.books);
        let mut ordered: Vec<Book> = Vec::with_capacity(remaining.len());
        for url in book_urls {
            if let Some(pos) = remaining.iter().position(|b| &b.book_url == url) {
                ordered.push(remaining.remove(pos));
            }
        }
        ordered.extend(remaining);
        shelf.books = ordered;
        self.write_shelf_unlocked(user_ns, &mut shelf, true).await?;
        Ok(shelf.to_meta())
    }

    pub async fn delete_book(&self, user_ns: &str, book: &Book) -> Result<bool, AppError> {
        let shelf_lock = self.shelf_lock(user_ns);
        let guard = shelf_lock.lock().await;
        let mut shelf = self.read_shelf_unlocked(user_ns).await?;
        let orig_len = shelf.books.len();
        let removed: Vec<Book> = shelf
            .books
            .iter()
            .filter(|b| books_match_for_delete(b, book))
            .cloned()
            .collect();
        shelf.books.retain(|b| !books_match_for_delete(b, book));
        let deleted = shelf.books.len() != orig_len;
        if deleted {
            self.write_shelf_unlocked(user_ns, &mut shelf, true).await?;
            drop(guard);
            for removed_book in &removed {
                let _ = self.clear_book_related_cache(user_ns, removed_book).await;
            }
        }
        Ok(deleted)
    }

    pub async fn delete_books(&self, user_ns: &str, books: Vec<Book>) -> Result<usize, AppError> {
        let shelf_lock = self.shelf_lock(user_ns);
        let guard = shelf_lock.lock().await;
        let mut shelf = self.read_shelf_unlocked(user_ns).await?;
        let mut deleted = 0usize;
        let mut removed_books: Vec<Book> = Vec::new();
        for book in books {
            let matched: Vec<Book> = shelf
                .books
                .iter()
                .filter(|b| books_match_for_delete(b, &book))
                .cloned()
                .collect();
            removed_books.extend(matched);
            let before = shelf.books.len();
            shelf.books.retain(|b| !books_match_for_delete(b, &book));
            if shelf.books.len() != before {
                deleted += 1;
            }
        }
        if deleted > 0 {
            self.write_shelf_unlocked(user_ns, &mut shelf, true).await?;
            drop(guard);
            for removed_book in &removed_books {
                let _ = self.clear_book_related_cache(user_ns, removed_book).await;
            }
        }
        Ok(deleted)
    }

    /// 应用单本书阅读进度：字段级 LWW（按客户端事件时间比较），不递增 revision、不产生 409。
    pub async fn apply_progress(
        &self,
        user_ns: &str,
        book_url: &str,
        update: ProgressUpdate,
    ) -> Result<ProgressOutcome, AppError> {
        let shelf_lock = self.shelf_lock(user_ns);
        let _guard = shelf_lock.lock().await;
        let mut shelf = self.read_shelf_unlocked(user_ns).await?;
        let idx = shelf
            .books
            .iter()
            .position(|b| b.book_url == book_url)
            .ok_or_else(|| AppError::BadRequest("书籍未加入书架".to_string()))?;
        let now = crate::util::time::now_ms();
        let (accepted, reason) = apply_progress_lww(&mut shelf.books[idx], &update, now);
        if accepted {
            self.write_shelf_unlocked(user_ns, &mut shelf, false).await?;
        }
        let book = &shelf.books[idx];
        Ok(ProgressOutcome {
            accepted,
            reason: reason.to_string(),
            book_url: book_url.to_string(),
            revision: shelf.revision,
            progress: progress_payload(book),
        })
    }

    /// 批量应用进度：同一把用户锁内逐项 LWW 判定，全部处理完只落盘一次。
    pub async fn apply_progress_batch(
        &self,
        user_ns: &str,
        default_client_id: Option<String>,
        items: Vec<(String, ProgressUpdate)>,
    ) -> Result<ProgressBatchOutcome, AppError> {
        let shelf_lock = self.shelf_lock(user_ns);
        let _guard = shelf_lock.lock().await;
        let mut shelf = self.read_shelf_unlocked(user_ns).await?;
        let now = crate::util::time::now_ms();
        let mut any_accepted = false;
        let mut results: Vec<ProgressOutcome> = Vec::with_capacity(items.len());
        for (book_url, mut update) in items {
            if update.client_id.is_none() {
                update.client_id = default_client_id.clone();
            }
            let Some(idx) = shelf.books.iter().position(|b| b.book_url == book_url) else {
                results.push(ProgressOutcome {
                    accepted: false,
                    reason: "book_not_found".to_string(),
                    book_url,
                    revision: shelf.revision,
                    progress: ProgressPayload::default(),
                });
                continue;
            };
            let (accepted, reason) = apply_progress_lww(&mut shelf.books[idx], &update, now);
            if accepted {
                any_accepted = true;
            }
            let book = &shelf.books[idx];
            results.push(ProgressOutcome {
                accepted,
                reason: reason.to_string(),
                book_url,
                revision: shelf.revision,
                progress: progress_payload(book),
            });
        }
        if any_accepted {
            self.write_shelf_unlocked(user_ns, &mut shelf, false).await?;
        }
        for item in &mut results {
            item.revision = shelf.revision;
        }
        Ok(ProgressBatchOutcome {
            revision: shelf.revision,
            results,
        })
    }

    pub async fn cached_chapter_count(
        &self,
        user_ns: &str,
        book_url: &str,
        _chapter_urls: &[String],
    ) -> Result<usize, AppError> {
        // 一次目录扫描统计该书的正文缓存文件数，替代逐章 exists() 的 O(N) 同步 stat。
        // 书/缓存章节越多，提速越明显（机械盘/NAS/WSL2 上从秒级降到毫秒级）。
        // 口径：磁盘上实际缓存的章节数（含换源残留的孤儿缓存），展示用途无副作用。
        let book_key = md5_hex(book_url);
        Ok(self.cache.count_chapters(user_ns, &book_key).await)
    }

    pub async fn cache_chapter(
        &self,
        user_ns: &str,
        book_url: &str,
        source: &BookSource,
        chapter_url: &str,
        refresh: bool,
    ) -> Result<(), AppError> {
        let book_key = md5_hex(book_url);
        if refresh {
            let _ = self.cache.remove(user_ns, &book_key, chapter_url).await;
        }
        let _ = self
            .get_content(user_ns, book_url, source, chapter_url)
            .await?;
        Ok(())
    }

    pub async fn get_cover(&self, user_ns: &str, url: &str) -> Result<(Vec<u8>, String), AppError> {
        let ext = file_ext_from_url(url).unwrap_or_else(|| "png".to_string());
        let name = md5_hex(url);
        let path = self
            .storage_dir
            .join("cache")
            .join(user_ns)
            .join("cover")
            .join(format!("{}.{}", name, ext));
        if path.exists() {
            let data = fs::read(&path)
                .await
                .map_err(|e| AppError::Internal(e.into()))?;
            // 按真实字节识别 content-type：URL 无扩展名的封面（如 QQ qbnovel.qq.com/static/<hex>）
            // 缓存文件被命名为 .png，但实际可能是 AVIF/JPEG，若仍回 image/png 浏览器会解析失败。
            let content_type = content_type_from_bytes(&data).unwrap_or_else(|| content_type_from_ext(&ext));
            // 兼容 KOReader/PW3：缓存里若是 AVIF/HEIC，转成 JPEG 并回写缓存（首次转换后永久命中）。
            let cache_path = path.clone();
            let (data, content_type, converted) =
                transcode_to_jpeg_if_needed(data, content_type).await;
            if converted {
                let _ = fs::write(&cache_path, &data).await;
            }
            return Ok((data, content_type));
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .await
                .map_err(|e| AppError::Internal(e.into()))?;
        }

        // Extract referer from URL for anti-hotlinking bypass
        let referer = url::Url::parse(url).ok().and_then(|u| {
            let scheme = u.scheme();
            let host = u.host_str()?;
            Some(format!("{}://{}", scheme, host))
        });

        let mut req = self.http.client().get(url);

        // Add necessary headers to bypass anti-hotlinking
        req = req
            .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36")
            .header("Accept", "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8");

        if let Some(ref referer) = referer {
            req = req.header("Referer", referer);
        }

        let mut res = req.send().await.map_err(|e| AppError::Internal(e.into()))?;
        if !res.status().is_success() && (url.contains("fqnovelpic.com") || url.contains("byteimg.com")) {
            // 番茄图床防盗链或临时签名过期，自动降级提取 pic_id 改用公共 CDN
            if let Some(pos) = url.find("/novel-pic/") {
                let rest = &url[pos + 11..];
                let id_end = rest.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(rest.len());
                let pic_id = &rest[..id_end];
                if !pic_id.is_empty() {
                    let fallback_url = format!("https://p3-novel.byteimg.com/novel-pic/{}~tplv-resize:600:0.image", pic_id);
                    if let Ok(f_res) = self.http.client().get(&fallback_url).header("User-Agent", "Mozilla/5.0").send().await {
                        if f_res.status().is_success() {
                            res = f_res;
                        }
                    }
                }
            }
        }
        if !res.status().is_success() {
            return Err(AppError::NotFound("cover not found".to_string()));
        }
        let content_type = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string())
            .unwrap_or_else(|| content_type_from_ext(&ext));
        let bytes = res
            .bytes()
            .await
            .map_err(|e| AppError::Internal(e.into()))?
            .to_vec();
        // 以真实字节为准：部分站点 Content-Type 与内容不符（如 QQ 返回 avif 字节、
        // 无扩展名 URL 兜底成 png），按魔数识别可保证前端 <img> 正确渲染。
        let content_type = content_type_from_bytes(&bytes).unwrap_or(content_type);
        // 兼容 KOReader/PW3：AVIF/HEIC 先转成 JPEG 再落盘缓存，后续命中直接是 JPEG。
        let (bytes, content_type, _) = transcode_to_jpeg_if_needed(bytes, content_type).await;
        let _ = fs::write(&path, &bytes).await;
        Ok((bytes, content_type))
    }

    /// 删除某个封面 URL 对应的本地缓存文件（public 命名空间）。
    /// 封面文件名由 md5(url) 加 URL 推断的扩展名组成；这里按 md5 前缀扫描删除，
    /// 兼容无扩展名 URL 兜底成其他扩展名的历史缓存。
    pub async fn delete_cover_cache(&self, url: &str) -> Result<bool, AppError> {
        if url.trim().is_empty() {
            return Ok(false);
        }
        let name = md5_hex(url);
        let prefix = format!("{}.", name);
        let dir = self
            .storage_dir
            .join("cache")
            .join("public")
            .join("cover");
        let mut deleted = false;
        if let Ok(mut entries) = fs::read_dir(&dir).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                let path = entry.path();
                let matched = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n == name || n.starts_with(&prefix))
                    .unwrap_or(false);
                if matched && fs::remove_file(&path).await.is_ok() {
                    deleted = true;
                }
            }
        }
        Ok(deleted)
    }

    /// 批量导出封面图片字节，供本地目录「全量备份」打包封面本身（base64）。
    /// 优先读取 public 命名空间下已缓存的封面文件（按 md5(url) 前缀匹配任意扩展名），
    /// 缓存未命中时调用 get_cover 触发下载/转码，再把落盘后的缓存文件读回。
    /// 返回项带 ext（缓存文件的真实扩展名），恢复时按同规则写回即可被 /reader3/cover 命中。
    /// 单个封面失败不影响其余项：失败项直接跳过，不写入结果。
    pub async fn export_cover_images(&self, urls: &[String]) -> Vec<CoverImageBackup> {
        use base64::engine::general_purpose::STANDARD;
        let dir = self.storage_dir.join("cache").join("public").join("cover");
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for url in urls {
            let url = url.trim();
            if url.is_empty() || !seen.insert(url.to_string()) {
                continue;
            }
            // 只处理 http(s) 远程封面；本地书内嵌封面（/reader3/localEpubAsset）的字节
            // 已随 export_local_books 的书目录一并打包，无需重复导出。
            if !url.starts_with("http://") && !url.starts_with("https://") {
                continue;
            }
            // 确保缓存存在：get_cover 命中缓存直接返回，未命中则下载并落盘（含转 JPEG）。
            if self.get_cover("public", url).await.is_err() {
                continue;
            }
            // 找到 md5(url) 对应的实际缓存文件（扩展名可能与 URL 推断不同）。
            let name = md5_hex(url);
            let prefix = format!("{}.", name);
            let mut found: Option<(PathBuf, String)> = None;
            if let Ok(mut entries) = fs::read_dir(&dir).await {
                while let Ok(Some(entry)) = entries.next_entry().await {
                    let p = entry.path();
                    let ext = p
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    let matched = p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n == name || (n.starts_with(&prefix) && !ext.is_empty()))
                        .unwrap_or(false);
                    if matched {
                        found = Some((p, if ext.is_empty() { "png".to_string() } else { ext }));
                        break;
                    }
                }
            }
            if let Some((path, ext)) = found {
                if let Ok(bytes) = fs::read(&path).await {
                    // 单张封面超过上限不纳入备份：既防异常大图撑爆备份体积，
                    // 也与 import 侧 2MB 上限保持一致（否则备份了也恢复不进去）。
                    if !bytes.is_empty() && bytes.len() <= MAX_BACKUP_COVER_BYTES {
                        out.push(CoverImageBackup {
                            url: url.to_string(),
                            ext,
                            content: STANDARD.encode(&bytes),
                        });
                    }
                }
            }
        }
        out
    }

    /// 把全量备份里的封面图片字节写回 public 缓存，使 /reader3/cover 命中同一 URL 时
    /// 直接返回图片、无需联网。按 md5(url).ext 命名，与 get_cover 的读取规则一致。
    /// 单条失败不影响其余项，返回成功写入的张数。
    pub async fn import_cover_images(&self, images: &[CoverImageBackup]) -> usize {
        use base64::engine::general_purpose::STANDARD;
        let dir = self.storage_dir.join("cache").join("public").join("cover");
        if fs::create_dir_all(&dir).await.is_err() {
            return 0;
        }
        let mut written = 0usize;
        for img in images {
            let url = img.url.trim();
            if url.is_empty() {
                continue;
            }
            let bytes = match STANDARD.decode(img.content.as_bytes()) {
                Ok(b) => b,
                Err(_) => continue,
            };
            if bytes.is_empty() || bytes.len() > MAX_BACKUP_COVER_BYTES {
                continue;
            }
            // 只接受真实位图：SVG/HTML 等可执行或可伪装的内容一律拒绝。
            // 封面缓存由所有用户共享（public 命名空间），若允许写入 SVG，
            // 恢复接口就变成同源存储型 XSS / 缓存投毒的入口。
            let is_raster_image = matches!(
                content_type_from_bytes(&bytes).as_deref(),
                Some("image/png")
                    | Some("image/jpeg")
                    | Some("image/gif")
                    | Some("image/webp")
                    | Some("image/bmp")
                    | Some("image/avif")
                    | Some("image/heic")
            );
            if !is_raster_image {
                continue;
            }
            // 扩展名只允许 3~8 位字母数字，防路径穿越/异常文件名。
            let ext = img.ext.to_ascii_lowercase();
            if ext.is_empty()
                || ext.len() > 8
                || !ext.bytes().all(|b| b.is_ascii_alphanumeric())
            {
                continue;
            }
            let target = dir.join(format!("{}.{}", md5_hex(url), ext));
            if fs::write(&target, &bytes).await.is_ok() {
                written += 1;
            }
        }
        written
    }

    pub async fn load_book_sources_cache(
        &self,
        user_ns: &str,
        book_url: &str,
    ) -> Result<Option<Vec<SearchBook>>, AppError> {
        let path = self.book_source_cache_path(user_ns, book_url);
        if !path.exists() {
            return Ok(None);
        }
        let data = fs::read_to_string(&path)
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
        let list: Vec<SearchBook> =
            serde_json::from_str(&data).map_err(|e| AppError::BadRequest(e.to_string()))?;
        Ok(Some(list))
    }

    pub async fn save_book_sources_cache(
        &self,
        user_ns: &str,
        book_url: &str,
        list: &Vec<SearchBook>,
    ) -> Result<(), AppError> {
        let path = self.book_source_cache_path(user_ns, book_url);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .await
                .map_err(|e| AppError::Internal(e.into()))?;
        }
        let data = serde_json::to_string(list).map_err(|e| AppError::BadRequest(e.to_string()))?;
        fs::write(&path, data)
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
        Ok(())
    }

    pub async fn delete_book_sources_cache(
        &self,
        user_ns: &str,
        book_url: &str,
    ) -> Result<(), AppError> {
        let path = self.book_source_cache_path(user_ns, book_url);
        if path.exists() {
            fs::remove_file(&path)
                .await
                .map_err(|e| AppError::Internal(e.into()))?;
        }
        Ok(())
    }

    fn book_source_cache_path(&self, user_ns: &str, book_url: &str) -> PathBuf {
        let name = md5_hex(book_url);
        self.storage_dir
            .join("data")
            .join(user_ns)
            .join("book_sources")
            .join(format!("{}.json", name))
    }

    fn bookshelf_path(&self, user_ns: &str) -> PathBuf {
        self.storage_dir
            .join("data")
            .join(user_ns)
            .join("bookshelf.json")
    }

    /// 只读快照（不持锁；写入端用原子 rename 替换，读到的永远是完整文件）。
    async fn read_shelf_unlocked(&self, user_ns: &str) -> Result<BookshelfStore, AppError> {
        let path = self.bookshelf_path(user_ns);
        if !path.exists() {
            return Ok(BookshelfStore::empty());
        }
        let data = fs::read_to_string(&path)
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
        let mut shelf = match serde_json::from_str::<ShelfFile>(&data) {
            Ok(ShelfFile::V2(shelf)) => shelf,
            Ok(ShelfFile::V1(books)) => {
                // 旧格式（裸数组）：内存中包装为 v2，revision 初始为 1；首次写回时自动升级，
                // 并在升级前保留一份 bookshelf.json.bak 备份（仅一次）。
                self.backup_legacy_shelf_once(&path).await;
                BookshelfStore {
                    version: 2,
                    revision: 1,
                    updated_at: crate::util::time::now_ms(),
                    books,
                }
            }
            Err(primary_err) => {
                let recovered = recover_bookshelf_entries(&data)
                    .ok_or_else(|| AppError::BadRequest(primary_err.to_string()))?;
                tracing::warn!(
                    "recovered malformed bookshelf for user_ns={}, path={}, entries={}",
                    user_ns,
                    path.display(),
                    recovered.len()
                );
                BookshelfStore {
                    version: 2,
                    revision: 1,
                    updated_at: crate::util::time::now_ms(),
                    books: recovered,
                }
            }
        };
        if shelf.version == 0 {
            shelf.version = 2;
        }
        for book in &mut shelf.books {
            sanitize_book_urls(book);
            // 读取兜底清洗：兼容历史已存脏数据（写入清洗上线前已入库的书）。
            // 清洗幂等，前端再清一次无副作用。
            sanitize_book_display(book);
            normalize_book_times(book);
        }
        Ok(shelf)
    }

    async fn read_bookshelf(&self, user_ns: &str) -> Result<Vec<Book>, AppError> {
        Ok(self.read_shelf_unlocked(user_ns).await?.books)
    }

    async fn backup_legacy_shelf_once(&self, path: &Path) {
        let bak = path.with_extension("json.bak");
        if !bak.exists() {
            let _ = fs::copy(path, &bak).await;
        }
    }

    /// 原子写回：临时文件 + flush + sync_all + rename 覆盖；`bump_revision` 仅结构写入传 true。
    async fn write_shelf_unlocked(
        &self,
        user_ns: &str,
        shelf: &mut BookshelfStore,
        bump_revision: bool,
    ) -> Result<(), AppError> {
        shelf.version = 2;
        if bump_revision {
            shelf.revision = shelf.revision.saturating_add(1);
        }
        shelf.updated_at = crate::util::time::now_ms();
        let path = self.bookshelf_path(user_ns);
        atomic_write_json(&path, shelf).await
    }

    // Chapter list cache methods
    fn chapter_list_cache_path(&self, user_ns: &str, toc_url: &str) -> PathBuf {
        let name = md5_hex(toc_url);
        self.storage_dir
            .join("data")
            .join(user_ns)
            .join("chapters")
            .join(format!("{}.json", name))
    }

    /// 进程内缓存 key：隔离开不同用户、不同目录，避免串目录。
    fn chapter_list_mem_key(user_ns: &str, toc_url: &str) -> String {
        format!("{}::{}", user_ns, toc_url)
    }

    pub async fn load_chapter_list_cache(
        &self,
        user_ns: &str,
        toc_url: &str,
    ) -> Result<Option<Vec<BookChapter>>, AppError> {
        let path = self.chapter_list_cache_path(user_ns, toc_url);
        if !path.exists() {
            // 文件没了，同步清掉内存缓存，避免残留旧目录。
            let key = Self::chapter_list_mem_key(user_ns, toc_url);
            self.chapter_list_cache.write().await.remove(&key);
            return Ok(None);
        }

        let meta = fs::metadata(&path).await.ok();
        let modified = meta.as_ref().and_then(|m| m.modified().ok());
        let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);

        let key = Self::chapter_list_mem_key(user_ns, toc_url);
        let cached = self
            .chapter_list_cache
            .read()
            .await
            .get(&key)
            .cloned();
        if let Some(cached) = cached {
            if cached.modified == modified && cached.len == len {
                return Ok(Some((*cached.chapters).clone()));
            }
        }

        let data = fs::read_to_string(&path)
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
        let list: Vec<BookChapter> =
            serde_json::from_str(&data).map_err(|e| AppError::BadRequest(e.to_string()))?;
        let list = Arc::new(list);
        self.chapter_list_cache.write().await.insert(
            key,
            CachedChapterList {
                modified,
                len,
                chapters: Arc::clone(&list),
            },
        );
        Ok(Some((*list).clone()))
    }

    pub async fn save_chapter_list_cache(
        &self,
        user_ns: &str,
        toc_url: &str,
        chapters: &Vec<BookChapter>,
    ) -> Result<(), AppError> {
        let path = self.chapter_list_cache_path(user_ns, toc_url);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .await
                .map_err(|e| AppError::Internal(e.into()))?;
        }
        let data =
            serde_json::to_string(chapters).map_err(|e| AppError::BadRequest(e.to_string()))?;
        fs::write(&path, data)
            .await
            .map_err(|e| AppError::Internal(e.into()))?;

        // 写完同步更新内存缓存，写入后 stat 得到新元数据，供后续 load 命中。
        let meta = fs::metadata(&path).await.ok();
        let modified = meta.as_ref().and_then(|m| m.modified().ok());
        let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let key = Self::chapter_list_mem_key(user_ns, toc_url);
        self.chapter_list_cache.write().await.insert(
            key,
            CachedChapterList {
                modified,
                len,
                chapters: Arc::new(chapters.clone()),
            },
        );
        Ok(())
    }

    pub async fn append_chapter_list_cache(
        &self,
        user_ns: &str,
        toc_url: &str,
        new_chapters: &Vec<BookChapter>,
    ) -> Result<Vec<BookChapter>, AppError> {
        let mut existing = self
            .load_chapter_list_cache(user_ns, toc_url)
            .await?
            .unwrap_or_default();
        let start_index = existing.len() as i32;
        for (i, ch) in new_chapters.iter().enumerate() {
            let mut ch = ch.clone();
            ch.index = start_index + i as i32;
            existing.push(ch);
        }
        self.save_chapter_list_cache(user_ns, toc_url, &existing)
            .await?;
        Ok(existing)
    }

    pub async fn delete_chapter_list_cache(
        &self,
        user_ns: &str,
        toc_url: &str,
    ) -> Result<(), AppError> {
        let path = self.chapter_list_cache_path(user_ns, toc_url);
        if path.exists() {
            fs::remove_file(&path)
                .await
                .map_err(|e| AppError::Internal(e.into()))?;
        }
        // 删磁盘同时清内存缓存。
        let key = Self::chapter_list_mem_key(user_ns, toc_url);
        self.chapter_list_cache.write().await.remove(&key);
        Ok(())
    }

    async fn clear_book_related_cache(&self, user_ns: &str, book: &Book) -> Result<(), AppError> {
        if !book.book_url.is_empty() {
            let _ = self.delete_book_cache(user_ns, &book.book_url).await;
            let _ = self
                .delete_book_sources_cache(user_ns, &book.book_url)
                .await;
            let _ = self
                .delete_chapter_list_cache(user_ns, &book.book_url)
                .await;
        }
        if let Some(toc_url) = &book.toc_url {
            if !toc_url.is_empty() {
                let _ = self.delete_chapter_list_cache(user_ns, toc_url).await;
            }
        }
        Ok(())
    }
}

fn apply_login_check_js(source: &BookSource, res: FetchResponse) -> FetchResponse {
    let Some(script) = source
        .login_check_js
        .as_deref()
        .filter(|script| !script.trim().is_empty())
    else {
        return res;
    };

    with_js_lib(source.js_lib.as_deref(), || {
        let str_response = StrResponse::from(res.clone());
        let mut bindings = HashMap::new();
        bindings.insert(
            "result".to_string(),
            serde_json::to_value(&str_response).unwrap_or_else(|_| json!({})),
        );
        match eval_js_with_bindings(script, &res.body, &res.url, &bindings) {
            Ok(output) if !output.trim().is_empty() => {
                if let Ok(next) = serde_json::from_str::<StrResponse>(&output) {
                    FetchResponse::from(next)
                } else {
                    FetchResponse {
                        body: output,
                        ..res
                    }
                }
            }
            Ok(_) => res,
            Err(err) => {
                tracing::warn!(
                    "loginCheckJs failed for {}: {:?}",
                    source.book_source_name,
                    err
                );
                res
            }
        }
    })
}

fn parse_explore_kinds(
    source: &BookSource,
    variables: Option<&std::collections::HashMap<String, String>>,
) -> Result<Vec<ExploreKind>, AppError> {
    let Some(raw) = source
        .explore_url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(Vec::new());
    };

    let text = crate::parser::js::with_js_source_variables(variables, || {
        with_js_lib(source.js_lib.as_deref(), || {
            let script = if let Some(s) = raw.strip_prefix("@js:") {
                Some(s)
            } else {
                raw.strip_prefix("<js>").and_then(|value| value.strip_suffix("</js>"))
            };

            if let Some(script) = script {
                // 光遇聚合等书源在发现页脚本里用 `if (!!!js)` 判断是否已同步云端配置，
                // 而预置默认对象是 truthy，导致脚本永远不会调用 getCloudSettings(true)。
                // eval_explore_script 会在求值前主动同步一次云端配置。
                eval_explore_script(script, &source.book_source_url).map_err(AppError::Internal)
            } else {
                Ok(raw.to_string())
            }
        })
    })?;

    for json_text in [&text, &normalize_relaxed_explore_json(&text)] {
        if let Ok(kinds) = serde_json::from_str::<Vec<ExploreKind>>(json_text) {
            return Ok(kinds
                .into_iter()
                .filter(|kind| !kind.title.trim().is_empty())
                .map(enrich_explore_kind)
                .collect());
        }
    }

    let splitter = regex::Regex::new(r"(&&|\n)+").unwrap();
    Ok(splitter
        .split(&text)
        .filter_map(|item| {
            let item = item.trim();
            if item.is_empty() {
                return None;
            }
            let mut parts = item.splitn(2, "::");
            let title = parts.next().unwrap_or_default().trim();
            if title.is_empty() {
                return None;
            }
            let url = parts
                .next()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            Some(ExploreKind {
                title: title.to_string(),
                url,
                style: None,
                ..Default::default()
            })
        })
        .collect())
}

/// `createFilter(...)` 生成的动作串形如 `show(infoMap['线路'],'线路')`，
/// 从中提取 source 变量名（paramKey），供前端筛选控件读写源变量。
fn extract_param_key(action: &str) -> Option<String> {
    let re = regex::Regex::new(r"show\(\s*infoMap\[[^\]]*\]\s*,\s*'([^']*)'\s*\)").ok()?;
    re.captures(action)
        .and_then(|cap| cap.get(1))
        .map(|m| m.as_str().trim().to_string())
        .filter(|value| !value.is_empty())
}

/// 补全 `createFilter` 控件缺失的 paramKey / action 字段。
/// 注意：`action` 里 `show(infoMap['显示名'],'真实变量名')` 的第二个参数才是变量名，
/// `viewName` 只是展示用的提示，所以必须优先从 action 提取，否则会把「类型」当成变量而覆盖不了真实的「发现页类型」。
fn enrich_explore_kind(mut kind: ExploreKind) -> ExploreKind {
    if kind.param_key.is_none() {
        kind.param_key = kind
            .action
            .as_deref()
            .and_then(extract_param_key)
            .or_else(|| {
                kind.view_name
                    .as_deref()
                    .map(|name| name.trim_matches('\'').to_string())
                    .filter(|value| !value.is_empty())
            });
    }
    kind
}

fn normalize_relaxed_explore_json(text: &str) -> String {
    let mut normalized = String::with_capacity(text.len());
    let mut in_string = false;
    let mut quote = '\0';
    let mut escaped = false;

    for ch in text.chars() {
        if in_string {
            normalized.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == quote {
                in_string = false;
            }
            continue;
        }

        match ch {
            '"' | '\'' => {
                in_string = true;
                quote = ch;
                normalized.push(ch);
            }
            '<' => normalized.push('{'),
            '>' => normalized.push('}'),
            _ => normalized.push(ch),
        }
    }

    normalized
}

fn parse_window_rate(rate: &str) -> Option<(usize, u64)> {
    let (limit, window) = rate.split_once('/')?;
    let limit = limit.trim().parse().ok()?;
    let window = window.trim().parse().ok()?;
    Some((limit, window))
}

fn should_follow_content_page(chapter_url: &str, current_url: &str, next_url: &str) -> bool {
    let next_url = strip_fragment(next_url);
    let current_url = strip_fragment(current_url);
    let chapter_url = strip_fragment(chapter_url);

    if next_url == current_url || next_url == chapter_url {
        return false;
    }

    match (
        url::Url::parse(chapter_url),
        url::Url::parse(current_url),
        url::Url::parse(next_url),
    ) {
        (Ok(chapter), Ok(current), Ok(next)) => {
            if chapter.scheme() != next.scheme()
                || chapter.host_str() != next.host_str()
                || chapter.port_or_known_default() != next.port_or_known_default()
            {
                return false;
            }

            let chapter_exact = content_path_exact_base(chapter.path());
            let current_exact = content_path_exact_base(current.path());
            let next_exact = content_path_exact_base(next.path());
            let next_page_base = content_path_page_base(next.path());

            next_exact == chapter_exact
                || next_exact == current_exact
                || next_page_base == chapter_exact
                || next_page_base == current_exact
        }
        _ => {
            let chapter_exact = content_path_exact_base(chapter_url);
            let current_exact = content_path_exact_base(current_url);
            let next_exact = content_path_exact_base(next_url);
            let next_page_base = content_path_page_base(next_url);

            next_exact == chapter_exact
                || next_exact == current_exact
                || next_page_base == chapter_exact
                || next_page_base == current_exact
        }
    }
}

fn strip_fragment(url: &str) -> &str {
    url.split_once('#').map(|(head, _)| head).unwrap_or(url)
}

fn content_path_exact_base(path: &str) -> String {
    content_path_base(path, false)
}

fn content_path_page_base(path: &str) -> String {
    content_path_base(path, true)
}

fn content_path_base(path: &str, strip_page_suffix: bool) -> String {
    let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
    let (stem, _ext) = file.rsplit_once('.').unwrap_or((file, ""));
    let stem = if strip_page_suffix {
        strip_page_suffix_from_stem(stem)
    } else {
        stem
    };
    if dir.is_empty() {
        stem.to_string()
    } else {
        format!("{dir}/{stem}")
    }
}

fn strip_page_suffix_from_stem(stem: &str) -> &str {
    for sep in ['-', '_'] {
        if let Some(idx) = stem.rfind(sep) {
            let suffix = &stem[idx + sep.len_utf8()..];
            if !suffix.is_empty()
                && suffix.chars().all(|ch| ch.is_ascii_digit())
                && suffix
                    .parse::<usize>()
                    .map(|page| page >= 2)
                    .unwrap_or(false)
            {
                return &stem[..idx];
            }
        }
    }
    stem
}

fn cookie_domain(source_url: &str) -> String {
    let normalized = normalize_source_url(source_url);
    let host = url::Url::parse(&normalized)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or(normalized);
    if host.parse::<std::net::IpAddr>().is_ok() {
        return host;
    }
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let parts = host.split('.').collect::<Vec<_>>();
    if parts.len() <= 2 {
        return host.to_string();
    }
    let second_level = parts[parts.len() - 2];
    let last = parts[parts.len() - 1];
    if last.len() == 2
        && matches!(second_level, "com" | "net" | "org" | "gov" | "edu" | "co")
        && parts.len() >= 3
    {
        parts[parts.len() - 3..].join(".")
    } else {
        parts[parts.len() - 2..].join(".")
    }
}

fn is_local_book(book: &Book) -> bool {
    matches!(book.origin.trim(), "local-txt" | "local-epub")
        || book.book_url.trim().starts_with("local-txt:")
        || book.book_url.trim().starts_with("local-epub:")
}

fn books_match_for_save(existing: &Book, incoming: &Book) -> bool {
    if existing.book_url == incoming.book_url {
        return true;
    }
    if is_local_book(existing) || is_local_book(incoming) {
        return false;
    }
    !existing.name.is_empty()
        && existing.name == incoming.name
        && existing.author == incoming.author
}

fn books_match_for_delete(existing: &Book, target: &Book) -> bool {
    if !target.book_url.is_empty() && existing.book_url == target.book_url {
        return true;
    }
    if is_local_book(existing) || is_local_book(target) {
        return false;
    }
    !target.name.is_empty()
        && !target.author.is_empty()
        && existing.name == target.name
        && existing.author == target.author
}

fn sanitize_book_urls(book: &mut Book) {
    book.book_url = repair_encoded_url(&book.book_url);
    book.origin = normalize_source_url(&book.origin);
    if let Some(toc_url) = &book.toc_url {
        book.toc_url = Some(repair_encoded_url(toc_url));
    }
    if let Some(cover_url) = &book.cover_url {
        book.cover_url = Some(repair_encoded_url(cover_url));
    }
}

/// 清洗书籍展示字段（与前端 cleanText.ts 对齐），让所有前端拿到一致的干净数据。
/// 只作用于展示文本，不碰 URL/标识字段；清洗幂等，前端再清一次无副作用。
fn sanitize_book_display(book: &mut Book) {
    use crate::util::text::clean_display_text;

    book.name = clean_display_text(&book.name, "name", false);
    book.author = clean_display_text(&book.author, "author", false);
    if let Some(v) = &book.intro {
        book.intro = Some(clean_display_text(v, "intro", true));
    }
    if let Some(v) = &book.origin_name {
        book.origin_name = Some(clean_display_text(v, "originName", false));
    }
    if let Some(v) = &book.kind {
        book.kind = Some(clean_display_text(v, "kind", false));
    }
    if let Some(v) = &book.latest_chapter_title {
        book.latest_chapter_title = Some(clean_display_text(v, "latestChapterTitle", false));
    }
    if let Some(v) = &book.dur_chapter_title {
        book.dur_chapter_title = Some(clean_display_text(v, "durChapterTitle", false));
    }
    if let Some(v) = &book.word_count {
        book.word_count = Some(clean_display_text(v, "wordCount", false));
    }
    if let Some(v) = &book.update_time {
        book.update_time = Some(clean_display_text(v, "updateTime", false));
    }
}

fn validate_book_for_save(book: &Book) -> Result<(), AppError> {
    if book.origin.trim().is_empty() {
        return Err(AppError::BadRequest("missing origin".to_string()));
    }
    if book.book_url.trim().is_empty() {
        return Err(AppError::BadRequest("bookUrl required".to_string()));
    }
    Ok(())
}

/// 旧数据时间单位归一：历史服务端曾把 durChapterTime 写成秒，读入统一为毫秒。
fn normalize_book_times(book: &mut Book) {
    if let Some(t) = book.dur_chapter_time {
        if t > 0 && t < 1_000_000_000_000 {
            book.dur_chapter_time = Some(t * 1000);
        }
    }
}

/// 单本保存时的字段合并：保留空字段；进度字段按 LWW 保护（旧时间戳不得覆盖新进度）。
fn merge_book_on_save(exist: &Book, incoming: &mut Book) {
    let incoming_time = incoming.dur_chapter_time;
    let existing_time = exist.dur_chapter_time;

    if incoming.dur_chapter_index.is_none() {
        incoming.dur_chapter_index = exist.dur_chapter_index;
    }
    if incoming.dur_chapter_title.is_none() {
        incoming.dur_chapter_title = exist.dur_chapter_title.clone();
    }
    if incoming.dur_chapter_time.is_none() {
        incoming.dur_chapter_time = exist.dur_chapter_time;
    }
    if incoming.dur_chapter_pos.is_none() {
        incoming.dur_chapter_pos = exist.dur_chapter_pos;
    }
    if incoming.total_chapter_num.is_none() {
        incoming.total_chapter_num = exist.total_chapter_num;
    }
    if incoming.last_check_time.is_none() {
        incoming.last_check_time = exist.last_check_time;
    }
    if incoming.group.is_none() {
        incoming.group = exist.group;
    }
    if incoming.progress_client_id.is_none() {
        incoming.progress_client_id = exist.progress_client_id.clone();
    }

    // 进度 LWW：传入的旧进度快照不得把服务端更新的进度盖回去。
    if let (Some(in_t), Some(ex_t)) = (incoming_time, existing_time) {
        if in_t < ex_t {
            incoming.dur_chapter_index = exist.dur_chapter_index;
            incoming.dur_chapter_pos = exist.dur_chapter_pos;
            incoming.dur_chapter_time = Some(ex_t);
            incoming.dur_chapter_title = exist.dur_chapter_title.clone();
            incoming.progress_client_id = exist.progress_client_id.clone();
        }
    }
}

fn progress_payload(book: &Book) -> ProgressPayload {
    ProgressPayload {
        dur_chapter_index: book.dur_chapter_index,
        dur_chapter_pos: book.dur_chapter_pos,
        dur_chapter_time: book.dur_chapter_time,
        dur_chapter_title: book.dur_chapter_title.clone(),
        progress_client_id: book.progress_client_id.clone(),
    }
}

/// 字段级进度 LWW：
/// - incoming > existing：接受；
/// - incoming == existing：按 clientId 字典序大者胜（确定性 tie-break），同客户端重复提交幂等接受；
/// - incoming < existing：忽略（stale_progress）。
fn apply_progress_lww(book: &mut Book, update: &ProgressUpdate, now: i64) -> (bool, &'static str) {
    let existing_time = book.dur_chapter_time.unwrap_or(0);
    let raw = update.client_updated_at.unwrap_or(now);
    let incoming_time = if raw <= 0 {
        now
    } else {
        raw.min(now.saturating_add(PROGRESS_MAX_FUTURE_SKEW_MS))
    };
    let accepted = if incoming_time > existing_time {
        true
    } else if incoming_time == existing_time {
        match (&book.progress_client_id, &update.client_id) {
            (Some(existing), Some(incoming)) => incoming.as_str() >= existing.as_str(),
            (None, _) => true,
            (Some(_), None) => false,
        }
    } else {
        false
    };
    if !accepted {
        return (false, "stale_progress");
    }
    book.dur_chapter_index = Some(update.index);
    if let Some(pos) = update.position {
        book.dur_chapter_pos = Some(pos);
    }
    book.dur_chapter_time = Some(incoming_time);
    if let Some(title) = &update.chapter_title {
        if !title.is_empty() {
            book.dur_chapter_title = Some(title.clone());
        }
    }
    if let Some(total) = update.total_chapter_num {
        book.total_chapter_num = Some(total);
    }
    if let Some(latest) = &update.latest_chapter_title {
        if !latest.is_empty() {
            book.latest_chapter_title = Some(latest.clone());
        }
    }
    book.progress_client_id = update.client_id.clone();
    book.updated_at = Some(now);
    (true, "updated")
}

fn conflict_err(shelf: &BookshelfStore) -> AppError {
    AppError::Conflict {
        message: "BOOKSHELF_CONFLICT".to_string(),
        data: serde_json::to_value(shelf.to_meta()).unwrap_or(serde_json::Value::Null),
    }
}

async fn atomic_write_json<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), AppError> {
    let parent = path
        .parent()
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("invalid bookshelf path")))?;
    fs::create_dir_all(parent)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("bookshelf.json");
    let tmp = parent.join(format!(
        ".{}.{}.{}.tmp",
        file_name,
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let data = serde_json::to_vec(value).map_err(|e| AppError::BadRequest(e.to_string()))?;
    let write_result: Result<(), std::io::Error> = async {
        let mut file = fs::File::create(&tmp).await?;
        file.write_all(&data).await?;
        file.flush().await?;
        file.sync_all().await?;
        Ok(())
    }
    .await;
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp).await;
        return Err(AppError::Internal(err.into()));
    }
    if let Err(err) = fs::rename(&tmp, path).await {
        let _ = fs::remove_file(&tmp).await;
        return Err(AppError::Internal(err.into()));
    }
    Ok(())
}

fn recover_bookshelf_entries(data: &str) -> Option<Vec<Book>> {
    let mut recovered = Vec::new();
    let mut seen = HashSet::new();
    let stream = serde_json::Deserializer::from_str(data).into_iter::<serde_json::Value>();

    for item in stream {
        let value = match item {
            Ok(value) => value,
            Err(err) => {
                tracing::warn!("bookshelf recovery stream stopped: {}", err);
                break;
            }
        };
        match value {
            serde_json::Value::Array(items) => {
                for entry in items {
                    if let Ok(book) = serde_json::from_value::<Book>(entry) {
                        push_recovered_book(&mut recovered, &mut seen, book);
                    }
                }
            }
            serde_json::Value::Object(ref map) => {
                if let Some(serde_json::Value::Array(items)) = map.get("books") {
                    for entry in items.clone() {
                        if let Ok(book) = serde_json::from_value::<Book>(entry) {
                            push_recovered_book(&mut recovered, &mut seen, book);
                        }
                    }
                } else if let Ok(book) = serde_json::from_value::<Book>(value) {
                    push_recovered_book(&mut recovered, &mut seen, book);
                }
            }
            _ => {}
        }
    }

    if recovered.is_empty() {
        None
    } else {
        Some(recovered)
    }
}

fn push_recovered_book(recovered: &mut Vec<Book>, seen: &mut HashSet<String>, mut book: Book) {
    sanitize_book_urls(&mut book);
    let key = format!("{}::{}", book.book_url, book.origin);
    if seen.insert(key) {
        recovered.push(book);
    }
}

fn file_ext_from_url(url: &str) -> Option<String> {
    let url = url.split('?').next().unwrap_or(url);
    let url = url.split('#').next().unwrap_or(url);
    let pos = url.rfind('.')?;
    let ext = &url[pos + 1..];
    if ext.len() > 0 && ext.len() <= 8 {
        Some(ext.to_ascii_lowercase())
    } else {
        None
    }
}

fn content_type_from_ext(ext: &str) -> String {
    match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
    .to_string()
}

/// 按文件头魔数识别图片真实 MIME，纠正「扩展名/响应头与实际字节不符」的情况。
/// 覆盖 AVIF/HEIF（ftyp 品牌）、PNG、JPEG、GIF、WEBP、BMP、SVG。
/// AVIF 与 HEIC 同为 ISOBMFF，但 MIME 不同：AVIF=image/avif，HEIC=image/heic，
/// 必须按品牌区分，否则浏览器可能拒绝渲染。品牌列表需与 avif_dimensions 保持一致。
fn content_type_from_bytes(data: &[u8]) -> Option<String> {
    // AVIF / HEIF: ISOBMFF，4 字节 size 后是 'ftyp'。按品牌细分 MIME。
    if data.len() >= 12 && &data[4..8] == b"ftyp" {
        let end = data.len().min(64);
        let brands = &data[8..end];
        let has = |tag: &[u8; 4]| brands.windows(4).any(|w| w == tag);
        // AVIF 家族
        if has(b"avif") || has(b"avis") {
            return Some("image/avif".to_string());
        }
        // HEIC/HEIF 家族（含通用 mif1/msf1）
        if has(b"heic") || has(b"heix") || has(b"hevx") || has(b"heim") || has(b"heis")
            || has(b"hevm") || has(b"hevs") || has(b"mif1") || has(b"msf1")
        {
            return Some("image/heic".to_string());
        }
    }
    if data.len() >= 8 && data[..8] == [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a] {
        return Some("image/png".to_string());
    }
    if data.len() >= 3 && data[0] == 0xff && data[1] == 0xd8 && data[2] == 0xff {
        return Some("image/jpeg".to_string());
    }
    if data.len() >= 6 && (&data[..6] == b"GIF87a" || &data[..6] == b"GIF89a") {
        return Some("image/gif".to_string());
    }
    if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        return Some("image/webp".to_string());
    }
    if data.len() >= 2 && data[0] == b'B' && data[1] == b'M' {
        return Some("image/bmp".to_string());
    }
    // SVG: 忽略开头空白/XML 声明后含 <svg
    let head = &data[..data.len().min(256)];
    if head.windows(4).any(|w| w == b"<svg") {
        return Some("image/svg+xml".to_string());
    }
    None
}

/// 判空某书源的 loginUrl 是否为「JS 登录脚本」（而非真实登录页 URL）。
/// 光遇聚合等重度书源的 loginUrl 是纯 JS（`//登陆\nfunction login(flag){...}`，
/// 内部也可能包含 https:// 等代码），需要走 JS 登录路径；而普通书源的 loginUrl
/// 是 `http(s)://...` 登录页。判断依据优先看「开头特征」而非 contains。
fn is_js_login_url(login_url: &str) -> bool {
    let t = login_url.trim();
    if t.is_empty() {
        return false;
    }
    // 真实登录页 URL：以 http:// 或 https:// 开头（不以 http 开头也当作 JS 处理）
    if t.starts_with("http://") || t.starts_with("https://") {
        return false;
    }
    // 明确 JS 前缀
    if t.starts_with("@js:") || t.starts_with("<js>") {
        return true;
    }
    // 光遇风格：`//登陆` 注释开头 + 含 function login/register
    // 注意：不能用 contains("function ") 判断（JS 里可能有其他 function），
    // 但以 // 开头的非 URL 字符串基本可确认为 JS 注释脚本。
    if t.starts_with("//") && (t.contains("function login") || t.contains("function register")) {
        return true;
    }
    // 其它明确含登录函数声明的
    if t.starts_with("function ") && (t.contains("function login") || t.contains("function register")) {
        return true;
    }
    false
}

/// 去掉 JS 登录脚本的外层包装（`<js>...</js>` / `@js:` 前缀），露出纯 JS。
fn strip_js_wrapper(login_url: &str) -> String {
    let t = login_url.trim();
    if let Some(rest) = t.strip_prefix("@js:") {
        return rest.to_string();
    }
    if let Some(rest) = t.strip_prefix("<js>") {
        return rest.strip_suffix("</js>").unwrap_or(rest).to_string();
    }
    t.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn window_rate_waits_when_existing_starts_reach_limit() {
        let storage_dir =
            std::env::temp_dir().join(format!("reader-rust-window-rate-{}", std::process::id()));
        let service = BookService::new(
            HttpClient::new(5, None).unwrap(),
            RuleEngine::new().unwrap(),
            FileCache::new(storage_dir.join("cache")),
            storage_dir.to_str().unwrap(),
        );
        let now = Instant::now();
        service.rate_states.write().await.insert(
            "source".to_string(),
            RateState {
                window_starts: vec![now, now],
                ..Default::default()
            },
        );

        let result = tokio::time::timeout(
            Duration::from_millis(20),
            service.wait_for_window_rate("source", 2, 200),
        )
        .await;

        let _ = tokio::fs::remove_dir_all(&storage_dir).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn get_content_with_cache_returns_cached_content_without_network() {
        // 预置一份服务端缓存后，非强制刷新必须直接命中缓存返回，不发起任何联网请求。
        // 用不可解析的源地址确保：一旦走联网就必然失败，从而证明命中路径是纯缓存读取。
        let storage_dir =
            std::env::temp_dir().join(format!("reader-rust-cache-hit-{}", std::process::id()));
        let service = BookService::new(
            HttpClient::new(1, None).unwrap(),
            RuleEngine::new().unwrap(),
            FileCache::new(storage_dir.join("cache")),
            storage_dir.to_str().unwrap(),
        );

        let user_ns = "cache-test";
        let book_url = "http://127.0.0.1:1/book/1";
        let chapter_url = "http://127.0.0.1:1/book/1/ch/1";
        let cached_text = "第一章 缓存正文内容（无需联网）";
        let source = BookSource::default();

        let book_key = md5_hex(book_url);
        service
            .cache
            .put(user_ns, &book_key, chapter_url, cached_text)
            .await
            .unwrap();

        let hit = service
            .get_content_with_cache(user_ns, book_url, &source, chapter_url, false)
            .await
            .unwrap();
        assert_eq!(hit, cached_text);

        let _ = tokio::fs::remove_dir_all(&storage_dir).await;
    }

    #[tokio::test]
    async fn delete_cover_cache_removes_only_matching_md5_files() {
        let storage_dir =
            std::env::temp_dir().join(format!("reader-rust-del-cover-{}", std::process::id()));
        let service = BookService::new(
            HttpClient::new(1, None).unwrap(),
            RuleEngine::new().unwrap(),
            FileCache::new(storage_dir.join("cache")),
            storage_dir.to_str().unwrap(),
        );

        let cover_dir = storage_dir.join("cache").join("public").join("cover");
        tokio::fs::create_dir_all(&cover_dir).await.unwrap();
        let target_url = "https://example.com/cover/target.jpg";
        let target_name = md5_hex(target_url);
        let target_path = cover_dir.join(format!("{}.jpg", target_name));
        // 兼容历史兜底扩展名：同 md5 不同扩展名也要一起删
        let target_alt_path = cover_dir.join(format!("{}.png", target_name));
        let other_path = cover_dir.join(format!("{}.jpg", md5_hex("https://example.com/other.jpg")));
        tokio::fs::write(&target_path, b"cover").await.unwrap();
        tokio::fs::write(&target_alt_path, b"cover").await.unwrap();
        tokio::fs::write(&other_path, b"cover").await.unwrap();

        let deleted = service.delete_cover_cache(target_url).await.unwrap();
        assert!(deleted);
        assert!(!target_path.exists());
        assert!(!target_alt_path.exists());
        assert!(other_path.exists(), "无关封面不应被删除");

        let _ = tokio::fs::remove_dir_all(&storage_dir).await;
    }

    #[tokio::test]
    async fn save_book_prepends_new_book_and_keeps_existing_order() {
        // 新加入的书必须置顶（list.insert(0)），已存在的书更新时保持原位，
        // 保证所有前端走单本保存时「新书在前、旧书顺序稳定」行为一致。
        let storage_dir =
            std::env::temp_dir().join(format!("reader-rust-save-order-{}", std::process::id()));
        let service = BookService::new(
            HttpClient::new(1, None).unwrap(),
            RuleEngine::new().unwrap(),
            FileCache::new(storage_dir.join("cache")),
            storage_dir.to_str().unwrap(),
        );
        let user_ns = "save-order-test";

        let make = |name: &str, url: &str| Book {
            name: name.to_string(),
            author: "作者".to_string(),
            book_url: url.to_string(),
            origin: "https://source.example".to_string(),
            ..Default::default()
        };

        // 先加入 A、B，最后加入的书应排在最前 → [B, A]
        service.save_book(user_ns, make("A", "http://s/a")).await.unwrap();
        service.save_book(user_ns, make("B", "http://s/b")).await.unwrap();
        let shelf = service.get_bookshelf(user_ns).await.unwrap();
        assert_eq!(shelf.len(), 2);
        assert_eq!(shelf[0].name, "B", "新加入的 B 应置顶");
        assert_eq!(shelf[1].name, "A");

        // 更新已存在的 A（仅改 intro），不应改变顺序 → 仍是 [B, A]
        let mut updated_a = make("A", "http://s/a");
        updated_a.intro = Some("更新后的简介".to_string());
        service.save_book(user_ns, updated_a).await.unwrap();
        let shelf = service.get_bookshelf(user_ns).await.unwrap();
        assert_eq!(shelf[0].name, "B", "更新已有书不应把它挪到最前");
        assert_eq!(shelf[1].name, "A");
        assert_eq!(shelf[1].intro.as_deref(), Some("更新后的简介"));

        let _ = tokio::fs::remove_dir_all(&storage_dir).await;
    }

    #[test]
    fn content_type_from_bytes_distinguishes_avif_and_heic() {
        // AVIF 家族 → image/avif
        let mut avif = vec![0u8; 64];
        avif[4..8].copy_from_slice(b"ftyp");
        avif[8..12].copy_from_slice(b"avif");
        assert_eq!(content_type_from_bytes(&avif).as_deref(), Some("image/avif"));

        // HEIC 家族 → image/heic（不能错标成 image/avif）
        let mut heic = vec![0u8; 64];
        heic[4..8].copy_from_slice(b"ftyp");
        heic[8..12].copy_from_slice(b"heic");
        assert_eq!(content_type_from_bytes(&heic).as_deref(), Some("image/heic"));

        // 通用 mif1 品牌 → image/heic（按 HEIC 兼容处理）
        let mut mif1 = vec![0u8; 64];
        mif1[4..8].copy_from_slice(b"ftyp");
        mif1[8..12].copy_from_slice(b"mif1");
        assert_eq!(content_type_from_bytes(&mif1).as_deref(), Some("image/heic"));

        // 常见传统格式不受影响
        let png = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        assert_eq!(content_type_from_bytes(&png).as_deref(), Some("image/png"));
        let jpeg = [0xff, 0xd8, 0xff, 0xe0];
        assert_eq!(content_type_from_bytes(&jpeg).as_deref(), Some("image/jpeg"));
    }

    fn sample_chapters() -> Vec<BookChapter> {
        vec![
            BookChapter {
                title: "第一章".to_string(),
                url: "http://example.com/1".to_string(),
                index: 0,
                tag: None,
                is_vip: false,
                is_pay: false,
                is_volume: false,
            },
            BookChapter {
                title: "第二章".to_string(),
                url: "http://example.com/2".to_string(),
                index: 1,
                tag: None,
                is_vip: false,
                is_pay: false,
                is_volume: false,
            },
        ]
    }

    #[tokio::test]
    async fn chapter_list_cache_hits_in_memory_and_invalidates_on_delete() {
        let storage_dir =
            std::env::temp_dir().join(format!("reader-rust-chlist-cache-{}", std::process::id()));
        let service = BookService::new(
            HttpClient::new(1, None).unwrap(),
            RuleEngine::new().unwrap(),
            FileCache::new(storage_dir.join("cache")),
            storage_dir.to_str().unwrap(),
        );
        let user_ns = "user-a";
        let toc = "http://example.com/toc";

        // 首次未命中：磁盘无缓存
        assert!(service
            .load_chapter_list_cache(user_ns, toc)
            .await
            .unwrap()
            .is_none());

        // 写入后读盘一次，应进入内存缓存
        service
            .save_chapter_list_cache(user_ns, toc, &sample_chapters())
            .await
            .unwrap();
        let first = service
            .load_chapter_list_cache(user_ns, toc)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first.len(), 2);
        assert_eq!(first[1].title, "第二章");
        assert_eq!(service.chapter_list_cache.read().await.len(), 1);

        // 篡改磁盘文件但元数据（长度）变化 -> 内存缓存失效，重新读盘拿到新内容
        let path = service.chapter_list_cache_path(user_ns, toc);
        let mut modified = sample_chapters();
        modified.push(BookChapter {
            title: "第三章".to_string(),
            url: "http://example.com/3".to_string(),
            index: 2,
            tag: None,
            is_vip: false,
            is_pay: false,
            is_volume: false,
        });
        let data = serde_json::to_string(&modified).unwrap();
        tokio::fs::write(&path, data).await.unwrap();
        let refreshed = service
            .load_chapter_list_cache(user_ns, toc)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(refreshed.len(), 3);

        // 删除后磁盘与内存缓存都应清空
        service
            .delete_chapter_list_cache(user_ns, toc)
            .await
            .unwrap();
        assert!(service
            .load_chapter_list_cache(user_ns, toc)
            .await
            .unwrap()
            .is_none());
        assert!(service.chapter_list_cache.read().await.is_empty());

        let _ = tokio::fs::remove_dir_all(&storage_dir).await;
    }

    #[tokio::test]
    async fn chapter_list_cache_isolated_between_users() {
        let storage_dir =
            std::env::temp_dir().join(format!("reader-rust-chlist-isolate-{}", std::process::id()));
        let service = BookService::new(
            HttpClient::new(1, None).unwrap(),
            RuleEngine::new().unwrap(),
            FileCache::new(storage_dir.join("cache")),
            storage_dir.to_str().unwrap(),
        );
        let toc = "http://example.com/same-toc";
        service
            .save_chapter_list_cache("user-a", toc, &sample_chapters())
            .await
            .unwrap();
        assert!(service
            .load_chapter_list_cache("user-b", toc)
            .await
            .unwrap()
            .is_none());
        assert_eq!(service.chapter_list_cache.read().await.len(), 1);
        let _ = tokio::fs::remove_dir_all(&storage_dir).await;
    }
    #[tokio::test]
    async fn import_cover_images_accepts_raster_and_rejects_svg() {
        use base64::engine::general_purpose::STANDARD;
        let storage_dir =
            std::env::temp_dir().join(format!("reader-rust-cover-import-{}", std::process::id()));
        let _ = tokio::fs::remove_dir_all(&storage_dir).await;
        let service = BookService::new(
            HttpClient::new(1, None).unwrap(),
            RuleEngine::new().unwrap(),
            FileCache::new(storage_dir.join("cache")),
            storage_dir.to_str().unwrap(),
        );
        // PNG 魔数即可通过类型识别；SVG 会被拒绝，防止把共享封面缓存当成 XSS 载体。
        let png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>".to_vec();
        let images = vec![
            CoverImageBackup {
                url: "https://example.com/a.png".to_string(),
                ext: "png".to_string(),
                content: STANDARD.encode(&png),
            },
            CoverImageBackup {
                url: "https://example.com/b.svg".to_string(),
                ext: "svg".to_string(),
                content: STANDARD.encode(&svg),
            },
        ];
        let imported = service.import_cover_images(&images).await;
        assert_eq!(imported, 1);
        let dir = storage_dir.join("cache").join("public").join("cover");
        assert!(dir.join(format!("{}.png", md5_hex("https://example.com/a.png"))).exists());
        assert!(!dir.join(format!("{}.svg", md5_hex("https://example.com/b.svg"))).exists());
        let _ = tokio::fs::remove_dir_all(&storage_dir).await;
    }
}

#[cfg(test)]
mod bookshelf_sync_tests {
    use super::*;
    use crate::crawler::http_client::HttpClient;
    use crate::parser::rule_engine::RuleEngine;
    use crate::storage::cache::file_cache::FileCache;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn make_service(tag: &str) -> (BookService, PathBuf) {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "xread-shelf-sync-{}-{}-{}",
            tag,
            std::process::id(),
            n
        ));
        let service = BookService::new(
            HttpClient::new(1, None).unwrap(),
            RuleEngine::new().unwrap(),
            FileCache::new(dir.join("cache")),
            dir.to_str().unwrap(),
        );
        (service, dir)
    }

    fn book(name: &str, url: &str) -> Book {
        Book {
            name: name.to_string(),
            author: "作者".to_string(),
            book_url: url.to_string(),
            origin: "https://source.example".to_string(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn concurrent_save_book_does_not_lose_books() {
        let (service, dir) = make_service("concurrent-save");
        let user_ns = "u1";
        let mut handles = Vec::new();
        for i in 0..32 {
            let svc = service.clone();
            handles.push(tokio::spawn(async move {
                let url = format!("http://s/book/{}", i);
                svc.save_book(user_ns, book(&format!("书{}", i), &url))
                    .await
                    .unwrap();
            }));
        }
        for h in handles {
            h.await.unwrap();
        }
        let meta = service.get_bookshelf_meta(user_ns).await.unwrap();
        assert_eq!(meta.books.len(), 32, "并发保存不得丢书");
        assert_eq!(meta.revision, 32, "每本书一次结构写，revision 应为 32");
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[tokio::test]
    async fn progress_lww_ignores_stale_and_accepts_newer() {
        let (service, dir) = make_service("progress-lww");
        let user_ns = "u1";
        let url = "http://s/book/1";
        service.save_book(user_ns, book("书1", url)).await.unwrap();
        let rev_before = service.get_bookshelf_revision(user_ns).await.unwrap();

        let base = crate::util::time::now_ms();
        let newer = ProgressUpdate {
            index: 15,
            position: Some(4200),
            client_updated_at: Some(base + 1000),
            client_id: Some("device-b".to_string()),
            ..Default::default()
        };
        let r1 = service.apply_progress(user_ns, url, newer).await.unwrap();
        assert!(r1.accepted);
        assert_eq!(r1.reason, "updated");
        assert_eq!(r1.progress.dur_chapter_index, Some(15));

        // 迟到的旧进度（时间戳更小）必须被忽略
        let stale = ProgressUpdate {
            index: 3,
            position: Some(100),
            client_updated_at: Some(base + 500),
            client_id: Some("device-a".to_string()),
            ..Default::default()
        };
        let r2 = service.apply_progress(user_ns, url, stale).await.unwrap();
        assert!(!r2.accepted);
        assert_eq!(r2.reason, "stale_progress");
        assert_eq!(r2.progress.dur_chapter_index, Some(15));
        assert_eq!(r2.progress.dur_chapter_pos, Some(4200));

        // 进度写入不递增 revision
        let rev_after = service.get_bookshelf_revision(user_ns).await.unwrap();
        assert_eq!(rev_before, rev_after);

        // 同时间戳按 clientId 字典序决胜，且重复提交幂等
        let same_time_small = ProgressUpdate {
            index: 16,
            client_updated_at: Some(base + 1000),
            client_id: Some("device-a".to_string()),
            ..Default::default()
        };
        let r3 = service
            .apply_progress(user_ns, url, same_time_small)
            .await
            .unwrap();
        assert!(!r3.accepted, "同时间戳 clientId 较小者不应覆盖");
        let same_time_big = ProgressUpdate {
            index: 16,
            client_updated_at: Some(base + 1000),
            client_id: Some("device-z".to_string()),
            ..Default::default()
        };
        let r4 = service
            .apply_progress(user_ns, url, same_time_big.clone())
            .await
            .unwrap();
        assert!(r4.accepted);
        assert_eq!(r4.progress.dur_chapter_index, Some(16));
        let r5 = service
            .apply_progress(user_ns, url, same_time_big)
            .await
            .unwrap();
        assert!(r5.accepted, "同客户端重复提交应幂等接受");
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[tokio::test]
    async fn save_book_stale_snapshot_cannot_regress_progress() {
        let (service, dir) = make_service("savebook-lww");
        let user_ns = "u1";
        let url = "http://s/book/1";
        service.save_book(user_ns, book("书1", url)).await.unwrap();
        let base = crate::util::time::now_ms();
        let newer = ProgressUpdate {
            index: 20,
            position: Some(999),
            client_updated_at: Some(base + 1000),
            client_id: Some("device-b".to_string()),
            ..Default::default()
        };
        service.apply_progress(user_ns, url, newer).await.unwrap();

        // 一个带着旧进度快照的元数据保存（例如封面补全）不得把进度盖回去
        let mut stale_book = book("书1", url);
        stale_book.intro = Some("新简介".to_string());
        stale_book.dur_chapter_index = Some(1);
        stale_book.dur_chapter_time = Some(base - 100_000);
        let saved = service.save_book(user_ns, stale_book).await.unwrap();
        assert_eq!(saved.dur_chapter_index, Some(20), "旧进度快照不应覆盖新进度");
        assert_eq!(saved.dur_chapter_time, Some(base + 1000));
        assert_eq!(saved.intro.as_deref(), Some("新简介"));

        let shelf = service.get_bookshelf(user_ns).await.unwrap();
        assert_eq!(shelf[0].dur_chapter_index, Some(20));
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[tokio::test]
    async fn save_books_requires_matching_revision() {
        let (service, dir) = make_service("conditional");
        let user_ns = "u1";
        service.save_book(user_ns, book("A", "http://s/a")).await.unwrap();
        let rev = service.get_bookshelf_revision(user_ns).await.unwrap();
        assert_eq!(rev, 1);

        let err = service
            .save_books_expected(user_ns, vec![book("B", "http://s/b")], rev - 1)
            .await
            .unwrap_err();
        match err {
            AppError::Conflict { message, data } => {
                assert_eq!(message, "BOOKSHELF_CONFLICT");
                assert_eq!(data["revision"], 1);
                assert!(data["books"].as_array().unwrap().len() == 1);
            }
            other => panic!("expected conflict, got {:?}", other),
        }

        let (saved, new_rev) = service
            .save_books_expected(user_ns, vec![book("B", "http://s/b")], rev)
            .await
            .unwrap();
        assert_eq!(new_rev, 2);
        assert_eq!(saved.len(), 1);
        assert_eq!(
            service.get_bookshelf(user_ns).await.unwrap()[0].name,
            "B"
        );
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[tokio::test]
    async fn batch_upsert_prepends_in_order_and_merge_keeps_existing() {
        let (service, dir) = make_service("batch");
        let user_ns = "u1";
        service.save_book(user_ns, book("A", "http://s/a")).await.unwrap();
        let rev = service.get_bookshelf_revision(user_ns).await.unwrap();

        let outcome = service
            .batch_save_books(
                user_ns,
                BatchBooksMode::Upsert,
                vec![book("C", "http://s/c"), book("B", "http://s/b")],
                Some(rev),
            )
            .await
            .unwrap();
        assert_eq!(outcome.added, 2);
        assert_eq!(outcome.updated, 0);
        let names: Vec<String> = outcome.books.iter().map(|b| b.name.clone()).collect();
        assert_eq!(names, vec!["C", "B", "A"], "新书按传入顺序置顶，旧书保留");

        let rev2 = outcome.revision;
        // merge：传入 A 的更新 + 新书 D，不删除现有 C/B
        let mut a = book("A", "http://s/a");
        a.intro = Some("更新".to_string());
        let outcome2 = service
            .batch_save_books(
                user_ns,
                BatchBooksMode::Merge,
                vec![a, book("D", "http://s/d")],
                Some(rev2),
            )
            .await
            .unwrap();
        assert_eq!(outcome2.updated, 1);
        assert_eq!(outcome2.added, 1);
        let names2: Vec<String> = outcome2.books.iter().map(|b| b.name.clone()).collect();
        assert_eq!(names2, vec!["D", "C", "B", "A"]);
        assert_eq!(outcome2.books[3].intro.as_deref(), Some("更新"));

        // replace：只保留传入的书
        let replaced = service
            .batch_save_books(
                user_ns,
                BatchBooksMode::Replace,
                vec![book("X", "http://s/x")],
                Some(outcome2.revision),
            )
            .await
            .unwrap();
        assert_eq!(replaced.removed, 4);
        assert_eq!(replaced.books.len(), 1);
        assert_eq!(replaced.books[0].name, "X");
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[tokio::test]
    async fn reorder_books_keeps_unlisted_at_end() {
        let (service, dir) = make_service("order");
        let user_ns = "u1";
        for n in ["A", "B", "C"] {
            service
                .save_book(user_ns, book(n, &format!("http://s/{}", n)))
                .await
                .unwrap();
        }
        // 当前顺序 C, B, A；把 A 提到最前，C 第二；未列出的 B 顺延
        let rev = service.get_bookshelf_revision(user_ns).await.unwrap();
        let meta = service
            .reorder_books(
                user_ns,
                &["http://s/A".to_string(), "http://s/C".to_string()],
                Some(rev),
            )
            .await
            .unwrap();
        let names: Vec<String> = meta.books.iter().map(|b| b.name.clone()).collect();
        assert_eq!(names, vec!["A", "C", "B"]);
        assert_eq!(meta.revision, rev + 1);
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[tokio::test]
    async fn legacy_array_file_migrates_with_backup_and_ms_normalization() {
        let (service, dir) = make_service("migrate");
        let user_ns = "u1";
        let shelf_path = dir.join("data").join(user_ns).join("bookshelf.json");
        tokio::fs::create_dir_all(shelf_path.parent().unwrap())
            .await
            .unwrap();
        let mut legacy = book("旧书", "http://s/old");
        legacy.dur_chapter_index = Some(7);
        legacy.dur_chapter_time = Some(1_700_000_000); // 秒级旧数据
        tokio::fs::write(&shelf_path, serde_json::to_vec(&vec![legacy]).unwrap())
            .await
            .unwrap();

        let meta = service.get_bookshelf_meta(user_ns).await.unwrap();
        assert_eq!(meta.revision, 1);
        assert_eq!(meta.books.len(), 1);
        assert_eq!(meta.books[0].dur_chapter_time, Some(1_700_000_000_000));
        let bak = shelf_path.with_extension("json.bak");
        assert!(bak.exists(), "旧格式首次读取应保留 .bak 备份");

        // 任意写操作后落盘为 v2 结构
        service
            .apply_progress(
                user_ns,
                "http://s/old",
                ProgressUpdate {
                    index: 8,
                    client_updated_at: Some(1_800_000_000_000),
                    client_id: Some("d".to_string()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let raw = tokio::fs::read_to_string(&shelf_path).await.unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["version"], 2);
        assert_eq!(parsed["revision"], 1, "进度写入不改 revision");
        assert_eq!(parsed["books"][0]["durChapterIndex"], 8);
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[tokio::test]
    async fn concurrent_write_and_read_always_sees_valid_json() {
        let (service, dir) = make_service("atomic");
        let user_ns = "u1";
        service.save_book(user_ns, book("种子", "http://s/seed")).await.unwrap();
        let shelf_path = dir.join("data").join(user_ns).join("bookshelf.json");
        let writer = {
            let svc = service.clone();
            tokio::spawn(async move {
                for i in 0..60 {
                    let _ = svc
                        .save_book("u1", book(&format!("书{}", i), &format!("http://s/{}", i)))
                        .await;
                }
            })
        };
        let reader = tokio::spawn(async move {
            for _ in 0..200 {
                let raw = tokio::fs::read_to_string(&shelf_path).await.unwrap();
                let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
                assert!(parsed["books"].is_array(), "任何时刻读到的都是完整 JSON");
            }
        });
        writer.await.unwrap();
        reader.await.unwrap();
        let meta = service.get_bookshelf_meta(user_ns).await.unwrap();
        assert_eq!(meta.books.len(), 61);
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[tokio::test]
    async fn future_client_timestamp_is_clamped() {
        let (service, dir) = make_service("clamp");
        let user_ns = "u1";
        let url = "http://s/time";
        service.save_book(user_ns, book("书", url)).await.unwrap();
        let now = crate::util::time::now_ms();
        let result = service
            .apply_progress(
                user_ns,
                url,
                ProgressUpdate {
                    index: 1,
                    client_updated_at: Some(now + 24 * 3600 * 1000),
                    client_id: Some("skew".to_string()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(result.accepted);
        let stored = result.progress.dur_chapter_time.unwrap();
        assert!(stored <= crate::util::time::now_ms() + 5 * 60_000 + 1000);
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[tokio::test]
    async fn batch_progress_uses_single_lock_and_reports_results() {
        let (service, dir) = make_service("progress-batch");
        let user_ns = "u1";
        service.save_book(user_ns, book("A", "http://s/a")).await.unwrap();
        service.save_book(user_ns, book("B", "http://s/b")).await.unwrap();
        let outcome = service
            .apply_progress_batch(
                user_ns,
                Some("device-x".to_string()),
                vec![
                    (
                        "http://s/a".to_string(),
                        ProgressUpdate {
                            index: 5,
                            client_updated_at: Some(crate::util::time::now_ms() + 1000),
                            ..Default::default()
                        },
                    ),
                    (
                        "http://s/missing".to_string(),
                        ProgressUpdate {
                            index: 1,
                            client_updated_at: Some(crate::util::time::now_ms() + 1000),
                            ..Default::default()
                        },
                    ),
                    (
                        "http://s/a".to_string(),
                        ProgressUpdate {
                            index: 9,
                            client_updated_at: Some(crate::util::time::now_ms() - 100_000),
                            ..Default::default()
                        },
                    ),
                ],
            )
            .await
            .unwrap();
        assert_eq!(outcome.results.len(), 3);
        assert!(outcome.results[0].accepted);
        assert_eq!(outcome.results[1].reason, "book_not_found");
        assert!(!outcome.results[2].accepted);
        assert_eq!(outcome.results[2].reason, "stale_progress");
        let shelf = service.get_bookshelf(user_ns).await.unwrap();
        let a = shelf.iter().find(|b| b.name == "A").unwrap();
        assert_eq!(a.dur_chapter_index, Some(5));
        assert_eq!(a.progress_client_id.as_deref(), Some("device-x"));
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
}
