<template>
  <div class="search-results">
    <div class="search-header">
      <h2>
        搜索 "{{ searchKey }}"
        <span v-if="isSearching" class="searching-indicator">
          <span class="dot-pulse"></span>
          {{ appStore.exactMatch ? '精确搜索中...' : '搜索中...' }}
        </span>
        <span v-else class="result-count">
          ({{ displayResults.length }} 个结果<template v-if="!appStore.exactMatch && exactMatchCount > 0">，{{ exactMatchCount }} 个匹配</template><template v-else-if="appStore.exactMatch">，已精确匹配</template>)
        </span>
      </h2>
      <button class="back-btn" @click="$emit('back')">
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" width="18" height="18">
          <path d="M18 6 6 18M6 6l12 12" />
        </svg>
        返回书架
      </button>
    </div>

    <div class="search-filters">
      <div class="filter-tabs" role="tablist" aria-label="搜索范围">
        <button
          type="button"
          class="filter-tab"
          :class="{ active: searchScope === 'all' }"
          @click="setSearchScope('all')"
        >
          全部书源
        </button>
        <button
          type="button"
          class="filter-tab"
          :class="{ active: searchScope === 'group' }"
          @click="setSearchScope('group')"
        >
          按分组
        </button>
        <button
          type="button"
          class="filter-tab"
          :class="{ active: searchScope === 'source' }"
          @click="setSearchScope('source')"
        >
          单个书源
        </button>
      </div>

      <div v-if="searchScope === 'group'" class="filter-select-wrap">
        <select v-model="selectedGroup" class="filter-select" @change="shelfStore.pinSearchSource()">
          <option v-for="group in sourceGroups" :key="group" :value="group">
            {{ group }}
          </option>
        </select>
      </div>

      <div v-else-if="searchScope === 'source'" class="filter-select-wrap">
        <select v-model="selectedSourceUrl" class="filter-select" @change="shelfStore.pinSearchSource()">
          <option v-for="source in sourceOptions" :key="source.bookSourceUrl" :value="source.bookSourceUrl">
            {{ source.bookSourceName }}
          </option>
        </select>
      </div>
    </div>

    <BookGrid
      :books="displayResults"
      :is-search="true"
      :loading="isSearching && displayResults.length === 0"
      empty-text="未找到相关书籍"
      @click="handleBookClick"
      @info="handleBookInfo"
      @addToShelf="handleAddToShelf"
    />

    <BookDetailModal
      v-model="showBookDetail"
      :book="selectedBook"
    />
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { useBookshelfStore } from '../stores/bookshelf'
import { useReaderStore } from '../stores/reader'
import { useAppStore } from '../stores/app'
import { useSourceStore } from '../stores/source'
import { getExploreDefaultSourceUrl } from '../stores/explore'
import { searchBookMultiSSE } from '../api/search'
import { sanitizeBooks } from '../utils/cleanText'
import { unifySearchCovers } from '../utils/searchCover'
import BookGrid from './BookGrid.vue'
import BookDetailModal from './BookDetailModal.vue'
import type { Book, SearchBook } from '../types'

import { storeToRefs } from 'pinia'

const router = useRouter()
const shelfStore = useBookshelfStore()
const readerStore = useReaderStore()
const appStore = useAppStore()
const sourceStore = useSourceStore()

const {
  searchKey,
  searchResults: results,
  isSearching,
  searchScope,
  searchCategory,
  searchGroup: selectedGroup,
  searchSourceUrl: selectedSourceUrl,
} = storeToRefs(shelfStore)

let eventSource: EventSource | null = null
const showBookDetail = ref(false)
const selectedBook = ref<Book | SearchBook | null>(null)

const sourceByUrl = computed(() => {
  return new Map(sourceStore.sources.map((source) => [source.bookSourceUrl, source]))
})

const sourceGroups = computed(() => {
  const groups = new Set<string>()
  for (const source of sourceStore.sources) {
    const parts = (source.bookSourceGroup || '')
      .split(/[;,，；、|/]/)
      .map((item) => item.trim())
      .filter(Boolean)
    for (const group of parts) {
      groups.add(group)
    }
  }
  return Array.from(groups).sort((a, b) => a.localeCompare(b, 'zh-Hans-CN'))
})

const sourceOptions = computed(() => {
  return [...sourceStore.sources]
    .filter((source) => source.enabled !== false)
    .sort((a, b) => {
      const orderDiff = (a.customOrder ?? 0) - (b.customOrder ?? 0)
      if (orderDiff !== 0) return orderDiff
      return a.bookSourceName.localeCompare(b.bookSourceName, 'zh-Hans-CN')
    })
})

const displayResults = computed<SearchBook[]>(() => {
  // 过滤书源解析失败产生的无效结果：书名或链接为空时既无法阅读也无法加入书架。
  // 这类脏数据的 bookUrl 也为空，导致列表 key（origin::bookUrl）全部相同，
  // TransitionGroup 因此出现「0 结果却仍残留一堆无书名卡片」的渲染异常。
  let list = results.value
    .filter((book) => !!(book.name || '').trim() && !!(book.bookUrl || '').trim())
    .map((book) => {
      const source = sourceByUrl.value.get(book.origin)
      return {
        ...book,
        originName: book.originName || source?.bookSourceName || book.origin,
        originGroup: book.originGroup || source?.bookSourceGroup,
      }
    })

  // 精确匹配：仅保留书名（或作者）与关键词完全一致（忽略大小写与首尾空白）的条目。
  // 开关为全局设置（stores/app 的 exactMatch），在「设置 → 搜索管理」中控制。
  if (appStore.exactMatch) {
    const keyword = plainKeyword(searchKey.value || '').toLowerCase()
    if (keyword) {
      list = list.filter((book) => {
        const name = (book.name || '').trim().toLowerCase()
        const author = (book.author || '').trim().toLowerCase()
        return name === keyword || author === keyword
      })
    }
  }

  // 同一本书的多个书源结果封面质量不一：有的缺封面、有的抓错图（串成别的书）。
  // 统一为组内第一个有效封面（列表已按相关性排序，质量高的书源在前），避免占位/错图。
  return unifySearchCovers(list)
})

/** 去掉搜索模式前缀（x:/m:/t:/d:），得到用户真正输入的关键词。 */
function plainKeyword(raw: string) {
  return raw.replace(/^[xmtdXMTD][:：]\s*/, '').trim()
}

/**
 * 相关性评分：精确命中优先，其次前缀、包含、作者匹配，最后才看简介/分类。
 * 同分时书名更短者优先，避免《XX之剑来传》压过《剑来》。
 */
function relevanceScore(book: SearchBook, keyword: string) {
  if (!keyword) return 0
  const name = (book.name || '').trim()
  const author = (book.author || '').trim()
  const lowerName = name.toLowerCase()
  const lowerAuthor = author.toLowerCase()
  const kw = keyword.toLowerCase()

  let score = 0
  if (lowerName === kw) score = 100
  else if (lowerName.startsWith(kw)) score = 80
  else if (lowerName.includes(kw)) score = 60
  else if (lowerAuthor === kw) score = 55
  else if (lowerAuthor.includes(kw)) score = 50
  else {
    const haystack = `${book.intro || ''}${book.kind || ''}`.toLowerCase()
    if (haystack.includes(kw)) score = 20
  }

  // 书名长度做微小加成：同样命中时短书名更精确（最多 5 分）
  if (score > 0) score += Math.max(0, 5 - Math.floor(name.length / 4))
  return score
}

/** 按相关性就地重排，保证精确结果始终浮在最前面。 */
function sortByRelevance(list: SearchBook[], rawKeyword: string): SearchBook[] {
  const keyword = plainKeyword(rawKeyword)
  if (!keyword) return list
  return [...list].sort((a, b) => {
    const diff = relevanceScore(b, keyword) - relevanceScore(a, keyword)
    if (diff !== 0) return diff
    return (a.name || '').length - (b.name || '').length
  })
}

/** 顶部统计：书名或作者真正命中关键词的条数。 */
const exactMatchCount = computed(() => {
  const keyword = plainKeyword(searchKey.value || '').toLowerCase()
  if (!keyword) return 0
  return displayResults.value.filter((book) => {
    const name = (book.name || '').toLowerCase()
    const author = (book.author || '').toLowerCase()
    return name.includes(keyword) || author.includes(keyword)
  }).length
})

function closeEventSource() {
  if (eventSource) {
    eventSource.close()
    eventSource = null
  }
}

function setSearchScope(scope: 'all' | 'group' | 'source') {
  searchScope.value = scope
  shelfStore.pinSearchSource()
}

function ensureSearchSelection() {
  if (searchScope.value === 'group') {
    const selectedGroupStillValid = selectedGroup.value && sourceGroups.value.includes(selectedGroup.value)
    if (!selectedGroupStillValid && sourceGroups.value.length > 0) {
      selectedGroup.value = sourceGroups.value[0]
    }
  }
  if (searchScope.value === 'source') {
    const selectedSourceStillValid = sourceOptions.value.some((source) => source.bookSourceUrl === selectedSourceUrl.value)
    if (!selectedSourceStillValid && sourceOptions.value.length > 0) {
      // 单书源搜索的默认书源与发现页默认书源保持一致：
      // 优先采用发现页默认源（若仍在可用列表中），否则回退到排序第一个。
      // 用 URL 比对而非直接赋值，确保下拉框绑定的是列表中真实存在的选项。
      const exploreDefault = getExploreDefaultSourceUrl()
      const exploreDefaultStillValid = exploreDefault &&
        sourceOptions.value.some((source) => source.bookSourceUrl === exploreDefault)
      selectedSourceUrl.value = exploreDefaultStillValid
        ? exploreDefault
        : sourceOptions.value[0].bookSourceUrl
    }
  }
}

function doSearch(rawKey: string) {
  closeEventSource()

  if (searchScope.value === 'group' && !selectedGroup.value) {
    shelfStore.searchResults = []
    shelfStore.isSearching = false
    return
  }

  if (searchScope.value === 'source' && !selectedSourceUrl.value) {
    shelfStore.searchResults = []
    shelfStore.isSearching = false
    return
  }

  // 搜索分类下拉已改为书架用户自定义分组（与横向分类同源），仅作 UI 标记。
  // 旧版 novel/manga/audio/skit → x:/m:/t:/d: 的自动前缀已废弃：这些前缀在
  // 下发书源与相关性排序时都会被 plainKeyword 剥离，本就不影响检索，故不再自动生成。
  // 用户仍可手动输入 x:/m:/t:/d: 前缀，plainKeyword 会照常识别。
  const finalKey = rawKey.trim()

  shelfStore.searchResults = []
  shelfStore.isSearching = true

  // x:/m:/t:/d: 是 XRead 前端的内部分类标记，后端与书源都不识别它。
  // 若把前缀原样下发，书源的 {{key}} 会把它拼进真实搜索 URL（如
  // searchkey=x:甲木仙经），部分站点把它当无效查询而返回空/默认榜单，导致搜不到书。
  // 分类只决定前端 UI 与搜索范围（searchScope），不参与书源检索，故下发前剥离前缀。
  // 精确匹配 + 多源搜索时，后端默认 search_size=50 会在前 24 个源凑满 50 条后
  // 触发 stop_adding（book.rs），后续含精确命中结果的书源根本不会被派发搜索，
  // 表现为「单源能搜到、全源搜不到」。传足够大的 searchSize（覆盖所有启用书源
  // 的结果条数）让后端搜完所有源；单书源模式只有一个源，无需放大。
  const needsFullScan = appStore.exactMatch && searchScope.value !== 'source'
  eventSource = searchBookMultiSSE({
    key: plainKeyword(finalKey),
    concurrentCount: 24,
    searchSize: needsFullScan
      ? Math.max(500, sourceOptions.value.length * 30)
      : undefined,
    bookSourceGroup: searchScope.value === 'group' ? selectedGroup.value : undefined,
    bookSourceUrl: searchScope.value === 'source' ? selectedSourceUrl.value : undefined,
  })

  const keywordForSort = finalKey

  eventSource.onmessage = (event) => {
    try {
      const data = JSON.parse(event.data)
      if (data.data && Array.isArray(data.data)) {
        const existing = new Set(shelfStore.searchResults.map((r) => `${r.origin}::${r.bookUrl}`))
        const newBooks = sanitizeBooks(
          (data.data as SearchBook[]).filter((b) => !existing.has(`${b.origin}::${b.bookUrl}`)),
        )
        // 每收到一批就按相关性重排，精确结果始终置顶，不必等全部搜完
        shelfStore.searchResults = sortByRelevance(
          [...shelfStore.searchResults, ...newBooks],
          keywordForSort,
        )
      }
    } catch { /* skip */ }
  }

  eventSource.addEventListener('end', () => {
    shelfStore.isSearching = false
    closeEventSource()
  })

  eventSource.addEventListener('error', () => {
    shelfStore.isSearching = false
    closeEventSource()
  })

  eventSource.onerror = () => {
    shelfStore.isSearching = false
    closeEventSource()
  }
}

watch(
  [() => shelfStore.searchKey, searchScope, searchCategory, selectedGroup, selectedSourceUrl],
  ([key]) => {
    ensureSearchSelection()
    if (key) {
      doSearch(key)
    } else {
      closeEventSource()
      shelfStore.searchResults = []
      shelfStore.isSearching = false
    }
  },
  { immediate: true }
)

watch([searchScope, sourceGroups, sourceOptions], () => {
  ensureSearchSelection()
}, { immediate: true })

onMounted(async () => {
  if (sourceStore.sources.length === 0) {
    await sourceStore.fetchSources().catch(() => undefined)
  }
  ensureSearchSelection()
})

onUnmounted(() => {
  closeEventSource()
})

async function handleBookClick(book: Book | SearchBook) {
  const b = book as Book
  if (b.origin && b.bookUrl) {
    await readerStore.loadBook(b)
    await readerStore.loadChapter(b.durChapterIndex || 0)
    router.push('/reader')
  }
}

function handleBookInfo(book: Book | SearchBook) {
  selectedBook.value = book
  showBookDetail.value = true
}

async function handleAddToShelf(book: Book | SearchBook) {
  try {
    await shelfStore.addToShelf({
      name: book.name,
      author: book.author,
      bookUrl: book.bookUrl,
      origin: book.origin,
      coverUrl: book.coverUrl,
    })
    appStore.showToast(`"${book.name}" 已加入书架`, 'success')
  } catch (e: unknown) {
    appStore.showToast((e as Error).message, 'error')
  }
}

defineEmits<{
  back: []
}>()
</script>

<style scoped>
.search-results {
  height: 100%;
  min-height: 0;
  max-width: var(--content-max-width);
  margin: 0 auto;
  width: 100%;
  overflow: auto;
  padding: 0 var(--space-6);
}

.search-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: var(--space-4) 0;
  gap: var(--space-4);
}

.search-header h2 {
  font-size: var(--text-xl);
  font-weight: 700;
  display: flex;
  align-items: center;
  gap: var(--space-3);
}

.result-count {
  font-size: var(--text-sm);
  font-weight: 400;
  color: var(--color-text-tertiary);
}

.searching-indicator {
  display: inline-flex;
  align-items: center;
  gap: var(--space-2);
  font-size: var(--text-sm);
  font-weight: 400;
  color: var(--color-primary);
}

.dot-pulse {
  display: inline-block;
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--color-primary);
  animation: pulse 1.2s infinite ease-in-out;
}

@keyframes pulse {
  0%, 80%, 100% {
    transform: scale(0.6);
    opacity: 0.5;
  }
  40% {
    transform: scale(1);
    opacity: 1;
  }
}

.back-btn {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  padding: var(--space-2) var(--space-4);
  border-radius: var(--radius-md);
  font-size: var(--text-sm);
  font-weight: 500;
  color: var(--color-text-secondary);
  border: 1px solid var(--color-border);
  transition: all var(--duration-fast);
}

.back-btn:hover {
  background: var(--color-bg-hover);
  color: var(--color-text);
}

.search-filters {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-3);
  margin-bottom: var(--space-5);
}

.filter-tabs {
  display: inline-flex;
  align-items: center;
  gap: var(--space-2);
  padding: 4px;
  border-radius: var(--radius-full);
  background: var(--color-bg-elevated);
  border: 1px solid var(--color-border-light);
}

.filter-tab {
  min-height: 34px;
  padding: 0 var(--space-4);
  border-radius: var(--radius-full);
  font-size: var(--text-sm);
  font-weight: 500;
  color: var(--color-text-secondary);
  transition: all var(--duration-fast);
}

.filter-tab:hover {
  color: var(--color-text);
  background: var(--color-bg-hover);
}

.filter-tab.active {
  color: white;
  background: var(--color-primary);
}

.filter-select-wrap {
  min-width: min(100%, 280px);
}

.filter-select {
  width: 100%;
  min-height: 40px;
  padding: 0 var(--space-4);
  border-radius: var(--radius-lg);
  border: 1px solid var(--color-border);
  background: var(--color-bg-elevated);
  color: var(--color-text);
  font-size: var(--text-sm);
}

@media (max-width: 720px) {
  .search-results {
    padding: 0 var(--space-4);
  }

  .search-header {
    flex-direction: column;
    align-items: stretch;
  }

  .search-header h2 {
    flex-wrap: wrap;
  }

  .back-btn {
    justify-content: center;
  }

  .filter-tabs {
    width: 100%;
    justify-content: space-between;
  }

  .filter-tab {
    flex: 1;
    padding: 0 var(--space-2);
  }

  .filter-select-wrap {
    width: 100%;
    min-width: 0;
  }
}
</style>
