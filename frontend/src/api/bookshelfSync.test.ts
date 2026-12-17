import { beforeEach, describe, expect, it, vi } from 'vitest'

const { postMock, getMock } = vi.hoisted(() => ({ postMock: vi.fn(), getMock: vi.fn() }))

vi.mock('./http', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./http')>()
  return { ...actual, default: { post: postMock, get: getMock } }
})

import { ApiError } from './http'
import {
  getBookshelfWithMeta,
  getBookshelfWithCacheInfo,
  saveBook,
  upsertBooks,
  saveBookProgress,
  withShelfConflictRetry,
  getCachedShelfRevision,
  setCachedShelfRevision,
} from './bookshelf'

function jsonResponse<T>(data: T, headers: Record<string, string> = {}) {
  return { data, headers }
}

describe('bookshelf revision 与冲突重试', () => {
  beforeEach(() => {
    postMock.mockReset()
    getMock.mockReset()
    setCachedShelfRevision(null)
  })

  it('getBookshelfWithMeta 解析包装结构并缓存 revision', async () => {
    getMock.mockResolvedValue(
      jsonResponse({
        revision: 7,
        updatedAt: 123,
        books: [{ name: '书', author: '', bookUrl: 'u1', origin: 's' }],
      }),
    )
    const meta = await getBookshelfWithMeta()
    expect(meta.revision).toBe(7)
    expect(meta.books).toHaveLength(1)
    expect(getCachedShelfRevision()).toBe(7)
  })

  it('响应头 X-Bookshelf-Revision 更新本地 revision 缓存', async () => {
    getMock.mockResolvedValue(
      jsonResponse(
        [{ name: '书', author: '', bookUrl: 'u1', origin: 's' }],
        { 'x-bookshelf-revision': '9' },
      ),
    )
    await getBookshelfWithCacheInfo()
    expect(getCachedShelfRevision()).toBe(9)
  })

  it('saveBook 在已有 revision 时携带 If-Match', async () => {
    setCachedShelfRevision(4)
    postMock.mockResolvedValue(
      jsonResponse({ name: '书', author: '', bookUrl: 'u1', origin: 's' }, { 'x-bookshelf-revision': '5' }),
    )
    await saveBook({ name: '书', author: '', bookUrl: 'u1', origin: 's' })
    expect(postMock).toHaveBeenCalledWith(
      '/saveBook',
      expect.any(Object),
      { headers: { 'If-Match': '4' } },
    )
    expect(getCachedShelfRevision()).toBe(5)
  })

  it('upsertBooks 走原子批量接口并携带 expectedRevision 与 If-Match', async () => {
    setCachedShelfRevision(3)
    postMock.mockResolvedValue(
      jsonResponse(
        { mode: 'upsert', revision: 4, updatedAt: 1, added: 1, updated: 0, removed: 0, books: [] },
        { 'x-bookshelf-revision': '4' },
      ),
    )
    await upsertBooks([{ bookUrl: 'u1', name: '书', origin: 's' }])
    expect(postMock).toHaveBeenCalledWith(
      '/bookshelf/books/batch',
      { mode: 'upsert', books: [{ bookUrl: 'u1', name: '书', origin: 's' }], expectedRevision: 3 },
      { headers: { 'If-Match': '3' } },
    )
    expect(getCachedShelfRevision()).toBe(4)
  })

  it('409 冲突时用返回的最新书架更新缓存并重试成功', async () => {
    setCachedShelfRevision(2)
    const conflict = new ApiError('BOOKSHELF_CONFLICT', {
      status: 409,
      errorMsg: 'BOOKSHELF_CONFLICT',
      data: {
        revision: 5,
        updatedAt: 99,
        books: [{ name: '别的端新书', author: '', bookUrl: 'u9', origin: 's' }],
      },
    })
    const op = vi
      .fn()
      .mockRejectedValueOnce(conflict)
      .mockResolvedValueOnce({ ok: true })
    const onConflict = vi.fn()

    const result = await withShelfConflictRetry(op, onConflict)

    expect(result).toEqual({ ok: true })
    expect(op).toHaveBeenCalledTimes(2)
    expect(getCachedShelfRevision()).toBe(5)
    expect(onConflict).toHaveBeenCalledWith(
      expect.objectContaining({ revision: 5, updatedAt: 99 }),
    )
    expect(onConflict.mock.calls[0][0].books[0].bookUrl).toBe('u9')
  })

  it('连续冲突超过重试上限后抛出原错误', async () => {
    const conflict = new ApiError('BOOKSHELF_CONFLICT', { status: 409, data: { revision: 1, books: [] } })
    const op = vi.fn().mockRejectedValue(conflict)
    await expect(withShelfConflictRetry(op)).rejects.toBe(conflict)
    expect(op).toHaveBeenCalledTimes(3) // 首次 + 2 次重试
  })

  it('saveBookProgress 透传 clientUpdatedAt/clientId 并返回 stale 结果', async () => {
    setCachedShelfRevision(6)
    postMock.mockResolvedValue(
      jsonResponse(
        {
          accepted: false,
          reason: 'stale_progress',
          bookUrl: 'u1',
          revision: 6,
          progress: { durChapterIndex: 12, durChapterPos: 100, durChapterTime: 2000 },
        },
        { 'x-bookshelf-revision': '6' },
      ),
    )
    const result = await saveBookProgress({
      bookUrl: 'u1',
      index: 5,
      position: 10,
      clientUpdatedAt: 1000,
      clientId: 'device-a',
      source: 'reader',
    })
    expect(postMock).toHaveBeenCalledWith('/saveBookProgress', {
      bookUrl: 'u1',
      index: 5,
      position: 10,
      clientUpdatedAt: 1000,
      clientId: 'device-a',
      source: 'reader',
    })
    expect(result.accepted).toBe(false)
    expect(result.reason).toBe('stale_progress')
    expect(result.progress.durChapterIndex).toBe(12)
  })
})
