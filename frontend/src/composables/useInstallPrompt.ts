import { ref } from 'vue'

/** Chromium 的应用安装事件（非标准 API，自行声明类型） */
export interface BeforeInstallPromptEvent extends Event {
  prompt: () => Promise<void>
  userChoice: Promise<{ outcome: 'accepted' | 'dismissed'; platform: string }>
}

const available = ref(false)
let deferred: BeforeInstallPromptEvent | null = null
let onInstalled: (() => void) | null = null

// 模块加载即监听：beforeinstallprompt 可能早于 Vue 挂载触发，错过就不再来
window.addEventListener('beforeinstallprompt', (e) => {
  e.preventDefault()
  deferred = e as BeforeInstallPromptEvent
  available.value = true
})
window.addEventListener('appinstalled', () => {
  deferred = null
  available.value = false
  onInstalled?.()
})

/** 安装引导：available = 浏览器支持安装且当前未安装 */
export function useInstallPrompt(installed?: () => void) {
  if (installed) onInstalled = installed
  return {
    available,
    install: async () => {
      if (!deferred) return
      await deferred.prompt()
      const choice = await deferred.userChoice
      if (choice.outcome === 'accepted') {
        deferred = null
        available.value = false
      }
    },
  }
}
