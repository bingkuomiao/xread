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
      return Promise.reject(new Error(friendlyAuthMessage(data.errorMsg || '请求失败')))
    }
    // Return unwrapped data
    response.data = data.data
    return response
  },
  (error) => {
    const data = error.response?.data as Partial<ApiResponse> | undefined
    if (data && typeof data === 'object') {
      const challenge = detectAuthChallenge(data.errorMsg, data.data)
      if (challenge) dispatchAuthChallenge(challenge)
      if (typeof data.errorMsg === 'string' && data.errorMsg.trim()) {
        return Promise.reject(new Error(friendlyAuthMessage(data.errorMsg)))
      }
    }
    if (error.response?.status === 401) {
      dispatchAuthChallenge('need-login')
    }
    return Promise.reject(new Error(error.message || '请求失败'))
  }
)

export default http
