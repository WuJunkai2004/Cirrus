<script setup lang="ts">
import { computed } from 'vue'
import type { OperationProgressRequest } from '../../stores/dialogs'
import GlassModal from '../common/GlassModal.vue'

const props = defineProps<{ req: OperationProgressRequest }>()

const s = props.req.state

const title = computed(() => `${s.action} ${s.total} 项`)
const percent = computed(() => (s.total > 0 ? Math.min(100, Math.round((s.done / s.total) * 100)) : 0))
/** 失败停留态：没有「取消」，只剩「关闭」，Esc / 点背景也变成关闭 */
const failedStay = computed(() => s.failedCount > 0)

/** 路径过长时中间省略（资源管理器同款）：保留头尾，中间换成一个 … */
function midEllipsis(p: string, max = 48): string {
  if (p.length <= max) return p
  const head = Math.ceil((max - 1) / 2)
  const tail = max - 1 - head
  return `${p.slice(0, head)}…${p.slice(p.length - tail)}`
}

/** Esc / X / 点背景：失败停留态 = 关闭；可取消操作 = 取消；不可取消的关不掉 */
function onClose() {
  if (failedStay.value) {
    props.req.dismiss()
    return
  }
  if (s.cancellable) props.req.cancel()
}
</script>

<template>
  <GlassModal :open="true" :title="title" :closable="failedStay || s.cancellable" @close="onClose">
    <div data-op-progress class="min-w-72">
      <p v-if="s.from || s.to" data-op-fromto class="text-xs text-faint">
        从 {{ midEllipsis(s.from ?? '') }} 到 {{ midEllipsis(s.to ?? '') }}
      </p>
      <p v-if="!s.indeterminate" data-op-count class="text-sm tabular-nums text-dim">{{ s.done }} / {{ s.total }} 项</p>
      <div data-op-bar class="mt-2 h-1.5 overflow-hidden rounded-full bg-base-content/8">
        <div v-if="s.indeterminate" class="op-indet h-full rounded-full bg-primary" />
        <div
          v-else
          data-op-fill
          class="h-full rounded-full bg-primary transition-[width] duration-300"
          :style="{ width: `${percent}%` }"
        />
      </div>
      <div v-if="failedStay" class="mt-3">
        <p data-op-fail class="text-sm text-error">{{ s.failedCount }} 项{{ s.action }}失败</p>
        <p v-if="s.failMessage" data-op-fail-reason class="mt-1 truncate text-xs text-faint">{{ s.failMessage }}</p>
      </div>
    </div>
    <template #footer>
      <button
        v-if="!failedStay && s.cancellable && !s.cancelled"
        data-op-cancel
        class="btn btn-ghost btn-sm rounded-[0.625rem]"
        @click="props.req.cancel()"
      >
        取消
      </button>
      <button
        v-if="failedStay"
        data-op-close
        class="btn btn-primary btn-sm rounded-[0.625rem]"
        @click="props.req.dismiss()"
      >
        关闭
      </button>
    </template>
  </GlassModal>
</template>

<style scoped>
/* 不确定态进度条：一段主题色小节在轨道里巡游（与传输坞同形态，这里独立一份） */
.op-indet {
  width: 36%;
  animation: op-indet-move 1.1s ease-in-out infinite;
}
@keyframes op-indet-move {
  from {
    transform: translateX(-110%);
  }
  to {
    transform: translateX(300%);
  }
}
</style>
