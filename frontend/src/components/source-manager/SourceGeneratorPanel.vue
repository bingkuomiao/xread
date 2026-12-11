<template>
  <Transition name="fade">
    <div v-if="visible" class="gen-backdrop" @click.self="$emit('close')">
      <section class="gen-panel">
        <!-- 与书源检测管理页 .source-manager-header 完全同款：标题 + 副标题 + 右上关闭 -->
        <header class="gen-header">
          <div class="title-block">
            <h2>书源生成</h2>
            <p>粘贴或上传网页 HTML，自动分析生成 XRead 书源草稿</p>
          </div>
          <div class="header-actions">
            <button class="icon-btn close-btn" type="button" title="关闭" @click="$emit('close')">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                <path d="M18 6 6 18M6 6l12 12" />
              </svg>
            </button>
          </div>
        </header>

        <div class="gen-body">
          <!-- 使用说明与检测管理页 .hint 同款：灰色小字说明，无高亮背景框 -->
          <p class="gen-notice">
            浏览器无法直接抓取任意网站（跨域限制），请在浏览器打开目标站点，把页面
            <b>另存为 HTML</b> 或<b>全选复制网页内容</b>后粘贴到下方对应输入框。生成的是
            <b>规则草稿</b>，导入后请用「测试书源」逐项验证并校正。
          </p>

          <div class="gen-fields">
            <label class="gen-field">
              <span>书源名称</span>
              <input v-model="sourceName" type="text" placeholder="留空自动从首页推断" />
            </label>
            <label class="gen-field">
              <span>站点域名</span>
              <input v-model="homeUrl" type="text" placeholder="https://www.example.com" />
            </label>
            <label class="gen-field">
              <span>分组（可选）</span>
              <input v-model="group" type="text" placeholder="如：我的书源" />
            </label>
          </div>

          <div class="gen-pages">
            <div v-for="page in pages" :key="page.key" class="gen-page">
              <div class="gen-page-head">
                <span class="gen-page-title">{{ page.label }}</span>
                <span v-if="htmls[page.key]" class="gen-page-size">{{ formatSize(htmls[page.key]) }}</span>
                <label class="gen-upload">
                  上传 HTML
                  <input type="file" accept=".html,.htm,.txt" @change="onFile($event, page.key)" />
                </label>
                <button v-if="htmls[page.key]" class="gen-mini" type="button" @click="htmls[page.key] = ''">清空</button>
              </div>
              <textarea
                v-model="htmls[page.key]"
                class="gen-textarea"
                rows="3"
                :placeholder="page.placeholder"
              ></textarea>
              <div v-if="htmls[page.key] && !looksLikeHtml(htmls[page.key])" class="gen-warn">
                这段内容看起来不像 HTML，分析可能失败。
              </div>
            </div>
          </div>

          <div class="gen-actions">
            <button class="gen-btn primary" type="button" :disabled="generating || !canGenerate" @click="generate">
              {{ generating ? '分析中...' : '生成书源' }}
            </button>
            <button class="gen-btn" type="button" :disabled="!result" @click="reset">重置</button>
            <span v-if="!canGenerate" class="gen-hint">至少提供一个页面的 HTML</span>
          </div>

          <div v-if="result" class="gen-result">
            <div class="gen-result-head">
              <span>生成结果</span>
              <span class="gen-confidence" :class="`conf-${overallConfidence}`">
                置信度：{{ overallConfidence }}
              </span>
            </div>
            <div v-if="allNotes.length" class="gen-notes">
              <div v-for="(n, i) in allNotes" :key="i" class="gen-note">· {{ n }}</div>
            </div>
            <textarea v-model="resultJson" class="gen-json" spellcheck="false"></textarea>
            <div class="gen-result-actions">
              <button class="gen-btn" type="button" @click="copyResult">复制 JSON</button>
              <button class="gen-btn primary" type="button" :disabled="jsonError" @click="importResult">
                导入到书源库
              </button>
              <span v-if="jsonError" class="gen-err">JSON 格式有误，请检查编辑内容</span>
              <span v-else-if="imported" class="gen-ok">已导入 ✓</span>
            </div>
          </div>
        </div>
      </section>
    </div>
  </Transition>
</template>

<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'
import {
  analyzeSearchHtml,
  analyzeBookHtml,
  analyzeTocHtml,
  analyzeContentHtml,
  buildGeneratedSource,
  inferSiteName,
  looksLikeHtml,
  type AnalysisResult,
} from '../../utils/sourceGenerator'
import { useAppStore } from '../../stores/app'

const appStore = useAppStore()

defineProps<{ visible: boolean }>()
const emit = defineEmits<{
  close: []
  import: [source: Record<string, unknown>]
}>()

type PageKey = 'search' | 'book' | 'toc' | 'content'
const pages: { key: PageKey; label: string; placeholder: string }[] = [
  { key: 'search', label: '搜索结果页', placeholder: '粘贴搜索结果页的 HTML（用一个能搜出结果的关键词页面）' },
  { key: 'book', label: '书籍详情页', placeholder: '粘贴某本书详情页的 HTML（含目录链接、封面、简介）' },
  { key: 'toc', label: '目录页', placeholder: '粘贴章节目录页的 HTML（含章节链接列表）' },
  { key: 'content', label: '正文页', placeholder: '粘贴某一章正文页的 HTML（含正文内容）' },
]

const sourceName = ref('')
const homeUrl = ref('')
const group = ref('')
const htmls = reactive<Record<PageKey, string>>({ search: '', book: '', toc: '', content: '' })
const generating = ref(false)
const result = ref<Record<string, unknown> | null>(null)
const resultJson = ref('')
const imported = ref(false)

const canGenerate = computed(() => Object.values(htmls).some((h) => h.trim()))
const jsonError = computed(() => {
  if (!resultJson.value.trim()) return true
  try {
    const v = JSON.parse(resultJson.value)
    return !Array.isArray(v) || v.length === 0
  } catch { return true }
})

const analyses = reactive<{ search?: AnalysisResult; book?: AnalysisResult; toc?: AnalysisResult; content?: AnalysisResult }>({})
const allNotes = computed(() => {
  const out: string[] = []
  for (const [k, a] of Object.entries(analyses)) {
    if (a && a.notes) a.notes.forEach((n) => out.push(`[${k}] ${n}`))
  }
  return out
})
const overallConfidence = computed(() => {
  const list = Object.values(analyses).filter(Boolean).map((a) => (a as AnalysisResult).confidence)
  if (!list.length) return '低'
  if (list.every((c) => c === '高')) return '高'
  if (list.includes('低')) return '低'
  return '中'
})

function formatSize(html: string) {
  const n = new Blob([html]).size
  return n > 1024 * 1024 ? `${(n / 1024 / 1024).toFixed(1)}MB` : `${Math.ceil(n / 1024)}KB`
}

function onFile(e: Event, key: PageKey) {
  const input = e.target as HTMLInputElement
  const file = input.files?.[0]
  if (!file) return
  const reader = new FileReader()
  reader.onload = () => { htmls[key] = String(reader.result || '') }
  reader.onerror = () => appStore.showToast('读取文件失败', 'error')
  reader.readAsText(file, 'UTF-8')
  input.value = ''
}

function generate() {
  if (!canGenerate.value) return
  generating.value = true
  imported.value = false
  try {
    for (const k of Object.keys(analyses) as PageKey[]) delete analyses[k]
    const baseUrl = homeUrl.value.trim()

    if (htmls.search.trim()) analyses.search = analyzeSearchHtml(htmls.search, baseUrl)
    if (htmls.book.trim()) analyses.book = analyzeBookHtml(htmls.book, baseUrl)
    if (htmls.toc.trim()) analyses.toc = analyzeTocHtml(htmls.toc, baseUrl)
    if (htmls.content.trim()) analyses.content = analyzeContentHtml(htmls.content, baseUrl)

    let name = sourceName.value.trim()
    if (!name) {
      // 优先从详情页推断，其次首页；这里用已提供的任一段 HTML 推断
      const forName = htmls.book || htmls.search || htmls.toc || htmls.content
      name = forName ? inferSiteName(forName, baseUrl) : '自定义书源'
      sourceName.value = name
    }

    const source = buildGeneratedSource({ name, homeUrl: baseUrl, group: group.value.trim(), analyses })
    result.value = source
    resultJson.value = JSON.stringify([source], null, 2)
    appStore.showToast('书源草稿已生成，请核对后导入', 'success')
  } catch (e) {
    appStore.showToast((e as Error).message || '生成失败', 'error')
  } finally {
    generating.value = false
  }
}

function reset() {
  result.value = null
  resultJson.value = ''
  imported.value = false
  for (const k of Object.keys(analyses) as PageKey[]) delete analyses[k]
}

async function copyResult() {
  try {
    await navigator.clipboard.writeText(resultJson.value)
    appStore.showToast('已复制 JSON', 'success')
  } catch {
    appStore.showToast('复制失败，请手动选择文本复制', 'warning')
  }
}

function importResult() {
  if (jsonError.value) return
  try {
    const arr = JSON.parse(resultJson.value)
    emit('import', Array.isArray(arr) ? arr[0] : arr)
    imported.value = true
  } catch {
    appStore.showToast('JSON 格式有误', 'error')
  }
}

watch(() => htmls, () => { imported.value = false }, { deep: true })
</script>

<style scoped>
.gen-backdrop {
  position: fixed;
  inset: 0;
  z-index: 2000;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 20px;
  background: rgba(0, 0, 0, 0.5);
  backdrop-filter: blur(4px);
  -webkit-backdrop-filter: blur(4px);
}

/* 外壳与书源检测管理弹窗 .compat-modal 完全同款 */
.gen-panel {
  width: min(920px, 100%);
  max-height: min(88vh, calc(var(--app-height, 100dvh) - 32px));
  display: flex;
  flex-direction: column;
  border-radius: var(--radius-xl, 16px);
  background: var(--color-bg-elevated);
  box-shadow: var(--shadow-xl);
  overflow: hidden;
}

/* 标题栏与 SourceManagerHeader.vue / 检测管理页 .source-manager-header 完全同款 */
.gen-header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
  padding: var(--space-5) var(--space-6);
  border-bottom: 1px solid var(--color-border-light);
  background: var(--color-bg-elevated);
  flex-shrink: 0;
}
.title-block { min-width: 0; }
.title-block h2 { margin: 0; font-size: var(--text-lg); font-weight: 700; }
.title-block p { margin: 6px 0 0; font-size: 13px; color: var(--color-text-tertiary); }
.header-actions { display: flex; gap: var(--space-2); }

.icon-btn {
  width: 36px; height: 36px; flex-shrink: 0;
  display: flex; align-items: center; justify-content: center;
  border: 1px solid var(--color-border);
  border-radius: var(--radius-md);
  background: transparent; color: var(--color-text-secondary);
  cursor: pointer; transition: all var(--duration-fast);
}
.icon-btn svg { width: 18px; height: 18px; }
.icon-btn:hover { background: var(--color-bg-hover); }

/* 使用说明与检测管理页 .hint 完全同款：灰色小字，无高亮背景框 */
.gen-notice {
  margin: 0 0 var(--space-4);
  font-size: 12px;
  line-height: 1.6;
  color: var(--color-text-tertiary);
}
.gen-notice b { color: var(--color-text-secondary); font-weight: 600; }

.gen-body { padding: var(--space-5) var(--space-6); overflow-y: auto; }

.gen-fields {
  display: grid;
  grid-template-columns: repeat(3, 1fr);
  gap: 10px;
  margin-bottom: 14px;
}
.gen-field { display: flex; flex-direction: column; gap: 5px; font-size: 12px; color: var(--color-text-secondary); }
.gen-field input,
.gen-textarea,
.gen-json {
  width: 100%;
  box-sizing: border-box;
  border: 1px solid var(--color-border);
  border-radius: var(--radius-md);
  background: var(--color-bg, #fff);
  color: var(--color-text, #222);
  padding: 8px 10px;
  font-size: 13px;
  font-family: inherit;
}
.gen-field input:focus,
.gen-textarea:focus,
.gen-json:focus { outline: none; border-color: var(--color-primary); }

.gen-pages { display: grid; grid-template-columns: 1fr 1fr; gap: 12px; }
.gen-page {
  border: 1px solid var(--color-border-light);
  border-radius: var(--radius-md);
  padding: 10px;
}
.gen-page-head { display: flex; align-items: center; gap: 8px; margin-bottom: 6px; }
.gen-page-title { font-size: 13px; font-weight: 600; flex: 1; }
.gen-page-size { font-size: 11px; color: var(--color-text-tertiary); }
.gen-upload {
  position: relative;
  font-size: 11px;
  padding: 6px 12px;
  border: 1px solid var(--color-primary);
  border-radius: var(--radius-md);
  cursor: pointer;
  background: var(--color-primary);
  color: #fff;
  display: inline-flex;
  align-items: center;
  justify-content: center;
}
.gen-upload:hover { filter: brightness(1.06); }
.gen-upload input { position: absolute; inset: 0; opacity: 0; cursor: pointer; }
.gen-mini {
  font-size: 11px;
  border: none; background: transparent;
  color: var(--color-text-tertiary); cursor: pointer;
}
.gen-textarea { width: 100%; resize: vertical; font-family: ui-monospace, monospace; font-size: 11px; }
.gen-warn { margin-top: 4px; font-size: 11px; color: var(--color-warning, #d48806); }

.gen-actions { display: flex; align-items: center; gap: 10px; margin-top: 14px; }
.gen-btn {
  min-height: 34px; padding: 7px 14px;
  border: 1px solid var(--color-border);
  border-radius: var(--radius-md);
  background: transparent; color: var(--color-text);
  font-size: 13px; cursor: pointer;
}
.gen-btn.primary { background: var(--color-primary); border-color: var(--color-primary); color: #fff; }
.gen-btn:disabled { opacity: 0.5; cursor: not-allowed; }
.gen-hint { font-size: 12px; color: var(--color-text-tertiary); }

.gen-result { margin-top: 16px; border-top: 1px solid var(--color-border-light); padding-top: 14px; }
.gen-result-head { display: flex; align-items: center; justify-content: space-between; font-size: 13px; font-weight: 600; margin-bottom: 8px; }
.gen-confidence { font-size: 12px; font-weight: 500; padding: 2px 8px; border-radius: 10px; }
.conf-高 { color: #389e0d; background: rgba(56, 158, 13, 0.1); }
.conf-中 { color: #d48806; background: rgba(212, 136, 6, 0.1); }
.conf-低 { color: var(--color-danger); background: rgba(245, 34, 45, 0.1); }
.gen-notes { margin-bottom: 8px; }
.gen-note { font-size: 11px; color: var(--color-text-tertiary); line-height: 1.6; }
.gen-json { width: 100%; height: 180px; resize: vertical; font-family: ui-monospace, monospace; font-size: 11px; line-height: 1.5; }
.gen-result-actions { display: flex; align-items: center; gap: 8px; margin-top: 10px; }
.gen-err { font-size: 12px; color: var(--color-danger); }
.gen-ok { font-size: 12px; color: #389e0d; }

@media (max-width: 640px) {
  .gen-fields, .gen-pages { grid-template-columns: 1fr; }
  .gen-panel { max-height: 94vh; }
}
</style>
