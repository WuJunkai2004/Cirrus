<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { ChevronRight, FolderOpen, FolderPlus, HardDrive } from 'lucide-vue-next'
import { filesApi } from '../../api/files'
import type { FileItem } from '../../api/types'
import { useDialogsStore, type PickerRequest } from '../../stores/dialogs'
import { useSessionStore } from '../../stores/session'
import { useToastStore } from '../../stores/toast'
import { basename, isInRoot } from '../../utils/path'
import GlassModal from '../common/GlassModal.vue'

const props = defineProps<{ req: PickerRequest }>()

const dialogs = useDialogsStore()
const session = useSessionStore()
const toast = useToastStore()

/** 导航下限：账号会话限定根文件夹时到根停住，目标只能落在根之内（本机 / 主人为 `/`） */
const floor = computed(() => (session.scoped ? session.root : '/'))

/** 当前目录：起始值在根之外（或缺失）时收敛到根；面包屑 / 底部路径 / 「选择此目录」的默认值都跟随它 */
const dir = ref(
  props.req.initial && isInRoot(floor.value, props.req.initial) ? props.req.initial : floor.value,
)
/**
 * entries 实际所属的目录。行条目的完整路径一律按它拼：加载期间 dir 已指向新目标，
 * 两者会短暂不一致（与 FileView 的 entriesDir 同一思路）
 */
const entriesDir = ref('')
const entries = ref<FileItem[]>([])
const loading = ref(false)
const error = ref('')
/** 在当前列表里选中的子目录名，'' = 未选中 */
const selected = ref('')
const creating = ref(false)
const newFolderName = ref('新建文件夹')

/** 只认最后一次发起的加载：连续导航时先发后到的响应不能覆盖当前目录的列表 */
let loadSeq = 0

const dirs = computed(() => entries.value.filter((e) => e.kind === 'dir'))

const crumbs = computed(() => {
  // 账号会话限定根文件夹：首段是根文件夹本身（名字 = 路径最后一段），整个可见范围从它开始
  const out: Array<{ name: string; path: string }> = [session.scoped
    ? { name: basename(session.root), path: session.root }
    : { name: '根目录', path: '/' }]
  const base = floor.value
  if (dir.value === base || !dir.value) return out
  const rest = dir.value.startsWith(base) ? dir.value.slice(base.length) : dir.value
  const parts = rest.replace(/^\//, '').split('/').filter(Boolean)
  let acc = base
  for (const p of parts) {
    acc += `/${p}`
    out.push({ name: p, path: acc })
  }
  return out
})

function joinDir(base: string, name: string): string {
  return base === '/' ? `/${name}` : `${base}/${name}`
}

/** 唯一的导航入口：进入 / 面包屑 / 上级 / 新建后刷新都走这里 */
async function goTo(path: string) {
  dir.value = path
  selected.value = ''
  const seq = ++loadSeq
  loading.value = true
  error.value = ''
  try {
    const items = await filesApi.listAll(path)
    if (seq !== loadSeq) return
    entries.value = [...items].sort((a, b) =>
      Number(b.kind === 'dir') - Number(a.kind === 'dir') || a.name.localeCompare(b.name, 'zh-Hans-CN'),
    )
    entriesDir.value = path
  } catch (e) {
    if (seq !== loadSeq) return
    error.value = e instanceof Error ? e.message : '加载失败'
    entries.value = []
    entriesDir.value = path
  } finally {
    if (seq === loadSeq) loading.value = false
  }
}

/** 单击 = 选中，不导航、不发请求 */
function select(item: FileItem) {
  if (loading.value) return
  selected.value = item.name
}

/** 双击（或行上 Enter、行尾箭头）= 进入该文件夹。路径只在这里拼一次，基于 entriesDir */
function enter(item: FileItem) {
  if (loading.value) return
  void goTo(joinDir(entriesDir.value, item.name))
}

function up() {
  // 上级在可见范围的下限（根文件夹）处停住
  if (dir.value === floor.value) return
  const idx = dir.value.lastIndexOf('/')
  const parent = idx <= 0 ? '/' : dir.value.slice(0, idx)
  void goTo(isInRoot(floor.value, parent) ? parent : floor.value)
}

async function createFolder() {
  const name = newFolderName.value.trim()
  if (!name) return
  try {
    await filesApi.mkdir(joinDir(dir.value, name))
    toast.success('文件夹已创建')
    creating.value = false
    newFolderName.value = '新建文件夹'
    void goTo(dir.value)
  } catch {
    /* toast 已由 client 处理 */
  }
}

async function submit() {
  const target = selected.value ? joinDir(entriesDir.value, selected.value) : dir.value
  try {
    await props.req.submit(target)
    // 收尾只关自己这一层（同 ConfirmDialog）
    dialogs.close(props.req)
  } catch {
    /* toast 已由 client 处理；保持选择器打开便于重选 */
  }
}

onMounted(() => {
  void goTo(dir.value)
})
</script>

<template>
  <GlassModal :open="true" :title="req.title" wide @close="dialogs.close()">
    <div class="flex min-h-0 flex-col gap-3">
      <!-- 面包屑 + 上级 -->
      <div class="flex items-center gap-1 rounded-[0.625rem] bg-base-content/3 px-1 py-0.5">
        <button class="icon-btn h-7 w-7" title="上级目录" :disabled="dir === floor" @click="up">
          <FolderOpen :size="15" />
        </button>
        <div class="no-scrollbar flex min-w-0 flex-1 items-center overflow-x-auto">
          <template v-for="(c, i) in crumbs" :key="c.path">
            <button
              class="shrink-0 rounded-[0.5rem] px-1.5 py-0.5 text-xs transition-colors hover:bg-base-content/5"
              :class="i === crumbs.length - 1 ? 'font-medium' : 'text-dim'"
              @click="goTo(c.path)"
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

      <!-- 目录列表（单击选中，双击进入；加载期间整段替换为加载反馈，旧行不可点） -->
      <div class="h-64 min-h-0 overflow-auto rounded-[0.625rem] border border-base-border p-1" @click.self="selected = ''">
        <div v-if="loading" class="py-10 text-center text-xs text-faint">加载中…</div>
        <div v-else-if="error" class="py-10 text-center text-xs text-error">{{ error }}</div>
        <div v-else-if="!dirs.length" class="py-10 text-center text-xs text-faint">没有子目录</div>
        <template v-else>
          <button
            v-for="d in dirs"
            :key="d.name"
            class="menu-item py-1.5"
            :class="{ 'picker-selected': selected === d.name }"
            @click="select(d)"
            @dblclick="enter(d)"
            @keydown.enter.prevent="enter(d)"
          >
            <FolderOpen :size="16" class="shrink-0 text-amber-400" />
            <span class="truncate">{{ d.name }}</span>
            <ChevronRight :size="14" class="ml-auto shrink-0 text-faint" @click.stop="enter(d)" />
          </button>
        </template>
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

<style scoped>
/* 选中态：与主界面 .file-item.selected 同一套视觉语言（primary 底色 + 内描边） */
.picker-selected {
  background: color-mix(in srgb, var(--color-primary) 12%, transparent);
  box-shadow: inset 0 0 0 1.5px color-mix(in srgb, var(--color-primary) 50%, transparent);
}
.picker-selected:hover {
  background: color-mix(in srgb, var(--color-primary) 16%, transparent);
}
</style>
