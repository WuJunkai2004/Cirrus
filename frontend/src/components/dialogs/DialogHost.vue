<script setup lang="ts">
import { computed } from 'vue'
import { useDialogsStore } from '../../stores/dialogs'
import ConfirmDialog from './ConfirmDialog.vue'
import PickerDialog from './PickerDialog.vue'
import PreviewModal from './PreviewModal.vue'
import PromptDialog from './PromptDialog.vue'
import PropsDialog from './PropsDialog.vue'
import UploadLocalDialog from './UploadLocalDialog.vue'

const dialogs = useDialogsStore()
const current = computed(() => dialogs.current)
</script>

<template>
  <PromptDialog v-if="current?.kind === 'prompt'" :req="current" />
  <ConfirmDialog v-else-if="current?.kind === 'confirm'" :req="current" />
  <PickerDialog v-else-if="current?.kind === 'picker'" :req="current" />
  <PreviewModal v-else-if="current?.kind === 'preview'" :req="current" />
  <PropsDialog v-else-if="current?.kind === 'props'" :req="current" />
  <UploadLocalDialog v-else-if="current?.kind === 'uploadLocal'" :req="current" />
</template>
