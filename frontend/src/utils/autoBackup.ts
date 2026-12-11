import { readJson, writeJson } from './storage'
import {
  assertBackupSize,
  createLocalDirBackupBundle,
  createWebdavBackupPayload,
  serializeWebdavBackup,
} from './webdavBackup'
import { backupLocalBooksToLocal } from '../api/localBooksBackup'
import {
  listBackupFiles,
  uploadBackupText,
  deleteBackupFiles,
} from './backupStorage'

/**
 * 定时备份调度器（前端定时器实现）。
 *
 * 背景：备份内容由浏览器端聚合（书架/书源 + localStorage 配置），因此调度放在前端。
 * 应用打开时注册一个定时器，到点后自动生成 payload，按各自配置写入 WebDAV 与本地目录。
 * WebDAV 与本地目录是两套完全独立的配置：开关、间隔、保留份数、备份目录、上次备份时间互不影响。
 * 浏览器未打开时不会执行——这是纯前端定时器的固有限制；架构上后端无法读取 localStorage，
 * 故不采用后端 cron。
 *
 * WebDAV 备份目录由账号决定；本地目录根路径由安装/配置向导 BACKUP_DIR 决定（应用设置里的
 * 「可访问文件」只负责给该目录授予读写权限，不作为备份路径），页面无需配置物理路径。
 */

const CONFIG_KEY = 'xread-auto-backup-config-v2'

/** 备份间隔（小时）。预置常用档位，也允许自定义任意正整数。 */
export type AutoBackupInterval = 0 | 3 | 6 | 12 | 24 | 48 | 72 | 168

export type BackupLocation = 'webdav' | 'local'
export const BACKUP_LOCATIONS: BackupLocation[] = ['webdav', 'local']

/** 单个备份位置的一套独立配置。 */
export interface BackupTargetConfig {
  enabled: boolean
  intervalHours: number
  /** 目标目录，相对各备份根目录，如 /backups */
  targetDir: string
  /** 保留的最近备份份数；<=0 表示不自动清理 */
  keepCount: number
  /** 上次成功备份时间（毫秒时间戳） */
  lastRunAt: number
  /**
   * 是否「全量备份到本地」（仅 local 位置有效，默认 false = 轻量备份）。
   * 开启后：JSON 里保留本地书条目并写入本地书专用目录引用，本地书原文件与封面
   * 作为真实文件单独落在 <备份根>/local-books，不受体积上限限制；恢复时一并写回。
   * 关闭时本地目录与 WebDAV 一样只写轻量 JSON（书架不含本地书条目，设备上的
   * 本地书文件保持不动）。
   */
  fullBackup: boolean
}

/** 两处备份各自独立：任意一处配置变更不影响另一处。 */
export interface AutoBackupConfig {
  webdav: BackupTargetConfig
  local: BackupTargetConfig
}

function defaultTargetConfig(): BackupTargetConfig {
  return { enabled: false, intervalHours: 24, targetDir: '/backups', keepCount: 0, lastRunAt: 0, fullBackup: false }
}

export const DEFAULT_AUTO_BACKUP_CONFIG: AutoBackupConfig = {
  webdav: defaultTargetConfig(),
  local: defaultTargetConfig(),
}

export const AUTO_BACKUP_INTERVAL_OPTIONS: Array<{ value: number; label: string }> = [
  { value: 3, label: '每 3 小时' },
  { value: 6, label: '每 6 小时' },
  { value: 12, label: '每 12 小时' },
  { value: 24, label: '每天' },
  { value: 48, label: '每 2 天' },
  { value: 72, label: '每 3 天' },
  { value: 168, label: '每周' },
]

/** 规范化目录：确保以 / 开头、无尾部 /、无 . 或 .. 段（与后端 normalize_rel_path 对齐）。 */
export function normalizeBackupDir(input: string | undefined | null): string {
  const raw = (input || '').trim()
  if (!raw) return defaultTargetConfig().targetDir
  const parts = raw.split('/').filter(Boolean)
  if (parts.some((p) => p === '.' || p === '..' || p.includes('\\'))) {
    return defaultTargetConfig().targetDir
  }
  const normalized = parts.join('/')
  return normalized ? `/${normalized}` : defaultTargetConfig().targetDir
}

function normalizeTarget(parsed: unknown): BackupTargetConfig {
  const d = defaultTargetConfig()
  if (!parsed || typeof parsed !== 'object') return d
  const p = parsed as Partial<BackupTargetConfig>
  const hours = Number(p.intervalHours)
  const keep = Number(p.keepCount)
  return {
    enabled: !!p.enabled,
    intervalHours: Number.isFinite(hours) && hours > 0 ? hours : d.intervalHours,
    targetDir: normalizeBackupDir(p.targetDir),
    keepCount: Number.isFinite(keep) && keep >= 0 ? Math.floor(keep) : 0,
    lastRunAt: typeof p.lastRunAt === 'number' && p.lastRunAt > 0 ? p.lastRunAt : 0,
    // 只有本地目录位置才允许全量；旧配置缺字段默认轻量。
    fullBackup: !!p.fullBackup,
  }
}

function normalizeConfig(parsed: unknown): AutoBackupConfig | null {
  if (!parsed || typeof parsed !== 'object') return null
  const p = parsed as Partial<AutoBackupConfig>
  const webdav = normalizeTarget(p.webdav)
  // 全量备份是本地目录专有能力：WebDAV 侧无论存了什么值都按轻量处理。
  webdav.fullBackup = false
  return {
    webdav,
    local: normalizeTarget(p.local),
  }
}

export function loadAutoBackupConfig(): AutoBackupConfig {
  return readJson<AutoBackupConfig>(CONFIG_KEY, DEFAULT_AUTO_BACKUP_CONFIG, normalizeConfig)
}

export function saveAutoBackupConfig(config: AutoBackupConfig): void {
  const normalized = normalizeConfig(config) || DEFAULT_AUTO_BACKUP_CONFIG
  writeJson(CONFIG_KEY, normalized)
}

/** 单个位置是否启用。 */
export function isLocationEnabled(config: AutoBackupConfig, location: BackupLocation): boolean {
  return config[location].enabled
}

/** 任一开关开启即算启用了定时备份。 */
export function isAutoBackupEnabled(config: AutoBackupConfig): boolean {
  return BACKUP_LOCATIONS.some((loc) => config[loc].enabled)
}

/** 当前实际启用的备份位置列表。 */
export function enabledLocations(config: AutoBackupConfig): BackupLocation[] {
  return BACKUP_LOCATIONS.filter((loc) => config[loc].enabled)
}

/** 单个位置是否到点：开启 + 正间隔 + 从未备份或距该位置上次备份已超过间隔。 */
export function isTargetDue(config: AutoBackupConfig, location: BackupLocation, now = Date.now()): boolean {
  const c = config[location]
  if (!c.enabled) return false
  if (!(c.intervalHours > 0)) return false
  if (!c.lastRunAt) return true
  return now - c.lastRunAt >= c.intervalHours * 3600 * 1000
}

/** 任一位置到点即触发调度检查。 */
export function isAutoBackupDue(config: AutoBackupConfig, now = Date.now()): boolean {
  return enabledLocations(config).some((loc) => isTargetDue(config, loc, now))
}

/** 定时备份文件名：reader-backup-auto-YYYYMMDD-HHMMSS.json。 */
export function buildAutoBackupFilename(now = new Date()): string {
  const pad = (v: number) => String(v).padStart(2, '0')
  // 毫秒后缀：同一秒内手动备份与定时备份同时触发时不会互相覆盖。
  return `reader-backup-auto-${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}-${String(now.getMilliseconds()).padStart(3, '0')}.json`
}

/** 单个位置距下次备份的毫秒数；未开启 / 从未备份 / 已到点返回 0。 */
export function msUntilNextBackup(config: AutoBackupConfig, location: BackupLocation, now = Date.now()): number {
  const c = config[location]
  if (!c.enabled || !(c.intervalHours > 0) || !c.lastRunAt) return 0
  const elapsed = now - c.lastRunAt
  const total = c.intervalHours * 3600 * 1000
  return Math.max(0, total - elapsed)
}

/** 只清理指定位置超出保留份数的自动备份；失败不影响主流程。 */
export async function pruneAutoBackups(config: AutoBackupConfig, location: BackupLocation): Promise<number> {
  const c = config[location]
  if (!(c.keepCount > 0)) return 0
  try {
    const entries = await listBackupFiles(location, c.targetDir)
    const autoFiles = entries
      .filter((e) => !e.isDirectory && /^reader-backup-auto-.*\.json$/i.test(e.name))
      .sort((a, b) => b.name.localeCompare(a.name))
    const toDelete = autoFiles.slice(c.keepCount).map((e) => e.path)
    if (!toDelete.length) return 0
    await deleteBackupFiles(location, toDelete)
    return toDelete.length
  } catch {
    return 0
  }
}

export interface AutoBackupTargetResult {
  location: BackupLocation
  ok: boolean
  error?: string
  targetDir?: string
  /** 本地目录全量备份时，本地书原文件/封面的同步统计 */
  assets?: { books: number; covers: number; skipped: number }
}

export interface AutoBackupResult {
  ok: boolean
  filename?: string
  error?: string
  /** 各位置是否写入成功，供弹窗展示 */
  results?: AutoBackupTargetResult[]
}

/**
 * 执行一次定时备份：生成 payload → 分别写入指定位置（默认所有开启位置）→
 * 更新各位置自己的 lastRunAt → 按各自 keepCount 清理。
 * 各位置相互独立：任一处成功即算本次备份成功；全部目标都失败才返回 ok:false。
 * @param locations 可选，指定要备份的位置（调度器只传已到点的位置）。
 */
export async function runAutoBackupNow(
  config?: AutoBackupConfig,
  locations?: BackupLocation[],
): Promise<AutoBackupResult> {
  const cfg = config || loadAutoBackupConfig()
  const targets = locations && locations.length ? locations : enabledLocations(cfg)
  if (!targets.length) {
    return { ok: false, error: '未开启任何定时备份位置' }
  }
  try {
    const filename = buildAutoBackupFilename()
    // WebDAV 始终轻量。本地目录默认轻量；只有打开「全量备份到本地」开关时，
    // 才生成目录式全量 JSON（保留本地书条目 + 专用目录引用），并把本地书原文件
    // 与封面作为真实文件同步到 <备份根>/local-books，不再 base64 塞进 JSON。
    const localFull = targets.includes('local') && cfg.local.fullBackup
    const needLight = targets.includes('webdav') || (targets.includes('local') && !localFull)
    // 两处 payload 独立生成、独立捕获错误：用 allSettled 而不是 Promise.all，
    // 否则「本地全量数据准备失败」会 reject 整个批次，连 WebDAV 轻量备份也一起不做，
    // 违背「两处独立、任一处成功即算成功」的承诺。错误留给各自位置在写入时判定。
    const [bundleResult, lightResult] = await Promise.allSettled([
      localFull ? createLocalDirBackupBundle() : Promise.resolve(null),
      needLight
        ? createWebdavBackupPayload().then(serializeWebdavBackup)
        : Promise.resolve(''),
    ])
    const bundle = bundleResult.status === 'fulfilled' ? bundleResult.value : null
    const bundleError = bundleResult.status === 'rejected'
      ? (bundleResult.reason as Error)?.message || '生成全量备份数据失败'
      : ''
    const lightContent = lightResult.status === 'fulfilled' ? lightResult.value : ''
    const lightError = lightResult.status === 'rejected'
      ? (lightResult.reason as Error)?.message || '生成轻量备份数据失败'
      : ''
    const localContent = bundle ? serializeWebdavBackup(bundle.payload) : ''

    const results: AutoBackupTargetResult[] = await Promise.all(
      targets.map(async (location): Promise<AutoBackupTargetResult> => {
        const c = cfg[location]
        try {
          let content: string
          let assets: AutoBackupTargetResult['assets']
          if (location === 'local' && localFull) {
            // 全量位置依赖目录式 bundle：数据准备失败 / 目录同步失败都只让这一处失败。
            if (!bundle) throw new Error(bundleError || '生成全量备份数据失败')
            // 先同步本地书原文件/封面。放在单个位置的 try 里：目录同步失败只让
            // 本地目录这一处失败，不影响 WebDAV 位置照常写入轻量备份。
            const r = await backupLocalBooksToLocal({ coverUrls: bundle.coverUrls })
            assets = { books: r.books, covers: r.covers, skipped: r.skipped }
            content = localContent
          } else {
            // 轻量位置依赖轻量 payload；生成失败只影响所有轻量位置。
            if (lightError) throw new Error(lightError)
            content = lightContent
          }
          assertBackupSize(content)
          await uploadBackupText(location, content, filename, c.targetDir)
          return { location, ok: true, targetDir: c.targetDir, ...(assets ? { assets } : {}) }
        } catch (error) {
          return { location, ok: false, error: (error as Error).message || '备份失败', targetDir: c.targetDir }
        }
      }),
    )

    const anyOk = results.some((r) => r.ok)
    if (!anyOk) {
      const detail = results
        .filter((r) => !r.ok)
        .map((r) => `${r.location}: ${r.error}`)
        .join('；')
      return { ok: false, error: detail || '定时备份失败', results }
    }

    // 只更新本次成功位置的 lastRunAt，并各自清理；保存时不影响其他位置配置。
    const next: AutoBackupConfig = {
      webdav: { ...cfg.webdav },
      local: { ...cfg.local },
    }
    for (const r of results) {
      if (r.ok) {
        next[r.location].lastRunAt = Date.now()
        await pruneAutoBackups(next, r.location)
      }
    }
    saveAutoBackupConfig(next)
    return { ok: true, filename, results }
  } catch (error) {
    return { ok: false, error: (error as Error).message || '定时备份失败' }
  }
}

/**
 * 启动前端定时调度。每 checkEveryMs 检查一次，各位置按自己的间隔独立判断是否到点，
 * 到点的位置分别执行备份；canBackup 回调用于确认运行环境可用（登录态），不可用时静默跳过。
 * 返回停止函数，重复调用会先停掉上一个定时器。
 */
/** 同一位置失败后的退避窗口：避免 60s 轮询反复生成超大 payload（尤其全量备份失败时）。 */
const FAIL_BACKOFF_MS = 10 * 60 * 1000
const failureAt = new Map<BackupLocation, number>()

export function startAutoBackupScheduler(options: {
  canBackup?: () => boolean
  onBackup?: (result: AutoBackupResult) => void
  checkEveryMs?: number
}): () => void {
  stopAutoBackupScheduler()
  const { canBackup, onBackup, checkEveryMs = 60_000 } = options
  let running = false

  const tick = async () => {
    if (running) return
    const config = loadAutoBackupConfig()
    const now = Date.now()
    const dueLocations = enabledLocations(config).filter(
      (loc) => isTargetDue(config, loc, now) && now - (failureAt.get(loc) || 0) > FAIL_BACKOFF_MS,
    )
    if (!dueLocations.length) return
    if (canBackup && !canBackup()) return
    running = true
    try {
      const result = await runAutoBackupNow(config, dueLocations)
      for (const r of result.results || []) {
        if (r.ok) failureAt.delete(r.location)
        else failureAt.set(r.location, Date.now())
      }
      onBackup?.(result)
    } finally {
      running = false
    }
  }

  autoBackupTimer = setInterval(() => {
    void tick()
  }, checkEveryMs)
  return stopAutoBackupScheduler
}

let autoBackupTimer: ReturnType<typeof setInterval> | null = null

/** 停止定时调度（应用卸载 / 测试清理）。 */
export function stopAutoBackupScheduler(): void {
  if (autoBackupTimer != null) {
    clearInterval(autoBackupTimer)
    autoBackupTimer = null
  }
}
