/**
 * 账号作用域：集中管理「当前账号」标识，供本地缓存按账号隔离与账号变更订阅使用。
 *
 * - 未登录时账号标识为空，本地缓存使用基础 key（公开阅读场景）。
 * - 登录后以 username 作为账号标识，缓存 key 带账号后缀，切换账号不会串数据。
 * - 账号变更时同步通知订阅者（如书架清空内存缓存、丢弃旧账号的在途响应）。
 */
const ACCOUNT_STORAGE_KEY = 'xread-current-account'

let currentAccount = ''

type AccountListener = (account: string, previous: string) => void
const listeners = new Set<AccountListener>()

function readInitialAccount(): string {
  try {
    return localStorage.getItem(ACCOUNT_STORAGE_KEY) || ''
  } catch {
    return ''
  }
}

// 冷启动从本地恢复上次账号，使首屏快照能按账号命中（账号确定后会被 setCurrentAccount 校正）。
currentAccount = readInitialAccount()

export function getCurrentAccount(): string {
  return currentAccount
}

/**
 * 更新当前账号标识；值真的变化时才持久化并通知订阅者。
 * 先更新内存/存储再通知，保证订阅回调里读到的已是新账号。
 */
export function setCurrentAccount(username: string | null | undefined): void {
  const next = (username || '').trim()
  const previous = currentAccount
  if (next === previous) return
  currentAccount = next
  try {
    if (next) localStorage.setItem(ACCOUNT_STORAGE_KEY, next)
    else localStorage.removeItem(ACCOUNT_STORAGE_KEY)
  } catch {
    // 隐私模式 / 存储不可用：仅内存生效
  }
  listeners.forEach((listener) => {
    try {
      listener(next, previous)
    } catch {
      // 单个订阅者异常不影响其他订阅者
    }
  })
}

/** 订阅账号变更，返回取消订阅函数。 */
export function onAccountChange(listener: AccountListener): () => void {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

/** 生成按账号隔离的 localStorage key：未登录用基础 key，登录用 `基础::账号`。 */
export function getScopedKey(baseKey: string): string {
  return currentAccount ? `${baseKey}::${currentAccount}` : baseKey
}
