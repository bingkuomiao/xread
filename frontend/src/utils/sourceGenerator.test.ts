import { describe, it, expect } from 'vitest'
import { buildGeneratedSource, looksLikeHtml, type AnalysisResult } from './sourceGenerator'

function result(rule: Record<string, unknown>, extra?: Record<string, string>, notes: string[] = []): AnalysisResult {
  return { confidence: '中', notes, rule, ...(extra ? { extra } : {}) }
}

describe('sourceGenerator —— looksLikeHtml', () => {
  it('识别典型 HTML', () => {
    expect(looksLikeHtml('<!DOCTYPE html><html><body><div>x</div></body></html>')).toBe(true)
    expect(looksLikeHtml('<ul class="list"><li><a href="/1">第一章</a></li></ul>')).toBe(true)
  })
  it('拒绝纯文本', () => {
    expect(looksLikeHtml('这是一段普通文字，没有任何标签')).toBe(false)
  })
})

describe('sourceGenerator —— buildGeneratedSource', () => {
  it('拼装完整字段且可 JSON 序列化', () => {
    const source = buildGeneratedSource({
      name: '测试书屋',
      homeUrl: 'https://demo.local',
      group: '我的书源',
      analyses: {
        search: result(
          { bookList: 'ul > li.item', name: 'a.title@text', bookUrl: 'a.title@href' },
          { searchUrl: '/search?keyword={key}' },
          ['[search] 测试提示'],
        ),
        content: result({ content: '#content@html', replaceRegex: '##x##' }),
      },
    })
    const json = JSON.stringify([source])

    expect(source.bookSourceName).toBe('测试书屋')
    expect(source.bookSourceUrl).toBe('https://demo.local')
    expect(source.bookSourceGroup).toBe('我的书源')
    expect(source.searchUrl).toBe('/search?keyword={key}')
    expect(() => JSON.parse(json)).not.toThrow()
    const parsed = JSON.parse(json)[0]
    expect(parsed.ruleSearch.bookList).toBe('ul > li.item')
    expect(parsed.ruleContent.content).toBe('#content@html')
    expect(parsed.enabled).toBe(true)
    expect(parsed.bookSourceComment).toContain('[search] 测试提示')
  })

  it('未提供 search 时用默认 searchUrl 占位', () => {
    const source = buildGeneratedSource({ name: '空源', homeUrl: 'https://x.example.com', analyses: {} })
    expect(source.searchUrl).toBe('https://x.example.com/search?keyword={key}')
    const rs = source.ruleSearch as Record<string, unknown>
    const rc = source.ruleContent as Record<string, unknown>
    expect(rs.bookList).toBe('')
    expect(rc.content).toBe('')
  })

  it('首页带路径时只取 origin', () => {
    const source = buildGeneratedSource({ name: 'x', homeUrl: 'https://demo.local/foo/bar?a=1', analyses: {} })
    expect(source.bookSourceUrl).toBe('https://demo.local')
  })
})
