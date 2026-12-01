/**
 * 通用异步并发工具。
 */

/**
 * 带并发上限的异步 map，保留结果顺序。
 * 用于把「逐本 await」的 N+1 串行请求改为受控并发，避免一次打开过多连接。
 */
export async function mapLimit<T, R>(
  items: readonly T[],
  concurrency: number,
  worker: (item: T, index: number) => Promise<R>,
): Promise<R[]> {
  if (items.length === 0) return []
  const limit = Math.max(1, Math.floor(concurrency))
  const results = new Array<R>(items.length)
  let next = 0
  const runners = Array.from({ length: Math.min(limit, items.length) }, async () => {
    while (true) {
      const index = next++
      if (index >= items.length) break
      results[index] = await worker(items[index], index)
    }
  })
  await Promise.all(runners)
  return results
}

/**
 * 并发执行任务但忽略各自结果/失败（用于批量写操作，单个失败不阻断其余）。
 * 返回失败项数量，便于调用方决定是否提示。
 */
export async function runLimit(
  items: readonly unknown[],
  concurrency: number,
  worker: (item: never, index: number) => Promise<unknown>,
): Promise<number> {
  let failures = 0
  await mapLimit(items, concurrency, async (item, index) => {
    try {
      await worker(item as never, index)
    } catch {
      failures += 1
    }
  })
  return failures
}
