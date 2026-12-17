import { beforeEach, describe, expect, it, vi } from 'vitest'

// mock 所有依赖 API：验证合并调用哪些写接口、写了什么
const m = vi.hoisted(() => ({
  getBookshelf: vi.fn(),
  mergeBooks: vi.fn(),
  getBookGroups: vi.fn(),
  saveBookGroup: vi.fn(),
  getBookmarks: vi.fn(),
  saveBookmarks: vi.fn(),
  getReplaceRules: vi.fn(),
  saveReplaceRules: vi.fn(),
  getRssSources: vi.fn(),
  saveRssSources: vi.fn(),
  getBookSources: vi.fn(),
  saveBookSources: vi.fn(),
}))

vi.mock('../api/bookshelf', () => ({
  getBookshelf: m.getBookshelf,
  mergeBooks: m.mergeBooks,
  saveBookGroup: m.saveBookGroup,
  getBookGroups: m.getBookGroups,
  withShelfConflictRetry: vi.fn((op: () => Promise<unknown>) => op()),
}))
vi.mock('../api/bookmark', () => ({ getBookmarks: m.getBookmarks, saveBookmarks: m.saveBookmarks, deleteBookmarks: vi.fn() }))
vi.mock('../api/replaceRule', () => ({ getReplaceRules: m.getReplaceRules, saveReplaceRules: m.saveReplaceRules, deleteReplaceRules: vi.fn() }))
vi.mock('../api/rss', () => ({ getRssSources: m.getRssSources, saveRssSources: m.saveRssSources, deleteRssSource: vi.fn() }))
vi.mock('../api/source', () => ({ getBookSources: m.getBookSources, saveBookSources: m.saveBookSources, deleteAllBookSources: vi.fn() }))
vi.mock('./cleanText', () => ({ sanitizeBooks: (books: unknown) => books }))

import { mergeWebdavBackup, type WebdavBackupPayload } from './webdavBackup'
import type { Book } from '../types'

class MemStorage {
  private store = new Map<string, string>()
  getItem(k: string) { return this.store.get(k) ?? null }
  setItem(k: string, v: string) { this.store.set(k, String(v)) }
  removeItem(k: string) { this.store.delete(k) }
  clear() { this.store.clear() }
}

const book = (name: string, url: string, origin: string, durChapterTime: number): Book => ({
  name, author: '', bookUrl: url, origin, durChapterTime,
})

describe('mergeWebdavBackup', () => {
  let storage: MemStorage
  beforeEach(() => {
    storage = new MemStorage()
    ;(globalThis as any).localStorage = storage
    vi.clearAllMocks()
    m.getBookshelf.mockResolvedValue([])
    m.mergeBooks.mockResolvedValue({ revision: 2, updatedAt: 1, books: [] })
  })

  it('按 bookUrl+origin 去重，进度较新者胜出', async () => {
    m.getBookshelf.mockResolvedValue([book('A', 'u1', 'net', 100)])
    const p = payload([book('A', 'u1', 'net', 200), book('B', 'u2', 'net', 50)])
    await mergeWebdavBackup(p)
    const saved = m.mergeBooks.mock.calls[0][0] as Book[]
    expect(saved).toHaveLength(2)
    expect(saved.find((b) => b.bookUrl === 'u1')?.durChapterTime).toBe(200)
    // 当前进度更新的书不写回：只提交需要新增/更新的条目
    expect(saved.map((b) => b.bookUrl)).toContain('u1')
    expect(saved.map((b) => b.bookUrl)).toContain('u2')
  })

  it('备份中的书源/RSS/书签/净化规则按 upsert 写入，不清空现有数据', async () => {
    const p = payload([])
    p.bookSources = [{ sourceUrl: 's1' } as any]
    p.rssSources = [{ sourceUrl: 'r1' } as any]
    p.bookmarks = [{ bookUrl: 'u1' } as any]
    p.replaceRules = [{ id: 1 } as any]
    await mergeWebdavBackup(p)
    expect(m.saveBookSources).toHaveBeenCalledWith(p.bookSources)
    expect(m.saveRssSources).toHaveBeenCalledWith(p.rssSources)
    expect(m.saveBookmarks).toHaveBeenCalledWith(p.bookmarks)
    expect(m.saveReplaceRules).toHaveBeenCalledWith(p.replaceRules)
  })

  it('合并本地配置：备份覆盖同名 key，当前独有 key 保留', async () => {
    storage.setItem('xread-exact-match', 'false')
    storage.setItem('xread-search-all-default', 'true')
    const p = payload([])
    p.localState = { 'xread-exact-match': 'true' }
    await mergeWebdavBackup(p)
    // 备份值覆盖同名 key；当前独有 key 保留
    expect(storage.getItem('xread-exact-match')).toBe('true')
    expect(storage.getItem('xread-search-all-default')).toBe('true')
  })

  it('把备份中的本地书封面索引写回封面缓存（按名称+作者命中）', async () => {
    const p = payload([])
    p.localBookCovers = [
      { name: '斗破苍穹', author: '天蚕土豆', coverUrl: 'https://img.example/dpcq.jpg', intro: '简介' },
    ]
    await mergeWebdavBackup(p)
    const cache = JSON.parse(storage.getItem('xread-local-cover-cache-v1') || '{}')
    const entry = Object.values(cache)[0] as { coverUrl: string; intro?: string } | undefined
    expect(entry?.coverUrl).toBe('https://img.example/dpcq.jpg')
    expect(entry?.intro).toBe('简介')
  })

  it('无封面索引时不写缓存（兼容旧备份）', async () => {
    await mergeWebdavBackup(payload([]))
    expect(storage.getItem('xread-local-cover-cache-v1')).toBeNull()
  })

  it('旧备份（无 full 标记）的 localBookData 仍会尝试恢复正文', async () => {
    const p = payload([]) as WebdavBackupPayload & { localBookData?: unknown }
    p.localBookData = [{ bookUrl: 'local-txt:abc', files: [{ path: 'book.txt', content: 'eA==' }] }]
    await expect(mergeWebdavBackup(p)).resolves.toEqual(
      expect.objectContaining({ localBooksExpected: 1 }),
    )
  })
})

function payload(books: Book[]): WebdavBackupPayload {
  return {
    version: 1,
    createdAt: '2024-01-01T00:00:00Z',
    app: 'reader-rust-frontend',
    bookshelf: { books, groups: [] },
    bookSources: [],
    rssSources: [],
    bookmarks: [],
    replaceRules: [],
    localState: {},
  }
}
