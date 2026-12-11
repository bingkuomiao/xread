import { beforeEach, describe, expect, it, vi } from 'vitest'

const m = vi.hoisted(() => ({
  webdavList: vi.fn(async () => [] as any[]),
  localList: vi.fn(async () => [] as any[]),
  webdavUpload: vi.fn(async () => []),
  localUpload: vi.fn(async () => []),
  webdavDelete: vi.fn(async () => ''),
  localDelete: vi.fn(async () => ''),
  localRoot: vi.fn(async () => ({ home: '/vol1/backup/xread', root: '/vol1/backup', configured: true })),
}))

vi.mock('../api/webdav', () => ({
  getWebdavFileList: m.webdavList,
  getWebdavFileText: vi.fn(),
  getWebdavFileBlob: vi.fn(),
  uploadTextToWebdav: m.webdavUpload,
  uploadFilesToWebdav: vi.fn(),
  deleteWebdavFile: vi.fn(),
  deleteWebdavFileList: m.webdavDelete,
  createWebdavFolder: vi.fn(),
}))
vi.mock('../api/localBackup', () => ({
  getLocalBackupFileList: m.localList,
  getLocalBackupFileText: vi.fn(),
  getLocalBackupFileBlob: vi.fn(),
  uploadTextToLocalBackup: m.localUpload,
  uploadFilesToLocalBackup: vi.fn(),
  deleteLocalBackupFile: vi.fn(),
  deleteLocalBackupFileList: m.localDelete,
  createLocalBackupFolder: vi.fn(),
  getLocalBackupRoot: m.localRoot,
}))

import {
  normalizeBackupLocation,
  listBackupFiles,
  uploadBackupText,
  deleteBackupFiles,
  getBackupRootInfo,
} from './backupStorage'

describe('normalizeBackupLocation', () => {
  it('仅 local 识别为本地，其余回退 webdav', () => {
    expect(normalizeBackupLocation('local')).toBe('local')
    expect(normalizeBackupLocation('webdav')).toBe('webdav')
    expect(normalizeBackupLocation(undefined)).toBe('webdav')
    expect(normalizeBackupLocation('OTHER')).toBe('webdav')
  })
})

describe('backupStorage 按位置分派', () => {
  beforeEach(() => vi.clearAllMocks())

  it('listBackupFiles: webdav 走 webdav, local 走本地', async () => {
    await listBackupFiles('webdav', '/a')
    expect(m.webdavList).toHaveBeenCalledWith('/a')
    expect(m.localList).not.toHaveBeenCalled()

    await listBackupFiles('local', '/b')
    expect(m.localList).toHaveBeenCalledWith('/b')
  })

  it('uploadBackupText: local 调本地上传', async () => {
    await uploadBackupText('local', '{}', 'f.json', '/x')
    expect(m.localUpload).toHaveBeenCalledWith('{}', 'f.json', '/x')
    await uploadBackupText('webdav', '{}', 'f.json', '/x')
    expect(m.webdavUpload).toHaveBeenCalledWith('{}', 'f.json', '/x')
  })

  it('deleteBackupFiles: local 调本地删除', async () => {
    await deleteBackupFiles('local', ['/a', '/b'])
    expect(m.localDelete).toHaveBeenCalledWith(['/a', '/b'])
    await deleteBackupFiles('webdav', ['/c'])
    expect(m.webdavDelete).toHaveBeenCalledWith(['/c'])
  })

  it('getBackupRootInfo: 仅 local 读取根目录', async () => {
    expect(await getBackupRootInfo('webdav')).toBeNull()
    expect(m.localRoot).not.toHaveBeenCalled()
    const info = await getBackupRootInfo('local')
    expect(info?.home).toBe('/vol1/backup/xread')
    expect(m.localRoot).toHaveBeenCalledTimes(1)
  })
})
