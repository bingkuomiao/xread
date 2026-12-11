import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const m = vi.hoisted(() => ({
  uploadBackupText: vi.fn(async () => []),
  listBackupFiles: vi.fn(async () => [] as Array<{ name: string; path: string; isDirectory: boolean }>),
  deleteBackupFiles: vi.fn(async () => ''),
  createWebdavBackupPayload: vi.fn(async () => ({ version: 1, full: false })),
  createLocalDirBackupBundle: vi.fn(async () => ({
    payload: { version: 1, localBooksDir: '/local-books' },
    coverUrls: ['https://example.com/c.jpg'],
  })),
  backupLocalBooksToLocal: vi.fn(async () => ({ books: 3, covers: 2, skipped: 0 })),
  serializeWebdavBackup: vi.fn((p: unknown) => JSON.stringify(p)),
}))

vi.mock('./backupStorage', () => ({
  uploadBackupText: m.uploadBackupText,
  listBackupFiles: m.listBackupFiles,
  deleteBackupFiles: m.deleteBackupFiles,
  normalizeBackupLocation: (v: unknown) => (v === 'local' ? 'local' : 'webdav'),
}))
vi.mock('./webdavBackup', () => ({
  createWebdavBackupPayload: m.createWebdavBackupPayload,
  createLocalDirBackupBundle: m.createLocalDirBackupBundle,
  serializeWebdavBackup: m.serializeWebdavBackup,
  assertBackupSize: () => {},
}))
vi.mock('../api/localBooksBackup', () => ({
  backupLocalBooksToLocal: m.backupLocalBooksToLocal,
  LOCAL_BOOKS_BACKUP_DIR: '/local-books',
}))

import {
  DEFAULT_AUTO_BACKUP_CONFIG,
  buildAutoBackupFilename,
  isAutoBackupDue,
  isAutoBackupEnabled,
  isLocationEnabled,
  isTargetDue,
  loadAutoBackupConfig,
  msUntilNextBackup,
  normalizeBackupDir,
  pruneAutoBackups,
  runAutoBackupNow,
  saveAutoBackupConfig,
  startAutoBackupScheduler,
  stopAutoBackupScheduler,
  type AutoBackupConfig,
  type BackupTargetConfig,
} from './autoBackup'

class MemStorage {
  private m = new Map<string, string>()
  getItem(k: string) { return this.m.has(k) ? this.m.get(k)! : null }
  setItem(k: string, v: string) { this.m.set(k, String(v)) }
  removeItem(k: string) { this.m.delete(k) }
  clear() { this.m.clear() }
}

type CfgOver = Partial<{
  webdav: Partial<BackupTargetConfig>
  local: Partial<BackupTargetConfig>
}>

const makeCfg = (over: CfgOver = {}): AutoBackupConfig => ({
  webdav: { ...DEFAULT_AUTO_BACKUP_CONFIG.webdav, ...over.webdav },
  local: { ...DEFAULT_AUTO_BACKUP_CONFIG.local, ...over.local },
})

const bothOn = (over: CfgOver = {}): AutoBackupConfig => ({
  webdav: { ...DEFAULT_AUTO_BACKUP_CONFIG.webdav, enabled: true, ...over.webdav },
  local: { ...DEFAULT_AUTO_BACKUP_CONFIG.local, enabled: true, ...over.local },
})

describe('normalizeBackupDir', () => {
  it('补前导斜杠、去尾部斜杠，拒绝 .. 穿越', () => {
    expect(normalizeBackupDir('backups/auto/')).toBe('/backups/auto')
    expect(normalizeBackupDir('/a//b')).toBe('/a/b')
    expect(normalizeBackupDir('/a/../b')).toBe('/backups')
    expect(normalizeBackupDir('')).toBe('/backups')
    expect(normalizeBackupDir('/')).toBe('/backups')
  })
})

describe('定时判断（两处各自独立）', () => {
  const now = 1_700_000_000_000

  it('两处都关时不触发', () => {
    const cfg = makeCfg()
    expect(isAutoBackupEnabled(cfg)).toBe(false)
    expect(isLocationEnabled(cfg, 'webdav')).toBe(false)
    expect(isLocationEnabled(cfg, 'local')).toBe(false)
    expect(isAutoBackupDue(cfg, now)).toBe(false)
  })

  it('各自独立的开关：只开一处只有那一处 enabled', () => {
    const cfg = makeCfg({ webdav: { enabled: true } })
    expect(isLocationEnabled(cfg, 'webdav')).toBe(true)
    expect(isLocationEnabled(cfg, 'local')).toBe(false)
    expect(isTargetDue(cfg, 'webdav', now)).toBe(true)
    expect(isTargetDue(cfg, 'local', now)).toBe(false)
  })

  it('两处用各自的间隔与上次时间独立判断到点', () => {
    const cfg = makeCfg({
      webdav: { enabled: true, intervalHours: 24, lastRunAt: now - 25 * 3600_000 },
      local: { enabled: true, intervalHours: 48, lastRunAt: now - 10 * 3600_000 },
    })
    expect(isTargetDue(cfg, 'webdav', now)).toBe(true)
    expect(isTargetDue(cfg, 'local', now)).toBe(false)
  })

  it('从未备份立即触发', () => {
    const cfg = bothOn({ webdav: { lastRunAt: 0 }, local: { lastRunAt: 0 } })
    expect(isTargetDue(cfg, 'webdav', now)).toBe(true)
    expect(isTargetDue(cfg, 'local', now)).toBe(true)
  })

  it('msUntilNextBackup 按各自间隔返回剩余毫秒', () => {
    const cfg = makeCfg({
      webdav: { enabled: true, intervalHours: 24, lastRunAt: now - 10 * 3600_000 },
      local: { enabled: true, intervalHours: 12, lastRunAt: now - 5 * 3600_000 },
    })
    expect(msUntilNextBackup(cfg, 'webdav', now)).toBe(14 * 3600_000)
    expect(msUntilNextBackup(cfg, 'local', now)).toBe(7 * 3600_000)
    // 从未备份过的返回 0
    const fresh = makeCfg({ webdav: { enabled: true, lastRunAt: 0 } })
    expect(msUntilNextBackup(fresh, 'webdav', now)).toBe(0)
  })
})

describe('配置持久化', () => {
  beforeEach(() => { (globalThis as any).localStorage = new MemStorage() })

  it('保存后读取保留两处独立字段并规范化目录', () => {
    saveAutoBackupConfig({
      webdav: { enabled: true, intervalHours: 6, targetDir: 'my/webdav/', keepCount: 7, lastRunAt: 123, fullBackup: false },
      local: { enabled: false, intervalHours: 12, targetDir: '/my/local', keepCount: 3, lastRunAt: 456, fullBackup: false },
    })
    expect(loadAutoBackupConfig()).toEqual({
      webdav: { enabled: true, intervalHours: 6, targetDir: '/my/webdav', keepCount: 7, lastRunAt: 123, fullBackup: false },
      local: { enabled: false, intervalHours: 12, targetDir: '/my/local', keepCount: 3, lastRunAt: 456, fullBackup: false },
    })
  })

  it('全量开关只对本地目录生效，WebDAV 侧被规范化为轻量', () => {
    saveAutoBackupConfig(makeCfg({ webdav: { fullBackup: true }, local: { fullBackup: true } }))
    const loaded = loadAutoBackupConfig()
    expect(loaded.webdav.fullBackup).toBe(false)
    expect(loaded.local.fullBackup).toBe(true)
  })

  it('旧配置缺少 fullBackup 字段时默认轻量备份', () => {
    ;(globalThis as any).localStorage.setItem(
      'xread-auto-backup-config-v2',
      JSON.stringify({ webdav: { enabled: true, intervalHours: 6 }, local: { enabled: true, intervalHours: 12 } }),
    )
    const loaded = loadAutoBackupConfig()
    expect(loaded.webdav.fullBackup).toBe(false)
    expect(loaded.local.fullBackup).toBe(false)
  })

  it('修改一处不影响另一处', () => {
    const cfg = makeCfg({ webdav: { enabled: true, intervalHours: 6, keepCount: 5 } })
    saveAutoBackupConfig(cfg)
    cfg.local.enabled = true
    cfg.local.intervalHours = 48
    saveAutoBackupConfig(cfg)
    const loaded = loadAutoBackupConfig()
    expect(loaded.webdav).toMatchObject({ enabled: true, intervalHours: 6, keepCount: 5 })
    expect(loaded.local).toMatchObject({ enabled: true, intervalHours: 48 })
  })

  it('无配置时返回默认值', () => {
    expect(loadAutoBackupConfig()).toEqual(DEFAULT_AUTO_BACKUP_CONFIG)
  })
})

describe('执行与清理', () => {
  beforeEach(() => {
    ;(globalThis as any).localStorage = new MemStorage()
    vi.clearAllMocks()
    m.uploadBackupText.mockResolvedValue([])
    m.listBackupFiles.mockResolvedValue([])
    m.deleteBackupFiles.mockResolvedValue('')
  })

  it('文件名包含 reader-backup-auto 前缀', () => {
    expect(buildAutoBackupFilename(new Date(2024, 0, 2, 3, 4, 5))).toBe('reader-backup-auto-20240102-030405-000.json')
  })

  it('两处都开时按各自 targetDir 同时写入并记录时间', async () => {
    const cfg = bothOn({
      webdav: { targetDir: '/webdav/backups' },
      local: { targetDir: '/local/backups' },
    })
    const result = await runAutoBackupNow(cfg)
    expect(result.ok).toBe(true)
    expect(m.uploadBackupText).toHaveBeenCalledTimes(2)
    expect(m.uploadBackupText).toHaveBeenCalledWith(
      'webdav', expect.any(String), expect.stringMatching(/^reader-backup-auto-/), '/webdav/backups',
    )
    expect(m.uploadBackupText).toHaveBeenCalledWith(
      'local', expect.any(String), expect.stringMatching(/^reader-backup-auto-/), '/local/backups',
    )
    const loaded = loadAutoBackupConfig()
    expect(loaded.webdav.lastRunAt).toBeGreaterThan(0)
    expect(loaded.local.lastRunAt).toBeGreaterThan(0)
  })

  it('仅开 WebDAV 时只写 webdav，且只更新 webdav 的 lastRunAt', async () => {
    const cfg = makeCfg({ webdav: { enabled: true } })
    const result = await runAutoBackupNow(cfg)
    expect(result.ok).toBe(true)
    expect(m.uploadBackupText).toHaveBeenCalledTimes(1)
    expect(m.uploadBackupText).toHaveBeenCalledWith('webdav', expect.any(String), expect.any(String), '/backups')
    expect(loadAutoBackupConfig().webdav.lastRunAt).toBeGreaterThan(0)
    expect(loadAutoBackupConfig().local.lastRunAt).toBe(0)
  })

  it('仅开本地目录时只写 local', async () => {
    const result = await runAutoBackupNow(makeCfg({ local: { enabled: true } }))
    expect(result.ok).toBe(true)
    expect(m.uploadBackupText).toHaveBeenCalledTimes(1)
    expect(m.uploadBackupText).toHaveBeenCalledWith('local', expect.any(String), expect.any(String), '/backups')
  })

  it('默认轻量：本地目录不生成目录式全量数据、不同步本地书目录', async () => {
    const result = await runAutoBackupNow(makeCfg({ local: { enabled: true } }))
    expect(result.ok).toBe(true)
    expect(m.createLocalDirBackupBundle).not.toHaveBeenCalled()
    expect(m.backupLocalBooksToLocal).not.toHaveBeenCalled()
    expect(m.createWebdavBackupPayload).toHaveBeenCalledTimes(1)
  })

  it('开启「全量备份到本地」：写入目录引用并同步本地书原文件与封面', async () => {
    const cfg = makeCfg({ local: { enabled: true, fullBackup: true } })
    const result = await runAutoBackupNow(cfg)
    expect(result.ok).toBe(true)
    expect(m.createLocalDirBackupBundle).toHaveBeenCalledTimes(1)
    expect(m.backupLocalBooksToLocal).toHaveBeenCalledWith({ coverUrls: ['https://example.com/c.jpg'] })
    expect(m.uploadBackupText).toHaveBeenCalledWith(
      'local', expect.stringContaining('/local-books'), expect.any(String), '/backups',
    )
    expect(result.results?.[0].assets).toEqual({ books: 3, covers: 2, skipped: 0 })
    // 全量 JSON 是轻量元数据，不走「体积超限」的旧内嵌路径
    expect(m.createWebdavBackupPayload).not.toHaveBeenCalled()
  })

  it('本地书目录同步失败只让本地位置失败，WebDAV 仍成功', async () => {
    m.backupLocalBooksToLocal.mockRejectedValueOnce(new Error('目录只读'))
    const result = await runAutoBackupNow(bothOn({ local: { fullBackup: true } }))
    expect(result.ok).toBe(true)
    expect(result.results).toEqual([
      { location: 'webdav', ok: true, targetDir: '/backups' },
      { location: 'local', ok: false, error: '目录只读', targetDir: '/backups' },
    ])
    expect(loadAutoBackupConfig().webdav.lastRunAt).toBeGreaterThan(0)
    expect(loadAutoBackupConfig().local.lastRunAt).toBe(0)
  })

  it('全量数据准备失败只让本地位置失败，WebDAV 轻量备份照常写入', async () => {
    m.createLocalDirBackupBundle.mockRejectedValueOnce(new Error('书架读取失败'))
    const result = await runAutoBackupNow(bothOn({ local: { fullBackup: true } }))
    expect(result.ok).toBe(true)
    expect(result.results).toEqual([
      { location: 'webdav', ok: true, targetDir: '/backups' },
      { location: 'local', ok: false, error: '书架读取失败', targetDir: '/backups' },
    ])
    // WebDAV 用的是轻量 payload，不依赖全量 bundle。
    expect(m.createWebdavBackupPayload).toHaveBeenCalledTimes(1)
    expect(m.uploadBackupText).toHaveBeenCalledTimes(1)
    expect(loadAutoBackupConfig().webdav.lastRunAt).toBeGreaterThan(0)
    expect(loadAutoBackupConfig().local.lastRunAt).toBe(0)
  })

  it('WebDAV 位置即使被塞了 fullBackup 也始终轻量', async () => {
    const cfg = makeCfg({ webdav: { enabled: true, fullBackup: true } })
    const result = await runAutoBackupNow(cfg)
    expect(result.ok).toBe(true)
    expect(m.createLocalDirBackupBundle).not.toHaveBeenCalled()
    expect(m.backupLocalBooksToLocal).not.toHaveBeenCalled()
  })

  it('两处都关时不执行备份', async () => {
    const result = await runAutoBackupNow(DEFAULT_AUTO_BACKUP_CONFIG)
    expect(result.ok).toBe(false)
    expect(m.uploadBackupText).not.toHaveBeenCalled()
  })

  it('指定 locations 时只备份指定位置', async () => {
    const cfg = bothOn()
    const result = await runAutoBackupNow(cfg, ['local'])
    expect(result.ok).toBe(true)
    expect(m.uploadBackupText).toHaveBeenCalledTimes(1)
    expect(m.uploadBackupText).toHaveBeenCalledWith('local', expect.any(String), expect.any(String), '/backups')
  })

  it('仅一处成功仍算成功', async () => {
    m.uploadBackupText
      .mockRejectedValueOnce(new Error('no webdav permission'))
      .mockResolvedValueOnce([])
    const result = await runAutoBackupNow(bothOn())
    expect(result.ok).toBe(true)
    expect(result.results).toEqual([
      { location: 'webdav', ok: false, error: 'no webdav permission', targetDir: '/backups' },
      { location: 'local', ok: true, targetDir: '/backups' },
    ])
  })

  it('两处都失败返回 ok:false 且不改 lastRunAt', async () => {
    m.uploadBackupText.mockRejectedValue(new Error('network'))
    const result = await runAutoBackupNow(bothOn())
    expect(result.ok).toBe(false)
    expect(loadAutoBackupConfig().webdav.lastRunAt).toBe(0)
    expect(loadAutoBackupConfig().local.lastRunAt).toBe(0)
  })

  it('pruneAutoBackups 只清理指定位置超出保留份数的自动备份', async () => {
    m.listBackupFiles.mockResolvedValue([
      { name: 'reader-backup-auto-3.json', path: '/3', isDirectory: false },
      { name: 'reader-backup-auto-2.json', path: '/2', isDirectory: false },
      { name: 'reader-backup-auto-1.json', path: '/1', isDirectory: false },
      { name: 'other.json', path: '/other', isDirectory: false },
    ])
    const cfg = makeCfg({ webdav: { targetDir: '/backups', keepCount: 1 } })
    const removed = await pruneAutoBackups(cfg, 'webdav')
    expect(removed).toBe(2)
    expect(m.deleteBackupFiles).toHaveBeenCalledWith('webdav', ['/2', '/1'])
  })

  it('keepCount 为 0 时不清理', async () => {
    const removed = await pruneAutoBackups(bothOn(), 'local')
    expect(removed).toBe(0)
    expect(m.listBackupFiles).not.toHaveBeenCalled()
  })
})

describe('调度器', () => {
  beforeEach(() => {
    ;(globalThis as any).localStorage = new MemStorage()
    vi.clearAllMocks()
    m.uploadBackupText.mockResolvedValue([])
    vi.useFakeTimers()
  })
  afterEach(() => {
    stopAutoBackupScheduler()
    vi.useRealTimers()
  })

  it('只备份到点的位置，各位置间隔独立', async () => {
    const cfg = makeCfg({
      webdav: { enabled: true, intervalHours: 24, lastRunAt: Date.now() - 25 * 3600_000 },
      local: { enabled: true, intervalHours: 48, lastRunAt: Date.now() - 1 },
    })
    saveAutoBackupConfig(cfg)
    const onBackup = vi.fn()
    startAutoBackupScheduler({ canBackup: () => true, onBackup, checkEveryMs: 1000 })
    await vi.advanceTimersByTimeAsync(1000)
    expect(m.uploadBackupText).toHaveBeenCalledTimes(1)
    expect(m.uploadBackupText).toHaveBeenCalledWith('webdav', expect.any(String), expect.any(String), '/backups')
    expect(onBackup).toHaveBeenCalledWith(expect.objectContaining({ ok: true }))
  })

  it('canBackup 为 false 时不备份', async () => {
    saveAutoBackupConfig(bothOn({ webdav: { lastRunAt: 0 }, local: { lastRunAt: 0 } }))
    startAutoBackupScheduler({ canBackup: () => false, checkEveryMs: 1000 })
    await vi.advanceTimersByTimeAsync(1000)
    expect(m.uploadBackupText).not.toHaveBeenCalled()
  })
})
