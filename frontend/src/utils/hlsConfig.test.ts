import { describe, expect, it } from 'vitest'
import { buildVodHlsConfig } from './hlsConfig'

describe('buildVodHlsConfig', () => {
  it('放大前向缓冲并保留跳过小时间缝的能力，减少快进等待', () => {
    const cfg = buildVodHlsConfig()
    expect(cfg.enableWorker).toBe(true)
    expect(cfg.lowLatencyMode).toBe(false)
    expect(cfg.maxBufferLength).toBeGreaterThan(30)
    expect(cfg.maxBufferSize).toBeGreaterThan(60 * 1000 * 1000)
    expect(cfg.maxBufferHole).toBeGreaterThan(0.1)
    expect(cfg.startFragPrefetch).toBe(true)
  })

  it('限制回看缓冲与最大缓冲时长，避免长片播放内存持续增长', () => {
    const cfg = buildVodHlsConfig()
    expect(typeof cfg.backBufferLength).toBe('number')
    expect(cfg.backBufferLength as number).toBeGreaterThan(0)
    expect(cfg.backBufferLength as number).toBeLessThanOrEqual(120)
    expect(cfg.maxMaxBufferLength).toBeLessThanOrEqual(600)
  })
})
