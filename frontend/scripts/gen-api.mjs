#!/usr/bin/env node
/**
 * 接口契约的 TS 生成：单一来源是 Rust（crates/cirrus/src/api/contract.rs，仅测试编译）。
 *
 * - 无参数：先跑 `cargo test -p cirrus schema_file_is_up_to_date`（带
 *   CIRRUS_UPDATE_CONTRACT=1，Rust 侧把最新的契约 schema 写到
 *   `src/api/contract.schema.json`），再把它转成 `src/api/contract.generated.ts`。
 * - `--check`：不跑 cargo，按已提交的 schema 重新生成到内存，与磁盘上的
 *   contract.generated.ts 逐字节比较，不一致非零退出（接入 `npm run verify`）。
 *
 * 产物不要手改；schema 文档顶层的 `x-cirrus-*` 键（路由表 / 错误体类型）是给
 * 前端 mock 按路由校验用的，生成 TS 只用 `$defs`，不把它们传给 compile。
 */
import { spawnSync } from 'node:child_process'
import { readFileSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import * as prettier from 'prettier'
import jsonSchemaToTypescript from 'json-schema-to-typescript'

const { compile } = jsonSchemaToTypescript

const frontendDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const repoRoot = path.resolve(frontendDir, '..')
const schemaPath = path.join(frontendDir, 'src', 'api', 'contract.schema.json')
const outputPath = path.join(frontendDir, 'src', 'api', 'contract.generated.ts')

const BANNER = [
  '/* 接口契约的前端类型：由 Rust 类型生成，不要手改。',
  ' * 来源：crates/cirrus/src/api/contract.rs（进契约的类型）→ contract.schema.json → 本文件。',
  ' * 重新生成：npm --prefix frontend run gen:api',
  ' */',
].join('\n')

/** 顶层声明块：可选的顶层 JSDoc + 一条 export（成员上的注释有缩进，不在这层）。 */
const BLOCK_SPLIT = /^(?<!\*\/\n)(?=(?:\/\*\*[\s\S]*?\*\/\s*)?export )/m
const BLOCK_NAME = /^export (?:interface|type|declare const) (\w+)/m

/**
 * 把「直连 `$ref` 且带兄弟键」的对象改写成 `{ allOf: [原 $ref], ...兄弟键 }`。
 * 只作用于传给 compile 的内存副本，落盘的 schema 不动。
 *
 * schemars 给「类型是另一个契约类型、且写了 `///`」的字段产出 `{ $ref, description }`。
 * json-schema-to-typescript 会把这种 `$ref` 旁边的 `description` 当成**被引用类型**的
 * JSDoc（字段上反而不留），同一个类型从不同的根编译就得到不同的注释，去重时会被
 * 判成「同名不同定义」。包一层单元素 `allOf` 后注释留在字段上，生成的类型名不变。
 */
function liftRefSiblings(node) {
  if (Array.isArray(node)) return node.map(liftRefSiblings)
  if (node === null || typeof node !== 'object') return node
  const { $ref, ...rest } = node
  if ($ref !== undefined && Object.keys(rest).length > 0) {
    return liftRefSiblings({ allOf: [{ $ref }], ...rest })
  }
  return Object.fromEntries(Object.entries(node).map(([key, value]) => [key, liftRefSiblings(value)]))
}

function fail(message) {
  console.error(`gen-api: ${message}`)
  process.exit(1)
}

async function generate() {
  const schema = JSON.parse(readFileSync(schemaPath, 'utf8'))
  const defs = schema.$defs
  if (!defs || typeof defs !== 'object' || Object.keys(defs).length === 0) {
    fail(`contract.schema.json 里没有 $defs：${schemaPath}`)
  }
  const config = (await prettier.resolveConfig(outputPath)) ?? {
    semi: false,
    singleQuote: true,
    printWidth: 120,
    trailingComma: 'all',
  }
  // mock 校验用的顶层 x-cirrus-* 键里的类型引用也要能对上 $defs。
  const references = [...(schema['x-cirrus-routes'] ?? []).map((route) => route.type), schema['x-cirrus-error']].filter(
    Boolean
  )
  for (const name of references) {
    if (!Object.hasOwn(defs, name)) {
      fail(`schema 的 x-cirrus-* 里引用了类型 ${name}，但 $defs 里没有它`)
    }
  }

  // 对 $defs 里的每个类型单独 compile：根就是该类型自己的 schema 展开（带上
  // 完整 $defs 供解析 $ref）。输出会带上被引用的类型，按声明块切开、按类型名
  // 去重；同名块内容必须完全一致（不一致说明同名不同定义，报错退出）。
  const blocks = new Map()
  const compiled = liftRefSiblings(defs)
  for (const name of Object.keys(defs)) {
    const root = { ...compiled[name], $schema: schema.$schema, $defs: compiled }
    const code = await compile(root, name, {
      bannerComment: '',
      additionalProperties: false,
      format: false,
    })
    // format:false 下 j2t 的成员不缩进（成员注释也顶格），直接按「行首可选
    // JSDoc + export」切会把成员片段错并进下一个声明；先 prettier 一次把成员
    // 压回缩进形态，切分才可靠。
    const indented = await prettier.format(code, { ...config, parser: 'typescript' })
    for (const part of indented.split(BLOCK_SPLIT)) {
      // 去掉首尾空白再比对：排在中间的块尾巴上多一个空行（库对不同类型先 / 后输出
      // 被引用者的次序不一样），不算「不一致」。
      const block = part.trim()
      if (!block) continue
      const typeName = block.match(BLOCK_NAME)?.[1]
      if (!typeName) {
        fail(`生成的代码里有识别不出类型名的声明块：\n${block}`)
      }
      if (blocks.has(typeName) && blocks.get(typeName) !== block) {
        fail(`类型 ${typeName} 生成了两份不一致的声明（同名不同定义？）`)
      }
      blocks.set(typeName, block)
    }
  }
  for (const name of Object.keys(defs)) {
    if (!blocks.has(name)) {
      fail(`$defs 里的 ${name} 没有生成对应的声明块`)
    }
  }

  const raw = `${BANNER}\n\n${Object.keys(defs)
    .map((name) => blocks.get(name))
    .join('\n\n')}\n`
  return await prettier.format(raw, { ...config, parser: 'typescript' })
}

const check = process.argv.includes('--check')

if (!check) {
  // Rust 半场：schema_file_is_up_to_date 测试兼作写盘器。
  const result = spawnSync('cargo', ['test', '-p', 'cirrus', 'schema_file_is_up_to_date'], {
    cwd: repoRoot,
    env: { ...process.env, CIRRUS_UPDATE_CONTRACT: '1' },
    stdio: 'inherit',
  })
  if (result.status !== 0) {
    process.exit(result.status ?? 1)
  }
}

const generated = await generate()

if (check) {
  // 比对忽略换行符：开发机的 git 若开着 autocrlf，检出的文件会是 CRLF，内容没变不该报失败。
  const toLf = (text) => text.replace(/\r\n/g, '\n')
  const existing = toLf(readFileSync(outputPath, 'utf8'))
  if (existing !== toLf(generated)) {
    fail('contract.generated.ts 与契约 schema 不一致：运行 `npm --prefix frontend run gen:api` 重新生成')
  }
  console.log('contract.generated.ts 已是最新')
} else {
  writeFileSync(outputPath, generated)
  console.log(`已生成 ${path.relative(repoRoot, outputPath)}`)
}
