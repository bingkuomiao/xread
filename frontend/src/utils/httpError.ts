/** 后端以 errorMsg 或 data 携带的鉴权挑战标识。 */
export type AuthChallenge = 'need-login' | 'need-admin' | null

/**
 * 从失败的 ApiResponse 中识别鉴权挑战。
 * 后端两种来源：AppError::BadRequest 把标识放进 errorMsg；
 * ApiResponse::err_with_data 把标识放进 data。故两处都要判断。
 */
export function detectAuthChallenge(errorMsg: unknown, data: unknown): AuthChallenge {
  if (errorMsg === 'NEED_LOGIN' || data === 'NEED_LOGIN') return 'need-login'
  if (errorMsg === 'NEED_ADMIN' || data === 'NEED_ADMIN') return 'need-admin'
  return null
}

/** 把裸的鉴权标识转成用户可读文案；其他文案原样返回。 */
export function friendlyAuthMessage(message: string): string {
  if (message === 'NEED_ADMIN') return '需要管理员权限'
  if (message === 'NEED_LOGIN') return '请先登录'
  return message
}

export interface HttpErrorSummaryOptions {
  fallback: string
  status?: number
  maxLength?: number
}

export function summarizeHttpErrorBody(raw: string, {
  fallback,
  status,
  maxLength = 260,
}: HttpErrorSummaryOptions) {
  const statusText = status ? ` (${status})` : ''
  const trimmed = raw.trim()
  if (!trimmed) return `${fallback}${statusText}`

  if (looksLikeHtml(trimmed)) {
    const title = extractHtmlTitle(trimmed)
    const code = extractHtmlErrorCode(trimmed) || (status ? String(status) : '')
    return [
      `${fallback}${statusText}`,
      `服务返回 HTML 错误页${code ? `，错误码 ${code}` : ''}${title ? `：${title}` : ''}`,
    ].join('，')
  }

  const text = collapseWhitespace(trimmed)
  if (text.length > maxLength) {
    return `${fallback}${statusText}：${text.slice(0, maxLength)}...`
  }
  return text || `${fallback}${statusText}`
}

export function summarizeDisplayError(raw: string, maxLength = 180) {
  const trimmed = raw.trim()
  if (!trimmed) return ''

  if (looksLikeHtml(trimmed)) {
    const title = extractHtmlTitle(trimmed)
    const code = extractHtmlErrorCode(trimmed)
    return `服务返回 HTML 错误页${code ? `，错误码 ${code}` : ''}${title ? `：${title}` : ''}`
  }

  const text = collapseWhitespace(trimmed)
  return text.length > maxLength ? `${text.slice(0, maxLength)}...` : text
}

export function collapseWhitespace(value: string) {
  return decodeHtmlEntities(value).replace(/\s+/g, ' ').trim()
}

function looksLikeHtml(value: string) {
  return /^\s*<(?:!doctype\s+html|html|head|body|div|span|p|h1)\b/i.test(value)
    || /<html[\s>]/i.test(value)
    || /<\/(?:html|body|head)>/i.test(value)
}

function extractHtmlTitle(value: string) {
  const match = value.match(/<title[^>]*>([\s\S]*?)<\/title>/i)
  return match ? collapseWhitespace(stripTags(match[1])) : ''
}

function extractHtmlErrorCode(value: string) {
  const match = value.match(/(?:Error code|errorcode[_-])\s*(\d{3})/i)
    || value.match(/\b([45]\d{2})\b/)
  return match?.[1] || ''
}

function stripTags(value: string) {
  return value.replace(/<[^>]*>/g, ' ')
}

function decodeHtmlEntities(value: string) {
  return value
    .replace(/&nbsp;/gi, ' ')
    .replace(/&amp;/gi, '&')
    .replace(/&lt;/gi, '<')
    .replace(/&gt;/gi, '>')
    .replace(/&quot;/gi, '"')
    .replace(/&#39;/gi, "'")
    .replace(/&#(\d+);/g, (_match, code) => {
      const value = Number(code)
      return Number.isFinite(value) ? String.fromCharCode(value) : ''
    })
}
