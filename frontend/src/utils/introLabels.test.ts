import { describe, expect, it } from 'vitest'
import {
  INTRO_LABEL_WORDS,
  INTRO_KV_RE,
  INTRO_PREFIX_RE,
  INTRO_AT_LINE_RE,
  INTRO_HEADING_RE,
  INTRO_INLINE_RE,
} from './introLabels'
import { parseIntroFromText } from './localBook'
import { buildExportHeader } from './exportBook'
import type { Book } from '../types'

// 用户明确要求兼容的简介叫法
const REQUIRED_LABELS = ['内容简介', '作品简介', '书籍简介', '内容导读', '书本简介', '简介']

describe('简介标签词库', () => {
  it('覆盖用户明确列举的全部叫法', () => {
    for (const label of REQUIRED_LABELS) {
      expect(INTRO_LABEL_WORDS).toContain(label)
    }
  })

  it('覆盖更多常见同义词与英文写法', () => {
    for (const label of ['内容介绍', '内容提要', '简要介绍', '摘要', 'introduction', 'synopsis']) {
      expect(INTRO_LABEL_WORDS).toContain(label)
    }
  })

  it('各正则使用非捕获组包裹词库，不改变捕获组下标', () => {
    // KV：m[1]=标签，m[2]=内容
    const kv = INTRO_KV_RE.exec('作品简介：一段内容')
    expect(kv?.[1]).toBe('作品简介')
    expect(kv?.[2]).toBe('一段内容')
    // INLINE：唯一捕获组即内容
    const inline = INTRO_INLINE_RE.exec('内容导读：另一个内容')
    expect(inline?.[1]).toBe('另一个内容')
  })
})

describe('parseIntroFromText 兼容各种简介叫法', () => {
  it.each(REQUIRED_LABELS)('识别「%s：」标签', (label) => {
    expect(parseIntroFromText(`${label}：这是简介正文。\n\n第一章`)).toBe('这是简介正文。')
  })

  it('长词优先：内容简介不会被拆成「简介」', () => {
    expect(parseIntroFromText('内容简介：正确的简介。')).toBe('正确的简介。')
  })

  it.each(['内容介绍', '内容提要', '简要介绍', '摘要', 'introduction'])('兼容同义词「%s」', (label) => {
    expect(parseIntroFromText(`${label}：同义词简介。`)).toBe('同义词简介。')
  })
})

describe('导出书头去掉简介自带标签', () => {
  it.each(REQUIRED_LABELS)('去掉「%s：」前缀再加统一简介前缀', (label) => {
    const book = { name: 'X', intro: `${label}：一段内容` } as Book
    expect(buildExportHeader(book)).toBe('《X》\n\n简介：一段内容')
  })
})

describe('清洗正则覆盖新词', () => {
  it('INTRO_AT_LINE_RE 检测原文自带的各种简介标签', () => {
    for (const label of REQUIRED_LABELS) {
      expect(INTRO_AT_LINE_RE.test(`书名\n${label}：简介内容`)).toBe(true)
    }
  })

  it('INTRO_HEADING_RE 识别独占一行的简介标题', () => {
    for (const label of REQUIRED_LABELS) {
      expect(INTRO_HEADING_RE.test(`  ${label}  `)).toBe(true)
      expect(INTRO_HEADING_RE.test(`${label}：`)).toBe(true)
    }
  })

  it('INTRO_PREFIX_RE 去掉行首标签前缀', () => {
    for (const label of REQUIRED_LABELS) {
      expect(`${label}：内容`.replace(INTRO_PREFIX_RE, '')).toBe('内容')
    }
  })
})
