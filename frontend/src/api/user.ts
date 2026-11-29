import http from './http'
import type { UserInfo } from '../types'
import type { CustomUiThemeConfig } from '../utils/themeCustom'

export function login(username: string, password: string) {
  return http
    .post<UserInfo>('/login', { username, password, isLogin: true })
    .then((r) => r.data)
}

export function register(username: string, password: string, code?: string) {
  return http
    .post<UserInfo>('/login', { username, password, isLogin: false, code })
    .then((r) => r.data)
}

export function logout() {
  return http.post('/logout').catch(() => {
    // Logout always clears local state
  })
}

export function getUserInfo() {
  return http
    .get<{
      userInfo: UserInfo | null
      secure: boolean
      secureKeyRequired: boolean
      adminAuthorized: boolean
      publicRead: boolean
    }>('/getUserInfo')
    .then((r) => r.data)
}

export function getUserList() {
  return http.get<UserInfo[]>('/getUserList').then((r) => r.data)
}

export function addUser(username: string, password: string) {
  return http.post<UserInfo[]>('/addUser', { username, password }).then((r) => r.data)
}

export function resetPassword(username: string, password: string) {
  return http.post<string>('/resetPassword', { username, password }).then((r) => r.data)
}

export function changePassword(oldPassword: string, newPassword: string) {
  return http.post<string>('/changePassword', { oldPassword, newPassword }).then((r) => r.data)
}

export function updateUser(
  username: string,
  payload: { enableWebdav?: boolean; enableLocalStore?: boolean; enableAiModel?: boolean },
) {
  return http.post<UserInfo[]>('/updateUser', { username, ...payload }).then((r) => r.data)
}

export function deleteUsers(usernames: string[]) {
  return http.post<UserInfo[]>('/deleteUsers', usernames).then((r) => r.data)
}

// ─── 用户配置（服务端持久化，用于跨设备同步偏好） ───
const EXPLORE_SOURCE_FIELD = 'exploreSourceUrl'

export function getUserConfig() {
  return http.get<Record<string, unknown>>('/getUserConfig').then((r) => r.data)
}

export function saveUserConfig(config: Record<string, unknown>) {
  return http.post<string>('/saveUserConfig', config).then((r) => r.data)
}

/**
 * 读取服务端保存的「发现书源」选择。
 * 未登录 / 尚无备份文件 / 网络异常时返回空串，调用方回退到本地 localStorage。
 */
export async function fetchExploreSourcePreference(): Promise<string> {
  try {
    const cfg = await getUserConfig()
    if (!cfg || typeof cfg !== 'object') return ''
    return String((cfg as Record<string, unknown>)[EXPLORE_SOURCE_FIELD] ?? '')
  } catch {
    return ''
  }
}

/**
 * 把「发现书源」选择写回服务端：先读回现有配置再合并，避免覆盖其他字段；
 * 值未变化或写入失败（如未登录）时静默跳过，本地选择仍然有效。
 */
export async function saveExploreSourcePreference(url: string): Promise<void> {
  let cfg: Record<string, unknown> = {}
  try {
    const current = await getUserConfig()
    if (current && typeof current === 'object') cfg = { ...current }
  } catch {
    // 首次使用（服务端尚无 userConfig.json）时以空对象为基线
  }
  if (String(cfg[EXPLORE_SOURCE_FIELD] ?? '') === url) return
  delete cfg['@updateTime']
  try {
    await saveUserConfig({ ...cfg, [EXPLORE_SOURCE_FIELD]: url })
  } catch {
    // 未登录或写入失败时保留本地选择，不打断用户操作
  }
}

// ─── 界面定制（服务端持久化，跟随账号，跨设备/备份恢复后不丢失） ───
const UI_THEME_FIELD = 'customUiTheme'

/**
 * 读取服务端保存的「界面定制」（背景图/背景色/模糊/透明度/主题色）。
 * 未登录 / 尚无备份文件 / 网络异常时返回 null，调用方回退到本地 localStorage。
 */
export async function fetchUiThemePreference(): Promise<CustomUiThemeConfig | null> {
  try {
    const cfg = await getUserConfig()
    if (!cfg || typeof cfg !== 'object') return null
    const raw = (cfg as Record<string, unknown>)[UI_THEME_FIELD]
    if (!raw || typeof raw !== 'object') return null
    // 只返回原始对象；与默认值合并、字段清洗由调用方（utils/themeCustom）负责，
    // 避免 api 层运行时反向依赖 UI 工具模块。
    return raw as CustomUiThemeConfig
  } catch {
    return null
  }
}

/**
 * 把「界面定制」写回服务端：先读回现有配置再合并，避免覆盖 exploreSourceUrl 等其他字段；
 * 写入失败（如未登录）时静默跳过，本地定制仍然有效。
 */
export async function saveUiThemePreference(config: CustomUiThemeConfig): Promise<void> {
  let cfg: Record<string, unknown> = {}
  try {
    const current = await getUserConfig()
    if (current && typeof current === 'object') cfg = { ...current }
  } catch {
    // 服务端尚无 userConfig.json 时以空对象为基线
  }
  delete cfg['@updateTime']
  try {
    await saveUserConfig({ ...cfg, [UI_THEME_FIELD]: config })
  } catch {
    // 未登录或写入失败时保留本地定制，不打断用户操作
  }
}

/** 删除服务端保存的「界面定制」（「恢复默认」时调用，让其他设备同步回默认）。 */
export async function clearUiThemePreference(): Promise<void> {
  let cfg: Record<string, unknown> = {}
  try {
    const current = await getUserConfig()
    if (current && typeof current === 'object') cfg = { ...current }
  } catch {
    return
  }
  if (!(UI_THEME_FIELD in cfg)) return
  delete cfg['@updateTime']
  delete cfg[UI_THEME_FIELD]
  try {
    await saveUserConfig(cfg)
  } catch {
    // 静默失败
  }
}
