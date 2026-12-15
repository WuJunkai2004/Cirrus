# 139 云盘「回收站」接口调研报告

调研日期：2026-12-15。仅供 `vendor/cloud139` 实现回收站功能使用。

主要证据来源：

- **[官方前端 bundle]** `https://yun.139.com/w/` SPA 的 `static/js/app.bb3a2ae2.js`（API 路由表 + 请求/响应转换函数）和回收站页面组件 chunk `chunk-a8410ad6.a6ac0fc9.js`（已下载到 `%TEMP%\opencode\yun139-web\`，含美化后副本 `app.pretty.js` / `c2.pretty.js`）。
- **[抓包文档]** `kong-hen/cloud_driver_sdk` 的 `Yun139/dev.md`（`/hcy/file/list`、`/hcy/recyclebin/batchTrash` 等真实 curl + 响应）。
- **[YunGet]** `jiayuxuan123/YunGet` 的 `yunget-mygo/internal/parser/providers_remaining.go`（Go 实现了列回收站 + 彻底删除 + 「清空=遍历后分批彻底删除」）。
- **[Lensing]** `Northern001/Lensing` 的 `STATUS.md`/`CHANGELOG.md`：声称「六家回收站接口（实测）」中移动云盘为 `recyclebin/list`、`recyclebin/batchRestore`、`file/batchDelete`（实现私有，无源码）。
- **[YunX]** `CYQawa/YunX` 的 `C139Constants.kt`：确认 `CLOUD_BASE = https://personal-kd-njs.yun.139.com`、端点带 `/hcy` 前缀、渠道头取值。

---

## 1. 结论摘要

| 能力 | 端点（POST，JSON） | 请求体 | 置信度 |
|---|---|---|---|
| 列出回收站 | `/recyclebin/list` | `{"pageInfo":{"pageSize":100,"pageCursor":null}}` | **确定**（官方 bundle + YunGet 两处独立实现一致） |
| 还原（恢复到原位置） | `/recyclebin/batchRestore` | `{"fileIds":["id",...]}`，无目标目录参数 | **确定**（官方 bundle 明确 + Lensing 实测旁证） |
| 彻底删除（单个/批量） | `/file/batchDelete` | `{"fileIds":["id",...]}` | **确定**（官方 bundle + YunGet + Lensing 三处） |
| 清空回收站 | `/recyclebin/clear` | `{}`（空对象） | **较可信**（仅官方前端单一来源，无第三方独立实现佐证） |
| 查询批量任务结果（可选） | `/task/get` | `{"taskId":"..."}` | 较可信（官方 bundle；无第三方实现实例） |

- 回收站条目的 `fileId` 与正常条目**同一 ID 体系**（还原/彻底删除都直接用 `fileId`；列表条目字段形态与 `/file/list` 条目一致），可复用库里的 `PersonalFileItem`，补两个可选字段。
- 鉴权 / 请求头与现有 `trash`（`/recyclebin/batchTrash`）**完全一致**，无任何差别：同一个 personal 云 host（route policy 的 personal `https_url`）、同一套 `build_personal_headers` + `mcloud-sign` 签名、同一响应信封 `{success, code, message, data}`（成功 `code: "0000"`）。
- 批量写操作（batchTrash / batchRestore / batchDelete / clear）是**异步任务**：响应 `data.taskId`，官方前端随后轮询 `/task/get`。vendored 库现有的 trash / batchMove / batchCopy 都是「发起即当成功」不轮询，回收站可以照抄这个模式。
- 官方前端批量操作按 **每 200 个一组** 分批；YunGet 清空实现按每 100 个分批调 batchDelete。建议我们按 ≤100/批。

## 2. 各接口详情

### 2.0 公共约定（与 `trash` 无差别）

- **Host**：`POST https://personal-kd-njs.yun.139.com/hcy/<endpoint>`（抓包实测）。库里由 `PersonalClient::connect` 经 route policy 解析出 `https_url`（以 `/hcy` 结尾）后直接拼 endpoint，与现有 `/file/list`、`/recyclebin/batchTrash` 相同，**无需新逻辑**。
- **请求头**：与 `build_personal_headers` 完全一致（`authorization: Basic ...`、`mcloud-sign: ts,nonce,sign`、`caller: web`、`mcloud-route: 001`、`x-yun-api-version: v1` 等）。抓包文档中 `/hcy/recyclebin/batchTrash` 的 curl 头与 `/hcy/file/list` 逐项相同。
- **响应信封**：`{ "success": true, "code": "0000", "message": "请求成功", "data": ... }`。业务错误码为字符串（如 `04010313`），`success:false` 时看 `code`/`message`。

### 2.1 列出回收站 `POST /recyclebin/list`

请求体（官方 bundle `S()` 转换函数 + YunGet 实现一致）：

```json
{ "pageInfo": { "pageSize": 100, "pageCursor": null } }
```

- 首页 `pageCursor` 传 `null`（YunGet 传 Go 的 `nil`，序列化为 null；官方前端在游标为空时也置 null）。
- 翻页：把上一页响应 `data.nextPageCursor` 原样作为 `pageCursor` 传入。官方前端只在游标字符串长度 > 100 时才发送（游标是长字符串；空/短值视为无游标）。`nextPageCursor` 为空/null/undefined ⇒ 没有下一页。
- 不需要 parentFileId、排序等参数（官方新 PC 协议只发 pageInfo；旧版网页还发过 `catalogIDList:["00019700101000000054"]`、`startRange`/`endRange` 数字区间，新协议已不用，别学旧版）。

响应结构：

```json
{
  "success": true, "code": "0000", "message": "请求成功",
  "data": {
    "items": [ { "...": "见下" } ],
    "nextPageCursor": "很长很长的游标字符串或 null"
  }
}
```

items 条目字段（官方 bundle 消费了的字段为「确定」；其余按正常列表条目形态推断为「较可信」）：

| 字段 | 含义 | 置信度 |
|---|---|---|
| `fileId` | 条目 ID（还原 / 彻底删除都用它） | 确定 |
| `name` | 原名 | 确定 |
| `size` | 字节数 | 确定 |
| `type` | `"file"` / `"folder"` | 确定 |
| `parentFileId` | **原父目录 ID**（可用于还原后定位、或拼「原路径」） | 确定 |
| `updatedAt` | 原修改时间（ISO8601 带时区） | 确定 |
| `trashedAt` | **删除时间**（ISO8601 带时区） | 确定（官方 bundle 消费；正常 `/file/list` 响应里此字段本就存在、值为 null，见抓包文档） |
| `remainingTime` | **剩余保留天数**（数字；官方 UI 显示 `remainingTime >= 1 ? N+"天" : "<1天"`） | 确定（消费代码）；确切单位语义见「没查清」 |
| `thumbnailUrls` | 缩略图（结构与正常条目一致） | 确定（官方 bundle 取 Large/Small） |
| `createdAt` / `description` / `fileExtension` / `category` / `contentHash` / `contentHashAlgorithm` / `starred` 等 | 与正常条目同形态 | 较可信（推断，正常列表响应有这些字段，回收站条目大概率同构） |

- 回收站只列**顶层被删条目**：官方页面没有目录导航/展开，目录在回收站里是「一个整体条目」。
- 分页无总数字段可用（官方新协议用 `nextPageCursor` 有无判断结束；旧协议的 `totalNum` 来自响应包装层）。

### 2.2 还原 `POST /recyclebin/batchRestore`

请求体（官方 bundle：还原动作把文件夹 ID 和文件 ID 合并进同一个数组）：

```json
{ "fileIds": ["文件或文件夹的fileId", "..."] }
```

- **没有目标目录参数** → 固定恢复到删除前的原位置（原 `parentFileId`）。
- 可批量；官方 UI 每批 ≤200。官方回收站页面单次「还原」就是把全部选中项合并成一次调用（超过 200 会分多次请求）。
- 响应：`{ "success": true, "code": "0000", "message": "请求成功", "data": { "taskId": "1813..." } }`——异步任务，可用 `/task/get` 轮询（见 2.5）。
- 官方 UI 特判的错误码（还原失败提示）：`200000504`「还原目录超过10级」；`9424`「个人云空间已满」。
- 部分完成的码：`04010313` / `04010314` 官方前端当「已完成但有逐条结果」处理，逐条结果在 `data.batchFileResults[]`。

### 2.3 彻底删除 `POST /file/batchDelete`

请求体：

```json
{ "fileIds": ["文件或文件夹的fileId", "..."] }
```

- 注意路径前缀是 **`/file/`** 而不是 `/recyclebin/`（对回收站里的条目调它 = 永久删除；官方前端 UI 层的 actionType 就叫 `logicalDelete`）。
- 可批量；目录 ID 一样直接放数组里（官方 UI 不区分，整目录一次性永久删）。
- 响应：`{ "success": true, "code": "0000", "message": "请求成功", "data": { "taskId": "..." } }`（YunGet 只判 `success`/`code`；抓包类比 batchTrash 应带 taskId——较可信）。
- 官方 bundle 里 safebox 模块的 `delCatalogContent` 也走 `/file/batchDelete`，说明这是通用的「永久删除」端点。

### 2.4 清空回收站 `POST /recyclebin/clear`

- 官方 bundle 路由表：`recyclebinClear: host + "/recyclebin/clear"`；请求构造函数 `q()` 在 `actionType == 203` 时只设置 URL、**不往 body 塞任何字段**，即请求体为空对象 `{}`。
- UI 动作：`{ taskInfo: {}, taskType: 2, actionType: 203, module: 6 }` → HTTP 上就是 `POST /recyclebin/clear`，body `{}`。
- 响应：信封同上；官方前端对「有无 `data.taskId`」都兼容，未确认是否返回任务 ID。
- **无第三方独立实现佐证**（YunGet 的「清空」是自己列出全部再分批 batchDelete，没调这个端点）。实现时建议把「清空」做成「列出全部 + 分批 batchDelete」的稳妥版，`/recyclebin/clear` 作为可选快速路径（先在真实账号上小范围验证）。

### 2.5 查询批量任务 `POST /task/get`（可选）

- 请求体 `{ "taskId": "..." }`。
- 响应 `data`：`{ "taskInfo": { "taskId": "...", "status": "...", "progress": 100, "taskType": ... }, "batchFileResults": [ { "srcFile": { "fileId": "...", ... }, "errCode": "0000" } ] }`。
- `status` 字符串：`"Succeed"` / `"PartialSucceed"` / `"Failed"`（其余值为进行中，官方前端把非这三种都当进行中轮询）。
- vendored 库现有 batchMove / batchCopy / trash 都**不轮询**任务；如回收站实现想确认最终结果再加这个端点，否则保持「发起即当成功」的库内一致风格。

### 2.6 ID 体系与既有结构的关系

- 回收站条目 `fileId` 就是正常文件的 ID：`trash()` 移入回收站时用的就是原 `fileId`；列表返回它；还原 / 彻底删除也吃它。
- `PersonalFileItem` 可以直接复用：给 `src/models/list.rs` 的 `PersonalFileItem` 加两个 `#[serde(default)]` 可选字段 `trashed_at`（`trashedAt`）、`remaining_time`（`remainingTime`）即可——正常列表响应里 `trashedAt` 字段本就存在（null），加字段不影响现有反序列化。

## 3. 在 vendored 库里怎么加（建议，示意代码未写入仓库）

放置位置（沿用库内分层：`protocol.rs` 常量 → `client/api/personal/` 请求 → `services/` 业务 → `instance.rs` 公开方法）：

1. **`src/protocol.rs`**：新增端点常量（与 `BATCH_TRASH` 并排）：

```rust
pub(crate) const RECYCLE_LIST: &str = "/recyclebin/list";
pub(crate) const BATCH_RESTORE: &str = "/recyclebin/batchRestore";
pub(crate) const BATCH_DELETE: &str = "/file/batchDelete";
pub(crate) const RECYCLE_CLEAR: &str = "/recyclebin/clear";
// 可选：pub(crate) const TASK_GET: &str = "/task/get";
```

2. **`src/models/list.rs`**：`PersonalFileItem` 补两个可选字段；新增响应结构（仿 `PersonalListResp`）：

```rust
// PersonalFileItem 内新增：
#[serde(rename = "trashedAt", default)]
pub trashed_at: Option<String>,
#[serde(rename = "remainingTime", default)]
pub remaining_time: Option<i64>,

// 新增：
#[derive(Debug, Deserialize)]
pub(crate) struct RecycleListResp {
    #[serde(flatten)]
    pub base: BaseResp,
    #[serde(default)]
    pub data: Option<PersonalListData>, // items + nextPageCursor 结构与列表完全一致，可复用
}
```

3. **`src/client/api/personal/files.rs`**：四个方法，与 `trash()` 并排、写法一致：

```rust
impl PersonalClient<'_> {
    pub(crate) async fn recycle_list_page(
        &self,
        cursor: Option<&str>,
        size: i32,
    ) -> Result<PersonalListData, ClientError> {
        let response: RecycleListResp = self
            .request(
                protocol::RECYCLE_LIST,
                &serde_json::json!({ "pageInfo": { "pageSize": size, "pageCursor": cursor } }),
            )
            .await?;
        require_success(response.base, "获取回收站列表失败")?;
        response.data.ok_or_else(|| ClientError::Api("获取回收站列表失败: 无数据".into()))
    }

    pub(crate) async fn recycle_restore(&self, file_ids: &[String]) -> Result<(), ClientError> {
        let response: serde_json::Value = self
            .request(protocol::BATCH_RESTORE, &serde_json::json!({ "fileIds": file_ids }))
            .await?;
        if !is_mutation_successful(&response) { /* 同 trash() 的报错写法 */ }
        Ok(())
    }

    // recycle_delete()（BATCH_DELETE）、recycle_clear()（RECYCLE_CLEAR，body json!({})）同理。
}
```

   注意 `pageCursor` 传 `Option<&str>` 序列化后是 `"pageCursor": null`，与官方一致。

4. **`src/services/`**：新增 `recycle.rs`（`mod.rs` 里 `pub(crate) mod recycle;`）：
   - `list`：游标循环翻页（仿 `listing.rs` 的 `DirectoryCursor`，含游标去重防死循环），把所有页 items 拼起来。
   - `restore(ids)` / `delete(ids)`：按 ≤100 个一批切片循环调用（官方 200/批、YunGet 100/批，取稳）。
   - `clear()`：稳妥实现 = `list` 全量 + 分批 `delete`；`/recyclebin/clear` 直调可作为后续验证后的快速路径。
5. **`src/instance.rs`**：公开方法挂在 `Cloud139`（仿 `remove` 的转发写法），参数收 `&[String]` 或 `&[&str]`。
6. **Cirrus 侧接线提醒**（给主智能体）：所有调用走 `state.blocking` + `state.client()`；还原/彻底删除/清空成功后要处理列表缓存与墓碑——还原会把条目塞回某父目录（`unhide`/整体 `clear()`），彻底删除要让墓碑/缓存失效；回收站视图本身建议不走 `dirs.ts` 缓存。

## 4. 验证计划（实现后由主智能体在真实账号上执行）

1. **只读先行**：在临时目录上传/新建 2~3 个测试条目（一个文件夹、一两个文件）→ 用现有 `remove` 移入回收站 → 调新的 `recycle_list`：核对 `fileId` 与删除前一致、`trashedAt` 非空、`remainingTime` 为数字、`parentFileId` 等于原父目录、`size`/`name` 正确；同时验证翻页游标（pageSize 传小值如 1 走两页）。
2. **还原**：只还原第 1 步自建的测试条目 → 再列回收站确认消失 → `/file/list` 原目录确认回来。
3. **彻底删除**：新建临时条目 → trash → `recycle_delete`（单条先测，再测批量两条）→ `recycle_list` 确认消失、原目录也无残留。
4. **清空**：`/recyclebin/clear` 放最后，且在回收站里只剩自建测试条目时再测（或先向用户确认）；记录响应是否带 `taskId`/`data`，顺带验证 2.4 的未知点。YunGet 式「全量列出+分批彻底删除」作为兜底实现先上，直调 clear 端点确认可用后再切。
5. **异步语义观察**：trash/restore/delete 发起后立刻再列一次，确认服务端是「立即生效」还是有延迟；若有延迟再决定是否实现 `/task/get` 轮询。
6. 全程遵守仓库红线：不向本机服务发请求、脚本只写自建临时目录。

## 5. 没查清的点

1. **`/recyclebin/clear` 的响应细节**：是否返回 `data.taskId`、是同步完成还是异步任务；「清空」范围是否含文件夹（官方前端只有一个按钮，应当是全部，但未实测）。第三方无独立实现佐证。
2. **`remainingTime` 的确切语义**：前端按「天」显示；是否总是整数、到期后条目自动消失还是由服务端定时清理，未验证。139 官方保留期（常见说法 10 天，未在代码中找到常量）未确认。
3. **回收站列表条目的完整字段集**：官方 bundle 只消费了部分字段；`createdAt`/`contentHash` 等是按正常条目同构推断（较可信）。真实响应样例要靠第 4 节第 1 步抓。
4. **`/recyclebin/list` 的排序 / 筛选参数**：新协议只发 pageInfo；服务端是否接受额外排序字段未知（不需要就别发）。
5. **还原是否支持指定目标目录**：官方实现固定恢复原位置、无目标参数；若服务端有隐藏参数（如 `toParentFileId`）未验证。按「只还原到原位置」设计即可。
6. **`/task/get` 在 personal host 下的可用性**：官方 bundle 的 `/task/get` 与 `/recyclebin/*` 同一 host 前缀，但第三方实现中未见轮询实例，也未见抓包样例。
7. **部分完成的错误码全集**：`04010313`/`04010314` 出自官方前端；其余还原 / 永久删除的业务错误码（除 `200000504`、`9424`）未枚举。
8. **旧式分页**（`startRange`/`endRange` 数字区间）与新式游标是否并存可用：只确认了游标式，实现只用游标式即可。
