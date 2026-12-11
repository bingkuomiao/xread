import { beforeEach, describe, expect, it, vi } from 'vitest'

const m = vi.hoisted(() => ({
  getBookshelf: vi.fn(),
  getBookGroups: vi.fn(async () => []),
  getBookSources: vi.fn(async () => []),
  getRssSources: vi.fn(async () => []),
  getBookmarks: vi.fn(async () => []),
  getReplaceRules: vi.fn(async () => []),
}))

vi.mock('../api/bookshelf', () => ({
  getBookshelf: m.getBookshelf,
  getBookGroups: m.getBookGroups,
}))
vi.mock('../api/source', () => ({ getBookSources: m.getBookSources }))
vi.mock('../api/rss', () => ({ getRssSources: m.getRssSources }))
vi.mock('../api/bookmark', () => ({ getBookmarks: m.getBookmarks }))
vi.mock('../api/replaceRule', () => ({ getReplaceRules: m.getReplaceRules }))
vi.mock('./cleanText', () => ({ sanitizeBooks: (b: unknown) => b }))

import {
  collectLocalBookCovers,
  createWebdavBackupPayload,
  parseWebdavBackup,
  serializeWebdavBackup,
} from './webdavBackup'
import type { Book } from '../types'

class MemStorage {
  private m = new Map<string, string>()
  getItem(k: string) { return this.m.has(k) ? this.m.get(k)! : null }
  setItem(k: string, v: string) { this.m.set(k, String(v)) }
  removeItem(k: string) { this.m.delete(k) }
  clear() { this.m.clear() }
}

const localTxt = (name: string, coverUrl: string, author = ''): Book => ({
  name,
  author,
  bookUrl: `local-txt:${name}`,
  origin: 'local-txt',
  ...(coverUrl ? { customCoverUrl: coverUrl } : {}),
})

describe('本地书备份：只备份封面+名称，不备份正文', () => {
  beforeEach(() => {
    ;(globalThis as any).localStorage = new MemStorage()
    vi.clearAllMocks()
  })

  it('collectLocalBookCovers 只收录本地书，且要求有有效封面', () => {
    const covers = collectLocalBookCovers([
      localTxt('红楼梦', 'https://img.example/hlm.jpg', '曹雪芹'),
      localTxt('无封面书', ''),
      localTxt('占位封面', 'https://x.com/default.jpg'),
      { name: '网络书', author: '', bookUrl: 'https://x.com/1', origin: 'net', coverUrl: 'https://img.example/net.jpg' } as Book,
    ])
    expect(covers).toHaveLength(1)
    expect(covers[0]).toMatchObject({
      name: '红楼梦',
      author: '曹雪芹',
      coverUrl: 'https://img.example/hlm.jpg',
    })
  })

  it('collectLocalBookCovers 按 书名+作者 去重', () => {
    const covers = collectLocalBookCovers([
      localTxt('红楼梦', 'https://img.example/a.jpg', '曹雪芹'),
      localTxt('红楼梦', 'https://img.example/b.jpg', '曹雪芹'),
      localTxt('红楼梦', 'https://img.example/c.jpg', '匿名'),
    ])
    expect(covers).toHaveLength(2)
  })

  it('createWebdavBackupPayload 产出 localBookCovers 而非 localBookData', async () => {
    m.getBookshelf.mockResolvedValue([
      localTxt('三体', 'https://img.example/3body.jpg', '刘慈欣'),
    ])
    const payload = await createWebdavBackupPayload()
    expect(payload.localBookCovers).toEqual([
      { name: '三体', author: '刘慈欣', coverUrl: 'https://img.example/3body.jpg' },
    ])
    expect((payload as any).localBookData).toBeUndefined()
    // 书架里不再包含本地书条目，避免还原后留下打不开的坏书
    expect(payload.bookshelf.books).toEqual([])
    // 往返序列化不丢字段
    const parsed = parseWebdavBackup(serializeWebdavBackup(payload))
    expect(parsed.localBookCovers?.[0]?.name).toBe('三体')
  })
})
