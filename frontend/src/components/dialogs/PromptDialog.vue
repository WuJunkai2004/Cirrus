<script setup lang="ts">
import { ref } from 'vue'
import { useToastStore } from '../../stores/toast'
import { useDialogsStore, type PromptRequest } from '../../stores/dialogs'
import GlassModal from '../common/GlassModal.vue'

const props = defineProps<{ req: PromptRequest }>()

const dialogs = useDialogsStore()
const toast = useToastStore()

const value = ref(props.req.value)
const force = ref(false)
const busy = ref(false)
const error = ref('')
const showForce = ref(Boolean(props.req.withForce))

async function submit() {
  busy.value = true
  error.value = ''
  try {
    // 收尾只关自己这一层（同 ConfirmDialog）
    await props.req.submit(value.value, force.value)
    dialogs.close(props.req)
  } catch (e) {
    const msg = e instanceof Error ? e.message : '操作失败'
    error.value = msg
    // 冲突时展示「覆盖/强制」选项（若请求未开启则自动开启一次）
    if ((e as { isConflict?: boolean }).isConflict || msg.includes('存在') || msg.includes('conflict')) {
      showForce.value = true
    }
  } finally {
    busy.value = false
  }
}

function onForceChange() {
  // 勾选覆盖后提示一次
  if (force.value) toast.info('将覆盖同名目标')
}
</script>

<template>
  <GlassModal :open="true" :title="req.title" @close="dialogs.close()">
    <div class="flex flex-col gap-3">
      <label class="text-sm text-dim">{{ req.label }}</label>
      <input
        v-model="value"
        class="input input-sm w-full rounded-[0.625rem] focus:outline-none"
        :placeholder="req.placeholder"
        autofocus
        @keydown.enter="submit"
      />
      <label v-if="showForce" class="flex cursor-pointer items-center gap-2 text-sm">
        <input
          v-model="force"
          type="checkbox"
          class="checkbox checkbox-sm checkbox-primary"
          @change="onForceChange"
        />
        {{ req.forceLabel ?? '覆盖同名文件' }}
      </label>
      <p v-if="error" class="text-xs text-error">{{ error }}</p>
    </div>
    <template #footer>
      <button class="btn btn-ghost btn-sm rounded-[0.625rem]" @click="dialogs.close()">取消</button>
      <button class="btn btn-primary btn-sm rounded-[0.625rem]" :disabled="busy" @click="submit">
        <span v-if="busy" class="loading loading-spinner loading-xs" />
        {{ req.confirmText ?? '确定' }}
      </button>
    </template>
  </GlassModal>
</template>
