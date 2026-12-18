<script setup lang="ts">
import { useDialogsStore } from '../../stores/dialogs'
import ConfirmDialog from './ConfirmDialog.vue'
import PickerDialog from './PickerDialog.vue'
import PreviewModal from './PreviewModal.vue'
import PromptDialog from './PromptDialog.vue'
import PropsDialog from './PropsDialog.vue'
import UploadLocalDialog from './UploadLocalDialog.vue'
import WebdavUserDialog from './WebdavUserDialog.vue'

const dialogs = useDialogsStore()
</script>

<template>
  <!-- 栈里每层各渲染一个：叠放时后开的在 DOM 后面（自然盖住下层），Esc 由 GlassModal 的弹窗栈逐层关 -->
  <template v-for="entry in dialogs.stack" :key="entry.id">
    <PromptDialog v-if="entry.req.kind === 'prompt'" :req="entry.req" />
    <ConfirmDialog v-else-if="entry.req.kind === 'confirm'" :req="entry.req" />
    <PickerDialog v-else-if="entry.req.kind === 'picker'" :req="entry.req" />
    <PreviewModal v-else-if="entry.req.kind === 'preview'" :req="entry.req" />
    <PropsDialog v-else-if="entry.req.kind === 'props'" :req="entry.req" />
    <UploadLocalDialog v-else-if="entry.req.kind === 'uploadLocal'" :req="entry.req" />
    <WebdavUserDialog v-else-if="entry.req.kind === 'webdavUser'" :req="entry.req" />
  </template>
</template>
