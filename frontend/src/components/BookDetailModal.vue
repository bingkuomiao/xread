<template>
  <Teleport to="body">
    <Transition name="fade">
      <div v-if="modelValue" class="modal-overlay" @click="close"></div>
    </Transition>
    <Transition name="scale">
      <div v-if="modelValue && book" class="modal-container" @click.self="close">
        <div class="detail-modal">
          <button class="modal-close" @click="close">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
              <path d="M18 6 6 18M6 6l12 12" />
            </svg>
          </button>

          <!-- Book Header -->
          <div class="book-header">
            <div class="book-cover-lg">
              <img
                v-if="coverSrc"
                :src="coverSrc"
                :alt="book.name"
                @error="coverFailed = true"
              />
              <div v-else class="cover-placeholder-lg">
                <span>{{ book.name }}</span>
              </div>
            </div>
            <div class="book-header-info">
              <h2>{{ book.name }}</h2>
              <p class="author">{{ book.author || '未知作者' }}</p>
              <div class="book-tags">
                <span v-if="book.kind" class="tag">{{ book.kind }}</span>
                <span v-if="(book as Book).totalChapterNum" class="tag">共{{ (book as Book).totalChapterNum }}章</span>
                <span v-if="displayOriginName" class="tag origin">{{ displayOriginName }}</span>
              </div>
              <p v-if="(book as Book).durChapterTitle" class="progress">
                已读至：{{ (book as Book).durChapterTitle }}
              </p>
            </div>
          </div>

          <!-- Intro -->
          <div v-if="plainIntro" class="book-intro">
            <h3>简介</h3>
            <p>{{ plainIntro }}</p>
          </div>

          <!-- Chapters -->
          <div class="chapter-section" v-if="chapters.length > 0">
            <h3>目录 ({{ chapters.length }})</h3>
            <div class="chapter-list">
              <div
                v-for="(chapter, i) in displayChapters"
                :key="chapter.url"
                class="chapter-item"
                :class="{ current: i === (book as Book).durChapterIndex }"
                @click="readChapter(i)"
              >
                <span class="chapter-index">{{ i + 1 }}</span>
                <span class="chapter-title">{{ chapter.title }}</span>
              </div>
            </div>
            <button
              v-if="chapters.length > 50 && !showAllChapters"
              class="show-more-btn"
              @click="showAllChapters = true"
            >
              显示全部 {{ chapters.length }} 章
            </button>
          </div>
          <div v-else-if="chaptersLoading" class="chapter-loading">
            <div class="loading-spinner"></div>
            加载目录中...
          </div>

          <!-- Actions -->
          <div class="modal-actions">
            <button class="action-btn primary" @click="startReading">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" width="18" height="18">
                <path d="M2 3h6a4 4 0 0 1 4 4v14a3 3 0 0 0-3-3H2z" />
                <path d="M22 3h-6a4 4 0 0 0-4 4v14a3 3 0 0 1 3-3h7z" />
              </svg>
              {{ (book as Book).durChapterIndex ? '继续' : '阅读' }}
            </button>
            <button class="action-btn" @click="openAiBook">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" width="18" height="18">
                <path d="M12 2v4" />
                <path d="M12 18v4" />
                <path d="M2 12h4" />
                <path d="M18 12h4" />
                <circle cx="12" cy="12" r="3" />
              </svg>
              AI资料
            </button>
            <!-- 书架状态决定动作：已在书架才能「删除」，不在书架则「加入」。
                 以前无论是否在书架都显示红字删除，从搜索结果/发现页点开一本没加过的书时，
                 点下去实际只是空删一次，既没反馈也没法加入。 -->
            <button v-if="inShelf" class="action-btn danger" @click="deleteBook">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" width="18" height="18">
                <path d="M3 6h18M19 6v14a3 3 0 0 1-3-3H7c-1 0-2-1-2-2V6M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2" />
              </svg>
              删除
            </button>
            <button v-else class="action-btn" :disabled="addingToShelf" @click="addBook">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" width="18" height="18">
                <path d="M12 5v14M5 12h14" />
              </svg>
              {{ addingToShelf ? '加入中…' : '加入' }}
            </button>
            <button class="action-btn" @click="close">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" width="18" height="18">
                <path d="M18 6 6 18M6 6l12 12" />
              </svg>
              关闭
            </button>
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<script setup lang="ts">
import { ref, watch, computed } from 'vue'
import { useRouter } from 'vue-router'
import { getCoverUrl, getChapterList } from '../api/bookshelf'
import { useAppStore } from '../stores/app'
import { useBookshelfStore } from '../stores/bookshelf'
import { useReaderStore } from '../stores/reader'
import type { Book, SearchBook, BookChapter } from '../types'

const props = defineProps<{
  modelValue: boolean
  book: Book | SearchBook | null
}>()

const emit = defineEmits<{
  'update:modelValue': [value: boolean]
}>()

const router = useRouter()
const readerStore = useReaderStore()
const shelfStore = useBookshelfStore()
const appStore = useAppStore()

const coverFailed = ref(false)
const chapters = ref<BookChapter[]>([])
const chaptersLoading = ref(false)
const showAllChapters = ref(false)
const addingToShelf = ref(false)

/**
 * 这本书当前是否在书架里。
 *
 * 判定用 bookUrl：removeBook 也是按 bookUrl 删的，两者必须同源，否则会出现
 * 「按钮显示删除、点了却删不掉」或「显示加入、加入后仍是加入」。
 * 书架是响应式的，加入/删除后这个 computed 会自动翻转按钮。
 */
const inShelf = computed(() => {
  const url = props.book?.bookUrl
  if (!url) return false
  return shelfStore.books.some((b) => b.bookUrl === url)
})

const coverSrc = computed(() => {
  if (coverFailed.value || !props.book) return ''
  const url = (props.book as Book).customCoverUrl || props.book.coverUrl
  return url ? getCoverUrl(url) : ''
})

const displayChapters = computed(() => {
  if (showAllChapters.value) return chapters.value
  return chapters.value.slice(0, 50)
})

// 书籍数据已在入口统一清洗（intro 保留换行），这里直接显示即可。
const plainIntro = computed(() => props.book?.intro || '')

// 书源名标签去重：本地书的 kind 与 originName 都填成"本地TXT/本地 TXT"，
// 两个标签几乎一样。规范化（去空白）后相同则不再重复显示书源标签。
const displayOriginName = computed(() => {
  const b = props.book as Book
  const origin = (b?.originName || '').trim()
  const kind = (props.book?.kind || '').replace(/\s+/g, '')
  if (origin && kind && kind === origin.replace(/\s+/g, '')) return ''
  return origin
})

watch(() => props.modelValue, async (visible) => {
  if (visible && props.book) {
    coverFailed.value = false
    showAllChapters.value = false
    chapters.value = []
    chaptersLoading.value = true
    try {
      const b = props.book as Book
      chapters.value = await getChapterList({
        bookUrl: b.bookUrl,
        bookSourceUrl: b.origin,
      })
    } catch {
      chapters.value = []
    } finally {
      chaptersLoading.value = false
    }
  }
})

function close() {
  emit('update:modelValue', false)
}

async function startReading() {
  if (!props.book) return
  const b = props.book as Book
  const targetIndex = b.durChapterIndex || 0
  close()
  void shelfStore.moveBookToFront(b.bookUrl).catch(() => undefined)
  const loadBookTask = readerStore.loadBook(b)
  await router.push('/reader')
  await loadBookTask
  await readerStore.loadChapter(targetIndex)
}

async function readChapter(index: number) {
  if (!props.book) return
  const b = props.book as Book
  close()
  void shelfStore.moveBookToFront(b.bookUrl).catch(() => undefined)
  const loadBookTask = readerStore.loadBook(b)
  await router.push('/reader')
  await loadBookTask
  await readerStore.loadChapter(index)
}

function openAiBook() {
  if (!props.book) return
  const b = props.book as Book
  close()
  router.push({
    name: 'ai-book',
    query: { bookUrl: b.bookUrl },
  })
}

async function deleteBook() {
  if (!props.book) return
  const b = props.book as Book
  if (!confirm(`确定从书架删除 "${b.name}"？`)) return
  try {
    close()
    await shelfStore.removeBook(b)
    appStore.showToast(`已删除 "${b.name}"`, 'success')
  } catch (e: unknown) {
    appStore.showToast((e as Error).message, 'error')
  }
}

/**
 * 加入书架（书籍尚未在书架时按钮调用的就是这个）。
 *
 * 不关弹窗：addToShelf 会先乐观置顶，inShelf 随即变 true，按钮当场从「加入」变成
 * 「删除」，用户能直接看到结果；关掉弹窗反而会让人怀疑到底加没加上。
 */
async function addBook() {
  if (!props.book || addingToShelf.value) return
  const b = props.book as Book
  addingToShelf.value = true
  try {
    await shelfStore.addToShelf({
      name: b.name,
      author: b.author,
      bookUrl: b.bookUrl,
      origin: b.origin,
      originName: b.originName,
      coverUrl: b.coverUrl,
      intro: b.intro,
      kind: b.kind,
      wordCount: b.wordCount,
    })
    appStore.showToast(`"${b.name}" 已加入书架`, 'success')
  } catch (e: unknown) {
    appStore.showToast((e as Error).message, 'error')
  } finally {
    addingToShelf.value = false
  }
}
</script>

<style scoped>
.modal-overlay {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.5);
  z-index: var(--z-overlay);
  backdrop-filter: blur(4px);
}

.modal-container {
  position: fixed;
  inset: 0;
  z-index: var(--z-modal);
  display: flex;
  align-items: center;
  justify-content: center;
  padding:
    calc(var(--space-6) + var(--safe-area-top))
    calc(var(--space-6) + var(--safe-area-right))
    calc(var(--space-6) + var(--safe-area-bottom))
    calc(var(--space-6) + var(--safe-area-left));
  overflow-y: auto;
  -webkit-overflow-scrolling: touch;
}

.detail-modal {
  width: 100%;
  max-width: 600px;
  max-height: min(85vh, calc(var(--app-height, 100dvh) - var(--safe-area-top) - var(--safe-area-bottom) - 32px));
  overflow-y: auto;
  -webkit-overflow-scrolling: touch;
  background: var(--color-bg-elevated);
  border-radius: var(--radius-xl);
  padding: var(--space-8);
  position: relative;
  box-shadow: var(--shadow-xl);
}

.modal-close {
  position: absolute;
  top: max(var(--space-4), calc(var(--safe-area-top) * 0.35));
  right: var(--space-4);
  width: 32px;
  height: 32px;
  display: flex;
  align-items: center;
  justify-content: center;
  border-radius: var(--radius-md);
  color: var(--color-text-tertiary);
  transition: all var(--duration-fast);
  z-index: 1;
}

.modal-close:hover {
  background: var(--color-bg-hover);
  color: var(--color-text);
}

.modal-close svg {
  width: 18px;
  height: 18px;
}

.book-header {
  display: flex;
  gap: var(--space-5);
  margin-bottom: var(--space-6);
}

.book-cover-lg {
  width: 120px;
  height: 160px;
  flex-shrink: 0;
  border-radius: var(--radius-md);
  overflow: hidden;
  background: var(--color-bg-sunken);
  box-shadow: var(--shadow-md);
}

.book-cover-lg img {
  width: 100%;
  height: 100%;
  object-fit: cover;
}

.cover-placeholder-lg {
  width: 100%;
  height: 100%;
  display: flex;
  align-items: center;
  justify-content: center;
  background: linear-gradient(135deg, var(--color-primary-bg), var(--color-bg-sunken));
  padding: var(--space-3);
  text-align: center;
  font-size: var(--text-sm);
  font-weight: 600;
  color: var(--color-primary);
}

.book-header-info {
  flex: 1;
  min-width: 0;
}

.book-header-info h2 {
  font-size: var(--text-xl);
  font-weight: 700;
  margin-bottom: var(--space-2);
  line-height: var(--leading-tight);
}

.author {
  color: var(--color-text-secondary);
  font-size: var(--text-sm);
  margin-bottom: var(--space-3);
}

.book-tags {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-2);
  margin-bottom: var(--space-3);
}

.tag {
  padding: 2px var(--space-2);
  background: var(--color-bg-sunken);
  border-radius: var(--radius-sm);
  font-size: var(--text-xs);
  color: var(--color-text-secondary);
}

.tag.origin {
  background: var(--color-primary-bg);
  color: var(--color-primary);
}

.progress {
  font-size: var(--text-sm);
  color: var(--color-primary);
}

.book-intro {
  margin-bottom: var(--space-6);
}

.book-intro h3 {
  font-size: var(--text-base);
  font-weight: 600;
  margin-bottom: var(--space-2);
}

.book-intro p {
  font-size: var(--text-sm);
  color: var(--color-text-secondary);
  line-height: var(--leading-relaxed);
  white-space: pre-wrap;
}

.chapter-section h3 {
  font-size: var(--text-base);
  font-weight: 600;
  margin-bottom: var(--space-3);
}

.chapter-list {
  max-height: 300px;
  overflow-y: auto;
  -webkit-overflow-scrolling: touch;
  border: 1px solid var(--color-border-light);
  border-radius: var(--radius-md);
}

@media (max-width: 768px) {
  .detail-modal {
    padding: var(--space-6);
    border-radius: 20px;
  }
}

.chapter-item {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  padding: var(--space-2) var(--space-3);
  cursor: pointer;
  transition: background var(--duration-fast);
  font-size: var(--text-sm);
  border-bottom: 1px solid var(--color-divider);
}

.chapter-item:last-child {
  border-bottom: none;
}

.chapter-item:hover {
  background: var(--color-bg-hover);
}

.chapter-item.current {
  color: var(--color-primary);
  background: var(--color-primary-bg);
}

.chapter-index {
  color: var(--color-text-tertiary);
  font-size: var(--text-xs);
  min-width: 28px;
}

.chapter-title {
  flex: 1;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.show-more-btn {
  width: 100%;
  padding: var(--space-3);
  text-align: center;
  color: var(--color-primary);
  font-size: var(--text-sm);
  font-weight: 500;
  margin-top: var(--space-2);
  border-radius: var(--radius-md);
  transition: background var(--duration-fast);
}

.show-more-btn:hover {
  background: var(--color-primary-bg);
}

.chapter-loading {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: var(--space-2);
  padding: var(--space-6);
  color: var(--color-text-tertiary);
  font-size: var(--text-sm);
}

.loading-spinner {
  width: 18px;
  height: 18px;
  border: 2px solid var(--color-border);
  border-top-color: var(--color-primary);
  border-radius: 50%;
  animation: spin 0.8s linear infinite;
}

@keyframes spin {
  to { transform: rotate(360deg); }
}

.modal-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-3);
  margin-top: var(--space-6);
  padding-top: var(--space-5);
  border-top: 1px solid var(--color-divider);
}

.action-btn {
  flex: 1 1 110px;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: var(--space-2);
  padding: var(--space-3);
  border-radius: var(--radius-md);
  font-size: var(--text-sm);
  font-weight: 600;
  border: 1px solid var(--color-border);
  background: var(--color-bg);
  transition: all var(--duration-fast);
}

.action-btn:hover {
  background: var(--color-bg-hover);
}

.action-btn:disabled {
  opacity: 0.55;
  cursor: default;
}

.action-btn.primary {
  background: var(--color-primary);
  color: white;
  border-color: var(--color-primary);
}

.action-btn.primary:hover {
  background: var(--color-primary-dark);
}

.action-btn.danger {
  color: var(--color-danger, #d93025);
}

.action-btn.danger:hover {
  background: color-mix(in srgb, var(--color-danger, #d93025) 12%, var(--color-bg));
}

/* 详情弹窗滚动条内嵌：保留滚动能力，但不显示右侧那条竖条（避免"出模"） */
.detail-modal,
.chapter-list {
  scrollbar-width: none; /* Firefox */
  -ms-overflow-style: none; /* 旧 Edge / IE */
}
.detail-modal::-webkit-scrollbar,
.chapter-list::-webkit-scrollbar {
  display: none; /* Chrome / Safari / 新版 Edge */
}
</style>
