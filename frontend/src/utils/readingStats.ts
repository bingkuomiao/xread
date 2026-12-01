import { ref } from 'vue'
import { readJson, writeJson } from './storage'
import { getScopedKey, getCurrentAccount } from './accountScope'
import {
  fetchReadingStatsPreference,
  saveReadingStatsPreference,
} from '../api/user'

export interface DayReadingRecord {
  date: string // YYYY-MM-DD
  seconds: number
}

export interface BookReadingRecord {
  bookUrl: string
  bookName: string
  author?: string
  coverUrl?: string
  origin?: string
  seconds: number
  lastReadAt: number
}

export interface ReadingStatsState {
  totalSeconds: number
  dailyGoalMinutes: number // 默认目标分钟数，例如 120 (2小时)
  dailyRecords: Record<string, number> // 'YYYY-MM-DD' -> seconds
  bookRecords: Record<string, BookReadingRecord> // bookUrl -> BookReadingRecord
  // 供设置页「阅读统计」展示；本文件为唯一数据源（不兼容旧版 reader-stats）。
  openedBooks: string[] // bookUrl 列表
  readChapters: string[] // `${bookUrl}#${index}` 列表
  completedBooks: string[] // bookUrl 列表
}

export const STATS_STORAGE_KEY = 'xread-reading-stats-v2'

// 响应式版本号：每次统计落盘自增。设置页的 computed 通过 summary 函数读取它，
// 从而在任何写入（阅读结束/开书/读章/设置目标）后都能重算，避免显示启动快照。
export const statsRevision = ref(0)

function asStringArray(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((v): v is string => typeof v === 'string') : []
}

function emptyState(): ReadingStatsState {
  return {
    totalSeconds: 0,
    dailyGoalMinutes: 120,
    dailyRecords: {},
    bookRecords: {},
    openedBooks: [],
    readChapters: [],
    completedBooks: [],
  }
}

function getTodayKey(d = new Date()): string {
  const year = d.getFullYear()
  const month = String(d.getMonth() + 1).padStart(2, '0')
  const date = String(d.getDate()).padStart(2, '0')
  return `${year}-${month}-${date}`
}

/** 把任意来源（本地缓存 / 服务端）的原始对象清洗成合法的统计状态。 */
export function normalizeStats(raw: unknown): ReadingStatsState {
  const record = (raw ?? {}) as Record<string, unknown>
  return {
    totalSeconds: Number(record.totalSeconds) || 0,
    dailyGoalMinutes: Number(record.dailyGoalMinutes) || 120,
    dailyRecords: (record.dailyRecords as ReadingStatsState['dailyRecords']) || {},
    bookRecords: (record.bookRecords as ReadingStatsState['bookRecords']) || {},
    openedBooks: asStringArray(record.openedBooks),
    readChapters: asStringArray(record.readChapters),
    completedBooks: asStringArray(record.completedBooks),
  }
}

export function loadReadingStats(): ReadingStatsState {
  // 只读唯一数据源 xread-reading-stats-v2（按账号隔离 key）；不再兼容旧版 reader-stats。
  // 未登录时 getScopedKey 返回基础 key，行为与历史版本一致。
  return readJson<ReadingStatsState>(
    getScopedKey(STATS_STORAGE_KEY),
    emptyState(),
    (parsed) => normalizeStats(parsed),
  )
}

export function saveReadingStats(state: ReadingStatsState) {
  writeJson(getScopedKey(STATS_STORAGE_KEY), state)
  statsRevision.value += 1
  scheduleLocalUpload()
}

// ─── 账号级同步 ───
// localStorage（按账号隔离）作为离线缓存与即时数据源；服务端 userConfig 负责跟随账号，
// 跨设备 / 备份恢复后不丢失。本地写入节流上行；登录/切换账号时从服务端拉取覆盖本地。

const LOCAL_UPLOAD_DELAY_MS = 3000
let uploadTimer: ReturnType<typeof setTimeout> | null = null
let localDirty = false

/** 本地写入后安排节流上行：合并短时间内的高频写入为一次请求。 */
function scheduleLocalUpload() {
  // 未登录（无账号）时无需上行，也避免在测试/SSR 里留下 timer。
  if (!getCurrentAccount()) return
  localDirty = true
  if (typeof setTimeout === 'undefined') return
  if (uploadTimer) clearTimeout(uploadTimer)
  uploadTimer = setTimeout(() => {
    uploadTimer = null
    void uploadCurrentStats()
  }, LOCAL_UPLOAD_DELAY_MS)
}

async function uploadCurrentStats(): Promise<void> {
  if (!localDirty) return
  localDirty = false
  await saveReadingStatsPreference(loadReadingStats() as unknown as Record<string, unknown>)
}

/** 账号切换时丢弃上一账号尚未上行的节流任务，避免把旧账号数据写到新账号。 */
function cancelPendingUpload() {
  if (uploadTimer) {
    clearTimeout(uploadTimer)
    uploadTimer = null
  }
  localDirty = false
}

/**
 * 登录后从服务端同步阅读统计：
 * - 服务端有数据：以服务端为准覆盖本地缓存（账号数据是权威源，跨设备/备份恢复生效）。
 * - 服务端无数据：把本地缓存上行作为该账号的初始值（首次使用迁移）。
 * 未登录 / 网络异常时静默，不影响本地阅读。
 */
export async function syncReadingStatsFromServer(): Promise<void> {
  cancelPendingUpload()
  // 未登录时服务端接口会返回 NEED_LOGIN，直接跳过，避免无谓请求。
  if (!getCurrentAccount()) return
  const remote = await fetchReadingStatsPreference()
  if (remote) {
    writeJson(getScopedKey(STATS_STORAGE_KEY), normalizeStats(remote))
    statsRevision.value += 1
  } else {
    await saveReadingStatsPreference(loadReadingStats() as unknown as Record<string, unknown>)
  }
}

/** 退出登录时调用：清掉待上行任务与会话编辑标记，让下次登录能干净同步新账号。 */
export function resetReadingStatsSessionMark(): void {
  cancelPendingUpload()
}

export function recordReadingTime(
  seconds: number,
  bookInfo?: { bookUrl: string; bookName: string; author?: string; coverUrl?: string; origin?: string },
) {
  if (seconds <= 0) return
  const state = loadReadingStats()
  state.totalSeconds += seconds

  const today = getTodayKey()
  state.dailyRecords[today] = (state.dailyRecords[today] || 0) + seconds

  if (bookInfo?.bookUrl) {
    const existing = state.bookRecords[bookInfo.bookUrl] || {
      bookUrl: bookInfo.bookUrl,
      bookName: bookInfo.bookName,
      author: bookInfo.author,
      coverUrl: bookInfo.coverUrl,
      origin: bookInfo.origin,
      seconds: 0,
      lastReadAt: Date.now(),
    }
    existing.seconds += seconds
    existing.lastReadAt = Date.now()
    if (bookInfo.bookName) existing.bookName = bookInfo.bookName
    if (bookInfo.author) existing.author = bookInfo.author
    if (bookInfo.coverUrl) existing.coverUrl = bookInfo.coverUrl
    if (bookInfo.origin) existing.origin = bookInfo.origin
    state.bookRecords[bookInfo.bookUrl] = existing
  }

  saveReadingStats(state)
}

export function setDailyGoal(minutes: number) {
  const state = loadReadingStats()
  state.dailyGoalMinutes = Math.max(1, minutes)
  saveReadingStats(state)
}

/**
 * 用 Set 去重追加：返回新数组与是否发生变化。
 * 既把去重判断从 O(n) 的 includes 收敛为一次 Set 构建，也顺带清掉历史重复项。
 */
function appendUnique(list: string[], value: string): { next: string[]; changed: boolean } {
  const set = new Set(list)
  if (set.has(value)) {
    return { next: list.length === set.size ? list : Array.from(set), changed: list.length !== set.size }
  }
  set.add(value)
  return { next: Array.from(set), changed: true }
}

export function markBookOpened(bookUrl: string) {
  const state = loadReadingStats()
  const { next, changed } = appendUnique(state.openedBooks, bookUrl)
  if (changed) {
    state.openedBooks = next
    saveReadingStats(state)
  }
}

export function markChapterRead(bookUrl: string, index: number, totalChapters: number) {
  const state = loadReadingStats()
  const key = `${bookUrl}#${index}`
  let changed = false
  const chapters = appendUnique(state.readChapters, key)
  if (chapters.changed) {
    state.readChapters = chapters.next
    changed = true
  }
  if (totalChapters > 0 && index >= totalChapters - 1) {
    const completed = appendUnique(state.completedBooks, bookUrl)
    if (completed.changed) {
      state.completedBooks = completed.next
      changed = true
    }
  }
  if (changed) saveReadingStats(state)
}

export function formatDuration(seconds: number): string {
  if (!seconds || seconds <= 0) return '0秒'
  const s = Math.floor(seconds % 60)
  const m = Math.floor((seconds / 60) % 60)
  const h = Math.floor(seconds / 3600)

  if (h > 0) return `${h}小时${m}分钟`
  if (m > 0) return `${m}分钟${s}秒`
  return `${s}秒`
}

/**
 * 累计阅读时长的统一格式化口径，供设置页与最近阅读页共用。
 * 规则：满 1 小时显示「X小时Y分钟」，不足 1 小时按整分显示，且保底 1 分钟
 * （即不足 1 分钟也显示「1分钟」，两处口径一致）。
 */
export function formatTotalTime(seconds: number): string {
  const totalMinutes = Math.floor(seconds / 60)
  const hours = Math.floor(totalMinutes / 60)
  const minutes = totalMinutes % 60
  return hours ? `${hours}小时${minutes}分钟` : `${Math.max(1, totalMinutes)}分钟`
}

export function getStatsSummary() {
  void statsRevision.value // 建立响应式依赖：统计落盘后消费方自动刷新
  const state = loadReadingStats()
  const today = getTodayKey()
  const todaySeconds = state.dailyRecords[today] || 0

  const now = new Date()
  const currentYear = now.getFullYear()
  const currentMonth = String(now.getMonth() + 1).padStart(2, '0')
  const monthPrefix = `${currentYear}-${currentMonth}`

  let monthSeconds = 0
  let activeDays = 0

  Object.entries(state.dailyRecords).forEach(([dateStr, sec]) => {
    if (sec > 0) {
      activeDays += 1
      if (dateStr.startsWith(monthPrefix)) {
        monthSeconds += sec
      }
    }
  })

  // 如果有总时间但 activeDays 为 0，给保底至少 1 天
  if (state.totalSeconds > 0 && activeDays === 0) {
    activeDays = 1
  }

  return {
    todaySeconds,
    monthSeconds,
    totalSeconds: state.totalSeconds,
    activeDays,
    dailyGoalMinutes: state.dailyGoalMinutes,
    dailyRecords: state.dailyRecords,
    bookRecords: state.bookRecords,
  }
}

/** 设置页「阅读统计」用的统一汇总，字段与旧版 readingStatsSummary 完全兼容。 */
export function getUnifiedSummary() {
  void statsRevision.value // 建立响应式依赖：统计落盘后设置页自动重算
  const state = loadReadingStats()
  return {
    totalSeconds: state.totalSeconds,
    totalTimeText: formatTotalTime(state.totalSeconds),
    openedBooks: state.openedBooks.length,
    readChapters: state.readChapters.length,
    completedBooks: state.completedBooks.length,
  }
}
