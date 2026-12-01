/**
 * localStorage JSON 读写的统一容错封装。
 *
 * 背景：仓库里多处重复「getItem → JSON.parse → try/catch → fallback」模板，
 * 各处校验/清洗逻辑不同而模板相同。本模块只抽取公共模板，业务清洗通过
 * normalize 回调保留在调用方，确保迁移前后行为完全一致。
 *
 * 所有函数在 localStorage 不可用（SSR / node 测试环境 / 隐私模式抛错）时
 * 静默降级到 fallback 或空操作，不向上传播异常。
 */

type StorageLike = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>

function resolveStorage(storage?: StorageLike): StorageLike | null {
  if (storage) return storage
  if (typeof localStorage === 'undefined') return null
  return localStorage
}

/**
 * 安全读取并解析 JSON。
 * @param normalize 可选的校验/清洗函数；返回 null/undefined 视为无效，回退 fallback。
 *   回调内抛出的异常同样被吞掉并回退 fallback。
 */
export function readJson<T>(
  key: string,
  fallback: T,
  normalize?: (parsed: unknown) => T | null | undefined,
  storage?: StorageLike,
): T {
  const target = resolveStorage(storage)
  if (!target) return fallback
  try {
    const raw = target.getItem(key)
    if (!raw) return fallback
    const parsed: unknown = JSON.parse(raw)
    if (normalize) {
      const value = normalize(parsed)
      return value == null ? fallback : value
    }
    return (parsed as T) ?? fallback
  } catch {
    return fallback
  }
}

/** 安全写入 JSON（字符串化 + setItem）。返回是否写入成功。 */
export function writeJson(key: string, value: unknown, storage?: StorageLike): boolean {
  const target = resolveStorage(storage)
  if (!target) return false
  try {
    target.setItem(key, JSON.stringify(value))
    return true
  } catch {
    return false
  }
}

/** 安全删除 key（localStorage 不可用时静默空操作）。 */
export function removeKey(key: string, storage?: StorageLike): void {
  const target = resolveStorage(storage)
  if (!target) return
  try {
    target.removeItem(key)
  } catch {
    // ignore
  }
}

/** 安全读取原始字符串（未做 JSON 解析）。 */
export function readRaw(key: string, storage?: StorageLike): string | null {
  const target = resolveStorage(storage)
  if (!target) return null
  try {
    return target.getItem(key)
  } catch {
    return null
  }
}

/** 安全写入原始字符串（未做 JSON 序列化）。返回是否写入成功。 */
export function writeRaw(key: string, value: string, storage?: StorageLike): boolean {
  const target = resolveStorage(storage)
  if (!target) return false
  try {
    target.setItem(key, value)
    return true
  } catch {
    return false
  }
}
