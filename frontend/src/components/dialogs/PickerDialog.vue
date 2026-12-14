<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { ChevronRight, FolderOpen, FolderPlus, HardDrive } from 'lucide-vue-next'
import { filesApi } from '../../api/files'
import type { FileItem } from '../../api/types'
import { useDialogsStore, type PickerRequest } from '../../stores/dialogs'
import { useToastStore } from '../../stores/toast'
import GlassModal from '../common/GlassModal.vue'

const props = defineProps<{ req: PickerRequest }>()

const dialogs = useDialogsStore()
const toast = useToastStore()

const dir = ref(props.req.initial ?? '/')
const entries = ref<FileItem[]>([])
const loading = ref(false)
const error = ref('')
const creating = ref(false)
const newFolderName = ref('新建文件夹')

const dirs = computed(() => entries.value.filter((e) => e.kind === 'dir'))

const crumbs = computed(() => {
  const out: Array<{ name: string; path: string }> = [{ name: '根目录', path: '/' }]
  const parts = dir.value.replace(/^\//, '').split('/').filter(Boolean)
  let acc = ''
  for (const p of parts) {
    acc += `/${p}`
    out.push({ name: p, path: acc })
  }
  return out
})

async function load() {
  loading.value = true
  error.value = ''
  try {
    const items = await filesApi.listAll(dir.value)
    entries.value = [...items].sort((a, b) =>
      Number(b.kind === 'dir') - Number(a.kind === 'dir') || a.name.localeCompare(b.name, 'zh-Hans-CN'),
    )
  } catch (e) {
    error.value = e instanceof Error ? e.message : '加载失败'
    entries.value = []
  } finally {
    loading.value = false
  }
}

function enter(item: FileItem) {
  dir.value = dir.value === '/' ? `/${item.name}` : `${dir.value}/${item.name}`
  void load()
}

function up() {
  if (dir.value === '/') return
  const idx = dir.value.lastIndexOf('/')
  dir.value = idx <= 0 ? '/' : dir.value.slice(0, idx)
  void load()
}

async function createFolder() {
  const name = newFolderName.value.trim()
  if (!name) return
  try {
    const target = dir.value === '/' ? `/${name}` : `${dir.value}/${name}`
    await filesApi.mkdir(target)
    toast.success('文件夹已创建')
    creating.value = false
    newFolderName.value = '新建文件夹'
    void load()
  } catch {
    /* toast 已由 client 处理 */
  }
}

async function submit() {
  try {
    await props.req.submit(dir.value)
    dialogs.close()
  } catch {
    /* toast 已由 client 处理；保持选择器打开便于重选 */
  }
}

onMounted(load)
</script>

<template>
  <GlassModal :open="true" :title="req.title" wide @close="dialogs.close()">
    <div class="flex min-h-0 flex-col gap-3">
      <p v-if="req.sources?.length" class="text-xs text-dim">
        {{ req.mode === 'move' ? '移动' : '复制' }} {{ req.sources.length }} 项 → 选择目标目录
      </p>

      <!-- 面包屑 + 上级 -->
      <div class="flex items-center gap-1 rounded-[0.625rem] bg-base-content/3 px-1 py-0.5">
        <button class="icon-btn h-7 w-7" title="上级目录" :disabled="dir === '/'" @click="up">
          <FolderOpen :size="15" />
        </button>
        <div class="no-scrollbar flex min-w-0 flex-1 items-center overflow-x-auto">
          <template v-for="(c, i) in crumbs" :key="c.path">
            <button
              class="shrink-0 rounded-[0.5rem] px-1.5 py-0.5 text-xs transition-colors hover:bg-base-content/5"
              :class="i === crumbs.length - 1 ? 'font-medium' : 'text-dim'"
              @click="dir = c.path; load()"
            >
              {{ c.name }}
            </button>
            <ChevronRight v-if="i < crumbs.length - 1" :size="12" class="shrink-0 text-faint" />
          </template>
        </div>
        <button class="icon-btn h-7 w-7" title="新建文件夹" @click="creating = !creating">
          <FolderPlus :size="15" />
        </button>
      </div>

      <div v-if="creating" class="flex items-center gap-2">
        <input
          v-model="newFolderName"
          class="input input-sm flex-1 rounded-[0.625rem]"
          @keydown.enter="createFolder"
        />
        <button class="btn btn-primary btn-sm rounded-[0.625rem]" @click="createFolder">创建</button>
      </div>

      <!-- 目录列表（懒加载浏览） -->
      <div class="h-64 min-h-0 overflow-auto rounded-[0.625rem] border border-base-border p-1">
        <div v-if="loading" class="py-10 text-center text-xs text-faint">加载中…</div>
        <div v-else-if="error" class="py-10 text-center text-xs text-error">{{ error }}</div>
        <div v-else-if="!dirs.length" class="py-10 text-center text-xs text-faint">没有子目录</div>
        <button
          v-for="d in dirs"
          :key="d.name"
          class="menu-item py-1.5"
          @dblclick="enter(d)"
          @click="dir = dir === '/' ? `/${d.name}` : `${dir}/${d.name}`"
        >
          <FolderOpen :size="16" class="shrink-0 text-amber-400" />
          <span class="truncate">{{ d.name }}</span>
          <ChevronRight :size="14" class="ml-auto shrink-0 text-faint" @click.stop="enter(d)" />
        </button>
      </div>
    </div>
    <template #footer>
      <div class="mr-auto flex items-center gap-1.5 text-xs text-faint">
        <HardDrive :size="13" />
        <span class="max-w-52 truncate font-mono">{{ dir }}</span>
      </div>
      <button class="btn btn-ghost btn-sm rounded-[0.625rem]" @click="dialogs.close()">取消</button>
      <button class="btn btn-primary btn-sm rounded-[0.625rem]" @click="submit">
        选择此目录
      </button>
    </template>
  </GlassModal>
</template>
