import { beforeEach, describe, expect, it, vi } from 'vitest'

// 覆盖式恢复的关键约束：不能因为「备份里没有本地书」就把本地书条目连文件一起删掉。
const m = vi.hoisted(() => ({
  getBookshelf: vi.fn(),
  replaceBookshelf: vi.fn(),
  getBookGroups: vi.fn(),
  saveBookGroup: vi.fn(),
  deleteBookGroup: vi.fn(),
  getBookmarks: vi.fn(),
  saveBookmarks: vi.fn(),
  deleteBookmarks: vi.fn(),
  getReplaceRules: vi.fn(),
  saveReplaceRules: vi.fn(),
  deleteReplaceRules: vi.fn(),
  getRssSources: vi.fn(),
  saveRssSources: vi.fn(),
  deleteRssSource: vi.fn(),
  getBookSources: vi.fn(),
  saveBookSources: vi.fn(),
  deleteAllBookSources: vi.fn(),
  deleteBooks: vi.fn(),
  exportLocalBooksData: vi.fn(),
  importLocalBooksData: vi.fn(),
  exportCoverImages: vi.fn(),
  importCoverImages: vi.fn(),
  restoreLocalBooksFromLocal: vi.fn(async () => ({ books: 1, covers: 1, skipped: 0 })),
}))

vi.mock('../api/bookshelf', () => ({
  getBookshelf: m.getBookshelf,
  replaceBookshelf: m.replaceBookshelf,
  withShelfConflictRetry: vi.fn((op: () => Promise<unknown>) => op()),
  getBookGroups: m.getBookGroups,
  saveBookGroup: m.saveBookGroup,
  deleteBookGroup: m.deleteBookGroup,
  deleteBooks: m.deleteBooks,
  exportLocalBooksData: m.exportLocalBooksData,
  importLocalBooksData: m.importLocalBooksData,
  exportCoverImages: m.exportCoverImages,
  importCoverImages: m.importCoverImages,
}))
vi.mock('../api/bookmark', () => ({
  getBookmarks: m.getBookmarks,
  saveBookmarks: m.saveBookmarks,
  deleteBookmarks: m.deleteBookmarks,
}))
vi.mock('../api/replaceRule', () => ({
  getReplaceRules: m.getReplaceRules,
  saveReplaceRules: m.saveReplaceRules,
  deleteReplaceRules: m.deleteReplaceRules,
}))
vi.mock('../api/rss', () => ({
  getRssSources: m.getRssSources,
  saveRssSources: m.saveRssSources,
  deleteRssSource: m.deleteRssSource,
}))
vi.mock('../api/source', () => ({
  getBookSources: m.getBookSources,
  saveBookSources: m.saveBookSources,
  deleteAllBookSources: m.deleteAllBookSources,
}))
vi.mock('./cleanText', () => ({ sanitizeBooks: (books: unknown) => books }))
vi.mock('../api/localBooksBackup', () => ({
  restoreLocalBooksFromLocal: m.restoreLocalBooksFromLocal,
  LOCAL_BOOKS_BACKUP_DIR: '/local-books',
}))

import { restoreWebdavBackup, type WebdavBackupPayload } from './webdavBackup'
import type { Book } from '../types'

class MemStorage {
  private store = new Map<string, string>()
  getItem(k: string) { return this.store.get(k) ?? null }
  setItem(k: string, v: string) { this.store.set(k, String(v)) }
  removeItem(k: string) { this.store.delete(k) }
  clear() { this.store.clear() }
}

const netBook = (name: string, url: string): Book => ({
  name, author: '', bookUrl: url, origin: 'net',
})
const localBook = (name: string, url: string): Book => ({
  name, author: '', bookUrl: url, origin: 'loc_book',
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

describe('restoreWebdavBackup 的删除范围', () => {
  beforeEach(() => {
    ;(globalThis as any).localStorage = new MemStorage()
    vi.clearAllMocks()
    m.getBookshelf.mockResolvedValue([])
    m.getBookGroups.mockResolvedValue([])
    m.getBookmarks.mockResolvedValue([])
    m.getReplaceRules.mockResolvedValue([])
    m.getRssSources.mockResolvedValue([])
    m.getBookSources.mockResolvedValue([])
    m.replaceBookshelf.mockResolvedValue({ revision: 2, updatedAt: 1, books: [] })
    m.deleteBooks.mockResolvedValue(0)
    m.deleteAllBookSources.mockResolvedValue(undefined)
    m.restoreLocalBooksFromLocal.mockResolvedValue({ books: 1, covers: 1, skipped: 0 })
  })

  it('轻量备份恢复时保留本地书，通过原子全量替换写回书架', async () => {
    m.getBookshelf.mockResolvedValue([
      netBook('网络书', 'https://a.com/1'),
      localBook('本地书', 'local-txt:0123456789abcdef0123456789abcdef'),
    ])
    await restoreWebdavBackup(payload([netBook('另一本', 'https://a.com/2')]))

    // 不再先 deleteBooks 再 saveBooks 两步写；改为单次条件全量替换
    expect(m.deleteBooks).not.toHaveBeenCalled()
    const saved = m.replaceBookshelf.mock.calls[0][0] as Book[]
    expect(saved.map((b) => b.bookUrl)).toContain('https://a.com/2')
    expect(saved.map((b) => b.bookUrl)).toContain('local-txt:0123456789abcdef0123456789abcdef')
    // 备份里没有的非本地书在替换后自然被移除
    expect(saved.map((b) => b.bookUrl)).not.toContain('https://a.com/1')
  })

  it('备份里已存在的书保留，替换结果与备份一致', async () => {
    m.getBookshelf.mockResolvedValue([netBook('同一本', 'https://a.com/1')])
    await restoreWebdavBackup(payload([netBook('同一本', 'https://a.com/1')]))
    expect(m.deleteBooks).not.toHaveBeenCalled()
    expect((m.replaceBookshelf.mock.calls[0][0] as Book[]).map((b) => b.bookUrl)).toEqual(['https://a.com/1'])
  })

  it('备份生成时被跳过的本地书数量会回传给界面', async () => {
    const p = payload([])
    p.skippedLocalBooks = ['超大书']
    const res = await restoreWebdavBackup(p)
    expect(res.localBooksSkipped).toBe(1)
  })

  it('目录式全量备份：仅在本地目录位置恢复时才从专用目录写回本地书与封面', async () => {
    const url = 'local-txt:0123456789abcdef0123456789abcdef'
    const p = payload([localBook('本地书', url)])
    p.localBooksDir = '/local-books'

    // 从 WebDAV 位置恢复：目录不在身边，不能调用恢复接口（否则必然失败）。
    await restoreWebdavBackup(p)
    expect(m.restoreLocalBooksFromLocal).not.toHaveBeenCalled()

    const res = await restoreWebdavBackup(p, { restoreLocalDir: true })
    expect(m.restoreLocalBooksFromLocal).toHaveBeenCalledWith({
      path: '/local-books',
      bookUrls: [url],
      coverUrls: [],
    })
    expect(res.localDir).toEqual({ expectedBooks: 1, books: 1, covers: 1, skipped: 0 })
  })

  it('目录恢复接口失败时记录错误，但不阻断书架/书源等元数据恢复', async () => {
    const p = payload([localBook('本地书', 'local-txt:0123456789abcdef0123456789abcdef')])
    p.localBooksDir = '/local-books'
    m.restoreLocalBooksFromLocal.mockRejectedValueOnce(new Error('目录不存在'))
    const res = await restoreWebdavBackup(p, { restoreLocalDir: true })
    expect(res.localDir?.error).toContain('目录不存在')
    expect(m.replaceBookshelf).toHaveBeenCalled()
  })

  it('目录式全量备份跨位置（WebDAV）恢复：剔除无正文的本地书条目，避免写入打不开的坏书', async () => {
    const localUrl = 'local-txt:0123456789abcdef0123456789abcdef'
    m.getBookshelf.mockResolvedValue([
      netBook('网络书', 'https://a.com/1'),
      localBook('设备现有本地书', 'local-txt:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'),
    ])
    const p = payload([
      netBook('备份网络书', 'https://a.com/2'),
      localBook('备份本地书', localUrl),
    ])
    p.localBooksDir = '/local-books'

    // 不带 restoreLocalDir（等价于从 WebDAV 位置恢复）：目录读不到。
    const res = await restoreWebdavBackup(p)
    expect(m.restoreLocalBooksFromLocal).not.toHaveBeenCalled()
    // 备份里那条没有正文的本地书不能进书架；设备现有的本地书仍保留。
    const saved = m.replaceBookshelf.mock.calls[0][0] as Book[]
    const urls = saved.map((b) => b.bookUrl)
    expect(urls).not.toContain(localUrl)
    expect(urls).toContain('https://a.com/2')
    expect(urls).toContain('local-txt:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa')
    expect(res.strippedLocalBooks).toBe(1)
  })

  it('旧版内嵌式全量备份（正文在 JSON）跨位置恢复仍保留本地书条目，不受剔除影响', async () => {
    const localUrl = 'local-txt:0123456789abcdef0123456789abcdef'
    const p = payload([localBook('本地书', localUrl)])
    // 内嵌式：无 localBooksDir，正文随 localBookData 写在 JSON 里。
    p.localBookData = [{ bookUrl: localUrl, files: [{ path: 'x.txt', content: 'eA==' }] } as any]
    const res = await restoreWebdavBackup(p)
    const saved = m.replaceBookshelf.mock.calls[0][0] as Book[]
    expect(saved.map((b) => b.bookUrl)).toContain(localUrl)
    expect(res.strippedLocalBooks).toBe(0)
  })

  it('本地目录轻量备份（无 localBooksDir）从本地位置恢复：不触发目录恢复，网络书与配置正常还原，本地书保留', async () => {
    const localUrl = 'local-txt:0123456789abcdef0123456789abcdef'
    m.getBookshelf.mockResolvedValue([
      netBook('设备网络书', 'https://a.com/old'),
      localBook('设备本地书', localUrl),
    ])
    // 轻量备份：books 只含网络书，无 localBooksDir / 无正文 / 无封面字节。
    const p = payload([netBook('备份网络书', 'https://a.com/new')])
    p.localState = { 'xread-exact-match': 'true' }

    // 从本地目录位置恢复（restoreLocalDir: true）——轻量备份也必须能正常恢复。
    const res = await restoreWebdavBackup(p, { restoreLocalDir: true })

    // 轻量备份没有目录引用，绝不能误触发专用目录恢复接口。
    expect(m.restoreLocalBooksFromLocal).not.toHaveBeenCalled()
    expect(res.localDir).toBeUndefined()
    expect(res.strippedLocalBooks).toBe(0)
    expect(res.errors).toEqual([])

    const saved = m.replaceBookshelf.mock.calls[0][0] as Book[]
    const urls = saved.map((b) => b.bookUrl)
    expect(urls).toContain('https://a.com/new') // 备份里的网络书写入
    expect(urls).not.toContain('https://a.com/old') // 备份里没有的网络书删除
    expect(urls).toContain(localUrl) // 设备上的本地书保留
    // 本地配置正常还原
    expect((globalThis as any).localStorage.getItem('xread-exact-match')).toBe('true')
  })
})
