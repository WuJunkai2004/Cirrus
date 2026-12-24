/**
 * 前端接口类型的统一入口。形态的单一来源是 Rust 生成的 `contract.generated.ts`
 * （两道闸门保证生成物不过期），这里不手写任何接口形态：全部类型直接重导出，
 * 少数「调用点必须比 DTO 给得更全」的意图类型也从生成的 DTO 派生（见下面三个定义）。
 */
export type * from './contract.generated'

import type { AccountRequest, Permission, RemoteSettingsRequest, SyncTaskDef } from './contract.generated'

/**
 * 新建账号的请求比 DTO 严：名字与密码必给（`AccountRequest` 为了兼容「更新时省略 = 不改」
 * 做成全可省略，新建不能省）。
 */
export type AccountCreateRequest = Required<Pick<AccountRequest, 'name' | 'password'>> & AccountRequest

/**
 * `PUT /api/system/remote` 的请求比 DTO 严：后端整份替换（省略开关就是关闭、
 * 省略白名单就是清空，只有密码是「不给 = 不改」），所以除密码外必须给全。
 */
export type RemoteSetRequest = Required<Omit<RemoteSettingsRequest, 'password'>> & RemoteSettingsRequest

/**
 * 创建 / 更新同步任务的请求比 DTO 严：后端校验 direction / local_dir / cloud_dir
 * 不能为空，且 PUT 是整份替换——提交时就给全，其余字段省略即取默认值。
 */
export type SyncTaskDefInput = Required<Pick<SyncTaskDef, 'direction' | 'local_dir' | 'cloud_dir'>> & SyncTaskDef

/** 全部权限，按展示顺序：WebDAV 两项在前，网页三项在后（web-manage 兼容别名不展示） */
export const PERMISSIONS: readonly Permission[] = ['dav-read', 'dav-write', 'web', 'web-upload', 'web-delete']
