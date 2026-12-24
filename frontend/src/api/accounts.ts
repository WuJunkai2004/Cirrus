import { http } from './client'
import type {
  AccountCreateRequest,
  AccountList,
  AccountRequest,
  AccountUpdateRequest,
  AccountView,
  IdRequest,
  OkResult,
} from './types'

/** 账号（名字 + 密码 + 根文件夹 + 权限）的增删改；只有本机 / 主人会话能用 */
export const accountsApi = {
  list: () => http.get<AccountList>('/api/system/accounts'),
  // 创建与更新在后端是同一个请求体（更新多一个 id 定位账号）
  create: (body: AccountCreateRequest) => http.post<AccountView, AccountRequest>('/api/system/accounts', body),
  update: (body: AccountUpdateRequest) =>
    http.post<AccountView, AccountUpdateRequest>('/api/system/accounts/update', body),
  remove: (body: IdRequest) => http.post<OkResult, IdRequest>('/api/system/accounts/delete', body),
}
