<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { Database, LoaderCircle, Trash2 } from 'lucide-vue-next'
import { systemApi } from '../../api/system'
import type { SystemInfo } from '../../api/types'
import { useDialogsStore } from '../../stores/dialogs'
import { useToastStore } from '../../stores/toast'
import SettingsPanel from './SettingsPanel.vue'
import SettingsRow from './SettingsRow.vue'

const dialogs = useDialogsStore()
const toast = useToastStore()

const info = ref<SystemInfo | null>(null)
const loading = ref(true)
const clearing = ref(false)

onMounted(async () => {
  try {
    info.value = await systemApi.info()
  } catch {
    info.value = null
  } finally {
    loading.value = false
  }
})

function clearCache() {
  dialogs.open({
    kind: 'confirm',
    title: '清空缓存',
    message: `将删除临时缓存目录（${info.value?.cache_dir ?? ''}）中的全部内容，进行中的传输可能受影响。继续？`,
    confirmText: '清空',
    danger: true,
    submit: async () => {
      clearing.value = true
      try {
        await systemApi.clearCache()
        toast.success('缓存已清空')
      } finally {
        clearing.value = false
      }
    },
  })
}
</script>

<template>
  <SettingsPanel group="system" title="系统" :icon="Database">
    <template #actions>
      <button
        class="btn btn-ghost btn-sm rounded-[0.625rem]"
        :disabled="clearing || !info"
        @click="clearCache"
      >
        <LoaderCircle v-if="clearing" :size="14" class="animate-spin" />
        <Trash2 v-else :size="14" />
        清空缓存
      </button>
    </template>

    <div v-if="loading" data-settings-row class="py-2 text-xs text-faint">读取系统信息…</div>
    <template v-else-if="info">
      <SettingsRow label="版本">
        <span class="text-faint">{{ info.version || '-' }}</span>
      </SettingsRow>
      <SettingsRow v-if="info.port != null" label="端口">
        <span class="text-faint tabular-nums">{{ info.port }}</span>
      </SettingsRow>
      <SettingsRow label="缓存目录">
        <span class="min-w-0 truncate font-mono text-faint" :title="info.cache_dir">
          {{ info.cache_dir || '-' }}
        </span>
      </SettingsRow>
      <SettingsRow v-if="info.log_path" label="日志">
        <span class="min-w-0 truncate font-mono text-faint" :title="info.log_path ?? ''">
          {{ info.log_path }}
        </span>
      </SettingsRow>
    </template>
    <div v-else data-settings-row class="py-2 text-xs text-faint">后端不可达</div>
  </SettingsPanel>
</template>
