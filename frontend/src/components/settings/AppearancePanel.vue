<script setup lang="ts">
import { Moon, Palette, Monitor, Sun } from 'lucide-vue-next'
import { useSettingsStore, type ThemeMode } from '../../stores/settings'
import { useToastStore } from '../../stores/toast'
import { downscaleImage } from '../../utils/image'
import SettingsPanel from './SettingsPanel.vue'
import SettingsRow from './SettingsRow.vue'

const settings = useSettingsStore()
const toast = useToastStore()

const themeOptions: Array<{ key: ThemeMode; label: string; icon: unknown }> = [
  { key: 'auto', label: '跟随系统', icon: Monitor },
  { key: 'light', label: '浅色', icon: Sun },
  { key: 'dark', label: '深色', icon: Moon },
]

async function onBackgroundPick(e: Event) {
  const input = e.target as HTMLInputElement
  const file = input.files?.[0]
  input.value = ''
  if (!file) return
  try {
    // 降采样到 ≤1920px JPEG：避免 dataURL 超出 localStorage 配额导致设置失效
    const dataUrl = await downscaleImage(file)
    const persisted = settings.setBackground(dataUrl)
    if (persisted) {
      toast.success('背景图已更新')
    } else {
      toast.warning('背景图已生效，但本机存储空间不足，刷新后会丢失')
    }
  } catch (err) {
    toast.error(`背景图处理失败：${err instanceof Error ? err.message : '未知错误'}`)
  }
}

function clearBackground() {
  settings.setBackground(null)
  toast.info('已关闭背景图')
}
</script>

<template>
  <SettingsPanel group="appearance" title="外观" :icon="Palette">
    <SettingsRow label="主题">
      <div class="flex gap-1.5">
        <button
          v-for="opt in themeOptions"
          :key="opt.key"
          class="flex items-center gap-1.5 rounded-[0.625rem] px-3 py-1.5 text-[13px] transition-colors duration-200"
          :class="
            settings.mode === opt.key
              ? 'bg-primary/15 text-primary'
              : 'text-dim hover:bg-base-content/3'
          "
          @click="settings.setMode(opt.key)"
        >
          <component :is="opt.icon" :size="15" />
          {{ opt.label }}
        </button>
      </div>
    </SettingsRow>

    <SettingsRow label="玻璃模糊强度" stack>
      <template #meta>
        <span class="text-faint tabular-nums">{{ settings.blur }} px</span>
      </template>
      <input
        type="range"
        min="0"
        max="39"
        :value="settings.blur"
        class="range range-primary range-xs w-full"
        @input="(e) => settings.setBlur(Number((e.target as HTMLInputElement).value))"
      />
    </SettingsRow>

    <SettingsRow label="玻璃透明度" stack>
      <template #meta>
        <span class="text-faint tabular-nums">{{ settings.transparency }} %</span>
      </template>
      <input
        type="range"
        min="0"
        max="70"
        :value="settings.transparency"
        class="range range-primary range-xs w-full"
        @input="(e) => settings.setTransparency(Number((e.target as HTMLInputElement).value))"
      />
      <template #below>
        <div class="relative h-14 overflow-hidden rounded-xl">
          <!-- 高对比条纹垫底：模糊/透明度差异肉眼可辨 -->
          <div class="absolute inset-0 flex">
            <div
              v-for="c in ['#f87171', '#fbbf24', '#4ade80', '#60a5fa', '#c084fc']"
              :key="c"
              class="h-full flex-1"
              :style="{ background: c }"
            />
          </div>
          <div
            class="cirrus-glass absolute inset-0 flex items-center justify-center text-xs text-faint"
          >
            模糊 {{ settings.blur }}px · 透明度 {{ settings.transparency }}%
          </div>
        </div>
      </template>
    </SettingsRow>

    <SettingsRow label="背景图">
      <label class="btn btn-ghost btn-sm rounded-[0.625rem]">
        选择图片
        <input type="file" accept="image/*" class="hidden" @change="onBackgroundPick" />
      </label>
      <button
        v-if="settings.background"
        class="btn btn-ghost btn-sm rounded-[0.625rem]"
        @click="clearBackground"
      >
        关闭
      </button>
      <img
        v-if="settings.background"
        :src="settings.background"
        alt="背景预览"
        class="h-9 w-14 rounded-md object-cover"
      />
    </SettingsRow>
  </SettingsPanel>
</template>
