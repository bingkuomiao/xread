use chrono::Utc;

pub fn now_ts() -> i64 {
    Utc::now().timestamp()
}

/// 毫秒级时间戳（书架 revision/updatedAt、阅读进度事件时间统一用毫秒）。
pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

/// 把毫秒时间戳格式化为 HTTP `Last-Modified` 需要的 GMT 字符串。
pub fn format_http_date(ms: i64) -> Option<String> {
    use chrono::TimeZone;
    let dt = Utc.timestamp_millis_opt(ms).single()?;
    Some(dt.format("%a, %d %b %Y %H:%M:%S GMT").to_string())
}
