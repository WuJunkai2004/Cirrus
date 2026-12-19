<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { Check, Globe } from 'lucide-vue-next'
import { systemApi } from '../../api/system'
import type { RemoteSetRequest, RemoteStatus } from '../../api/types'
import SettingsPanel from './SettingsPanel.vue'
import SettingsRow from './SettingsRow.vue'
import TagInput from '../common/TagInput.vue'

const remote = ref<RemoteStatus | null>(null)
const loading = ref(true)
/** 有请求在途：只用于禁用「允许远程连接」开关（换绑请求慢，避免重入） */
const saving = ref(false)
const enabled = ref(false)
const ips = ref<string[]>([])
const hosts = ref<string[]>([])
const password = ref('')
/** 保存失败的原因（client 已 toast，面板里同时展示） */
const error = ref('')

function adopt(r: RemoteStatus) {
  remote.value = r
  enabled.value = r.enabled
  // 拷贝一份：TagInput 按不可变约定发新数组，不与后端返回共享引用
  ips.value = [...(r.allowed_ips ?? [])]
  hosts.value = [...(r.allowed_hosts ?? [])]
  password.value = ''
}

onMounted(async () => {
  loading.value = true
  error.value = ''
  try {
    adopt(await systemApi.remote())
  } catch {
    remote.value = null
  } finally {
    loading.value = false
  }
})

/**
 * 全部即存：每次控件变化发一次 PUT，没有「保存」按钮。
 * 并发策略：所有 PUT 经同一条 promise 链串行发出（后发的请求不会被先发的响应覆盖，
 * 快速连续增删标签不会丢更新）；带自增序号，回读只采纳「最新一次发出」的请求的结果——
 * 中途请求的结果被丢弃，最后一次 PUT 的状态就是终态。只有最新一次请求失败才在面板里
 * 显示错误并回读（GET 服务端状态覆盖本地 = 控件回弹）；期间用户又有操作则不回弹。
 * 用户再次操作（任何 pushRemote）先清掉上一次的错误。
 */
let putSeq = 0
let queue: Promise<void> = Promise.resolve()

function pushRemote(apply?: (body: RemoteSetRequest) => void) {
  if (!remote.value || loading.value) return
  const seq = ++putSeq
  error.value = ''
  saving.value = true
  const body: RemoteSetRequest = {
    enabled: enabled.value,
    allowed_ips: [...ips.value],
    allowed_hosts: [...hosts.value],
  }
  apply?.(body)
  queue = queue.then(async () => {
    try {
      const r = await systemApi.setRemote(body)
      if (seq === putSeq) adopt(r)
    } catch (e) {
      if (seq === putSeq) {
        error.value = e instanceof Error ? e.message : '保存失败'
        try {
          const r = await systemApi.remote()
          // 回读期间用户没再操作才回弹；否则交给后续请求的结果
          if (seq === putSeq) adopt(r)
        } catch {
          /* 后端不可达：保留错误提示 */
        }
      }
    } finally {
      if (seq === putSeq) saving.value = false
    }
  })
}

function setEnabled(v: boolean) {
  enabled.value = v
  pushRemote()
}

function setIps(v: string[]) {
  ips.value = v
  pushRemote()
}

function setHosts(v: string[]) {
  hosts.value = v
  pushRemote()
}

/** 密码失焦 / 回车提交（change 只在值变过且失焦时触发）；空值 = 不改，不发请求 */
function commitPassword(e: Event) {
  const val = (e.target as HTMLInputElement).value
  password.value = val
  if (!val) return
  pushRemote((body) => {
    body.password = val
  })
}

/** 回车 = 提交：blur 让 change 触发，与失焦走同一条路径 */
function submitPasswordOnEnter(e: KeyboardEvent) {
  ;(e.target as HTMLInputElement).blur()
}
</script>

<template>
  <SettingsPanel group="network" title="网络" :icon="Globe">
    <div v-if="loading" data-settings-row class="py-2 text-xs text-faint">读取设置…</div>
    <div v-else-if="!remote" data-settings-row class="py-2 text-xs text-faint">后端不可达</div>
    <template v-else>
      <SettingsRow label="允许远程连接">
        <input
          type="checkbox"
          class="toggle toggle-primary toggle-sm"
          :checked="enabled"
          :disabled="saving"
          @change="(e) => setEnabled((e.target as HTMLInputElement).checked)"
        />
        <template #below>
          <div
            v-if="enabled"
            class="rounded-xl bg-warning/10 px-3 py-2 text-xs text-warning"
          >
            公网访问为明文 HTTP
          </div>
        </template>
      </SettingsRow>
      <SettingsRow label="白名单 IP">
        <TagInput
          :model-value="ips"
          data-tag-input="ips"
          class="w-full max-w-md"
          @update:model-value="setIps"
        />
      </SettingsRow>
      <SettingsRow label="白名单域名">
        <TagInput
          :model-value="hosts"
          data-tag-input="hosts"
          class="w-full max-w-md"
          @update:model-value="setHosts"
        />
      </SettingsRow>
      <SettingsRow label="访问密码">
        <div class="relative w-56 max-w-full">
          <input
            :value="password"
            type="password"
            autocomplete="new-password"
            class="input input-sm h-7 min-h-0 w-full rounded-[0.625rem] text-xs"
            @change="commitPassword"
            @keydown.enter.prevent="submitPasswordOnEnter"
          />
          <Check
            v-if="remote.password_set"
            :size="14"
            class="pointer-events-none absolute top-1/2 right-2.5 -translate-y-1/2 text-success"
          />
        </div>
      </SettingsRow>

      <div
        v-if="error"
        class="mt-2 rounded-xl bg-error/10 px-3 py-2 text-xs break-all text-error"
      >
        {{ error }}
      </div>
    </template>
  </SettingsPanel>
</template>
