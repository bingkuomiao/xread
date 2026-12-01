import { describe, expect, it } from 'vitest'
import { mapLimit, runLimit } from './async'

describe('mapLimit', () => {
  it('保留结果顺序', async () => {
    const result = await mapLimit([1, 2, 3, 4, 5], 2, async (n) => n * 10)
    expect(result).toEqual([10, 20, 30, 40, 50])
  })

  it('并发上限生效：同一时刻不超过 limit 个任务在途', async () => {
    let inFlight = 0
    let peak = 0
    await mapLimit([1, 2, 3, 4, 5, 6], 2, async () => {
      inFlight += 1
      peak = Math.max(peak, inFlight)
      await new Promise((r) => setTimeout(r, 5))
      inFlight -= 1
    })
    expect(peak).toBeLessThanOrEqual(2)
  })

  it('空数组返回空结果', async () => {
    expect(await mapLimit([], 3, async () => 1)).toEqual([])
  })

  it('worker 抛错时整体 reject', async () => {
    await expect(mapLimit([1, 2], 2, async (n) => {
      if (n === 2) throw new Error('boom')
      return n
    })).rejects.toThrow('boom')
  })
})

describe('runLimit', () => {
  it('单个任务失败被吞掉并返回失败数', async () => {
    const failures = await runLimit([1, 2, 3], 2, async (n: number) => {
      if (n === 2) throw new Error('boom')
    })
    expect(failures).toBe(1)
  })

  it('全部成功返回 0', async () => {
    const failures = await runLimit([1, 2, 3], 2, async () => {})
    expect(failures).toBe(0)
  })
})
