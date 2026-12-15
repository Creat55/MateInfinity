/**
 * 一键构建并打包 MateInfinity Windows x64 便携 Release 压缩包。
 *
 * 流程：
 *   1) 读取 app/Cargo.toml 版本号
 *   2) 执行 `node scripts/plugins.mjs build release`（默认剔除未完善插件，写入并校验 plugins.json）
 *   3) 执行 `cargo build --release -p mateinfinity -p mateinfinity_settings`
 *   4) 组装纯净便携目录 `dist/MateInfinity-v<ver>-windows-x64/`
 *   5) 打包 `dist/MateInfinity-v<ver>-windows-x64.zip` 并输出 SHA-256 校验值
 *
 * 用法：
 *   node scripts/package-release.mjs [--skip-build] [--all]
 */
import { execSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import {
  copyFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  statSync,
} from 'node:fs'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const ROOT = resolve(fileURLToPath(new URL('.', import.meta.url)), '..')
const SKIP_BUILD = process.argv.includes('--skip-build')
const INCLUDE_ALL = process.argv.includes('--all')

function fail(msg) {
  console.error(`\n[package] 错误：${msg}\n`)
  process.exit(1)
}

function run(cmd) {
  console.log(`[package] > ${cmd}`)
  execSync(cmd, { cwd: ROOT, stdio: 'inherit' })
}

function readAppVersion() {
  const cargoToml = readFileSync(join(ROOT, 'app', 'Cargo.toml'), 'utf8')
  const match = cargoToml.match(/^version\s*=\s*"([^"]+)"/m)
  if (!match) fail('无法从 app/Cargo.toml 解析版本号')
  return match[1]
}

function sha256(filePath) {
  return createHash('sha256').update(readFileSync(filePath)).digest('hex')
}

const version = readAppVersion()
const pkgName = `MateInfinity-v${version}-windows-x64`
const distRoot = join(ROOT, 'dist')
const stageDir = join(distRoot, pkgName)
const zipPath = join(distRoot, `${pkgName}.zip`)

if (!SKIP_BUILD) {
  const allFlag = INCLUDE_ALL ? ' --all' : ''
  run(`node scripts/plugins.mjs build release${allFlag}`)
  run('cargo build --release -p mateinfinity -p mateinfinity_settings')
}

const releaseDir = join(ROOT, 'target', 'release')
const monitorExe = join(releaseDir, 'MateInfinity.exe')
const settingsExe = join(releaseDir, 'MateInfinitySettings.exe')
const appResDir = join(ROOT, 'app', 'resources')
const manifestPath = join(appResDir, 'plugins.json')

for (const req of [monitorExe, settingsExe, manifestPath]) {
  if (!existsSync(req)) fail(`缺少构建产物：${req}`)
}

const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'))
if (manifest.profile !== 'release') {
  fail(`resources/plugins.json 的 profile=${manifest.profile} 不是 release，请先执行 release 构建`)
}

rmSync(stageDir, { recursive: true, force: true })
rmSync(zipPath, { force: true })
mkdirSync(join(stageDir, 'resources'), { recursive: true })

copyFileSync(monitorExe, join(stageDir, 'MateInfinity.exe'))
copyFileSync(settingsExe, join(stageDir, 'MateInfinitySettings.exe'))
copyFileSync(join(ROOT, 'README.md'), join(stageDir, 'README.md'))
copyFileSync(manifestPath, join(stageDir, 'resources', 'plugins.json'))

for (const entry of manifest.plugins) {
  const src = join(appResDir, entry.file)
  if (!existsSync(src)) fail(`缺少插件 DLL：${src}`)
  copyFileSync(src, join(stageDir, 'resources', entry.file))
}

cpSync(join(ROOT, 'lang'), join(stageDir, 'resources', 'lang'), { recursive: true })
const pawnioDir = join(appResDir, 'pawnio')
if (existsSync(pawnioDir)) {
  cpSync(pawnioDir, join(stageDir, 'resources', 'pawnio'), { recursive: true })
}

run(
  `powershell -NoProfile -Command "Compress-Archive -Path '${stageDir}\\*' -DestinationPath '${zipPath}' -CompressionLevel Optimal"`,
)

const zipStat = statSync(zipPath)
const zipMb = (zipStat.size / (1024 * 1024)).toFixed(2)
const hash = sha256(zipPath)

console.log('\n============================================================')
console.log(`[package] 发布包生成完成：${zipPath}`)
console.log(`[package] 体积：${zipMb} MiB (${zipStat.size} bytes)`)
console.log(`[package] SHA-256：${hash}`)
console.log(`[package] 包含插件 (${manifest.plugins.length})：${manifest.plugins.map((p) => p.file).join(', ')}`)
console.log('============================================================\n')
