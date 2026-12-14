<script setup lang="ts">
import { ref } from 'vue'
import { TriangleAlert } from 'lucide-vue-next'
import { uploadLocal } from '../../api/uploads'
import { useDialogsStore, type UploadLocalRequest } from '../../stores/dialogs'
import { useTabsStore } from '../../stores/tabs'
import { useToastStore } from '../../stores/toast'
import GlassModal from '../common/GlassModal.vue'

const props = defineProps<{ req: UploadLocalRequest }>()

const dialogs = useDialogsStore()
const toast = useToastStore()
const tabs = useTabsStore()

const busy = ref(false)

async function submit(force = false) {
  busy.value = true
  try {
    await uploadLocal(props.req.localPath, props.req.remoteDir, force)
    toast.success(`已提交本机上传：${props.req.localPath}`)
    tabs.bumpRefresh()
    dialogs.close()
  } catch (e) {
    const conflict = (e as { isConflict?: boolean }).isConflict === true
    if (!conflict) {
      dialogs.close()
    } else if (!force) {
      busy.value = false
    } else {
      dialogs.close()
    }
  }
}
</script>

<template>
  <GlassModal :open="true" title="上传本机文件" @close="dialogs.close()">
    <div class="flex flex-col gap-3">
      <div class="flex gap-3">
        <TriangleAlert :size="20" class="mt-0.5 shrink-0 text-warning" />
        <div class="text-sm leading-relaxed text-dim">
          后端将直接读取本机文件并上传到云端（单用户可信模型）。
        </div>
      </div>
      <div class="rounded-[0.625rem] bg-base-content/3 p-3 font-mono text-xs break-all">
        <div>本地路径：<span class="text-base-content">{{ req.localPath }}</span></div>
        <div class="mt-1">上传到：<span class="text-base-content">{{ req.remoteDir }}</span></div>
      </div>
    </div>
    <template #footer>
      <button class="btn btn-ghost btn-sm rounded-[0.625rem]" @click="dialogs.close()">取消</button>
      <button class="btn btn-primary btn-sm rounded-[0.625rem]" :disabled="busy" @click="submit(false)">
        确认上传
      </button>
    </template>
  </GlassModal>
</template>
