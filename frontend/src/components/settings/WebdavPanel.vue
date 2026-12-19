<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { Copy, Network } from 'lucide-vue-next'
import { systemApi } from '../../api/system'
import type { WebdavStatus } from '../../api/types'
import { useToastStore } from '../../stores/toast'
import SettingsPanel from './SettingsPanel.vue'
import SettingsRow from './SettingsRow.vue'

const toast = useToastStore()

const wd = ref<WebdavStatus | null>(null)
const loading = ref(true)
const saving = ref(false)
const enabled = ref(false)

onMounted(async () => {
  loading.value = true
  try {
    wd.value = await systemApi.webdav()
    enabled.value = wd.value.enabled
  } catch {
    wd.value = null
  } finally {
    loading.value = false
  }
})

/** 开关即存：启停服务；失败时回读服务端状态覆盖本地（控件回弹） */
async function setEnabled(v: boolean) {
  if (!wd.value || saving.value) return
  enabled.value = v
  saving.value = true
  try {
    wd.value = await systemApi.setWebdav({ enabled: v })
    enabled.value = wd.value.enabled
  } catch {
    // 校验失败 client 已弹 toast；回读让开关回到服务端状态
    try {
      wd.value = await systemApi.webdav()
      enabled.value = wd.value?.enabled ?? false
    } catch {
      /* 保持本地状态 */
    }
  } finally {
    saving.value = false
  }
}

async function copyWebdavUrl(url: string) {
  try {
    await navigator.clipboard.writeText(url)
    toast.success('已复制')
  } catch {
    toast.error('复制失败')
  }
}
</script>

<template>
  <SettingsPanel group="webdav" title="WebDAV" :icon="Network">
    <div v-if="loading" data-settings-row class="py-2 text-xs text-faint">读取设置…</div>
    <div v-else-if="!wd" data-settings-row class="py-2 text-xs text-faint">后端不可达</div>
    <template v-else>
      <SettingsRow label="启用">
        <input
          type="checkbox"
          class="toggle toggle-primary toggle-sm"
          :checked="enabled"
          :disabled="saving"
          @change="(e) => setEnabled((e.target as HTMLInputElement).checked)"
        />
      </SettingsRow>
      <!-- 地址随服务与远程访问状态变化；关闭时空数组，整行隐藏 -->
      <SettingsRow v-if="wd.urls.length" label="地址" stack>
        <div class="flex flex-col">
          <button
            v-for="u in wd.urls"
            :key="u"
            class="flex w-full items-center gap-1.5 rounded-md px-2 py-1 text-left text-xs transition-colors duration-200 hover:bg-base-content/3"
            @click="copyWebdavUrl(u)"
          >
            <Copy :size="13" class="shrink-0 text-faint" />
            <span class="truncate font-mono">{{ u }}</span>
          </button>
        </div>
      </SettingsRow>
    </template>
  </SettingsPanel>
</template>
