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
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;
use tokio::fs;
use tokio::sync::RwLock;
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
        }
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

    pub async fn get_bookshelf(&self, user_ns: &str) -> Result<Vec<Book>, AppError> {
        self.read_bookshelf(user_ns).await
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
        if book.origin.trim().is_empty() {
            return Err(AppError::BadRequest("missing origin".to_string()));
        }
        if book.book_url.trim().is_empty() {
            return Err(AppError::BadRequest("bookUrl required".to_string()));
        }

        let mut list = self.read_bookshelf(user_ns).await?;
        let mut exist_idx: Option<usize> = None;
        for (i, b) in list.iter().enumerate() {
            if books_match_for_save(b, &book) {
                exist_idx = Some(i);
                break;
            }
        }

        if let Some(i) = exist_idx {
            let exist = list[i].clone();
            if book.dur_chapter_index.is_none() {
                book.dur_chapter_index = exist.dur_chapter_index;
            }
            if book.dur_chapter_title.is_none() {
                book.dur_chapter_title = exist.dur_chapter_title;
            }
            if book.dur_chapter_time.is_none() {
                book.dur_chapter_time = exist.dur_chapter_time;
            }
            if book.dur_chapter_pos.is_none() {
                book.dur_chapter_pos = exist.dur_chapter_pos;
            }
            if book.total_chapter_num.is_none() {
                book.total_chapter_num = exist.total_chapter_num;
            }
            if book.last_check_time.is_none() {
                book.last_check_time = exist.last_check_time;
            }
            if book.group.is_none() {
                book.group = exist.group;
            }
            list[i] = book.clone();
        } else {
            // 新书置顶：与前端「新加入的书排最前」语义对齐，使所有前端走单本保存时行为一致，
            // 不依赖前端全量覆盖（saveBooks）来修正顺序。
            list.insert(0, book.clone());
        }

        self.write_bookshelf(user_ns, &list).await?;
        Ok(book)
    }

    pub async fn save_books(&self, user_ns: &str, books: Vec<Book>) -> Result<Vec<Book>, AppError> {
        let mut normalized = Vec::with_capacity(books.len());
        for mut book in books {
            sanitize_book_urls(&mut book);
            sanitize_book_display(&mut book);
            if book.origin.trim().is_empty() {
                return Err(AppError::BadRequest("missing origin".to_string()));
            }
            if book.book_url.trim().is_empty() {
                return Err(AppError::BadRequest("bookUrl required".to_string()));
            }
            normalized.push(book);
        }
        self.write_bookshelf(user_ns, &normalized).await?;
        Ok(normalized)
    }

    pub async fn delete_book(&self, user_ns: &str, book: &Book) -> Result<bool, AppError> {
        let mut list = self.read_bookshelf(user_ns).await?;
        let orig_len = list.len();
        let removed: Vec<Book> = list
            .iter()
            .filter(|b| books_match_for_delete(b, book))
            .cloned()
            .collect();
        list.retain(|b| !books_match_for_delete(b, book));
        let deleted = list.len() != orig_len;
        if deleted {
            self.write_bookshelf(user_ns, &list).await?;
            for removed_book in &removed {
                let _ = self.clear_book_related_cache(user_ns, removed_book).await;
            }
        }
        Ok(deleted)
    }

    pub async fn delete_books(&self, user_ns: &str, books: Vec<Book>) -> Result<usize, AppError> {
        let mut list = self.read_bookshelf(user_ns).await?;
        let mut deleted = 0usize;
        let mut removed_books: Vec<Book> = Vec::new();
        for book in books {
            let matched: Vec<Book> = list
                .iter()
                .filter(|b| books_match_for_delete(b, &book))
                .cloned()
                .collect();
            removed_books.extend(matched);
            let before = list.len();
            list.retain(|b| !books_match_for_delete(b, &book));
            if list.len() != before {
                deleted += 1;
            }
        }
        if deleted > 0 {
            self.write_bookshelf(user_ns, &list).await?;
            for removed_book in &removed_books {
                let _ = self.clear_book_related_cache(user_ns, removed_book).await;
            }
        }
        Ok(deleted)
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

    async fn read_bookshelf(&self, user_ns: &str) -> Result<Vec<Book>, AppError> {
        let path = self.bookshelf_path(user_ns);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let data = fs::read_to_string(&path)
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
        let mut list: Vec<Book> = match serde_json::from_str(&data) {
            Ok(list) => list,
            Err(primary_err) => {
                let recovered = recover_bookshelf_entries(&data)
                    .ok_or_else(|| AppError::BadRequest(primary_err.to_string()))?;
                tracing::warn!(
                    "recovered malformed bookshelf for user_ns={}, path={}, entries={}",
                    user_ns,
                    path.display(),
                    recovered.len()
                );
                self.write_bookshelf(user_ns, &recovered).await?;
                recovered
            }
        };
        for book in &mut list {
            sanitize_book_urls(book);
            // 读取兜底清洗：兼容历史已存脏数据（写入清洗上线前已入库的书）。
            // 清洗幂等，前端再清一次无副作用。
            sanitize_book_display(book);
        }
        Ok(list)
    }

    async fn write_bookshelf(&self, user_ns: &str, list: &Vec<Book>) -> Result<(), AppError> {
        let path = self.bookshelf_path(user_ns);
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
            serde_json::Value::Object(_) => {
                if let Ok(book) = serde_json::from_value::<Book>(value) {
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
