import http, { ApiError } from './http'
import type { Book, BookChapter, BookGroup } from '../types'
import { appendAuthQueryParams } from '../utils/secureAccess'
import { sanitizeBook, sanitizeBooks } from '../utils/cleanText'
import { searchBookMultiOnce } from './search'
import { pickBestMetadata, isPlaceholderAuthor } from '../utils/localBookMatch'
import { isLocalBook } from '../utils/localBook'
import { getCachedCover, setCachedCover } from '../utils/localCoverCache'

/** 当前用户书架的结构版本号（来自响应头 X-Bookshelf-Revision 或 getBookshelf 响应体）。 */
let shelfRevision: number | null = null

export function getCachedShelfRevision(): number | null {
  return shelfRevision
}

export function setCachedShelfRevision(revision: number | null) {
  shelfRevision = revision
}

export interface BookshelfMeta {
  revision: number
  updatedAt: number
  books: Book[]
}

interface HeaderCarrier {
  headers?: unknown
}

function readHeader(res: unknown, name: string): string | null {
  const headers = (res as HeaderCarrier | null)?.headers
  if (!headers) return null
  const h = headers as { get?: (key: string) => unknown } & Record<string, unknown>
  const value =
    typeof h.get === 'function'
      ? h.get(name)
      : h[name] ?? h[name.toLowerCase()]
  return typeof value === 'string' && value ? value : null
}

function rememberRevisionFromResponse(res: unknown): number | null {
  const raw = readHeader(res, 'x-bookshelf-revision')
  if (!raw) return null
  const n = Number(raw)
  if (Number.isFinite(n)) {
    shelfRevision = n
    return n
  }
  return null
}

function revConfig(): { headers: { 'If-Match': string } } | undefined {
  return shelfRevision != null ? { headers: { 'If-Match': String(shelfRevision) } } : undefined
}

async function ensureRevision(): Promise<number> {
  if (shelfRevision != null) return shelfRevision
  const meta = await getBookshelfWithMeta()
  return meta.revision
}

export async function getBookshelfWithMeta(): Promise<BookshelfMeta> {
  const r = await http.get<BookshelfMeta | Book[]>('/getBookshelf')
  const data = r.data as unknown
  if (Array.isArray(data)) {
    // 兜底：万一拿到旧数组响应，按无版本处理
    rememberRevisionFromResponse(r)
    return { revision: shelfRevision ?? 0, updatedAt: 0, books: sanitizeBooks(data) }
  }
  const meta = data as Partial<BookshelfMeta>
  const revision = typeof meta.revision === 'number' ? meta.revision : 0
  shelfRevision = revision
  return {
    revision,
    updatedAt: typeof meta.updatedAt === 'number' ? meta.updatedAt : 0,
    books: sanitizeBooks(Array.isArray(meta.books) ? meta.books : []),
  }
}

export function getBookshelf() {
  return getBookshelfWithMeta().then((meta) => meta.books)
}

export function getBookshelfWithCacheInfo() {
  return http.get<Book[]>('/getShelfBookWithCacheInfo').then((r) => {
    rememberRevisionFromResponse(r)
    return sanitizeBooks(r.data)
  })
}

export function getShelfBook(url: string) {
  return http.post<Book>('/getShelfBook', { url }).then((r) => {
    rememberRevisionFromResponse(r)
    return sanitizeBook(r.data)
  })
}

export function saveBook(book: Partial<Book>) {
  const cfg = revConfig()
  const req = cfg ? http.post<Book>('/saveBook', book, cfg) : http.post<Book>('/saveBook', book)
  return req.then((r) => {
    rememberRevisionFromResponse(r)
    return sanitizeBook(r.data)
  })
}

/** 全量替换（条件写，必须带 revision；冲突 409 自动抛 ApiError，建议配合 withShelfConflictRetry）。 */
export async function saveBooks(books: Partial<Book>[]) {
  const expected = await ensureRevision()
  const r = await http.post<Book[]>('/saveBooks', books, {
    headers: { 'If-Match': String(expected) },
  })
  rememberRevisionFromResponse(r)
  return sanitizeBooks(r.data)
}

export interface BookshelfBatchResult {
  mode: string
  revision: number
  updatedAt: number
  added: number
  updated: number
  removed: number
  books: Book[]
}

async function batchBookshelf(
  mode: 'upsert' | 'merge' | 'replace',
  books: Partial<Book>[],
): Promise<BookshelfBatchResult> {
  const expected = await ensureRevision()
  const r = await http.post<BookshelfBatchResult>(
    '/bookshelf/books/batch',
    { mode, books, expectedRevision: expected },
    { headers: { 'If-Match': String(expected) } },
  )
  const data = r.data
  if (typeof data?.revision === 'number') shelfRevision = data.revision
  return {
    mode: data?.mode ?? mode,
    revision: data?.revision ?? expected + 1,
    updatedAt: data?.updatedAt ?? 0,
    added: data?.added ?? 0,
    updated: data?.updated ?? 0,
    removed: data?.removed ?? 0,
    books: sanitizeBooks(Array.isArray(data?.books) ? data.books : []),
  }
}

/** 批量新增/更新（不删除现有书，新书按传入顺序置顶）——替代前端批量加入书架的逐本 saveBook。 */
export function upsertBooks(books: Partial<Book>[]) {
  return batchBookshelf('upsert', books)
}

/** 备份合并恢复：按 bookUrl 合并，不删除当前独有书，进度走服务端 LWW。 */
export function mergeBooks(books: Partial<Book>[]) {
  return batchBookshelf('merge', books)
}

/** 备份覆盖恢复：原子全量替换书架（删除不在列表中的书并清理其缓存）。 */
export function replaceBookshelf(books: Partial<Book>[]) {
  return batchBookshelf('replace', books)
}

/** 书架排序：bookUrls 给出优先顺序，未列出的书保持原相对顺序排在后面。 */
export async function saveBookshelfOrder(bookUrls: string[]): Promise<BookshelfMeta> {
  const expected = await ensureRevision()
  const r = await http.post<BookshelfMeta>(
    '/bookshelf/order',
    { bookUrls, expectedRevision: expected },
    { headers: { 'If-Match': String(expected) } },
  )
  const data = r.data
  if (typeof data?.revision === 'number') shelfRevision = data.revision
  return {
    revision: data?.revision ?? expected + 1,
    updatedAt: data?.updatedAt ?? 0,
    books: sanitizeBooks(Array.isArray(data?.books) ? data.books : []),
  }
}

/** 409 版本冲突判定与自动重试：用服务端返回的最新书架更新缓存后重放操作。 */
export function isShelfConflictError(error: unknown): error is ApiError {
  return error instanceof ApiError && error.status === 409
}

export async function withShelfConflictRetry<T>(
  op: () => Promise<T>,
  onConflict?: (meta: BookshelfMeta) => void | Promise<void>,
  maxRetries = 2,
): Promise<T> {
  let attempt = 0
  for (;;) {
    try {
      return await op()
    } catch (error) {
      if (!isShelfConflictError(error) || attempt >= maxRetries) throw error
      attempt += 1
      const data = (error.data ?? {}) as Partial<BookshelfMeta>
      let meta: BookshelfMeta
      if (typeof data.revision === 'number') {
        shelfRevision = data.revision
        meta = {
          revision: data.revision,
          updatedAt: typeof data.updatedAt === 'number' ? data.updatedAt : 0,
          books: sanitizeBooks(Array.isArray(data.books) ? data.books : []),
        }
      } else {
        meta = await getBookshelfWithMeta()
      }
      if (onConflict) await onConflict(meta)
    }
  }
}

export interface LocalBookUploadMeta {
  name: string
  author?: string
  intro?: string
  storedFileName?: string
}

export function uploadTxtBook(file: File, meta?: LocalBookUploadMeta) {
  const formData = new FormData()
  // 上传原文件；书名/作者/简介/存储文件名均由前端解析生成后作为独立字段传给后端，
  // 后端只按值入库，不解析文件名、不生成存储名，彻底零解析。
  formData.append('file', file)
  if (meta?.name) formData.append('name', meta.name)
  if (meta?.author) formData.append('author', meta.author)
  if (meta?.intro) formData.append('intro', meta.intro)
  if (meta?.storedFileName) formData.append('storedFileName', meta.storedFileName)
  return http.post<Book>('/uploadTxtBook', formData, {
    headers: { 'Content-Type': 'multipart/form-data' },
  }).then((r) => {
    rememberRevisionFromResponse(r)
    return sanitizeBook(r.data)
  })
}

export function uploadEpubBook(file: File) {
  const formData = new FormData()
  formData.append('file', file)
  return http.post<Book>('/uploadEpubBook', formData, {
    headers: { 'Content-Type': 'multipart/form-data' },
  }).then((r) => {
    rememberRevisionFromResponse(r)
    return sanitizeBook(r.data)
  })
}

/** 读取本地 TXT 书的原始上传文件全文（原样，不切片不改写），用于原样导出。 */
export function exportLocalBookText(bookUrl: string): Promise<{ text: string; storedName: string }> {
  return http.post<{ text: string; storedName: string }>('/exportLocalBook', { bookUrl })
    .then((r) => r.data)
}

/** 本地书正文备份条目：文件内容为 base64，bookUrl 保持不变以便原样恢复。 */
export interface LocalBookFileData {
  path: string
  content: string
}
export interface LocalBookBackupData {
  bookUrl: string
  files: LocalBookFileData[]
}

/**
 * 批量导出本地书正文（原始文件 + 章节索引），供 WebDAV 备份包含正文。
 * bookUrl 原样返回，恢复时按相同 hash 写回，保证打开书签/进度对得上。
 */
export function exportLocalBooksData(bookUrls: string[]): Promise<LocalBookBackupData[]> {
  // 后端 /exportLocalBooks 直接返回 LocalBookBackupData[] 数组（ApiResponse::ok(array)），
  // http 层解包后 r.data 即数组本身。旧实现误读 r.data.books 恒为 undefined → 回退空数组，
  // 导致 WebDAV 备份静默丢失全部本地书正文。此处直接取数组并做形状防御。
  return http.post<LocalBookBackupData[]>('/exportLocalBooks', { bookUrls }, { timeout: 600000 })
    .then((r) => (Array.isArray(r.data) ? r.data : []))
}

/** 按原 bookUrl 写回本地书正文，返回成功恢复的书数。 */
export function importLocalBooksData(books: LocalBookBackupData[]): Promise<number> {
  return http.post<{ imported: number }>('/importLocalBooks', { books }, { timeout: 600000 })
    .then((r) => r.data?.imported ?? 0)
}

/** 全量备份中的单张封面图片（URL + 缓存扩展名 + base64 字节）。 */
export interface CoverImageBackupData {
  url: string
  ext: string
  content: string
}

/**
 * 批量导出封面图片字节（base64），供本地目录全量备份打包封面本身。
 * 后端按 public 缓存（或远程下载）取字节，单张失败自动跳过，返回实际导出的图片。
 */
export function exportCoverImages(urls: string[]): Promise<CoverImageBackupData[]> {
  return http.post<CoverImageBackupData[]>('/exportCoverImages', { urls }, { timeout: 600000 })
    .then((r) => (Array.isArray(r.data) ? r.data : []))
}

/** 把封面图片字节写回 public 缓存，恢复后 /reader3/cover 命中同一 URL 即可离线显示。 */
export function importCoverImages(images: CoverImageBackupData[]): Promise<number> {
  return http.post<{ imported: number }>('/importCoverImages', { images }, { timeout: 600000 })
    .then((r) => r.data?.imported ?? 0)
}

export interface EnrichResult {
  cover: boolean
  intro: boolean
  author: boolean
  searched: number
}

/**
 * 尽力为本地书补全封面/简介/作者；失败请调用方自行忽略。
 * 匹配逻辑全部在前端完成：多书源搜索 → 精确/作者锁定/打分择优 → 写回；
 * 后端只负责写回数据与展示时按需缓存封面（/reader3/cover），零匹配逻辑。
 * 按 bookUrl 做 in-flight 去重：同一本书在请求完成前的重复调用（例如多次点击刷新 +
 * 导入时刷新同时触发静默补全）复用同一个 Promise，避免并发重复搜索/下载/写回封面。
 *
 * ⚠️ 写回必须使用单本 saveBook，绝不能用 saveBooks：
 * 后端 saveBooks 是全量覆盖书架，用它写回单本会把整架清空成只剩这一本
 * （导入第二本本地书后书架只剩新书的 bug 根因）。
 */
const enrichInFlight = new Map<string, Promise<EnrichResult>>()

/**
 * 单本书写回串行队列。
 * 后端 save_book 是 read-modify-write 且无锁：批量补全时多个写回若并发，
 * 会读到同一份旧书架再各自写回，后者覆盖前者导致丢书。这里把写回串行化，
 * 保证每次 read 都发生在上一次 write 之后。
 */
let bookSaveQueue: Promise<unknown> = Promise.resolve()
function enqueueBookSave(book: Book): Promise<unknown> {
  const task = bookSaveQueue.then(() => saveBook(book))
  bookSaveQueue = task.catch(() => undefined)
  return task
}

const EMPTY_ENRICH: EnrichResult = { cover: false, intro: false, author: false, searched: 0 }

export function enrichLocalBookMeta(book: Partial<Book>): Promise<EnrichResult> {
  const key = book.bookUrl || book.name || ''
  const pending = key ? enrichInFlight.get(key) : undefined
  if (pending) return pending

  const request = (async (): Promise<EnrichResult> => {
    // 防御：补封面只针对本地书（local-txt / local-epub），网络书自带书源封面，永不进入搜索写回链路。
    // 注：调用方传的是 Partial<Book>，isLocalBook 内部已对缺失字段做容错，这里做类型收窄。
    if (!isLocalBook(book as Parameters<typeof isLocalBook>[0])) return { ...EMPTY_ENRICH }
    const name = (book.name ?? '').trim()
    if (!name || !book.bookUrl) return { ...EMPTY_ENRICH }
    // 已有封面的书直接跳过，保持幂等（与后端旧逻辑一致）。
    if (book.customCoverUrl || book.coverUrl) return { ...EMPTY_ENRICH }

    try {
      // 0. 封面复用缓存：同一本书（书名+作者）之前匹配过封面时直接复用，
      //    跳过昂贵的多书源搜索。本地书重复导入产生新 bookUrl 也能命中。
      const cached = getCachedCover(name, book.author)
      if (cached) {
        const updated: Book = {
          ...(book as Book),
          ...(cached.coverUrl ? { customCoverUrl: cached.coverUrl } : {}),
          ...(cached.intro && !(book as Book).intro ? { intro: cached.intro } : {}),
          ...(cached.author && isPlaceholderAuthor(book.author) ? { author: cached.author } : {}),
        }
        await enqueueBookSave(updated)
        return { cover: !!cached.coverUrl, intro: !!cached.intro, author: !!cached.author, searched: 0 }
      }

      // 1. 多书源聚合搜索（统一走 SSE 流式接口，与切换书源推荐同源；无 EventSource 环境自动回退普通接口）
      const candidates = await searchBookMultiOnce({ key: name })
      // 2. 前端匹配择优
      const best = pickBestMetadata(candidates, name, book.author)
      const cover = !!best.coverUrl
      const intro = !!best.intro
      const author = !!best.author
      if (!cover && !intro && !author) {
        return { ...EMPTY_ENRICH, searched: candidates.length }
      }
      // 2.5 命中结果写入复用缓存，供下次同书重复导入直接复用。
      setCachedCover(name, book.author, best)
      // 3. 按值写回：只改这四项，其余字段原样保留。
      //    必须走单本 saveBook（经串行队列），不能用全量覆盖的 saveBooks，
      //    否则会把整架清空成只剩这一本。
      const updated: Book = {
        ...(book as Book),
        ...(best.coverUrl ? { customCoverUrl: best.coverUrl } : {}),
        ...(best.intro ? { intro: best.intro } : {}),
        ...(best.author ? { author: best.author } : {}),
      }
      await enqueueBookSave(updated)
      return { cover, intro, author, searched: candidates.length }
    } catch {
      // 补全失败不影响导入/刷新主流程
      return { ...EMPTY_ENRICH }
    }
  })().finally(() => {
    if (key) enrichInFlight.delete(key)
  })

  if (key) enrichInFlight.set(key, request)
  return request
}

/**
 * 阅读页「顺手补封面」：零额外搜索，把已知封面 URL 写回本地书。
 * 仅对本地书、且当前无封面时生效（幂等），其它书一律跳过。
 * 供切换书源页复用 SSE 推荐结果中的共识封面，避免再发一次搜索请求。
 */
export async function saveLocalBookCover(book: Partial<Book>, coverUrl?: string): Promise<boolean> {
  const url = (coverUrl ?? '').trim()
  if (!url) return false
  if (!isLocalBook(book as Parameters<typeof isLocalBook>[0])) return false
  if (book.customCoverUrl || book.coverUrl) return false
  const updated: Book = { ...(book as Book), customCoverUrl: url }
  try {
    await enqueueBookSave(updated)
    return true
  } catch {
    return false
  }
}

export function deleteBook(book: Partial<Book>) {
  return http.post<string>('/deleteBook', book).then((r) => r.data)
}

export function deleteBooks(books: Partial<Book>[]) {
  return http.post<{ deleted: number }>('/deleteBooks', books).then((r) => r.data)
}

export function getBookInfo(url: string, origin?: string) {
  return http.post<Book>('/getBookInfo', { url, bookSourceUrl: origin }).then((r) => sanitizeBook(r.data))
}

export function getChapterList(params: {
  bookUrl?: string
  tocUrl?: string
  bookSourceUrl?: string
  refresh?: number
}) {
  return http.post<BookChapter[]>('/getChapterList', params).then((r) => r.data)
}

export function getBookContent(params: {
  chapterUrl?: string
  bookUrl?: string
  bookSourceUrl?: string
  index?: number
  refresh?: number
}) {
  return http.post<string>('/getBookContent', params).then((r) => r.data)
}

export interface BookProgressPayload {
  bookUrl: string
  index: number
  position?: number
  /** 进度事件发生时间（Unix 毫秒）：重试/延迟发送必须沿用事件时间，不能用发送时刻 */
  clientUpdatedAt?: number
  clientId?: string
  source?: string
}

export interface BookProgressState {
  durChapterIndex?: number
  durChapterPos?: number
  durChapterTime?: number
  durChapterTitle?: string
  progressClientId?: string
}

export interface BookProgressResult {
  accepted: boolean
  reason: string
  bookUrl: string
  revision: number
  progress: BookProgressState
}

export function saveBookProgress(params: BookProgressPayload) {
  return http.post<BookProgressResult>('/saveBookProgress', params).then((r) => {
    rememberRevisionFromResponse(r)
    if (typeof r.data?.revision === 'number') shelfRevision = r.data.revision
    return r.data
  })
}

export interface BookProgressBatchItem {
  bookUrl: string
  index: number
  position?: number
  clientUpdatedAt?: number
  clientId?: string
}

export function saveBookProgressBatch(items: BookProgressBatchItem[], clientId?: string) {
  return http
    .post<{ revision: number; results: BookProgressResult[] }>(
      '/bookshelf/progress/batch',
      { items, clientId },
    )
    .then((r) => {
      rememberRevisionFromResponse(r)
      if (typeof r.data?.revision === 'number') shelfRevision = r.data.revision
      return r.data
    })
}

export function deleteBookCache(bookUrl: string) {
  return http.post('/deleteBookCache', { bookUrl }).then((r) => r.data)
}

// ─── Groups ───
export function getBookGroups() {
  return http.get<BookGroup[]>('/getBookGroups').then((r) => r.data)
}

export function saveBookGroup(group: BookGroup) {
  return http.post<string>('/saveBookGroup', group).then((r) => r.data)
}

export function deleteBookGroup(groupId: number) {
  return http.post<string>('/deleteBookGroup', { groupId }).then((r) => r.data)
}

export function saveBookGroupId(bookUrl: string, groupId: number) {
  return http.post<string>('/saveBookGroupId', { bookUrl, groupId }).then((r) => r.data)
}

export function setBookSource(params: {
  bookUrl: string
  newUrl: string
  bookSourceUrl: string
}) {
  return http.post<Book>('/setBookSource', params).then((r) => sanitizeBook(r.data))
}

// ─── Cover helper ───
/**
 * 封面统一入口（零判断）：本地书与网络书封面都走 /reader3/cover，且一律带上鉴权参数。
 * 前端不再判断封面来源（不需区分本地书/网络书，也不看 URL 前缀形态）——
 * 后端对远程 URL 会忽略鉴权参数（仍走 public 下载），仅对本地 EPUB 资源路径使用鉴权。
 * 因此任何前端只要把 coverUrl 原值交给 path、并带上鉴权参数即可。
 */
export function getCoverUrl(coverUrl?: string) {
  if (!coverUrl) return ''
  // 已是完整 URL（绝对地址）也继续走统一接口，由后端收敛，前端不做来源判断
  const params = new URLSearchParams({ path: coverUrl })
  appendAuthQueryParams(params)
  return `/reader3/cover?${params.toString()}`
}

export function withAuthQuery(url: string) {
  if (!url.startsWith('/reader3/localEpubAsset')) return url
  const [path, rawQuery = ''] = url.split('?')
  const params = new URLSearchParams(rawQuery)
  appendAuthQueryParams(params)
  return `${path}?${params.toString()}`
}
