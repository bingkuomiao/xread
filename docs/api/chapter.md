# 章节内容 API

## 获取章节正文

```
GET /reader3/getBookContent   （GET 与 POST 均支持，参数可放查询串或 JSON body）
```

请求参数:

| 参数 | 类型 | 说明 |
|------|------|------|
| `chapterUrl` | string | 章节 URL。别名 `url`、`href`（兼容） |
| `bookUrl` | string | **书籍 URL（v1.0.48.214 新增，可选）**。用于精确计算服务端缓存 key；导出/批量等已知书籍的场景应显式传入，避免反查失败导致缓存未命中而重新联网抓取 |
| `bookSourceUrl` | string | 书源 URL。别名 `origin`（兼容） |
| `bookSource` | object | 书源对象（可选） |
| `index` | number | 章节序号，与 `chapterUrl` 二选一 |
| `refresh` | number | 传非 0 时强制刷新、绕过缓存（默认走缓存） |

> **缓存 key 规则（v1.0.48.214 起）**：正文缓存 key 由 `md5(book_url)` 决定。`bookUrl` 的取值优先级为：① 请求显式传入的 `bookUrl`；② 未传时从书架按章节反查；③ 反查失败退回用 `chapterUrl` 作 key。因此**只要调用方已知书籍 URL，都应传 `bookUrl`** 以保证稳定命中缓存。未传时行为与旧版一致（对阅读器无影响，其反查通常成功）。

响应：`data` 是**正文字符串本身**（不是对象），标题/目录等信息请从章节列表接口获取。

```json
{
  "isSuccess": true,
  "data": "第一章 正文内容...\n段落二...",
  "errorMsg": ""
}
```

## 批量缓存章节（SSE 进度流）

```
GET /reader3/cacheBookSSE   （也支持 POST，JSON body）
```

查询参数 / 请求体字段:

| 字段 | 类型 | 说明 |
|------|------|------|
| `bookUrl` / `url` | string | 书籍 URL（至少一个） |
| `tocUrl` | string | 目录 URL（可选） |
| `count` | number | 缓存章节数（可选） |
| `concurrentCount` | number | 并发数（可选） |
| `refresh` | number | 非 0 强制刷新（可选） |

响应为标准 `text/event-stream`，事件 `data` 含 `cachedCount / successCount / failedCount / total` 等进度字段；`done` 事件标记结束。

> 旧文档中的 `POST /reader3/cacheBookContent` **后端未注册**，请改用本接口。

## 保存阅读进度（v237 起为字段级 LWW）

```
POST /reader3/saveBookProgress   （也支持 GET，参数放查询串；需登录）
```

请求体:

| 字段 | 类型 | 说明 |
|------|------|------|
| `bookUrl` / `url` | string | 书籍 URL（必填，别名 `searchBook.bookUrl`） |
| `index` | number | 章节序号（必填，`>= 0`；别名 `durChapterIndex`） |
| `position` | number | 章内滚动位置（可选；别名 `durChapterPos`） |
| `clientUpdatedAt` | number | 进度事件发生时间（Unix 毫秒；别名 `durChapterTime`），重试时沿用同一值 |
| `clientId` | string | 客户端标识（可选，同时间戳决胜用） |
| `source` | string | 来源标记（可选） |

```json
{
  "bookUrl": "https://...",
  "index": 12,
  "position": 350,
  "clientUpdatedAt": 1797000000000,
  "clientId": "device-a"
}
```

响应（`data` 为写入结果，不再原样回显书对象）：

```json
{
  "isSuccess": true,
  "errorMsg": "",
  "data": {
    "accepted": true,
    "reason": "updated",
    "bookUrl": "https://...",
    "revision": 42,
    "progress": {
      "durChapterIndex": 12,
      "durChapterPos": 350,
      "durChapterTime": 1797000000000,
      "durChapterTitle": "第十二章",
      "progressClientId": "device-a"
    }
  }
}
```

- **LWW 规则**：`clientUpdatedAt` 大于现有进度则接受；相等时 `clientId` 字典序大者胜（同客户端幂等接受）；小于现有进度则忽略，**仍返回 HTTP 200**，`accepted: false`、`reason: "stale_progress"`，`progress` 为服务端当前快照，客户端应回写本地。
- 客户端时间戳超前服务端 5 分钟以上时按 `now + 5min` 钳制；缺省或 `<= 0` 取服务端当前时间。
- 进度写入**不递增** `revision`，不参与书架结构冲突；响应头 `X-Bookshelf-Revision` 带当前 revision。
- `index < 0` 返回 400 `invalid_progress: index must be >= 0`；书不在书架返回 400 `书籍未加入书架`。

批量进度（v237 新增）：

```
POST /reader3/bookshelf/progress/batch
{ "clientId": "device-a", "items": [ { "bookUrl": "https://...", "index": 3, "position": 120, "clientUpdatedAt": 1797000000000 } ] }
// → data: { "revision": 42, "results": [ { "accepted": true, "reason": "updated", "bookUrl": "...", "revision": 42, "progress": { ... } } ] }
```

每项独立按 LWW 判定；书不在书架时该项 `reason: "book_not_found"`；非法项（缺 URL/index 或 index<0）直接跳过。

> 旧文档中的 `POST /reader3/saveReadProgress` **后端未注册**，请改用本接口。
> 书架多端同步（revision 条件写、409 冲突）详见 [INTEGRATION 4.5](./INTEGRATION)。

## 阅读进度读取

后端**没有**独立的 `getReadProgress` 接口。阅读进度随书籍信息返回：调用 `GET /reader3/getBookshelf`（`data.books[]`）或 `POST /reader3/getShelfBook` 取 `data.durChapterIndex` / `durChapterTitle` / `durChapterTime`（详见 [书籍管理](./book)）。

> 旧文档中的 `GET /reader3/getReadProgress` **后端未注册**，请改用 `getShelfBook`。
