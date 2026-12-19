<script setup lang="ts">
import { Settings as SettingsIcon } from 'lucide-vue-next'
import GeneralPanel from '../settings/GeneralPanel.vue'
import AppearancePanel from '../settings/AppearancePanel.vue'
import AccountPanel from '../settings/AccountPanel.vue'
import SystemPanel from '../settings/SystemPanel.vue'
import NetworkPanel from '../settings/NetworkPanel.vue'
import WebdavPanel from '../settings/WebdavPanel.vue'
import DavUsersPanel from '../settings/DavUsersPanel.vue'
</script>

<template>
  <!-- 页头送进横幅第 2 行（目标先于本组件挂载、已存在） -->
  <Teleport to="[data-view-header-slot]">
    <div class="flex min-w-0 flex-1 items-center gap-2">
      <SettingsIcon :size="16" class="shrink-0 text-primary" />
      <span class="text-sm font-semibold">设置</span>
    </div>
  </Teleport>

  <!-- 两列面板，整个区域一起滚动（页头在横幅里不动）；内容区窄于 56rem 折成一列 -->
  <div class="flex min-h-0 min-w-0 flex-1 flex-col">
    <div class="@container min-h-0 flex-1 overflow-y-auto">
      <div class="grid grid-cols-1 items-start gap-2 p-2 @3xl:grid-cols-2">
        <div class="flex flex-col gap-2">
          <GeneralPanel />
          <AppearancePanel />
          <AccountPanel />
          <SystemPanel />
        </div>
        <div class="flex flex-col gap-2">
          <NetworkPanel />
          <WebdavPanel />
          <DavUsersPanel />
        </div>
      </div>
    </div>
  </div>
</template>
