import { beforeEach, describe, expect, it } from 'vitest'
import {
  clearDownloadSessions,
  forgetDownloadSession,
  getDownloadSession,
  isBackgroundTaskActive,
  isSessionActive,
  rememberDownloadSession,
  shouldResumeSession,
  type DownloadPhase,
} from './videoDownloadSession'

describe('isBackgroundTaskActive', () => {
  // 点了「继续下载」隐藏弹窗后的典型状态：taskId 在、轮询在、running
  it('后台进行中的任务应恢复弹窗', () => {
    expect(isBackgroundTaskActive('task-1', true, 'running')).toBe(true)
    expect(isBackgroundTaskActive('task-1', true, 'pending')).toBe(true)
  })

  it('无任务 id 时不恢复（开启新任务）', () => {
    expect(isBackgroundTaskActive('', true, 'running')).toBe(false)
  })

  it('轮询已停止时不恢复（任务已终结或失败）', () => {
    expect(isBackgroundTaskActive('task-1', false, 'running')).toBe(false)
  })

  it('终结态即使尚残留轮询也不恢复', () => {
    const terminal: DownloadPhase[] = ['done', 'failed', 'cancelled']
    for (const phase of terminal) {
      expect(isBackgroundTaskActive('task-1', true, phase)).toBe(false)
    }
  })
})

describe('下载会话登记表', () => {
  const URL_A = 'https://cdn.example.com/a/index.m3u8'
  const URL_B = 'https://cdn.example.com/b/index.m3u8'

  beforeEach(() => clearDownloadSessions())

  it('按视频地址各自保存任务，互不覆盖', () => {
    rememberDownloadSession(URL_A, { taskId: 'task-a', fileName: 'a.mp4' })
    rememberDownloadSession(URL_B, { taskId: 'task-b', fileName: 'b.mp4' })
    expect(getDownloadSession(URL_A)?.taskId).toBe('task-a')
    expect(getDownloadSession(URL_B)?.taskId).toBe('task-b')
  })

  it('局部更新保留未传入的字段（进度/文件名的增量更新）', () => {
    rememberDownloadSession(URL_A, { taskId: 'task-a', fileName: 'a.mp4', phase: 'running' })
    const next = rememberDownloadSession(URL_A, { taskId: 'task-a', percent: 42 })
    expect(next.percent).toBe(42)
    expect(next.fileName).toBe('a.mp4')
    expect(next.phase).toBe('running')
  })

  it('切集/组件重建后仍能取回进行中的任务（不会重新转码）', () => {
    rememberDownloadSession(URL_A, { taskId: 'task-a', phase: 'running', percent: 30 })
    const restored = getDownloadSession(URL_A)
    expect(isSessionActive(restored)).toBe(true)
    expect(shouldResumeSession(restored)).toBe(true)
  })

  it('已完成但没保存成功的任务也应恢复（直接保存结果，不重新转码）', () => {
    rememberDownloadSession(URL_A, { taskId: 'task-a', phase: 'done', saved: false })
    const restored = getDownloadSession(URL_A)
    expect(isSessionActive(restored)).toBe(false)
    expect(shouldResumeSession(restored)).toBe(true)
  })

  it('失败/取消的任务不再恢复（允许重新开始）', () => {
    rememberDownloadSession(URL_A, { taskId: 'task-a', phase: 'failed' })
    expect(shouldResumeSession(getDownloadSession(URL_A))).toBe(false)
    rememberDownloadSession(URL_A, { taskId: 'task-a', phase: 'cancelled' })
    expect(shouldResumeSession(getDownloadSession(URL_A))).toBe(false)
  })

  it('丢弃后不再恢复', () => {
    rememberDownloadSession(URL_A, { taskId: 'task-a', phase: 'running' })
    forgetDownloadSession(URL_A)
    expect(getDownloadSession(URL_A)).toBeUndefined()
    expect(shouldResumeSession(getDownloadSession(URL_A))).toBe(false)
  })

  it('空地址不写入，避免误配所有视频', () => {
    rememberDownloadSession('', { taskId: 'x' })
    expect(getDownloadSession('')).toBeUndefined()
  })
})
