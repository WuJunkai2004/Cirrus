import { http, enc } from './client'
import type { CancelResult, TransferList } from './types'

export const transfersApi = {
  list: () => http.get<TransferList>('/api/transfers'),
  cancel: (taskId: string) => http.del<CancelResult>(`/api/transfers/${enc(taskId)}`),
}
