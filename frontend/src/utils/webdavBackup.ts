import { getBookmarks, deleteBookmarks, saveBookmarks } from '../api/bookmark'
import {
  deleteBookGroup,
  exportCoverImages,
  exportLocalBooksData,
  getBookGroups,
  getBookshelf,
  importCoverImages,
  importLocalBooksData,
  mergeBooks,
  replaceBookshelf,
  saveBookGroup,
  withShelfConflictRetry,
  type CoverImageBackupData,
  type LocalBookBackupData,
} from '../api/bookshelf'
import { isLocalBook } from './localBook'
import { setCachedCover } from './localCoverCache'
import { hasEffectiveCover } from './bookSourceRecommend'
import { LOCAL_BOOKS_BACKUP_DIR, restoreLocalBooksFromLocal } from '../api/localBooksBackup'
import { getReplaceRules, deleteReplaceRules, saveReplaceRules } from '../api/replaceRule'
import { getRssSources, deleteRssSource, saveRssSources } from '../api/rss'
import {
  deleteAllBookSources,
  getBookSources,
  saveBookSources,
} from '../api/source'
import type { Book, BookGroup, Bookmark, BookSource, ReplaceRule, RssSource } from '../types'
import { sanitizeBooks } from './cleanText'

const BACKUP_VERSION = 1
/** 供测试断言白名单覆盖；生产无其他调用。 */
export const LOCAL_STORAGE_KEYS = [
  'theme',
  // 本地书封面复用缓存（书名+作者 → 封面/简介）。备份它即可在「只备份名称+封面、
  // 不备份正文」的前提下，让再次导入同一本本地小说时直接命中封面，无需联网重新匹配。
  'xread-local-cover-cache-v1',
  // 阅读统计唯一数据源（不兼容旧版 reader-stats）。
  'xread-reading-stats-v2',
  'readConfig',
  'reader-themeIndex',
  'reader-isNight',
  'reader-speechConfig',
  'reader-last-session',
  'reader-currentIndex',
  'reader-source-subscriptions',
  // 界面定制（设置页「界面定制」：背景图/背景色/模糊/透明度/主题色）
  'xread-custom-ui-theme',
  // 搜索偏好（设置→搜索管理：精确匹配 / 默认全源搜索）
  'xread-exact-match',
  'xread-search-all-default',
]

export interface WebdavBackupPayload {
  version: number
  createdAt: string
  app: string
  bookshelf: {
    books: Book[]
    groups: BookGroup[]
  }
  bookSources: BookSource[]
  rssSources: RssSource[]
  bookmarks: Bookmark[]
  replaceRules: ReplaceRule[]
  localState: Record<string, string>
  /**
   * 本地书封面索引（仅名称+作者+封面URL，不含正文）。轻量备份用它替代 localBookData：
   * 恢复/合并时写入封面缓存，再次导入同名本地书即可命中封面。
   * 版本号保持 1 以兼容旧客户端解析新备份。
   */
  localBookCovers?: LocalBookCoverInfo[]
  /** 全量备份专有：本地书正文（TXT/EPUB 原文件 + 章节索引），按原 bookUrl 原样写回。 */
  localBookData?: LocalBookBackupData[]
  /** 全量备份专有：封面图片字节（base64），恢复写回缓存后离线也能显示封面。 */
  coverImages?: CoverImageBackupData[]
  /** 是否全量备份（含正文与封面字节）；缺省视为轻量，保持向后兼容。 */
  full?: boolean
  /**
   * 全量备份中因体积超限被跳过的本地书书名。这类书只进了书架元数据、没带正文，
   * 恢复后需要用户重新导入原文件；前端据此提示，避免「恢复后打不开」的静默失败。
   * 仅旧版「内嵌式」全量备份使用；目录式全量备份不再有此限制。
   */
  skippedLocalBooks?: string[]
  /**
   * 目录式全量备份专有：本地书原文件与封面存放的专用目录（相对本地备份根）。
   * 有此字段时，正文/封面不内嵌 JSON，恢复需从该目录按 bookUrl 写回。
   * 旧版内嵌式全量备份没有此字段，仍按 localBookData/coverImages 恢复。
   */
  localBooksDir?: string
}

/** 单次备份的正文预算（序列化字符数）：base64 为 ASCII，字符数≈字节数。
 *  服务端请求体上限 100MB，留出元数据/封面/JSON 结构余量，正文控制在 70MB 内。 */
const MAX_LOCAL_BOOK_DATA_CHARS = 70 * 1024 * 1024
/** 封面字节预算：本地书封面数量通常不多，8MB 足够且不会明显撑大备份。 */
const MAX_COVER_DATA_CHARS = 8 * 1024 * 1024
/** 本地书导出批大小：分批请求，避免一次性把超大书库读进内存。 */
const LOCAL_BOOK_BATCH = 4

/** 本地书封面索引条目：只记录标题、作者与封面地址，足以在重新导入时匹配封面。 */
export interface LocalBookCoverInfo {
  name: string
  author?: string
  coverUrl: string
  intro?: string
}

export function captureLocalState() {
  return LOCAL_STORAGE_KEYS.reduce<Record<string, string>>((acc, key) => {
    const value = localStorage.getItem(key)
    if (value != null) {
      acc[key] = value
    }
    return acc
  }, {})
}

/**
 * 写回本地配置：只覆盖备份中存在的键。
 * 旧备份缺少新版本新增的白名单键时，保留设备当前值——恢复旧备份不应把新功能设置
 * 静默重置为默认（此前是「缺失即删除」，属于覆盖式语义）。
 */
export function applyLocalState(localState: Record<string, string> = {}) {
  LOCAL_STORAGE_KEYS.forEach((key) => {
    const value = localState[key]
    if (value == null) return
    localStorage.setItem(key, value)
  })
}

/**
 * 生成本地书封面索引：只取「名称 + 作者 + 封面地址（+ 简介）」，
 * 不再导出 TXT/EPUB 正文与章节索引。已有的通用封面缓存（xread-local-cover-cache-v1）
 * 也会随 localState 一起备份，两条路径共同保证「再次导入同名本地书即可命中封面」。
 */
export function collectLocalBookCovers(books: Book[]): LocalBookCoverInfo[] {
  const covers: LocalBookCoverInfo[] = []
  const seen = new Set<string>()
  for (const book of books) {
    if (!isLocalBook(book)) continue
    const name = (book.name || '').trim()
    const coverUrl = (book.customCoverUrl || book.coverUrl || '').trim()
    if (!name || !hasEffectiveCover(coverUrl)) continue
    // 用 书名+作者 去重，避免同一本书的多个版本重复占空间
    const key = `${name}||${book.author || ''}`
    if (seen.has(key)) continue
    seen.add(key)
    covers.push({
      name,
      ...(book.author ? { author: book.author } : {}),
      coverUrl,
      ...(book.intro ? { intro: book.intro } : {}),
    })
  }
  return covers
}

export async function createWebdavBackupPayload(): Promise<WebdavBackupPayload> {
  const [books, groups, bookSources, rssSources, bookmarks, replaceRules] = await Promise.all([
    getBookshelf(),
    getBookGroups(),
    getBookSources(),
    getRssSources(),
    getBookmarks(),
    getReplaceRules(),
  ])

  // 只索引本地书的名称+封面，绝不导出正文（TXT/EPUB 原文件与章节索引）。
  // 这样备份体积不再随本地书大小膨胀，也避开大 multipart 导致的解析失败；
  // 恢复/再次导入时凭名称+作者命中封面缓存即可还原封面。
  const localBookCovers = collectLocalBookCovers(books)
  // 书架里也不保留本地书条目：正文没有备份，若还原出只剩元数据的本地书，
  // 点开即为打不开的坏条目。用户还原后重新导入对应文件，封面由上面的索引命中。
  const remoteBooks = books.filter((b) => !isLocalBook(b))

  return {
    version: BACKUP_VERSION,
    createdAt: new Date().toISOString(),
    app: 'reader-rust-frontend',
    bookshelf: {
      books: remoteBooks,
      groups,
    },
    bookSources,
    rssSources,
    bookmarks,
    replaceRules,
    localState: captureLocalState(),
    localBookCovers,
  }
}

/**
 * 全量备份（本地目录专用）：在轻量备份基础上，额外包含
 * - 完整书架条目（保留本地书，恢复后能直接打开）
 * - 本地书正文（TXT/EPUB 原文件 + 章节索引，base64）
 * - 封面图片字节（base64），恢复写回缓存后离线也能显示封面
 * 任一额外项导出失败都不让整场备份失败：退化为该项为空，至少保证书架/书源等元数据可恢复。
 */
export async function createFullBackupPayload(): Promise<WebdavBackupPayload> {
  const [books, groups, bookSources, rssSources, bookmarks, replaceRules] = await Promise.all([
    getBookshelf(),
    getBookGroups(),
    getBookSources(),
    getRssSources(),
    getBookmarks(),
    getReplaceRules(),
  ])

  const localBookCovers = collectLocalBookCovers(books)
  const localBooks = books.filter((b) => isLocalBook(b))
  // bookUrl → 书名，用于提示「哪些本地书因超限未备份正文」。
  const nameOf = new Map(localBooks.map((b) => [b.bookUrl, b.name || b.bookUrl]))

  // 本地书正文：分批导出并做总字节预算。超预算的书只保留书架条目（恢复后需重新导入），
  // 记录书名供界面提示——宁可显式告知，也不要生成一个必然被 100MB 请求体上限拒绝的备份。
  let localBookData: LocalBookBackupData[] = []
  const skippedLocalBooks: string[] = []
  try {
    const localUrls = localBooks.map((b) => b.bookUrl).filter(Boolean)
    let used = 0
    for (let i = 0; i < localUrls.length; i += LOCAL_BOOK_BATCH) {
      if (used >= MAX_LOCAL_BOOK_DATA_CHARS) {
        skippedLocalBooks.push(...localUrls.slice(i).map((u) => nameOf.get(u) || u))
        break
      }
      const batch = localUrls.slice(i, i + LOCAL_BOOK_BATCH)
      const part = await exportLocalBooksData(batch)
      const got = new Map<string, LocalBookBackupData>()
      for (const item of part) {
        if (item?.bookUrl) got.set(item.bookUrl, item)
      }
      for (const url of batch) {
        const item = got.get(url)
        // 后端对不存在/全部文件超限的书返回空 files。这类书必须记录为「未备份正文」，
        // 否则恢复后书架上是一条打不开的条目，用户无从得知原因。
        if (!item?.files?.length) {
          skippedLocalBooks.push(nameOf.get(url) || url)
          continue
        }
        const size = JSON.stringify(item).length
        if (used + size > MAX_LOCAL_BOOK_DATA_CHARS) {
          skippedLocalBooks.push(nameOf.get(url) || url)
          continue
        }
        used += size
        localBookData.push(item)
      }
    }
  } catch {
    // 整批导出失败：保留已拿到的部分，其余书目标记为未备份正文，避免静默残缺。
    const exported = new Set(localBookData.map((b) => b.bookUrl))
    skippedLocalBooks.push(
      ...localBooks.filter((b) => !exported.has(b.bookUrl)).map((b) => b.name || b.bookUrl),
    )
  }

  // 封面图片：只打包本地书封面（网络书封面恢复后可按 URL 重新下载，无需占用备份体积）。
  // 单张上限由后端保证（2MB），这里再做总预算裁剪，防止备份被少量大图撑爆。
  let coverImages: CoverImageBackupData[] = []
  try {
    const urls = Array.from(
      new Set(
        localBooks
          .map((b) => (b.customCoverUrl || b.coverUrl || '').trim())
          .filter((u) => u && !u.startsWith('/reader3/localEpubAsset')),
      ),
    )
    if (urls.length) {
      const exported = await exportCoverImages(urls)
      let used = 0
      for (const img of exported) {
        const size = img?.content?.length || 0
        if (!size || used + size > MAX_COVER_DATA_CHARS) continue
        used += size
        coverImages.push(img)
      }
    }
  } catch {
    coverImages = []
  }

  return {
    version: BACKUP_VERSION,
    createdAt: new Date().toISOString(),
    app: 'reader-rust-frontend',
    bookshelf: {
      // 全量保留本地书条目：正文已随 localBookData 备份，恢复后能直接打开。
      books,
      groups,
    },
    bookSources,
    rssSources,
    bookmarks,
    replaceRules,
    localState: captureLocalState(),
    localBookCovers,
    localBookData,
    coverImages,
    full: true,
    ...(skippedLocalBooks.length ? { skippedLocalBooks } : {}),
  }
}

export interface LocalDirBackupBundle {
  /** 只含元数据与目录引用的轻量 JSON（本地书条目保留，但不含正文/封面字节）。 */
  payload: WebdavBackupPayload
  /** 本地书封面 URL，供目录同步时把封面字节一并落到专用目录。 */
  coverUrls: string[]
}

/**
 * 本地目录「全量备份」的数据侧产物（新版）。
 *
 * 与旧版 createFullBackupPayload 的区别：正文与封面不再 base64 塞进 JSON，
 * 而是由调用方另调 backupLocalBooksToLocal，作为真实文件落到专用目录；
 * JSON 里只写一个目录引用。因此本地书再大也不会被 95MB 上传上限、
 * 70MB 正文预算或 48MB 单文件上限截断，用户也能直接在 NAS 里看到原文件。
 *
 * 刻意不设 full:true——那是旧版内嵌式全量备份的语义，恢复时会误走 base64 写回。
 */
export async function createLocalDirBackupBundle(): Promise<LocalDirBackupBundle> {
  const [books, groups, bookSources, rssSources, bookmarks, replaceRules] = await Promise.all([
    getBookshelf(),
    getBookGroups(),
    getBookSources(),
    getRssSources(),
    getBookmarks(),
    getReplaceRules(),
  ])

  const localBookCovers = collectLocalBookCovers(books)
  const coverUrls = Array.from(
    new Set(
      books
        .filter((b) => isLocalBook(b))
        .map((b) => (b.customCoverUrl || b.coverUrl || '').trim())
        .filter((u) => u.startsWith('http://') || u.startsWith('https://')),
    ),
  )

  return {
    payload: {
      version: BACKUP_VERSION,
      createdAt: new Date().toISOString(),
      app: 'reader-rust-frontend',
      // 保留本地书条目：恢复后书架里能直接点开，正文由专用目录写回。
      bookshelf: { books, groups },
      bookSources,
      rssSources,
      bookmarks,
      replaceRules,
      localState: captureLocalState(),
      localBookCovers,
      localBooksDir: LOCAL_BOOKS_BACKUP_DIR,
    },
    coverUrls,
  }
}

export function serializeWebdavBackup(payload: WebdavBackupPayload) {
  return JSON.stringify(payload, null, 2)
}

/** 服务端请求体上限 100MB，这里留 5MB 余量给 multipart 头与差异。 */
export const MAX_BACKUP_UPLOAD_CHARS = 95 * 1024 * 1024

/**
 * 上传前做体积拦截：超限时给出明确原因，而不是让服务端返回 413 后被笼统提示「备份失败」。
 * 本地书正文预算已按 70MB 控制，正常不会触发；此检查兜底异常数据（如超多封面）。
 */
export function assertBackupSize(content: string): void {
  if (content.length <= MAX_BACKUP_UPLOAD_CHARS) return
  const mb = (content.length / 1024 / 1024).toFixed(1)
  throw new Error(`备份体积约 ${mb}MB，超过单次上限（95MB）。请减少本地书数量或分批备份。`)
}

/**
 * 目录引用规范化：localBooksDir 只是「这是目录式全量备份」的布尔标记，
 * 真实目录路径永远由前端常量 LOCAL_BOOKS_BACKUP_DIR 决定，绝不采信备份文件里自带的路径。
 * 否则被篡改的备份可以让恢复接口把备份根下的任意目录当作本地书仓库来读，扩大攻击面。
 * 含穿越 / 盘符 / 反斜杠的非法值返回 ''（视为无此标记），其余合法非空值一律归一到受控常量。
 */
function normalizeLocalBooksDir(value: unknown): string {
  if (typeof value !== 'string') return ''
  const parts = value.trim().split('/').filter((p) => p && p !== '.')
  if (!parts.length) return ''
  if (parts.some((p) => p === '..' || p.includes('\\') || p.includes(':'))) return ''
  return LOCAL_BOOKS_BACKUP_DIR
}

export function parseWebdavBackup(raw: string) {
  const payload = JSON.parse(raw) as Partial<WebdavBackupPayload>
  if (!payload || typeof payload !== 'object') {
    throw new Error('备份文件格式无效')
  }
  if (!payload.version || !payload.bookshelf) {
    throw new Error('备份文件缺少必要字段')
  }
  // 结构校验：误选了任意 .json 文件时给出明确原因，而不是在恢复中途因字段类型不对而失败。
  if (!Array.isArray(payload.bookshelf.books) || !Array.isArray(payload.bookshelf.groups)) {
    throw new Error('备份文件结构无效：书架数据不是数组')
  }
  for (const [key, value] of Object.entries({
    bookSources: payload.bookSources,
    rssSources: payload.rssSources,
    bookmarks: payload.bookmarks,
    replaceRules: payload.replaceRules,
  })) {
    if (value != null && !Array.isArray(value)) {
      throw new Error(`备份文件结构无效：${key} 不是数组`)
    }
  }
  if (payload.localState != null && (typeof payload.localState !== 'object' || Array.isArray(payload.localState))) {
    throw new Error('备份文件结构无效：localState 格式错误')
  }
  return {
    version: payload.version,
    createdAt: payload.createdAt || new Date().toISOString(),
    app: payload.app || 'reader-rust-frontend',
    bookshelf: {
      books: sanitizeBooks(Array.isArray(payload.bookshelf.books) ? payload.bookshelf.books : []),
      groups: Array.isArray(payload.bookshelf.groups) ? payload.bookshelf.groups : [],
    },
    bookSources: payload.bookSources || [],
    rssSources: payload.rssSources || [],
    bookmarks: payload.bookmarks || [],
    replaceRules: payload.replaceRules || [],
    localState: payload.localState || {},
    localBookCovers: payload.localBookCovers || [],
    localBookData: Array.isArray(payload.localBookData) ? payload.localBookData : [],
    coverImages: Array.isArray(payload.coverImages) ? payload.coverImages : [],
    full: !!payload.full,
    skippedLocalBooks: Array.isArray(payload.skippedLocalBooks)
      ? payload.skippedLocalBooks.filter((n): n is string => typeof n === 'string')
      : [],
    localBooksDir: normalizeLocalBooksDir(payload.localBooksDir),
  } as WebdavBackupPayload
}

/**
 * 把备份里的本地书封面索引灌入封面复用缓存。
 * 新备份不再携带正文，只靠「名称+作者 → 封面」让再次导入的本地书命中封面；
 * 恢复/合并都调用。逐条写入并吞掉单条异常，避免个别脏数据影响整场恢复。
 */
function restoreLocalBookCovers(payload: WebdavBackupPayload): number {
  const covers = payload.localBookCovers || []
  let count = 0
  for (const item of covers) {
    try {
      if (!item || !item.name || !hasEffectiveCover(item.coverUrl)) continue
      setCachedCover(item.name, item.author, {
        coverUrl: item.coverUrl,
        ...(item.intro ? { intro: item.intro } : {}),
      })
      count += 1
    } catch {
      // 单条封面写缓存失败不影响其它条目与整体恢复
    }
  }
  return count
}

/**
 * 恢复全量备份专有资源：本地书正文 + 封面图片字节。
 * 轻量备份解析后这两个字段为空数组，自然跳过；旧版全量备份（有 localBookData 但无 full 标记）
 * 也能被正确恢复。任一步失败都不影响其余数据恢复。
 * - 正文按原 bookUrl 写回 storage/data/<ns>/local_books/<hash>，恢复后书架里的本地书可直接打开。
 * - 封面字节写回 public 缓存，<img> 请求同一 URL 时命中缓存，离线也能显示。
 */
/** 目录式全量备份的资源恢复结果（本地书原文件 + 封面从专用目录写回）。 */
export interface LocalDirRestoreResult {
  /** 备份书架里的本地书数量 */
  expectedBooks: number
  /** 实际写回正文的本地书数量 */
  books: number
  /** 实际写回的封面数量 */
  covers: number
  /** 专用目录里找不到对应资源而跳过的数量 */
  skipped: number
  /** 恢复接口异常信息 */
  error?: string
}

/** 恢复选项：专用目录里的本地书文件只有「本地目录」位置才读得到。 */
export interface RestoreOptions {
  restoreLocalDir?: boolean
}

/**
 * 目录式全量备份（localBooksDir 有值）把本地书正文放在专用目录，JSON 里仍保留本地书
 * 书架条目。只有从「本地目录」位置恢复才读得到该目录；若从 WebDAV 位置恢复（或把全量
 * JSON 拷到 WebDAV 后恢复），这些条目会变成「有元数据、没正文」的打不开的坏书，而覆盖式
 * 恢复又是先删后写的破坏性操作，恢复前快照也是轻量的、救不回这些条目。
 *
 * 因此：跨位置恢复目录式全量备份时，把本地书条目从写入书架中剔除，保留设备上现有的
 * 本地书（restoreWebdavBackup 的差量删除已保证本地书不被删），并在结果里回传省略数量
 * 供界面提示。旧版内嵌式全量备份（localBookData 在 JSON 里）不走此分支，行为不变。
 */
function stripLocalBooksWhenDirUnavailable(payload: WebdavBackupPayload, options: RestoreOptions): {
  books: Book[]
  stripped: number
} {
  if (!payload.localBooksDir || options.restoreLocalDir) {
    return { books: payload.bookshelf.books, stripped: 0 }
  }
  const kept = payload.bookshelf.books.filter((book) => !isLocalBook(book))
  return { books: kept, stripped: payload.bookshelf.books.length - kept.length }
}

export interface RestoreFullAssetsResult {
  /** 备份里带正文的本地书数量（有文件的书） */
  localBooksExpected: number
  /** 实际写回成功的本地书数量 */
  localBooksImported: number
  /** 备份里带封面的数量 */
  coversExpected: number
  /** 实际写回成功的封面数量 */
  coversImported: number
  /** 备份生成时因体积/文件超限而未包含正文的本地书数量（恢复后需重新导入） */
  localBooksSkipped: number
  /** 恢复过程中发生的异常（逐类最多记一条），供界面提示，不阻断主流程 */
  errors: string[]
  /** 目录式全量备份：从本地书专用目录恢复的结果 */
  localDir?: LocalDirRestoreResult
  /**
   * 目录式全量备份从 WebDAV 位置恢复时，因读不到专用目录而主动不写入书架的本地书条目数。
   * >0 表示这些书没有被恢复（书架里保留的是设备现有的本地书），界面须明确提示。
   */
  strippedLocalBooks: number
}

async function restoreFullAssets(
  payload: WebdavBackupPayload,
  options: RestoreOptions = {},
): Promise<RestoreFullAssetsResult> {
  const result: RestoreFullAssetsResult = {
    localBooksExpected: 0,
    localBooksImported: 0,
    coversExpected: 0,
    coversImported: 0,
    localBooksSkipped: (payload.skippedLocalBooks || []).length,
    errors: [],
    strippedLocalBooks: 0,
  }
  const localBookData = (payload.localBookData || []).filter((b) => b?.files?.length)
  result.localBooksExpected = new Set(localBookData.map((b) => b.bookUrl)).size
  if (localBookData.length) {
    try {
      result.localBooksImported = await importLocalBooksData(localBookData)
    } catch (error) {
      result.errors.push((error as Error).message || '本地书正文恢复失败')
    }
  }
  const coverImages = payload.coverImages || []
  result.coversExpected = coverImages.length
  if (coverImages.length) {
    try {
      result.coversImported = await importCoverImages(coverImages)
    } catch (error) {
      result.errors.push((error as Error).message || '封面恢复失败')
    }
  }

  // 目录式全量备份：正文与封面是本地书专用目录里的真实文件，JSON 只有引用。
  // 仅在「本地目录」位置恢复时可用——WebDAV 位置没有该目录，避免误报失败。
  if (payload.localBooksDir && options.restoreLocalDir) {
    const localBooks = payload.bookshelf.books.filter((b) => isLocalBook(b))
    const bookUrls = Array.from(
      new Set(localBooks.map((b) => b.bookUrl).filter((u): u is string => !!u)),
    )
    const coverUrls = Array.from(
      new Set(
        localBooks
          .map((b) => (b.customCoverUrl || b.coverUrl || '').trim())
          .filter((u) => u.startsWith('http://') || u.startsWith('https://')),
      ),
    )
    try {
      const r = await restoreLocalBooksFromLocal({
        // 目录固定为受控常量：即便 payload 是手工构造/被篡改的，也不把它的路径透传给后端。
        path: LOCAL_BOOKS_BACKUP_DIR,
        bookUrls,
        coverUrls,
      })
      result.localDir = {
        expectedBooks: bookUrls.length,
        books: r.books,
        covers: r.covers,
        skipped: r.skipped,
      }
    } catch (error) {
      result.localDir = {
        expectedBooks: bookUrls.length,
        books: 0,
        covers: 0,
        skipped: 0,
        error: (error as Error).message || '本地书备份目录恢复失败',
      }
    }
  }
  return result
}

export async function restoreWebdavBackup(
  payload: WebdavBackupPayload,
  options: RestoreOptions = {},
): Promise<RestoreFullAssetsResult> {
  const currentGroups = await getBookGroups().catch(() => [])
  const currentBooks = await getBookshelf().catch(() => [])
  const currentBookmarks = await getBookmarks().catch(() => [])
  const currentReplaceRules = await getReplaceRules().catch(() => [])
  const currentRssSources = await getRssSources().catch(() => [])

  // 后端 deleteBooks 会连带删除本地书的磁盘文件（正文/章节/封面）。
  // 轻量备份不含本地书条目与正文，若照旧「删光再写回」，从 WebDAV 恢复一次
  // 就会把设备上的本地书文件永久抹掉。这里改为差量删除：
  // - 只删除备份里没有的非本地书；
  // - 本地书一律保留（无论备份是否包含它），文件与阅读进度都不受恢复影响。
  // 目录式全量备份跨位置恢复时，剔除「正文在专用目录、当前读不到」的本地书条目，
  // 只把可独立还原的网络书写入书架；设备现有的本地书由下方的差量删除逻辑原样保留。
  const { books: restorableBooks, stripped: strippedLocalBooks } =
    stripLocalBooksWhenDirUnavailable(payload, options)
  const backupBookUrls = new Set(restorableBooks.map((book) => book.bookUrl))
  // 备份里没有的本地书：恢复后继续留在书架上（磁盘文件仍在），避免「恢复即消失」。
  // 分组会被整批重建，若原分组不在备份里，把这类书落到「未分组」，否则会指向已不存在的分组。
  const restoredGroupIds = new Set(payload.bookshelf.groups.map((group) => group.groupId))
  const preservedLocalBooks = currentBooks
    .filter((book) => isLocalBook(book) && !backupBookUrls.has(book.bookUrl))
    .map((book) => (book.group && !restoredGroupIds.has(book.group) ? { ...book, group: 0 } : book))

  await Promise.all([
    // 单项失败不阻断整场恢复：删不掉只是残留旧条目，比中断在半途（书架已清空）好得多。
    currentGroups.length
      ? Promise.all(currentGroups.map((group) => deleteBookGroup(group.groupId))).catch(() => undefined)
      : Promise.resolve(),
    currentBookmarks.length ? deleteBookmarks(currentBookmarks) : Promise.resolve(),
    currentReplaceRules.length ? deleteReplaceRules(currentReplaceRules) : Promise.resolve(),
    currentRssSources.length
      ? Promise.all(currentRssSources.map((source) => deleteRssSource({
          sourceUrl: source.sourceUrl,
          sourceName: source.sourceName,
        })))
      : Promise.resolve(),
    deleteAllBookSources().catch(() => undefined),
  ])

  if (payload.bookSources.length) {
    await saveBookSources(payload.bookSources)
  }
  if (payload.rssSources.length) {
    await saveRssSources(payload.rssSources)
  }
  for (const group of payload.bookshelf.groups) {
    await saveBookGroup(group)
  }
  // 原子全量替换：服务端在一次用户锁内替换整个书架（不在列表中的书被移除并清理缓存），
  // 带 If-Match 条件写；409 时用返回的最新 revision 重试一次。
  const booksAfterRestore = [...restorableBooks, ...preservedLocalBooks]
  await withShelfConflictRetry(() => replaceBookshelf(booksAfterRestore))
  if (payload.bookmarks.length) {
    await saveBookmarks(payload.bookmarks)
  }
  if (payload.replaceRules.length) {
    await saveReplaceRules(payload.replaceRules)
  }

  applyLocalState(payload.localState)

  // 灌入本地书封面索引（放在 applyLocalState 之后，作为增量合并到封面缓存），
  // 让再次导入同名本地书时无需联网即可命中封面。
  restoreLocalBookCovers(payload)

  // 全量备份：写回本地书正文与封面图片字节（书架元数据已保存，本地书条目可直接打开）。
  // 目录式全量备份则改为从本地书专用目录写回真实文件。返回实际写入数量，供界面提示。
  const res = await restoreFullAssets(payload, options)
  res.strippedLocalBooks = strippedLocalBooks
  return res
}

/**
 * 合并恢复：把备份数据并入当前书架，不删除任何现有数据。
 * 与 restoreWebdavBackup（覆盖式：先 deleteBooks 再整架写入）不同，本函数只做 upsert：
 * - 书籍：按 bookUrl + origin 去重，同一本取「阅读进度较新」者；
 *   用 saveBooks 全量写回（注意：saveBooks 只覆盖书架元数据，不会删本地书原文件/章节缓存，
 *   真正删缓存的是 deleteBooks，所以这里绝不能调用 deleteBooks）。
 * - 书源 / RSS / 书签 / 净化规则 / 分组：后端各 save 接口本身就是按唯一键 upsert，
 *   直接把备份项写进去即可，当前独有项自然保留。
 * - 本地配置：备份值覆盖当前同名 key，当前独有 key 保留。
 */
export async function mergeWebdavBackup(
  payload: WebdavBackupPayload,
  options: RestoreOptions = {},
): Promise<RestoreFullAssetsResult> {
  const currentBooks = await getBookshelf().catch(() => [] as Book[])

  // 阅读进度权重：优先最后阅读时间，其次最后检查时间，再退到章节序号。
  const progressOf = (b: Book) =>
    (b.durChapterTime ?? 0) || (b.lastCheckTime ?? 0) || (b.durChapterIndex ?? 0) || 0
  const identityOf = (b: Book) => `${b.bookUrl}||${b.origin}`

  // 目录式全量备份跨位置合并时，同样剔除「正文读不到」的本地书条目，
  // 避免并入一条打不开的坏书；设备现有的本地书原样保留。
  const { books: restorableBooks, stripped: strippedLocalBooks } =
    stripLocalBooksWhenDirUnavailable(payload, options)
  const merged = new Map<string, Book>()
  for (const b of currentBooks) merged.set(identityOf(b), b)
  const booksToWrite: Book[] = []
  for (const b of restorableBooks) {
    const key = identityOf(b)
    const current = merged.get(key)
    if (!current) {
      // 当前没有的新书：写入
      merged.set(key, b)
      booksToWrite.push(b)
    } else if (progressOf(b) >= progressOf(current)) {
      // 备份进度更新（或相当）：用备份覆盖，但保留当前书独有的展示字段
      const nextBook = { ...current, ...b }
      merged.set(key, nextBook)
      booksToWrite.push(nextBook)
    }
    // 当前书进度更新：保留 current，不做任何写回
  }
  // 只写入需要新增/更新的书；后端按 bookUrl 合并（进度再做一次服务端 LWW），不删除当前独有书。
  if (booksToWrite.length) {
    await withShelfConflictRetry(() => mergeBooks(booksToWrite))
  }

  // 其余数据类型：后端均为 upsert，直接写备份项即可，当前数据不删。
  if (payload.bookSources.length) await saveBookSources(payload.bookSources)
  if (payload.rssSources.length) await saveRssSources(payload.rssSources)
  for (const group of payload.bookshelf.groups) await saveBookGroup(group)
  if (payload.bookmarks.length) await saveBookmarks(payload.bookmarks)
  if (payload.replaceRules.length) await saveReplaceRules(payload.replaceRules)

  // 本地配置合并：备份覆盖同名 key，当前独有 key 保留。
  applyLocalState({ ...captureLocalState(), ...payload.localState })

  // 本地书封面索引增量合并进封面缓存（含通用缓存 key，故放在 applyLocalState 之后）。
  restoreLocalBookCovers(payload)

  // 全量备份：写回本地书正文与封面图片字节（saveBooks 已完成，本地书条目已落库）。
  // 目录式全量备份则从本地书专用目录写回真实文件。
  const res = await restoreFullAssets(payload, options)
  res.strippedLocalBooks = strippedLocalBooks
  return res
}
