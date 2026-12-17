import { watch } from 'vue'
import { registerSW } from 'virtual:pwa-register'
import { apiInFlight } from '../api/client'
import { useContextMenuStore } from '../stores/context'
import { useDialogsStore } from '../stores/dialogs'
import { useTransferStore } from '../stores/transfer'

/** 更新检查间隔（分钟级） */
const CHECK_INTERVAL = 15 * 60 * 1000
/** 焦点 / 重新可见触发的检查节流 */
const CHECK_THROTTLE = 30 * 1000
/** 重载冷却窗口：刚为新版本重载过，窗口期内不再触发第二次重载 */
const RELOAD_COOLDOWN = 30 * 1000
/** 前台距最近一次输入事件不足该时长绝不重载（弹窗确认、回车提交、切回窗口的第一下都在窗口内） */
const INPUT_QUIET = 3 * 1000
/** 重载前写入 sessionStorage 的时间戳标记，供重载后的新页面识别 */
const RELOAD_MARKER = 'cirrus.sw-reload'

let registration: ServiceWorkerRegistration | null = null
/** 新 SW 已激活待重载 */
let pendingReload = false
let lastCheck = 0
let cooldownUntil = 0
/** 最近一次输入事件（keydown / pointerdown / pointerup / paste）时刻 */
let lastInputAt = 0
/** 挂起期间的一次性顺延定时器（安静窗口到点再判断；最多一个） */
let quietTimer = 0
/** 冷却窗口到点补判断的一次性定时器（最多一个） */
let cooldownTimer = 0

function typing(): boolean {
  const el = document.activeElement
  if (!(el instanceof HTMLElement)) return false
  return el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement || el.isContentEditable
}

/** 界面处于「刷新会打断用户」的状态 */
function busy(): boolean {
  return (
    useDialogsStore().current !== null ||
    useContextMenuStore().open ||
    useTransferStore().activeCount > 0 ||
    apiInFlight() > 0 ||
    typing()
  )
}

function reloadNow(): void {
  sessionStorage.setItem(RELOAD_MARKER, String(Date.now()))
  window.location.reload()
}

/** 安静窗口到点再判断一次；期间若又有输入 / 请求，到点时仍不满足会再次顺延 */
function armQuietCheck(): void {
  if (quietTimer) window.clearTimeout(quietTimer)
  quietTimer = window.setTimeout(() => {
    quietTimer = 0
    maybeReload()
  }, INPUT_QUIET)
}

/** 冷却窗口结束时补一次判断（只在进入冷却时武装一次） */
function armCooldownCheck(): void {
  if (cooldownTimer) return
  cooldownTimer = window.setTimeout(() => {
    cooldownTimer = 0
    maybeReload()
  }, cooldownUntil - Date.now())
}

function maybeReload(): void {
  if (!pendingReload) return
  if (Date.now() < cooldownUntil) {
    // 冷却期内：到点补判断，不依赖下一个外部事件
    armCooldownCheck()
    return
  }
  if (document.visibilityState === 'hidden') {
    // 后台时弹窗 / 焦点不再是障碍；但浏览器发起的上传、还没返回的请求不能打断
    // （上传结束时 store 的 watch 会补判断；请求在途则过一会儿再看）
    if (useTransferStore().activeCount > 0) return
    if (apiInFlight() === 0) reloadNow()
    else armQuietCheck()
    return
  }
  // 前台：刚操作过（3 秒内）或有请求在途都不重载——点「确定」后发出的请求、
  // 回车提交的重命名不能被打断
  if (Date.now() - lastInputAt < INPUT_QUIET || busy()) {
    armQuietCheck()
    return
  }
  reloadNow()
}

/** 主动让 SW 检查更新（短时间节流，避免 focus 与 visibilitychange 连续触发重复请求） */
function checkUpdate(): void {
  const now = Date.now()
  if (now - lastCheck < CHECK_THROTTLE) return
  lastCheck = now
  void registration?.update().catch(() => {
    /* 离线等场景静默 */
  })
}

/**
 * 前端自更新：新版本部署后，已打开的窗口（PWA / 浏览器标签页）自动换到新版本。
 *
 * - 注册走 `virtual:pwa-register`（`registerType` 保持 autoUpdate，新 SW 带 skipWaiting + clientsClaim）。
 * - 发现更新：页面加载时、每 15 分钟、页面重新可见 / 获得焦点时调 `registration.update()`。
 * - 换版本：新 SW 接管时重载页面，但只在安全时机（无弹窗、无右键菜单、焦点不在
 *   输入控件、无进行中的传输任务与在途请求、前台 3 秒内没有输入事件）；不安全就挂起，
 *   等状态变化或安静窗口到点再试；页面在后台且没有进行中的浏览器端上传、没有请求在途时直接重载。
 * - 防重载循环：重载前在 sessionStorage 留时间戳，重载后的新页面在冷却窗口内
 *   不再自动重载（到点补判断）；一次激活事件最多导致一次重载。
 */
export function startAppUpdate(): () => void {
  const markedAt = Number(sessionStorage.getItem(RELOAD_MARKER) ?? 0)
  sessionStorage.removeItem(RELOAD_MARKER)
  if (markedAt && Date.now() - markedAt < RELOAD_COOLDOWN) {
    cooldownUntil = Date.now() + RELOAD_COOLDOWN
  }

  registerSW({
    immediate: true,
    onRegisteredSW: (_url, reg) => {
      registration = reg ?? null
      checkUpdate() // 页面加载时先查一次
    },
    onRegisterError: () => {
      /* 不支持 SW 的环境，静默 */
    },
    // 新 SW 已激活并接管（对应旧版 SW 的 controllerchange 时点）
    onNeedReload: () => {
      pendingReload = true
      maybeReload()
    },
  })

  const timer = window.setInterval(checkUpdate, CHECK_INTERVAL)
  const onWake = (): void => {
    checkUpdate()
    maybeReload()
  }
  const onVisibility = (): void => {
    if (document.visibilityState === 'visible') onWake()
  }
  document.addEventListener('visibilitychange', onVisibility)
  window.addEventListener('focus', onWake)

  // 用户输入印记：捕获阶段记录（弹窗按钮、回车提交、拖放落点、粘贴都算刚操作过）
  const markInput = (): void => {
    lastInputAt = Date.now()
  }
  const inputEvents = ['keydown', 'pointerdown', 'pointerup', 'paste'] as const
  for (const type of inputEvents) document.addEventListener(type, markInput, true)

  // 挂起待重载时跟随界面状态变化重试：由用户操作驱动，不做高频轮询
  const dialogs = useDialogsStore()
  const context = useContextMenuStore()
  const transfer = useTransferStore()
  watch(
    () => [dialogs.current, context.open, transfer.activeCount],
    () => maybeReload(),
  )

  return () => {
    window.clearInterval(timer)
    if (quietTimer) window.clearTimeout(quietTimer)
    if (cooldownTimer) window.clearTimeout(cooldownTimer)
    document.removeEventListener('visibilitychange', onVisibility)
    window.removeEventListener('focus', onWake)
    for (const type of inputEvents) document.removeEventListener(type, markInput, true)
  }
}
