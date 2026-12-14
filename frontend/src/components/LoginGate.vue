<script setup lang="ts">
import { ref } from 'vue'
import { Cloud, KeyRound, LoaderCircle, TriangleAlert } from 'lucide-vue-next'
import { useAuthStore } from '../stores/auth'

const auth = useAuthStore()
const token = ref('')

async function login() {
  if (!token.value.trim()) return
  await auth.login(token.value.trim())
}

async function retry() {
  await auth.refresh()
}
</script>

<template>
  <div class="fixed inset-0 z-[100] flex items-center justify-center bg-black/30 p-6 backdrop-blur-sm">
    <div class="cirrus-glass-strong w-full max-w-md rounded-2xl p-6">
      <div class="flex items-center gap-3">
        <div class="flex h-11 w-11 items-center justify-center rounded-2xl bg-primary/15 text-primary">
          <Cloud :size="24" :stroke-width="1.6" />
        </div>
        <div>
          <h1 class="text-lg font-semibold">登录 Cirrus</h1>
          <p class="text-xs text-dim">连接中国移动云盘（139）账号</p>
        </div>
      </div>

      <!-- 后端不可达 -->
      <template v-if="auth.state === 'error'">
        <div class="mt-5 flex flex-col items-center gap-3 rounded-xl bg-base-content/3 px-4 py-6 text-center">
          <TriangleAlert :size="24" class="text-warning" />
          <p class="text-sm text-dim">无法连接到 Cirrus 后端（127.0.0.1:13900）</p>
          <button class="btn btn-primary btn-sm rounded-[0.625rem]" @click="retry">重试</button>
        </div>
      </template>

      <!-- 登录引导 -->
      <template v-else>
        <ol class="mt-5 list-decimal space-y-1.5 pl-5 text-[13px] leading-relaxed text-dim">
          <li>浏览器打开 <span class="font-mono text-base-content">yun.139.com</span> 并登录</li>
          <li>按 <kbd class="kbd kbd-xs">F12</kbd> 打开开发者工具 → Network（网络）标签</li>
          <li>刷新页面，点击任意请求 → Request Headers</li>
          <li>
            复制 <code class="rounded bg-base-content/8 px-1 font-mono text-[12px]">authorization</code>
            的值（或整段 Cookie）粘贴到下方
          </li>
        </ol>

        <div class="mt-4">
          <textarea
            v-model="token"
            rows="3"
            placeholder="粘贴 authorization 值或完整 Cookie 串…"
            class="textarea w-full resize-none rounded-[0.625rem] font-mono text-xs focus:outline-none"
          />
        </div>

        <p v-if="auth.loginError" class="mt-1 text-xs text-error">{{ auth.loginError }}</p>

        <button
          class="btn btn-primary mt-3 w-full rounded-[0.625rem]"
          :disabled="!token.trim() || auth.loginBusy"
          @click="login"
        >
          <KeyRound :size="15" />
          <LoaderCircle v-if="auth.loginBusy" :size="15" class="animate-spin" />
          {{ auth.loginBusy ? '登录中…' : '登录' }}
        </button>

        <p class="mt-3 text-[11px] leading-relaxed text-faint">
          凭据仅保存在本机（%APPDATA%/cirrus），不会进入日志或第三方服务；token 由后端自动续期。
        </p>
      </template>
    </div>
  </div>
</template>
