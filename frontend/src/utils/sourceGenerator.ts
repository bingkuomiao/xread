/**
 * 书源生成器（前端版）
 * ------------------------------------------------------------------
 * 把用户粘贴/上传的网页 HTML，用启发式规则分析出 XRead 书源草稿。
 * 浏览器原生 DOMParser 解析，无需任何第三方依赖、不联网、不改后端。
 *
 * 产物是「草稿」，字段语法对齐 docs/book-source/ 与 src/model/book_source.rs。
 * 生成后请在书源管理里用「测试书源」逐项验证并人工校正。
 */

const GOOD_HINT = /content|article|text|read|chapter|neirong|booktxt|list|item|result|book|catalog|目录|正文|内容|章节|列表/i
// 干扰容器：友链、底部、导航、评论等。这些区域常是页面里最规整的重复列表，
// 若不排除会被误当成书籍列表（典型：友情链接 li.friend-name-item）。
const BAD_HINT = /comment|related|recommend|footer|nav|menu|side|advert|ad-|friend|link|友情|友链|伙伴|广告|推荐|导航|底部|版权/i

/** 从 URL 提取主机名，用于判断列表项链接是否指向站内书籍 */
function hostOf(url: string): string {
  try { return new URL(url, location?.href).hostname } catch { return '' }
}

type El = Element
type Doc = Document

function parseHtml(html: string): Doc {
  return new DOMParser().parseFromString(html, 'text/html')
}

function tagOf(el: El | null | undefined): string {
  return el ? el.tagName.toLowerCase() : ''
}

function classesOf(el: El): string[] {
  return (el.getAttribute('class') || '').split(/\s+/).filter((c) => /^[A-Za-z][\w-]*$/.test(c))
}

/** 生成一个尽量稳定的选择器片段 */
function seg(el: El): string {
  const id = el.getAttribute('id') || ''
  if (/^[A-Za-z][\w-]*$/.test(id)) return `#${id}`
  const cls = classesOf(el)
  const tag = tagOf(el) || 'div'
  if (cls.length) return `${tag}.${cls.slice(0, 2).join('.')}`
  return tag
}

/** 生成在文档里尽量唯一的选择器 */
function uniqueSelector(doc: Doc, el: El): string {
  const base = seg(el)
  try { if (doc.querySelectorAll(base).length === 1) return base } catch { /* ignore */ }
  const cls = classesOf(el)
  const tag = tagOf(el) || 'div'
  if (cls.length) {
    for (const sel of [`${tag}.${cls[0]}`, `.${cls[0]}`]) {
      try { if (doc.querySelectorAll(sel).length === 1) return sel } catch { /* ignore */ }
    }
  }
  const parent = el.parentElement
  if (parent && tagOf(parent)) {
    const sameTag = Array.from(parent.children).filter((c) => tagOf(c) === tag)
    const idx = sameTag.indexOf(el) + 1
    return `${seg(parent)} > ${tag}:nth-of-type(${idx})`
  }
  return base
}

/**
 * 从页面脚本/inline 事件里提取真实搜索 URL。
 * 许多站点（如天下书盟）搜索框靠 JS 函数跳转，form 里没有可用 action，
 * 需从 `location='/Search/Index?searchType=All&searchKey='+...` 这类代码里还原。
 */
function extractSearchUrlFromScript(doc: Doc, pageUrl = ''): { url: string; param: string } | null {
  let origin = ''
  try { origin = new URL(pageUrl).origin } catch { /* ignore */ }

  const chunks: string[] = []
  doc.querySelectorAll('script').forEach((s) => { chunks.push(s.textContent || '') })
  doc.querySelectorAll('[onclick],[onsubmit],[onkeydown],[onkeyup]').forEach((e) => {
    for (const attr of ['onclick', 'onsubmit', 'onkeydown', 'onkeyup']) {
      const v = e.getAttribute(attr)
      if (v) chunks.push(v)
    }
  })
  // 也扫描 href 里的 javascript: 伪协议
  doc.querySelectorAll('a[href]').forEach((a) => {
    const h = a.getAttribute('href') || ''
    if (/javascript:/i.test(h)) chunks.push(h)
  })
  const blob = chunks.join('\n')

  // 匹配 location / href / url = '/path?a=b&searchKey=' + xxx
  const urlRe = /(?:location(?:\.href)?|window\.location|href\s*=|url\s*=|action\s*=)\s*['"]([^'"]*?(?:search|so|sou)[^'"]*?)['"]/gi
  const keyRe = /(searchkey|search_key|keyword|key|word|wd|q|query|searchword|searchname)/i
  let m: RegExpExecArray | null
  while ((m = urlRe.exec(blob))) {
    let u = m[1].replace(/&amp;/g, '&')
    // 提取参数名（=号后为空或紧跟 + 变量）
    const pm = u.match(/[?&]([A-Za-z_]\w*)=\s*$/)
    const param = pm ? pm[1] : ''
    if (!param || !keyRe.test(param)) continue
    // 拼成绝对 URL，并把空参数值替换为 {key}
    if (/^\//.test(u)) u = origin + u
    else if (!/^https?:/i.test(u)) u = origin + '/' + u
    u = u.replace(/([?&][A-Za-z_]\w*)=\s*$/, '$1={key}')
    return { url: u, param }
  }
  return null
}

/** 从 $item 内定位 $target，返回相对选择器 */
function relativeCss(item: El, target: El): string {
  const cls = classesOf(target)
  const tag = tagOf(target) || 'div'
  if (cls.length) {
    for (const c of cls) {
      const sel = `${tag}.${c}`
      const found = item.querySelectorAll(sel)
      if (found.length === 1 && found[0] === target) return sel
    }
  }
  const parts: string[] = []
  let cur: El | null = target
  while (cur && cur !== item && tagOf(cur)) {
    const c = classesOf(cur)
    const t = tagOf(cur) || 'div'
    parts.unshift(c.length ? `${t}.${c[0]}` : t)
    cur = cur.parentElement
  }
  if (cur !== item) return tag
  let sel = parts.join(' ')
  try {
    const all = item.querySelectorAll(sel)
    if (all.length > 1) {
      const idx = Array.from(all).indexOf(target)
      sel = `${sel}!${idx}`
    }
  } catch { /* ignore */ }
  return sel || tag
}

/** 取列表项里文本最长的有效链接 */
function pickLink(item: El): El | null {
  let best: El | null = null
  let bestLen = -1
  item.querySelectorAll('a').forEach((a) => {
    const href = a.getAttribute('href') || ''
    const text = (a.textContent || '').trim()
    if (!href || /^(javascript:|#)/i.test(href)) return
    if (text.length > bestLen) { bestLen = text.length; best = a }
  })
  return best
}

/** 结构签名：tag + class + 直接子元素 tag 序列 */
function structuralSignature(el: El): string {
  const tag = tagOf(el) || 'div'
  const cls = classesOf(el).sort().join('.')
  const childTags = Array.from(el.children).map((c) => tagOf(c)).join(',')
  return `${tag}.${cls}|${childTags}`
}

interface ListResult {
  selector: string
  container: El
  count: number
  score: number
}

/** 探测重复列表容器 */
function detectList(doc: Doc, keywordHint = /book|chapter|list|item|result|目录|章节|书/i): ListResult | null {
  // 目标站主机：列表项里指向站内书籍详情的链接越多，越可能是真书单
  const siteHost = doc.location?.hostname || ''
  const bookPathRe = /\/(book|read|novel|xiaoshuo|chapter|detail|content|view|shu)\b|\/b\d|\/list\/\d/i

  let best: ListResult | null = null
  doc.querySelectorAll('div, ul, ol, table, dl, section, main').forEach((el) => {
    const hint = `${el.getAttribute('id') || ''} ${el.getAttribute('class') || ''}`
    // 友链/导航类容器直接排除（除非它同时又明显是书单容器）
    if (BAD_HINT.test(hint) && !GOOD_HINT.test(hint)) return

    const children = Array.from(el.children)
    if (children.length < 3) return

    const groups = new Map<string, number>()
    children.forEach((c) => {
      const sig = structuralSignature(c)
      groups.set(sig, (groups.get(sig) || 0) + 1)
    })
    let topSig = ''
    let topCount = 0
    groups.forEach((n, sig) => { if (n > topCount) { topCount = n; topSig = sig } })
    if (topCount < 3) return

    const similar = children.filter((c) => structuralSignature(c) === topSig)
    const withLink = similar.filter((c) => c.querySelector('a[href]')).length
    if (withLink / similar.length < 0.5) return

    // 书链密度：含 /book/ /read/ 等详情页链接、且指向本站的条目占比
    let bookish = 0
    similar.forEach((c) => {
      const a = c.querySelector('a[href]') as HTMLAnchorElement | null
      if (!a) return
      const raw = a.getAttribute('href') || ''
      const isBookPath = bookPathRe.test(raw)
      const isSameHost = !siteHost || !raw.startsWith('http') || hostOf(raw) === siteHost
      const isExternal = /^https?:/i.test(raw) && siteHost && hostOf(raw) !== siteHost
      if (isBookPath && isSameHost) bookish += 2
      else if (isBookPath && !isExternal) bookish += 1
    })
    const bookRatio = bookish / Math.max(1, similar.length)

    const withImg = similar.filter((c) => c.querySelector('img')).length
    const first = similar[0]
    const itemTag = tagOf(first) || 'li'
    const itemCls = classesOf(first)[0] || ''
    const selector = `${uniqueSelector(doc, el)} > ${itemTag}${itemCls ? '.' + itemCls : ''}`

    let score = topCount * 10 + withImg * 4
    if (keywordHint.test(hint)) score += 60
    if (GOOD_HINT.test(hint)) score += 40
    if (topCount > 8) score += 20
    // 书链密度是最强信号：真书单远超友链/导航
    score += bookRatio * 120
    if (!best || score > best.score) best = { selector, container: el, count: topCount, score }
  })
  return best
}

/** 从列表项推断字段相对选择器 */
function detectItemFields(item: El): Record<string, string> {
  const fields: Record<string, string> = {}
  const link = pickLink(item)
  if (link) {
    const rel = relativeCss(item, link)
    fields.name = `${rel}@text`
    fields.bookUrl = `${rel}@href`
  }

  let img: El | null = null
  let imgAttr = 'src'
  const imgs = Array.from(item.querySelectorAll('img'))
  for (const i of imgs) {
    for (const attr of ['data-original', 'data-src', 'src']) {
      if (i.getAttribute(attr)) { img = i; imgAttr = attr; break }
    }
    if (img) break
  }
  if (img) fields.coverUrl = `${relativeCss(item, img)}@${imgAttr}`

  let author: El | null = null
  item.querySelectorAll('*').forEach((e) => {
    if (author) return
    const c = e.getAttribute('class') || ''
    const t = (e.textContent || '').trim()
    if ((/author|zuozhe/i.test(c) || /^作者[:：]?/.test(t)) && t && t.length < 40) author = e
  })
  if (author) fields.author = `${relativeCss(item, author)}@text##^作者[:：]?##`

  let intro: El | null = null
  let introLen = 0
  item.querySelectorAll('*').forEach((e) => {
    if (e === link) return
    const t = (e.textContent || '').trim()
    if (t.length > introLen && t.length < 200 && e.querySelectorAll('a').length === 0) {
      introLen = t.length; intro = e
    }
  })
  if (intro && introLen > 8) fields.intro = `${relativeCss(item, intro)}@text`
  return fields
}

export interface AnalysisResult {
  confidence: '高' | '中' | '低'
  notes: string[]
  rule: Record<string, unknown>
  extra?: Record<string, string>
}

/** 分析搜索页 */
export function analyzeSearchHtml(html: string, pageUrl = ''): AnalysisResult {
  const doc = parseHtml(html)
  const notes: string[] = []
  let searchUrl = ''
  let method = 'get'

  const forms = Array.from(doc.querySelectorAll('form'))
  for (const form of forms) {
    if (searchUrl) break
    const action = form.getAttribute('action') || pageUrl
    const inputs = Array.from(form.querySelectorAll('input'))
    const textInput =
      inputs.find((i) => {
        const t = (i.getAttribute('type') || 'text').toLowerCase()
        const n = i.getAttribute('name') || ''
        return ['text', 'search', ''].includes(t) && /search|key|word|wd|q|keyword|query|name/i.test(n)
      }) || inputs.find((i) => ['text', 'search', ''].includes((i.getAttribute('type') || 'text').toLowerCase()))
    if (!textInput) continue
    const param = textInput.getAttribute('name') || 'keyword'
    method = (form.getAttribute('method') || 'get').toLowerCase()
    if (method === 'post') searchUrl = `${action},{ "method": "POST", "body": "${param}={key}" }`
    else searchUrl = `${action}${action.includes('?') ? '&' : '?'}${param}={key}`
  }

  if (!searchUrl) {
    // 优先从页面脚本里还原真实搜索接口（JS 跳转型站点）
    const fromScript = extractSearchUrlFromScript(doc, pageUrl)
    if (fromScript) {
      searchUrl = fromScript.url
      notes.push(`搜索接口从页面脚本还原（参数 ${fromScript.param}），建议人工确认。`)
    } else {
      let origin = ''
      try { origin = new URL(pageUrl).origin } catch { /* ignore */ }
      searchUrl = `${origin || ''}/search?keyword={key}`
      notes.push('未找到搜索表单/脚本线索，searchUrl 为常见模式猜测，务必人工确认。')
    }
  }

  const list = detectList(doc, /result|search|book|list|item/i)
  const rule: Record<string, string> = {
    bookList: '', name: '', author: '', intro: '', kind: '',
    lastChapter: '', updateTime: '', wordCount: '', coverUrl: '', bookUrl: '',
  }
  if (list) {
    rule.bookList = list.selector
    const items = Array.from(list.container.children)
    const firstItem = items.find((e) => e.querySelector('a[href]'))
    if (firstItem) Object.assign(rule, detectItemFields(firstItem))
  }
  if (!rule.bookList) notes.push('未能识别搜索结果列表容器，bookList 需人工填写。')
  if (!rule.name) notes.push('未能识别书名选择器，name / bookUrl 需人工填写。')

  return { confidence: list ? (rule.name ? '中' : '低') : '低', notes, rule, extra: { searchUrl } }
}

/** 分析详情页 */
export function analyzeBookHtml(html: string, _pageUrl = ''): AnalysisResult {
  const doc = parseHtml(html)
  const notes: string[] = []
  const rule: Record<string, unknown> = {
    name: '', author: '', intro: '', kind: '', lastChapter: '', updateTime: '',
    coverUrl: '', wordCount: '', tocUrl: '', canReName: null,
  }

  // 目录链接：优先用文本锚点定位，避免依赖页面上重复/易变的 id（如两个 #ca_frsj）
  const toc = Array.from(doc.querySelectorAll('a[href]'))
    .find((a) => /章节目录|打开目录|目录|全部章节|开始阅读|免费试读/.test((a.textContent || '').trim()))
  if (toc) {
    const id =toc.getAttribute('id') || ''
    const cls = classesOf(toc)[0] || ''
    // id/class 若在页面重复出现则不可靠，退回按文本定位
    const idCount = id ? doc.querySelectorAll(`[id="${id}"]`).length : 0
    const clsCount = cls ? Array.from(doc.querySelectorAll('[class]')).filter((e) => classesOf(e).includes(cls)).length : 0
    if (id && idCount === 1) rule.tocUrl = `#${id}@href`
    else if (cls && clsCount === 1) rule.tocUrl = `a.${cls}@href`
    else rule.tocUrl = `text=${(toc.textContent || '').trim()}@href`
  } else {
    notes.push('未找到目录链接，tocUrl 需人工填写。')
  }

  let nameEl: El | null = doc.querySelector('h1')
  if (!nameEl) {
    const cands = Array.from(doc.querySelectorAll('[class*=title], [class*=name], [id*=title]'))
    nameEl = cands.find((e) => (e.textContent || '').trim()) || null
  }
  if (nameEl) {
    // 书名元素若含子元素（作者 span 等），用 @ownText 只取直接文本，避免混入「作者 著」；
    // 否则用 @text。
    const nameSel = uniqueSelector(doc, nameEl)
    const hasChildWithText = Array.from(nameEl.children).some((c) => (c.textContent || '').trim())
    rule.name = hasChildWithText ? `${nameSel}@ownText` : `${nameSel}@text`
  }

  // 封面：优先 class/id/父级含 cover 线索的大图，否则取页面中面积最大的
  const allImgs = Array.from(doc.querySelectorAll('img'))
  const coverImg = allImgs.find((img) => {
    const self = `${img.getAttribute('class') || ''} ${img.getAttribute('id') || ''} ${img.getAttribute('alt') || ''}`
    const par = img.parentElement
    const gp = par?.parentElement
    const around = `${self} ${par?.getAttribute('class') || ''} ${par?.getAttribute('id') || ''} ${gp?.getAttribute('class') || ''}`
    return /cover|fmimg|pic|image|封面|bookimg|c_img/i.test(around)
  }) || allImgs.slice().sort((a, b) => {
    const area = (i: El) => {
      const w = parseFloat(i.getAttribute('width') || '') || parseFloat((i.getAttribute('style') || '').match(/width:\s*(\d+)/)?.[1] || '0')
      const h = parseFloat(i.getAttribute('height') || '') || parseFloat((i.getAttribute('style') || '').match(/height:\s*(\d+)/)?.[1] || '0')
      return w * h
    }
    return area(b) - area(a)
  })[0]
  if (coverImg) {
    const coverAttr = ['data-original', 'data-src', 'src'].find((a) => coverImg.getAttribute(a)) || 'src'
    rule.coverUrl = `${uniqueSelector(doc, coverImg)}@${coverAttr}`
  }

  // 作者：先按 class/id，再从书名区里找「X 著」所在的子元素（生成选择器，而非纯文本常量）
  const authorEl = Array.from(doc.querySelectorAll('[class*=author], [id*=author]')).find((e) => (e.textContent || '').trim())
  if (authorEl) {
    rule.author = `${uniqueSelector(doc, authorEl)}@text##^作者[:：]?##`
  } else if (nameEl) {
    // 书名 h1 内常有「作者 著」的 span，用 ownText + 去掉「著」
    const child = Array.from(nameEl.children).find((c) => /著\s*$/.test((c.textContent || '').trim()))
    if (child) {
      const childSel = uniqueSelector(doc, child)
      rule.author = `${childSel}@js:result.replace('著','').trim()`
    }
  }
  // 仍未找到：从全文「作者：X」文本兜底
  if (!rule.author) {
    const m = (doc.body?.textContent || '').match(/作者[:：]\s*([\u4e00-\u9fa5A-Za-z·]{2,12})/)
    if (m) {
      const holder = Array.from(doc.querySelectorAll('span,div,em')).find((e) => {
        const t = (e.textContent || '').trim()
        return t.length < 30 && t.includes(m[1])
      })
      rule.author = holder ? `${uniqueSelector(doc, holder)}@text##^作者[:：]?##` : m[1]
    }
  }

  // 简介：优先语义 class，否则取正文区里长度适中的长文本 div
  const introEl = Array.from(doc.querySelectorAll('[class*=intro], [class*=desc], [id*=intro], [id*=desc]')).find((e) => (e.textContent || '').trim().length > 10)
    || Array.from(doc.querySelectorAll('div,p')).find((e) => {
      const t = (e.textContent || '').trim()
      return t.length >= 30 && t.length < 500 && e.querySelectorAll('a').length <= 1
    })
  if (introEl) rule.intro = `${uniqueSelector(doc, introEl)}@text`

  return { confidence: toc && nameEl ? '中' : '低', notes, rule }
}

/** 分析目录页 */
export function analyzeTocHtml(html: string, _pageUrl = ''): AnalysisResult {
  const doc = parseHtml(html)
  const notes: string[] = []
  let chapterList = ''
  let chapterName = ''
  let chapterUrl = ''
  let nextTocUrl = ''

  const list = detectList(doc, /chapter|目录|章节|list|catalog|dir/i)
  if (list) {
    // 统计有链接条目的占比：若容器里有大量无链接的分组标题（如「正文」「第一卷」），
    // 直接用 <a> 作为章节列表，避免把分组标题当成一章（name 空、url 退化成 base）。
    const items = Array.from(list.container.children)
    const linked = items.filter((e) => e.querySelector('a[href]'))
    const linkRatio = linked.length / Math.max(1, items.length)
    // 只要存在无链接的分组标题行，就改用 <a> 列表跳过它（哪怕只占极少数）
    if (linkRatio < 1 && linked.length >= 3) {
      const sample = linked[0].querySelector('a[href]') as HTMLAnchorElement
      const parent = sample?.parentElement
      const ptag = parent ? tagOf(parent) : 'li'
      chapterList = `${ptag} a`
      chapterName = 'text'
      chapterUrl = 'href'
      notes.push('目录含分组标题，已改用链接作为章节列表以跳过标题行。')
    } else {
      chapterList = list.selector
      const firstItem = linked[0]
      if (firstItem) {
        const link = pickLink(firstItem)
        if (link) {
          const rel = relativeCss(firstItem, link)
          chapterName = `${rel}@text`
          chapterUrl = `${rel}@href`
        }
      }
    }
  } else {
    const cands = Array.from(doc.querySelectorAll('a[href]')).filter((a) => /第.{1,8}[章节回部集篇]|Chapter|^\d+$/i.test((a.textContent || '').trim()))
    if (cands.length >= 3) {
      const first = cands[0]
      const parent = first.parentElement
      const ptag = parent ? tagOf(parent) || 'li' : 'li'
      const pcls = parent ? classesOf(parent)[0] || '' : ''
      chapterList = `${ptag}${pcls ? '.' + pcls : ''} a`
      chapterName = 'text'
      chapterUrl = 'href'
    }
  }

  const next = Array.from(doc.querySelectorAll('a[href]')).find((a) => /下一页|下页|next/i.test((a.textContent || '').trim()))
  if (next) {
    const cls = classesOf(next)[0]
    nextTocUrl = `${cls ? 'a.' + cls : 'a'}@href`
  }
  if (!chapterList) notes.push('未能识别章节列表，chapterList 需人工填写。')

  const rule: Record<string, unknown> = {
    chapterList, chapterName, chapterUrl, nextTocUrl,
    preUpdateJs: '', init: '', formatJs: '', isVolume: '', isVip: '', isPay: '', updateTime: '',
  }
  return { confidence: chapterList ? '中' : '低', notes, rule }
}

/** 分析正文页 */
export function analyzeContentHtml(html: string, _pageUrl = ''): AnalysisResult {
  const doc = parseHtml(html)
  const notes: string[] = []
  // 移除干扰节点
  doc.querySelectorAll('script, style, noscript, nav, footer, header').forEach((e) => e.remove())

  let best: El | null = null
  let bestScore = -Infinity
  doc.querySelectorAll('div, article, section, main, td').forEach((el) => {
    const hint = `${el.getAttribute('id') || ''} ${el.getAttribute('class') || ''}`
    if (BAD_HINT.test(hint) && !GOOD_HINT.test(hint)) return
    const text = (el.textContent || '').trim()
    if (text.length < 120) return
    let linkLen = 0
    el.querySelectorAll('a').forEach((a) => { linkLen += (a.textContent || '').trim().length })
    if (linkLen > text.length * 0.35) return
    const pCount = el.querySelectorAll('p').length
    let score = text.length - linkLen * 2 + pCount * 40
    if (GOOD_HINT.test(hint)) score += 250
    if (/content|article|text|read|chapter|neirong|booktxt|正文/i.test(hint)) score += 200
    if (/comment|related|recommend|footer|nav|menu/i.test(hint)) score -= 400
    if (score > bestScore) { bestScore = score; best = el }
  })

  const content = best ? `${uniqueSelector(doc, best)}@html` : ''
  if (!content) notes.push('未能识别正文容器，ruleContent.content 需人工填写。')

  const next = Array.from(doc.querySelectorAll('a[href]')).find((a) => /下一页|下章|next/i.test((a.textContent || '').trim()))
  const nextContentUrl = next ? `${classesOf(next)[0] ? 'a.' + classesOf(next)[0] : 'a'}@href` : ''

  const rule: Record<string, unknown> = {
    content,
    title: '',
    nextContentUrl,
    webJs: '',
    sourceRegex: '',
    replaceRegex: best ? '##<br\\s*\\/?>##\\n##</p>##\\n##<[^>]+>##' : '',
    imageStyle: '',
    imageDecode: '',
    payAction: '',
  }
  return { confidence: content ? '中' : '低', notes, rule }
}

/** 从首页 HTML 推断站点名 */
export function inferSiteName(html: string, fallbackUrl = ''): string {
  const doc = parseHtml(html)
  const title = (doc.querySelector('title')?.textContent || '').trim()
  const name = title.split(/[-_|—–]/)[0].trim()
  if (name) return name.slice(0, 40)
  try { return new URL(fallbackUrl || location.href).hostname.replace(/^www\./, '') } catch { return '自定义书源' }
}

/** 拼装完整书源对象 */
export function buildGeneratedSource(opts: {
  name: string
  homeUrl: string
  group?: string
  analyses: {
    search?: AnalysisResult
    book?: AnalysisResult
    toc?: AnalysisResult
    content?: AnalysisResult
  }
}): Record<string, unknown> {
  const { name, homeUrl, group = '', analyses } = opts
  let origin = ''
  try { origin = new URL(homeUrl).origin } catch { origin = homeUrl }

  const searchRule = (analyses.search?.rule || {}) as Record<string, unknown>
  const notes: string[] = []
  for (const [k, a] of Object.entries(analyses)) {
    if (a && a.notes) a.notes.forEach((n) => notes.push(`[${k}] ${n}`))
  }

  return {
    bookSourceName: name || '待命名书源',
    bookSourceGroup: group,
    bookSourceUrl: origin,
    bookSourceType: 0,
    enabled: true,
    enabledExplore: false,
    customOrder: 0,
    weight: 0,
    concurrentRate: '',
    header: '',
    jsLib: '',
    loginUrl: '',
    loginUi: '',
    loginCheckJs: '',
    coverDecodeJs: '',
    lastUpdateTime: Date.now(),
    exploreUrl: '',
    exploreScreen: '',
    ruleExplore: {
      bookList: '', name: '', author: '', intro: '', kind: '',
      lastChapter: '', updateTime: '', wordCount: '', coverUrl: '', bookUrl: '',
    },
    searchUrl: (analyses.search?.extra?.searchUrl) || `${origin}/search?keyword={key}`,
    ruleSearch: Object.assign({
      checkKeyWord: '', bookList: '', name: '', author: '', intro: '', kind: '',
      lastChapter: '', updateTime: '', wordCount: '', coverUrl: '', bookUrl: '',
    }, searchRule),
    ruleBookInfo: Object.assign({
      name: '', author: '', intro: '', kind: '', lastChapter: '', updateTime: '',
      coverUrl: '', wordCount: '', tocUrl: '', canReName: null,
    }, analyses.book?.rule || {}),
    ruleToc: Object.assign({
      chapterList: '', chapterName: '', chapterUrl: '', preUpdateJs: '', init: '',
      formatJs: '', isVolume: '', isVip: '', isPay: '', nextTocUrl: '', updateTime: '',
    }, analyses.toc?.rule || {}),
    ruleContent: Object.assign({
      content: '', title: '', nextContentUrl: '', webJs: '', sourceRegex: '',
      replaceRegex: '', imageStyle: '', imageDecode: '', payAction: '',
    }, analyses.content?.rule || {}),
    ruleReview: null,
    bookSourceComment: [
      '本文件由 XRead 书源生成器产出，规则为启发式草稿，导入前请逐项校正。',
      ...notes,
    ].join('\n'),
    variableComment: '',
    respondTime: 10000,
    loadWithBaseUrl: false,
    singleUrl: false,
  }
}

/** 判断文本是否像 HTML（供粘贴框提示） */
export function looksLikeHtml(text: string): boolean {
  return /<(!doctype|html|body|div|ul|li|a\b|h[1-6]\b)/i.test(text.slice(0, 2000))
}
