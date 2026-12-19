<script setup lang="ts">
import { ref } from 'vue'
import { TriangleAlert } from 'lucide-vue-next'
import { useDialogsStore, type ConfirmRequest } from '../../stores/dialogs'
import GlassModal from '../common/GlassModal.vue'

const props = defineProps<{ req: ConfirmRequest }>()

const dialogs = useDialogsStore()
const busy = ref(false)

async function submit() {
  busy.value = true
  try {
    // 收尾只关自己这一层：操作在途时本弹窗可能已被 Esc 关掉、栈顶换了人
    await props.req.submit()
    dialogs.close(props.req)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <GlassModal :open="true" :title="req.title" @close="dialogs.close()">
    <div class="flex gap-3">
      <TriangleAlert v-if="req.danger" :size="20" class="mt-0.5 shrink-0 text-error" />
      <div class="min-w-0">
        <p v-if="req.message" class="text-sm leading-relaxed text-dim">{{ req.message }}</p>
        <p v-if="req.detail" class="mt-1 text-xs text-faint">{{ req.detail }}</p>
      </div>
    </div>
    <template #footer>
      <button class="btn btn-ghost btn-sm rounded-[0.625rem]" @click="dialogs.close()">取消</button>
      <button
        class="btn btn-sm rounded-[0.625rem]"
        :class="req.danger ? 'btn-error' : 'btn-primary'"
        :disabled="busy"
        @click="submit"
      >
        {{ req.confirmText ?? '确定' }}
      </button>
    </template>
  </GlassModal>
</template>
