use scraper::{ElementRef, Html, Selector};
use std::collections::HashSet;

use crate::parser::rule_analyzer::split_top_level;

#[derive(Clone, Debug, PartialEq)]
enum SelectorBase {
    Css(String),
    Children,
    Text(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IndexMode {
    Select,
    Exclude,
}

#[derive(Clone, Debug, PartialEq)]
enum IndexItem {
    Single(i32),
    Range {
        start: Option<i32>,
        end: Option<i32>,
        step: i32,
    },
}

#[derive(Clone, Debug, PartialEq)]
struct ParsedSelector {
    base: SelectorBase,
    explicit_index: bool,
    index_mode: IndexMode,
    index_items: Vec<IndexItem>,
}

pub fn parse_document(html: &str) -> Html {
    Html::parse_document(html)
}

/// Convert Legado selector format to CSS selector
/// Legado formats:
/// - class.xxx yyy zzz → .xxx.yyy.zzz (multiple classes on one element)
/// - class.xxx or .xxx → .xxx
/// - tag.xxx → xxx (tag name)
/// - id.xxx or #xxx → #xxx
/// - tag.xxx@tag.yyy → nested selectors (split by @)
fn legado_to_css(selector: &str) -> String {
    let selector = selector.trim();

    // Handle special "class." prefix - multiple classes separated by space
    if selector.starts_with("class.") {
        let rest = &selector[6..];
        let classes: Vec<&str> = rest.split_whitespace().collect();
        if classes.len() > 1 {
            return format!(".{}", classes.join("."));
        } else {
            return format!(".{}", rest.trim());
        }
    }

    // Handle id. prefix
    if selector.starts_with("id.") {
        return format!("#{}", &selector[3..]);
    }

    // Handle tag. prefix
    if selector.starts_with("tag.") {
        return selector[4..].to_string();
    }

    // Already CSS selector format (index will be stripped in parse_selector_with_index)
    if selector.starts_with('.') {
        return selector.to_string();
    }

    if selector.starts_with('#') || selector.starts_with('[') {
        return selector.to_string();
    }

    // Default: letter-leading selector.
    // 修复：带空格的字母开头选择器（如 "div.all-book-list ul li"、"ul#list1 li a"）
    // 是标准 CSS 后代选择器，必须原样返回。旧实现把每个 token 都当成 class 拼成
    // ".div.all-book-list.ul.li"，导致这类选择器匹配 0 个元素（发现页内容为空、
    // 目录解析 0 章的根因）。单裸词（如 "a"）同样原样返回，保持 tag/索引语义。
    if selector
        .chars()
        .next()
        .map(|c| c.is_alphabetic())
        .unwrap_or(false)
    {
        return selector.to_string();
    }

    selector.to_string()
}

fn parse_selector_with_index(selector: &str) -> ParsedSelector {
    let selector = selector.trim();

    if let Some((base, index_mode, index_items)) = parse_bracket_index_spec(selector) {
        return ParsedSelector {
            base: parse_selector_base(base),
            explicit_index: true,
            index_mode,
            index_items,
        };
    }

    if let Some((base, index_mode, index_items)) = parse_legacy_index_spec(selector) {
        return ParsedSelector {
            base: parse_selector_base(base),
            explicit_index: true,
            index_mode,
            index_items,
        };
    }

    ParsedSelector {
        base: parse_selector_base(selector),
        explicit_index: false,
        index_mode: IndexMode::Select,
        index_items: Vec::new(),
    }
}

fn parse_selector_base(selector: &str) -> SelectorBase {
    let selector = selector.trim();
    if selector.is_empty() || selector == "children" {
        return SelectorBase::Children;
    }
    if let Some(text) = selector.strip_prefix("text.") {
        return SelectorBase::Text(text.trim().to_string());
    }
    SelectorBase::Css(legado_to_css(selector))
}

fn parse_bracket_index_spec(selector: &str) -> Option<(&str, IndexMode, Vec<IndexItem>)> {
    let selector = selector.trim();
    if !selector.ends_with(']') {
        return None;
    }
    let start = selector.rfind('[')?;
    let base = selector[..start].trim();
    let mut inner = selector[start + 1..selector.len() - 1].trim();
    let index_mode = if let Some(rest) = inner.strip_prefix('!') {
        inner = rest.trim();
        IndexMode::Exclude
    } else {
        IndexMode::Select
    };

    let mut items = Vec::new();
    if !inner.is_empty() {
        for part in inner.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            if let Some(item) = parse_bracket_index_item(part) {
                items.push(item);
            } else {
                return None;
            }
        }
    }

    Some((base, index_mode, items))
}

fn parse_bracket_index_item(part: &str) -> Option<IndexItem> {
    if part.contains(':') {
        let segments: Vec<&str> = part.split(':').collect();
        if segments.len() < 2 || segments.len() > 3 {
            return None;
        }
        let start = parse_optional_i32(segments[0])?;
        let end = parse_optional_i32(segments[1])?;
        let step = match segments.get(2) {
            Some(value) => parse_optional_i32(value)?.unwrap_or(1),
            None => 1,
        };
        return Some(IndexItem::Range { start, end, step });
    }

    Some(IndexItem::Single(part.parse().ok()?))
}

fn parse_optional_i32(part: &str) -> Option<Option<i32>> {
    let part = part.trim();
    if part.is_empty() {
        return Some(None);
    }
    Some(Some(part.parse().ok()?))
}

fn parse_legacy_index_spec(selector: &str) -> Option<(&str, IndexMode, Vec<IndexItem>)> {
    for (delimiter, index_mode) in [('!', IndexMode::Exclude), ('.', IndexMode::Select)] {
        let Some(pos) = selector.rfind(delimiter) else {
            continue;
        };
        let base = selector[..pos].trim();
        let tail = selector[pos + 1..].trim();
        if tail.is_empty() {
            continue;
        }

        let mut items = Vec::new();
        for part in tail.split(':') {
            let part = part.trim();
            if part.is_empty() {
                return None;
            }
            items.push(IndexItem::Single(part.parse().ok()?));
        }
        return Some((base, index_mode, items));
    }
    None
}

fn collect_matches<'a>(doc: &'a Html, selector: &ParsedSelector) -> Vec<ElementRef<'a>> {
    let matches = match &selector.base {
        SelectorBase::Css(css_selector) => select_css(doc, css_selector),
        SelectorBase::Children => Vec::new(),
        SelectorBase::Text(text) => select_by_text_doc(doc, text),
    };
    apply_indices(matches, selector)
}

fn collect_matches_from_element<'a>(
    el: ElementRef<'a>,
    selector: &ParsedSelector,
) -> Vec<ElementRef<'a>> {
    let matches = match &selector.base {
        SelectorBase::Css(css_selector) => select_css_from_element(el, css_selector),
        SelectorBase::Children => child_elements(el),
        SelectorBase::Text(text) => select_by_text_from_element(el, text),
    };
    apply_indices(matches, selector)
}

fn select_css<'a>(doc: &'a Html, css_selector: &str) -> Vec<ElementRef<'a>> {
    let sel = match Selector::parse(css_selector) {
        Ok(s) => s,
        Err(_) => return vec![],
    };
    doc.select(&sel).collect()
}

fn select_css_from_element<'a>(el: ElementRef<'a>, css_selector: &str) -> Vec<ElementRef<'a>> {
    let sel = match Selector::parse(css_selector) {
        Ok(s) => s,
        Err(_) => return vec![],
    };
    el.select(&sel).collect()
}

fn child_elements<'a>(el: ElementRef<'a>) -> Vec<ElementRef<'a>> {
    el.children().filter_map(ElementRef::wrap).collect()
}

fn select_by_text_doc<'a>(doc: &'a Html, needle: &str) -> Vec<ElementRef<'a>> {
    let sel = Selector::parse("*").unwrap();
    doc.select(&sel)
        .filter(|el| own_text(el).contains(needle))
        .collect()
}

fn select_by_text_from_element<'a>(el: ElementRef<'a>, needle: &str) -> Vec<ElementRef<'a>> {
    let mut matches = Vec::new();
    if own_text(&el).contains(needle) {
        matches.push(el);
    }
    if let Ok(sel) = Selector::parse("*") {
        matches.extend(
            el.select(&sel)
                .filter(|candidate| own_text(candidate).contains(needle)),
        );
    }
    matches
}

fn own_text(el: &ElementRef) -> String {
    let mut text = String::new();
    for node in el.children() {
        if let Some(text_node) = node.value().as_text() {
            text.push_str(text_node.text.trim());
        }
    }
    text
}

fn apply_indices<'a>(
    matches: Vec<ElementRef<'a>>,
    selector: &ParsedSelector,
) -> Vec<ElementRef<'a>> {
    if !selector.explicit_index {
        return matches;
    }

    let resolved = resolve_indices(matches.len(), &selector.index_items);
    if selector.index_mode == IndexMode::Exclude {
        let exclude_set: HashSet<usize> = resolved.into_iter().collect();
        return matches
            .into_iter()
            .enumerate()
            .filter(|(idx, _)| !exclude_set.contains(idx))
            .map(|(_, el)| el)
            .collect();
    }

    resolved
        .into_iter()
        .filter_map(|idx| matches.get(idx).copied())
        .collect()
}

fn resolve_indices(len: usize, items: &[IndexItem]) -> Vec<usize> {
    if len == 0 {
        return Vec::new();
    }

    let mut seen = HashSet::new();
    let mut resolved = Vec::new();
    for item in items {
        for idx in expand_index_item(len, item) {
            if seen.insert(idx) {
                resolved.push(idx);
            }
        }
    }
    resolved
}

fn expand_index_item(len: usize, item: &IndexItem) -> Vec<usize> {
    match item {
        IndexItem::Single(idx) => normalize_index(*idx, len).into_iter().collect(),
        IndexItem::Range { start, end, step } => expand_range(len, *start, *end, *step),
    }
}

fn normalize_index(index: i32, len: usize) -> Option<usize> {
    let len_i32 = len as i32;
    let resolved = if index < 0 { len_i32 + index } else { index };
    if resolved < 0 || resolved >= len_i32 {
        return None;
    }
    Some(resolved as usize)
}

fn expand_range(len: usize, start: Option<i32>, end: Option<i32>, step: i32) -> Vec<usize> {
    if len == 0 {
        return Vec::new();
    }

    let len_i32 = len as i32;
    let mut start = start.unwrap_or(0);
    let mut end = end.unwrap_or(len_i32 - 1);

    if start < 0 {
        start += len_i32;
    }
    if end < 0 {
        end += len_i32;
    }

    if (start < 0 && end < 0) || (start >= len_i32 && end >= len_i32) {
        return Vec::new();
    }

    start = start.clamp(0, len_i32 - 1);
    end = end.clamp(0, len_i32 - 1);

    let step = if step > 0 {
        step as usize
    } else if -step < len_i32 {
        (step + len_i32).max(1) as usize
    } else {
        1
    };

    let mut indices = Vec::new();
    if start <= end {
        let mut current = start as usize;
        let end = end as usize;
        while current <= end {
            indices.push(current);
            current = match current.checked_add(step) {
                Some(next) => next,
                None => break,
            };
        }
    } else {
        let mut current = start as usize;
        let end = end as usize;
        loop {
            indices.push(current);
            if current <= end || current < step {
                break;
            }
            current -= step;
        }
    }

    indices
}

/// 常见 HTML 标签名，用于判断 `@` 某一段的裸词是"选元素"还是"取值器"
const HTML_TAGS: &[&str] = &[
    "a", "abbr", "article", "aside", "audio", "b", "blockquote", "body", "br", "button",
    "dd", "div", "dl", "dt", "em", "figcaption", "figure", "footer", "form", "h1", "h2",
    "h3", "h4", "h5", "h6", "head", "header", "hr", "i", "iframe", "img", "input", "label",
    "li", "link", "main", "meta", "nav", "ol", "option", "p", "pre", "section", "select",
    "small", "source", "span", "strong", "table", "tbody", "td", "textarea", "th", "thead",
    "title", "tr", "u", "ul", "video",
];

/// Select elements with Legado rule syntax.
///
/// 列表入口支持 `@` 链式下钻：`class.list@tag.a` 先在文档里选出 `.list`，再在每个
/// 匹配元素内部继续选 `a`。为兼容存量书源，某个元素下钻为空时**回退保留该元素本身**
/// ——既覆盖 `class.item@tag.a` 中 item 本身就是 `<a>` 的写法，也保住章节列表里夹着
/// 的「第一卷」这类没有子链接的纯文本行。末段的取值器（`text`/`href`/`attr[...]` 等）
/// 不参与下钻，列表到该段为止。
pub fn select_list<'a>(doc: &'a Html, selector: &str) -> Vec<ElementRef<'a>> {
    let selector = selector.trim();

    // `@@` 是多值拼接，列表选择只取第一支
    let sel_text = selector.split("@@").next().unwrap_or(selector).trim();

    // 组合符必须在 `@` 拆分之前判定，否则 `class.a@tag.li&&class.b` 会丢掉后半支
    if has_list_combination(sel_text) {
        return select_with_combination(doc, sel_text);
    }

    select_list_chain(doc, sel_text)
}

/// 顶层是否含列表组合符（忽略 `##正则##` 内部，避免正则里的 `&&`/`||` 被误判）
fn has_list_combination(rule: &str) -> bool {
    let head = rule.split("##").next().unwrap_or(rule);
    split_top_level(head, &["&&", "||", "%%"]).parts.len() > 1
}

/// 单支列表规则：按 `@` 逐段下钻
fn select_list_chain<'a>(doc: &'a Html, rule: &str) -> Vec<ElementRef<'a>> {
    // 列表规则后的 `##正则##替换##` 不参与选元素，先剥掉，避免污染末段解析
    let rule = rule.split("##").next().unwrap_or(rule).trim();
    let parts = split_top_level(rule, &["@"]).parts;
    let mut segments = parts
        .iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty());

    let Some(root) = segments.next() else {
        return Vec::new();
    };

    let mut current = collect_matches(doc, &parse_selector_with_index(root));
    if current.is_empty() {
        return current;
    }

    for segment in segments {
        if !is_element_selector(segment) {
            break;
        }
        let parsed = parse_selector_with_index(segment);
        current = drill_into(current, &parsed);
        if current.is_empty() {
            break;
        }
    }

    current
}

/// 把一批元素按下一段规则向下钻一层；钻不到的元素保留自身（兼容"容器即叶子"）
fn drill_into<'a>(
    parents: Vec<ElementRef<'a>>,
    selector: &ParsedSelector,
) -> Vec<ElementRef<'a>> {
    // 选择器只编译一次，避免在成百上千个父元素上重复解析
    let compiled = match &selector.base {
        SelectorBase::Css(css) => Selector::parse(css).ok(),
        _ => None,
    };

    let mut out = Vec::with_capacity(parents.len());
    for parent in parents {
        // scraper 的 ElementRef::select 只选后代、不含自身，与 Legado 分层语义一致
        let children = match (&selector.base, compiled.as_ref()) {
            (SelectorBase::Css(_), Some(sel)) => {
                apply_indices(parent.select(sel).collect(), selector)
            }
            _ => collect_matches_from_element(parent, selector),
        };
        if children.is_empty() {
            out.push(parent);
        } else {
            out.extend(children);
        }
    }
    out
}

/// 判断 `@` 的某一段是"选元素"还是"取值的提取器"
fn is_element_selector(segment: &str) -> bool {
    let segment = segment.trim();
    if segment.is_empty() {
        return false;
    }
    if segment.starts_with("attr[") {
        return false;
    }
    if matches!(segment, "text" | "textNodes" | "ownText" | "html" | "all") {
        return false;
    }
    if segment == "children" {
        return true;
    }
    // 带结构标记的一定是选择器（tag. / class. / id. / text. / .x / #x / [attr] / 后代空格）
    if segment.contains(' ')
        || segment.contains('.')
        || segment.contains('#')
        || segment.contains('[')
    {
        return true;
    }
    // 裸词：认得出是 HTML 标签才当选择器，其余（href/src/data-src…）按取值器处理
    HTML_TAGS.contains(&segment.to_ascii_lowercase().as_str())
}

/// Handle list combination operators
fn select_with_combination<'a>(doc: &'a Html, rule: &str) -> Vec<ElementRef<'a>> {
    let split = split_top_level(rule, &["&&", "||", "%%"]);
    let rules = split.parts;

    if rules.is_empty() {
        return vec![];
    }

    let mut result = select_list_chain(doc, &rules[0]);
    let operator = split.delimiter.as_deref().unwrap_or("");

    for next_rule in rules.iter().skip(1) {
        let next_results = select_list_chain(doc, next_rule);

        match operator {
            "&&" => {
                result.extend(next_results);
            }
            "||" => {
                if result.is_empty() {
                    result = next_results;
                }
            }
            "%%" => {
                let mut zipped = Vec::new();
                let max_len = result.len().max(next_results.len());
                for j in 0..max_len {
                    if j < result.len() {
                        zipped.push(result[j]);
                    }
                    if j < next_results.len() {
                        zipped.push(next_results[j]);
                    }
                }
                result = zipped;
            }
            _ => {}
        }
    }

    result
}

/// Extract text from element with various Legado extractors
pub fn extract_text(el: &ElementRef, extractor: &str) -> Option<String> {
    let extractor = extractor.trim();

    match extractor {
        "text" | "@text" => {
            let text = el.text().collect::<Vec<_>>().join(" ");
            let text = text.trim().to_string();
            if text.is_empty() {
                None
            } else {
                Some(text)
            }
        }
        "textNodes" | "@textNodes" => {
            let text = get_text_nodes(el);
            if text.is_empty() {
                None
            } else {
                Some(text)
            }
        }
        "ownText" | "@ownText" => {
            let mut own_text = String::new();
            for node in el.children() {
                if let Some(text_node) = node.value().as_text() {
                    own_text.push_str(text_node.text.trim());
                    own_text.push(' ');
                }
            }
            let text = own_text.trim().to_string();
            if text.is_empty() {
                None
            } else {
                Some(text)
            }
        }
        "html" | "@html" => Some(el.html()),
        "all" | "@all" => Some(el.html()),
        _ => {
            if let Some(attr_name) = parse_attr_extractor(extractor) {
                return el.value().attr(attr_name).map(|v| v.to_string());
            }

            if extractor.starts_with('@') {
                el.value().attr(&extractor[1..]).map(|v| v.to_string())
            } else {
                el.value().attr(extractor).map(|v| v.to_string())
            }
        }
    }
}

fn parse_attr_extractor(extractor: &str) -> Option<&str> {
    let extractor = extractor.trim();
    let extractor = extractor.strip_prefix('@').unwrap_or(extractor);
    extractor
        .strip_prefix("attr[")
        .and_then(|s| s.strip_suffix(']'))
        .filter(|s| !s.is_empty())
}

/// Get all text nodes from an element, preserving structure
fn get_text_nodes(el: &ElementRef) -> String {
    let mut texts = Vec::new();
    collect_text_nodes(*el, &mut texts);
    texts.join("\n")
}

fn collect_text_nodes(el: ElementRef, texts: &mut Vec<String>) {
    for node in el.children() {
        if let Some(text_node) = node.value().as_text() {
            let text = text_node.text.trim().to_string();
            if !text.is_empty() {
                texts.push(text);
            }
        }
        if let Some(child_el) = ElementRef::wrap(node) {
            collect_text_nodes(child_el, texts);
        }
    }
}

pub fn select_text_from_element(el: &ElementRef, rule: &str) -> Option<String> {
    let parts = split_top_level(rule, &["@"]).parts;
    let mut current_matches = vec![*el];

    for i in 0..parts.len() {
        let part = parts[i].trim();
        if part.is_empty() {
            continue;
        }

        if i == parts.len() - 1 {
            return current_matches
                .into_iter()
                .find_map(|current| extract_text(&current, part));
        }

        let parsed = parse_selector_with_index(part);
        let current_level = current_matches;
        let mut next_matches = Vec::new();
        for current in current_level {
            next_matches.extend(collect_matches_from_element(current, &parsed));
        }
        if next_matches.is_empty() {
            return None;
        }
        current_matches = next_matches;
    }

    current_matches
        .into_iter()
        .find_map(|current| extract_text(&current, "text"))
}

/// Select all matching elements and collect their text, joined by newlines
pub fn select_all_text(doc: &Html, rule: &str) -> Option<String> {
    let parts = split_top_level(rule, &["@"]).parts;
    if parts.is_empty() {
        return None;
    }

    let first_part = parts[0].trim();
    let roots = collect_matches(doc, &parse_selector_with_index(first_part));
    if roots.is_empty() {
        return None;
    }

    if parts.len() > 1 {
        let mut all_texts = Vec::new();
        let sub_rule = parts[1..].join("@");

        for root in roots {
            let last_part = sub_rule.trim();
            if let Some(text) = extract_text(&root, last_part) {
                if !text.is_empty() {
                    all_texts.push(text);
                }
                continue;
            }

            let parsed = parse_selector_with_index(sub_rule.trim());
            for el in collect_matches_from_element(root, &parsed) {
                if let Some(text) = extract_text(&el, "text") {
                    if !text.is_empty() {
                        all_texts.push(text);
                    }
                }
            }
        }

        if all_texts.is_empty() {
            return None;
        }
        return Some(all_texts.join("\n"));
    }

    let mut texts = Vec::new();
    for root in roots {
        if let Some(text) = extract_text(&root, "textNodes") {
            if !text.is_empty() {
                texts.push(text);
            }
        }
    }
    if texts.is_empty() {
        return None;
    }
    Some(texts.join("\n"))
}

pub fn select_text(doc: &Html, rule: &str) -> Option<String> {
    select_text_list(doc, rule).into_iter().next()
}

pub fn select_text_list(doc: &Html, rule: &str) -> Vec<String> {
    let combo = split_top_level(rule, &["&&", "||", "%%"]);
    if let Some(operator) = combo.delimiter.as_deref() {
        let mut result =
            select_text_list(doc, combo.parts.first().map(String::as_str).unwrap_or(""));
        for part in combo.parts.iter().skip(1) {
            let next = select_text_list(doc, part);
            match operator {
                "&&" => result.extend(next),
                "||" => {
                    if result.is_empty() {
                        result = next;
                    }
                }
                "%%" => {
                    let mut zipped = Vec::new();
                    let max_len = result.len().max(next.len());
                    for idx in 0..max_len {
                        if idx < result.len() {
                            zipped.push(result[idx].clone());
                        }
                        if idx < next.len() {
                            zipped.push(next[idx].clone());
                        }
                    }
                    result = zipped;
                }
                _ => {}
            }
        }
        return result;
    }

    // Handle rule chaining with @@
    if rule.contains("@@") {
        let rules: Vec<&str> = rule.split("@@").collect();
        if rules.is_empty() {
            return vec![];
        }

        // Start with first rule - get all matching texts
        let mut current_texts = select_text_list(doc, rules[0]);

        // Apply subsequent rules
        for r in rules.iter().skip(1) {
            if current_texts.is_empty() {
                break;
            }
            let mut new_texts = Vec::new();
            for text in &current_texts {
                let sub_doc = Html::parse_document(text);
                new_texts.extend(select_text_list(&sub_doc, r));
            }
            current_texts = new_texts;
        }

        return current_texts;
    }

    let parts = split_top_level(rule, &["@"]).parts;
    if parts.is_empty() {
        return vec![];
    }

    let first_part = parts[0].trim();

    let matches = collect_matches(doc, &parse_selector_with_index(first_part));
    if matches.is_empty() {
        return vec![];
    }

    let mut results = Vec::new();
    for el in matches {
        if parts.len() > 1 {
            let rest = parts[1..].join("@");
            if let Some(v) = select_text_from_element(&el, &rest) {
                results.push(v);
            }
        } else {
            results.push(extract_text(&el, "text").unwrap_or_default());
        }
    }
    results
}

/// XPath support using sxd-xpath
pub fn select_xpath(html: &str, xpath: &str) -> Vec<String> {
    let package = match sxd_document::parser::parse(html) {
        Ok(p) => p,
        Err(_) => return vec![],
    };

    let document = package.as_document();
    let context = sxd_xpath::Context::new();

    match sxd_xpath::Factory::new().build(xpath) {
        Ok(Some(xpath_expr)) => match xpath_expr.evaluate(&context, document.root()) {
            Ok(value) => match value {
                sxd_xpath::Value::Nodeset(ns) => ns.into_iter().map(|n| n.string_value()).collect(),
                sxd_xpath::Value::String(s) => vec![s],
                sxd_xpath::Value::Number(n) => vec![n.to_string()],
                sxd_xpath::Value::Boolean(b) => vec![b.to_string()],
            },
            Err(_) => vec![],
        },
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_legado_to_css() {
        assert_eq!(legado_to_css("class.mod block"), ".mod.block");
        assert_eq!(legado_to_css("class.test"), ".test");
        assert_eq!(legado_to_css("id.main"), "#main");
        assert_eq!(legado_to_css("tag.div"), "div");
    }

    #[test]
    fn test_legado_to_css_descendant_selector() {
        // 字母开头的空格后代选择器是标准 CSS，必须原样返回，不能被误拼成多个 class
        assert_eq!(
            legado_to_css("div.all-book-list ul li"),
            "div.all-book-list ul li"
        );
        assert_eq!(legado_to_css("ul#list1 li a"), "ul#list1 li a");
        assert_eq!(legado_to_css("h3 a"), "h3 a");
        // 单个裸词保持原样（tag 名 / 索引 base 语义不变）
        assert_eq!(legado_to_css("a"), "a");
        // class./id./tag. 前缀行为不变
        assert_eq!(legado_to_css("class.mod block"), ".mod.block");
        assert_eq!(legado_to_css("id.main"), "#main");
        assert_eq!(legado_to_css("tag.div"), "div");
    }

    #[test]
    fn test_select_list_descendant_selector() {
        // 回归验证：字母开头的后代选择器能正确解析出元素（此前返回 0）
        let doc = parse_document(
            r#"<div class="all-book-list"><ul>
               <li><a class="line-height-200" href="/book/1">书1</a></li>
               <li><a class="line-height-200" href="/book/2">书2</a></li>
               </ul></div>"#,
        );
        assert_eq!(select_list(&doc, "div.all-book-list ul li").len(), 2);
        assert_eq!(select_list(&doc, ".all-book-list li").len(), 2);

        let doc2 = parse_document(
            r#"<ul id="list1"><li><a href="/read/1">章1</a></li><li><a href="/read/2">章2</a></li></ul>"#,
        );
        assert_eq!(select_list(&doc2, "ul#list1 li a").len(), 2);
        assert_eq!(select_list(&doc2, "#list1 li a").len(), 2);
    }

    #[test]
    fn test_parse_selector_with_index() {
        let parsed = parse_selector_with_index(".test.0");
        assert_eq!(parsed.base, SelectorBase::Css(".test".to_string()));
        assert!(parsed.explicit_index);
        assert_eq!(parsed.index_mode, IndexMode::Select);
        assert_eq!(parsed.index_items, vec![IndexItem::Single(0)]);

        let parsed = parse_selector_with_index(".test.-1");
        assert_eq!(parsed.base, SelectorBase::Css(".test".to_string()));
        assert_eq!(parsed.index_items, vec![IndexItem::Single(-1)]);

        let parsed = parse_selector_with_index(".test!0");
        assert_eq!(parsed.base, SelectorBase::Css(".test".to_string()));
        assert_eq!(parsed.index_mode, IndexMode::Exclude);
        assert_eq!(parsed.index_items, vec![IndexItem::Single(0)]);

        let parsed = parse_selector_with_index("div[-1, 1:3]");
        assert_eq!(parsed.base, SelectorBase::Css("div".to_string()));
        assert_eq!(
            parsed.index_items,
            vec![
                IndexItem::Single(-1),
                IndexItem::Range {
                    start: Some(1),
                    end: Some(3),
                    step: 1,
                },
            ]
        );
    }

    #[test]
    fn test_select_text_list_with_bracket_indices() {
        let doc = parse_document(
            r#"<div><a href="/1">A</a><a href="/2">B</a><a href="/3">C</a><a href="/4">D</a></div>"#,
        );

        assert_eq!(
            select_text_list(&doc, "a[1:2]@text"),
            vec!["B".to_string(), "C".to_string()]
        );
        assert_eq!(
            select_text_list(&doc, "a[!1,2]@text"),
            vec!["A".to_string(), "D".to_string()]
        );
        assert_eq!(
            select_text_list(&doc, "a[-1:0]@text"),
            vec![
                "D".to_string(),
                "C".to_string(),
                "B".to_string(),
                "A".to_string()
            ]
        );
    }

    #[test]
    fn test_extract_attr_bracket_syntax() {
        let doc = parse_document(r#"<div><a href="/book/1" data-id="abc">Book</a></div>"#);

        assert_eq!(
            select_text(&doc, "a@attr[href]"),
            Some("/book/1".to_string())
        );
        assert_eq!(
            select_text(&doc, "a@attr[data-id]"),
            Some("abc".to_string())
        );
        assert_eq!(select_text(&doc, "a@href"), Some("/book/1".to_string()));
    }

    // ── 列表 @ 链式下钻 ──────────────────────────────────────────────

    #[test]
    fn test_select_list_drills_into_container() {
        // A123TV 场景：w4-episode-list 是外层容器，<a> 在里面的 div.w 中
        let html = r#"<div class="w4-episode-list w4-scroll"><div class="w">
            <a href="/v/x/1.html" title="第01集">第01集</a>
            <a href="/v/x/2.html" title="第02集">第02集</a>
            <a href="/v/x/3.html" title="第03集">第03集</a>
        </div></div>"#;
        let doc = parse_document(html);

        let items = select_list(&doc, "class.w4-episode-list@tag.a");
        assert_eq!(items.len(), 3, "应下钻进容器，选中全部 3 个 <a>");
        let titles: Vec<_> = items.iter().filter_map(|el| el.value().attr("title")).collect();
        assert_eq!(titles, vec!["第01集", "第02集", "第03集"]);
    }

    #[test]
    fn test_select_list_keeps_leaf_when_drill_empty() {
        // 存量写法：class.item 本身就是 <a>，下钻 <a> 为空时必须回退保留自身
        let html = r#"<ul>
            <li><a class="item" href="/b/1">1</a></li>
            <li><a class="item" href="/b/2">2</a></li>
        </ul>"#;
        let doc = parse_document(html);

        let items = select_list(&doc, "class.item@tag.a");
        assert_eq!(items.len(), 2, "下钻为空应回退，不能变成 0 条");
        assert_eq!(items[0].value().attr("href"), Some("/b/1"));
    }

    #[test]
    fn test_select_list_keeps_rows_without_children() {
        // 目录里夹着没有子链接的卷标题行，不能被下钻吃掉
        let html = r#"<div class="list">
            <div class="row"><a href="/c/1">第1章</a></div>
            <div class="row"><span>第一卷 风起</span></div>
            <div class="row"><a href="/c/2">第2章</a></div>
        </div>"#;
        let doc = parse_document(html);

        let items = select_list(&doc, "class.row@tag.a");
        assert_eq!(items.len(), 3, "2 个 <a> + 1 个回退保留的卷标题行");
        assert_eq!(items[0].value().name(), "a");
        assert_eq!(items[1].value().name(), "div");
        assert_eq!(items[2].value().name(), "a");
    }

    #[test]
    fn test_select_list_chain_applies_index() {
        let html = r#"<div class="list"><a href="/1">1</a><a href="/2">2</a><a href="/3">3</a></div>"#;
        let doc = parse_document(html);

        let items = select_list(&doc, "class.list@tag.a.-1");
        assert_eq!(items.len(), 1, "索引应作用在每一层下钻结果上");
        assert_eq!(items[0].value().attr("href"), Some("/3"));
    }

    #[test]
    fn test_select_list_stops_at_extractor() {
        // 末段是取值器，不应被当成标签去下钻
        let html = r#"<div class="list"><a href="/1">1</a><a href="/2">2</a></div>"#;
        let doc = parse_document(html);

        let items = select_list(&doc, "class.list@href");
        assert_eq!(items.len(), 1, "取值器段不参与下钻，列表停在上层");
        assert_eq!(items[0].value().name(), "div");
    }

    #[test]
    fn test_select_list_combination_keeps_trailing_branch() {
        // && 在 @ 之后也必须保留后半支
        let html = r#"<div class="a"><ul><li>1</li><li>2</li></ul></div>
                      <div class="b"><span>X</span></div>"#;
        let doc = parse_document(html);

        let items = select_list(&doc, "class.a@tag.li&&class.b");
        assert_eq!(items.len(), 3, "2 个 li + 1 个 span");
    }

    #[test]
    fn test_select_list_ignores_combination_inside_regex() {
        // 正则里的 && 不能被误判为组合符
        let html = r#"<div class="list"><a href="/1">A&&B</a></div>"#;
        let doc = parse_document(html);

        let items = select_list(&doc, "class.list@tag.a##^####");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].value().name(), "a");
    }

    #[test]
    fn test_select_list_bare_tag_drills() {
        let html = r#"<ul class="list"><li>1</li><li>2</li></ul>"#;
        let doc = parse_document(html);

        let items = select_list(&doc, "class.list@li");
        assert_eq!(items.len(), 2, "裸标签名 li 应能下钻");
    }
}
