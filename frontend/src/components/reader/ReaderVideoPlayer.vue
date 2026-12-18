<template>
  <div class="reader-artplayer-stage">
    <div class="reader-artplayer-wrapper" :style="wrapperStyle">
      <div
        v-if="props.title"
        class="reader-video-title"
        :class="{ 'is-hidden': !controlsShown }"
      >
        <span class="reader-video-title-text">{{ props.title }}</span>
      </div>

      <!-- 左上角关闭：退出视频返回书架。跟随控制层显隐，全屏时也能用 -->
      <Teleport :to="playerHost" :disabled="!playerHost">
        <button
          class="rv-close-btn"
          :class="{ 'is-hidden': !controlsShown }"
          aria-label="关闭视频返回书架"
          @click.stop="emit('goHome')"
        >
          <svg viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round">
            <path d="M18 6 6 18M6 6l12 12" />
          </svg>
        </button>

        <!-- 右上角更多：从底部控制栏移出，点它唤出画面/速度/开关面板。跟随控制层显隐 -->
        <button
          class="rv-more-top-btn"
          :class="{ 'is-hidden': !controlsShown }"
          aria-label="更多设置"
          @click.stop="toggleMorePanel"
        >
          <svg viewBox="0 0 24 24" width="20" height="20" fill="currentColor"><circle cx="5" cy="12" r="2"/><circle cx="12" cy="12" r="2"/><circle cx="19" cy="12" r="2"/></svg>
        </button>
      </Teleport>

      <div
        class="reader-artplayer-container"
        :class="{ 'rv-narrow': isNarrowPlayer }"
        ref="artContainerRef"
      ></div>

      <!-- 视频转换下载进度：转码期间持续显示；原生全屏时它作为 .art-video-player 的
           兄弟节点被浏览器自动隐藏，退出全屏后只要仍在转码就自动恢复显示。
           「关闭」只是隐藏弹窗、后台继续转码；「取消」真正中止任务。 -->
      <div v-if="downloadConverting" class="rv-download-progress" aria-label="视频转换下载中">
        <div class="rv-download-progress-card rv-glass">
          <div class="rv-download-spinner"></div>
          <div class="rv-download-text">{{ downloadStatusText }}</div>
          <div class="rv-download-bar" :class="{ 'is-determinate': downloadPercent > 0 }">
            <span
              class="rv-download-bar-inner"
              :style="downloadPercent > 0 ? { width: downloadPercent + '%', animation: 'none' } : undefined"
            ></span>
          </div>
          <div v-if="downloadPercent > 0" class="rv-download-percent">{{ downloadPercent }}%</div>
          <div class="rv-download-hint">转换完成后自动保存到本地</div>
          <div class="rv-download-actions">
            <button class="rv-dl-btn rv-dl-cancel" @click.stop="cancelDownload">取消下载</button>
            <button class="rv-dl-btn rv-dl-close" @click.stop="closeDownloadPopup">继续下载</button>
          </div>
        </div>
      </div>

      <!-- 更多面板：Teleport 进 ArtPlayer 的 .art-video-player 内部，
           这样原生全屏时它随全屏元素一起显示（否则作为兄弟节点会被浏览器隐藏） -->
      <Teleport :to="playerHost" :disabled="!playerHost">
        <div v-if="morePanelVisible" class="rv-more-backdrop" @click.stop="closeMorePanel"></div>
        <div v-if="morePanelVisible" class="rv-more-panel rv-glass" :class="{ 'is-hidden': !controlsShown }" @click.stop>
          <!-- 画面：最上面 -->
          <div class="rv-more-group">
            <div class="rv-more-title">画面</div>
            <div class="rv-more-row">
              <button
                v-for="opt in FIT_OPTIONS"
                :key="opt.value"
                :class="{ active: currentFit === opt.value }"
                @click="setFit(opt.value)"
              >{{ opt.label }}</button>
            </div>
          </div>
          <!-- 播放速度：中部 -->
          <div class="rv-more-group">
            <div class="rv-more-title">播放速度</div>
            <div class="rv-more-row">
              <button
                v-for="rate in RATE_OPTIONS"
                :key="rate"
                :class="{ active: currentRate === rate }"
                @click="setRate(rate)"
              >{{ rate }}x</button>
            </div>
          </div>
          <!-- 播放开关 -->
          <div class="rv-more-group rv-more-toggles">
            <button :class="{ active: autoPlayToggle }" @click="toggleAutoPlay">自动连播</button>
            <button :class="{ active: loopToggle }" @click="toggleLoop">循环播放</button>
            <button :class="{ active: flipToggle }" @click="toggleFlip">水平翻转</button>
            <button :class="{ active: autoRotateFullscreen }" @click="toggleAutoRotateFullscreen">旋转全屏</button>
            <button @click="togglePip">画中画</button>
          </div>
        </div>

        <!-- 选集面板：从「更多」里独立出来，由控制栏的选集图标唤出 -->
        <div v-if="catalogPanelVisible" class="rv-catalog-backdrop" @click.stop="closeCatalogPanel"></div>
        <div v-if="catalogPanelVisible" class="rv-catalog-panel rv-glass" :class="{ 'is-hidden': !controlsShown }" @click.stop>
          <div class="rv-more-title">选集</div>
          <div class="rv-catalog-list">
            <button :disabled="!props.hasPrev" @click="onMorePrev">上一集</button>
            <button @click="onMoreCatalog">目录</button>
            <button :disabled="!props.hasNext" @click="onMoreNext">下一集</button>
            <button @click="downloadCurrentVideo">下载</button>
          </div>
        </div>
      </Teleport>
    </div>
  </div>
</template>

<script setup lang="ts">
import { ref, computed, onMounted, onBeforeUnmount, watch, nextTick } from 'vue'
import type Artplayer from 'artplayer'
import type Hls from 'hls.js'
import { buildAuthHeaderValues } from '../../utils/secureAccess'
import { buildVideoFileName } from '../../utils/localBook'
import { isLandscapeViewport, shouldAutoFullscreenOnRotate } from '../../utils/videoOrientation'
import { buildVodHlsConfig } from '../../utils/hlsConfig'
import {
  getDownloadSession,
  rememberDownloadSession,
  forgetDownloadSession,
  isSessionActive,
  shouldResumeSession,
  type DownloadPhase,
  type DownloadSession,
} from '../../utils/videoDownloadSession'

const props = withDefaults(
  defineProps<{
    url: string
    title?: string
    bookTitle?: string
    isNight?: boolean
    hasPrev?: boolean
    hasNext?: boolean
  }>(),
  {
    title: '',
    bookTitle: '',
    isNight: false,
    hasPrev: false,
    hasNext: false,
  },
)

const emit = defineEmits<{
  (e: 'prev'): void
  (e: 'next'): void
  (e: 'catalog'): void
  (e: 'goHome'): void
  (e: 'ended'): void
  (e: 'timeupdate', current: number, duration: number): void
}>()

// iOS（含 iPad 桌面模式）判定：只有它能用系统原生视频全屏 webkitEnterFullscreen，
// 这是隐藏手机状态栏 + 让视频随自身方向自动横竖屏的唯一可行方式。
const isIOS =
  /iPad|iPhone|iPod/.test(navigator.userAgent) ||
  (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1)

// 「旋转即全屏」只在触屏移动端启用。PC 上把窗口拉宽同样满足 width>height，
// 若也当成旋转，就会在正常使用中莫名其妙全屏。
const isTouchMobile =
  isIOS ||
  /Android|Mobile/i.test(navigator.userAgent) ||
  (typeof window.matchMedia === 'function' &&
    window.matchMedia('(pointer: coarse)').matches &&
    navigator.maxTouchPoints > 0)

// 旋转自动全屏偏好：默认开启，关闭后写 localStorage，下次进入沿用。
const AUTO_ROTATE_FS_KEY = 'xread.reader.video.autoRotateFullscreen'
function readAutoRotatePref(): boolean {
  try {
    const raw = localStorage.getItem(AUTO_ROTATE_FS_KEY)
    return raw === null ? true : raw === '1'
  } catch {
    return true
  }
}
const autoRotateFullscreen = ref(readAutoRotatePref())
// 「旋转后自动进入、且由我们进入」的全屏（非系统原生全屏）。
// 只对这种状态负责：竖屏回来自动退出；系统原生全屏由 iOS 自己管，不去干预。
let rotateFullscreenActive = false
let orientationCheckTimer: number | null = null
let lastLandscape = readLandscapeNow()
let rotateFullscreenGuardUntil = 0

function readLandscapeNow(): boolean {
  if (typeof window === 'undefined') return false
  const so = window.screen?.orientation
  return isLandscapeViewport({
    orientationType: so?.type,
    orientationAngle: so?.angle,
    width: window.innerWidth,
    height: window.innerHeight,
  })
}

// artplayer / hls.js 体积较大且仅进入本播放器时才需要，动态加载并缓存，避免进首屏主包。
type ArtplayerCtor = typeof import('artplayer').default
type HlsCtor = typeof import('hls.js').default
let ArtCtor: ArtplayerCtor | null = null
let HlsCtorLocal: HlsCtor | null = null
let playersLoadPromise: Promise<void> | null = null
function loadPlayers(): Promise<void> {
  if (!playersLoadPromise) {
    playersLoadPromise = Promise.all([import('artplayer'), import('hls.js')]).then(([artMod, hlsMod]) => {
      ArtCtor = artMod.default
      HlsCtorLocal = hlsMod.default
      // 双击统一走自定义全屏：关闭 ArtPlayer 内置双击（PC 切全屏 / 移动端播放暂停），
      // 改由我们监听 dblclick 调用 toggleFullscreen（含 iOS 系统原生全屏），两个平台行为一致。
      ArtCtor.MOBILE_DBCLICK_PLAY = false
      ArtCtor.DBCLICK_FULLSCREEN = false
    })
  }
  return playersLoadPromise
}

const artContainerRef = ref<HTMLDivElement | null>(null)
// 更多面板的 Teleport 目标：ArtPlayer 的 .art-video-player 节点。
// 原生全屏后只有这个节点及其子树可见，面板必须挂到它内部才不会消失。
const playerHost = ref<HTMLDivElement | null>(null)
let art: Artplayer | null = null
let hlsInstance: Hls | null = null
let resizeObserver: ResizeObserver | null = null

// 视频真实宽高比（宽 / 高），未加载完成时为 null
const videoRatio = ref<number | null>(null)
// 精确像素尺寸，保证容器与视频比例完全一致，彻底消除黑边
const boxWidth = ref<number | null>(null)
const boxHeight = ref<number | null>(null)

// 控制层是否可见：**直接读 ArtPlayer 播放器节点上的 `.art-control-show` 类**，
// 用 MutationObserver 同步到这个 ref，而不是自己维护一份并行状态。
//
// 原因：以前用「control 事件 + 点画面时手动置 true」两路驱动，一旦两路不同步就会出现
// 「顶部关闭/更多按钮亮着、底部控制栏却是隐藏的」：我们的 ref 说可见，但播放器节点上
// 并没有 art-control-show，底部自然不显示。改为以 DOM 上的类为唯一事实来源后，
// 顶部按钮、章节标题、面板与底部控制栏必然同进同退，结构上就不可能再分叉。
const controlsShown = ref(true)
let controlClassObserver: MutationObserver | null = null

/** 监听播放器节点的 class，控制层显隐变化时同步到 controlsShown。 */
function watchControlClass(host: HTMLElement) {
  controlClassObserver?.disconnect()
  const sync = () => {
    controlsShown.value = host.classList.contains('art-control-show')
  }
  controlClassObserver = new MutationObserver(sync)
  controlClassObserver.observe(host, { attributes: true, attributeFilter: ['class'] })
  sync()
}

function unwatchControlClass() {
  controlClassObserver?.disconnect()
  controlClassObserver = null
}
// m3u8 转码下载：弹窗可见性 + 后台任务状态。
// 弹窗「关闭」只隐藏 downloadConverting，轮询/下载在后台继续（taskId 仍在）。
// 「取消」才真正中止任务。原生全屏时遮罩随兄弟节点被浏览器隐藏，退出后恢复。
const downloadConverting = ref(false)
const downloadPercent = ref(0)
// pending/running/done/failed/cancelled —— 用于文案与是否继续轮询
const downloadPhase = ref<DownloadPhase>('pending')
let downloadTaskId = ''
let downloadPollTimer: number | null = null
/** 当前轮询/任务归属的视频地址：props.url 会随切集变化，任务必须绑定到原地址 */
let downloadTaskUrl = ''
const downloadStatusText = computed(() => {
  switch (downloadPhase.value) {
    case 'done':
      return '转换完成，正在保存…'
    case 'failed':
      return '转换失败'
    case 'cancelled':
      return '已取消下载'
    default:
      return downloadPercent.value > 0 ? '正在转换并下载视频…' : '正在准备转换…'
  }
})

/** 停止轮询（不中止任务；关闭弹窗时用）。 */
function stopDownloadPolling() {
  if (downloadPollTimer !== null) {
    window.clearInterval(downloadPollTimer)
    downloadPollTimer = null
  }
}

/** 清理「组件内的任务镜像」——只停止轮询，不删登记表里的会话（后台任务要继续）。 */
function resetDownloadSession() {
  stopDownloadPolling()
  downloadTaskId = ''
  downloadTaskUrl = ''
  downloadPercent.value = 0
  downloadPhase.value = 'pending'
}

/** 把登记表里的会话同步到组件状态（恢复弹窗/轮询时用）。 */
function applySession(session: DownloadSession) {
  downloadTaskId = session.taskId
  downloadTaskUrl = props.url
  pendingDownloadFileName = session.fileName
  downloadPercent.value = session.percent
  downloadPhase.value = session.phase
}

/** 把组件状态写回登记表，保证组件销毁后仍能找回任务。 */
function syncSession(patch: Partial<DownloadSession> = {}) {
  if (!downloadTaskUrl || !downloadTaskId) return
  rememberDownloadSession(downloadTaskUrl, {
    taskId: downloadTaskId,
    fileName: pendingDownloadFileName,
    phase: downloadPhase.value,
    percent: downloadPercent.value,
    ...patch,
  })
}

// 更多面板 / 选集面板与播放选项（两者互斥，同时最多显示一个）
const morePanelVisible = ref(false)
const catalogPanelVisible = ref(false)
const autoPlayToggle = ref(true) // 是否按目录连续播放（播完自动下一集）
const currentRate = ref(1)
const currentFit = ref<'contain' | 'cover' | 'fill'>('contain')
const loopToggle = ref(false)
const flipToggle = ref(false)
const RATE_OPTIONS = [0.75, 1, 1.25, 1.5, 2]
const FIT_OPTIONS: { value: 'contain' | 'cover' | 'fill'; label: string }[] = [
  { value: 'contain', label: '适应' },
  { value: 'cover', label: '铺满' },
  { value: 'fill', label: '拉伸' },
]

const wrapperStyle = computed(() => {
  if (boxWidth.value && boxHeight.value) {
    return {
      width: `${boxWidth.value}px`,
      height: `${boxHeight.value}px`,
    }
  }
  // 视频元数据加载前，先给一个中性占位，避免闪烁与黑边
  return {
    width: '100%',
    height: '56vh',
  }
})

// 窄播放器（典型：竖屏短剧在 PC 上容器宽度被压到很窄）。
// 此时 ArtPlayer 底部控制栏的左侧「播放+时间+音量」+右侧「选集+全屏」会超出容器宽度，
// 导致右侧按钮溢出被裁。手机上 ArtPlayer 自带 .art-mobile 会压缩控件所以正常，
// PC 上没有该类，需要我们主动加 .rv-narrow 压缩控制栏尺寸，保证右侧按钮完整可见。
const isNarrowPlayer = computed(() => {
  // 阈值 460px：低于此宽度时控制栏控件会明显拥挤
  return !!boxWidth.value && boxWidth.value < 460
})

function destroyHls() {
  if (hlsInstance) {
    try {
      hlsInstance.destroy()
    } catch {}
    hlsInstance = null
  }
}

/**
 * 彻底销毁当前播放器实例。
 *
 * 为什么不能用 art.destroy(false)：那个重载只给节点加一个 .art-destroy 类，
 * 既不摘掉 <video> 也不清容器，旧实例会一直挂在 DOM 上（ArtPlayer 自身没有
 * .art-destroy 样式）。反复进出阅读页后，多个 <video>/MSE 实例并存，iOS WebKit
 * 会耗尽可用的媒体解码通道，表现为「播几次之后所有视频都黑屏」。
 *
 * 顺序很重要：先把 Teleport 目标置空并等一帧，让 Vue 把顶部关闭/更多按钮、
 * 面板从 $player 里摘出去，再 destroy(true) 清容器——否则 Vue 后续 removeChild
 * 会找不到节点而报错。
 */
async function teardownPlayer() {
  const prev = art
  art = null
  unwatchControlClass()
  playerHost.value = null
  await nextTick()
  destroyHls()
  if (prev) {
    try {
      // 若当前处于网页全屏，先退出：setter 会把内联 style 还原并把节点从 fixed 状态解开，
      // 否则销毁瞬间页面会短暂留下一块盖住视口的黑块。
      if (prev.fullscreenWeb) prev.fullscreenWeb = false
      // reset() 摘掉 src 并 load()，让内核立即释放解码器；destroy(true) 再清空容器
      prev.destroy(true)
    } catch {}
  }
  rotateFullscreenActive = false
  if (artContainerRef.value) artContainerRef.value.innerHTML = ''
}

/**
 * 依据视频真实分辨率与可用视口，计算与视频比例完全一致的精确像素尺寸。
 * 容器比例 === 视频比例，因此不会出现任何左右 / 上下黑边。
 */
function fitToVideo() {
  if (!art || !art.video) return
  // 网页全屏下播放器 fixed 铺满视口，容器的 clientWidth 已不代表可用宽度；
  // 此时不要改内外层像素尺寸，退出全屏后由 resize 重新计算。
  if (art.fullscreenWeb) return
  const vw = art.video.videoWidth || 0
  const vh = art.video.videoHeight || 0
  if (!vw || !vh) return

  const ratio = vw / vh
  videoRatio.value = ratio

  // 可用宽度直接取播放器容器；以前取 parentElement.parentElement（stage），
  // 组件刚挂载、父级 flex 尚未布局时宽度可能是 0，会把容器算成 1px×N，
  // 整个播放器塌成一条线（看起来就是全黑）。
  const holder = artContainerRef.value
  const availW = holder && holder.clientWidth > 0 ? holder.clientWidth : window.innerWidth
  // 布局未完成的兜底：保留占位尺寸，等 ResizeObserver/下一帧再算，绝不写死 1px
  if (!availW || availW < 80) return
  const isMobile = window.innerWidth <= 768
  const availH = window.innerHeight * (isMobile ? 0.62 : 0.74)

  let w = availW
  let h = w / ratio
  if (h > availH) {
    h = availH
    w = h * ratio
  }

  boxWidth.value = Math.max(120, Math.floor(w))
  boxHeight.value = Math.max(68, Math.floor(h))
}

function onWindowResize() {
  fitToVideo()
  // 部分 WebView 不派发 orientationchange / screen.orientation.change，
  // resize 是最后一道兜底，用去抖 + 方向比较保证不会重复触发。
  scheduleOrientationCheck()
}

async function downloadCurrentVideo() {
  if (!props.url) return
  const isM3u8 = /\.m3u8(?:\?|$)/i.test(props.url)
  // 文件名：书名 + 章节标题（章节常是「1」这种序号，单用它会得到 1.mp4）。
  // 扩展名：m3u8 统一转 mp4；直链沿用 URL 后缀。
  const ext = isM3u8 ? 'mp4' : (props.url.match(/\.([a-z0-9]{2,5})(?:\?|#|$)/i)?.[1] || 'mp4').toLowerCase()
  const fileName = buildVideoFileName(props.bookTitle || '', props.title || '', ext)
  // 传给后端的 filename 不含扩展名（后端统一补 .mp4）
  const fileNameBase = fileName.replace(/\.[^.]+$/, '')

  closeAllPanels()

  // m3u8 无法直接下载成可播放文件：交给后端用 ffmpeg 合并转成 mp4。
  // 采用任务制：启动后轮询真实进度，转完自动下载；转码期间不暂停播放。
  if (isM3u8) {
    // 先看登记表：这个视频是否已有任务（可能在后台跑、也可能已转完只是没保存成功）。
    // 关键点：不能只看「轮询是否还在」——组件重建（切集/全屏退出）会重建轮询，
    // 但后端任务还在；以前就是因为丢了 taskId 而重新起了一次转码。
    const session = getDownloadSession(props.url)
    if (session && shouldResumeSession(session)) {
      applySession(session)
      downloadConverting.value = true
      if (session.phase === 'done') {
        // 已转完：直接保存结果，绝不重新转码
        await saveConvertedVideo(session.taskId, session.fileName)
        return
      }
      // 仍在进行：立即拉一次进度并恢复轮询（弹窗弹出即显示真实进度）
      await pollDownloadProgress()
      startPolling()
      return
    }
    if (session) forgetDownloadSession(props.url)
    await startM3u8Download(fileNameBase, fileName)
    return
  }

  // 普通直链：保持原有 <a download> 行为
  const a = document.createElement('a')
  a.href = props.url
  a.download = fileName
  a.target = '_blank'
  a.rel = 'noopener'
  document.body.appendChild(a)
  a.click()
  document.body.removeChild(a)
  if (art) art.notice.show = '已开始下载本集视频'
}

/** 拼装当前用户的认证头（与书源代理一致）。 */
function authHeaders(json = false): Record<string, string> {
  const { accessToken, secureKey } = buildAuthHeaderValues(localStorage)
  const headers: Record<string, string> = {}
  if (json) headers['Content-Type'] = 'application/json'
  if (accessToken) headers.Authorization = accessToken
  if (secureKey) headers['X-Secure-Key'] = secureKey
  return headers
}

/** 启动 m3u8 后台转换任务，随后轮询进度。 */
async function startM3u8Download(fileNameBase: string, fileName: string) {
  // 若上一个任务还在跑，先停掉旧轮询（不重复启动 ffmpeg 由后端并发闸门兜底）
  stopDownloadPolling()
  downloadPercent.value = 0
  downloadPhase.value = 'pending'
  downloadConverting.value = true
  pendingDownloadFileName = fileName
  downloadTaskUrl = props.url

  try {
    const response = await fetch('/reader3/convertVideoToMp4', {
      method: 'POST',
      headers: authHeaders(true),
      body: JSON.stringify({ url: props.url, filename: fileNameBase }),
    })
    const data = await response.json().catch(() => null)
    if (!response.ok || !data?.isSuccess) {
      const msg = data?.errorMsg || `HTTP ${response.status}`
      throw new Error(msg)
    }
    const taskId = data?.data?.task_id
    if (!taskId) throw new Error('未获取到有效的下载任务')
    downloadTaskId = taskId
    downloadPhase.value = 'running'
    // 登记到模块级会话表：组件被销毁（切集/重建播放器）后仍能找回任务
    syncSession({ phase: 'running', percent: 0, saved: false })
    // 立即拉取一次，随后定时轮询
    await pollDownloadProgress()
    startPolling()
  } catch (error) {
    const msg = error instanceof Error ? error.message : '未知错误'
    downloadPhase.value = 'failed'
    syncSession({ phase: 'failed' })
    if (art) art.notice.show = msg.startsWith('转换失败') ? msg : `转换失败：${msg}`
    // 失败弹窗短暂展示后自动隐藏
    window.setTimeout(() => {
      if (downloadPhase.value === 'failed') downloadConverting.value = false
    }, 2500)
  }
}

/** 结果文件的最终名（含扩展名），启动任务时保存。 */
let pendingDownloadFileName = 'video.mp4'

/** 启动/重启进度轮询（幂等，重复调用不会叠加定时器）。 */
function startPolling() {
  if (!downloadTaskId) return
  if (downloadPollTimer !== null) return
  // 本地回环请求开销极小：500ms 轮询把「转换完成 → 自动开始保存」的感知延迟
  // 从最多 1s 压到最多 0.5s。
  downloadPollTimer = window.setInterval(() => {
    void pollDownloadProgress()
  }, 500)
}

/** 轮询一次任务进度；done 时保存结果，failed/cancelled 时提示并停止。 */
async function pollDownloadProgress() {
  const taskId = downloadTaskId
  if (!taskId) return
  try {
    const response = await fetch(
      `/reader3/convertVideoProgress?task_id=${encodeURIComponent(taskId)}`,
      { headers: authHeaders() },
    )
    const wrapper = await response.json().catch(() => null)
    if (!response.ok || !wrapper?.isSuccess) {
      // 任务过期/丢失（例如后端重启）：丢弃会话，避免无限轮询一个不存在的任务。
      // 用户下次点下载会重新建任务，而不是卡在「永远 0%」。
      stopDownloadPolling()
      forgetDownloadSession(downloadTaskUrl)
      downloadPhase.value = 'failed'
      if (downloadConverting.value && art) art.notice.show = '下载任务已失效，请重新下载'
      window.setTimeout(() => {
        if (downloadPhase.value === 'failed') downloadConverting.value = false
      }, 2500)
      return
    }
    const p = wrapper.data || {}
    const status = (p.status || 'pending') as DownloadPhase
    if (typeof p.percent === 'number') {
      downloadPercent.value = Math.max(0, Math.min(100, p.percent))
    }
    downloadPhase.value = status
    syncSession({ phase: status, percent: downloadPercent.value })

    if (status === 'done') {
      stopDownloadPolling()
      await saveConvertedVideo(taskId, pendingDownloadFileName)
      return
    }
    if (status === 'failed') {
      stopDownloadPolling()
      const err = typeof p.error === 'string' && p.error ? p.error : '转换失败'
      if (art) art.notice.show = err.startsWith('转换失败') ? err : `转换失败：${err}`
      window.setTimeout(() => {
        if (downloadPhase.value === 'failed') downloadConverting.value = false
      }, 2500)
      return
    }
    if (status === 'cancelled') {
      stopDownloadPolling()
      downloadConverting.value = false
      return
    }
  } catch {
    // 单次轮询失败不打断，网络抖动可自恢复；连续失败由整体超时兜底
  }
}

/** 结果下载地址：带任务 id 与查询参数形式的凭证，供浏览器直接导航下载。 */
function buildResultUrl(taskId: string): string {
  const { accessToken, secureKey } = buildAuthHeaderValues(localStorage)
  const params = new URLSearchParams({ task_id: taskId })
  if (accessToken) params.set('accessToken', accessToken)
  if (secureKey) params.set('secureKey', secureKey)
  return `/reader3/convertVideoResult?${params.toString()}`
}

/**
 * 保存转好的 mp4。
 *
 * 以前是 fetch 整个文件成 Blob 再 a[download]：几百 MB 的视频要整份读进 JS 堆，
 * 手机上极易内存吃紧、下载被浏览器拦掉（而且拦掉时用户完全无感，于是又点一次
 * 「下载」→ 重新转码，看起来就像「从头开始」）。
 * 现在改成让浏览器直接导航到结果地址：由浏览器流式落盘，边下边写，
 * 内存占用恒定，也天然支持后端返回的 Range 断点续传。
 */
async function saveConvertedVideo(taskId: string, fileName: string) {
  try {
    const a = document.createElement('a')
    a.href = buildResultUrl(taskId)
    a.download = fileName || pendingDownloadFileName
    a.rel = 'noopener'
    document.body.appendChild(a)
    a.click()
    document.body.removeChild(a)
    if (art) art.notice.show = '已开始下载视频'
    const session = getDownloadSession(downloadTaskUrl)
    if (session) rememberDownloadSession(downloadTaskUrl, { taskId, saved: true })
  } catch (error) {
    const msg = error instanceof Error ? error.message : '未知错误'
    if (art) art.notice.show = `保存失败：${msg}`
  } finally {
    // 只收起弹窗并停止轮询；**保留登记表里的 done 会话**，
    // 这样用户过一会儿再点「下载」可以直接再存一次，不会重头转码。
    stopDownloadPolling()
    downloadConverting.value = false
    downloadTaskId = ''
  }
}

/** 「关闭」：隐藏弹窗，后台转换与轮询继续，转完自动下载；可继续播放视频。 */
function closeDownloadPopup() {
  downloadConverting.value = false
}

/** 「取消」：真正中止后端任务、停止轮询、隐藏弹窗。 */
async function cancelDownload() {
  const taskId = downloadTaskId
  const taskUrl = downloadTaskUrl
  stopDownloadPolling()
  if (taskId) {
    try {
      await fetch('/reader3/convertVideoCancel', {
        method: 'POST',
        headers: authHeaders(true),
        body: JSON.stringify({ task_id: taskId }),
      })
    } catch {
      // 取消请求失败也隐藏弹窗；后端有 TTL 兜底清理
    }
  }
  downloadPhase.value = 'cancelled'
  downloadConverting.value = false
  // 用户主动取消：登记表里的会话也要一并丢弃，否则下次点下载会被当成「已有任务」
  if (taskUrl) forgetDownloadSession(taskUrl)
  resetDownloadSession()
  if (art) art.notice.show = '已取消视频下载'
}

/**
 * 旋转到横屏就自动全屏。
 *
 * 以前只有「点全屏按钮 / 双击」才进 iOS 原生全屏，用户得先旋转、再点一下全屏，
 * 多一步且很容易点不到（控制层已经淡出）。这里补上旋转直通：
 * - iOS：优先 webkitEnterFullscreen（系统播放器，能隐藏状态栏、跟随系统方向）；
 * - 若被拒绝（旋转事件不算用户手势，部分 Safari/WebView 会静默失败）：
 *   退回 ArtPlayer 的网页全屏（.art-fullscreen-web 是纯 CSS 的 fixed inset:0，
 *   不需要手势；此时设备已横屏，铺满视口在观感上就是全屏）。
 *
 * 只对「正在看」的视频生效（播放中，或已有进度），刚进章节就旋转不会被打断。
 */
function scheduleOrientationCheck() {
  if (!isTouchMobile) return
  // iOS 的 innerWidth/innerHeight 在 orientationchange 之后还会滞后，
  // 立刻读会拿到旧值，必须等布局稳定再判定。
  if (orientationCheckTimer !== null) window.clearTimeout(orientationCheckTimer)
  orientationCheckTimer = window.setTimeout(() => {
    orientationCheckTimer = null
    onOrientationSettled()
  }, 160)
}

function onOrientationSettled() {
  const landscape = readLandscapeNow()
  if (landscape === lastLandscape) return
  lastLandscape = landscape

  if (!landscape) {
    // 转回竖屏：只退出「我们自己进入的」网页全屏。系统原生全屏由 iOS 管，
    // 主动调用 webkitExitFullscreen 会和用户的手势/系统转场打架。
    if (rotateFullscreenActive) exitRotateFullscreen()
    return
  }
  if (performance.now() < rotateFullscreenGuardUntil) return

  const video = art?.video
  if (!video) return
  const ok = shouldAutoFullscreenOnRotate({
    enabled: autoRotateFullscreen.value,
    landscape: true,
    isTouchMobile,
    alreadyFullscreen:
      !!art?.fullscreenWeb ||
      !!art?.fullscreen ||
      !!(video as HTMLVideoElement & { webkitDisplayingFullscreen?: boolean })
        .webkitDisplayingFullscreen,
    playing: !video.paused,
    currentTime: video.currentTime || 0,
  })
  if (ok) enterAutoFullscreen()
}

type IOSVideo = HTMLVideoElement & {
  webkitEnterFullscreen?: () => void
  webkitDisplayingFullscreen?: boolean
}

function enterAutoFullscreen() {
  const player = art
  const video = player?.video as IOSVideo | null
  if (!player || !video) return
  if (video.webkitDisplayingFullscreen || player.fullscreenWeb || document.fullscreenElement) return

  if (isIOS && typeof video.webkitEnterFullscreen === 'function') {
    try {
      video.webkitEnterFullscreen()
    } catch {
      enterRotateWebFullscreen()
      return
    }
    // 旋转事件不算用户手势，部分 Safari / WebView 会静默拒绝 webkitEnterFullscreen。
    // 两条证据判断是否真的进了原生全屏：webkitbeginfullscreen 事件（可靠），
    // 以及 webkitDisplayingFullscreen 属性（个别 WKWebView 不实现）。都没有就退回网页全屏。
    let enteredNative = false
    const onBeginFullscreen = () => {
      enteredNative = true
    }
    video.addEventListener('webkitbeginfullscreen', onBeginFullscreen, { once: true })
    window.setTimeout(() => {
      video.removeEventListener('webkitbeginfullscreen', onBeginFullscreen)
      if (enteredNative || video.webkitDisplayingFullscreen) return
      if (!readLandscapeNow()) return
      enterRotateWebFullscreen()
    }, 800)
    return
  }
  enterRotateWebFullscreen()
}

/** ArtPlayer 网页全屏：给播放器加 .art-fullscreen-web（position:fixed; inset:0），不依赖手势 */
function enterRotateWebFullscreen() {
  if (!art || art.fullscreenWeb) return
  rotateFullscreenActive = true
  art.fullscreenWeb = true
}

function exitRotateFullscreen() {
  rotateFullscreenActive = false
  // 退出后 800ms 内不再自动进入，避免「退出全屏 → 视口抖动 → 又被全屏」来回跳
  rotateFullscreenGuardUntil = performance.now() + 800
  if (art?.fullscreenWeb) art.fullscreenWeb = false
  fitToVideo()
}

function toggleAutoRotateFullscreen() {
  autoRotateFullscreen.value = !autoRotateFullscreen.value
  try {
    localStorage.setItem(AUTO_ROTATE_FS_KEY, autoRotateFullscreen.value ? '1' : '0')
  } catch {
    // 隐私模式下 localStorage 可能不可写，仅本次会话生效
  }
  if (!autoRotateFullscreen.value && rotateFullscreenActive) exitRotateFullscreen()
}

/**
 * 全屏切换：
 * - iOS：改用系统原生视频全屏（video.webkitEnterFullscreen）。这样状态栏会自动隐藏，
 *   且视频会按自身方向自动横竖屏，彻底解决"状态栏还在 / 不支持自旋"的问题。
 *   代价是全屏期间由系统接管画面，Artplayer 自定义控制栏不可用，退出后自动恢复。
 * - 其他平台：沿用 Artplayer 内置全屏（PC 浏览器 / 安卓 Chrome 全屏本就能隐藏状态栏）。
 */
function toggleFullscreen() {
  if (!art) return
  // 旋转自动进入的网页全屏：点全屏按钮视为「退出」
  if (art.fullscreenWeb) {
    exitRotateFullscreen()
    return
  }
  const video = art.video as (HTMLVideoElement & {
    webkitEnterFullscreen?: () => void
    webkitExitFullscreen?: () => void
    webkitDisplayingFullscreen?: boolean
  }) | null
  if (isIOS && video && typeof video.webkitEnterFullscreen === 'function') {
    try {
      if (video.webkitDisplayingFullscreen) {
        video.webkitExitFullscreen?.()
        // 退出后短时间内不再被旋转逻辑自动拉回全屏
        rotateFullscreenGuardUntil = performance.now() + 800
      } else {
        video.webkitEnterFullscreen()
      }
    } catch {
      // 某些 iOS WebView 不支持，退回 Artplayer 全屏
      art.fullscreen = !art.fullscreen
    }
  } else {
    art.fullscreen = !art.fullscreen
  }
}

// ── 面板开关（更多 / 选集互斥）──
function closeMorePanel() {
  morePanelVisible.value = false
}
function closeCatalogPanel() {
  catalogPanelVisible.value = false
}
function closeAllPanels() {
  morePanelVisible.value = false
  catalogPanelVisible.value = false
}

/**
 * 点击视频以外的页面区域：收起打开着的面板即可。
 *
 * 这里**不再**自己造一套「强制隐藏」状态去压控制栏。以前的做法是给播放器加
 * `rv-force-hide` 类、同时把组件里的 controlsVisible 置 false，于是出现了两套状态：
 * 只要两者稍微错开，就会出现「顶部按钮还亮着、底部控制栏已经没了」。
 * 现在控制层显隐完全交给 ArtPlayer（它自带 3 秒自动隐藏），我们只跟随它的状态，
 * 面板这类我们自己的浮层单独关闭即可。
 */
function onDocumentPointerDown(event: PointerEvent) {
  const container = artContainerRef.value
  const target = event.target as Node | null
  if (!container || !target) return
  if (!container.contains(target)) closeAllPanels()
}

function toggleMorePanel() {
  const show = !morePanelVisible.value
  morePanelVisible.value = show
  if (show) catalogPanelVisible.value = false // 互斥
}
function toggleCatalogPanel() {
  const show = !catalogPanelVisible.value
  catalogPanelVisible.value = show
  if (show) morePanelVisible.value = false // 互斥
}
function onMorePrev() {
  closeCatalogPanel()
  if (props.hasPrev) emit('prev')
}
function onMoreNext() {
  closeCatalogPanel()
  if (props.hasNext) emit('next')
}
function onMoreCatalog() {
  closeCatalogPanel()
  emit('catalog')
}
function setRate(rate: number) {
  currentRate.value = rate
  if (art) art.playbackRate = rate as Artplayer['playbackRate']
}
function setFit(mode: 'contain' | 'cover' | 'fill') {
  currentFit.value = mode
  // Artplayer 无 object-fit 选项，直接作用于 video 元素
  if (art?.video) art.video.style.objectFit = mode
  fitToVideo()
}
function toggleAutoPlay() {
  autoPlayToggle.value = !autoPlayToggle.value
}
function toggleLoop() {
  loopToggle.value = !loopToggle.value
  if (art?.video) art.video.loop = loopToggle.value
}
function toggleFlip() {
  flipToggle.value = !flipToggle.value
  if (art) art.flip = flipToggle.value ? 'rotateY' : 'normal'
}
function togglePip() {
  if (art) art.pip = !art.pip
  closeMorePanel()
}

let initToken = 0
// 播放中自动收起控制层的定时器：ArtPlayer 不会自己隐藏控制层，
// 手机上会一直盖在画面上（顶部标题/关闭/更多 + 底部控制栏），既挡画面也挡中央播放键。
// 播放开始后 3 秒收起；点画面唤出后重新计时；暂停时立即恢复并停止计时。
let autoHideControlsTimer: number | null = null
function clearAutoHideTimer() {
  if (autoHideControlsTimer !== null) {
    window.clearTimeout(autoHideControlsTimer)
    autoHideControlsTimer = null
  }
}
function scheduleAutoHideControls() {
  clearAutoHideTimer()
  autoHideControlsTimer = window.setTimeout(() => {
    autoHideControlsTimer = null
    if (art?.video && !art.video.paused) art.controls.show = false
  }, 3000)
}
async function initPlayer() {
  if (!artContainerRef.value || !props.url) return
  const token = ++initToken

  // 动态加载播放器库（首次进入本组件时才下载），加载期间若切集/卸载则放弃本次初始化。
  try {
    await loadPlayers()
  } catch {
    return
  }
  if (token !== initToken || !artContainerRef.value) return

  // 彻底销毁上一个实例（含旧 <video> 与容器内 DOM），避免反复进出后
  // 多个播放器/解码器并存导致的黑屏。
  await teardownPlayer()
  if (token !== initToken || !artContainerRef.value) return
  // 切集/重建播放器：停止组件内的轮询与弹窗；**不取消后端任务、不清登记表**，
  // 这样新一集初始化完还能把上一集遗留的任务找回来继续轮询（见 adoptBackgroundTask）。
  resetDownloadSession()
  downloadConverting.value = false
  videoRatio.value = null
  boxWidth.value = null
  boxHeight.value = null
  morePanelVisible.value = false
  catalogPanelVisible.value = false
  controlsShown.value = true
  playerHost.value = null

  const isM3u8 = /\.m3u8(?:\?|$)/i.test(props.url)

  art = new ArtCtor!({
    container: artContainerRef.value,
    url: props.url,
    volume: 0.8,
    isLive: false,
    muted: false,
    autoplay: true,
    pip: false,
    autoSize: false,
    autoMini: false,
    screenshot: false,
    // 右侧功能全部收进「更多」面板，仅保留自定义全屏按钮
    setting: false,
    loop: false,
    flip: false,
    playbackRate: false,
    aspectRatio: false,
    fullscreen: false,
    fullscreenWeb: false,
    miniProgressBar: true,
    mutex: true,
    backdrop: true,
    playsInline: true,
    gesture: true,
    // 保留长按快进/快退手势（纯手势、不占控制栏按钮、不影响界面）；
    // 自动连播内置按钮关闭，连播由我们按目录控制
    fastForward: true,
    autoPlayback: false,
    autoOrientation: false,
    theme: '#3b82f6',
    lang: 'zh-cn',
    // 左侧自定义键全部去掉；更多按钮已移到右上角独立按钮。
    // 底部控制栏右侧仅保留：全屏 + 选集（目录图标）。
    controls: [
      {
        name: 'native-fullscreen',
        index: 71,
        position: 'right',
        html: `<button class="art-custom-btn rv-glass-btn" title="全屏">
          <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
            <path d="M8 3H5a2 2 0 0 0-2 2v3M21 8V5a2 2 0 0 0-2-2h-3M3 16v3a2 2 0 0 0 2 2h3M16 21h3a2 2 0 0 0 2-2v-3" />
          </svg>
        </button>`,
        click: () => toggleFullscreen(),
      },
      {
        name: 'catalog',
        index: 70,
        position: 'right',
        html: `<button class="art-custom-btn rv-glass-btn" title="选集">
          <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
            <path d="M8 6h13M8 12h13M8 18h13" />
            <path d="M3 6h.01M3 12h.01M3 18h.01" stroke-width="3" />
          </svg>
        </button>`,
        click: () => toggleCatalogPanel(),
      },
    ],
    customType: {
      m3u8: function (video: HTMLVideoElement, url: string, artInstance: Artplayer) {
        const Hls = HlsCtorLocal!
        if (Hls.isSupported()) {
          destroyHls()
          const hls = new Hls(buildVodHlsConfig())
          hlsInstance = hls
          hls.loadSource(url)
          hls.attachMedia(video)
          hls.on(Hls.Events.ERROR, (_event, data) => {
            if (data.fatal) {
              switch (data.type) {
                case Hls.ErrorTypes.NETWORK_ERROR:
                  hls.startLoad()
                  break
                case Hls.ErrorTypes.MEDIA_ERROR:
                  hls.recoverMediaError()
                  break
                default:
                  artInstance.notice.show = '播放器流媒体加载失败'
                  break
              }
            }
          })
        } else if (video.canPlayType('application/vnd.apple.mpegurl')) {
          video.src = url
        } else {
          artInstance.notice.show = '当前浏览器不支持播放该 m3u8 视频'
        }
      },
    },
  })

  if (isM3u8) {
    art.type = 'm3u8'
  }

  // 把播放器节点设为更多面板的挂载目标，使面板在全屏时也可见
  playerHost.value = art.template.$player
  // 顶部关闭/更多按钮、章节标题统一跟随播放器节点上的 .art-control-show，
  // 与底部控制栏共用同一个事实来源，结构上不可能出现「上显示、下隐藏」。
  watchControlClass(playerHost.value)
  // 若这个视频此前有后台下载任务（切集/重建播放器前启动的），静默接回来继续轮询
  adoptBackgroundTask()

  // 双击画面切换全屏（含 iOS 原生全屏），两个平台行为一致
  art.on('dblclick', () => {
    toggleFullscreen()
  })

  // 全屏状态变化时收起所有面板，避免面板遮挡全屏画面
  art.on('fullscreen', (state: boolean) => {
    if (state) closeAllPanels()
  })

  // 网页全屏（旋转自动全屏的兜底路径）：进入时收起面板并亮出控制层，
  // 让用户马上看得到「全屏/退出」按钮；退出时清掉内部标记。
  art.on('fullscreenWeb', (state: boolean) => {
    if (state) {
      closeAllPanels()
      clearAutoHideTimer()
      if (art) art.controls.show = true
    } else {
      rotateFullscreenActive = false
    }
  })

  // 元数据就绪后按真实分辨率自适应，消除黑边
  art.on('video:loadedmetadata', () => {
    fitToVideo()
  })
  // 首帧可播放：按真实分辨率自适应，消除黑边
  art.on('video:canplay', () => {
    fitToVideo()
  })

  // 控制层被收起时顺手关闭我们自己的浮层（面板）。
  // 显隐本身由 MutationObserver 跟随 DOM 上的 art-control-show，不在这里维护第二份状态。
  art.on('control', (state: boolean) => {
    if (!state) closeAllPanels()
    if (state && art && !art.video.paused) scheduleAutoHideControls()
  })

  // 播放中让控制层自动淡出，避免长期遮挡画面与中央播放键；暂停则重新显示
  art.on('video:play', () => {
    scheduleAutoHideControls()
  })
  art.on('video:pause', () => {
    clearAutoHideTimer()
    if (art) art.controls.show = true
  })
  // 网络/解码失败时不要只留一块黑屏：恢复控制层并给出可读提示
  // （HLS 致命错误另由 customType 的 ERROR 回调处理）
  art.on('video:error', () => {
    clearAutoHideTimer()
    if (art) {
      art.controls.show = true
      art.notice.show = '视频加载失败，请检查网络或切换书源后重试'
    }
  })

  // ArtPlayer 在 play()/pause() 内部先写 notice（"播放"/"暂停"）再 emit 对应事件，
  // 这两条提示会与左上角章节标题重叠。事件回调里立即清空 notice 即可去掉文字，
  // 且不影响下载成功、流加载失败等其它提示（它们不走 play/pause）。
  // 注意：这里不再单独控制任何按钮/标题的显隐，一律交给上面的 control 事件，保证同步。
  art.on('play', () => {
    if (art) art.notice.show = ''
  })
  art.on('pause', () => {
    if (art) art.notice.show = ''
  })

  art.on('video:timeupdate', () => {
    if (art && art.video) {
      emit('timeupdate', art.video.currentTime || 0, art.video.duration || 0)
    }
  })

  // 播完按目录自动进入下一集（受「自动连播」开关控制）
  art.on('video:ended', () => {
    if (autoPlayToggle.value) emit('ended')
  })

  nextTick(() => {
    fitToVideo()
  })
}

/**
 * 接管当前视频遗留的后台下载任务（静默，不弹窗）：
 * 之前点过「继续下载」或切了集、组件被重建，后端 ffmpeg 其实还在跑，
 * 轮询却断了。这里按地址从登记表取回 taskId，重新开始轮询，
 * 转完后照旧自动保存——不会因为组件重建而让任务「消失」。
 */
function adoptBackgroundTask() {
  const session = getDownloadSession(props.url)
  if (!session) return
  if (!isSessionActive(session)) {
    // 已完成/失败/取消的历史会话不接管；done 的保留在登记表里供再次保存
    return
  }
  downloadTaskId = session.taskId
  downloadTaskUrl = props.url
  pendingDownloadFileName = session.fileName
  downloadPercent.value = session.percent
  downloadPhase.value = session.phase
  startPolling()
}

watch(
  () => props.url,
  (newUrl) => {
    if (!newUrl) return
    nextTick(() => {
      initPlayer()
    })
  },
)

onMounted(() => {
  initPlayer()
  window.addEventListener('resize', onWindowResize)
  if (isTouchMobile) {
    window.addEventListener('orientationchange', scheduleOrientationCheck)
    if (typeof screen !== 'undefined') {
      screen.orientation?.addEventListener?.('change', scheduleOrientationCheck)
    }
  }
  // 点击视频外页面区域时收起面板
  document.addEventListener('pointerdown', onDocumentPointerDown)
  const holder = artContainerRef.value?.parentElement?.parentElement
  if (holder && typeof ResizeObserver !== 'undefined') {
    resizeObserver = new ResizeObserver(() => {
      fitToVideo()
    })
    resizeObserver.observe(holder)
  }
})

onBeforeUnmount(() => {
  initToken++ // 使未完成的异步初始化失效，避免卸载后仍创建播放器
  clearAutoHideTimer()
  if (orientationCheckTimer !== null) {
    window.clearTimeout(orientationCheckTimer)
    orientationCheckTimer = null
  }
  window.removeEventListener('orientationchange', scheduleOrientationCheck)
  if (typeof screen !== 'undefined') {
    screen.orientation?.removeEventListener?.('change', scheduleOrientationCheck)
  }
  rotateFullscreenActive = false
  // 组件销毁：只停轮询，保留了登记表里的任务——下次重建组件时 reclaim 回来，
  // 后端任务也会按 TTL 自行完成/清理。
  stopDownloadPolling()
  window.removeEventListener('resize', onWindowResize)
  document.removeEventListener('pointerdown', onDocumentPointerDown)
  if (resizeObserver) {
    resizeObserver.disconnect()
    resizeObserver = null
  }
  // 彻底销毁（清 <video>、清容器），避免多次进出后残留实例占满 iOS 的媒体解码通道
  void teardownPlayer()
})
</script>

<style scoped>
/* 视频沉浸舞台：整块纯黑背景，杜绝视频比例不符时露出页面米色底（图1/图2的浅色边） */
.reader-artplayer-stage {
  position: relative;
  width: 100%;
  display: flex;
  flex-direction: column;
  align-items: center;
  background: #000;
}

/* 顶部视频标题：仅悬浮在视频播放器画面内部正上方，绝不外溢撑满全屏 */
.reader-video-title {
  position: absolute;
  top: 0;
  left: 0;
  right: 0;
  z-index: 20;
  padding: 10px 48px 20px;
  display: flex;
  align-items: center;
  pointer-events: none;
  background: linear-gradient(180deg, rgba(0, 0, 0, 0.45) 0%, rgba(0, 0, 0, 0) 100%);
  transition: opacity 0.35s ease;
}

.reader-video-title.is-hidden {
  opacity: 0;
}

.reader-video-title-text {
  color: #fff;
  font-size: 14px;
  font-weight: 600;
  line-height: 1.4;
  letter-spacing: 0.2px;
  text-shadow: 0 1px 4px rgba(0, 0, 0, 0.8);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

/* 左上角关闭 / 右上角更多：无底色透明按钮，与播放画面融为一体；
   左右各内缩，与底部控制栏的播放/全屏按钮对齐，不过于贴边；跟随控制层淡出 */
.rv-close-btn,
.rv-more-top-btn {
  position: absolute;
  top: 6px;
  z-index: 95;
  width: 36px;
  height: 36px;
  display: flex;
  align-items: center;
  justify-content: center;
  color: #fff;
  cursor: pointer;
  background: transparent;
  border: none;
  filter: drop-shadow(0 1px 3px rgba(0, 0, 0, 0.9));
  -webkit-tap-highlight-color: transparent;
  transition: opacity 0.3s ease;
}
.rv-close-btn { left: 12px; }
.rv-more-top-btn { right: 12px; }
.rv-close-btn.is-hidden,
.rv-more-top-btn.is-hidden { opacity: 0; pointer-events: none; }
.rv-close-btn:active,
.rv-more-top-btn:active { opacity: 0.7; }

/* 转换下载进度遮罩：盖在播放器之上、面板之下。
   作为 .art-video-player 的兄弟节点，原生全屏时被浏览器自动隐藏，退出后恢复。 */
.rv-download-progress {
  position: absolute;
  inset: 0;
  z-index: 60;
  display: flex;
  align-items: center;
  justify-content: center;
  background: rgba(0, 0, 0, 0.34);
  pointer-events: none; /* 不拦截手势，转码中仍可点画面唤出控制层 */
}
.rv-download-progress-card {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 12px;
  padding: 20px 26px;
  border-radius: 16px;
  min-width: 220px;
}
.rv-download-spinner {
  width: 34px;
  height: 34px;
  border-radius: 50%;
  border: 3px solid rgba(255, 255, 255, 0.18);
  border-top-color: var(--color-primary, #f43f5e);
  animation: rv-spin 0.8s linear infinite;
}
.rv-download-text {
  font-size: 13px;
  color: rgba(255, 255, 255, 0.92);
  letter-spacing: 0.5px;
}
/* 不确定进度条：左右往复动效，表达"进行中"而非虚假百分比 */
.rv-download-bar {
  width: 180px;
  height: 4px;
  border-radius: 4px;
  background: rgba(255, 255, 255, 0.16);
  overflow: hidden;
}
.rv-download-bar-inner {
  display: block;
  width: 40%;
  height: 100%;
  border-radius: 4px;
  background: var(--color-primary, #f43f5e);
  animation: rv-progress-slide 1.2s ease-in-out infinite;
}
/* 有真实进度时：确定性宽度、平滑过渡（animation 由内联 style 置 none） */
.rv-download-bar-inner {
  transition: width 0.4s ease;
}
.rv-download-percent {
  font-size: 12px;
  font-weight: 700;
  color: var(--color-primary-light, var(--color-primary, #f43f5e));
  min-height: 14px;
}
.rv-download-hint {
  font-size: 11px;
  color: rgba(255, 255, 255, 0.6);
}
/* 操作按钮区：遮罩整体 pointer-events:none 不拦截视频手势，唯独按钮要可点 */
.rv-download-actions {
  display: flex;
  gap: 10px;
  margin-top: 2px;
  pointer-events: auto;
}
.rv-dl-btn {
  border: 1px solid rgba(255, 255, 255, 0.28);
  background: rgba(255, 255, 255, 0.12);
  color: #fff;
  font-size: 12px;
  font-weight: 600;
  padding: 6px 14px;
  border-radius: 999px;
  cursor: pointer;
  -webkit-tap-highlight-color: transparent;
}
.rv-dl-btn:active { opacity: 0.7; }
.rv-dl-close {
  background: var(--color-primary, #f43f5e);
  border-color: transparent;
}
@keyframes rv-spin {
  to { transform: rotate(360deg); }
}
@keyframes rv-progress-slide {
  0%   { transform: translateX(-100%); }
  100% { transform: translateX(350%); }
}

/* ===== 窄播放器（竖屏短剧在 PC 上）控制栏压缩 =====
   fitToVideo 会把容器宽度设成视频真实宽度，竖屏短剧可窄到 ~300px。
   ArtPlayer 默认左侧「播放+时间(D/MM:SS)+音量」+ 右侧「选集+全屏」在窄容器里会溢出，
   右侧按钮被 .reader-artplayer-wrapper 的 overflow:hidden 裁掉（手机有 .art-mobile
   自动压缩控件所以正常，PC 无此类）。这里在窄容器下压缩各控件尺寸与时间字体，
   并把时间收紧为当前时间，确保右侧选集/全屏按钮完整可见。 */
.reader-artplayer-container.rv-narrow :deep(.art-video-player .art-controls .art-control) {
  min-width: 28px;
  padding: 0 2px;
}
.reader-artplayer-container.rv-narrow :deep(.art-video-player .art-controls .art-time) {
  font-size: 11px;
  transform: scale(0.9);
  transform-origin: left center;
}
.reader-artplayer-container.rv-narrow :deep(.art-video-player .art-controls .art-custom-btn.rv-glass-btn) {
  width: 28px;
  margin: 0 1px;
}
/* 极窄时隐藏音量控件，把空间让给右侧选集/全屏按钮 */
.reader-artplayer-container.rv-narrow :deep(.art-video-player .art-controls .art-control-volume) {
  display: none;
}
/* 右侧按钮组贴住内缘，负 margin 归零，避免溢出裁切 */
.reader-artplayer-container.rv-narrow :deep(.art-video-player .art-controls .art-controls-right) {
  margin-right: 4px !important;
}

/* ===== 错误/提示文字：限制宽度并允许换行，避免长文案右端顶到右上角按钮 =====
   .art-notice 默认 inset:0、width:100%、flex 单行撑开，错误文案较长时会横向延伸到
   右上角「更多」按钮（z-index 95 > notice 80）下方被遮挡。这里让提示块居中、限制
   最大宽度、允许换行抬高行距，长文案改为多行显示，避开右上角按钮区域。 */
.reader-artplayer-container :deep(.art-video-player .art-notice) {
  justify-content: center;
  align-items: flex-start;
  padding-top: 16%;
}
.reader-artplayer-container :deep(.art-video-player .art-notice .art-notice-inner) {
  max-width: min(78%, 520px);
  line-height: 1.5;
  white-space: normal;
  overflow-wrap: break-word;
  word-break: break-word;
  text-align: center;
  padding: 8px 12px;
}

/* ===== 玻璃拟态公共样式：视频面板与按钮统一增强玻璃感（深色玻璃，适配黑色播放底） ===== */
.rv-glass {
  background: rgba(30, 30, 34, 0.52);
  border: 1px solid rgba(255, 255, 255, 0.14);
  box-shadow: 0 10px 34px rgba(0, 0, 0, 0.42), inset 0 1px 1px rgba(255, 255, 255, 0.12);
  backdrop-filter: blur(20px) saturate(180%);
  -webkit-backdrop-filter: blur(20px) saturate(180%);
}

/* 面板 Teleport 进 .art-video-player 内部，层级需高于播放器控制层 */
.rv-more-backdrop,
.rv-catalog-backdrop {
  position: absolute;
  inset: 0;
  z-index: 90;
  background: transparent;
}
.rv-more-panel,
.rv-catalog-panel {
  position: absolute;
  right: 12px;
  z-index: 100;
  width: 232px;
  max-width: calc(100% - 24px);
  overflow-y: auto;
  -webkit-overflow-scrolling: touch;
  padding: 12px;
  border-radius: 14px;
  color: #fff;
  transition: opacity 0.3s ease;
}
/* 更多面板跟随右上角更多按钮，在其正下方展开 */
.rv-more-panel {
  top: 50px;
  max-height: calc(100% - 64px);
}
/* 选集面板跟随底部控制栏的选集按钮，在其上方展开。
   窄列布局：只放一列按钮，宽度刚好容纳文字，不再横向铺开。 */
.rv-catalog-panel {
  bottom: 52px;
  max-height: calc(100% - 64px);
  width: 128px;
}
/* 选集按钮按「上一集→目录→下一集→下载」纵向排列，每个占满整行 */
.rv-catalog-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.rv-catalog-list button {
  width: 100%;
  padding: 8px 6px;
  border: 1px solid rgba(255, 255, 255, 0.16);
  border-radius: 8px;
  background: rgba(255, 255, 255, 0.08);
  backdrop-filter: blur(8px);
  -webkit-backdrop-filter: blur(8px);
  color: #fff;
  font-size: 12px;
  cursor: pointer;
  white-space: nowrap;
  transition: background 0.15s ease, border-color 0.15s ease;
}
.rv-catalog-list button:disabled { opacity: 0.35; cursor: default; }
.rv-catalog-list button:active { opacity: 0.75; }
.rv-more-panel.is-hidden,
.rv-catalog-panel.is-hidden { opacity: 0; pointer-events: none; }
.rv-more-group { margin-bottom: 12px; }
.rv-more-group:last-child { margin-bottom: 0; }
.rv-more-title {
  font-size: 11px;
  color: rgba(255, 255, 255, 0.55);
  margin: 0 2px 6px;
}
.rv-more-row {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.rv-more-row button,
.rv-more-toggles button {
  flex: 1 1 auto;
  min-width: 44px;
  padding: 7px 6px;
  border: 1px solid rgba(255, 255, 255, 0.16);
  border-radius: 8px;
  background: rgba(255, 255, 255, 0.08);
  backdrop-filter: blur(8px);
  -webkit-backdrop-filter: blur(8px);
  color: #fff;
  font-size: 12px;
  cursor: pointer;
  white-space: nowrap;
  transition: background 0.15s ease, border-color 0.15s ease;
}
.rv-more-toggles { display: flex; flex-wrap: wrap; gap: 6px; }
.rv-more-row button.active,
.rv-more-toggles button.active {
  background: var(--color-primary, #f43f5e);
  border-color: transparent;
  font-weight: 600;
}
.rv-more-row button:disabled { opacity: 0.35; cursor: default; }
.rv-more-row button:active,
.rv-more-toggles button:active { opacity: 0.75; }
.rv-more-download { margin-top: 2px; }

.reader-artplayer-wrapper {
  position: relative;
  margin: 0 auto;
  max-width: 100%;
  background: transparent;
  overflow: hidden;
  transition: width 0.2s ease, height 0.2s ease;
}

.reader-artplayer-container {
  width: 100%;
  height: 100%;
  border: none;
  border-radius: 0;
  box-shadow: none;
  background: transparent;
}

.reader-artplayer-container :deep(.art-video-player) {
  border-radius: 0;
  background: #000;
}

.reader-artplayer-container :deep(video) {
  object-fit: contain;
  background: transparent;
}

/* 玻璃感控制栏：底部控制层改为深色半透明渐变。
   这里刻意不再使用 backdrop-filter：
   iOS WebKit 对带 backdrop-filter 的元素会把它的子树一起做一次离屏合成，
   实测表现为控制栏图标、时间文字发虚，且叠在画面上时整块看着「糊」；
   纯渐变底色在亮画面下同样能保证白色进度/时间清晰，且没有合成开销。 */
.reader-artplayer-container :deep(.art-video-player .art-bottom) {
  background: linear-gradient(180deg, rgba(10, 10, 12, 0.45) 0%, rgba(10, 10, 12, 0.72) 100%) !important;
  -webkit-backdrop-filter: none;
  backdrop-filter: none;
}

/* 控制栏自定义按钮（全屏/选集，JS 注入的 .rv-glass-btn）：无底色，与播放画面融为一体 */
.reader-artplayer-container :deep(.art-video-player .art-controls .art-custom-btn.rv-glass-btn) {
  width: 34px;
  height: 34px;
  margin: 0 2px;
  padding: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  color: #fff;
  background: transparent;
  border: none;
  filter: drop-shadow(0 1px 3px rgba(0, 0, 0, 0.9));
  cursor: pointer;
  -webkit-tap-highlight-color: transparent;
  transition: opacity 0.15s ease;
}
.reader-artplayer-container :deep(.art-video-player .art-controls .art-custom-btn.rv-glass-btn:active) {
  opacity: 0.7;
}

/* 修复控制栏最右侧全屏按钮被屏幕边缘裁切：
   Artplayer 在移动端会【运行时动态注入】以下样式到 <head>（晚于本打包样式）：
     .art-video-player.art-mobile .art-controls-right { margin-right: calc(var(--art-padding) / -1) }  // -10px
   它把右侧按钮组右移 10px，抵消了 .art-bottom 的 10px 内边距，使全屏按钮贴到
   播放器容器最右缘；而 .art-bottom 为 overflow:hidden，播放器宽度又贴合视频宽度
   （竖屏下几乎满屏），于是全屏按钮被屏幕边缘裁掉。
   因此这里必须用【更高特异性 + !important】覆盖运行时样式，恢复安全内边距。 */
.reader-artplayer-container :deep(.art-video-player .art-controls .art-controls-right) {
  margin-right: max(2px, env(safe-area-inset-right, 2px)) !important;
}

.reader-artplayer-container :deep(.art-video-player .art-controls .art-controls-left) {
  margin-left: max(2px, env(safe-area-inset-left, 2px)) !important;
}

/* 控制层隐藏时，连 ArtPlayer 的迷你进度条（底部那条细线）一并隐藏；
   不限定全屏——内嵌播放同样适用。点击画面唤出控制层后细线随之恢复，不影响拖动进度。
   ArtPlayer 自身规则是 .art-mini-progress-bar .art-bottom{opacity:1}，这里用更高特异性覆盖。 */
.reader-artplayer-container :deep(.art-video-player.art-mini-progress-bar .art-bottom) {
  opacity: 0 !important;
  pointer-events: none;
}

/* 说明：这里以前还有一套 .rv-force-hide 覆盖（点画面以外时强行压掉底部控制栏）。
   它和组件里另一份 controlsVisible 状态是两套来源，一旦错开就会成为
   「顶部按钮亮着、底部控制栏没了」的根源，现已整体移除：
   控制层显隐只认 ArtPlayer 自己的 .art-control-show。 */

@media (max-width: 768px) {
  .reader-video-title {
    padding: 10px 44px 22px 48px;
  }
  .reader-video-title-text {
    font-size: 14px;
  }
  /* 小屏手机：更多面板更紧凑，保证在视频区内完整显示 */
  .rv-more-panel {
    width: 208px;
    padding: 10px;
  }
  /* 选集面板保持窄列，小屏下也只比桌面略宽一点 */
  .rv-catalog-panel {
    width: 120px;
    padding: 10px;
    bottom: 48px;
  }
  .rv-more-group { margin-bottom: 9px; }
  .rv-more-row button,
  .rv-more-toggles button {
    padding: 6px 4px;
    font-size: 11px;
  }
}
</style>
