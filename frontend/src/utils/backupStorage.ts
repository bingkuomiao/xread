import {
  getWebdavFileList,
  getWebdavFileText,
  getWebdavFileBlob,
  uploadTextToWebdav,
  uploadFilesToWebdav,
  deleteWebdavFile,
  deleteWebdavFileList,
  createWebdavFolder,
  type WebdavFileEntry,
} from '../api/webdav'
import {
  getLocalBackupFileList,
  getLocalBackupFileText,
  getLocalBackupFileBlob,
  uploadTextToLocalBackup,
  uploadFilesToLocalBackup,
  deleteLocalBackupFile,
  deleteLocalBackupFileList,
  createLocalBackupFolder,
  getLocalBackupRoot,
  type LocalBackupFileEntry,
  type LocalBackupRootInfo,
} from '../api/localBackup'

export type { LocalBackupRootInfo } from '../api/localBackup'

/** 备份位置：WebDAV 服务器 或 本地目录（飞牛/自身路径）。 */
export type BackupLocation = 'webdav' | 'local'

export interface BackupFileEntry {
  name: string
  size: number
  path: string
  lastModified: number
  isDirectory: boolean
}

export const BACKUP_LOCATION_OPTIONS: Array<{ value: BackupLocation; label: string }> = [
  { value: 'webdav', label: 'WebDAV 服务器' },
  { value: 'local', label: '本地目录' },
]

export function normalizeBackupLocation(value: unknown): BackupLocation {
  return value === 'local' ? 'local' : 'webdav'
}

/** 统一文件列表：两个后端返回结构一致。 */
export async function listBackupFiles(location: BackupLocation, path: string): Promise<BackupFileEntry[]> {
  const rows: (WebdavFileEntry | LocalBackupFileEntry)[] = location === 'local'
    ? await getLocalBackupFileList(path)
    : await getWebdavFileList(path)
  return rows.map((r) => ({
    name: r.name,
    size: r.size,
    path: r.path,
    lastModified: r.lastModified,
    isDirectory: r.isDirectory,
  }))
}

export function readBackupFileText(location: BackupLocation, path: string): Promise<string> {
  return location === 'local' ? getLocalBackupFileText(path) : getWebdavFileText(path)
}

export function readBackupFileBlob(location: BackupLocation, path: string): Promise<Blob> {
  return location === 'local' ? getLocalBackupFileBlob(path) : getWebdavFileBlob(path)
}

export function uploadBackupText(
  location: BackupLocation,
  content: string,
  filename: string,
  path: string,
): Promise<unknown> {
  return location === 'local'
    ? uploadTextToLocalBackup(content, filename, path)
    : uploadTextToWebdav(content, filename, path)
}

export function uploadBackupFiles(
  location: BackupLocation,
  files: Array<{ file: Blob; name: string }>,
  path: string,
): Promise<unknown> {
  return location === 'local'
    ? uploadFilesToLocalBackup(files, path)
    : uploadFilesToWebdav(files, path)
}

export function deleteBackupFile(location: BackupLocation, path: string): Promise<unknown> {
  return location === 'local' ? deleteLocalBackupFile(path) : deleteWebdavFile(path)
}

export function deleteBackupFiles(location: BackupLocation, paths: string[]): Promise<unknown> {
  return location === 'local' ? deleteLocalBackupFileList(paths) : deleteWebdavFileList(paths)
}

export function createBackupFolder(location: BackupLocation, parent: string, name: string): Promise<unknown> {
  return location === 'local'
    ? createLocalBackupFolder(parent, name)
    : createWebdavFolder(parent, name)
}

/** 本地目录信息；WebDAV 位置返回 null（提示文案不展示物理路径）。 */
export async function getBackupRootInfo(location: BackupLocation): Promise<LocalBackupRootInfo | null> {
  if (location !== 'local') return null
  try {
    return await getLocalBackupRoot()
  } catch {
    return null
  }
}
