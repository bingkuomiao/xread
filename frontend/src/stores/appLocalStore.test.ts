import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { useAppStore } from './app'

vi.mock('../api/user', () => ({
  getUserInfo: vi.fn(),
}))

vi.mock('../api/update', () => ({
  getVersionUpdate: vi.fn(),
  dismissVersionUpdate: vi.fn(),
}))

function installBrowserGlobals() {
  const values = new Map<string, string>()
  vi.stubGlobal('localStorage', {
    getItem: vi.fn((key: string) => values.get(key) ?? null),
    setItem: vi.fn((key: string, value: string) => {
      values.set(key, value)
    }),
    removeItem: vi.fn((key: string) => {
      values.delete(key)
    }),
  })
  vi.stubGlobal('navigator', { onLine: true })
}

describe('本地书导入权限', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    installBrowserGlobals()
    setActivePinia(createPinia())
  })

  it('非安全模式没有账号体系，默认允许', () => {
    const store = useAppStore()
    store.isSecureMode = false
    expect(store.canImportLocalBooks).toBe(true)
  })

  it('安全模式未登录时不允许', () => {
    const store = useAppStore()
    store.isSecureMode = true
    store.isLoggedIn = false
    expect(store.canImportLocalBooks).toBe(false)
  })

  it('安全模式需要登录且账号开启本地存储', () => {
    const store = useAppStore()
    store.isSecureMode = true
    store.setUser({
      username: 'reader1',
      accessToken: 'reader1:token',
      enableLocalStore: false,
    })
    expect(store.canImportLocalBooks).toBe(false)

    store.updateUserInfo({ ...store.userInfo!, enableLocalStore: true })
    expect(store.canImportLocalBooks).toBe(true)
  })
})
