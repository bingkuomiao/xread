<template>
  <Teleport to="body">
    <Transition name="fade">
      <div v-if="modelValue" class="modal-overlay" @click="close"></div>
    </Transition>
    <Transition name="scale">
      <div v-if="modelValue" class="modal-container" @click.self="close">
        <section class="webdav-modal">
          <header class="modal-header">
            <div>
              <h2>备份恢复与文件管理</h2>
              <p class="subtitle">{{ locationSubtitle }}</p>
            </div>
            <div class="header-actions">
              <span v-if="locationAvailable" class="auto-mark" :class="{ on: autoBackupEnabled }">
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                  <circle cx="12" cy="12" r="9" />
                  <path d="M12 7v5l3 2" />
                </svg>
                <span>定时备份{{ autoBackupEnabled ? '已开启' : '未开启' }}</span>
              </span>
              <button class="icon-btn" @click="close" aria-label="关闭">
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                  <path d="M18 6 6 18M6 6l12 12" />
                </svg>
              </button>
            </div>
          </header>

          <div class="location-switch" role="tablist" aria-label="备份位置">
            <button
              v-for="option in BACKUP_LOCATION_OPTIONS"
              :key="option.value"
              role="tab"
              :aria-selected="backupLocation === option.value"
              :class="['location-tab', { active: backupLocation === option.value }]"
              :disabled="working || loading"
              @click="switchLocation(option.value)"
            >{{ option.label }}</button>
          </div>

          <div v-if="!locationAvailable" class="notice warning">
            <strong>{{ unavailableTitle }}</strong>
            <span>{{ unavailableMessage }}</span>
          </div>

          <template v-else>
            <div class="toolbar">
              <div class="toolbar-left">
                <button class="action-btn primary" :disabled="working" @click="createBackup">
                  备份当前数据
                </button>
                <button class="action-btn" :disabled="working || loading" @click="loadFiles(currentPath)">
                  刷新列表
                </button>
                <button class="action-btn" :disabled="working" @click="triggerUpload">
                  上传文件
                </button>
                <input
                  ref="fileInputRef"
                  type="file"
                  multiple
                  class="hidden-input"
                  @change="handleUpload"
                />
                <button class="action-btn" :disabled="working || creatingFolder" @click="startCreateFolder">
                  创建文件夹
                </button>
              </div>
              <button
                class="action-btn danger"
                :disabled="working || selectedPaths.length === 0"
                @click="removeSelected"
              >
                删除选中项
              </button>
            </div>

            <div class="path-bar">
              <span class="path-label">当前目录</span>
              <code>{{ currentPath }}</code>
            </div>

            <p class="backup-hint">
              备份文件包含书源登录凭据、Cookie 与阅读配置等敏感信息，请妥善保管，不要随意分享或上传至公开位置。
            </p>

            <div v-if="creatingFolder" class="create-folder-bar">
              <input
                ref="folderNameInputRef"
                v-model="newFolderName"
                class="folder-name-input"
                type="text"
                placeholder="文件夹名称"
                :disabled="working"
                @keydown.enter="submitCreateFolder"
                @keydown.esc="cancelCreateFolder"
              />
              <button class="action-btn primary" :disabled="working" @click="submitCreateFolder">确定</button>
              <button class="action-btn" :disabled="working" @click="cancelCreateFolder">取消</button>
            </div>

            <div v-if="errorMessage" class="notice error">
              <strong>加载失败</strong>
              <span>{{ errorMessage }}</span>
            </div>

            <div class="file-list">
              <div v-if="loading" class="empty-state">正在加载文件列表...</div>
              <div v-else-if="entries.length === 0" class="empty-state">当前目录为空</div>
              <div v-else v-for="entry in entries" :key="entry.path" class="file-row">
                <label v-if="entry.toParent" class="file-check" title="全选当前目录下的文件">
                  <input
                    type="checkbox"
                    :checked="allCurrentSelected"
                    :indeterminate.prop="someCurrentSelected && !allCurrentSelected"
                    :disabled="working || currentDirFilePaths.length === 0"
                    @change="toggleSelectAllCurrent"
                  />
                </label>
                <label v-else class="file-check">
                  <input
                    type="checkbox"
                    :checked="selectedPaths.includes(entry.path)"
                    @change="toggleSelection(entry.path)"
                  />
                </label>

                <button
                  class="file-main"
                  :class="{ directory: entry.isDirectory }"
                  @click="openEntry(entry)"
                >
                  <span class="file-icon">{{ entry.isDirectory ? '📁' : '📄' }}</span>
                  <span class="file-name">{{ entry.name }}</span>
                </button>

                <span class="file-meta">{{ entry.isDirectory ? '目录' : formatSize(entry.size) }}</span>
                <span class="file-meta">{{ formatDate(entry.lastModified) }}</span>

                <div class="file-actions">
                  <button
                    v-if="!entry.isDirectory && isBackupFile(entry.name)"
                    class="mini-btn"
                    :disabled="working"
                    @click="restoreBackup(entry)"
                  >
                    恢复
                  </button>
                  <button
                    v-if="!entry.isDirectory && isBackupFile(entry.name)"
                    class="mini-btn"
                    :disabled="working"
                    @click="mergeBackup(entry)"
                  >
                    合并
                  </button>
                  <button
                    v-if="!entry.isDirectory"
                    class="mini-btn"
                    :disabled="working"
                    @click="downloadEntry(entry)"
                  >
                    下载
                  </button>
                  <button
                    v-if="!entry.toParent"
                    class="mini-btn danger"
                    :disabled="working"
                    @click="removeEntry(entry)"
                  >
                    删除
                  </button>
                </div>
              </div>
            </div>
          </template>
        </section>
      </div>
    </Transition>
  </Teleport>
</template>

<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import { useAppStore } from '../stores/app'
import {
  assertBackupSize,
  createLocalDirBackupBundle,
  createWebdavBackupPayload,
  mergeWebdavBackup,
  parseWebdavBackup,
  restoreWebdavBackup,
  serializeWebdavBackup,
  type RestoreFullAssetsResult,
} from '../utils/webdavBackup'
import { backupLocalBooksToLocal, LOCAL_BOOKS_BACKUP_DIR } from '../api/localBooksBackup'
import {
  BACKUP_LOCATION_OPTIONS,
  createBackupFolder,
  deleteBackupFile,
  deleteBackupFiles,
  listBackupFiles,
  readBackupFileBlob,
  readBackupFileText,
  uploadBackupFiles,
  uploadBackupText,
  type BackupFileEntry,
  type BackupLocation,
} from '../utils/backupStorage'
import { isAutoBackupEnabled, loadAutoBackupConfig } from '../utils/autoBackup'

// 备份恢复页可切换 WebDAV 服务器与本地目录两处；两处备份格式一致，共用同一套文件管理逻辑。
const backupLocation = ref<BackupLocation>('webdav')

type EntryRow = BackupFileEntry & { toParent?: boolean }

const props = defineProps<{
  modelValue: boolean
}>()

const emit = defineEmits<{
  'update:modelValue': [value: boolean]
}>()

const appStore = useAppStore()
const fileInputRef = ref<HTMLInputElement | null>(null)
const folderNameInputRef = ref<HTMLInputElement | null>(null)
const currentPath = ref('/')
const entries = ref<EntryRow[]>([])
const selectedPaths = ref<string[]>([])
// 当前目录内的文件条目（不含目录与 .. 导航行），用于 .. 行的「全选当前目录文件」
const currentDirFilePaths = computed<string[]>(() =>
  entries.value.filter((entry) => !entry.toParent && !entry.isDirectory).map((entry) => entry.path),
)
// 当前目录文件是否全部选中
const allCurrentSelected = computed<boolean>(() =>
  currentDirFilePaths.value.length > 0 && currentDirFilePaths.value.every((p) => selectedPaths.value.includes(p)),
)
// 当前目录文件是否部分选中（用于半选态）
const someCurrentSelected = computed<boolean>(() =>
  currentDirFilePaths.value.some((p) => selectedPaths.value.includes(p)),
)
const loading = ref(false)
const working = ref(false)
const errorMessage = ref('')
const creatingFolder = ref(false)
const newFolderName = ref('')
const autoBackupEnabled = ref(isAutoBackupEnabled(loadAutoBackupConfig()))

const locationSubtitle = computed(() =>
  backupLocation.value === 'local'
    ? '浏览本地目录中的备份文件，下载、上传、恢复或合并数据'
    : '将书架、书源、RSS、书签、净化规则和本地阅读配置备份到服务器',
)

// 两处备份都写入服务器磁盘（WebDAV 远程目录 / 服务器本地目录），权限模型完全一致：
// 安全模式要求登录且账号开启「服务器备份」；非安全模式没有账号体系，直接可用。
const locationAvailable = computed(() => {
  if (!appStore.isSecureMode) return true
  return appStore.isLoggedIn && !!appStore.userInfo?.enableWebdav
})

const unavailableTitle = computed(() => {
  if (!appStore.isSecureMode) return ''
  return appStore.isLoggedIn ? '当前账号尚未开启服务器备份' : '需要先登录后才能使用备份恢复'
})

const unavailableMessage = computed(() => {
  if (!appStore.isSecureMode) return ''
  if (!appStore.isLoggedIn) {
    return '登录后如果账号具备服务器备份权限，就可以把数据备份到服务器或本地目录并执行恢复。'
  }
  // WebDAV 与本地目录共用同一份权限文案，避免两个位置提示不一致。
  return '请在用户管理中为当前账号开启服务器备份权限后再使用备份恢复功能。'
})

watch(
  () => props.modelValue,
  (visible) => {
    if (visible && locationAvailable.value) {
      autoBackupEnabled.value = isAutoBackupEnabled(loadAutoBackupConfig())
      void loadFiles(currentPath.value)
    }
    if (!visible) {
      errorMessage.value = ''
      selectedPaths.value = []
      creatingFolder.value = false
      newFolderName.value = ''
    }
  },
)

/** 切换备份位置：重置路径与选择，重新拉取列表。 */
function switchLocation(next: BackupLocation) {
  if (next === backupLocation.value || working.value || loading.value) return
  backupLocation.value = next
  currentPath.value = '/'
  selectedPaths.value = []
  errorMessage.value = ''
  creatingFolder.value = false
  newFolderName.value = ''
  if (locationAvailable.value) void loadFiles(currentPath.value)
}

function close() {
  emit('update:modelValue', false)
}

function isBackupFile(name: string) {
  const lower = name.toLowerCase()
  // 应用生成的备份形如 reader-backup-YYYYMMDD-HHMMSS.json。
  // 下载后再上传时，部分系统（iOS 文件 App）可能改动/丢失 .json 后缀，
  // 因此同时按文件名前缀识别，避免重新上传的备份丢失「恢复」按钮。
  return lower.startsWith('reader-backup-') || lower.endsWith('.json')
}

function formatSize(size: number) {
  if (!size) return '0 B'
  const units = ['B', 'KB', 'MB', 'GB']
  let value = size
  let unitIndex = 0
  while (value >= 1024 && unitIndex < units.length - 1) {
    value /= 1024
    unitIndex += 1
  }
  return `${value >= 10 || unitIndex === 0 ? value.toFixed(0) : value.toFixed(1)} ${units[unitIndex]}`
}

function formatDate(timestamp: number) {
  if (!timestamp) return '-'
  return new Date(timestamp).toLocaleString()
}

function toParentPath(path: string) {
  if (path === '/' || !path) return '/'
  const parts = path.split('/').filter(Boolean)
  parts.pop()
  return parts.length ? `/${parts.join('/')}` : '/'
}

function toggleSelection(path: string) {
  if (selectedPaths.value.includes(path)) {
    selectedPaths.value = selectedPaths.value.filter((item) => item !== path)
  } else {
    selectedPaths.value = selectedPaths.value.concat(path)
  }
}

/**
 * .. 行的「全选当前目录文件」：按当前目录文件整体切换。
 * 全选时把尚未勾选的文件补进选中；取消时把这些文件从选中移除，
 * 不影响其它目录文件（其它目录文件也不会出现在当前目录列表里）。
 */
function toggleSelectAllCurrent() {
  const paths = currentDirFilePaths.value
  if (!paths.length) return
  const shouldSelect = !allCurrentSelected.value
  if (shouldSelect) {
    selectedPaths.value = Array.from(new Set([...selectedPaths.value, ...paths]))
  } else {
    const toRemove = new Set(paths)
    selectedPaths.value = selectedPaths.value.filter((item) => !toRemove.has(item))
  }
}

async function loadFiles(path = '/') {
  loading.value = true
  errorMessage.value = ''
  try {
    const list = await listBackupFiles(backupLocation.value, path)
    currentPath.value = path
    selectedPaths.value = []
    const rows: EntryRow[] = path !== '/'
      ? [{
          name: '..',
          size: 0,
          path: toParentPath(path),
          lastModified: 0,
          isDirectory: true,
          toParent: true,
        }]
      : []
    rows.push(...list.sort((a, b) => {
      // 目录始终排在文件前面，目录之间仍按名称升序
      if (a.isDirectory !== b.isDirectory) return a.isDirectory ? -1 : 1
      if (a.isDirectory) return a.name.localeCompare(b.name)
      // 文件按修改时间倒序，最新的排在最上面；时间相同时按文件名倒序兜底
      if (a.lastModified !== b.lastModified) return b.lastModified - a.lastModified
      return b.name.localeCompare(a.name)
    }))
    entries.value = rows
  } catch (error) {
    errorMessage.value = (error as Error).message || (backupLocation.value === 'local' ? '无法读取本地目录备份文件列表' : '无法读取服务器备份文件列表')
    entries.value = []
  } finally {
    loading.value = false
  }
}

function openEntry(entry: EntryRow) {
  if (entry.isDirectory) {
    void loadFiles(entry.path)
  }
}

function triggerUpload() {
  fileInputRef.value?.click()
}

function startCreateFolder() {
  creatingFolder.value = true
  newFolderName.value = ''
  void nextTick(() => folderNameInputRef.value?.focus())
}

function cancelCreateFolder() {
  creatingFolder.value = false
  newFolderName.value = ''
}

async function submitCreateFolder() {
  const name = newFolderName.value.trim()
  if (!name) {
    appStore.showToast('请输入文件夹名称', 'error')
    return
  }
  // 与后端保持一致的校验：单个路径段，禁止分隔符与 . / .. 穿越
  if (name.includes('/') || name.includes('\\') || name === '.' || name === '..' || name.startsWith('.')) {
    appStore.showToast('文件夹名称不合法', 'error')
    return
  }
  working.value = true
  try {
    await createBackupFolder(backupLocation.value, currentPath.value, name)
    appStore.showToast('文件夹已创建', 'success')
    creatingFolder.value = false
    newFolderName.value = ''
    await loadFiles(currentPath.value)
  } catch (error) {
    appStore.showToast((error as Error).message || '创建文件夹失败', 'error')
  } finally {
    working.value = false
  }
}

async function handleUpload(event: Event) {
  const input = event.target as HTMLInputElement
  const files = Array.from(input.files || [])
  if (!files.length) return
  working.value = true
  try {
    await uploadBackupFiles(
      backupLocation.value,
      files.map((file) => ({ file, name: file.name })),
      currentPath.value,
    )
    appStore.showToast('文件已上传', 'success')
    await loadFiles(currentPath.value)
  } catch (error) {
    appStore.showToast((error as Error).message || '上传失败', 'error')
  } finally {
    working.value = false
    input.value = ''
  }
}

function buildBackupFilename() {
  const now = new Date()
  const pad = (value: number) => String(value).padStart(2, '0')
  // 毫秒后缀，避免与同秒触发的定时备份同名覆盖。
  return `reader-backup-${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}-${String(now.getMilliseconds()).padStart(3, '0')}.json`
}

async function createBackup() {
  working.value = true
  try {
    // WebDAV 保持轻量；本地目录为全量备份，但正文与封面不再 base64 塞进 JSON，
    // 而是由后端作为真实文件落到本地书专用目录，JSON 只写一个目录引用。
    // 这样本地书再大也不会被 95MB / 70MB / 48MB 上限截断，也就不会出现
    // 「有 N 本本地书体积过大未包含正文」的残缺备份。
    let content: string
    let assets: { books: number; covers: number; skipped: number } | undefined
    if (backupLocation.value === 'local') {
      const bundle = await createLocalDirBackupBundle()
      const r = await backupLocalBooksToLocal({ coverUrls: bundle.coverUrls })
      assets = { books: r.books, covers: r.covers, skipped: r.skipped }
      content = serializeWebdavBackup(bundle.payload)
    } else {
      content = serializeWebdavBackup(await createWebdavBackupPayload())
    }
    assertBackupSize(content)
    // 写到当前浏览目录，和自动备份的可配置目录保持一致。
    const target = currentPath.value || '/backups'
    await uploadBackupText(backupLocation.value, content, buildBackupFilename(), target)
    if (assets) {
      appStore.showToast(
        `备份已保存到 ${target}；本地书 ${assets.books} 本、封面 ${assets.covers} 张已存入 ${LOCAL_BOOKS_BACKUP_DIR}${assets.skipped ? `（跳过 ${assets.skipped} 项）` : ''}`,
        assets.skipped ? 'warning' : 'success',
      )
    } else {
      appStore.showToast(`备份已保存到 ${target}`, 'success')
    }
    await loadFiles(target)
  } catch (error) {
    appStore.showToast((error as Error).message || '备份失败', 'error')
  } finally {
    working.value = false
  }
}

/** 恢复前快照文件名：保留最近几次，误恢复时可再恢复回来。 */
function buildPreRestoreFilename() {
  const now = new Date()
  const pad = (value: number) => String(value).padStart(2, '0')
  return `reader-backup-prerestore-${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}-${String(now.getMilliseconds()).padStart(3, '0')}.json`
}

/**
 * 恢复是「先删后写」的破坏性操作，先留一份当前数据的轻量快照到同一备份位置。
 * 用轻量而非全量：本地书原文件不会被恢复流程删除，快照只需保住书架元数据；
 * 快照失败不阻断恢复，但会提示用户。
 */
async function createPreRestoreSnapshot(): Promise<boolean> {
  try {
    const payload = await createWebdavBackupPayload()
    const content = serializeWebdavBackup(payload)
    assertBackupSize(content)
    await uploadBackupText(
      backupLocation.value,
      content,
      buildPreRestoreFilename(),
      currentPath.value || '/backups',
    )
    return true
  } catch {
    return false
  }
}

/** 全量资源恢复不完整时给出一句可读提示；完整恢复返回空串。 */
function restoreFullWarning(
  res: RestoreFullAssetsResult | undefined,
  opts: { localBooksDir?: string; isLocalLocation: boolean } = { isLocalLocation: false },
): string {
  if (!res) return ''
  const parts: string[] = []
  // 旧版内嵌式全量备份（正文/封面 base64 写在 JSON 里）
  if (res.localBooksSkipped > 0) {
    parts.push(`该备份未包含 ${res.localBooksSkipped} 本本地书的正文（备份时体积超限），需重新导入原文件`)
  }
  if (res.localBooksExpected > res.localBooksImported) {
    parts.push(`本地书正文 ${res.localBooksImported}/${res.localBooksExpected}`)
  }
  if (res.coversExpected > res.coversImported) {
    parts.push(`封面 ${res.coversImported}/${res.coversExpected}`)
  }
  // 新版目录式全量备份（正文/封面是本地书专用目录里的真实文件）
  if (res.localDir) {
    const d = res.localDir
    if (d.error) {
      parts.push(`本地书备份目录恢复失败：${d.error}`)
    } else {
      if (d.books < d.expectedBooks) {
        parts.push(`本地书正文 ${d.books}/${d.expectedBooks} 本（专用目录里缺少部分书）`)
      }
      if (d.skipped > 0) parts.push(`跳过 ${d.skipped} 项`)
    }
  } else if (res.strippedLocalBooks > 0) {
    // 目录式全量备份从 WebDAV 位置恢复：正文读不到，已主动不写入这些本地书条目，
    // 避免书架上出现打不开的坏书。明确告知用户切换位置才能还原它们。
    parts.push(`已跳过 ${res.strippedLocalBooks} 本本地书（正文在「本地目录」的专用目录，当前位置读不到，未写入书架以免出现打不开的书）；请切换到「本地目录」位置恢复这些书`)
  } else if (opts.localBooksDir && !opts.isLocalLocation) {
    parts.push(`该备份的本地书原文件存放在本地目录 ${opts.localBooksDir}，请切换到「本地目录」位置恢复才能一并还原`)
  }
  if (res.errors.length) parts.push(res.errors[0])
  return parts.join('；')
}

async function downloadEntry(entry: EntryRow) {
  working.value = true
  try {
    const blob = await readBackupFileBlob(backupLocation.value, entry.path)
    const url = URL.createObjectURL(blob)
    const link = document.createElement('a')
    link.href = url
    link.download = entry.name
    document.body.appendChild(link)
    link.click()
    link.remove()
    URL.revokeObjectURL(url)
  } catch (error) {
    appStore.showToast((error as Error).message || '下载失败', 'error')
  } finally {
    working.value = false
  }
}

async function removeEntry(entry: EntryRow) {
  if (!confirm(`确定删除 ${entry.name} 吗？`)) return
  working.value = true
  try {
    await deleteBackupFile(backupLocation.value, entry.path)
    appStore.showToast('文件已删除', 'success')
    await loadFiles(currentPath.value)
  } catch (error) {
    appStore.showToast((error as Error).message || '删除失败', 'error')
  } finally {
    working.value = false
  }
}

async function removeSelected() {
  if (!selectedPaths.value.length) return
  if (!confirm(`确定删除选中的 ${selectedPaths.value.length} 个项目吗？`)) return
  working.value = true
  try {
    await deleteBackupFiles(backupLocation.value, selectedPaths.value)
    appStore.showToast('选中文件已删除', 'success')
    await loadFiles(currentPath.value)
  } catch (error) {
    appStore.showToast((error as Error).message || '批量删除失败', 'error')
  } finally {
    working.value = false
  }
}

async function restoreBackup(entry: EntryRow) {
  if (!confirm(`确定从 ${entry.name} 恢复数据吗？这会覆盖当前书架、书源、RSS、书签和相关本地配置。`)) {
    return
  }

  working.value = true
  try {
    const raw = await readBackupFileText(backupLocation.value, entry.path)
    // 先解析再快照，避免文件损坏时做无用写入。
    const payload = parseWebdavBackup(raw)
    const snapshotOk = await createPreRestoreSnapshot()
    const isLocalLocation = backupLocation.value === 'local'
    const res = await restoreWebdavBackup(payload, { restoreLocalDir: isLocalLocation })
    const warning = restoreFullWarning(res, { localBooksDir: payload.localBooksDir, isLocalLocation })
    if (warning) {
      appStore.showToast(`恢复完成，但部分资源未写回：${warning}`, 'warning', 6000)
    } else {
      appStore.showToast(
        snapshotOk ? '恢复完成（已保留恢复前快照），正在刷新页面' : '恢复完成，正在刷新页面',
        snapshotOk ? 'success' : 'warning',
        4000,
      )
    }
    window.setTimeout(() => {
      window.location.reload()
    }, 1600)
  } catch (error) {
    appStore.showToast((error as Error).message || '恢复失败', 'error')
    working.value = false
  }
}

async function mergeBackup(entry: EntryRow) {
  if (!confirm(`确定从 ${entry.name} 合并数据吗？这会把备份中的书籍、书源、RSS、书签等并入当前数据：相同书籍取阅读进度较新的版本，不会删除当前已有的书籍。`)) {
    return
  }

  working.value = true
  try {
    const raw = await readBackupFileText(backupLocation.value, entry.path)
    const payload = parseWebdavBackup(raw)
    const isLocalLocation = backupLocation.value === 'local'
    const res = await mergeWebdavBackup(payload, { restoreLocalDir: isLocalLocation })
    const warning = restoreFullWarning(res, { localBooksDir: payload.localBooksDir, isLocalLocation })
    if (warning) {
      appStore.showToast(`合并完成，但部分资源未写回：${warning}`, 'warning', 6000)
    } else {
      appStore.showToast('合并完成，正在刷新页面', 'success')
    }
    window.setTimeout(() => {
      window.location.reload()
    }, 1600)
  } catch (error) {
    appStore.showToast((error as Error).message || '合并失败', 'error')
    working.value = false
  }
}
</script>

<style scoped>
.modal-overlay {
  position: fixed;
  inset: 0;
  background: rgba(15, 23, 42, 0.45);
  backdrop-filter: blur(6px);
  z-index: var(--z-overlay);
}

.modal-container {
  position: fixed;
  inset: 0;
  z-index: var(--z-modal);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: var(--space-6);
}

.webdav-modal {
  width: min(980px, 100%);
  max-height: min(88vh, 920px);
  background: var(--color-bg-elevated);
  border: 1px solid var(--color-border-light);
  border-radius: var(--radius-xl);
  box-shadow: var(--shadow-xl);
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.modal-header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: var(--space-4);
  padding: var(--space-5) var(--space-6);
  border-bottom: 1px solid var(--color-divider);
}

.modal-header h2 {
  font-size: var(--text-xl);
  font-weight: 700;
}

.subtitle {
  margin-top: var(--space-1);
  color: var(--color-text-secondary);
  font-size: var(--text-sm);
}

.header-actions {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  flex: none;
}

.icon-btn,
.action-btn,
.mini-btn,
.file-main {
  border: none;
  background: none;
  font: inherit;
}

.icon-btn {
  width: 38px;
  height: 38px;
  border-radius: var(--radius-md);
  color: var(--color-text-secondary);
  display: flex;
  align-items: center;
  justify-content: center;
}

.icon-btn:hover {
  background: var(--color-bg-hover);
}

.icon-btn svg {
  width: 18px;
  height: 18px;
}

.location-switch {
  display: flex;
  gap: var(--space-1);
  margin: var(--space-4) var(--space-6) 0;
  padding: 4px;
  border-radius: var(--radius-lg);
  background: var(--color-bg-sunken);
}

.location-tab {
  flex: 1;
  min-height: 38px;
  border: none;
  border-radius: var(--radius-md);
  background: transparent;
  color: var(--color-text-secondary);
  font: inherit;
  font-size: var(--text-sm);
  font-weight: 600;
  cursor: pointer;
  transition: all var(--duration-fast);
}

.location-tab.active {
  background: var(--color-bg-elevated);
  color: var(--color-primary);
  box-shadow: var(--shadow-sm);
}

.location-tab:disabled {
  cursor: not-allowed;
  opacity: 0.6;
}

.backup-hint {
  margin: var(--space-2) var(--space-6) 0;
  color: var(--color-text-tertiary);
  font-size: var(--text-xs);
  line-height: 1.5;
}

.auto-mark {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 6px 12px;
  border-radius: 999px;
  background: var(--color-bg-sunken);
  color: var(--color-text-tertiary);
  font-size: var(--text-xs);
  white-space: nowrap;
}

.auto-mark.on {
  background: color-mix(in srgb, var(--color-primary) 14%, transparent);
  color: var(--color-primary);
}

.auto-mark svg {
  width: 14px;
  height: 14px;
}

.toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-3);
  padding: var(--space-4) var(--space-6);
  border-bottom: 1px solid var(--color-divider);
}

.toolbar-left {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-2);
}

.action-btn,
.mini-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border-radius: var(--radius-md);
  border: 1px solid var(--color-border-light);
  background: var(--color-bg-sunken);
  color: var(--color-text);
  transition: all var(--duration-fast);
}

.action-btn {
  min-height: 38px;
  padding: 0 var(--space-4);
  font-size: var(--text-sm);
  font-weight: 600;
}

.mini-btn {
  min-height: 30px;
  padding: 0 var(--space-3);
  font-size: var(--text-xs);
  font-weight: 600;
}

.action-btn.primary {
  background: var(--color-primary);
  border-color: var(--color-primary);
  color: #fff;
}

.action-btn.danger,
.mini-btn.danger {
  color: var(--color-danger);
}

.action-btn:disabled,
.mini-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.path-bar,
.notice {
  margin: var(--space-4) var(--space-6) 0;
}

.path-bar {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  color: var(--color-text-secondary);
  font-size: var(--text-sm);
}

.path-bar code {
  padding: var(--space-1) var(--space-2);
  border-radius: var(--radius-sm);
  background: var(--color-bg-sunken);
  color: var(--color-text);
}

.create-folder-bar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--space-2);
  margin: var(--space-3) var(--space-6) 0;
  padding: var(--space-3) var(--space-4);
  border-radius: var(--radius-md);
  background: var(--color-bg-sunken);
}

.folder-name-input {
  flex: 1;
  min-width: 160px;
  min-height: 38px;
  padding: 0 var(--space-3);
  border: 1px solid var(--color-border-light);
  border-radius: var(--radius-md);
  background: var(--color-bg-elevated);
  color: var(--color-text);
  font: inherit;
  font-size: var(--text-sm);
}

.folder-name-input:focus {
  outline: none;
  border-color: var(--color-primary);
}

.notice {
  display: grid;
  gap: 4px;
  padding: var(--space-3) var(--space-4);
  border-radius: var(--radius-md);
  font-size: var(--text-sm);
}

.notice.warning {
  background: color-mix(in srgb, var(--color-primary) 12%, transparent);
  border: 1px solid color-mix(in srgb, var(--color-primary) 18%, transparent);
}

.notice.error {
  background: rgba(245, 34, 45, 0.08);
  border: 1px solid rgba(245, 34, 45, 0.14);
}

.file-list {
  flex: 1;
  overflow: auto;
  padding: var(--space-4) var(--space-6) var(--space-6);
}

.file-row {
  display: grid;
  grid-template-columns: 28px minmax(0, 1fr) 90px 180px auto;
  align-items: center;
  gap: var(--space-3);
  min-height: 56px;
  padding: 0 var(--space-3);
  border-bottom: 1px solid var(--color-divider);
}

.file-row:last-child {
  border-bottom: none;
}

.file-check {
  display: flex;
  align-items: center;
  justify-content: center;
}

.file-check.placeholder {
  width: 20px;
}

.file-main {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  min-width: 0;
  padding: 0;
  text-align: left;
  color: var(--color-text);
}

.file-main.directory .file-name {
  color: var(--color-primary);
}

.file-icon {
  font-size: 18px;
}

.file-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.file-meta {
  font-size: var(--text-xs);
  color: var(--color-text-tertiary);
}

.file-actions {
  display: flex;
  justify-content: flex-end;
  gap: var(--space-2);
}

.empty-state {
  display: flex;
  align-items: center;
  justify-content: center;
  min-height: 220px;
  color: var(--color-text-tertiary);
  font-size: var(--text-sm);
}

.hidden-input {
  display: none;
}

@media (max-width: 768px) {
  .modal-container {
    padding: var(--space-3);
  }

  .webdav-modal {
    max-height: 92vh;
  }

  .toolbar {
    flex-direction: column;
    align-items: stretch;
  }

  .toolbar-left {
    width: 100%;
  }

  .file-row {
    grid-template-columns: 28px minmax(0, 1fr);
    padding: var(--space-3);
  }

  .file-meta {
    display: none;
  }

  .file-actions {
    grid-column: 2;
    justify-content: flex-start;
    flex-wrap: wrap;
  }
}
</style>
