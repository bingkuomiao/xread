import axios from 'axios'
import type { ApiResponse } from '../types'
import { buildAuthHeaderValues } from '../utils/secureAccess'
import { detectAuthChallenge, friendlyAuthMessage } from '../utils/httpError'

const lastAuthDispatchAt: Record<'need-login' | 'need-admin', number> = {
  'need-login': 0,
  'need-admin': 0,
}

function dispatchAuthChallenge(kind: 'need-login' | 'need-admin') {
  const now = Date.now()
  if (now - lastAuthDispatchAt[kind] < 1500) return
  lastAuthDispatchAt[kind] = now
  window.dispatchEvent(new CustomEvent(kind))
}

export class ApiError extends Error {
  status?: number
  errorMsg: string
  data?: unknown

  constructor(message: string, opts: { status?: number; errorMsg?: string; data?: unknown } = {}) {
    super(message)
    this.name = 'ApiError'
    this.status = opts.status
    this.errorMsg = opts.errorMsg ?? message
    this.data = opts.data
  }
}

const http = axios.create({
  baseURL: '/reader3',
  timeout: 120000,
  headers: { 'Content-Type': 'application/json' },
})

// ─── Request interceptor: attach token ───
http.interceptors.request.use((config) => {
  const { accessToken, secureKey } = buildAuthHeaderValues(localStorage)
  if (accessToken) {
    config.headers.Authorization = accessToken
  }
  if (secureKey) {
    config.headers['X-Secure-Key'] = secureKey
  }
  return config
})

// ─── Response interceptor: unwrap ApiResponse ───
http.interceptors.response.use(
  (response) => {
    const data = response.data as ApiResponse
    // Some endpoints return raw data (cover, file etc.)
    if (data.isSuccess === undefined) {
      return response
    }
    if (!data.isSuccess) {
      const challenge = detectAuthChallenge(data.errorMsg, data.data)
      if (challenge) dispatchAuthChallenge(challenge)
      const message = friendlyAuthMessage(data.errorMsg || '请求失败')
      return Promise.reject(
        new ApiError(message, {
          status: response.status,
          errorMsg: data.errorMsg || '',
          data: data.data,
        }),
      )
    }
    // Return unwrapped data
    response.data = data.data
    return response
  },
  (error) => {
    const status = error.response?.status as number | undefined
    const data = error.response?.data as Partial<ApiResponse> | undefined
    if (data && typeof data === 'object') {
      const challenge = detectAuthChallenge(data.errorMsg, data.data)
      if (challenge) dispatchAuthChallenge(challenge)
      if (typeof data.errorMsg === 'string' && data.errorMsg.trim()) {
        return Promise.reject(
          new ApiError(friendlyAuthMessage(data.errorMsg), {
            status,
            errorMsg: data.errorMsg,
            data: data.data,
          }),
        )
      }
    }
    if (status === 401) {
      dispatchAuthChallenge('need-login')
    }
    return Promise.reject(
      new ApiError(error.message || '请求失败', {
        status,
        data: data?.data,
        errorMsg: data?.errorMsg,
      }),
    )
  }
)

export default http
