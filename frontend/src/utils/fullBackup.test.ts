import { describe, expect, it } from 'vitest'
import { parseWebdavBackup, serializeWebdavBackup, type WebdavBackupPayload } from './webdavBackup'

/** 全量备份的序列化 → 解析应无损保留正文与封面字节，供恢复时写回。 */
describe('全量备份 payload', () => {
  const full: WebdavBackupPayload = {
    version: 1,
    createdAt: '2026-01-01T00:00:00.000Z',
    app: 'reader-rust-frontend',
    bookshelf: {
      books: [{
        bookUrl: 'local-txt:0123456789abcdef0123456789abcdef',
        name: '本地小说',
        origin: 'local',
        customCoverUrl: 'https://example.com/cover.jpg',
      } as any],
      groups: [],
    },
    bookSources: [],
    rssSources: [],
    bookmarks: [],
    replaceRules: [],
    localState: { theme: 'dark' },
    localBookCovers: [{ name: '本地小说', coverUrl: 'https://example.com/cover.jpg' }],
    localBookData: [{
      bookUrl: 'local-txt:0123456789abcdef0123456789abcdef',
      files: [{ path: '本地小说.txt', content: 'aGVsbG8=' }],
    }],
    coverImages: [{ url: 'https://example.com/cover.jpg', ext: 'jpg', content: 'aGVsbG8=' }],
    full: true,
  }

  it('全量字段经序列化/解析后完整保留', () => {
    const parsed = parseWebdavBackup(serializeWebdavBackup(full))
    expect(parsed.full).toBe(true)
    expect(parsed.localBookData).toHaveLength(1)
    expect(parsed.localBookData![0].files[0].content).toBe('aGVsbG8=')
    expect(parsed.coverImages).toHaveLength(1)
    expect(parsed.coverImages![0].url).toBe('https://example.com/cover.jpg')
    // 全量保留本地书条目，恢复后可打开
    expect(parsed.bookshelf.books.some((b) => b.bookUrl.startsWith('local-txt:'))).toBe(true)
  })

  it('体积超限被跳过的本地书名单可往返保留', () => {
    const parsed = parseWebdavBackup(serializeWebdavBackup({ ...full, skippedLocalBooks: ['大文件书'] }))
    expect(parsed.skippedLocalBooks).toEqual(['大文件书'])
  })

  it('误选结构不符的 JSON 时给出明确错误，而不是恢复中途失败', () => {
    const bad = JSON.stringify({ version: 1, bookshelf: { books: {}, groups: [] } })
    expect(() => parseWebdavBackup(bad)).toThrow(/结构无效/)
    const bad2 = JSON.stringify({ ...full, bookSources: { a: 1 } })
    expect(() => parseWebdavBackup(bad2)).toThrow(/bookSources/)
  })

  it('轻量备份（无全量字段）解析后全量字段为空、full=false，向后兼容', () => {
    const light: WebdavBackupPayload = { ...full, full: false, localBookData: undefined, coverImages: undefined }
    const parsed = parseWebdavBackup(serializeWebdavBackup(light))
    expect(parsed.full).toBe(false)
    expect(parsed.localBookData).toEqual([])
    expect(parsed.coverImages).toEqual([])
  })

  it('目录式全量备份：保留本地书条目与目录引用，但不内嵌正文/封面字节', () => {
    const dirBackup: WebdavBackupPayload = {
      ...full,
      full: false,
      localBookData: undefined,
      coverImages: undefined,
      skippedLocalBooks: undefined,
      localBooksDir: '/local-books',
    }
    const raw = serializeWebdavBackup(dirBackup)
    // JSON 里不应出现 base64 正文或跳过名单：本地书资源都在专用目录里。
    expect(raw).not.toContain('aGVsbG8=')
    expect(raw).not.toContain('skippedLocalBooks')
    const parsed = parseWebdavBackup(raw)
    expect(parsed.localBooksDir).toBe('/local-books')
    expect(parsed.localBookData).toEqual([])
    expect(parsed.coverImages).toEqual([])
    expect(parsed.full).toBe(false)
    expect(parsed.bookshelf.books).toHaveLength(1)
  })

  it('目录引用含穿越/盘符时被丢弃；合法值一律归一到受控常量，不采信备份自带路径', () => {
    const bad = (dir: string) => serializeWebdavBackup({ ...full, localBooksDir: dir })
    expect(parseWebdavBackup(bad('/../etc')).localBooksDir).toBe('')
    expect(parseWebdavBackup(bad('C:\\x')).localBooksDir).toBe('')
    // 即便备份里写了任意子目录，也强制归一到 /local-books，避免恢复接口被指向别的目录。
    expect(parseWebdavBackup(bad('/a/./b')).localBooksDir).toBe('/local-books')
    expect(parseWebdavBackup(bad('evil/custom/dir')).localBooksDir).toBe('/local-books')
  })
})
