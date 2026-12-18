/**
 * VOD 播放用的 hls.js 配置。
 *
 * 抽成独立函数便于单测锁定参数，也避免两处 `new Hls(...)` 各写一份逐渐漂移。
 *
 * 调参目标：
 * - 快进/拖动后少等：前向缓冲比默认 30s 更大，落在已缓冲区间内的跳转可直接起播；
 * - 长时间播放不卡：hls.js 1.7 默认 `backBufferLength: Infinity`，看过的分片会一直
 *   留在 MSE 里，长片会持续吃内存，这里限定回看缓冲并给 MSE 内存上限；
 * - 起播更快：manifest 就绪后立刻预取首个分片，并允许跳过小时间缝。
 */
export function buildVodHlsConfig(): Partial<import('hls.js').HlsConfig> {
  return {
    enableWorker: true,
    lowLatencyMode: false,
    // 默认 30s → 60s：前进快进落点只要还在这一刻钟内已下载区间里，就不用等网络。
    maxBufferLength: 60,
    maxMaxBufferLength: 180,
    // 默认 60MB 在 1080p 高码率下会先于时长触顶；100MB 配合 60s 目标留足余量。
    maxBufferSize: 100 * 1000 * 1000,
    // 只保留最近 60s 的回看缓冲：向后回拖仍即时，同时释放旧分片的内存与 SourceBuffer。
    backBufferLength: 60,
    // 默认 0.1s；快进落点遇到微小时间缝时跳过，不必额外等待校准。
    maxBufferHole: 0.5,
    // manifest 解析完立即预取首个分片，缩短起播等待。
    startFragPrefetch: true,
  }
}
