import { describe, expect, it } from 'vitest'
import {
  summarizeDisplayError,
  summarizeHttpErrorBody,
  detectAuthChallenge,
  friendlyAuthMessage,
} from './httpError'

const cloudflareTimeoutHtml = `<!DOCTYPE html>
<html><head><title>grandy.fun | 524: A timeout occurred</title></head>
<body><span class="code-label">Error code 524</span><p>${'x'.repeat(1000)}</p></body></html>`

describe('httpError', () => {
  it('summarizes HTML error pages for model requests', () => {
    expect(summarizeHttpErrorBody(cloudflareTimeoutHtml, {
      fallback: 'AI 资料生成失败',
      status: 524,
    })).toBe('AI 资料生成失败 (524)，服务返回 HTML 错误页，错误码 524：grandy.fun | 524: A timeout occurred')
  })

  it('summarizes saved display errors without leaking full HTML into the page', () => {
    const summary = summarizeDisplayError(cloudflareTimeoutHtml)
    expect(summary).toBe('服务返回 HTML 错误页，错误码 524：grandy.fun | 524: A timeout occurred')
    expect(summary).not.toContain('<!DOCTYPE')
    expect(summary.length).toBeLessThan(100)
  })

  it('truncates long plain text errors', () => {
    const summary = summarizeDisplayError(`失败：${'网络超时'.repeat(100)}`, 40)
    expect(summary.endsWith('...')).toBe(true)
    expect(summary.length).toBeLessThanOrEqual(43)
  })
})

describe('detectAuthChallenge', () => {
  it('detects NEED_LOGIN from errorMsg or data', () => {
    expect(detectAuthChallenge('NEED_LOGIN', null)).toBe('need-login')
    expect(detectAuthChallenge('请先登录', 'NEED_LOGIN')).toBe('need-login')
  })

  it('detects NEED_ADMIN from errorMsg or data', () => {
    expect(detectAuthChallenge('NEED_ADMIN', null)).toBe('need-admin')
    expect(detectAuthChallenge('需要管理员权限', 'NEED_ADMIN')).toBe('need-admin')
  })

  it('returns null for ordinary failures', () => {
    expect(detectAuthChallenge('请求失败', null)).toBeNull()
    expect(detectAuthChallenge('', { some: 'data' })).toBeNull()
  })

  it('prefers login challenge when both markers present', () => {
    expect(detectAuthChallenge('NEED_ADMIN', 'NEED_LOGIN')).toBe('need-login')
  })
})

describe('friendlyAuthMessage', () => {
  it('maps bare auth codes to readable text and keeps others unchanged', () => {
    expect(friendlyAuthMessage('NEED_ADMIN')).toBe('需要管理员权限')
    expect(friendlyAuthMessage('NEED_LOGIN')).toBe('请先登录')
    expect(friendlyAuthMessage('网络异常')).toBe('网络异常')
  })
})
