<template>
  <div id="app">
    <AppTopBar v-if="showHeader" />
    <main class="app-main" :class="{ 'with-bottom-nav': showBottomNav, 'without-header': !showHeader }">
      <router-view />
    </main>
    <AppBottomNav v-if="showBottomNav" />
    <SettingsDrawer v-model="appStore.showSettingsDrawer" />
    <LoginModal v-model="appStore.showLoginModal" />
    <SourceManager v-model="appStore.showSourceManager" />
    <UserManager v-model="appStore.showUserManager" />
    <WebdavManager v-model="appStore.showWebdavManager" />
    <AutoBackupDialog v-model="appStore.showAutoBackupManager" />
    <GroupManagerModal v-model="appStore.showGroupManager" />
    <SearchManageDialog v-model="appStore.showSearchManage" />
    <ExploreManageDialog v-model="appStore.showExploreManage" />
    <SourceCompatibilityDialog v-model="appStore.showSourceCompatibility" />

    <!-- Toast notifications -->
    <div class="toast-container">
      <TransitionGroup name="slide-up">
        <div
          v-for="toast in appStore.toasts"
          :key="toast.id"
          class="toast"
          :class="toast.type"
        >
          {{ toast.message }}
        </div>
      </TransitionGroup>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, defineAsyncComponent, onMounted, onUnmounted, watch } from 'vue'
import { useRoute } from 'vue-router'
import { useAppStore } from './stores/app'
import AppTopBar from './components/AppTopBar.vue'
import AppBottomNav from './components/AppBottomNav.vue'

// 弹窗/抽屉类组件仅在使用时渲染，改为异步组件从首屏主包拆出，降低首屏 JS 体积。
// 它们由 v-model 控制显隐、常驻挂载：拆包后浏览器可并行加载并独立缓存，
// 不再把全部弹窗代码打进 index 主 chunk 阻塞首屏解析。
const SettingsDrawer = defineAsyncComponent(() => import('./components/SettingsDrawer.vue'))
const LoginModal = defineAsyncComponent(() => import('./components/LoginModal.vue'))
const SourceManager = defineAsyncComponent(() => import('./components/SourceManager.vue'))
const UserManager = defineAsyncComponent(() => import('./components/UserManager.vue'))
const WebdavManager = defineAsyncComponent(() => import('./components/WebdavManager.vue'))
const AutoBackupDialog = defineAsyncComponent(() => import('./components/AutoBackupDialog.vue'))
const GroupManagerModal = defineAsyncComponent(() => import('./components/bookshelf/GroupManagerModal.vue'))
const SearchManageDialog = defineAsyncComponent(() => import('./components/SearchManageDialog.vue'))
const ExploreManageDialog = defineAsyncComponent(() => import('./components/ExploreManageDialog.vue'))
const SourceCompatibilityDialog = defineAsyncComponent(() => import('./components/SourceCompatibilityDialog.vue'))
import {
  applyCustomUiTheme,
  loadCustomUiTheme,
  syncUiThemeFromServer,
  resetUiThemeSessionMark,
} from './utils/themeCustom'
import {
  syncReadingStatsFromServer,
  resetReadingStatsSessionMark,
} from './utils/readingStats'
import { startAutoBackupScheduler, type AutoBackupResult } from './utils/autoBackup'

const route = useRoute()
const appStore = useAppStore()

const showHeader = computed(() => route.name !== 'reader')
const showBottomNav = computed(() => route.name !== 'reader')

let stopAutoBackup: (() => void) | null = null
let lastBackupFailToastAt = 0

onMounted(() => {
  // 首屏先用本地缓存即时渲染，避免等待网络期间样式闪烁。
  applyCustomUiTheme(loadCustomUiTheme())
  appStore.fetchUserInfo()

  // 定时备份：同时写入 WebDAV 与本地目录两处，任一处成功即算成功。
  // 只需确认运行环境可用（安全模式需已登录），未到点 / 不可用会自动跳过，不打扰用户。
  stopAutoBackup = startAutoBackupScheduler({
    canBackup: () => {
      if (!appStore.userInfoLoaded) return false
      // 安全模式下 WebDAV 与本地目录备份都写服务器，需登录且账号开启「服务器备份」；
      // 否则每次都只会拿到权限错误，白白触发失败提示与退避。
      if (!appStore.isSecureMode) return true
      return appStore.isLoggedIn && !!appStore.userInfo?.enableWebdav
    },
    // 定时备份失败不再完全静默：否则用户以为一直在备份，实际每次都失败。
    // 同类提示 30 分钟最多一次，避免退避窗口内反复打断。
    onBackup: (result: AutoBackupResult) => {
      if (result.ok) return
      const now = Date.now()
      if (now - lastBackupFailToastAt < 30 * 60 * 1000) return
      lastBackupFailToastAt = now
      appStore.showToast(`定时备份失败：${result.error || '未知原因'}`, 'error')
    },
  })

  window.addEventListener('need-login', handleNeedLogin)
  window.addEventListener('need-admin', handleNeedAdmin)
})

// 账号身份变化触发界面定制 + 阅读记录的同步（覆盖冷启动已登录、登录弹窗、need-login、切换账号）：
// - 登录 / 切换账号：从服务端拉取覆盖本地，让定制与统计跟随账号；
// - 退出登录：清空会话编辑标记与待上行任务，保证下次登录能干净地同步新账号。
// 同时监听 isLoggedIn 与 username：单纯切换账号时 isLoggedIn 不变，仅 username 变化，
// 必须监听 username 才能触发；Vue 对多源 watch 在同一 tick 合并，登录时两者同时变化只回调一次。
watch(
  [() => appStore.isLoggedIn, () => appStore.userInfo?.username || ''],
  ([loggedIn, username], [wasLoggedIn, wasUsername]) => {
    const identityChanged = username !== wasUsername
    if (loggedIn && (!wasLoggedIn || identityChanged)) {
      void syncUiThemeFromServer()
      void syncReadingStatsFromServer()
    } else if (!loggedIn) {
      resetUiThemeSessionMark()
      resetReadingStatsSessionMark()
    }
  },
)

async function handleNeedLogin() {
  await appStore.fetchUserInfo()
  if (!appStore.isLoggedIn) {
    appStore.showLoginModal = true
  }
}

function handleNeedAdmin() {
  appStore.showToast('当前操作需要管理员权限', 'warning')
}

onUnmounted(() => {
  stopAutoBackup?.()
  stopAutoBackup = null
  window.removeEventListener('need-login', handleNeedLogin)
  window.removeEventListener('need-admin', handleNeedAdmin)
})
</script>

<style>
html,
body {
  height: var(--app-height, 100dvh);
  overflow: hidden;
}

#app {
  height: var(--app-height, 100dvh);
  overflow: hidden;
}

.app-main {
  height: calc(var(--app-height, 100dvh) - var(--header-height) - var(--safe-area-top));
  min-height: 0;
  overflow: hidden;
}

.app-main.without-header {
  height: var(--app-height, 100dvh);
}

.app-main.with-bottom-nav {
  padding-bottom: calc(104px + var(--safe-area-bottom));
  height: calc(var(--app-height, 100dvh) - var(--header-height) - var(--safe-area-top));
}
</style>
