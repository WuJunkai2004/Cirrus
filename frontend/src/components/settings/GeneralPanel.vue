<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { AppWindow, Download, Power } from 'lucide-vue-next'
import { systemApi } from '../../api/system'
import type { AppSettings, SystemInfo } from '../../api/types'
import { useSettingsStore } from '../../stores/settings'
import { useDialogsStore } from '../../stores/dialogs'
import { useToastStore } from '../../stores/toast'
import { useUiStore } from '../../stores/ui'
import { useInstallPrompt } from '../../composables/useInstallPrompt'
import SettingsPanel from './SettingsPanel.vue'
import SettingsRow from './SettingsRow.vue'

const settings = useSettingsStore()
const dialogs = useDialogsStore()
const toast = useToastStore()
const ui = useUiStore()

const info = ref<SystemInfo | null>(null)
const appSettings = ref<AppSettings | null>(null)
const appLoading = ref(true)

onMounted(async () => {
  try {
    info.value = await systemApi.info()
  } catch {
    info.value = null
  }
  try {
    appSettings.value = await systemApi.settings()
  } catch {
    appSettings.value = null
  } finally {
    appLoading.value = false
  }
})

/** 切换启动设置；失败时回弹（错误 toast 由 client 统一处理） */
async function setAppSetting(key: 'autostart' | 'auto_open', value: boolean) {
  const prev = appSettings.value
  if (!prev) return
  appSettings.value = { ...prev, [key]: value }
  try {
    appSettings.value = await systemApi.setSettings(appSettings.value)
  } catch {
    appSettings.value = prev
  }
}

const notifySupported = 'Notification' in window

/** 开启时请求通知权限；被拒绝则回弹并提示一次 */
async function onNotifyToggle(e: Event) {
  const box = e.target as HTMLInputElement
  if (!box.checked) {
    settings.setTransferNotify(false)
    return
  }
  let perm: NotificationPermission = 'denied'
  try {
    perm = await Notification.requestPermission()
  } catch {
    /* 权限接口异常按拒绝处理 */
  }
  if (perm === 'granted') {
    settings.setTransferNotify(true)
  } else {
    box.checked = false
    toast.warning('通知权限被拒绝')
  }
}

// 安装引导：appinstalled 后重拉系统信息，按钮随 app_installed 消失
const { available: installAvailable, install: promptInstall } = useInstallPrompt(() => {
  systemApi
    .info()
    .then((i) => (info.value = i))
    .catch(() => {})
})

function quitApp() {
  dialogs.open({
    kind: 'confirm',
    title: '退出 Cirrus',
    message: '将退出 Cirrus 后台程序。',
    confirmText: '退出',
    danger: true,
    submit: async () => {
      try {
        await systemApi.quit()
      } catch {
        /* 后端已停止或不可达，同样进入退出状态 */
      }
      ui.exited = true
    },
  })
}
</script>

<template>
  <SettingsPanel group="general" title="常规" :icon="AppWindow">
    <template #actions>
      <button
        v-if="installAvailable && info && !info.app_installed"
        class="btn btn-ghost btn-sm rounded-[0.625rem]"
        @click="promptInstall"
      >
        <Download :size="14" />
        安装应用
      </button>
      <button class="btn btn-error btn-outline btn-sm rounded-[0.625rem]" @click="quitApp">
        <Power :size="14" />
        退出 Cirrus
      </button>
    </template>

    <SettingsRow v-if="notifySupported" label="任务完成通知">
      <input
        type="checkbox"
        class="toggle toggle-primary toggle-sm"
        :checked="settings.transferNotify"
        @change="onNotifyToggle"
      />
    </SettingsRow>
    <div v-if="appLoading" data-settings-row class="py-2 text-xs text-faint">读取设置…</div>
    <template v-else-if="appSettings">
      <!-- 托盘不可用的平台没有开机自启，整项隐藏 -->
      <SettingsRow v-if="info?.tray" label="开机自启">
        <input
          type="checkbox"
          class="toggle toggle-primary toggle-sm"
          :checked="appSettings.autostart"
          @change="(e) => setAppSetting('autostart', (e.target as HTMLInputElement).checked)"
        />
      </SettingsRow>
      <SettingsRow label="启动时打开窗口">
        <input
          type="checkbox"
          class="toggle toggle-primary toggle-sm"
          :checked="appSettings.auto_open"
          @change="(e) => setAppSetting('auto_open', (e.target as HTMLInputElement).checked)"
        />
      </SettingsRow>
    </template>
    <div v-else data-settings-row class="py-2 text-xs text-faint">后端不可达</div>
  </SettingsPanel>
</template>
