/**
 * 简介标签词库（统一维护）。
 *
 * 书籍元数据、正文头部、导出书头、导出正文清洗等场景里，
 * 用来标注「简介」的中文/英文词形形色色。过去这些词散落在各文件各自的
 * 正则里、词表互不一致，导致「作品简介」「内容导读」等写法识别不到。
 * 这里集中维护一份词库，所有场景共用，新增同义词只需改这一处。
 *
 * 注意：导出的正则一律使用「非捕获组」包裹词库，避免改变使用方原有的
 * 捕获组下标（如 parseIntroFromText 依赖 m[2] 取冒号后的简介内容）。
 */

/** 所有被认作「简介」标签的词（含用户明确列举项与常见同义词）。 */
export const INTRO_LABEL_WORDS: string[] = [
  // —— 用户明确要求兼容的 ——
  '内容简介',
  '作品简介',
  '书籍简介',
  '书本简介',
  '内容导读',
  '简介',
  // —— 历史代码已支持的 ——
  '内容介绍',
  '内容提要',
  '简要介绍',
  '摘要',
  // —— 其它常见表述（尽量覆盖各种简介叫法）——
  '内容简述',
  '内容概要',
  '内容摘要',
  '简要说明',
  '内容说明',
  '小说简介',
  '图书简介',
  '著作简介',
  '故事简介',
  '作品介绍',
  '书籍介绍',
  '书本介绍',
  '故事介绍',
  '作品概述',
  '书籍概述',
  '内容概述',
  '简介介绍',
  // —— 英文写法 ——
  'introduction',
  'intro',
  'synopsis',
  'summary',
  'abstract',
  'description',
]

const escapeRegExp = (s: string): string => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')

/** 按长度降序，长词优先，避免短词（如「简介」）先命中截断长词（如「内容简介」）。 */
const SORTED_WORDS = [...INTRO_LABEL_WORDS].sort((a, b) => b.length - a.length)

/** 正则 alternation 片段（非捕获组），供需要自定义结构的场景拼接。 */
export const INTRO_LABEL_ALT = `(?:${SORTED_WORDS.map(escapeRegExp).join('|')})`

/**
 * 行首「标签：内容」结构：m[1]=标签，m[2]=冒号后的内容。
 * 用于从正文/书源头部解析简介（parseIntroFromText、stripInlineIntroHeading）。
 */
export const INTRO_KV_RE = new RegExp(`^\\s*(${INTRO_LABEL_ALT})\\s*[:：]\\s*(.*)$`, 'i')

/** 行首「标签[:：]?」前缀，用于去掉简介文本自带的标签前缀（buildExportHeader）。 */
export const INTRO_PREFIX_RE = new RegExp(`^\\s*(?:${INTRO_LABEL_ALT})\\s*[:：]?\\s*`, 'i')

/** 行首（或换行后）出现「标签：」：用于检测原文是否已自带简介段（originalTextHasIntro）。 */
export const INTRO_AT_LINE_RE = new RegExp(`(?:^|\\n)[ \\t]*(?:${INTRO_LABEL_ALT})\\s*[:：]`, 'i')

/** 独占一行的简介标题（冒号可有可无、行内无其它内容）：用于导出正文清洗。 */
export const INTRO_HEADING_RE = new RegExp(`^\\s*(?:${INTRO_LABEL_ALT})\\s*[:：]?\\s*$`, 'i')

/** 行首「标签：正文」结构（仅捕获正文，m[1]=标签后的内容）。 */
export const INTRO_INLINE_RE = new RegExp(`^\\s*(?:${INTRO_LABEL_ALT})\\s*[:：]\\s*(.*)$`, 'i')
