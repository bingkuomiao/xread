import { readRaw } from './storage'

export const SECURE_KEY_STORAGE_KEY = 'secureKey'

type StorageLike = Pick<Storage, 'getItem'>

export function buildAuthHeaderValues(storage: StorageLike) {
  const accessToken = storage.getItem('accessToken')?.trim() || ''
  const secureKey = storage.getItem(SECURE_KEY_STORAGE_KEY)?.trim() || ''

  return {
    accessToken: accessToken || undefined,
    secureKey: secureKey || undefined,
  }
}

export function appendAuthQueryParams(params: URLSearchParams, storage: StorageLike = localStorage) {
  const { accessToken, secureKey } = buildAuthHeaderValues(storage)
  if (accessToken) {
    params.set('accessToken', accessToken)
  }
  if (secureKey) {
    params.set('secureKey', secureKey)
  }
}

export function computeNeedSecureKey(params: {
  secure: boolean
  secureKeyRequired: boolean
  adminAuthorized: boolean
}) {
  return params.secure && params.secureKeyRequired && !params.adminAuthorized
}

export function readStoredSecureKey(storage: StorageLike = localStorage) {
  return storage.getItem(SECURE_KEY_STORAGE_KEY)?.trim() || ''
}

/**
 * 读取访问令牌的统一入口：trim 规范化，localStorage 不可用 / 隐私模式返回空串。
 * 供散落在 UI / store 里的手写 getItem('accessToken') 收敛到一处。
 */
export function getAccessToken(): string {
  return readRaw('accessToken')?.trim() || ''
}
