import { describe, it, expect, beforeEach } from 'vitest'
import { readJson, writeJson, removeKey, readRaw, writeRaw } from './storage'

function createMemoryStorage() {
  const map = new Map<string, string>()
  return {
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => void map.set(k, v),
    removeItem: (k: string) => void map.delete(k),
  }
}

describe('storage 容错读写', () => {
  let storage: ReturnType<typeof createMemoryStorage>

  beforeEach(() => {
    storage = createMemoryStorage()
  })

  it('readJson 在 key 不存在时返回 fallback', () => {
    expect(readJson('missing', { a: 1 }, undefined, storage)).toEqual({ a: 1 })
  })

  it('readJson 正常解析 JSON', () => {
    storage.setItem('k', JSON.stringify({ a: 2 }))
    expect(readJson<{ a: number }>('k', { a: 0 }, undefined, storage)).toEqual({ a: 2 })
  })

  it('readJson 在损坏 JSON 时回退 fallback（不抛错）', () => {
    storage.setItem('k', '{bad json')
    expect(readJson('k', 'fallback', undefined, storage)).toBe('fallback')
  })

  it('readJson 的 normalize 返回 null 时回退 fallback', () => {
    storage.setItem('k', JSON.stringify({ a: 1 }))
    expect(readJson('k', 0, (parsed) => (parsed && typeof parsed === 'object' ? 9 : null), storage)).toBe(9)
    expect(readJson('k', 0, () => null, storage)).toBe(0)
  })

  it('readJson 的 normalize 抛错时回退 fallback', () => {
    storage.setItem('k', JSON.stringify({ a: 1 }))
    expect(readJson('k', 'fb', () => { throw new Error('boom') }, storage)).toBe('fb')
  })

  it('readJson 在 localStorage 抛错时回退 fallback', () => {
    const throwing = {
      getItem: () => { throw new Error('denied') },
      setItem: () => {},
      removeItem: () => {},
    }
    expect(readJson('k', 'fb', undefined, throwing)).toBe('fb')
  })

  it('writeJson 写入可被 readJson 读回', () => {
    expect(writeJson('k', { x: [1, 2] }, storage)).toBe(true)
    expect(readJson('k', null, undefined, storage)).toEqual({ x: [1, 2] })
  })

  it('writeJson 在容量异常时返回 false 且不抛错', () => {
    const throwing = {
      getItem: () => null,
      setItem: () => { throw new Error('quota') },
      removeItem: () => {},
    }
    expect(writeJson('k', 1, throwing)).toBe(false)
  })

  it('removeKey 删除后读取为空，且不抛错', () => {
    storage.setItem('k', 'v')
    removeKey('k', storage)
    expect(storage.getItem('k')).toBeNull()
    expect(() => removeKey('k', {
      getItem: () => null,
      setItem: () => {},
      removeItem: () => { throw new Error('denied') },
    })).not.toThrow()
  })

  it('readRaw 返回原始字符串，损坏 JSON 也不解析', () => {
    storage.setItem('k', '{raw}')
    expect(readRaw('k', storage)).toBe('{raw}')
  })

  it('writeRaw 写入原始字符串且不做序列化', () => {
    expect(writeRaw('k', 'plain-url', storage)).toBe(true)
    expect(storage.getItem('k')).toBe('plain-url')
    expect(readRaw('k', storage)).toBe('plain-url')
  })
})
