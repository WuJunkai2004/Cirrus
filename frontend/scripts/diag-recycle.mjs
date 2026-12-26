// 一次性端到端：回收站（只读列出 / 参数校验 / 还原回原位 / 彻底删除 / 清理）
// 写操作只落在脚本自建的云端目录 /cirrus-recycle-<随机>/（先建目录、传一个小文件再删）。
// 对回收站的 restore / delete 只针对本脚本自己创建、且按「id + 名字前缀 cirrus-recycle-」
// 双重匹配上的条目；绝不碰回收站里的任何其它条目，也不调用任何「清空」接口。
// 前置：调试服务运行在 13900 且已登录。云端列表可能滞后，找到条目都靠轮询。
import { existsSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { tmpdir } from 'node:os'

const API = process.env.CIRRUS_API ?? 'http://127.0.0.1:13900'
const TS = Date.now().toString(36)
const TMP = `/cirrus-test/cirrus-recycle-${TS}`
const PROBE = 'probe.txt'
const PREFIX = 'cirrus-recycle-'
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const results = []
const check = (name, ok, detail = '') => {
  results.push(ok)
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  ' + detail : ''}`)
}
const api = async (method, path, body) => {
  const res = await fetch(API + path, {
    method,
    headers: body === undefined ? {} : { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(180_000),
  })
  let json = null
  try {
    json = await res.json()
  } catch {
    /* 非 JSON */
  }
  return { status: res.status, json }
}
const listCloud = async (dir) =>
  (await api('GET', `/api/files/list?path=${encodeURIComponent(dir)}&page=1&page_size=500`)).json?.items ?? []
const namesOf = (items) => items.map((i) => i.name)

/** 按游标翻完整个回收站，返回名字精确等于 name 的条目（找不到返回 null） */
const findInRecycle = async (name) => {
  let cursor = null
  for (let page = 0; page < 20; page++) {
    const q = cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''
    const r = await api('GET', `/api/recycle?limit=100${q}`)
    if (r.status !== 200) throw new Error(`GET /api/recycle 失败：${r.status} ${JSON.stringify(r.json)}`)
    // 回收站里的条目名不带路径（也没有开头的斜杠），按 basename 精确匹配
    const hit = (r.json?.items ?? []).find((x) => x.name === name.split('/').filter(Boolean).pop())
    if (hit) return hit
    cursor = r.json?.next_cursor
    if (!cursor) return null
  }
  return null
}
/** 云端列表 / 回收站可能滞后：轮询直到出现（超时返回 null） */
const waitInRecycle = async (name, timeoutMs = 60_000) => {
  const t0 = Date.now()
  while (Date.now() - t0 < timeoutMs) {
    const hit = await findInRecycle(name)
    if (hit) return hit
    await sleep(2000)
  }
  return null
}
const waitGoneFromRecycle = async (name, timeoutMs = 60_000) => {
  const t0 = Date.now()
  while (Date.now() - t0 < timeoutMs) {
    if (!(await findInRecycle(name))) return true
    await sleep(2000)
  }
  return false
}
const waitTransfer = async (id, timeoutMs = 180_000) => {
  const t0 = Date.now()
  while (Date.now() - t0 < timeoutMs) {
    const all = (await api('GET', '/api/transfers')).json ?? []
    const t = Array.isArray(all) ? all.find((x) => x.id === id) : null
    if (t && ['finished', 'failed', 'cancelled'].includes(t.status)) return t
    await sleep(1000)
  }
  return { status: 'timeout' }
}

// 本脚本自己创建、在回收站里见过的条目：id → 名字（清理时双重匹配用）
const owned = new Map()
// 本机临时文件（multipart 上传用，用完即删）
const localFile = join(tmpdir(), `${PREFIX}${TS}.txt`)
writeFileSync(localFile, 'cirrus recycle diag\n')

try {
  // ---------- [A] 只读列出 ----------
  console.log('[A 只读列出]')
  const first = await api('GET', '/api/recycle')
  check('GET /api/recycle → 200', first.status === 200, `${first.status} ${JSON.stringify(first.json?.message ?? '')}`)
  check('items 是数组', Array.isArray(first.json?.items), String(first.json?.items?.length))
  const cursor = first.json?.next_cursor
  check(
    'next_cursor 为 null 或字符串',
    cursor === null || cursor === undefined || typeof cursor === 'string',
    String(cursor)
  )
  const sample = first.json?.items?.[0]
  if (sample) {
    const keys = ['id', 'name', 'is_dir', 'size', 'trashed_at', 'remaining_days']
    const missing = keys.filter((k) => !(k in sample))
    check('抽样的条目字段齐全', missing.length === 0, missing.join(', ') || JSON.stringify(sample))
  } else {
    console.log('SKIP  回收站当前为空，没有条目可供字段核对')
  }

  // ---------- [B] 参数校验（全部是只读 GET 或被拒绝的请求） ----------
  console.log('\n[B 参数校验]')
  const empty = await api('POST', '/api/recycle/restore', { ids: [] })
  check('还原：空 ids → 400', empty.status === 400, `${empty.status} ${empty.json?.message ?? ''}`)
  const blank = await api('POST', '/api/recycle/delete', { ids: ['  '] })
  check('删除：纯空白 id → 400', blank.status === 400, `${blank.status} ${blank.json?.message ?? ''}`)
  const tooMany = await api('POST', '/api/recycle/restore', { ids: Array.from({ length: 101 }, (_, i) => `x${i}`) })
  check('还原：101 个 id → 400', tooMany.status === 400, `${tooMany.status} ${tooMany.json?.message ?? ''}`)
  const limitHigh = await api('GET', '/api/recycle?limit=101')
  check('limit=101 → 400', limitHigh.status === 400, `${limitHigh.status} ${limitHigh.json?.message ?? ''}`)
  const limitLow = await api('GET', '/api/recycle?limit=0')
  check('limit=0 → 400', limitLow.status === 400, `${limitLow.status} ${limitLow.json?.message ?? ''}`)
  const limitEdge = await api('GET', '/api/recycle?limit=100')
  check('limit=100（云端上限）→ 200', limitEdge.status === 200, String(limitEdge.status))

  // ---------- [C] 还原 ----------
  console.log('\n[C 还原]')
  // 专用测试目录没有就建（已存在时后端回 409、忽略）
  await api('POST', '/api/files/mkdir', { path: '/cirrus-test' })
  const mk = await api('POST', '/api/files/mkdir', { path: TMP })
  check('创建云端临时目录', mk.status === 200, `${mk.status} ${mk.json?.message ?? ''}`)
  const payload = 'cirrus recycle diag\n'
  const begun = await api('POST', '/api/upload/begin', {
    path: TMP,
    files: [{ name: PROBE, size: Buffer.byteLength(payload) }],
  })
  const upJson = begun.json
  let upStatus = begun.status
  if (upJson?.task_id) {
    const form = new FormData()
    form.append('file', new Blob([payload], { type: 'text/plain' }), PROBE)
    const upRes = await fetch(API + `/api/upload?task=${encodeURIComponent(upJson.task_id)}`, {
      method: 'POST',
      body: form,
      signal: AbortSignal.timeout(60_000),
    })
    upStatus = upRes.status
  }
  check(
    '两步上传受理',
    upStatus === 200 && typeof upJson?.task_id === 'string',
    `${upStatus} ${JSON.stringify(upJson)}`
  )
  const upTransfer = upJson?.task_id ? await waitTransfer(upJson.task_id) : { status: 'none' }
  check(
    '上传任务成功',
    upTransfer.status === 'finished',
    JSON.stringify({ status: upTransfer.status, error: upTransfer.error })
  )
  check('目录里能看到文件', namesOf(await listCloud(TMP)).includes(PROBE), JSON.stringify(await listCloud(TMP)))

  const del1 = await api('POST', '/api/files/delete', { path: TMP, recursive: true })
  check('删除目录 → 移入回收站', del1.status === 200, `${del1.status} ${del1.json?.message ?? ''}`)
  const hit1 = await waitInRecycle(TMP)
  if (hit1) owned.set(hit1.id, hit1.name)
  check('回收站里找到该目录（60 秒内）', Boolean(hit1), hit1 ? JSON.stringify(hit1) : '未找到')
  check(
    '回收站条目形态正确',
    Boolean(hit1) && hit1.is_dir === true && typeof hit1.id === 'string' && hit1.id.length > 0,
    JSON.stringify(hit1)
  )
  // 没找到条目就不发还原请求（不给真实后端发畸形请求）
  const restore = hit1 ? await api('POST', '/api/recycle/restore', { ids: [hit1.id] }) : { status: 0, json: null }
  check(
    '还原请求成功',
    Boolean(hit1) &&
      restore.status === 200 &&
      restore.json?.ok === true &&
      (restore.json?.task_id === null || typeof restore.json?.task_id === 'string'),
    `${restore.status} ${JSON.stringify(restore.json)}`
  )
  // 还原是云端异步任务，列表可能滞后：轮询确认回到原位置
  const backUntil = Date.now() + 60_000
  let back = false
  while (Date.now() < backUntil) {
    if (namesOf(await listCloud(TMP)).includes(PROBE)) {
      back = true
      break
    }
    await sleep(2000)
  }
  check('目录回到原位置且文件可列出', back, JSON.stringify(await listCloud(TMP)))
  const goneAfterRestore = await waitGoneFromRecycle(TMP)
  check('还原后不再出现在回收站', goneAfterRestore)

  // ---------- [D] 彻底删除 ----------
  console.log('\n[D 彻底删除]')
  const del2 = await api('POST', '/api/files/delete', { path: TMP, recursive: true })
  check('再次删除目录', del2.status === 200, `${del2.status} ${del2.json?.message ?? ''}`)
  const hit2 = await waitInRecycle(TMP)
  if (hit2) owned.set(hit2.id, hit2.name)
  check('回收站里再次找到该目录', Boolean(hit2), hit2 ? JSON.stringify(hit2) : '未找到')
  // 没找到条目就不发删除请求（不给真实后端发畸形请求）
  const purge = hit2 ? await api('POST', '/api/recycle/delete', { ids: [hit2.id] }) : { status: 0, json: null }
  check(
    '彻底删除请求成功',
    Boolean(hit2) &&
      purge.status === 200 &&
      purge.json?.ok === true &&
      (purge.json?.task_id === null || typeof purge.json?.task_id === 'string'),
    `${purge.status} ${JSON.stringify(purge.json)}`
  )
  const goneFromRecycle = await waitGoneFromRecycle(TMP)
  check('彻底删除后回收站里没有', goneFromRecycle)
  const goneFromCloudUntil = Date.now() + 60_000
  let goneFromCloud = false
  while (Date.now() < goneFromCloudUntil) {
    if (!namesOf(await listCloud('/')).includes(TMP)) {
      goneFromCloud = true
      break
    }
    await sleep(2000)
  }
  check('彻底删除后云端根目录也没有', goneFromCloud)

  // ---------- 清理（finally） ----------
  console.log('\n[E 清理]')
  // 临时目录若还在云端（异常路径），移入回收站
  if (namesOf(await listCloud('/')).includes(TMP)) {
    await api('POST', '/api/files/delete', { path: TMP, recursive: true })
  }
  check('云端临时目录已不在根目录', !namesOf(await listCloud('/')).includes(TMP))
  // 回收站若还残留本脚本创建的条目：按「id + 名字前缀」双重匹配后才彻底删除
  let cursor2 = null
  const leftover = []
  for (let page = 0; page < 20; page++) {
    const q = cursor2 ? `&cursor=${encodeURIComponent(cursor2)}` : ''
    const r = await api('GET', `/api/recycle?limit=100${q}`)
    const items = r.json?.items ?? []
    for (const x of items) {
      if (owned.has(x.id) && x.name.startsWith(PREFIX)) leftover.push(x)
    }
    cursor2 = r.json?.next_cursor
    if (!cursor2) break
  }
  if (leftover.length) {
    // 只删双重匹配上的；其余条目一律不碰
    const ids = leftover.map((x) => x.id)
    for (let i = 0; i < ids.length; i += 100) {
      await api('POST', '/api/recycle/delete', { ids: ids.slice(i, i + 100) })
    }
    await sleep(2000)
  }
  const stillLeft = []
  let cursor3 = null
  for (let page = 0; page < 20; page++) {
    const q = cursor3 ? `&cursor=${encodeURIComponent(cursor3)}` : ''
    const r = await api('GET', `/api/recycle?limit=100${q}`)
    const items = r.json?.items ?? []
    for (const x of items) {
      if (owned.has(x.id) && x.name.startsWith(PREFIX)) stillLeft.push(x)
    }
    cursor3 = r.json?.next_cursor
    if (!cursor3) break
  }
  check('回收站没有本脚本的残留条目', stillLeft.length === 0, stillLeft.map((x) => x.name).join(', ') || '(无)')
  rmSync(localFile, { force: true })
  check('本机临时文件已删除', !existsSync(localFile))
} finally {
  // 兜底清理：无论上面哪一步失败，都尝试把脚本自己的痕迹清掉（同样只碰双重匹配的条目）。
  console.log('\n[finally 兜底清理]')
  try {
    if (namesOf(await listCloud('/')).includes(TMP)) {
      await api('POST', '/api/files/delete', { path: TMP, recursive: true })
      await sleep(2000)
    }
    // 轮询一次回收站，把本脚本创建过的条目（id + 名字双重匹配）彻底删除
    const t0 = Date.now()
    let cursor = null
    const leftover = []
    while (Date.now() - t0 < 30_000) {
      const q = cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''
      const r = await api('GET', `/api/recycle?limit=100${q}`)
      if (r.status !== 200) break
      for (const x of r.json?.items ?? []) {
        if (owned.has(x.id) && x.name.startsWith(PREFIX)) leftover.push(x)
      }
      cursor = r.json?.next_cursor
      if (!cursor) break
    }
    if (leftover.length) {
      const ids = leftover.map((x) => x.id)
      for (let i = 0; i < ids.length; i += 100) {
        await api('POST', '/api/recycle/delete', { ids: ids.slice(i, i + 100) })
      }
    }
    console.log(
      `兜底清理完成：云端目录${namesOf(await listCloud('/')).includes(TMP) ? '仍残留' : '已清除'}，回收站双重匹配条目清理 ${leftover.length} 个`
    )
  } catch (e) {
    console.log(`兜底清理失败（需要人工检查 ${TMP}）：${e.message}`)
  }
  rmSync(localFile, { force: true })
}

const failed = results.filter((x) => !x).length
console.log(`\n合计 ${results.length} 项，失败 ${failed} 项`)
process.exit(failed ? 1 : 0)
