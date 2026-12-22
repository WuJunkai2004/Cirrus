import { defineStore } from 'pinia'
import { uid } from '../utils/format'
import { basename, isInRoot, parentPath } from '../utils/path'
import { useSessionStore } from './session'

/** 文件列表的排序键（菜单与命令栏的顺序：名称 / 修改时间 / 类型 / 大小） */
export type FileSortKey = 'name' | 'modified' | 'type' | 'size'

/** 每 pane 的文件浏览视图状态 */
export interface FileViewState {
  id: string
  path: string
  history: string[]
  hIndex: number
  selection: string[]
  sortKey: FileSortKey
  sortAsc: boolean
  viewMode: 'grid' | 'list'
  search: string
}

/**
 * pane 布局二叉树：leaf = FileView；split 可递归任意分割。
 * dir 'h' = 左右分屏，'v' = 上下分屏；ratio ∈ [0.2, 0.8]。
 */
export type PaneTree =
  | { type: 'leaf'; view: FileViewState }
  | { type: 'split'; dir: 'h' | 'v'; ratio: number; children: [PaneTree, PaneTree] }

/** 标签页当前显示的页面：files = 网盘文件浏览，其余是功能页 */
export type TabKind = 'files' | 'gallery' | 'transfer' | 'sync' | 'recycle' | 'settings'

/** 功能页的名字（也是标签标题）；文件页的标题随路径变 */
const KIND_TITLES: Record<Exclude<TabKind, 'files'>, string> = {
  gallery: '图片',
  transfer: '传输',
  sync: '同步',
  recycle: '回收站',
  settings: '设置',
}

function isTabKind(x: unknown): x is TabKind {
  return x === 'files' || (typeof x === 'string' && x in KIND_TITLES)
}

export interface Tab {
  id: string
  /** 当前显示的页面；侧栏点一下就把它换掉（顶替当前标签页） */
  kind: TabKind
  /** 文件浏览状态：切到功能页时保留，切回 files 原样恢复 */
  pane: PaneTree
  /**
   * 页面轨迹：这个标签页依次待过哪些页面（切换页面时记一笔；同一页面里的目录浏览另算），
   * 「后退 / 前进」跨页面用。不进会话记录，重开后从当前页面重新开始
   */
  trail: TabKind[]
  /** 当前位置在 trail 里的下标 */
  trailIndex: number
}

const RECENT_KEY = 'cirrus.recent_dirs'
const SESSION_KEY = 'cirrus.session_tabs'
const HISTORY_CAP = 100

/** localStorage 会话记录：每个标签只保留页面种类与第一个窗格的路径（分屏结构不恢复） */
interface SavedSession {
  tabs: Array<{ kind: TabKind; path: string }>
  /** 激活标签下标 */
  active: number
}

/** 会话保存节流定时器（模块级：与 store 实例无关） */
let sessionTimer = 0

export function makeViewState(path = '/'): FileViewState {
  return {
    id: uid(),
    path,
    history: [path],
    hIndex: 0,
    selection: [],
    sortKey: 'name',
    sortAsc: true,
    viewMode: 'grid',
    search: '',
  }
}

function makeLeaf(path = '/'): PaneTree {
  return { type: 'leaf', view: makeViewState(path) }
}

function firstLeafView(t: PaneTree): FileViewState {
  let n = t
  while (n.type === 'split') n = n.children[0]
  return n.view
}

function allLeafViews(t: PaneTree, out: FileViewState[] = []): FileViewState[] {
  if (t.type === 'leaf') out.push(t.view)
  else {
    allLeafViews(t.children[0], out)
    allLeafViews(t.children[1], out)
  }
  return out
}

/** 不可变式替换指定 leaf（返回相同引用表示未变化） */
function mapLeaf(t: PaneTree, paneId: string, fn: (v: FileViewState) => PaneTree): PaneTree {
  if (t.type === 'leaf') return t.view.id === paneId ? fn(t.view) : t
  const a = mapLeaf(t.children[0], paneId, fn)
  const b = mapLeaf(t.children[1], paneId, fn)
  return a === t.children[0] && b === t.children[1] ? t : { ...t, children: [a, b] }
}

/** 移除 leaf，兄弟子树提升；根 leaf 直接移除返回 null */
function removeLeafNode(t: PaneTree, paneId: string): PaneTree | null {
  if (t.type === 'leaf') return null
  const [a, b] = t.children
  if (a.type === 'leaf' && a.view.id === paneId) return b
  if (b.type === 'leaf' && b.view.id === paneId) return a
  const ra = removeLeafNode(a, paneId)
  if (ra) return { ...t, children: [ra, b] }
  const rb = removeLeafNode(b, paneId)
  if (rb) return { ...t, children: [a, rb] }
  return null
}

export const useTabsStore = defineStore('tabs', {
  state: () => ({
    tabs: [] as Tab[],
    activeTabId: '',
    /** tabId -> 当前聚焦 paneId（拆分/粘贴等操作目标） */
    focusedPane: {} as Record<string, string>,
    /** 全局刷新 tick：任何 mutation 后 bump，所有 FileView 重载 */
    refreshTick: 0,
  }),
  getters: {
    activeTab(state): Tab | null {
      return state.tabs.find((t) => t.id === state.activeTabId) ?? null
    },
    /** 当前标签页显示的页面；没有标签页时为 null */
    activeKind(state): TabKind | null {
      return state.tabs.find((t) => t.id === state.activeTabId)?.kind ?? null
    },
    /** 当前标签页能否跨页面后退 / 前进（页面轨迹上还有没有别的页面） */
    pageCanBack(state): boolean {
      const t = state.tabs.find((x) => x.id === state.activeTabId)
      return !!t && t.trailIndex > 0
    },
    pageCanForward(state): boolean {
      const t = state.tabs.find((x) => x.id === state.activeTabId)
      return !!t && t.trailIndex < t.trail.length - 1
    },
  },
  actions: {
    tabTitle(tab: Tab): string {
      if (tab.kind !== 'files') return KIND_TITLES[tab.kind]
      return basename(firstLeafView(tab.pane).path) || '根目录'
    },

    // ---------- 标签 ----------
    /** 新建标签页并激活；默认进首页（个人云根目录） */
    addTab(kind: TabKind = 'files', path = '/'): Tab {
      // 运行时兜底（诊断脚本经 pinia 直接调，没有类型检查）：第一个参数是以 / 开头的路径
      // ——旧写法 addTab('/路径')——或不是合法的页面种类时，按文件页处理，别渲染出一张空卡片
      const raw = kind as unknown
      if (!isTabKind(raw)) {
        if (typeof raw === 'string' && raw.startsWith('/')) path = raw
        kind = 'files'
      }
      // 新标签页的起始路径：账号会话限定根文件夹时从根开始，恢复的越界路径也一并收敛
      const tab: Tab = { id: uid(), kind, pane: makeLeaf(this.clampToRoot(path || '/')), trail: [kind], trailIndex: 0 }
      this.tabs.push(tab)
      this.activeTabId = tab.id
      this.focusedPane[tab.id] = firstLeafView(tab.pane).id
      this.scheduleSaveSession()
      return tab
    },
    /**
     * 侧栏 / 页内跳转的统一入口：顶替当前标签页（换掉页面种类；目标是 files 且带 path 时
     * 顺便把聚焦窗格导航过去）。没有标签页就新建一个。返回之后聚焦窗格的 id，调用方把焦点还给它。
     */
    navigateActive(kind: TabKind, path?: string): string {
      // 运行时兜底，同 addTab
      const raw = kind as unknown
      if (!isTabKind(raw)) {
        if (typeof raw === 'string' && raw.startsWith('/')) path = raw
        kind = 'files'
      }
      const tab = this.activeTab ?? this.addTab(kind)
      // 换了页面才在轨迹上记一笔（同一个页面再点一次侧栏不算）
      if (tab.kind !== kind) {
        tab.trail.length = tab.trailIndex + 1
        tab.trail.push(kind)
        tab.trailIndex = tab.trail.length - 1
        tab.kind = kind
      }
      if (kind === 'files' && path) {
        const paneId = this.focusedPane[tab.id] ?? firstLeafView(tab.pane).id
        if (paneId) this.navigate(paneId, path)
      }
      this.scheduleSaveSession()
      return this.focusedPane[tab.id] ?? ''
    },
    /** 把路径收敛到可见范围（根文件夹）之内：根之外的一律回到根（本机 / 主人恒原样） */
    clampToRoot(path: string): string {
      const session = useSessionStore()
      return isInRoot(session.root, path) ? path : session.root
    },
    closeTab(id: string) {
      const idx = this.tabs.findIndex((t) => t.id === id)
      if (idx === -1) return
      this.tabs.splice(idx, 1)
      if (this.activeTabId === id) {
        const next = this.tabs[Math.min(idx, this.tabs.length - 1)]
        this.activeTabId = next?.id ?? ''
      }
      this.scheduleSaveSession()
      // 关掉最后一个标签页 = 没有页面可显示，像浏览器一样关掉窗口。浏览器只允许脚本关闭
      // 「可由脚本关闭」的窗口（PWA 窗口是；有前进 / 后退历史的普通标签页不是），关不掉时
      // 留在没有标签页的状态：外壳照常显示，侧栏一点就新建标签页。
      if (!this.tabs.length) window.close()
    },
    activateTab(id: string) {
      if (this.tabs.some((t) => t.id === id)) this.activeTabId = id
      this.scheduleSaveSession()
    },
    moveTab(from: number, to: number) {
      if (from === to) return
      if (from < 0 || to < 0 || from >= this.tabs.length || to >= this.tabs.length) return
      const [tab] = this.tabs.splice(from, 1)
      this.tabs.splice(to, 0, tab)
      this.scheduleSaveSession()
    },
    closeOtherTabs(id: string) {
      this.tabs = this.tabs.filter((t) => t.id === id)
      this.activeTabId = id
      this.scheduleSaveSession()
    },
    closeTabsToRight(id: string) {
      const idx = this.tabs.findIndex((t) => t.id === id)
      if (idx === -1) return
      this.tabs = this.tabs.slice(0, idx + 1)
      if (!this.tabs.some((t) => t.id === this.activeTabId)) this.activeTabId = id
      this.scheduleSaveSession()
    },

    // ---------- pane 焦点 ----------
    focusPane(tabId: string, paneId: string) {
      this.focusedPane[tabId] = paneId
    },
    isFocused(tabId: string, paneId: string): boolean {
      return (this.focusedPane[tabId] ?? '') === paneId
    },

    // ---------- 分屏树 ----------
    splitPane(tabId: string, paneId: string, dir: 'h' | 'v') {
      const tab = this.tabs.find((t) => t.id === tabId)
      if (!tab) return
      const source = allLeafViews(tab.pane).find((v) => v.id === paneId)
      if (!source) return
      const fresh = makeViewState(source.path)
      tab.pane = mapLeaf(tab.pane, paneId, (v) => ({
        type: 'split',
        dir,
        ratio: 0.5,
        children: [
          { type: 'leaf', view: v },
          { type: 'leaf', view: fresh },
        ],
      }))
      this.focusedPane[tabId] = fresh.id
      this.scheduleSaveSession()
    },
    closePane(tabId: string, paneId: string) {
      const tab = this.tabs.find((t) => t.id === tabId)
      if (!tab || tab.pane.type !== 'split') return
      const next = removeLeafNode(tab.pane, paneId)
      if (!next) return
      tab.pane = next
      const leaves = allLeafViews(tab.pane)
      if (!leaves.some((l) => l.id === this.focusedPane[tabId])) {
        this.focusedPane[tabId] = leaves[0]?.id ?? ''
      }
      this.scheduleSaveSession()
    },

    // ---------- pane 内导航 ----------
    findView(paneId: string): FileViewState | null {
      for (const tab of this.tabs) {
        const view = allLeafViews(tab.pane).find((v) => v.id === paneId)
        if (view) return view
      }
      return null
    },
    findTabOfPane(paneId: string): Tab | null {
      return this.tabs.find((t) => allLeafViews(t.pane).some((v) => v.id === paneId)) ?? null
    },
    navigate(paneId: string, path: string) {
      const v = this.findView(paneId)
      if (!v) return
      // 账号会话限定根文件夹：根之外的路径一律收敛到根（后端对这些路径一律 403）
      const target = this.clampToRoot(path || '/')
      if (target === v.path) return
      v.path = target
      // 新的目录浏览会丢掉页面轨迹上的「前进」分支（同浏览器：去了新地方就回不到原来的前进目标）
      const tab = this.findTabOfPane(paneId)
      if (tab && tab.trail.length > tab.trailIndex + 1) tab.trail.length = tab.trailIndex + 1
      v.history = v.history.slice(0, v.hIndex + 1)
      v.history.push(target)
      if (v.history.length > HISTORY_CAP) v.history.shift()
      v.hIndex = v.history.length - 1
      v.selection = []
      v.search = ''
      if (target !== '/') this.pushRecent(target)
      this.scheduleSaveSession()
    },
    goBack(paneId: string) {
      const v = this.findView(paneId)
      if (!v || v.hIndex <= 0) return
      v.hIndex -= 1
      v.path = v.history[v.hIndex] ?? '/'
      v.selection = []
      v.search = ''
      this.scheduleSaveSession()
    },
    goForward(paneId: string) {
      const v = this.findView(paneId)
      if (!v || v.hIndex >= v.history.length - 1) return
      v.hIndex += 1
      v.path = v.history[v.hIndex] ?? '/'
      v.selection = []
      v.search = ''
      this.scheduleSaveSession()
    },
    /** 跨页面后退 / 前进：只换当前标签页的页面种类，文件页的浏览状态（目录、分屏）原样保留 */
    pageBack() {
      const tab = this.activeTab
      if (!tab || tab.trailIndex <= 0) return
      tab.trailIndex -= 1
      tab.kind = tab.trail[tab.trailIndex]
      this.scheduleSaveSession()
    },
    pageForward() {
      const tab = this.activeTab
      if (!tab || tab.trailIndex >= tab.trail.length - 1) return
      tab.trailIndex += 1
      tab.kind = tab.trail[tab.trailIndex]
      this.scheduleSaveSession()
    },
    goUp(paneId: string) {
      const v = this.findView(paneId)
      if (!v) return
      // 账号会话限定根文件夹：上级在根文件夹处停住
      const session = useSessionStore()
      const floor = session.scoped ? session.root : '/'
      if (v.path === floor) return
      const parent = parentPath(v.path)
      if (parent === v.path) return
      if (!isInRoot(floor, parent)) return
      this.navigate(paneId, parent)
    },
    setSort(paneId: string, key: FileViewState['sortKey'], asc?: boolean) {
      const v = this.findView(paneId)
      if (!v) return
      if (v.sortKey === key && asc === undefined) v.sortAsc = !v.sortAsc
      else v.sortKey = key
      if (asc !== undefined) v.sortAsc = asc
    },
    setViewMode(paneId: string, mode: FileViewState['viewMode']) {
      const v = this.findView(paneId)
      if (v) v.viewMode = mode
    },
    setSearch(paneId: string, q: string) {
      const v = this.findView(paneId)
      if (v) v.search = q
    },

    // ---------- 全局刷新 / 最近目录 ----------
    bumpRefresh() {
      this.refreshTick += 1
    },
    pushRecent(path: string) {
      try {
        const arr: unknown = JSON.parse(window.localStorage.getItem(RECENT_KEY) ?? '[]')
        const prev = Array.isArray(arr) ? arr.filter((x): x is string => typeof x === 'string') : []
        const next = [path, ...prev.filter((p) => p !== path)].slice(0, 8)
        window.localStorage.setItem(RECENT_KEY, JSON.stringify(next))
      } catch {
        /* ignore */
      }
    },
    recentDirs(): string[] {
      try {
        const arr: unknown = JSON.parse(window.localStorage.getItem(RECENT_KEY) ?? '[]')
        const session = useSessionStore()
        return Array.isArray(arr)
          ? arr.filter((x): x is string => typeof x === 'string' && isInRoot(session.root, x))
          : []
      } catch {
        return []
      }
    },

    // ---------- 账号会话的可见范围收敛 ----------
    /**
     * 会话信息就位（session.adopt，发生在 restoreSession 之后）后调用：
     * 所有标签页里被隐藏的页面（同步 / 设置 / 无管理权限的回收站）回落到文件页、
     * 页面轨迹同步剔除；所有窗格的当前路径、目录历史里落在根文件夹之外的收敛到根
     * （后端对这些路径一律 403，不能让界面停在一个必然报错的目录）。
     * 本机 / 主人会话直接返回，界面零变化。可重复调用（幂等）。
     */
    convergeToRoot() {
      const session = useSessionStore()
      if (session.isOwner) return
      const root = session.root
      for (const tab of this.tabs) {
        if (!session.kindVisible(tab.kind)) tab.kind = 'files'
        const kept = tab.trail.filter((k) => session.kindVisible(k))
        tab.trail = kept.length ? kept : ['files']
        if (!tab.trail.includes(tab.kind)) tab.trail.push(tab.kind)
        tab.trailIndex = tab.trail.lastIndexOf(tab.kind)
        for (const v of allLeafViews(tab.pane)) {
          if (!isInRoot(root, v.path)) v.path = root
          const hist = v.history.filter((h) => isInRoot(root, h))
          if (!hist.includes(v.path)) hist.push(v.path)
          v.history = hist
          v.hIndex = v.history.indexOf(v.path)
          v.selection = []
          v.search = ''
        }
      }
      this.scheduleSaveSession()
    },

    // ---------- 会话持久化（记住上次位置） ----------
    /** 节流写入：导航、开关 / 新建 / 关闭标签页时调用，300ms 合并为一次落盘 */
    scheduleSaveSession() {
      if (sessionTimer) window.clearTimeout(sessionTimer)
      sessionTimer = window.setTimeout(() => {
        sessionTimer = 0
        this.saveSession()
      }, 300)
    },
    saveSession() {
      try {
        const data: SavedSession = {
          tabs: this.tabs.map((t) => ({ kind: t.kind, path: firstLeafView(t.pane).path })),
          active: Math.max(
            0,
            this.tabs.findIndex((t) => t.id === this.activeTabId)
          ),
        }
        window.localStorage.setItem(SESSION_KEY, JSON.stringify(data))
      } catch {
        /* ignore */
      }
    },
    /** 启动时恢复上次会话：每个标签还原为单窗格并回到各自的页面，激活标签照旧；无记录时开首页标签页 */
    restoreSession() {
      let saved: SavedSession['tabs'] = []
      let active = 0
      try {
        const raw: unknown = JSON.parse(window.localStorage.getItem(SESSION_KEY) ?? 'null')
        if (raw && typeof raw === 'object') {
          const o = raw as { tabs?: unknown; active?: unknown }
          if (Array.isArray(o.tabs)) {
            const tabs: unknown[] = o.tabs
            saved = tabs.flatMap((t) => {
              // 旧格式只有路径字符串（当时只有文件页）
              const kind = typeof t === 'string' ? 'files' : (t as { kind?: unknown } | null)?.kind
              const path = typeof t === 'string' ? t : (t as { path?: unknown } | null)?.path
              return isTabKind(kind) && typeof path === 'string' && path.startsWith('/') ? [{ kind, path }] : []
            })
          }
          if (typeof o.active === 'number' && Number.isInteger(o.active) && o.active >= 0) active = o.active
        }
      } catch {
        /* ignore */
      }
      if (!saved.length) {
        this.addTab()
        return
      }
      for (const t of saved) this.addTab(t.kind, t.path)
      const tab = this.tabs[Math.min(active, this.tabs.length - 1)]
      if (tab) this.activeTabId = tab.id
    },
  },
})
