<template>
  <Teleport to="body">
    <Transition name="fade">
      <div v-if="modelValue" class="modal-overlay" @click="close"></div>
    </Transition>
    <Transition name="scale">
      <div v-if="modelValue" class="modal-container" @click.self="close">
        <section class="auto-dialog">
          <header class="modal-header">
            <div>
              <h2>定时备份</h2>
              <p class="subtitle">到点时自动生成备份，WebDAV 与本地目录各自独立配置</p>
            </div>
            <button class="icon-btn" @click="close" aria-label="关闭">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                <path d="M18 6 6 18M6 6l12 12" />
              </svg>
            </button>
          </header>

          <div class="auto-dialog-body">
            <div v-if="!backupAllowed" class="permission-notice">
              <strong>当前账号未开启服务器备份</strong>
              <span>WebDAV 与本地目录备份都写入服务器磁盘，请在用户管理中为当前账号开启服务器备份权限后再使用定时备份。</span>
            </div>

            <!-- WebDAV 区域 -->
            <div class="location-card" :class="{ active: config.webdav.enabled }">
              <div class="location-head">
                <span class="location-icon webdav">
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                    <path d="M4 7h16M4 12h16M4 17h10" />
                  </svg>
                </span>
                <span class="location-copy">
                  <strong>WebDAV 服务器</strong>
                  <small>备份到服务器，可跨设备恢复</small>
                </span>
                <label class="switch" :title="config.webdav.enabled ? '关闭 WebDAV 定时备份' : '开启 WebDAV 定时备份'">
                  <input v-model="config.webdav.enabled" type="checkbox" :disabled="!backupAllowed" @change="persist" />
                  <span class="switch-track"></span>
                </label>
              </div>
              <div class="location-options">
                <label class="dialog-row">
                  <span class="dialog-label">备份间隔</span>
                  <select v-model.number="config.webdav.intervalHours" :disabled="!backupAllowed" @change="persist">
                    <option v-for="opt in intervalOptions" :key="opt.value" :value="opt.value">{{ opt.label }}</option>
                  </select>
                </label>
                <label class="dialog-row">
                  <span class="dialog-label">保留份数</span>
                  <select v-model.number="config.webdav.keepCount" :disabled="!backupAllowed" @change="persist">
                    <option :value="0">不清理</option>
                    <option :value="3">最近 3 份</option>
                    <option :value="7">最近 7 份</option>
                    <option :value="15">最近 15 份</option>
                    <option :value="30">最近 30 份</option>
                  </select>
                </label>
              </div>
              <div class="location-foot">
                <div class="location-path">
                  <span class="path-tag">路径</span>
                  <code class="path-value">{{ config.webdav.targetDir }}</code>
                </div>
                <div class="foot-actions">
                  <span class="loc-status" :class="locStatusClass('webdav')">{{ locStatusText('webdav') }}</span>
                  <button class="backup-now-btn" :disabled="!backupAllowed || !!busyLocation" @click="backupNow('webdav')">
                    {{ busyLocation === 'webdav' ? '备份中…' : '立即备份' }}
                  </button>
                </div>
              </div>
            </div>

            <!-- 本地目录区域 -->
            <div class="location-card" :class="{ active: config.local.enabled }">
              <div class="location-head">
                <span class="location-icon local">
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                    <path d="M4 4h6l2 2h8v12H4z" />
                  </svg>
                </span>
                <span class="location-copy">
                  <strong>本地目录</strong>
                  <small>备份到已授权的自定义目录，或默认目录</small>
                </span>
                <label class="switch" :title="config.local.enabled ? '关闭本地目录定时备份' : '开启本地目录定时备份'">
                  <input v-model="config.local.enabled" type="checkbox" :disabled="!backupAllowed" @change="persist" />
                  <span class="switch-track"></span>
                </label>
              </div>
              <div class="location-options">
                <label class="dialog-row">
                  <span class="dialog-label">备份间隔</span>
                  <select v-model.number="config.local.intervalHours" :disabled="!backupAllowed" @change="persist">
                    <option v-for="opt in intervalOptions" :key="opt.value" :value="opt.value">{{ opt.label }}</option>
                  </select>
                </label>
                <label class="dialog-row">
                  <span class="dialog-label">保留份数</span>
                  <select v-model.number="config.local.keepCount" :disabled="!backupAllowed" @change="persist">
                    <option :value="0">不清理</option>
                    <option :value="3">最近 3 份</option>
                    <option :value="7">最近 7 份</option>
                    <option :value="15">最近 15 份</option>
                    <option :value="30">最近 30 份</option>
                  </select>
                </label>
              </div>
              <div class="location-full">
                <div class="full-copy">
                  <strong>全量备份到本地</strong>
                  <small>默认轻量备份。开启后本地书原文件与封面单独存入「本地书备份目录」，不受体积限制，恢复时一并还原</small>
                </div>
                <label class="switch" :title="config.local.fullBackup ? '关闭全量备份（改为轻量）' : '开启全量备份到本地'">
                  <input v-model="config.local.fullBackup" type="checkbox" :disabled="!backupAllowed" @change="persist" />
                  <span class="switch-track"></span>
                </label>
              </div>
              <div class="location-foot">
                <div class="location-path">
                  <span class="path-tag">路径</span>
                  <code class="path-value">{{ localRootHint || (backupAllowed ? '读取中…' : '需服务器备份权限') }}</code>
                </div>
                <div class="foot-actions">
                  <span class="loc-status" :class="locStatusClass('local')">{{ locStatusText('local') }}</span>
                  <button class="backup-now-btn" :disabled="!backupAllowed || !!busyLocation" @click="backupNow('local')">
                    {{ busyLocation === 'local' ? '备份中…' : '立即备份' }}
                  </button>
                </div>
              </div>
            </div>

            <p class="auto-dialog-hint">
              仅在应用打开且到点时自动执行。两处各自独立：开启哪处就按该处的间隔备份到该处。
              默认均为轻量备份（书架、书源、配置等元数据）；本地目录可单独开启「全量备份到本地」，
              此时本地书原文件与封面会作为真实文件存入本地书备份目录（/local-books），不再写入 JSON，
              因此不受体积上限限制，恢复时一并还原。本地备份目录为可选项——仅当安装向导填写了目录，
              且已在「应用设置 → 可访问文件」把它授权为「读写」时才写入该目录，否则自动使用上方默认目录。
            </p>
          </div>

        </section>
      </div>
    </Transition>
  </Teleport>
</template>

<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useAppStore } from '../stores/app'
import {
  AUTO_BACKUP_INTERVAL_OPTIONS,
  isTargetDue,
  loadAutoBackupConfig,
  runAutoBackupNow,
  saveAutoBackupConfig,
  type AutoBackupConfig,
  type BackupLocation,
} from '../utils/autoBackup'
import { getBackupRootInfo } from '../utils/backupStorage'

const props = defineProps<{ modelValue: boolean }>()
const emit = defineEmits<{ 'update:modelValue': [value: boolean] }>()

const appStore = useAppStore()
const intervalOptions = AUTO_BACKUP_INTERVAL_OPTIONS
const config = ref<AutoBackupConfig>(loadAutoBackupConfig())
const busyLocation = ref<BackupLocation | null>(null)
const localRootHint = ref('')
const tick = ref(0)

// 安全模式下 WebDAV 与本地目录备份都写入服务器，权限模型一致：登录且账号开启「服务器备份」。
// 非安全模式没有账号体系，直接可用。
const backupAllowed = computed(
  () => !appStore.isSecureMode || (appStore.isLoggedIn && !!appStore.userInfo?.enableWebdav),
)
let ticker: number | null = null

function locStatusText(location: BackupLocation): string {
  void tick.value
  const c = config.value[location]
  if (!c.enabled) return '未开启'
  if (!c.lastRunAt) return '等待首次备份'
  const last = new Date(c.lastRunAt).toLocaleString()
  return `${last}${isTargetDue(config.value, location) ? ' · 已到点' : ''}`
}

function locStatusClass(location: BackupLocation): string {
  const c = config.value[location]
  if (!c.enabled) return 'off'
  if (isTargetDue(config.value, location)) return 'due'
  return 'on'
}

function persist() {
  saveAutoBackupConfig(config.value)
}

async function refreshLocalRoot() {
  // 没有权限时接口会直接拒绝，不必发起请求，避免路径位置一直显示「读取中」。
  if (!backupAllowed.value) {
    localRootHint.value = ''
    return
  }
  try {
    const info = await getBackupRootInfo('local')
    localRootHint.value = info?.root || info?.home || ''
  } catch {
    localRootHint.value = ''
  }
}

async function backupNow(location: BackupLocation) {
  if (busyLocation.value) return
  if (!backupAllowed.value) {
    appStore.showToast('当前账号未开启服务器备份权限，无法执行备份', 'error')
    return
  }
  busyLocation.value = location
  try {
    // 传 locations 只备份该位置，且不要求它的定时开关已开启——「立即备份」是手动触发。
    const result = await runAutoBackupNow(config.value, [location])
    if (!result.ok) throw new Error(result.error || '备份失败')
    const label = location === 'webdav' ? 'WebDAV' : '本地目录'
    const r = (result.results || []).find((item) => item.location === location)
    const extra = r?.ok && r.assets
      ? `（本地书 ${r.assets.books} 本、封面 ${r.assets.covers} 张）`
      : ''
    appStore.showToast(`${label} 备份完成${extra}`, 'success')
    config.value = loadAutoBackupConfig()
  } catch (error) {
    appStore.showToast((error as Error).message || '备份失败', 'error')
  } finally {
    busyLocation.value = null
  }
}

function close() {
  emit('update:modelValue', false)
}

watch(
  () => props.modelValue,
  (visible) => {
    if (visible) {
      config.value = loadAutoBackupConfig()
      void refreshLocalRoot()
    }
  },
)

onMounted(() => {
  ticker = window.setInterval(() => {
    tick.value += 1
  }, 30_000)
})

onUnmounted(() => {
  if (ticker != null) {
    window.clearInterval(ticker)
    ticker = null
  }
})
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

.auto-dialog {
  width: min(680px, 100%);
  max-height: min(86vh, 720px);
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

button {
  font: inherit;
  cursor: pointer;
}

.icon-btn {
  width: 38px;
  height: 38px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border: none;
  background: transparent;
  color: var(--color-text-secondary);
}

.icon-btn svg {
  width: 20px;
  height: 20px;
}

.auto-dialog-body {
  padding: var(--space-5) var(--space-6);
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: var(--space-4);
}

.location-card {
  border: 1px solid var(--color-border-light);
  border-radius: var(--radius-lg);
  padding: var(--space-4);
  display: flex;
  flex-direction: column;
  gap: var(--space-3);
  transition: border-color var(--duration-fast);
}

.location-card.active {
  border-color: var(--color-primary);
}

.location-head {
  display: flex;
  align-items: center;
  gap: var(--space-3);
}

.location-icon {
  width: 38px;
  height: 38px;
  border-radius: var(--radius-md);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex: none;
}

.location-icon.webdav {
  background: rgba(16, 185, 129, 0.14);
  color: #10b981;
}

.location-icon.local {
  background: rgba(59, 130, 246, 0.14);
  color: #3b82f6;
}

.location-icon svg {
  width: 20px;
  height: 20px;
}

.location-copy {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-width: 0;
}

.location-copy strong {
  font-size: var(--text-sm);
  font-weight: 700;
}

.location-copy small {
  margin-top: 2px;
  color: var(--color-text-tertiary);
  font-size: var(--text-xs);
}

.switch {
  position: relative;
  flex: none;
  cursor: pointer;
}

.switch input {
  position: absolute;
  opacity: 0;
  width: 0;
  height: 0;
}

.switch-track {
  display: block;
  width: 44px;
  height: 24px;
  border-radius: 999px;
  background: var(--color-border-light);
  transition: background var(--duration-fast);
}

.switch-track::after {
  content: '';
  position: absolute;
  top: 3px;
  left: 3px;
  width: 18px;
  height: 18px;
  border-radius: 50%;
  background: #fff;
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.25);
  transition: transform var(--duration-fast);
}

.switch input:checked + .switch-track {
  background: var(--color-primary);
}

.switch input:checked + .switch-track::after {
  transform: translateX(20px);
}

.location-options {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: var(--space-3);
}

.dialog-row {
  display: flex;
  flex-direction: column;
  gap: var(--space-2);
  font-size: var(--text-sm);
}

.dialog-label {
  color: var(--color-text-secondary);
}

.dialog-row select {
  min-height: 36px;
  padding: 0 var(--space-3);
  border: 1px solid var(--color-border-light);
  border-radius: var(--radius-md);
  background: var(--color-bg-sunken);
  color: var(--color-text);
  font: inherit;
  font-size: var(--text-sm);
  width: 100%;
}

.dialog-row select:focus {
  outline: none;
  border-color: var(--color-primary);
}

.location-foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: var(--space-2) var(--space-3);
  padding-top: var(--space-3);
  border-top: 1px solid var(--color-divider);
}

.foot-actions {
  display: inline-flex;
  align-items: center;
  gap: var(--space-2);
  flex: none;
}

.location-full {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-3);
  padding: var(--space-3);
  border-radius: var(--radius-md);
  background: var(--color-bg-sunken);
}

.full-copy {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}

.full-copy strong {
  font-size: var(--text-sm);
  font-weight: 700;
}

.full-copy small {
  color: var(--color-text-tertiary);
  font-size: var(--text-xs);
  line-height: 1.5;
}

.location-path {
  display: flex;
  align-items: baseline;
  gap: var(--space-2);
  min-width: 0;
  font-size: var(--text-xs);
}

.path-tag {
  flex: none;
  padding: 2px 8px;
  border-radius: 999px;
  background: var(--color-bg-sunken);
  color: var(--color-text-tertiary);
  font-weight: 600;
}

.location-path code.path-value {
  display: inline-block;
  padding: 3px 9px;
  border-radius: var(--radius-md);
  background: var(--color-bg-elevated);
  border: 1px solid var(--color-border-light);
  color: var(--color-primary);
  font-weight: 700;
  font-size: var(--text-sm);
  letter-spacing: 0.02em;
  word-break: break-all;
}

.loc-status {
  flex: none;
  font-size: var(--text-xs);
  color: var(--color-text-tertiary);
}

.loc-status.on {
  color: var(--color-text-secondary);
}

.loc-status.due {
  color: var(--color-primary);
}

.permission-notice {
  display: flex;
  flex-direction: column;
  gap: var(--space-1);
  padding: var(--space-3) var(--space-4);
  border: 1px solid color-mix(in srgb, var(--color-warning) 35%, transparent);
  border-radius: var(--radius-md);
  background: color-mix(in srgb, var(--color-warning) 12%, transparent);
}

.permission-notice strong {
  font-size: var(--text-sm);
  font-weight: 700;
}

.permission-notice span {
  font-size: var(--text-xs);
  color: var(--color-text-secondary);
  line-height: 1.6;
}

.switch input:disabled + .switch-track,
.dialog-row select:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.auto-dialog-hint {
  margin: 0;
  font-size: var(--text-xs);
  color: var(--color-text-tertiary);
  line-height: 1.6;
}

.backup-now-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-height: 30px;
  padding: 0 var(--space-3);
  border-radius: var(--radius-md);
  border: 1px solid var(--color-primary);
  background: transparent;
  color: var(--color-primary);
  font: inherit;
  font-size: var(--text-xs);
  font-weight: 600;
  white-space: nowrap;
  transition: all var(--duration-fast);
}

.backup-now-btn:not(:disabled):hover {
  background: var(--color-primary);
  color: #fff;
}

.backup-now-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

@media (max-width: 640px) {
  .location-options {
    grid-template-columns: 1fr;
  }
}
</style>
