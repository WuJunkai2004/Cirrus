import { reactive } from 'vue'
import type { FileViewState } from '../../stores/tabs'

/**
 * 横幅（地址行 + 命令栏）按窗格取用的状态与动作。
 * FileView 是唯一属主：全部动作在这里实现，挂载时 registerPaneChrome 登记、卸载时注销；
 * FilesChrome（横幅）按当前标签页的聚焦窗格 id 取用——只取用，不实现。
 */
export interface PaneChrome {
  /** 该窗格的视图状态（store 内响应式对象） */
  state: FileViewState
  /** 所属标签页 id（拆分 / 关闭窗格要用） */
  tabId: string
  /** 可以后退 / 前进（getter：横幅渲染时求值并收集依赖） */
  readonly canBack: boolean
  readonly canForward: boolean
  /** 内部剪贴板可粘贴到当前目录 */
  readonly canPaste: boolean
  /** 重新加载当前目录 */
  refresh(): void
  /** 导航到指定路径（地址栏面包屑 / 地址编辑） */
  navigate(path: string): void
  /** 内部拖拽放到地址栏某段路径上（Breadcrumb 已校验合法） */
  dropTo(e: DragEvent, path: string): void
  back(): void
  forward(): void
  up(): void
  setSearch(q: string): void
  newFolder(): void
  uploadFile(): void
  uploadFolder(): void
  cutSelection(): void
  copySelection(): void
  pasteFromClip(): void
  renameSelection(): void
  deleteSelection(): void
  setSort(key: FileViewState['sortKey'], asc?: boolean): void
  setViewMode(mode: FileViewState['viewMode']): void
  split(dir: 'h' | 'v'): void
  selectAll(): void
  closePane(): void
}

/** 按 pane id 索引的注册表（reactive：登记 / 注销即时反映到横幅） */
const registry = reactive(new Map<string, PaneChrome>())

export function registerPaneChrome(chrome: PaneChrome): void {
  registry.set(chrome.state.id, chrome)
}

/** 注销：直接按 id 删（同一窗格同一时刻只会有一个 FileView 登记过） */
export function unregisterPaneChrome(id: string): void {
  registry.delete(id)
}

/** 按聚焦窗格 id 取用（窗格已卸载或 id 不存在时返回 undefined，横幅两行随之不渲染） */
export function paneChromeOf(id: string): PaneChrome | undefined {
  return registry.get(id)
}

// ---------- 横幅输入控件的动作槽 ----------
// 搜索框 / 面包屑编辑框在横幅上，而触发它们的快捷键（Ctrl+F / Ctrl+L）挂在窗格根的
// keydown 上：FileView 经这里发请求，AddressBar 挂载时提供实现。窗格根存在 ⇔ 文件页
// 激活 ⇔ AddressBar 已挂载，请求不会落空。

let searchFocusAction: (() => void) | null = null
let crumbEditAction: (() => void) | null = null

/** AddressBar 挂载时登记搜索框聚焦动作，卸载时传 null 撤销 */
export function provideSearchFocus(fn: (() => void) | null): void {
  searchFocusAction = fn
}

/** Ctrl+F / Ctrl+E：聚焦横幅的搜索框 */
export function requestSearchFocus(): void {
  searchFocusAction?.()
}

/** AddressBar 挂载时登记地址框编辑动作，卸载时传 null 撤销 */
export function provideCrumbEdit(fn: (() => void) | null): void {
  crumbEditAction = fn
}

/** Ctrl+L：地址栏进入编辑 */
export function requestCrumbEdit(): void {
  crumbEditAction?.()
}
