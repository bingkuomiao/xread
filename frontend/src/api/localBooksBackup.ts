import http from './http'

/**
 * 本地书专用备份目录（相对本地备份根）。
 * 原文件与封面作为真实文件落在这里，JSON 备份只写一个目录引用，
 * 因此不再受 95MB 上传上限 / 70MB 正文预算 / 48MB 单文件截断影响。
 * 所有 JSON 备份共用这一份「仓库」：同名 hash 覆盖、历史书不删除。
 */
export const LOCAL_BOOKS_BACKUP_DIR = '/local-books'

export interface LocalBooksBackupResult {
  dir: string
  books: number
  covers: number
  files: number
  bytes: number
  skipped: number
  createdAt: number
}

export interface LocalBooksBackupManifest {
  version?: number
  createdAt?: number
  books?: number
  covers?: number
  files?: number
  bytes?: number
  skipped?: number
  note?: string
}

export interface LocalBooksBackupInfo {
  exists: boolean
  dir: string
  manifest?: LocalBooksBackupManifest | null
}

/** 把本地书原文件与封面同步到专用备份目录；不传 bookUrls 时备份当前用户全部本地书。 */
export function backupLocalBooksToLocal(params: {
  path?: string
  bookUrls?: string[]
  coverUrls?: string[]
} = {}): Promise<LocalBooksBackupResult> {
  return http.post<LocalBooksBackupResult>(
    '/backupLocalBooksToLocal',
    {
      path: params.path || LOCAL_BOOKS_BACKUP_DIR,
      ...(params.bookUrls ? { bookUrls: params.bookUrls } : {}),
      ...(params.coverUrls ? { coverUrls: params.coverUrls } : {}),
    },
    // 大书库逐文件复制可能较久，放宽到 10 分钟，避免中途被默认超时打断。
    { timeout: 600000 },
  ).then((r) => r.data)
}

/** 从专用目录把本地书原文件与封面写回用户数据目录（配合 JSON 备份恢复）。 */
export function restoreLocalBooksFromLocal(params: {
  path?: string
  bookUrls: string[]
  coverUrls?: string[]
}): Promise<LocalBooksBackupResult> {
  return http.post<LocalBooksBackupResult>(
    '/restoreLocalBooksFromLocal',
    {
      path: params.path || LOCAL_BOOKS_BACKUP_DIR,
      bookUrls: params.bookUrls,
      coverUrls: params.coverUrls || [],
    },
    { timeout: 600000 },
  ).then((r) => r.data)
}

/** 查询专用目录的 manifest（是否存在、最近一次备份的书/封面数量与时间）。 */
export function getLocalBooksBackupInfo(path = LOCAL_BOOKS_BACKUP_DIR): Promise<LocalBooksBackupInfo> {
  return http.get<LocalBooksBackupInfo>('/getLocalBooksBackupInfo', {
    params: { path },
  }).then((r) => r.data)
}
