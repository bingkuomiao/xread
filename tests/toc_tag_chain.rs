//! 回归：目录列表规则里的 `@tag` 链必须能下钻出全部分集。
//!
//! 典型站点（A123TV 一类影视站）的选集结构是「外层容器 + 内层 a」：
//!
//! ```html
//! <div class="w4-episode-list"><div class="w"><a title="第01集" href="...">…</a>…</div></div>
//! ```
//!
//! 早先 `select_list` 只取 `@` 前第一段，于是只命中 1 个容器 div，
//! 容器的 title/href 均为空，目录退化成 1 条且不可用。

use xread::model::book_source::BookSource;
use xread::model::rule::TocRule;
use xread::parser::rule_engine::RuleEngine;

const TOC_HTML: &str = r#"<!doctype html><html><body>
<div class="w4-info">
  <div class="w4-episode-list w4-scroll"><div class="w">
    <a class="on" href="/v/demo/5fz1dtiz0.html" title="第01集">第01集</a>
    <a href="/v/demo/5fz1dtiz1.html" title="第02集">第02集</a>
    <a href="/v/demo/5fz1dtiz2.html" title="第03集">第03集</a>
    <a href="/v/demo/5fz1dtiz3.html" title="第04集">第04集</a>
    <a href="/v/demo/5fz1dtiz4.html" title="第05集">第05集</a>
    <a href="/v/demo/5fz1dtiz5.html" title="第06集">第06集</a>
    <a href="/v/demo/5fz1dtiz6.html" title="第07集">第07集</a>
    <a href="/v/demo/5fz1dtiz7.html" title="第08集">第08集</a>
    <a href="/v/demo/5fz1dtiz8.html" title="第09集">第09集</a>
    <a href="/v/demo/5fz1dtiz9.html" title="第10集">第10集</a>
  </div></div>
</div>
</body></html>"#;

fn engine() -> RuleEngine {
    RuleEngine::new().unwrap()
}

fn source_with_chapter_list(rule: &str) -> BookSource {
    BookSource {
        book_source_name: "TOC".to_string(),
        book_source_url: "https://a123tv.example".to_string(),
        rule_toc: Some(TocRule {
            chapter_list: Some(rule.to_string()),
            chapter_name: Some("@title".to_string()),
            chapter_url: Some("@href".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
fn tag_chain_toc_yields_all_episodes() {
    let (chapters, _) = engine().chapter_list(
        &source_with_chapter_list("class.w4-episode-list@tag.a"),
        TOC_HTML,
        "https://a123tv.example/v/demo.html",
    );

    assert_eq!(chapters.len(), 10, "应下钻出全部 10 集，而不是只剩 1 条");
    assert_eq!(chapters[0].title, "第01集");
    assert_eq!(
        chapters[0].url,
        "https://a123tv.example/v/demo/5fz1dtiz0.html"
    );
    assert_eq!(chapters[9].title, "第10集");
}

#[test]
fn plain_css_descendant_toc_still_works() {
    let (chapters, _) = engine().chapter_list(
        &source_with_chapter_list(".w4-episode-list a"),
        TOC_HTML,
        "https://a123tv.example/v/demo.html",
    );

    assert_eq!(chapters.len(), 10);
    assert_eq!(chapters[0].title, "第01集");
}

#[test]
fn tag_chain_toc_keeps_volume_rows() {
    // 小说目录：li 是行，卷标题行没有 a，不能被吃掉
    let html = r#"<ul class="book-list">
        <li><a href="/c/1">第1章</a></li>
        <li class="volume"><span>第一卷 风起</span></li>
        <li><a href="/c/2">第2章</a></li>
    </ul>"#;

    let source = BookSource {
        book_source_name: "TOC".to_string(),
        book_source_url: "https://novel.example".to_string(),
        rule_toc: Some(TocRule {
            chapter_list: Some("class.book-list@tag.li".to_string()),
            chapter_name: Some("text".to_string()),
            chapter_url: Some("tag.a@href".to_string()),
            is_volume: Some("@class".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let (chapters, _) = engine().chapter_list(&source, html, "https://novel.example/book/");

    assert_eq!(chapters.len(), 3, "两章正文 + 一条卷标题");
    assert_eq!(chapters[0].title, "第1章");
    assert!(chapters[1].is_volume, "卷标题行应被识别为卷");
}
