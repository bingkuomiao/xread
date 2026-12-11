import http from './http'

export interface LocalBackupFileEntry {
  name: string
  size: number
  path: string
  lastModified: number
  isDirectory: boolean
}

export interface LocalBackupRootInfo {
  home: string
  root: string
  configured: boolean
}

/** 当前用户本地备份根目录信息（用于展示实际落盘位置）。 */
export function getLocalBackupRoot() {
  return http.get<LocalBackupRootInfo>('/getLocalBackupRoot').then((r) => r.data)
}

export function getLocalBackupFileList(path = '/') {
  return http.get<LocalBackupFileEntry[]>('/getLocalBackupFileList', {
    params: { path },
  }).then((r) => r.data)
}

export function getLocalBackupFileText(path: string) {
  return http.get<string>('/getLocalBackupFile', {
    params: { path },
    responseType: 'text',
    transformResponse: [(value) => value],
    // 全量备份可达数十 MB，默认 120s 容易在慢盘/NAS 上超时。
    timeout: 600000,
  }).then((r) => r.data as unknown as string)
}

export function getLocalBackupFileBlob(path: string) {
  return http.get<Blob>('/getLocalBackupFile', {
    params: { path },
    responseType: 'blob',
    timeout: 600000,
  }).then((r) => r.data)
}

export function uploadFilesToLocalBackup(files: Array<{ file: Blob; name: string }>, path = '/') {
  const formData = new FormData()
  formData.append('path', path)
  files.forEach((item, index) => {
    formData.append(`file${index}`, item.file, item.name)
  })
  // 显式声明 multipart，避免全局 application/json 把 FormData 序列化（与 WebDAV 上传一致）
  return http.post<LocalBackupFileEntry[]>('/uploadFileToLocalBackup', formData, {
    headers: { 'Content-Type': 'multipart/form-data' },
    // 全量备份上传较慢，放宽到 10 分钟，避免中途被默认超时打断留下半截文件。
    timeout: 600000,
  }).then((r) => r.data)
}

export function uploadTextToLocalBackup(content: string, filename: string, path = '/') {
  const blob = new Blob([content], { type: 'application/json;charset=utf-8' })
  return uploadFilesToLocalBackup([{ file: blob, name: filename }], path)
}

export function deleteLocalBackupFile(path: string) {
  return http.post<string>('/deleteLocalBackupFile', { path }).then((r) => r.data)
}

export function deleteLocalBackupFileList(paths: string[]) {
  return http.post<string>('/deleteLocalBackupFileList', { path: paths }).then((r) => r.data)
}

export function createLocalBackupFolder(parent: string, name: string) {
  return http.post<string>('/createLocalBackupFolder', { parent, name }).then((r) => r.data)
}
