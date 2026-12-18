<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { AppWindow, Check, Copy, Database, Download, Globe, LoaderCircle, Lock, LogOut, Moon, Monitor, Network, Palette, Pencil, Plus, Power, Sun, Trash2, User } from 'lucide-vue-next'
import { systemApi } from '../../api/system'
import type { AppSettings, SystemInfo, WebdavStatus, WebdavSetRequest, WebdavUser, RemoteStatus, RemoteSetRequest } from '../../api/types'
import { useAuthStore } from '../../stores/auth'
import { useSettingsStore, type ThemeMode } from '../../stores/settings'
import { useDialogsStore } from '../../stores/dialogs'
import { useToastStore } from '../../stores/toast'
import { useUiStore } from '../../stores/ui'
import { useInstallPrompt } from '../../composables/useInstallPrompt'
import { downscaleImage } from '../../utils/image'
import { formatTime } from '../../utils/format'

const settings = useSettingsStore()
const auth = useAuthStore()
const dialogs = useDialogsStore()
const toast = useToastStore()
const ui = useUiStore()

const info = ref<SystemInfo | null>(null)
const infoLoading = ref(true)
const clearing = ref(false)

async function loadInfo() {
  infoLoading.value = true
  try {
    info.value = await systemApi.info()
  } catch {
    info.value = null
  } finally {
    infoLoading.value = false
  }
}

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

// ---------- 应用 ----------
const appSettings = ref<AppSettings | null>(null)
const appLoading = ref(true)

async function loadAppSettings() {
  appLoading.value = true
  try {
    appSettings.value = await systemApi.settings()
  } catch {
    appSettings.value = null
  } finally {
    appLoading.value = false
  }
}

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
const { available: installAvailable, install: promptInstall } = useInstallPrompt(() => void loadInfo())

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

// ---------- WebDAV ----------
const wd = ref<WebdavStatus | null>(null)
const wdLoading = ref(true)
const wdSaving = ref(false)
const wdEnabled = ref(false)
const wdPublic = ref(false)
const wdReadOnly = ref(false)
const wdPort = ref(13980)
const wdUsername = ref('')
const wdPassword = ref('')

async function loadWebdav() {
  wdLoading.value = true
  try {
    wd.value = await systemApi.webdav()
    wdEnabled.value = wd.value.enabled
    wdPublic.value = wd.value.public
    wdReadOnly.value = wd.value.read_only
    wdPort.value = wd.value.port
    wdUsername.value = wd.value.username
    wdPassword.value = ''
  } catch {
    wd.value = null
  } finally {
    wdLoading.value = false
  }
}

/** 密码留空 = 不改；保存会启停服务，启停失败体现在响应的 error 字段 */
async function saveWebdav() {
  if (!wd.value) return
  wdSaving.value = true
  try {
    const body: WebdavSetRequest = {
      enabled: wdEnabled.value,
      public: wdPublic.value,
      read_only: wdReadOnly.value,
      port: wdPort.value,
      username: wdUsername.value.trim(),
    }
    if (wdPassword.value) body.password = wdPassword.value
    wd.value = await systemApi.setWebdav(body)
    wdPassword.value = ''
    // 设置已落盘，但服务可能没起来（端口被占用等）：这时提示原因，不报「已保存」
    if (wd.value.error) toast.error(wd.value.error)
    else toast.success('已保存')
  } catch {
    // 校验失败 http 已弹 toast
  } finally {
    wdSaving.value = false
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

/** 打开添加 / 编辑子用户对话框（user 缺省 = 新建）；保存成功后重拉设置刷新状态 */
function openUserDialog(user?: WebdavUser) {
  dialogs.open({
    kind: 'webdavUser',
    user,
    saved: () => loadWebdav(),
  })
}

function deleteUser(u: WebdavUser) {
  dialogs.open({
    kind: 'confirm',
    title: '删除子用户',
    message: `删除子用户「${u.name}」？`,
    detail: '持有该账号的客户端将无法登录。',
    confirmText: '删除',
    danger: true,
    submit: async () => {
      await systemApi.deleteWebdavUser(u.id)
      await loadWebdav()
    },
  })
}

// ---------- 远程访问 ----------
const remote = ref<RemoteStatus | null>(null)
const remoteLoading = ref(true)
const remoteSaving = ref(false)
const remoteEnabled = ref(false)
const remoteListen = ref<'loopback' | 'public'>('loopback')
const remoteIps = ref('')
const remoteHosts = ref('')
const remotePassword = ref('')
/** 保存失败的原因（client 已 toast，卡里同时展示） */
const remoteError = ref('')

/** 多行文本 → 白名单数组：按行拆、去空白、丢空行 */
function splitLines(text: string): string[] {
  return text
    .split('\n')
    .map((s) => s.trim())
    .filter(Boolean)
}

/** 数组 → 多行文本 */
function joinLines(items: string[] | undefined): string {
  return (items ?? []).join('\n')
}

function adoptRemote(r: RemoteStatus) {
  remote.value = r
  remoteEnabled.value = r.enabled
  remoteListen.value = r.listen
  remoteIps.value = joinLines(r.allowed_ips)
  remoteHosts.value = joinLines(r.allowed_hosts)
  remotePassword.value = ''
}

async function loadRemote() {
  remoteLoading.value = true
  remoteError.value = ''
  try {
    adoptRemote(await systemApi.remote())
  } catch {
    remote.value = null
  } finally {
    remoteLoading.value = false
  }
}

/** 密码留空 = 不改；校验失败 client 已弹 toast，原因同时显示在卡里 */
async function saveRemote() {
  if (!remote.value) return
  remoteSaving.value = true
  remoteError.value = ''
  try {
    const body: RemoteSetRequest = {
      enabled: remoteEnabled.value,
      listen: remoteListen.value,
      allowed_ips: splitLines(remoteIps.value),
      allowed_hosts: splitLines(remoteHosts.value),
    }
    if (remotePassword.value) body.password = remotePassword.value
    adoptRemote(await systemApi.setRemote(body))
    toast.success('已保存')
  } catch (e) {
    remoteError.value = e instanceof Error ? e.message : '保存失败'
  } finally {
    remoteSaving.value = false
  }
}

onMounted(() => {
  loadInfo()
  loadAppSettings()
  loadWebdav()
  loadRemote()
  // 进入设置页时静默刷新账号状态：token 可能刚被后台自动续期
  void auth.refresh(true)
})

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
  <div class="h-full overflow-auto p-4">
    <div class="mx-auto flex max-w-2xl flex-col gap-4">
      <!-- 应用 -->
      <section class="cirrus-glass rounded-2xl p-5">
        <h2 class="flex items-center gap-2 text-sm font-semibold">
          <AppWindow :size="16" class="text-primary" />
          应用
        </h2>

        <div class="mt-3 flex flex-col gap-2.5 text-xs">
          <label v-if="notifySupported" class="flex items-center justify-between gap-3">
            <span>任务完成通知</span>
            <input
              type="checkbox"
              class="toggle toggle-primary toggle-sm"
              :checked="settings.transferNotify"
              @change="onNotifyToggle"
            />
          </label>
          <template v-if="appLoading">
            <div class="flex items-center gap-2 text-faint">
              <LoaderCircle :size="13" class="animate-spin" />
              读取设置…
            </div>
          </template>
          <template v-else-if="appSettings">
            <!-- 托盘不可用的平台没有开机自启，整项隐藏 -->
            <label v-if="info?.tray" class="flex items-center justify-between gap-3">
              <span>开机自启</span>
              <input
                type="checkbox"
                class="toggle toggle-primary toggle-sm"
                :checked="appSettings.autostart"
                @change="(e) => setAppSetting('autostart', (e.target as HTMLInputElement).checked)"
              />
            </label>
            <label class="flex items-center justify-between gap-3">
              <span>启动时打开窗口</span>
              <input
                type="checkbox"
                class="toggle toggle-primary toggle-sm"
                :checked="appSettings.auto_open"
                @change="(e) => setAppSetting('auto_open', (e.target as HTMLInputElement).checked)"
              />
            </label>
          </template>
          <div v-else class="text-faint">后端不可达</div>
        </div>

        <div class="mt-4 flex items-center gap-2">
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
        </div>
      </section>

      <!-- 外观 -->
      <section class="cirrus-glass rounded-2xl p-5">
        <h2 class="flex items-center gap-2 text-sm font-semibold">
          <Palette :size="16" class="text-primary" />
          外观
        </h2>

        <div class="mt-4">
          <div class="text-xs text-dim">主题</div>
          <div class="mt-1.5 flex gap-1.5">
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
        </div>

        <div class="mt-4">
          <div class="flex items-center justify-between text-xs text-dim">
            <span>玻璃模糊强度</span>
            <span class="tabular-nums">{{ settings.blur }} px</span>
          </div>
          <input
            type="range"
            min="0"
            max="39"
            :value="settings.blur"
            class="range range-primary range-xs mt-1.5 w-full"
            @input="(e) => settings.setBlur(Number((e.target as HTMLInputElement).value))"
          />

          <div class="mt-3 flex items-center justify-between text-xs text-dim">
            <span>玻璃透明度</span>
            <span class="tabular-nums">{{ settings.transparency }} %</span>
          </div>
          <input
            type="range"
            min="0"
            max="70"
            :value="settings.transparency"
            class="range range-primary range-xs mt-1.5 w-full"
            @input="(e) => settings.setTransparency(Number((e.target as HTMLInputElement).value))"
          />
          <div class="relative mt-2 h-14 overflow-hidden rounded-xl">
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
        </div>

        <div class="mt-4">
          <div class="text-xs text-dim">背景图</div>
          <div class="mt-1.5 flex items-center gap-2">
            <label class="btn btn-ghost btn-sm rounded-[0.625rem]">
              选择图片
              <input type="file" accept="image/*" class="hidden" @change="onBackgroundPick" />
            </label>
            <button
              v-if="settings.background"
              class="btn btn-ghost btn-sm rounded-[0.625rem]"
              @click="clearBackground"
            >
              关闭背景
            </button>
            <img
              v-if="settings.background"
              :src="settings.background"
              alt="背景预览"
              class="h-9 w-14 rounded-md object-cover"
            />
          </div>
        </div>
      </section>

      <!-- 账号 -->
      <section class="cirrus-glass rounded-2xl p-5">
        <h2 class="flex items-center gap-2 text-sm font-semibold">
          <User :size="16" class="text-primary" />
          账号
        </h2>
        <div class="mt-3 space-y-1 text-xs text-dim">
          <div>账号：{{ auth.account }}</div>
          <div>token 到期：{{ formatTime(auth.tokenExpire) }}</div>
          <div v-if="auth.refreshFrom">自动续期：{{ formatTime(auth.refreshFrom) }} 起</div>
        </div>
        <div class="mt-3">
          <button class="btn btn-error btn-outline btn-sm rounded-[0.625rem]" @click="logout">
            <LogOut :size="14" />
            退出登录
          </button>
        </div>
      </section>

      <!-- WebDAV -->
      <section class="cirrus-glass rounded-2xl p-5">
        <h2 class="flex items-center gap-2 text-sm font-semibold">
          <Network :size="16" class="text-primary" />
          WebDAV
        </h2>
        <div v-if="wdLoading" class="mt-3 flex items-center gap-2 text-xs text-faint">
          <LoaderCircle :size="13" class="animate-spin" />
          读取设置…
        </div>
        <div v-else-if="!wd" class="mt-3 text-xs text-faint">后端不可达</div>
        <template v-else>
          <div class="mt-3 flex flex-col gap-2 text-xs">
            <label class="flex items-center gap-2">
              <input v-model="wdEnabled" type="checkbox" class="checkbox checkbox-sm checkbox-primary" />
              启用
            </label>
            <label class="flex items-center gap-2" :class="wdEnabled ? 'cursor-pointer' : 'opacity-50'">
              <input
                v-model="wdPublic"
                type="checkbox"
                class="checkbox checkbox-sm checkbox-primary"
                :disabled="!wdEnabled"
              />
              公网访问
            </label>
            <label class="flex items-center gap-2" :class="wdEnabled ? 'cursor-pointer' : 'opacity-50'">
              <input
                v-model="wdReadOnly"
                type="checkbox"
                class="checkbox checkbox-sm checkbox-primary"
                :disabled="!wdEnabled"
              />
              只读
            </label>
          </div>

          <div class="mt-4 grid gap-3 sm:grid-cols-2">
            <div>
              <div class="text-xs text-dim">端口</div>
              <input
                type="number"
                min="1"
                max="65535"
                class="input input-sm mt-1 h-7 min-h-0 w-full rounded-[0.625rem] font-mono text-xs"
                :value="wdPort"
                @change="(e) => (wdPort = Number((e.target as HTMLInputElement).value))"
              />
            </div>
            <div>
              <div class="text-xs text-dim">账号</div>
              <input
                v-model="wdUsername"
                type="text"
                class="input input-sm mt-1 h-7 min-h-0 w-full rounded-[0.625rem] text-xs"
              />
            </div>
            <div class="sm:col-span-2">
              <div class="text-xs text-dim">密码</div>
              <div class="relative mt-1">
                <input
                  v-model="wdPassword"
                  type="password"
                  autocomplete="new-password"
                  class="input input-sm h-7 min-h-0 w-full rounded-[0.625rem] text-xs"
                />
                <Check
                  v-if="wd.password_set"
                  :size="14"
                  class="pointer-events-none absolute top-1/2 right-2.5 -translate-y-1/2 text-success"
                />
              </div>
            </div>
          </div>

          <div v-if="wdPublic && wdEnabled" class="mt-3 rounded-xl bg-warning/10 px-3 py-2 text-xs text-warning">
            公网访问为明文 HTTP
          </div>

          <div v-if="wd.error" class="mt-3 rounded-xl bg-error/10 px-3 py-2 text-xs break-all text-error">
            {{ wd.error }}
          </div>

          <div v-if="wd.running && wd.urls.length" class="mt-3">
            <div class="text-xs text-dim">地址</div>
            <div class="mt-1 space-y-0.5">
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
          </div>

          <div class="mt-4 flex justify-end">
            <button
              class="btn btn-primary btn-sm rounded-[0.625rem]"
              :disabled="wdSaving || !wd"
              @click="saveWebdav"
            >
              <LoaderCircle v-if="wdSaving" :size="14" class="animate-spin" />
              保存
            </button>
          </div>

          <!-- 子用户：独立的登录账号，不受上面的「启用」影响（没启用服务也能先建） -->
          <div class="mt-4 border-t border-base-border pt-4">
            <div class="flex items-center justify-between">
              <div class="text-xs text-dim">子用户</div>
              <button class="btn btn-ghost btn-sm rounded-[0.625rem]" @click="openUserDialog()">
                <Plus :size="14" />
                添加子用户
              </button>
            </div>
            <div v-if="!wd.users.length" class="mt-2 text-xs text-faint">没有子用户</div>
            <div v-else class="mt-1 space-y-0.5">
              <div
                v-for="u in wd.users"
                :key="u.id"
                class="flex min-w-0 items-center gap-2 rounded-md px-2 py-1 text-xs transition-colors duration-200 hover:bg-base-content/3"
              >
                <span class="min-w-0 truncate font-mono">{{ u.name }}</span>
                <span class="ml-auto min-w-0 truncate text-faint" :title="u.root">{{ u.root }}</span>
                <Lock v-if="u.read_only" :size="13" class="shrink-0 text-faint" title="只读" />
                <button class="icon-btn h-6 w-6" title="编辑" @click="openUserDialog(u)">
                  <Pencil :size="13" />
                </button>
                <button class="icon-btn h-6 w-6" title="删除" @click="deleteUser(u)">
                  <Trash2 :size="13" />
                </button>
              </div>
            </div>
          </div>
        </template>
      </section>

      <!-- 远程访问 -->
      <section class="cirrus-glass rounded-2xl p-5">
        <h2 class="flex items-center gap-2 text-sm font-semibold">
          <Globe :size="16" class="text-primary" />
          远程访问
        </h2>
        <div v-if="remoteLoading" class="mt-3 flex items-center gap-2 text-xs text-faint">
          <LoaderCircle :size="13" class="animate-spin" />
          读取设置…
        </div>
        <div v-else-if="!remote" class="mt-3 text-xs text-faint">后端不可达</div>
        <template v-else>
          <div class="mt-3 flex flex-col gap-2 text-xs">
            <label class="flex items-center gap-2">
              <input v-model="remoteEnabled" type="checkbox" class="checkbox checkbox-sm checkbox-primary" />
              启用
            </label>
            <div :class="remoteEnabled ? '' : 'opacity-50'">
              <div class="text-xs text-dim">监听</div>
              <div class="mt-1 flex items-center gap-4">
                <label class="flex items-center gap-2">
                  <input
                    v-model="remoteListen"
                    type="radio"
                    value="loopback"
                    class="radio radio-sm radio-primary"
                    :disabled="!remoteEnabled"
                  />
                  仅本机
                </label>
                <label class="flex items-center gap-2">
                  <input
                    v-model="remoteListen"
                    type="radio"
                    value="public"
                    class="radio radio-sm radio-primary"
                    :disabled="!remoteEnabled"
                  />
                  公网
                </label>
              </div>
            </div>
            <div>
              <div class="text-xs text-dim">白名单 IP</div>
              <textarea
                v-model="remoteIps"
                rows="3"
                placeholder="每行一个 IP 或网段"
                class="textarea textarea-sm mt-1 w-full resize-y rounded-[0.625rem] font-mono text-xs"
              ></textarea>
            </div>
            <div>
              <div class="text-xs text-dim">白名单域名</div>
              <textarea
                v-model="remoteHosts"
                rows="3"
                placeholder="每行一个域名"
                class="textarea textarea-sm mt-1 w-full resize-y rounded-[0.625rem] font-mono text-xs"
              ></textarea>
            </div>
            <div>
              <div class="text-xs text-dim">访问密码</div>
              <div class="relative mt-1">
                <input
                  v-model="remotePassword"
                  type="password"
                  autocomplete="new-password"
                  class="input input-sm h-7 min-h-0 w-full rounded-[0.625rem] text-xs"
                />
                <Check
                  v-if="remote.password_set"
                  :size="14"
                  class="pointer-events-none absolute top-1/2 right-2.5 -translate-y-1/2 text-success"
                />
              </div>
            </div>
          </div>

          <div
            v-if="remoteEnabled && remoteListen === 'public'"
            class="mt-3 rounded-xl bg-warning/10 px-3 py-2 text-xs text-warning"
          >
            公网访问为明文 HTTP
          </div>
          <div v-else-if="remoteEnabled" class="mt-3 rounded-xl bg-base-content/3 px-3 py-2 text-xs text-dim">
            反向代理 / 穿透须透传 Host
          </div>

          <div v-if="remoteError" class="mt-3 rounded-xl bg-error/10 px-3 py-2 text-xs break-all text-error">
            {{ remoteError }}
          </div>

          <div class="mt-4 flex justify-end">
            <button
              class="btn btn-primary btn-sm rounded-[0.625rem]"
              :disabled="remoteSaving || !remote"
              @click="saveRemote"
            >
              <LoaderCircle v-if="remoteSaving" :size="14" class="animate-spin" />
              保存
            </button>
          </div>
        </template>
      </section>

      <!-- 系统 -->
      <section class="cirrus-glass rounded-2xl p-5">
        <h2 class="flex items-center gap-2 text-sm font-semibold">
          <Database :size="16" class="text-primary" />
          系统
        </h2>
        <div v-if="infoLoading" class="mt-3 flex items-center gap-2 text-xs text-faint">
          <LoaderCircle :size="13" class="animate-spin" />
          读取系统信息…
        </div>
        <div v-else-if="info" class="mt-3 space-y-1 text-xs text-dim">
          <div>版本：{{ info.version || '-' }}</div>
          <div v-if="info.port != null">端口：{{ info.port }}</div>
          <div class="break-all">缓存目录：{{ info.cache_dir || '-' }}</div>
          <div v-if="info.log_path" class="break-all">日志：{{ info.log_path }}</div>
        </div>
        <div v-else class="mt-3 text-xs text-faint">后端不可达</div>
        <div class="mt-3">
          <button
            class="btn btn-ghost btn-sm rounded-[0.625rem]"
            :disabled="clearing || !info"
            @click="clearCache"
          >
            <Trash2 :size="14" />
            清空缓存
          </button>
        </div>
      </section>

      <p class="pb-2 text-center text-[11px] text-faint">
        Cirrus — 第三方中国移动云盘（139）客户端 · 仅监听 127.0.0.1
      </p>
    </div>
  </div>
</template>
