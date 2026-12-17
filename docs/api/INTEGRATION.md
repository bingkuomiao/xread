# 前端对接完整指南（INTEGRATION）

> 本文是面向「其他前端 / 第三方客户端」的一站式对接文档，把散落在 `docs/api/` 下各分类文档
> 以及历次接口变动归档**融合为一份**，方便开发同学只需看这一篇即可完成对接。
> 各分类文档仍然保留，用于按主题细查；本文以「能直接用」为目标，含鉴权、通用约定、
> 全接口速查、关键接口详解、变更历史与易错点。
>
> 最后更新：v1.0.48.237 / 后端 1.0.48+25（2026-12-12）

---

## 1. 基础信息

| 项 | 值 |
|------|------|
| 服务前缀 | 所有业务接口均以 `/reader3` 开头 |
| 本机默认地址 | `http://localhost:7777/reader3` |
| 数据格式 | 请求/响应均为 JSON（`application/json`），个别接口支持表单/查询串 |
| 编码 | UTF-8 |

### 1.1 统一响应包

所有接口返回同一外层结构：

```json
{
  "isSuccess": true,
  "data": { ... },
  "errorMsg": ""
}
```

失败时：

```json
{
  "isSuccess": false,
  "data": null,
  "errorMsg": "错误信息"
}
```

> 前端务必先判断 `isSuccess`，再读 `data`；成功时 `errorMsg` 为空串 `""`。

### 1.2 HTTP 方法

| 方法 | 用途 |
|------|------|
| GET | 读取资源（列表、详情、正文等，参数多放查询串） |
| POST | 写入 / 变更 / 触发任务（参数放 JSON body） |

部分接口（如 `getBookContent`）**GET 与 POST 都支持**，见后文详解。

---

## 2. 鉴权

### 2.1 三种凭证

| 凭证 | 传递方式 | 使用场景 |
|------|----------|----------|
| `accessToken` | Header `Authorization: Bearer <token>` | 登录后各大业务接口 |
| `secureKey` | Header / 特定字段 | 开启管理密码（安全模式）时 |
| query 鉴权参数 | `?accessToken=&secureKey=` | **无法设置 Header 的资源请求**（如 `<img>`、SSE、封面） |

```http
Authorization: Bearer <token>
```

登录接口见 [3.1 用户](#31-用户与鉴权-usermd)。

### 2.2 资源类请求走 query

封面、章节内本地图片由浏览器 `<img>` / SSE 直接加载，无法注入 Header，故鉴权参数**拼在 URL 查询串**。前端请统一用封装函数：

- 封面：`getCoverUrl()` → `/reader3/cover?path=...&accessToken=...`（详见 [cover.md](./cover)）
- 本地书资源：`/reader3/localEpubAsset?bookUrl=...&path=...&accessToken=...`

### 2.3 单用户 / 公开读

未开启用户系统时为单用户模式，接口通常无需 token；开启 `publicRead` 后部分读接口可匿名访问，写接口仍需授权。以 `getUserInfo` 返回的权限字段判断：

```json
{ "isLoggedIn": true, "isAdmin": false, "publicRead": true, "needSecureKey": false }
```

---

## 3. 接口分类速查

> 下表按主题分组，给出「路径 · 方法 · 一句话说明」。详细参数见对应分类文档或本文第 4 节。

### 3.1 用户与鉴权（user.md）

| 路径 | 方法 | 说明 |
|------|------|------|
| `/reader3/login` | POST | 登录，返回 token |
| `/reader3/register` | POST | 注册用户 |
| `/reader3/logout` | POST | 登出（会使 token 缓存失效） |
| `/reader3/getUserInfo` | GET | 当前用户信息与权限 |
| `/reader3/getUserList` | GET | 用户列表（管理） |
| `/reader3/addUser` | POST | 新增用户（管理） |
| `/reader3/updateUser` | POST | 更新用户（管理） |
| `/reader3/deleteUsers` | POST | 删除用户（管理） |
| `/reader3/changePassword` | POST | 修改密码 |
| `/reader3/resetPassword` | POST | 重置密码（管理） |
| `/reader3/getUserConfig` | GET | 读取用户阅读配置 |
| `/reader3/saveUserConfig` | POST | 保存用户阅读配置 |

登录请求/响应：

```jsonc
// POST /reader3/login
{ "username": "用户名", "password": "密码" }
// →
{ "isSuccess": true, "data": { "token": "jwt-string", "username": "用户名" }, "errorMsg": "" }
```

### 3.2 书源管理（book-source.md）

| 路径 | 方法 | 说明 |
|------|------|------|
| `/reader3/getBookSources` | GET | 书源列表 |
| `/reader3/getBookSource` | GET | 单个书源 |
| `/reader3/saveBookSource` | POST | 新增/更新书源 |
| `/reader3/saveBookSources` | POST | 批量保存 |
| `/reader3/deleteBookSource` | POST | 删除（`{url}`） |
| `/reader3/deleteBookSources` | POST | 批量删除（`{urls}`） |
| `/reader3/deleteAllBookSources` | POST | 删除全部 |
| `/reader3/deleteInvalidBookSources` | POST | 清理失效源 |
| `/reader3/setAsDefaultBookSources` | POST | 设为默认源 |
| `/reader3/getDefaultBookSourceOwner` | GET | 默认源归属 |
| `/reader3/importBookSources` | POST | 导入（body 为书源数组） |
| `/reader3/exportBookSources` | POST | 导出 |
| `/reader3/testBookSources` | POST | 测试可用性 |
| `/reader3/loginBookSource` | POST | 书源登录 |
| `/reader3/getAvailableBookSource` | GET | 可用来源（换源页用） |
| `/reader3/getAvailableBookSourceSSE` | GET | 可用来源 SSE（换源页实时流） |
| `/reader3/searchBookSourceSSE` | GET | 按关键词搜源 SSE |
| `/reader3/bookSourceDebugSSE` | GET | 书源调试 SSE |
| `/reader3/bookSourceProxy` | GET | 书源网络请求代理（携带源 cookies/UA） |
| `/reader3/bookSourceClientLog` | POST | 书源运行日志上报 |

### 3.3 搜索 / 详情 / 目录（search.md）

| 路径 | 方法 | 说明 |
|------|------|------|
| `/reader3/searchBook` | GET | 单源搜索（`key` / `page` / `bookSourceUrl`） |
| `/reader3/searchBookMulti` | GET | 多源搜索 |
| `/reader3/searchBookMultiSSE` | GET | 多源搜索 SSE（边搜边返回） |
| `/reader3/exploreBook` | GET | 发现/分类列表 |
| `/reader3/getExploreKinds` | POST | 发现分类 |
| `/reader3/getBookInfo` | GET | 书籍详情（`url`） |
| `/reader3/getChapterList` | GET | 目录（`url`=目录页或书 URL，返回章节数组含 `title/url/index`） |

### 3.4 章节内容 / 正文（chapter.md）

| 路径 | 方法 | 说明 |
|------|------|------|
| `/reader3/getBookContent` | GET + POST | **获取章节正文**（含缓存，详见第 4.1 节） |
| `/reader3/cacheBookSSE` | GET | 批量缓存章节 SSE（进度流） |
| `/reader3/deleteBookCache` | POST | 删除服务端章节缓存 |
| `/reader3/getShelfBookWithCacheInfo` | GET | 书架 + 各书已缓存章节数 |

### 3.5 书架 / 书籍 / 书签 / 分组

| 路径 | 方法 | 说明 |
|------|------|------|
| `/reader3/getBookshelf` | GET | 书架（`{revision, updatedAt, books}`，带 ETag / `X-Bookshelf-Revision`） |
| `/reader3/getShelfBook` | GET | 单本书 |
| `/reader3/saveBook` | POST | 保存/新增书（字段级合并，不覆盖较新进度；递增 revision） |
| `/reader3/saveBooks` | POST | 全量覆盖写（**必须带 `If-Match`**，否则 400） |
| `/reader3/bookshelf/books/batch` | POST | **v237 新增**：原子批量写书架，`mode: upsert \| merge \| replace`，条件写 |
| `/reader3/bookshelf/order` | POST | **v237 新增**：原子调整书架顺序（条件写） |
| `/reader3/deleteBook` | POST | 删书（递增 revision） |
| `/reader3/deleteBooks` | POST | 批量删书（递增 revision） |
| `/reader3/setBookSource` | POST | 换源（锁内原位替换，无中间态；**本地书禁用**） |
| `/reader3/saveBookProgress` | POST | 保存阅读进度（字段级 LWW，不改 revision，详见 4.4 / 4.5） |
| `/reader3/bookshelf/progress/batch` | POST | **v237 新增**：批量进度写入（每项独立 LWW） |
| `/reader3/getBookmarks` | GET | 书签列表 |
| `/reader3/saveBookmark` / `saveBookmarks` | POST | 保存书签 |
| `/reader3/deleteBookmark(s)` | POST | 删除书签 |
| `/reader3/getBookGroups` | GET | 分组列表 |
| `/reader3/saveBookGroup` / `saveBookGroupId` / `saveBookGroupOrder` | POST | 分组增删改序 |
| `/reader3/deleteBookGroup` | POST | 删除分组 |
| `/reader3/addBookGroupMulti` / `removeBookGroupMulti` | POST | 批量加入/移出分组 |

> 置顶/排序：v237 起优先用 `POST /reader3/bookshelf/order` 传 `{ bookUrls, expectedRevision }`（只改顺序，不重写整表）；
> 旧方式 `saveBooks(next)` 仍可用，但必须带 `If-Match: "bookshelf-rev-N"`，且会把整表按传入内容覆盖。
> 加书/批量导入优先用 `POST /reader3/bookshelf/books/batch`，一次原子提交，不要再「并行 saveBook + 全量 saveBooks」。
> 多端并发语义、409 冲突处理与进度 LWW 规则见 **4.5 节 多端同步**。

### 3.6 封面 / 本地资源（cover.md）

| 路径 | 方法 | 说明 |
|------|------|------|
| `/reader3/cover` | GET | **统一封面**（远程 URL 或本地 EPUB 内嵌图，详见第 4.2 节） |
| `/reader3/localEpubAsset` | GET | 读取本地 EPUB 内部资源（封面等） |

### 3.7 本地书导入 / 导出

| 路径 | 方法 | 说明 |
|------|------|------|
| `/reader3/uploadTxtBook` | POST | 导入本地 TXT |
| `/reader3/uploadEpubBook` | POST | 导入本地 EPUB |
| `/reader3/importLocalBooks` | POST | 批量导入 |
| `/reader3/exportLocalBook(s)` | POST | 导出本地书 |
| `/reader3/uploadFile` | POST | 通用文件上传 |
| `/reader3/deleteFile` | POST | 删除文件 |
| `/reader3/readSourceFile` | POST | 读取书源文件 |
| `/reader3/readRemoteSourceFile` / `readRemoteRssSourceFile` | GET | 读取远程文件 |
| `/reader3/getTxtTocRules` | GET | TXT 目录识别规则 |

### 3.8 替换规则

| 路径 | 方法 | 说明 |
|------|------|------|
| `/reader3/getReplaceRules` | GET | 规则列表 |
| `/reader3/saveReplaceRule(s)` | POST | 保存规则 |
| `/reader3/deleteReplaceRule(s)` | POST | 删除规则 |

### 3.9 RSS（rss.md）

| 路径 | 方法 | 说明 |
|------|------|------|
| `/reader3/getRssSources` | GET | 源列表 |
| `/reader3/saveRssSource(s)` | POST | 保存源 |
| `/reader3/deleteRssSource(s)` | POST | 删除源 |
| `/reader3/getRssContent` / `getRssArticles` | GET | 内容/文章 |
| `/reader3/readRssSourceFile` / `readRemoteRssSourceFile` | GET | 读取订阅源文件 |

### 3.10 WebDAV

| 路径 | 方法 | 说明 |
|------|------|------|
| `/reader3/webdav/*path` | GET | 列目录/读文件（`*path` 为相对路径） |
| `/reader3/uploadFileToWebdav` | POST | 上传 |
| `/reader3/deleteWebdavFile(List)` | POST | 删除 |
| `/reader3/getWebdavFile(List)` | GET | 读取 |
| `/reader3/createWebdavFolder` | POST | 在指定目录下创建文件夹（**v1.0.48+9 起**） |

> WebDAV 有两套认证：标准 WebDAV 端点 `/reader3/webdav/*path` 面向第三方客户端，走 HTTP Basic（用户名+密码）；
> 上表中的 `uploadFileToWebdav`/`deleteWebdavFile(List)`/`createWebdavFolder` 等管理接口面向应用前端，走 accessToken 统一鉴权。
> 两者共用同一套路径安全校验与存储根目录，但认证凭证不通用。
> `createWebdavFolder` 请求体 `{ parent?: string, name: string }`（`parent` 默认 `/`），`name` 必须为单个路径段（禁止 `/`、`\`、`.`/`..` 及隐藏名），返回文件夹名；父目录须存在且不可重名。

### 3.11 AI / 视频 / 版本 / 健康

| 路径 | 方法 | 说明 |
|------|------|------|
| `/reader3/aiProxy` / `aiProxyImage` | POST | AI 文本/图片代理 |
| `/reader3/getAiModelConfig` / `saveAiModelConfig` | GET/POST | AI 模型配置 |
| `/reader3/getAiBookMemory` / `saveAiBookMemory` / `deleteAiBookMemory` | GET/POST | AI 书摘记忆 |
| `/reader3/convertVideoToMp4` | POST | 视频转码（m3u8 下载）；master playlist 自动按最高清晰度（`RESOLUTION` 高度优先，其次宽度、`BANDWIDTH`）选取子列表 |
| `/reader3/convertVideoProgress` / `convertVideoResult` / `convertVideoCancel` | GET/POST | 转码进度/结果/取消 |
| `/reader3/videoDownloadStatus` | GET | 下载状态 |
| `/reader3/getVersionUpdate` | GET | 检查新版本 |
| `/reader3/dismissVersionUpdate` | POST | 忽略该版本提示 |
| `/health` | GET | 健康检查 |

---

## 4. 关键接口详解（易错点）

### 4.1 获取章节正文 `getBookContent` ★v214 变动

**GET 与 POST 都支持**（参数可放查询串或 JSON / form body）。

| 参数 | 类型 | 说明 |
|------|------|------|
| `chapterUrl` | string | 章节 URL；别名 `url`、`href`（兼容旧调用） |
| `bookUrl` | string | **v214 新增（可选）**：书籍 URL，用于精确计算服务端缓存 key |
| `bookSourceUrl` | string | 书源 URL；别名 `origin` |
| `bookSource` | object | 书源对象（可选） |
| `index` | number | 章节序号，与 `chapterUrl` 二选一 |
| `refresh` | number | 非 0 时强制刷新、绕过缓存 |

```jsonc
// 推荐：显式传 bookUrl，稳定命中缓存
{ "chapterUrl": "https://.../ch1.html", "bookUrl": "https://.../book.html", "refresh": 0 }
// → { "isSuccess": true, "data": "第一章正文内容...\n段落二...", "errorMsg": "" }
// 注意：data 是正文字符串本身，不是对象；标题/上下章地址请从章节列表接口获取
```

> **缓存 key 规则（v214 起）**：正文缓存 key = `md5(book_url)`。`bookUrl` 取值优先级：
> ① 请求显式传入 → ② 服务端从书架按章节反查 → ③ 反查失败退回用 `chapterUrl`。
> **调用方已知书籍 URL 时务必传 `bookUrl`**（导出、批量缓存等场景），否则可能缓存未命中、
> 重复联网抓取。阅读器主流程走反查通常成功，行为与旧版一致。

### 4.2 统一封面 `getCoverUrl` ★已归档 cover.md

```
GET /reader3/cover?path=<来源>&accessToken=<token>&secureKey=<key>
```

`path` 两种形式：

1. **远程图片 URL**（网络书封面、本地书匹配到的封面）：
   `path=https%3A%2F%2Fimg.example.com%2Fcover.jpg`
   - 服务端先查本地缓存 `storage/cache/public/cover/{md5(url)}.{ext}`，未命中代下载（带 UA/Referer 破防盗链）；
   - **按文件魔数识别真实 content-type**（兼容 AVIF/JPEG 与无扩展名 URL），非 AVIF 原样透传；
   - **v1.0.48+8 起**：真实字节为 AVIF/HEIC 时后端用内置 ffmpeg 转 JPEG 返回（`Content-Type: image/jpeg`）并回写缓存，解决 KOReader/PW3 无 libavif 无法解码问题；转码失败降级返回原字节；
   - 响应头 `Cache-Control: 86400`。
2. **本地 EPUB 内嵌封面**：`path` 传内层路径整体再编码一次：
   `/reader3/localEpubAsset?bookUrl=<enc>&path=<enc>`（需登录解析用户命名空间），
   响应头 `Cache-Control: private, max-age=3600`；内嵌图若为 AVIF/HEIC 同样转 JPEG。

> 错误码：本地资源未登录返回 **400**（`errorMsg=NEED_LOGIN`），**不是 401**；远程封面下载失败返回 404。判断登录态请看响应体 `errorMsg`，不要用 401。

字段取值：前端按 `customCoverUrl || coverUrl`。本地书无封面时由「换源页搜索结果」静默匹配写回 `customCoverUrl`（见第 5 节）。

### 4.3 缓存 / 导出任务（SSE）

`cacheBookSSE` 是 SSE 进度流，事件：
- `message`：进度，`data` 含 `cachedCount / successCount / failedCount`；
- `end`：完成；
- `error`：中断。

前端缓存任务状态为模块级单例，关闭面板后任务仍在后台运行，进度事件继续。

### 4.4 阅读进度（v237 起为字段级 LWW）

```
读取：GET /reader3/getBookshelf → data.books[]（含 durChapterIndex / durChapterPos / durChapterTime / progressClientId）
     或 POST /reader3/getShelfBook { url }
保存：POST /reader3/saveBookProgress（JSON body 或查询串，需登录）
```

请求体：

| 字段 | 类型 | 说明 |
|------|------|------|
| `bookUrl` / `url` | string | 书籍 URL（必填，别名 `searchBook.bookUrl`） |
| `index` | number | 章节序号（必填，`>= 0`；别名 `durChapterIndex`） |
| `position` | number | 章内滚动位置（可选；别名 `durChapterPos`） |
| `clientUpdatedAt` | number | **进度事件发生时间**（Unix 毫秒；别名 `durChapterTime`）。由客户端在产生进度时记录，重试/延迟发送沿用同一个值；缺省或 `<=0` 取服务端当前时间 |
| `clientId` | string | 客户端标识（可选，同时间戳决胜用，见 4.5） |
| `source` | string | 来源标记（可选，仅透传记录） |

响应（`accepted=false` 也返回 HTTP 200）：

```jsonc
// 接受
{ "isSuccess": true, "errorMsg": "", "data": {
    "accepted": true, "reason": "updated",
    "bookUrl": "https://...", "revision": 42,
    "progress": { "durChapterIndex": 12, "durChapterPos": 350, "durChapterTime": 1797000000000,
                  "durChapterTitle": "第十二章", "progressClientId": "dev-a" }
} }
// 旧进度被忽略
{ "isSuccess": true, "errorMsg": "", "data": {
    "accepted": false, "reason": "stale_progress",
    "bookUrl": "https://...", "revision": 42,
    "progress": { /* 服务端当前进度快照，前端应回写本地 */ }
} }
```

- **比较规则**：`incoming > 现有` 接受；`incoming == 现有` 时按 `clientId` 字典序大者胜（同一 `clientId` 重复提交幂等接受）；`incoming < 现有` 返回 `stale_progress` 且不改书。
- **未来时间钳制**：`clientUpdatedAt > 服务端当前时间 + 5 分钟` 时按 `now + 5min` 处理，防止设备时钟异常永远胜出。
- **不递增 revision**：进度写入是字段级写入，不参与结构冲突，也不会返回 409；响应头仍带当前 `X-Bookshelf-Revision`。
- `index < 0` 返回 400 `invalid_progress: index must be >= 0`；书不在书架返回 400 `书籍未加入书架`。
- 服务端会顺带补全 `durChapterTitle` / `totalChapterNum` / `latestChapterTitle`（本地书读索引、网络书取目录，均在锁外完成）。

批量进度（v237 新增）：

```
POST /reader3/bookshelf/progress/batch
{ "clientId": "dev-a", "items": [
    { "bookUrl": "https://...", "index": 3, "position": 120, "clientUpdatedAt": 1797000000000, "durChapterTitle": "第三章" }
] }
// → { "isSuccess": true, "data": {
//      "revision": 42,
//      "results": [ { "accepted": true, "reason": "updated", "bookUrl": "https://...", "revision": 42, "progress": { ... } } ]
//   } }
```

- 每项独立按 LWW 判定，互不影响；顶层 `clientId` 作为 item 未传 `clientId` 时的默认值。
- 缺 `bookUrl`/`index` 或 `index < 0` 的项直接跳过；书不在书架时该项 `reason: "book_not_found"`。
- 仅当至少一项被接受时才写盘，同样不递增 revision。

> 旧文档中的 `getReadProgress` / `saveReadProgress` / `cacheBookContent` 均为**幽灵接口**（后端未注册），调用必得 404，请勿使用。
> 旧版秒级 `durChapterTime`（`< 1e12`）在读取/写入时自动按毫秒归一（×1000）。

### 4.5 多端同步（书架 revision + 进度 LWW）★v237 新增

一句话：**结构类写入走 revision 乐观锁（条件写），进度类写入走字段级 LWW；服务端以用户级锁串行化写入并原子落盘。**

#### 4.5.1 读取书架与版本号

`GET /reader3/getBookshelf` 的 `data` 从「书籍数组」改为对象（v237 起）：

```json
{
  "revision": 42,
  "updatedAt": 1797000000000,
  "books": [ { "bookUrl": "...", "origin": "...", "durChapterIndex": 12, "updatedAt": 1796999999000, "progressClientId": "dev-a", "...": "其余 Book 字段不变" } ]
}
```

响应头：

| 响应头 | 示例 | 说明 |
|--------|------|------|
| `ETag` | `"bookshelf-rev-42"` | 与 `revision` 一一对应，可直接回传 `If-Match` |
| `X-Bookshelf-Revision` | `42` | 所有涉及书架的接口（读/写成功）都会带当前 revision |
| `Last-Modified` | `Sat, 12 Dec 2026 10:00:00 GMT` | 对应 `updatedAt` |

> 兼容提示：前端解析时应兼容「数组（旧版）」与「对象（v237）」，拿不到 `revision` 时按 0 处理或重新拉取。

#### 4.5.2 结构类写入：条件写 + 409 冲突

以下写接口会递增 `revision`：`saveBook`、`saveBooks`、`/bookshelf/books/batch`、`/bookshelf/order`、`deleteBook(s)`、`setBookSource`、`uploadTxtBook`、`uploadEpubBook`。

条件写统一取 revision 的优先级：**`If-Match` 头 > body `expectedRevision`**。`If-Match` 接受 `"bookshelf-rev-42"`、`bookshelf-rev-42` 或纯数字 `42`（弱校验前缀 `W/` 会被剥离）。

必须带条件（否则 400）：

- `POST /reader3/saveBooks`：请求体仍是 `Book[]`，只接受 `If-Match`；缺头返回 400 `invalid_request: If-Match header or expectedRevision required`。
- `POST /reader3/bookshelf/books/batch`

```jsonc
// POST /reader3/bookshelf/books/batch
// Header: If-Match: "bookshelf-rev-42"（或 body expectedRevision: 42）
{
  "mode": "upsert",            // upsert（默认）| merge | replace
  "expectedRevision": 42,
  "books": [ /* Book[] */ ]
}
// 成功 → data:
{
  "mode": "upsert",
  "revision": 43,
  "updatedAt": 1797000001000,
  "added": 2, "updated": 1, "removed": 0,
  "books": [ /* 写入后的完整书架 */ ]
}
```

三种模式（均在同一把用户锁内一次提交、只写一次盘、只 +1 revision）：

| mode | 语义 |
|------|------|
| `upsert` | 按 `bookUrl + origin` 匹配：已存在则字段级合并（保留旧的非空字段，进度不回退），不存在则新增并**按传入顺序置顶**（列表中靠后的新书排更前，便于追加式调用） |
| `merge` | 与 `upsert` 相同的合并语义，语义化别名（WebDAV 合并恢复用） |
| `replace` | 用传入列表整体替换书架（不在列表中的书被删除并清理章节/缓存），`removed` 返回删除数量 |

- `POST /reader3/bookshelf/order`：只改顺序，不重写书籍内容。

```jsonc
{ "bookUrls": ["url-c", "url-a"], "expectedRevision": 42 }
// → data: { "revision": 43, "updatedAt": 1797000001000, "books": [ /* 完整书架 */ ] }
```

未出现在 `bookUrls` 中的书保持原有相对顺序排在后面；未知 URL 忽略。

**冲突响应（HTTP 409）**：

```json
{
  "isSuccess": false,
  "errorMsg": "BOOKSHELF_CONFLICT",
  "data": { "revision": 43, "updatedAt": 1797000001000, "books": [ /* 服务端最新书架 */ ] }
}
```

处理建议：客户端用 `data.revision` 覆盖本地缓存的 revision（并将 `data.books` 合并/替换本地书架）后重放操作；最多重试 2 次，仍冲突则提示用户刷新。所有冲突/失败/成功响应都带 `X-Bookshelf-Revision`。

#### 4.5.3 服务端并发与存储保证

- **用户级锁**：同一用户命名空间（`user_ns`）下的所有书架写操作（含单书保存、批量、排序、删书、换源、进度）在进程内异步互斥锁中串行执行，读操作在锁内读取一致快照。
- **原子写**：先写同目录临时文件 `.{name}.{pid}.{uuid}.tmp`，`write_all` + `flush` + `sync_all` 后 `rename` 覆盖，写失败清理临时文件；并发读永不看到半截 JSON。
- **文件格式 v2**：`bookshelf.json` 变为 `{ "version": 2, "revision": 42, "updatedAt": 1797000000000, "books": [...] }`。
- **旧数据迁移**：首次读到旧数组（v1）时自动迁移为 v2（`revision=1`），并先备份原文件为 `bookshelf.json.bak`；文件损坏时从可恢复条目兜底重建，不静默清空。
- **时间统一毫秒**：`durChapterTime`、`updatedAt`、`revision` 相关时间均为毫秒时间戳；旧秒级值（`< 1e12`）自动 ×1000。
- **限制**：锁为进程内锁，**不支持多个服务实例共享同一数据目录**（多副本部署需前置单实例或改用共享存储锁）。

#### 4.5.4 常见错误码

| HTTP | errorMsg / 字段 | 场景 |
|------|-----------------|------|
| 400 | `invalid_request: If-Match header or expectedRevision required` | 条件写缺版本号 |
| 400 | `invalid_request: unsupported mode xxx` | `books/batch` 的 `mode` 非法 |
| 400 | `invalid_progress: index must be >= 0` | 进度 `index` 为负 |
| 400 | `书籍未加入书架` | 给不在书架的书报进度 |
| 400 | `NEED_LOGIN` | 未登录/无写权限 |
| 409 | `BOOKSHELF_CONFLICT` | revision 不匹配，`data` 为最新书架 |
| 200 | `data.accepted=false, data.reason="stale_progress"` | 进度被较新记录覆盖，忽略且回写本地 |
| 200 | `data.results[].reason="book_not_found"` | 批量进度中该书不在书架 |

---

## 5. 本地书特别说明（重要易错点）

1. **本地书（origin=`local-txt` / `local-epub`，或 bookUrl 以 `local-txt:` / `local-epub:` 开头）禁止切换书源。**
   `setBookSource` 会改写 `book_url`/`origin`，一旦把本地书改成网络书，服务端就再也读不到本地文件。
   - v218 起：换源页对本地书**禁止执行切换**（点击提示原因），但**搜索/补封面照常工作**——
     换源页搜索结果仍用于「顺手补封面」（`maybeFillCoverFromCandidates`：取严格匹配候选的共识封面写回 `customCoverUrl`）。
   - 第三方前端请同样遵守：本地书**不要调用 `setBookSource`**。
2. 本地书正文/封面读取走本地文件服务（`local_txt_book` / `local_epub_book`），不联网。
3. 本地书封面两种来源：书源匹配得到的远程 URL（走 `cover` 形式一），或 EPUB 内嵌封面（形式二）。

---

## 6. 变更历史（融合历次接口归档）

| 版本 | 接口变动 | 说明 |
|------|----------|------|
| 文档勘误（2026-11-29） | 无接口变动，仅修正文档 | 统一响应字段名为 `isSuccess`/`errorMsg`（成功为空串）；删除 3 个未注册的幽灵接口（`cacheBookContent`/`getReadProgress`/`saveReadProgress`，改用 `cacheBookSSE`/`getShelfBook`/`saveBookProgress`）；订正 `getBookContent` 的 `data` 为正文字符串、`exportLocalBook(s)`/`readSourceFile`/`getExploreKinds` 仅 POST；补全 cover 缓存头（远程 86400 / 本地 3600） |
| v1.0.48.214 | `getBookContent` 新增 `bookUrl` 参数 | GET+POST 均支持；缓存 key=md5(book_url)；取值优先级 显式 > 反查 > chapterUrl。已归档 chapter.md |
| v1.0.48.213 及之前 | 封面统一接口 `cover` + `localEpubAsset` | 远程/本地内嵌封面收敛到一处；按魔数识别 content-type；已归档 cover.md（2026-11-27） |
| v1.0.48.216 | 无接口变动 | 章节目录缓存 + 认证缓存，纯内部性能优化，请求/响应结构不变 |
| v1.0.48.217 | 无接口变动 | 章节列表进程内缓存 + 正文格式化缓存 + 图片懒加载，纯前端/内部 |
| v1.0.48.218 | 无接口变动 | 本地书禁止切换书源（前端拦截）、书架排序同步、暗色白边、缓存页返回栈调整；**后端代码零改动，后端版本保持 1.0.48+7** |
| v1.0.48+8（前端 v1.0.48.219） | `GET /reader3/cover` 响应内容变动 | AVIF/HEIC 封面由后端用内置 ffmpeg 转 JPEG 返回（`Content-Type: image/jpeg`），解决 KOReader/PW3 无 libavif 无法解码问题；请求结构不变，仅响应类型对 AVIF/HEIC 变化。**后端版本升至 1.0.48+8**；已归档 cover.md |
| v1.0.48+9（前端 v1.0.48.221） | 新增 `POST /reader3/createWebdavFolder` | 面向应用前端的 WebDAV 管理接口（accessToken 鉴权），在指定目录下创建文件夹；请求体 `{ parent?, name }`，含路径穿越防护。**后端版本升至 1.0.48+9**；已归档 INTEGRATION.md 3.10 节 |
| v1.0.48.237（后端 1.0.48+25） | 书架多端同步改造（新增 3 接口 + 多个接口响应/语义变动） | ① `GET /reader3/getBookshelf` 返回 `{revision, updatedAt, books}`（兼容数组解析），响应头带 `ETag: "bookshelf-rev-N"` / `X-Bookshelf-Revision` / `Last-Modified`；② 所有书架写类接口响应带 `X-Bookshelf-Revision`，成功写递增 `revision`；③ 新增 `POST /reader3/bookshelf/books/batch`（`mode: upsert\|merge\|replace`，条件写）、`POST /reader3/bookshelf/order`（条件写排序）、`POST /reader3/bookshelf/progress/batch`（批量进度）；④ `POST /reader3/saveBooks` 改为强制条件写（`If-Match` 必填，冲突 409 `BOOKSHELF_CONFLICT` + 最新书架）；⑤ `POST /reader3/saveBookProgress` 改为字段级 LWW（`clientUpdatedAt`/`clientId` 入参，返回 `{accepted, reason, bookUrl, revision, progress}`，旧进度 HTTP 200 + `stale_progress`，不递增 revision）；⑥ `saveBook` 字段级合并不再用旧快照覆盖新进度、新书置顶；`setBookSource` 锁内原位替换；⑦ 服务端用户级锁 + 原子落盘 + `bookshelf.json` v2 格式（旧数组自动迁移并备份 `.bak`）、时间统一毫秒。**后端版本升至 1.0.48+25**；详见 3.5 / 4.4 / 4.5 节 |

> 归档规则（长期）：**只要后端接口有任何变动，必须同步更新 `docs/api/` 对应文档**，
> 并在本表追加一行。另：**每次修改后端代码必须提升后端版本号**（`Cargo.toml` 的 `1.0.48+N` 加 1）并重编双架构二进制。

---

## 7. 对接检查清单

- [ ] 统一按 `{isSuccess, data, errorMsg}` 解析响应，先判 `isSuccess`。
- [ ] 登录后业务接口带 `Authorization: Bearer <token>`；资源类请求（封面/图片/SSE）鉴权走 query。
- [ ] 获取正文时传 `bookUrl`（若已知），避免缓存未命中。
- [ ] 封面用 `cover` 统一接口，按 `customCoverUrl || coverUrl` 取值，`<img>` 无法带 Header 时拼 query。
- [ ] 书架顺序调整用 `POST /reader3/bookshelf/order`（或 `saveBooks` 带 `If-Match`）；加书/批量导入用 `/reader3/bookshelf/books/batch`；收到 409 `BOOKSHELF_CONFLICT` 时用 `data.revision` + `data.books` 同步后重试（最多 2 次）。
- [ ] 报进度带 `clientUpdatedAt`（事件产生时间，重试复用）与 `clientId`；`accepted=false` 时把返回的 `progress` 回写本地，不重试、不弹窗。
- [ ] 本地书**不调用 `setBookSource`**；换源页仅用其搜索结果补封面。
- [ ] SSE 类接口用 EventSource / 流式读取，处理 `message` / `end` / `error`。
- [ ] 视频/AI 代理等长任务接口做好取消与进度轮询。

---

## 8. 相关文档

| 文档 | 主题 |
|------|------|
| [index](./index) | 概述 |
| [book-source](./book-source) | 书源管理细则 |
| [search](./search) | 搜索/详情/目录细则 |
| [chapter](./chapter) | 章节正文/缓存/进度细则 |
| [cover](./cover) | 封面与本地资源细则 |
| [user](./user) | 用户管理细则 |
| [rss](./rss) | RSS 细则 |
