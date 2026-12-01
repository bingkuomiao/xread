import { describe, it, expect, beforeEach, vi } from 'vitest'

// 用内存 Map 模拟 localStorage，且在 import 模块前装好。
const store = new Map<string, string>()
vi.stubGlobal('localStorage', {
  getItem: (k: string) => store.get(k) ?? null,
  setItem: (k: string, v: string) => void store.set(k, v),
  removeItem: (k: string) => void store.delete(k),
  clear: () => store.clear(),
})

const {
  getCurrentAccount,
  setCurrentAccount,
  getScopedKey,
  onAccountChange,
} = await import('./accountScope')

describe('账号作用域', () => {
  beforeEach(() => {
    store.clear()
    setCurrentAccount('')
  })

  it('未登录时用基础 key，登录后带账号后缀', () => {
    expect(getScopedKey('xread-bookshelf-snapshot-v1')).toBe('xread-bookshelf-snapshot-v1')
    setCurrentAccount('alice')
    expect(getScopedKey('xread-bookshelf-snapshot-v1')).toBe('xread-bookshelf-snapshot-v1::alice')
  })

  it('账号持久化到 localStorage，退出时清理', () => {
    setCurrentAccount('alice')
    expect(store.get('xread-current-account')).toBe('alice')
    setCurrentAccount('')
    expect(store.has('xread-current-account')).toBe(false)
  })

  it('值未变化时不重复通知', () => {
    const listener = vi.fn()
    const off = onAccountChange(listener)
    setCurrentAccount('alice')
    setCurrentAccount('alice')
    expect(listener).toHaveBeenCalledTimes(1)
    off()
  })

  it('账号变化通知订阅者，且回调内读到的是新账号', () => {
    let seen = ''
    const off = onAccountChange((account) => { seen = account })
    setCurrentAccount('bob')
    expect(seen).toBe('bob')
    expect(getCurrentAccount()).toBe('bob')
    off()
  })

  it('取消订阅后不再收到通知', () => {
    const listener = vi.fn()
    const off = onAccountChange(listener)
    setCurrentAccount('carol')
    off()
    setCurrentAccount('dave')
    expect(listener).toHaveBeenCalledTimes(1)
  })

  it('单个订阅者抛错不影响其他订阅者', () => {
    const good = vi.fn()
    const offBad = onAccountChange(() => { throw new Error('boom') })
    const offGood = onAccountChange(good)
    expect(() => setCurrentAccount('eve')).not.toThrow()
    expect(good).toHaveBeenCalledOnce()
    offBad()
    offGood()
  })
})
