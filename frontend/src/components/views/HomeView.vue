<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import {
  ArrowLeftRight,
  Cloud,
  FolderOpen,
  HardDrive,
  House,
  LoaderCircle,
  Plus,
} from 'lucide-vue-next'
import { systemApi } from '../../api/system'
import type { SystemInfo } from '../../api/types'
import { useAuthStore } from '../../stores/auth'
import { useTabsStore } from '../../stores/tabs'
import { useTransferStore } from '../../stores/transfer'
import { useUiStore } from '../../stores/ui'
import { basename, parentPath } from '../../utils/path'
import { percent } from '../../utils/format'

const ui = useUiStore()
const tabs = useTabsStore()
const auth = useAuthStore()
const transfer = useTransferStore()

const info = ref<SystemInfo | null>(null)
const infoLoading = ref(true)

const recent = computed(() => tabs.recentDirs())

async function loadInfo() {
  infoLoading.value = true
  try {
    info.value = await systemApi.info()
  } catch {
    info.value = null
  } finally {
    infoLoading.value = false
  }
}
onMounted(loadInfo)

function openFiles(path = '/') {
  tabs.addTab(path)
  ui.go('files')
}
function openTransfer() {
  ui.go('transfer')
}

function dirLabel(path: string): string {
  return basename(path) || '根目录'
}
function dirParent(path: string): string {
  return parentPath(path)
}
</script>

<template>
  <div class="h-full overflow-auto p-4">
    <div class="mx-auto flex max-w-3xl flex-col gap-4">
      <!-- Hero -->
      <section class="cirrus-glass rounded-2xl p-6">
        <div class="flex items-center gap-4">
          <div class="flex h-14 w-14 items-center justify-center rounded-2xl bg-primary/15 text-primary">
            <Cloud :size="30" :stroke-width="1.6" />
          </div>
          <div class="min-w-0 flex-1">
            <h1 class="text-xl font-semibold">Cirrus</h1>
            <p class="mt-0.5 text-sm text-dim">
              第三方中国移动云盘（139）客户端 · 浏览、上传下载、同步、预览
            </p>
          </div>
        </div>
        <div class="mt-5 flex flex-wrap gap-2">
          <button class="btn btn-primary btn-sm rounded-[0.625rem]" @click="openFiles('/')">
            <FolderOpen :size="15" />
            打开个人云
          </button>
          <button class="btn btn-ghost btn-sm rounded-[0.625rem]" @click="openTransfer">
            <ArrowLeftRight :size="15" />
            传输管理
          </button>
        </div>
        <div v-if="!auth.loggedIn" class="mt-4 rounded-xl bg-warning/10 px-3 py-2 text-xs text-warning">
          尚未登录：请按引导粘贴 yun.139.com 的 authorization token 完成登录。
        </div>
      </section>

      <!-- 快捷入口：最近打开目录 -->
      <section>
        <h2 class="mb-2 px-1 text-sm font-semibold text-dim">最近打开</h2>
        <div v-if="recent.length" class="grid grid-cols-2 gap-2 sm:grid-cols-3">
          <button
            v-for="p in recent.slice(0, 6)"
            :key="p"
            class="cirrus-glass flex items-center gap-2.5 rounded-xl p-3 text-left transition-shadow duration-200 hover:shadow-sm"
            @click="openFiles(p)"
          >
            <FolderOpen :size="20" class="shrink-0 text-amber-400" :stroke-width="1.6" />
            <div class="min-w-0">
              <div class="truncate text-[13px] font-medium">{{ dirLabel(p) }}</div>
              <div class="truncate text-[11px] text-faint">{{ dirParent(p) }}</div>
            </div>
          </button>
        </div>
        <div v-else class="cirrus-glass flex items-center gap-3 rounded-xl p-4 text-sm text-faint">
          <Plus :size="16" />
          还没有浏览记录，打开个人云后这里会显示最近访问的目录
        </div>
      </section>

      <!-- 状态卡 -->
      <section class="grid grid-cols-1 gap-2 sm:grid-cols-2">
        <div class="cirrus-glass rounded-xl p-4">
          <div class="flex items-center gap-2 text-sm font-medium">
            <HardDrive :size="16" class="text-primary" />
            系统状态
          </div>
          <div v-if="infoLoading" class="mt-2 flex items-center gap-2 text-xs text-faint">
            <LoaderCircle :size="13" class="animate-spin" />
            读取中…
          </div>
          <template v-else-if="info">
            <div class="mt-2 space-y-1 text-xs text-dim">
              <div>版本：{{ info.version || '-' }}</div>
              <div v-if="info.port != null">端口：{{ info.port }}</div>
              <div v-if="info.cache_dir" class="break-all">缓存目录：{{ info.cache_dir }}</div>
            </div>
          </template>
          <div v-else class="mt-2 text-xs text-faint">后端不可达（可能未启动）</div>
        </div>

        <div class="cirrus-glass rounded-xl p-4">
          <div class="flex items-center gap-2 text-sm font-medium">
            <ArrowLeftRight :size="16" class="text-primary" />
            传输概览
          </div>
          <div class="mt-2 text-xs text-dim">
            <div>进行中任务：{{ transfer.activeCount }} 个</div>
            <div class="mt-2 h-1.5 overflow-hidden rounded-full bg-base-content/8">
              <div
                class="h-full rounded-full bg-primary transition-[width] duration-300"
                :style="{
                  width: `${percent(transfer.overall.processed, transfer.overall.total)}%`,
                }"
              />
            </div>
            <div class="mt-1 text-[11px] text-faint">
              {{ transfer.sseState === 'open' ? '事件通道已连接' : '事件通道未连接' }}
            </div>
          </div>
        </div>
      </section>

      <div class="flex items-center justify-center gap-1.5 pb-2 text-[11px] text-faint">
        <House :size="12" />
        Cirrus · 本地运行，仅监听 127.0.0.1
      </div>
    </div>
  </div>
</template>
