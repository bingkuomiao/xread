import type { Book } from '../types'
import { sanitizeBook } from './cleanText'
import { readJson, writeJson, removeKey } from './storage'
import { getScopedKey } from './accountScope'

const RECENT_BOOKS_KEY = 'reader-recent-books'
const MAX_RECENT_BOOKS = 100
const RSS_RECENT_TTL_MS = 7 * 24 * 60 * 60 * 1000

/** 最近阅读按账号隔离：未登录用基础 key，登录后各账号独立，切换账号不残留。 */
function recentStorageKey() {
  return getScopedKey(RECENT_BOOKS_KEY)
}

export interface RecentReadBook extends Book {
  recentReadAt: number
}

export function getRecentReadBookKey(book: Pick<Book, 'bookUrl' | 'origin'>) {
  return `${book.origin || ''}::${book.bookUrl || ''}`
}

function normalizeRecentReadBook(book: Book): RecentReadBook {
  const recentReadAt = book.durChapterTime || Date.now()
  return {
    recentKind: book.recentKind || 'book',
    ...book,
    durChapterTime: recentReadAt,
    recentReadAt,
  }
}

export function loadRecentReadBooks() {
  const now = Date.now()
  return readJson<RecentReadBook[]>(
    recentStorageKey(),
    [] as RecentReadBook[],
    (parsed) => {
      if (!Array.isArray(parsed)) return null
      const next = parsed
        .filter((item): item is RecentReadBook => !!item?.bookUrl && !!item?.origin)
        .filter((item) => {
          if (item.recentKind !== 'rss') return true
          const ts = item.recentReadAt || item.durChapterTime || 0
          return now - ts <= RSS_RECENT_TTL_MS
        })
        .sort((a, b) => (b.recentReadAt || b.durChapterTime || 0) - (a.recentReadAt || a.durChapterTime || 0))
      // 本地历史记录可能是旧版本（无入口清洗时）存入的脏数据，读取时统一清洗一次，
      // 保证 recentBooks 这条本地链路与 API/SSE 入口产出一致的干净数据。
      const clean = next
        .slice(0, MAX_RECENT_BOOKS)
        .map((entry) => sanitizeBook(entry))
      // 原实现会在读取时把清洗结果回写。此处保持一致；写失败不影响返回清洗结果。
      writeJson(recentStorageKey(), clean)
      return clean
    },
  )
}

export function saveRecentReadBook(book: Book) {
  if (!book?.bookUrl || !book?.origin) return
  const key = getRecentReadBookKey(book)
  const nextEntry = normalizeRecentReadBook(book)
  const next = loadRecentReadBooks()
    .filter((item) => getRecentReadBookKey(item) !== key)
  next.unshift(nextEntry)
  writeJson(recentStorageKey(), next.slice(0, MAX_RECENT_BOOKS))
}

export function removeRecentReadBook(book: Pick<Book, 'bookUrl' | 'origin'>) {
  if (!book?.bookUrl || !book?.origin) return
  const key = getRecentReadBookKey(book)
  const next = loadRecentReadBooks().filter((item) => getRecentReadBookKey(item) !== key)
  writeJson(recentStorageKey(), next)
}

export function clearRecentReadBooks() {
  removeKey(recentStorageKey())
}
