import { describe, it, expect, beforeEach, vi } from 'vitest'

// ── mock api/user：用内存变量模拟服务端 userConfig 中的界面定制 ──
let serverTheme: Record<string, unknown> | null = null
const fetchUiThemePreference = vi.fn(async () => serverTheme)
const saveUiThemePreference = vi.fn(async (_config: unknown) => {
  serverTheme = { ...(_config as object) }
})
const clearUiThemePreference = vi.fn(async () => {
  serverTheme = null
})

vi.mock('../api/user', () => ({
  fetchUiThemePreference: () => fetchUiThemePreference(),
  saveUiThemePreference: (c: unknown) => saveUiThemePreference(c),
  clearUiThemePreference: () => clearUiThemePreference(),
}))

// ── 最小 localStorage / document mock ──
const store = new Map<string, string>()
vi.stubGlobal('localStorage', {
  getItem: (k: string) => store.get(k) ?? null,
  setItem: (k: string, v: string) => void store.set(k, v),
  removeItem: (k: string) => void store.delete(k),
  clear: () => store.clear(),
})
const styleTag = {
  id: '',
  isConnected: true,
  textContent: '',
}
vi.stubGlobal('document', {
  getElementById: () => styleTag,
  createElement: () => ({ ...styleTag }),
  head: { appendChild: () => undefined },
})

const {
  UI_THEME_STORAGE_KEY,
  defaultUiThemeConfig,
  loadCustomUiTheme,
  saveCustomUiTheme,
  syncUiThemeFromServer,
  saveUiThemeEverywhere,
  resetUiThemeEverywhere,
  resetUiThemeSessionMark,
} = await import('./themeCustom')

describe('界面定制账号同步', () => {
  beforeEach(() => {
    store.clear()
    serverTheme = null
    vi.clearAllMocks()
    resetUiThemeSessionMark()
  })

  it('服务端有配置时登录后覆盖本地并应用', async () => {
    saveCustomUiTheme({ ...defaultUiThemeConfig, primaryColor: '#ff0000', enableCustomPrimary: true })
    expect(loadCustomUiTheme().primaryColor).toBe('#ff0000')

    serverTheme = { ...defaultUiThemeConfig, primaryColor: '#00ff00', enableCustomPrimary: true }
    await syncUiThemeFromServer()

    expect(loadCustomUiTheme().primaryColor).toBe('#00ff00')
    expect(fetchUiThemePreference).toHaveBeenCalledOnce()
  })

  it('服务端无配置时把本地定制上行作为初始值', async () => {
    saveCustomUiTheme({ ...defaultUiThemeConfig, blur: 42 })
    serverTheme = null

    await syncUiThemeFromServer()

    expect(saveUiThemePreference).toHaveBeenCalledOnce()
    expect((saveUiThemePreference.mock.calls[0] as unknown[])[0]).toMatchObject({ blur: 42 })
  })

  it('本会话已主动改动后不被服务端值覆盖，但仍保持本地值', async () => {
    serverTheme = { ...defaultUiThemeConfig, primaryColor: '#123456' }
    saveUiThemeEverywhere({ ...defaultUiThemeConfig, primaryColor: '#abcdef' })

    await syncUiThemeFromServer()

    expect(loadCustomUiTheme().primaryColor).toBe('#abcdef')
    expect(saveUiThemePreference).toHaveBeenCalled()
  })

  it('恢复默认会清服务端配置', async () => {
    saveCustomUiTheme({ ...defaultUiThemeConfig, primaryColor: '#ff0000' })
    resetUiThemeEverywhere()

    expect(store.has(UI_THEME_STORAGE_KEY)).toBe(false)
    expect(clearUiThemePreference).toHaveBeenCalledOnce()
  })

  it('远端脏数据被清洗：只接受已知字段且类型正确', async () => {
    serverTheme = {
      ...defaultUiThemeConfig,
      primaryColor: '#0a0b0c',
      blur: 'not-a-number', // 类型错误，应被忽略
      unknownField: 'drop-me',
    }

    await syncUiThemeFromServer()

    const loaded = loadCustomUiTheme() as unknown as Record<string, unknown>
    expect(loaded.primaryColor).toBe('#0a0b0c')
    expect(loaded.blur).toBe(defaultUiThemeConfig.blur)
    expect('unknownField' in loaded).toBe(false)
  })
})
