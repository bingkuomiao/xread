/**
 * 视频播放器的「旋转自动全屏」判定。
 *
 * 抽成纯函数的原因：真实设备上旋转后 innerWidth/innerHeight、screen.orientation
 * 的更新时机并不一致（iOS 尤其滞后），这段判定没法在单测里模拟 WebView，
 * 但判定规则本身可以穷举，放到这里配单测更可靠。
 */

export interface OrientationSnapshot {
  /** screen.orientation.type，例如 landscape-primary / portrait-primary */
  orientationType?: string
  /** screen.orientation.angle，0 / 90 / 180 / 270 */
  orientationAngle?: number
  /** 视口宽 */
  width: number
  /** 视口高 */
  height: number
}

/**
 * 是否横屏。
 *
 * 以视口宽高为主：用户看到的是横的还是竖的，只取决于窗口比例。
 * 只有宽高相等（极少见）时才退回 orientation.type / angle。
 * 不能反过来优先信 type —— iPad 分屏、桌面模式、部分 WebView 在
 * 非全屏时会把 type 一直报成 portrait，照它判断会导致旋转永远不触发。
 */
export function isLandscapeViewport(snap: OrientationSnapshot): boolean {
  if (snap.width !== snap.height) return snap.width > snap.height
  const type = (snap.orientationType || '').toLowerCase()
  if (type) return type.startsWith('landscape')
  const angle = snap.orientationAngle
  return angle === 90 || angle === 270
}

export interface RotateFullscreenContext {
  /** 用户开关是否打开 */
  enabled: boolean
  /** 旋转后是否横屏 */
  landscape: boolean
  /** 是否触屏移动端（PC 拉窗口不该触发全屏） */
  isTouchMobile: boolean
  /** 是否已处于全屏（原生 / 网页全屏） */
  alreadyFullscreen: boolean
  /** 视频是否正在播放 */
  playing: boolean
  /** 当前播放进度（秒） */
  currentTime: number
}

/**
 * 旋转到横屏时是否该自动进全屏。
 *
 * 只在「真的在看」时触发：正在播放，或已经播过一段（暂停中）。
 * 刚进章节还没起播就旋转，用户多半只是想看看页面，不该被全屏打断。
 */
export function shouldAutoFullscreenOnRotate(ctx: RotateFullscreenContext): boolean {
  if (!ctx.enabled) return false
  if (!ctx.landscape) return false
  if (!ctx.isTouchMobile) return false
  if (ctx.alreadyFullscreen) return false
  return ctx.playing || ctx.currentTime > 0
}
