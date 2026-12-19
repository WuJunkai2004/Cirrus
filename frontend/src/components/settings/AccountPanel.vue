<script setup lang="ts">
import { LogOut, UserRound } from 'lucide-vue-next'
import { useAuthStore } from '../../stores/auth'
import { useDialogsStore } from '../../stores/dialogs'
import { formatTime } from '../../utils/format'
import SettingsPanel from './SettingsPanel.vue'
import SettingsRow from './SettingsRow.vue'

const auth = useAuthStore()
const dialogs = useDialogsStore()

function logout() {
  dialogs.open({
    kind: 'confirm',
    title: '退出登录',
    message: '将清除本机保存的凭据（%APPDATA%/cirrus），需要重新登录。',
    confirmText: '退出',
    danger: true,
    submit: () => auth.logout(),
  })
}
</script>

<template>
  <SettingsPanel group="account" title="139 账号" :icon="UserRound">
    <template #actions>
      <button class="btn btn-error btn-outline btn-sm rounded-[0.625rem]" @click="logout">
        <LogOut :size="14" />
        退出登录
      </button>
    </template>

    <SettingsRow label="账号">
      <span class="font-mono text-faint">{{ auth.account }}</span>
    </SettingsRow>
    <SettingsRow label="token 到期">
      <span class="text-faint tabular-nums">{{ formatTime(auth.tokenExpire) }}</span>
    </SettingsRow>
    <!-- 自动续期窗口 = 到期前 7 天，只有已知到期时间才显示 -->
    <SettingsRow v-if="auth.refreshFrom" label="自动续期">
      <span class="text-faint tabular-nums">{{ formatTime(auth.refreshFrom) }} 起</span>
    </SettingsRow>
  </SettingsPanel>
</template>
