import { describe, it, expect } from 'vitest'
import { isLandscapeViewport, shouldAutoFullscreenOnRotate } from './videoOrientation'

describe('isLandscapeViewport', () => {
  it('宽大于高即为横屏', () => {
    expect(isLandscapeViewport({ width: 844, height: 390 })).toBe(true)
  })

  it('高大于宽即为竖屏', () => {
    expect(isLandscapeViewport({ width: 390, height: 844 })).toBe(false)
  })

  it('宽高相同时才参考 orientation.type', () => {
    expect(
      isLandscapeViewport({ width: 500, height: 500, orientationType: 'landscape-primary' }),
    ).toBe(true)
    expect(
      isLandscapeViewport({ width: 500, height: 500, orientationType: 'portrait-primary' }),
    ).toBe(false)
  })

  it('没有 type 时用角度兜底', () => {
    expect(isLandscapeViewport({ width: 500, height: 500, orientationAngle: 90 })).toBe(true)
    expect(isLandscapeViewport({ width: 500, height: 500, orientationAngle: 270 })).toBe(true)
    expect(isLandscapeViewport({ width: 500, height: 500, orientationAngle: 0 })).toBe(false)
  })

  it('iPad 分屏：type 报 portrait 但视口是横的，应以视口为准', () => {
    expect(
      isLandscapeViewport({ width: 1024, height: 700, orientationType: 'portrait-primary' }),
    ).toBe(true)
  })
})

describe('shouldAutoFullscreenOnRotate', () => {
  const base = {
    enabled: true,
    landscape: true,
    isTouchMobile: true,
    alreadyFullscreen: false,
    playing: true,
    currentTime: 12,
  }

  it('正在播放且旋到横屏时触发', () => {
    expect(shouldAutoFullscreenOnRotate(base)).toBe(true)
  })

  it('暂停但已有进度也触发（用户只是暂离）', () => {
    expect(shouldAutoFullscreenOnRotate({ ...base, playing: false })).toBe(true)
  })

  it('还没起播（进度 0 且暂停）不触发', () => {
    expect(
      shouldAutoFullscreenOnRotate({ ...base, playing: false, currentTime: 0 }),
    ).toBe(false)
  })

  it('开关关闭 / 竖屏 / 已全屏 / 非移动端都不触发', () => {
    expect(shouldAutoFullscreenOnRotate({ ...base, enabled: false })).toBe(false)
    expect(shouldAutoFullscreenOnRotate({ ...base, landscape: false })).toBe(false)
    expect(shouldAutoFullscreenOnRotate({ ...base, alreadyFullscreen: true })).toBe(false)
    expect(shouldAutoFullscreenOnRotate({ ...base, isTouchMobile: false })).toBe(false)
  })
})
