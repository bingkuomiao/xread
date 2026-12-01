import type { AiBookConfig } from '../types'
import { readJson, writeJson } from './storage'

export const DEFAULT_AI_BOOK_CONFIG: AiBookConfig = {
  modelSource: 'browser',
  textBaseUrl: '',
  textApiKey: '',
  textModel: 'gpt-4o-mini',
  textUseFullUrl: false,
  imageBaseUrl: '',
  imageApiKey: '',
  imageModel: 'gpt-image-1',
  imageSize: '1024x1024',
  imageUseFullUrl: false,
  useBackendProxy: false,
}

const AI_BOOK_CONFIG_PREFIX = 'reader-ai-book-config:'

function normalizeUsername(username?: string | null) {
  return (username || 'default').trim() || 'default'
}

function storageKey(username?: string | null) {
  return `${AI_BOOK_CONFIG_PREFIX}${normalizeUsername(username)}`
}

type LegacyAiBookConfig = Partial<AiBookConfig> & {
  baseUrl?: string
  apiKey?: string
}

function normalizeBaseUrl(url?: string | null) {
  return (url || '').trim().replace(/\/+$/, '')
}

export function getAiBookConfig(username?: string | null): AiBookConfig {
  return readJson<AiBookConfig>(
    storageKey(username),
    { ...DEFAULT_AI_BOOK_CONFIG },
    (parsed) => {
      const config = (parsed ?? {}) as LegacyAiBookConfig
      const legacyBaseUrl = normalizeBaseUrl(config.baseUrl)
      const legacyApiKey = (config.apiKey || '').trim()
      return {
        ...DEFAULT_AI_BOOK_CONFIG,
        modelSource: config.modelSource === 'server' ? 'server' : 'browser',
        textBaseUrl: normalizeBaseUrl(config.textBaseUrl || legacyBaseUrl || DEFAULT_AI_BOOK_CONFIG.textBaseUrl),
        textApiKey: (config.textApiKey || legacyApiKey || DEFAULT_AI_BOOK_CONFIG.textApiKey).trim(),
        textModel: (config.textModel || DEFAULT_AI_BOOK_CONFIG.textModel).trim(),
        textUseFullUrl: Boolean(config.textUseFullUrl),
        imageBaseUrl: normalizeBaseUrl(config.imageBaseUrl || legacyBaseUrl || DEFAULT_AI_BOOK_CONFIG.imageBaseUrl),
        imageApiKey: (config.imageApiKey || legacyApiKey || DEFAULT_AI_BOOK_CONFIG.imageApiKey).trim(),
        imageModel: (config.imageModel || DEFAULT_AI_BOOK_CONFIG.imageModel).trim(),
        imageSize: (config.imageSize || DEFAULT_AI_BOOK_CONFIG.imageSize).trim(),
        imageUseFullUrl: Boolean(config.imageUseFullUrl),
        useBackendProxy: Boolean(config.useBackendProxy),
      }
    },
  )
}

export function saveAiBookConfig(username: string | null | undefined, config: AiBookConfig) {
  const next: AiBookConfig = {
    modelSource: config.modelSource === 'server' ? 'server' : 'browser',
    textBaseUrl: normalizeBaseUrl(config.textBaseUrl),
    textApiKey: config.textApiKey.trim(),
    textModel: config.textModel.trim(),
    textUseFullUrl: Boolean(config.textUseFullUrl),
    imageBaseUrl: normalizeBaseUrl(config.imageBaseUrl),
    imageApiKey: config.imageApiKey.trim(),
    imageModel: config.imageModel.trim(),
    imageSize: config.imageSize.trim(),
    imageUseFullUrl: Boolean(config.imageUseFullUrl),
    useBackendProxy: Boolean(config.useBackendProxy),
  }
  writeJson(storageKey(username), next)
  return next
}

export function isAiBookConfigReady(config: AiBookConfig) {
  if (config.modelSource === 'server') return true
  return Boolean(config.textBaseUrl.trim() && config.textModel.trim())
}

export function isAiBookImageConfigReady(config: AiBookConfig) {
  if (config.modelSource === 'server') return true
  return Boolean(config.imageBaseUrl.trim() && config.imageModel.trim())
}

export function aiBookConfigStorageKey(username?: string | null) {
  return storageKey(username)
}
