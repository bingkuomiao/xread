import { describe, it, expect, beforeEach, vi } from 'vitest'

// ── 内存服务端：模拟 userConfig.readingStats ──
let serverStats: Record<string, unknown> | null = null
const fetchReadingStatsPreference = vi.fn(async () => serverStats)
const saveReadingStatsPreference = vi.fn(async (stats: Record<string, unknown>) => {
  serverStats = { ...stats }
})

vi.mock('../api/user', () => ({
  fetchReadingStatsPreference: () => fetchReadingStatsPreference(),
  saveReadingStatsPreference: (s: Record<string, unknown>) => saveReadingStatsPreference(s),
}))

// ── 账号作用域：用模块变量模拟当前账号 ──
let mockAccount = ''
vi.mock('./accountScope', () => ({
  getCurrentAccount: () => mockAccount,
  getScopedKey: (base: string) => (mockAccount ? `${base}::${mockAccount}` : base),
}))

// ── localStorage mock ──
const store = new Map<string, string>()
vi.stubGlobal('localStorage', {
  getItem: (k: string) => store.get(k) ?? null,
  setItem: (k: string, v: string) => void store.set(k, v),
  removeItem: (k: string) => void store.delete(k),
  clear: () => store.clear(),
})

const {
  STATS_STORAGE_KEY,
  syncReadingStatsFromServer,
  loadReadingStats,
  saveReadingStats,
  recordReadingTime,
  statsRevision,
} = await import('./readingStats')

describe('阅读记录账号同步', () => {
  beforeEach(() => {
    store.clear()
    serverStats = null
    mockAccount = ''
    statsRevision.value = 0
    vi.clearAllMocks()
  })

  it('未登录时不访问服务端', async () => {
    mockAccount = ''
    await syncReadingStatsFromServer()
    expect(fetchReadingStatsPreference).not.toHaveBeenCalled()
    expect(saveReadingStatsPreference).not.toHaveBeenCalled()
  })

  it('服务端有数据时覆盖本地缓存，并触发响应式更新', async () => {
    mockAccount = 'alice'
    saveReadingStats({
      totalSeconds: 10,
      dailyGoalMinutes: 120,
      dailyRecords: {},
      bookRecords: {},
      openedBooks: ['local-only'],
      readChapters: [],
      completedBooks: [],
    })
    const before = statsRevision.value

    serverStats = {
      totalSeconds: 999,
      dailyGoalMinutes: 90,
      dailyRecords: {},
      bookRecords: {},
      openedBooks: ['server-book'],
      readChapters: ['server-book#0'],
      completedBooks: [],
    }
    await syncReadingStatsFromServer()

    const loaded = loadReadingStats()
    expect(loaded.totalSeconds).toBe(999)
    expect(loaded.dailyGoalMinutes).toBe(90)
    expect(loaded.openedBooks).toEqual(['server-book'])
    expect(statsRevision.value).toBeGreaterThan(before)
  })

  it('服务端无数据时把本地缓存上行作为初始值', async () => {
    mockAccount = 'alice'
    recordReadingTime(42, { bookUrl: 'u', bookName: '书' })

    await syncReadingStatsFromServer()

    expect(saveReadingStatsPreference).toHaveBeenCalledOnce()
    expect((saveReadingStatsPreference.mock.calls[0] as unknown[])[0]).toMatchObject({
      totalSeconds: 42,
    })
  })

  it('按账号隔离本地 key：不同账号的缓存互不干扰', () => {
    mockAccount = 'alice'
    recordReadingTime(100)

    mockAccount = 'bob'
    const bobStats = loadReadingStats()
    expect(bobStats.totalSeconds).toBe(0)

    mockAccount = 'alice'
    expect(loadReadingStats().totalSeconds).toBe(100)
  })

  it('服务端脏数据被清洗：只接受合法字段', async () => {
    mockAccount = 'alice'
    serverStats = {
      totalSeconds: 500,
      openedBooks: ['ok', 123, null],
      readChapters: 'not-an-array',
      junk: 'drop',
    }
    await syncReadingStatsFromServer()
    const loaded = loadReadingStats()
    expect(loaded.totalSeconds).toBe(500)
    expect(loaded.openedBooks).toEqual(['ok'])
    expect(loaded.readChapters).toEqual([])
    expect('junk' in (loaded as unknown as Record<string, unknown>)).toBe(false)
  })

  it('STATS_STORAGE_KEY 常量存在（便于按账号拼接 key）', () => {
    expect(typeof STATS_STORAGE_KEY).toBe('string')
  })
})
