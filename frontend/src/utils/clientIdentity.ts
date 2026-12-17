/**
 * 客户端实例标识：首次使用时生成 UUID 并写入 localStorage，
 * 用于进度写入的同时间戳决胜（LWW tie-break）与问题排查。
 */
const CLIENT_ID_KEY = 'xread-client-id'

export function getClientId(): string {
  try {
    const cached = localStorage.getItem(CLIENT_ID_KEY)
    if (cached) return cached
    const uuid =
      typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
        ? crypto.randomUUID()
        : `c-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`
    localStorage.setItem(CLIENT_ID_KEY, uuid)
    return uuid
  } catch {
    return 'anonymous'
  }
}
