/**
 * 视频转码下载任务的会话登记表（纯前端状态，便于单元测试）。
 *
 * 背景：m3u8 下载采用「后端任务制」——后端 ffmpeg 转码，前端持 taskId 轮询进度，
 * 转完再取结果保存。这里把 taskId 按「视频地址」登记在模块级 Map 里，而不是只存在
 * 组件内部，原因是组件的生命周期并不可靠：
 * - 全屏观看后退出、切换集数、上一集/下一集、重建播放器都会销毁并重建组件；
 * - 组件一销毁，组件内的 taskId 就丢了，可后端任务还在跑。
 * 一旦任务丢失，用户再点「下载」就会新建任务、从 0 重新转码——这正是「明明在下，
 * 再点又从头开始」的根因。
 *
 * 登记表在模块作用域，随 SPA 页面存活；页面刷新才会清空（后端任务仍有 TTL 兜底）。
 */

export type DownloadPhase = 'pending' | 'running' | 'done' | 'failed' | 'cancelled'

export interface DownloadSession {
  /** 后端任务 id */
  taskId: string
  /** 结果文件名（含扩展名） */
  fileName: string
  /** 任务阶段 */
  phase: DownloadPhase
  /** 0-100，仅展示用 */
  percent: number
  /** 是否已经发起过浏览器保存（成功后仍保留任务，允许再次保存） */
  saved: boolean
}

const sessions = new Map<string, DownloadSession>()

/** 读取某个视频地址对应的下载会话。 */
export function getDownloadSession(url: string): DownloadSession | undefined {
  return url ? sessions.get(url) : undefined
}

/** 写入/更新会话（按 url 覆盖）。 */
export function rememberDownloadSession(
  url: string,
  patch: Partial<Omit<DownloadSession, 'taskId'>> & { taskId: string },
): DownloadSession {
  const prev = sessions.get(url)
  const next: DownloadSession = {
    taskId: patch.taskId,
    fileName: patch.fileName ?? prev?.fileName ?? 'video.mp4',
    phase: patch.phase ?? prev?.phase ?? 'pending',
    percent: patch.percent ?? prev?.percent ?? 0,
    saved: patch.saved ?? prev?.saved ?? false,
  }
  sessions.set(url, next)
  return next
}

/** 丢弃某个地址的会话（任务过期 / 失败 / 用户取消后重新开始）。 */
export function forgetDownloadSession(url: string): void {
  if (url) sessions.delete(url)
}

/** 清空全部会话（仅测试用）。 */
export function clearDownloadSessions(): void {
  sessions.clear()
}

/** 任务是否仍在后台进行（pending / running）。 */
export function isSessionActive(session: DownloadSession | undefined): boolean {
  return !!session && (session.phase === 'pending' || session.phase === 'running')
}

/**
 * 点击「下载」时应恢复既有会话，而不是新建任务的条件：
 * - 任务仍在进行（继续轮询 / 重新弹进度弹窗）；
 * - 任务已完成但还没保存成功（直接保存结果，绝不重新转码）。
 */
export function shouldResumeSession(session: DownloadSession | undefined): boolean {
  return isSessionActive(session) || session?.phase === 'done'
}

/**
 * 判断是否存在「后台进行中」的下载任务。
 *
 * @param taskId  当前任务 id（空串表示无任务）
 * @param polling 轮询定时器是否仍在运行
 * @param phase   任务阶段
 */
export function isBackgroundTaskActive(
  taskId: string,
  polling: boolean,
  phase: DownloadPhase,
): boolean {
  return !!taskId && polling && (phase === 'pending' || phase === 'running')
}
