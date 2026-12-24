// 一次性端到端：同步任务（任务与校验 / 手动上传 / 预览 / 来源为空护栏 / 自动执行不删除 / 文件夹监控 / 下载方向 / 定时 / 清理）
// 会对真实云端产生副作用：新建三个临时目录并上传几个小文件，结束时删除临时目录（移入云盘回收站）。
// 所有写操作只落在专用测试目录 /cirrus-test/ 下脚本自建的云端临时目录（TMP*）和本机临时目录里。
// 用户的真实目录一律不碰。
// 「预期被拒绝」的危险配置（镜像删除 + 云盘根目录）只发「保存任务」这种无害请求来验证校验，绝不会真的执行。
// 唯一会真删东西的一步（手动镜像删除）删的是自建临时目录里的自建文件。
// 前置：调试服务运行在 13900 且已登录。
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const API = process.env.CIRRUS_API ?? 'http://127.0.0.1:13900'
const TS = Date.now().toString(36)
const TMP = `/cirrus-test/cirrus-sync-test-${TS}`
const TMP2 = `${TMP}-guard`
const TMP3 = `${TMP}-mirror`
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
const until = async (fn, { tries = 12, gap = 1000 } = {}) => {
  let last
  for (let i = 0; i < tries; i++) {
    last = await fn()
    if (last) return last
    await sleep(gap)
  }
  return last
}
const listCloud = async (dir) => {
  const r = await api('GET', `/api/files/list?path=${encodeURIComponent(dir)}&page=1&page_size=500`)
  return (r.json?.items ?? []).map((i) => i.name).sort()
}
/** 等传输任务进入终态，返回 { status, error, note } */
const waitTransfer = async (id, timeoutMs = 180_000) => {
  const t0 = Date.now()
  while (Date.now() - t0 < timeoutMs) {
    const all = (await api('GET', '/api/transfers')).json ?? []
    const t = Array.isArray(all) ? all.find((x) => x.id === id) : null
    if (t && ['finished', 'failed', 'cancelled'].includes(t.status)) {
      return { status: t.status, error: t.error, note: t.note ?? null }
    }
    await sleep(1000)
  }
  return { status: 'timeout', error: null, note: null }
}
const taskView = async (id) =>
  ((await api('GET', '/api/sync/tasks')).json?.tasks ?? []).find((t) => t.id === id) ?? null

// 本机临时目录：每个场景一个
const localRoot = mkdtempSync(join(tmpdir(), 'cirrus-sync-diag-'))
const write = (rel, content) => {
  const full = join(localRoot, rel)
  mkdirSync(join(full, '..'), { recursive: true })
  writeFileSync(full, content)
}
const dirOf = (name) => {
  const p = join(localRoot, name)
  mkdirSync(p, { recursive: true })
  return p
}

const created = []
const manual = { type: 'manual' }
const base = { recursive: true, exclude: [], name: '', schedule: manual, watch: false, delete: false }

console.log('[A 任务与校验]')
{
  const bad1 = await api('POST', '/api/sync/tasks', {
    ...base,
    direction: 'upload',
    delete: true,
    local_dir: dirOf('src-bad'),
    cloud_dir: '/',
  })
  check('镜像上传到云盘根目录被拒绝', bad1.status === 400, `${bad1.status} ${bad1.json?.message ?? ''}`)

  const driveRoot = localRoot.slice(0, 3)
  const bad2 = await api('POST', '/api/sync/tasks', {
    ...base,
    direction: 'download',
    delete: true,
    local_dir: driveRoot,
    cloud_dir: TMP,
  })
  check('镜像下载到盘符根目录被拒绝', bad2.status === 400, `${bad2.status} ${bad2.json?.message ?? ''}`)

  const bad3 = await api('POST', '/api/sync/tasks', {
    ...base,
    direction: 'download',
    watch: true,
    local_dir: dirOf('dl-watch'),
    cloud_dir: TMP,
  })
  check('下载方向开启文件夹监控被拒绝', bad3.status === 400, `${bad3.status} ${bad3.json?.message ?? ''}`)

  const bad4 = await api('POST', '/api/sync/tasks', { ...base, direction: 'upload', local_dir: '', cloud_dir: TMP })
  check('本地目录为空被拒绝', bad4.status === 400, `${bad4.status}`)
}
const createTask = async (name, def) => {
  const r = await api('POST', '/api/sync/tasks', { ...base, name, ...def })
  if (r.status !== 200 || !r.json?.task?.id) throw new Error(`创建任务失败：${r.status} ${JSON.stringify(r.json)}`)
  created.push(r.json.task.id)
  return r.json.task
}
const runTask = async (id) => {
  const r = await api('POST', '/api/sync/tasks/run', { id })
  if (r.status !== 200 || !r.json?.task_id) return { http: r.status, body: r.json, wait: null }
  return { http: r.status, body: r.json, wait: await waitTransfer(r.json.task_id) }
}

try {
  // ---------- B 手动上传 + 预览 ----------
  console.log('\n[B 手动上传]')
  const src = dirOf('src')
  write('src/a.txt', 'alpha\n')
  write('src/c.bin', Buffer.alloc(2048, 1))
  write('src/sub/b.txt', 'bravo\n')
  // 专用测试目录没有就建（已存在时后端回 409、忽略）：同步任务只在它下面建目录
  await api('POST', '/api/files/mkdir', { path: '/cirrus-test' })
  const up = await createTask('diag-upload', { direction: 'upload', local_dir: src, cloud_dir: TMP })
  let v = await taskView(up.id)
  check(
    '新建任务的初始状态',
    v && v.running === false && v.run_task_id === null && v.last_run === null && v.next_run === null,
    JSON.stringify({ running: v?.running, run_task_id: v?.run_task_id, last_run: v?.last_run, next_run: v?.next_run })
  )

  let r1 = await runTask(up.id)
  check('手动运行 → 传输任务成功', r1.wait?.status === 'finished', JSON.stringify(r1.wait ?? r1.body))
  check(
    '云端出现 3 个条目（含子目录）',
    JSON.stringify(await listCloud(TMP)) === JSON.stringify(['a.txt', 'c.bin', 'sub']),
    JSON.stringify(await listCloud(TMP))
  )
  check('子目录内容正确', JSON.stringify(await listCloud(`${TMP}/sub`)) === JSON.stringify(['b.txt']))
  v = await taskView(up.id)
  check(
    '上次运行记为手动成功，上传 3',
    v?.last_run?.status === 'ok' &&
      v.last_run.trigger === 'manual' &&
      v.last_run.uploaded === 3 &&
      v.running === false &&
      v.run_task_id === null,
    JSON.stringify(v?.last_run)
  )

  r1 = await runTask(up.id)
  v = await taskView(up.id)
  check(
    '无变化时再运行：成功且上传 0',
    v?.last_run?.status === 'ok' && v.last_run.uploaded === 0,
    JSON.stringify(v?.last_run)
  )

  write('src/a.txt', 'alpha-changed\n')
  const pv = await api('POST', '/api/sync/tasks/preview', { id: up.id })
  const acts = (pv.json?.actions ?? []).filter((a) => a.action !== 'skip')
  check(
    '预览只列出变化的那一个文件',
    pv.status === 200 &&
      acts.length === 1 &&
      acts[0].action === 'upload' &&
      acts[0].path === 'a.txt' &&
      acts[0].change === 'changed',
    JSON.stringify(acts)
  )
  r1 = await runTask(up.id)
  v = await taskView(up.id)
  check('运行后上传 1', v?.last_run?.status === 'ok' && v.last_run.uploaded === 1, JSON.stringify(v?.last_run))

  // ---------- C 来源为空护栏 ----------
  console.log('\n[C 来源为空护栏]')
  const seed = dirOf('seed')
  write('seed/x.txt', 'x\n')
  const seedTask = await createTask('diag-seed', { direction: 'upload', local_dir: seed, cloud_dir: TMP2 })
  await runTask(seedTask.id)
  check('护栏目标的初始内容', JSON.stringify(await listCloud(TMP2)) === JSON.stringify(['x.txt']))

  const guard = await createTask('diag-guard', {
    direction: 'upload',
    delete: true,
    local_dir: dirOf('empty'),
    cloud_dir: TMP2,
  })
  const rg = await runTask(guard.id)
  v = await taskView(guard.id)
  check(
    '来源为空 + 镜像删除 → 跳过不执行',
    v?.last_run?.status === 'skipped' && /空/.test(v.last_run.message ?? ''),
    JSON.stringify(v?.last_run)
  )
  // 护栏跳过时后端仍登记一个立即收尾的传输任务，把原因显示在传输页
  const guardRun = rg.body?.task_id ? await waitTransfer(rg.body.task_id, 30_000) : { status: 'none' }
  check(
    '跳过的运行不执行任何动作，原因可见',
    ['failed', 'cancelled', 'none'].includes(guardRun.status) &&
      /来源目录为空/.test(guardRun.error ?? rg.body?.message ?? '') &&
      v?.last_run?.deleted === 0 &&
      v?.last_run?.uploaded === 0,
    JSON.stringify({ status: guardRun.status, error: guardRun.error, last_run: v?.last_run })
  )
  check(
    '护栏之后云端内容原样',
    JSON.stringify(await listCloud(TMP2)) === JSON.stringify(['x.txt']),
    JSON.stringify(await listCloud(TMP2))
  )

  // ---------- D 自动执行不删除 / 手动镜像才删除 / 文件夹监控 ----------
  console.log('\n[D 自动执行不删除 + 文件夹监控]')
  const mir = dirOf('mirror')
  write('mirror/p.txt', 'p\n')
  write('mirror/q.txt', 'q\n')
  const mt = await createTask('diag-mirror', { direction: 'upload', delete: true, local_dir: mir, cloud_dir: TMP3 })
  await runTask(mt.id)
  check(
    '镜像任务首次运行上传 2',
    JSON.stringify(await listCloud(TMP3)) === JSON.stringify(['p.txt', 'q.txt']),
    JSON.stringify(await listCloud(TMP3))
  )

  rmSync(join(mir, 'q.txt'))
  const pv2 = await api('POST', '/api/sync/tasks/preview', { id: mt.id })
  const dels = (pv2.json?.actions ?? []).filter((a) => a.action === 'delete')
  check(
    '预览列出 1 个删除（目标云端），没有上传',
    pv2.status === 200 &&
      dels.length === 1 &&
      dels[0].target === 'cloud' &&
      /q\.txt/.test(dels[0].path) &&
      !(pv2.json?.actions ?? []).some((a) => a.action === 'upload' || a.action === 'download'),
    JSON.stringify(pv2.json?.actions)
  )

  // 开启文件夹监控：本地变化触发自动运行，自动运行不得删除
  const upd = await api('POST', '/api/sync/tasks/update', {
    id: mt.id,
    ...base,
    name: 'diag-mirror',
    direction: 'upload',
    delete: true,
    watch: true,
    local_dir: mir,
    cloud_dir: TMP3,
  })
  check(
    '更新任务开启监控',
    upd.status === 200 && upd.json?.task?.watch === true,
    `${upd.status} ${upd.json?.message ?? ''}`
  )
  write('mirror/p.txt', 'p-touched\n')
  const auto = await until(
    async () => {
      const t = await taskView(mt.id)
      return t?.last_run?.trigger === 'watch' && !t.running ? t : null
    },
    { tries: 90, gap: 2000 }
  )
  check('本地变化后监控自动运行', Boolean(auto), JSON.stringify(auto?.last_run))
  check(
    '自动运行不删除：云端仍有 q.txt',
    (await listCloud(TMP3)).includes('q.txt'),
    JSON.stringify(await listCloud(TMP3))
  )

  // 手动运行：镜像删除生效（只删自建临时目录里的自建文件）
  const rm = await runTask(mt.id)
  v = await taskView(mt.id)
  check(
    '手动运行 → 镜像删除执行',
    rm.wait?.status === 'finished' && v?.last_run?.deleted === 1,
    JSON.stringify(v?.last_run)
  )
  check(
    '云端 q.txt 已不在，p.txt 还在',
    JSON.stringify(await listCloud(TMP3)) === JSON.stringify(['p.txt']),
    JSON.stringify(await listCloud(TMP3))
  )

  // ---------- E 下载方向 ----------
  console.log('\n[E 下载方向]')
  const dl = await createTask('diag-download', {
    direction: 'download',
    local_dir: dirOf('downloaded'),
    cloud_dir: TMP,
  })
  const rd = await runTask(dl.id)
  v = await taskView(dl.id)
  check(
    '下载任务运行成功',
    rd.wait?.status === 'finished' && v?.last_run?.status === 'ok',
    JSON.stringify(v?.last_run ?? rd.wait)
  )
  const got = [
    existsSync(join(localRoot, 'downloaded/a.txt')),
    existsSync(join(localRoot, 'downloaded/c.bin')),
    existsSync(join(localRoot, 'downloaded/sub/b.txt')),
  ]
  check('本地拿到 3 个文件（保持目录结构）', got.every(Boolean), JSON.stringify(got))

  // ---------- F 定时 ----------
  console.log('\n[F 定时]')
  const every5 = await api('POST', '/api/sync/tasks/update', {
    id: up.id,
    ...base,
    name: 'diag-upload',
    direction: 'upload',
    local_dir: src,
    cloud_dir: TMP,
    schedule: { type: 'interval', minutes: 5 },
  })
  v = every5.json?.task
  const delta = v?.next_run ? Date.parse(v.next_run) - Date.now() : NaN
  check(
    '每隔 5 分钟 → 下次运行约 5 分钟后',
    every5.status === 200 && delta > 4 * 60_000 && delta <= 6 * 60_000,
    `${v?.next_run}（${Math.round(delta / 1000)}s 后）`
  )

  const daily = await api('POST', '/api/sync/tasks/update', {
    id: up.id,
    ...base,
    name: 'diag-upload',
    direction: 'upload',
    local_dir: src,
    cloud_dir: TMP,
    schedule: { type: 'daily', time: '23:59' },
  })
  v = daily.json?.task
  const local = v?.next_run ? new Date(v.next_run) : null
  check(
    '每天 23:59 → 下次运行在 23:59',
    daily.status === 200 &&
      local &&
      local.getHours() === 23 &&
      local.getMinutes() === 59 &&
      Date.parse(v.next_run) > Date.now(),
    v?.next_run ?? ''
  )
  const bad5 = await api('POST', '/api/sync/tasks/update', {
    id: up.id,
    ...base,
    name: 'diag-upload',
    direction: 'upload',
    local_dir: src,
    cloud_dir: TMP,
    schedule: { type: 'daily', time: '25:00' },
  })
  check('非法时间被拒绝', bad5.status === 400, `${bad5.status}`)
  const back = await api('POST', '/api/sync/tasks/update', {
    id: up.id,
    ...base,
    name: 'diag-upload',
    direction: 'upload',
    local_dir: src,
    cloud_dir: TMP,
  })
  check(
    '改回手动 → 没有下次运行',
    back.status === 200 && back.json?.task?.next_run === null,
    JSON.stringify(back.json?.task?.next_run)
  )
} finally {
  // ---------- G 清理 ----------
  console.log('\n[G 清理]')
  for (const id of created) {
    await api('POST', '/api/sync/tasks/delete', { id })
  }
  const left = ((await api('GET', '/api/sync/tasks')).json?.tasks ?? []).filter((t) => created.includes(t.id))
  check('测试任务已删除', left.length === 0, `残留 ${left.length}`)
  for (const d of [TMP3, TMP2, `${TMP}/sub`, TMP]) {
    await api('POST', '/api/files/delete', { path: d, recursive: true })
  }
  // 后端列表缓存对本程序自己的删除会立刻失效
  const root = ((await api('GET', '/api/files/list?path=%2Fcirrus-test&page=1&page_size=500')).json?.items ?? []).map(
    (i) => i.name
  )
  check(
    '云端临时目录已删除',
    !root.some((n) => n.startsWith('cirrus-sync-test-')),
    root.filter((n) => n.startsWith('cirrus-')).join(', ') || '(无残留)'
  )
  rmSync(localRoot, { recursive: true, force: true })
  check('本机临时目录已删除', !existsSync(localRoot))
}

const failed = results.filter((x) => !x).length
console.log(`\n合计 ${results.length} 项，失败 ${failed} 项`)
process.exit(failed ? 1 : 0)
