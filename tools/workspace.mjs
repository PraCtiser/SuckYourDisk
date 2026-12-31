import fs from 'node:fs'
import path from 'node:path'
import { createHash } from 'node:crypto'
import { execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'

const root = path.dirname(path.dirname(fileURLToPath(import.meta.url)))
process.chdir(root)
const join = path.join
const git = (...args) => execFileSync('git', args, { encoding: 'utf8' }).trim()
const main = path.dirname(git('rev-parse', '--path-format=absolute', '--git-common-dir'))
const cache = join(main, '.cache')
const digest = file => createHash('sha256').update(fs.readFileSync(file)).digest('hex')
const run = (cmd, args, cwd = root) => execFileSync(cmd, args, { cwd, stdio: 'inherit' })
const npm = (args, cwd) => process.platform === 'win32'
  ? run('cmd.exe', ['/d', '/c', 'npm.cmd', ...args], cwd)
  : run('npm', args, cwd)

function directory(dir) {
  fs.mkdirSync(dir, { recursive: true })
  if (fs.realpathSync.native(dir).toLowerCase() !== path.resolve(dir).toLowerCase())
    throw Error('Unexpected redirect: ' + dir)
  return dir
}

// The OS arbitrates concurrent worktrees. A crashed process leaves a busy
// marker, so another build never assumes it owns the interrupted job.
function reserve() {
  const targets = directory(join(cache, 'target'))
  for (let i = 0; i < 16; i++) {
    const slot = i ? 'parallel-' + i : 'shared'
    const marker = join(targets, slot + '.busy')
    try {
      fs.writeFileSync(marker, process.pid + ' ' + root, { flag: 'wx' })
    } catch (e) {
      if (e.code === 'EEXIST') continue
      throw e
    }
    process.on('exit', () => fs.unlinkSync(marker))
    return directory(join(targets, slot))
  }
  throw Error('All build slots busy')
}

function frontend() {
  // Resolve dependencies through an ancestor. No shared writable links in
  // worktrees, and npm ci never runs against an existing installation.
  const sameDrive = (a, b) => path.parse(a).root.toLowerCase() === path.parse(b).root.toLowerCase()
  const base = sameDrive(root, main) ? cache : process.env.LOCALAPPDATA
  if (!base || !sameDrive(root, base)) throw Error('Use npm ci on this volume')
  const home = directory(join(base, 'SuckYourDisk-build', 'npm'))
  const manifests = ['package.json', 'package-lock.json']
  const key = createHash('sha256').update([...manifests.map(digest), process.version,
    process.arch, process.platform, process.env.NODE_ENV || ''].join(':')).digest('hex').slice(0, 24)
  const store = join(home, key)
  if (!fs.existsSync(store)) {
    const tmp = fs.mkdtempSync(join(home, 'install-'))
    for (const name of manifests) fs.copyFileSync(name, join(tmp, name))
    try {
      npm(['ci', '--include=dev', '--no-audit', '--no-fund', '--prefer-offline'], tmp)
    } catch (e) {
      fs.rmSync(tmp, { recursive: true })
      throw e
    }
    try { fs.renameSync(tmp, store) }
    catch (e) {
      if (!fs.existsSync(store)) throw e
      // A second installer won. Only discard our own freshly installed tree.
      fs.rmSync(tmp, { recursive: true })
    }
  }
  directory(store)
  for (const name of manifests)
    if (digest(name) !== digest(join(store, name))) throw Error('Cache mismatch')
  console.log('npm dependencies:', store)
  const stage = fs.mkdtempSync(join(store, 'test-'))
  try {
    for (const name of ['src', 'index.html', 'vite.config.ts', 'tsconfig.json', 'package.json']) {
      fs.cpSync(name, join(stage, name), { recursive: true, filter: p => {
        if (fs.lstatSync(p).isSymbolicLink()) throw Error('Unexpected link: ' + p)
        return true
      } })
    }
    npm(['run', 'build'], stage)
    fs.cpSync(join(stage, 'dist'), directory(join(root, 'dist')), { recursive: true })
  } finally {
    fs.rmSync(stage, { recursive: true })
  }
}

function archive(input) {
  const version = JSON.parse(fs.readFileSync('package.json')).version
  if (!/^\d+\.\d+\.\d+$/.test(version)) throw Error('Expected stable version')
  const tag = 'v' + version
  const names = ['SuckYourDisk_' + version + '_x64-setup.exe',
    'SuckYourDisk_' + version + '_x64_en-US.msi',
    'SuckYourDisk-' + tag + '-windows-x64-portable.zip']
  const sums = 'SHA256SUMS.txt'
  const lines = fs.readFileSync(join(input, sums), 'utf8').trim().split(/\r?\n/)
  if (lines.length !== names.length) throw Error('Unexpected checksum list')
  const files = [...names, sums].map(name => {
    const src = join(input, name)
    const hash = digest(src)
    if (name !== sums && !lines.includes(hash + '  ' + name)) throw Error('Bad checksum: ' + name)
    return { name, src, hash }
  })
  const dest = directory(join(main, 'releases', tag))
  for (const { name, src, hash } of files) {
    const out = join(dest, name)
    if (fs.lstatSync(out, { throwIfNoEntry: false })?.isSymbolicLink()) throw Error('Unexpected link: ' + out)
    if (!fs.existsSync(out)) fs.copyFileSync(src, out, fs.constants.COPYFILE_EXCL)
    if (digest(out) !== hash) throw Error('Archive mismatch: ' + out)
    console.log(hash, out)
  }
}

const [action, ...args] = process.argv.slice(2)
if (action === 'archive') archive(args[0])
else if (action === 'frontend') frontend()
else if (action === 'test' || action === 'cargo') {
  process.env.CARGO_HOME = directory(join(cache, 'cargo'))
  process.env.CARGO_TARGET_DIR = reserve()
  console.log('Cargo:', process.env.CARGO_HOME, process.env.CARGO_TARGET_DIR)
  if (action === 'test') frontend()
  run('cargo', action === 'test' ? ['test', '--workspace', '--locked'] : args)
} else throw Error('Expected frontend, test, cargo <args> or archive <directory>')
