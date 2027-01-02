import { TitleBar } from './TitleBar'
import { createRoot } from 'react-dom/client'
import { Component, memo, useMemo, useCallback, useState, useEffect, useRef } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import {
  PieChart,
  HardDrive,
  LayoutDashboard,
  ChartColumn,
  Settings,
  RefreshCw,
  Search,
  ChevronUp,
  X,
  ShieldCheck,
  ArrowUpRight,
  ScanLine,
} from 'lucide-react'
import { kinds, icons, colors, night, Thing, Model, Volume, fmt, Act, Lang } from './lib/data'
import { TreemapView } from './Tree'
import { TimelineView } from './TimelineView'
import { UpdateCard, useRelease } from './UpdateCard'
import { CleanRunView, CleanSheet, BigNumber, ThingRow, SelectedList } from './Parts'
import './style.css'
const pref = matchMedia('(prefers-color-scheme: dark)')
const mini = new URLSearchParams(location.search).get('view') === 'tray'
const CapacityBar = memo(function CapacityBar({
  v,
  totals,
  palette,
}: {
  v: Volume
  totals: number[]
  palette: string[]
}) {
  const sum = Math.max(v.total, totals.reduce((a, b) => a + b, 0) + v.free, 1)
  return (
    <div className="capacity">
      {totals.map((n, i) => (
        <div key={i} style={{ background: palette[i], width: (n / sum) * 100 + '%' }} />
      ))}
    </div>
  )
})
function TrayPanel({
  v,
  totals,
  palette,
  status,
  t,
  isDark,
  estimate,
}: {
  v?: Volume
  totals: number[]
  palette: string[]
  status: string
  t: Lang
  isDark: boolean
  estimate: number
}) {
  return (
    <div className={'app mini ' + (isDark ? 'dark' : '')}>
      <div className="flex items-center justify-between">
        <b>
          {v?.mountPoint} {t('可用空间', 'Available')}
        </b>
        <small className="liveBadge">
          <i />
          {status}
        </small>
      </div>
      <BigNumber value={v?.free || 0} />
      {v && <CapacityBar {...{ v, totals, palette }} />}
      <div className="flex items-center justify-between">
        <span>{t('可以再腾出', 'Reclaimable')}</span>
        <b>{fmt(estimate)}</b>
      </div>
      <button className="primary" onClick={() => invoke('open_main')}>
        {t('打开 SuckYourDisk', 'Open SuckYourDisk')}
        <ArrowUpRight size={16} />
      </button>
    </div>
  )
}

const selectionCommands = new Set([
  'toggle_selection',
  'set_selection_batch',
  'select_all',
  'deselect_all',
  'invert_selection',
])
function Rows({
  rows,
  t,
  act,
  selected,
  demo,
}: {
  rows: Thing[]
  t: Lang
  act: Act
  selected: Set<string>
  demo: boolean
}) {
  const [limit, more] = useState(40)
  return (
    <>
      {rows.slice(0, limit).map((x) => (
        <ThingRow key={x.id} {...{ x, t, act, selected, demo }} />
      ))}
      {limit < rows.length && (
        <button onClick={() => more((n) => n + 40)}>
          {t('显示更多', 'Show more')} ({rows.length - limit})
        </button>
      )}
    </>
  )
}
function App() {
  const [m, set] = useState<Model>(),
    [volumes, disks] = useState<Volume[]>([]),
    [reading, setReading] = useState(false),
    [page, nav] = useState(-1),
    [input, search] = useState(''),
    [modal, show] = useState(''),
    [expand, fold] = useState(false),
    [error, fail] = useState(''),
    [system, dark] = useState(pref.matches),
    [settings, configure] = useState({
      autoScan: false,
      selectedVolumes: [] as string[],
      autoUpdate: false,
      theme: '',
      language: '',
      closeToTrayDestroyWebview: true,
    }),
    [helper, service] = useState<boolean>(),
    [choosing, choose] = useState(false),
    [picked, pick] = useState<string[]>()
  const lastReport = useRef<Pick<Model, 'revision' | 'scope' | 'report'> | undefined>(undefined)
  useEffect(() => {
    if (modal === 'settings')
      invoke<{ running: boolean }>('helper_status')
        .then((x) => service(x.running))
        .catch(() => service(false))
  }, [modal])
  const [login, setLogin] = useState('loading')
  const [loginError, setLoginError] = useState('')
  const loginRequest = useRef(0)
  const syncLogin = useCallback(async (enabled?: boolean) => {
    const request = ++loginRequest.current
    setLogin('loading')
    setLoginError('')
    try {
      const state = await invoke<string>('login_startup', { enabled: enabled ?? null })
      if (request === loginRequest.current) setLogin(state)
    } catch (error) {
      const state = await invoke<string>('login_startup', { enabled: null }).catch(() => 'unknown')
      if (request === loginRequest.current) {
        setLogin(state)
        setLoginError(String(error))
      }
    }
  }, [])
  useEffect(() => {
    if (modal !== 'settings') return
    const refresh = () => void syncLogin()
    refresh()
    window.addEventListener('focus', refresh)
    return () => window.removeEventListener('focus', refresh)
  }, [modal, syncLogin])
  const release = useRelease()
  const scroller = useRef<HTMLElement>(null)
  const en = settings.language === 'en' || (!settings.language && !navigator.language.startsWith('zh'))
  const t = useCallback<Lang>((zh, enText) => (en ? enText : zh), [en])
  const isDark = settings.theme ? settings.theme === 'dark' : system
  const palette = isDark ? night : colors

  // Keep snapshots and selection deltas in issue order, even with asynchronous IPC.
  const phaseVersion = useRef(0)
  const pending = useRef(Promise.resolve())
  const act = useCallback<Act>((cmd, args) => {
    if (cmd === 'cancel_scan') return invoke<void>(cmd).catch((e) => fail(String(e)))
    const next = pending.current
      .then(async () => {
        if (selectionCommands.has(cmd)) {
          const delta = await invoke<Pick<Model, 'selected' | 'plan'>>(cmd, args)
          set((old) => old && { ...old, ...delta })
          return
        }
        if (cmd !== 'get_state') await invoke(cmd, args)
        if (!['update_settings', 'reveal_in_explorer', 'scan_browser_privacy'].includes(cmd)) {
          for (let attempt = 0; attempt < 3; attempt++) {
            const version = phaseVersion.current
            const state = await invoke<Model>('get_state')
            const prev = lastReport.current
            state.report = !state.hasReport
              ? null
              : prev && prev.revision === state.revision && prev.scope === state.scope
                ? prev.report
                : await invoke<Model['report']>('get_volume_report', {
                    id: state.scope,
                    revision: state.revision,
                  })
            if (state.hasReport && !state.report) continue
            lastReport.current = { scope: state.scope, revision: state.revision, report: state.report }
            set((old) => old && version !== phaseVersion.current ? { ...state, phase: old.phase } : state)
            break
          }
        }
      })
      .catch((e) => fail(String(e)))
    pending.current = next
    return next
  }, [])
  const refreshing = useRef(false),
    refreshAgain = useRef(false)
  const refresh = async () => {
    if (refreshing.current) {
      refreshAgain.current = true
      return
    }
    refreshing.current = true
    try {
      do {
        refreshAgain.current = false
        await act('get_state')
      } while (refreshAgain.current)
    } finally {
      refreshing.current = false
    }
  }
  useEffect(() => {
    invoke<typeof settings>('get_settings').then(configure)
    const events = ['live-update', 'report-updated', 'scan-progress', 'clean-progress', 'scan-error'].map(
      (k) =>
        listen(k, (e) => {
          if (k === 'scan-error') fail(String(e.payload))
          if (k === 'scan-progress') {
            phaseVersion.current++
            set((s) => s && { ...s, phase: e.payload as Model['phase'] })
          }
          else if (k === 'clean-progress') set((s) => s && { ...s, run: e.payload as Model['run'] })
          else refresh()
        }),
    )
    void Promise.allSettled(events).then(refresh)
    const listener = () => dark(pref.matches)
    pref.addEventListener('change', listener)
    return () => {
      events.forEach((p) => p.then((f) => f()))
      pref.removeEventListener('change', listener)
    }
  }, [])

  useEffect(() => {
    if (!m) return
    let running = false,
      active = true,
      again = false
    const load = async () => {
      if (document.hidden || !active) return
      if (running) {
        again = true
        return
      }
      running = true
      try {
        const result = await invoke<Volume[]>('list_volumes')
        if (active) disks(result)
      } catch (e) {
        if (active) fail(String(e))
      } finally {
        running = false
        if (again) {
          again = false
          void load()
        }
      }
    }
    document.addEventListener('visibilitychange', load)
    load()
    const off = listen('volumes-changed', load)
    const i = choosing || !m.hasReport ? setInterval(load, 15000) : undefined
    return () => {
      active = false
      document.removeEventListener('visibilitychange', load)
      clearInterval(i)
      off.then((f) => f())
    }
  }, [m?.demo, m?.hasReport, choosing])
  useEffect(() => {
    function key(e: KeyboardEvent) {
      if (e.key === 'Escape') {
        show('')
        fold(false)
        fail('')
      }
      if (e.ctrlKey && ['r', ','].includes(e.key.toLowerCase())) {
        e.preventDefault()
        if (!m?.run) {
          if (e.key === ',') show('settings')
          else if (m?.hasReport && m.phase === 'idle') act('rescan_current')
        }
      }
    }
    window.addEventListener('keydown', key)
    return () => window.removeEventListener('keydown', key)
  }, [m?.run, m?.hasReport, m?.phase])
  function go(i: number) {
    nav(i)
    fold(false)
    search('')
    scroller.current?.scrollTo(0, 0)
  }

  const [term, debounce] = useState('')
  useEffect(() => {
    if (!input) {
      debounce('')
      return
    }
    const id = setTimeout(() => debounce(input.toLowerCase()), 120)
    return () => clearTimeout(id)
  }, [input])
  const q = input ? term : ''
  const selectedSet = useMemo(() => new Set(m?.selected), [m?.selected])
  const report = m?.report
  const { thingsByKind, totals, reclaimByKind, browsers, records } = useMemo(() => {
    const thingsByKind = kinds.map(() => [] as Thing[])
    const totals = kinds.map(() => 0),
      reclaimByKind = kinds.map(() => 0)

    for (const x of report?.things || []) {
      const i = kinds.indexOf(x.kind)
      if (i < 0) continue
      thingsByKind[i].push(x)
      totals[i] += x.bytes
      reclaimByKind[i] += x.reclaimable
    }
    totals.push(report?.userFiles || 0)
    const browsers = new Set(thingsByKind[7].map((x) => x.title)).size
    const records = thingsByKind[7].reduce((n, x) => x.items.reduce((a, i) => a + i.records, n), 0)
    return {
      thingsByKind,
      totals,
      reclaimByKind,
      browsers,
      records,
    }
  }, [report])
  const rows = useMemo(
    () =>
      !q
        ? thingsByKind[page] || []
        : report?.things.filter(
            (x) =>
              x.path.toLowerCase().includes(q) ||
              x.title.toLowerCase().includes(q) ||
              x.items.some((i) => i.label.toLowerCase().includes(q) || i.path.toLowerCase().includes(q)),
          ) || [],
    [page, q, thingsByKind, report],
  )
  const rowBytes = useMemo(
    () => rows.reduce((n, x) => n + (!q && page === 5 ? x.bytes : x.reclaimable), 0),
    [rows, q, page],
  )
  const titleBar = !mini && <TitleBar t={t} />
  if (!m) return (
    <div className={'app ' + (mini ? 'mini ' : '') + (isDark ? 'dark' : '')}>
      {titleBar}
      <div className="center flex-1">{error || 'SuckYourDisk'}</div>
    </div>
  )
  const { report: r, plan, demo, phase } = m
  const scanning = phase !== 'idle',
    progress = typeof phase === 'object' ? phase.scanning ?? phase.recognizing ?? phase.saving : null
  const names = en
    ? [
        'Projects',
        'Render Frames',
        'Dev Caches',
        'Local Models',
        'Large Files',
        'Applications',
        'App Data',
        'Browsers',
        'System',
        'Your files',
      ]
    : [
        '项目',
        '渲染帧',
        '开发缓存',
        '本地模型',
        '大文件',
        '已安装应用',
        '应用数据',
        '浏览器',
        '系统',
        '你的文件',
      ]
  const titles = [...names.slice(0, 8), t('全盘', 'Disk map'), t('时间线', 'Timeline')]
  const glyphs = [...icons.slice(0, 8), LayoutDashboard, ChartColumn]
  const category = page >= 0 && page < 8
  const byKind = (i: number) => thingsByKind[i]
  const reclaim = (i: number) => reclaimByKind[i]
  const metric = (i: number) =>
    i === 7 && m?.privacyScanned
      ? records.toLocaleString() + t(' 条', ' records')
      : fmt(i === 5 ? totals[i] : reclaim(i))
  function caption(i: number) {
    const a = byKind(i)
    if (i === 7 && !m?.privacyScanned) return t('浏览器缓存', 'Browser cache')
    if (i === 7)
      return (
        browsers +
        t(' 个浏览器的浏览记录和 Cookie；缓存 ', ' browsers · history and cookies · cache ') +
        fmt(reclaim(i))
      )
    if (i === 5)
      return (
        a.length + t(' 个应用 · 闲置 ', ' apps · idle ') + a.filter((x) => x.detail.startsWith('idle')).length
      )
    if (i === 0)
      return (
        a.length +
        t(' 个项目 · 沉睡 ', ' projects · sleeping ') +
        a.filter((x) => x.detail === 'sleeping').length
      )
    if (i === 4) return a.flatMap((x) => x.items).length + t(' 个文件', ' files')
    return t('占用 ', 'Used ') + fmt(totals[i])
  }
  const title = page === -1 ? t('概览', 'Overview') : titles[page]
  const v = r?.volume,
    overview = page === -1 && !q
  const ids = volumes
    .filter((d) =>
      picked
        ? picked.includes(d.id)
        : settings.selectedVolumes.length
          ? settings.selectedVolumes.includes(d.id)
          : d.isSystem,
    )
    .map((d) => d.id)
  const start = async () => {
    const next = { ...settings, selectedVolumes: ids }
    configure(next)
    await act('update_settings', { settings: next })
    choose(false)
    go(-1)
    await act('start_scan', { ids })
  }
  const scope = (id: string) => {
    choose(false)
    fold(false)
    act('set_scope', { id })
  }
  const selectedList = expand && <SelectedList items={plan.items} act={act} />
  const overviewButton = (
    <button
      disabled={scanning}
      className={page === -1 ? 'active' : ''}
      onClick={() => {
        choose(false)
        go(-1)
      }}
    >
      <PieChart />
      {t('概览', 'Overview')}
    </button>
  )
  const descriptions = en
    ? [
        'Dependencies and build outputs · Check the restore command first.',
        'Render sequences',
        'Tool-managed caches · Actual savings may vary.',
        'Downloaded weights · Keep offline copies you still need.',
        'Files of 100 MiB or more · Recycle before removing.',
        'Installed software',
        'Manage storage inside each application.',
        'Close background processes before erasing records.',
      ]
    : [
        '依赖与构建产物 · 清理前请确认恢复命令',
        '作品与渲染序列',
        '开发工具缓存 · 实际释放空间以执行结果为准',
        '本地模型权重 · 注意保留离线副本',
        '100 MiB 以上的个人文件 · 先移到回收站',
        '本机安装的软件',
        '只读统计 · 请在应用内管理存储',
        '清除记录前请完全退出浏览器及其后台进程',
      ]
  const stage =
    typeof phase === 'object' && phase.recognizing
      ? t('正在识别文件…', 'Identifying files…')
      : typeof phase === 'object' && phase.saving
        ? t('正在保存报告…', 'Saving report…')
        : null
  const status = scanning
    ? stage ?? (progress
        ? fmt(progress.bytes) + ' · ' + progress.files.toLocaleString() + t(' 个文件', ' files')
        : phase === 'loading' && m.live === 'catchingUp'
          ? t('正在同步…', 'Syncing…')
          : t('正在分析…', 'Analyzing…'))
    : demo
      ? t('演示模式', 'Demo')
      : m.live === 'live'
        ? t('实时更新', 'Live')
        : t('实时监控已关闭', 'Offline')
  if (mini) {
    const current = volumes.find((d) => (v ? d.id === v.id : d.isSystem)) || v
    return (
      <TrayPanel
        {...{
          v: current,
          totals: v ? totals : [current?.used || 0],
          palette,
          status,
          t,
          isDark,
          estimate: plan.estimate,
        }}
      />
    )
  }
  const breakdown = v && (
    <>
      <CapacityBar {...{ v, totals, palette }} />
      <div className="legend">
        {totals.map(
          (n, i) =>
            n > 0 && (
              <span key={i}>
                <i style={{ background: palette[i] }} />
                {names[i]} {fmt(n)}
              </span>
            ),
        )}
      </div>
    </>
  )
  return (
    <div className={'app ' + (isDark ? 'dark' : '')}>
      {titleBar}
      {m.run ? (
        <CleanRunView run={m.run} act={act} t={t} />
      ) : (
        <>
          <aside>
            {overviewButton}
            <div className="nav">
              {titles.map((label, i) => {
                const Icon = glyphs[i]
                return (
                  <div key={i}>
                    {[0, 7, 8].includes(i) && (
                      <h4>
                        {i === 0
                          ? t('可以清理', 'Reclaim')
                          : i === 7
                            ? t('隐私', 'Privacy')
                            : t('透视', 'Explore')}
                      </h4>
                    )}
                    <button className={page === i ? 'active' : ''} onClick={() => go(i)}>
                      <Icon style={{ color: palette[i] }} />
                      {label}
                      {i < 8 && byKind(i).length > 0 && <small>{i === 7 ? browsers : metric(i)}</small>}
                    </button>
                  </div>
                )
              })}
              {!demo && r && (
                <button
                  disabled={scanning}
                  onClick={() => {
                    choose(true)
                    go(-1)
                  }}
                >
                  <HardDrive />
                  {t('选择分区', 'Choose drives')}
                </button>
              )}
            </div>
            <button onClick={() => show('settings')}>
              <Settings />
              {t('设置', 'Settings')}
              <small>Ctrl+,</small>
            </button>
          </aside>
          <main>
            <header>
              <h3>{title}</h3>
              {!demo && m.volumes.length > 1 && (
                <div className="segments scopes">
                  {[{ id: '__all__', mountPoint: t('全部', 'All') }, ...m.volumes.map((x) => x.volume)].map(
                    (d) => (
                      <button
                        key={d.id}
                        disabled={scanning}
                        className={m.scope === d.id ? 'on' : ''}
                        onClick={() => scope(d.id)}
                      >
                        {d.mountPoint}
                      </button>
                    ),
                  )}
                </div>
              )}
              <div className="search">
                <Search size={16} />
                <input
                  placeholder={t('搜索名称或路径', 'Search name or path')}
                  value={input}
                  onChange={(e) => search(e.target.value)}
                />
              </div>
              {scanning ? (
                <button onClick={() => act('cancel_scan')}>{t('取消分析', 'Cancel scan')}</button>
              ) : (
                r &&
                !demo && (
                  <button title="Ctrl+R" onClick={() => act('rescan_current')}>
                    <RefreshCw size={15} className={scanning ? 'animate-spin' : ''} />
                    {t('重新扫描', 'Rescan')}
                  </button>
                )
              )}
            </header>
            <section ref={scroller} className="body">
              {scanning && r && (
                <div className="notice">
                  <RefreshCw className="animate-spin" size={16} />
                  {status}
                </div>
              )}
              {!r || !v || choosing ? (
                <div className="center">
                  <ScanLine size={76} color={palette[0]} />
                  <h1>{t('看看空间都去哪了', 'See where your space goes')}</h1>
                  <p>
                    {t(
                      '选择一个或多个分区。未经确认不会删除任何文件。',
                      'Select one or more drives. Nothing is deleted without confirmation.',
                    )}
                  </p>
                  {scanning ? (
                    <>
                      <BigNumber value={progress?.bytes || 0} />
                      <p>{status}</p>
                    </>
                  ) : (
                    <>
                      <div className="driveGrid">
                        {volumes.map((d) => (
                          <label key={d.id} className="card drive">
                            <input
                              type="checkbox"
                              checked={ids.includes(d.id)}
                              onChange={(e) =>
                                pick(e.target.checked ? [...ids, d.id] : ids.filter((id) => id !== d.id))
                              }
                            />
                            <span>
                              <b>
                                {d.mountPoint} {d.name}
                              </b>
                              <small>
                                {d.fsType} · {fmt(d.free)} {t('可用', 'free')} / {fmt(d.total)}
                              </small>
                            </span>
                          </label>
                        ))}
                      </div>
                      <button className="primary" disabled={!ids.length} onClick={start}>
                        {t('开始分析', 'Start analysis')} · {ids.length}
                      </button>
                      {r && <button onClick={() => choose(false)}>{t('返回', 'Back')}</button>}
                    </>
                  )}
                </div>
              ) : overview ? (
                <>
                  <div className="flex justify-between items-end">
                    <div>
                      <small>
                        {v.id === '__all__' ? t('全部分区', 'All drives') : v.name + ' ' + v.mountPoint} ·{' '}
                        {t('可用空间', 'Available')}
                      </small>
                      <BigNumber value={v.free} />
                    </div>
                    <div className="text-right">
                      <b>{fmt(v.total)}</b> · {t('已用', 'Used')} {fmt(v.used)}
                      <small>
                        {t('路径逻辑大小（硬链接重复计入）', 'Logical by path (links repeated)')}{' '}
                        {fmt(r.logicalBytes)}
                      </small>
                      <small>
                        <i /> {status}
                      </small>
                    </div>
                  </div>
                  <div className="notice">
                    <ShieldCheck size={17} />
                    {demo
                      ? t('演示模式 · 不会操作真实文件', 'Demo · No real files changed')
                      : (v.id === '__all__'
                          ? Array.from(new Set(m.volumes.map((x) => x.engine))).join(' / ')
                          : r.engine) +
                        ' · ' +
                        t('无法访问的目录', 'Inaccessible directories') +
                        ' ' +
                        r.deniedDirs}
                  </div>
                  {breakdown}
                  <div className="hero card">
                    <div className="flex items-center justify-between">
                      <div>
                        <b>{t('还能放心腾出', 'Ready to reclaim')}</b>
                        <div>
                          <BigNumber value={plan.estimate} />
                          <button className="plain" onClick={() => fold(!expand)}>
                            {plan.items.length} {t('项', 'items')} <ChevronUp size={14} />
                          </button>
                        </div>
                      </div>
                      <button
                        className="primary"
                        disabled={!plan.items.length || scanning}
                        onClick={() => show('confirm')}
                      >
                        {t('一键清理', 'Clean now')}
                      </button>
                    </div>
                    {selectedList}
                  </div>
                  {v.id === '__all__' && (
                    <div className="driveGrid">
                      {m.volumes.map(({ volume: d, files, live, engine }) => (
                        <button
                          className="card drive"
                          disabled={scanning}
                          key={d.id}
                          onClick={() => scope(d.id)}
                        >
                          <HardDrive />
                          <span>
                            <b>
                              {d.mountPoint} {d.name}
                            </b>
                            <small>
                              {fmt(d.used)} / {fmt(d.total)} · {files.toLocaleString()} {t('个文件', 'files')}
                            </small>
                            <small>
                              {engine} · {live ? t('实时更新', 'Live') : t('离线', 'Offline')}
                            </small>
                          </span>
                        </button>
                      ))}
                    </div>
                  )}
                  <div className="gridCards">
                    {names.slice(0, 8).map((name, i) => {
                      const Icon = icons[i]
                      return (
                        <button className="card kind" key={i} onClick={() => go(i)}>
                          <div className="flex gap-2 items-center">
                            <Icon color={palette[i]} size={19} />
                            {name}
                            <ArrowUpRight size={13} className="ml-auto opacity-40" />
                          </div>
                          <strong>{metric(i)}</strong>
                          <small>{caption(i)}</small>
                        </button>
                      )
                    })}
                  </div>
                  <h3 className="mt-6 mb-3">{t('账算清楚', 'Space breakdown')}</h3>
                  <div className="card">
                    {r.things
                      .filter((x) => x.kind === 'system')
                      .map((x) => (
                        <div key={x.id} className="flex justify-between py-1">
                          <span>{x.title}</span>
                          {fmt(x.bytes)}
                        </div>
                      ))}
                    <small>
                      {t('文件数', 'Files')} · {r.scannedFiles.toLocaleString()}
                    </small>
                  </div>
                </>
              ) : category || q ? (
                <>
                  {!q && page === 7 && !demo && !m.privacyScanned && (
                    <div className="card">
                      <p>
                        {t(
                          '默认仅统计浏览器缓存大小。点击后将以只读方式统计浏览历史、下载记录、Cookie 和表单记录的条数。',
                          'Only cache size is scanned by default. Click below to count history, downloads, cookies and form entries in read-only mode.',
                        )}
                      </p>
                      <button
                        className="primary mt-3"
                        disabled={reading || scanning || !!m.run}
                        onClick={async () => {
                          setReading(true)
                          try {
                            await act('scan_browser_privacy')
                          } finally {
                            setReading(false)
                          }
                        }}
                      >
                        {reading ? t('正在统计…', 'Counting…') : t('扫描浏览器记录', 'Scan browser records')}
                      </button>
                    </div>
                  )}
                  <div className="category">
                    {!q && page === 7 ? (
                      <span className="big">{metric(7)}</span>
                    ) : (
                      <BigNumber value={rowBytes} />
                    )}
                    <p>{q ? t('搜索结果', 'Results') + ' · ' + rows.length : descriptions[page]}</p>
                  </div>
                  {!q && (
                    <div className="flex gap-2 my-4">
                      {['select_all', 'deselect_all', 'invert_selection']
                        .slice(0, [5, 7].includes(page) ? 2 : 3)
                        .map((cmd, i) => (
                          <button key={cmd} onClick={() => act(cmd, { kind: kinds[page] })}>
                            {
                              [
                                [5, 7].includes(page) ? t('全选缓存', 'Select All Caches') : t('全选', 'All'),
                                t('全不选', 'None'),
                                t('反选', 'Invert'),
                              ][i]
                            }
                          </button>
                        ))}
                    </div>
                  )}
                  {rows.length ? (
                    <Rows
                      key={[v.id, page, q].join('|')}
                      rows={rows}
                      selected={selectedSet}
                      {...{ t, act, demo }}
                    />
                  ) : (
                    <div className="card">{t('未发现匹配项', 'No matches')}</div>
                  )}
                </>
              ) : page === 8 ? (
                <TreemapView
                  key={r.root}
                  root={r.root}
                  revision={m.revision}
                  {...{ palette, t, act, demo }}
                />
              ) : (
                <TimelineView
                  key={[r.root, ...m.volumes.map((x) => x.volume.id)].join('|')}
                  t={t}
                  names={names}
                  palette={palette}
                  demo={demo}
                />
              )}
            </section>
            {!overview && !choosing && plan.items.length > 0 && (
              <div className="glass float">
                {selectedList}
                <div className="flex items-center justify-between">
                  <button className="plain" onClick={() => fold(!expand)}>
                    <ChevronUp size={17} />
                    {plan.items.length} {t('项', 'items')} · {fmt(plan.estimate)}
                  </button>
                  <button disabled={scanning} className="primary" onClick={() => show('confirm')}>
                    {t('清理…', 'Clean…')}
                  </button>
                </div>
              </div>
            )}
            {(overview || !plan.items.length) && (
              <div className="pill glass">
                <i />
                {status}
              </div>
            )}
          </main>
          {modal === 'settings' ? (
            <dialog
              className="preferences"
              aria-labelledby="prefsTitle"
              ref={openPreferences}
              onCancel={() => show('')}
              onClick={(e) => {
                if (e.target === e.currentTarget) show('')
              }}
            >
              <header>
                <h2 id="prefsTitle">{t('设置', 'Settings')}</h2>
                <button className="plain" aria-label={t('关闭', 'Close')} onClick={() => show('')}>
                  <X size={19} />
                </button>
              </header>
              {scanning && (
                <div className="prefsScan" role="status">
                  <RefreshCw className="animate-spin" size={15} />
                  {status}
                </div>
              )}
              <div className="prefsBody">
                <h3>{t('界面', 'Appearance')}</h3>
                <div className="prefsGroup">
                  {(['language', 'theme'] as const).map((key, j) => (
                    <label key={key}>
                      {j ? t('主题', 'Theme') : t('语言', 'Language')}
                      <select
                        value={settings[key]}
                        onChange={(e) => {
                          const next = { ...settings, [key]: e.target.value }
                          configure(next)
                          act('update_settings', { settings: next })
                        }}
                      >
                        <option value="">{t('跟随系统', 'System')}</option>
                        {j ? (
                          <>
                            <option value="light">{t('浅色', 'Light')}</option>
                            <option value="dark">{t('深色', 'Dark')}</option>
                          </>
                        ) : (
                          <>
                            <option value="zh">中文</option>
                            <option value="en">English</option>
                          </>
                        )}
                      </select>
                    </label>
                  ))}
                </div>
                <h3>{t('启动与窗口', 'Startup and window')}</h3>
                <div className="prefsGroup">
                  <label>
                    <span>
                      {t('开机自启后自动扫描', 'Scan automatically at Windows sign-in')}
                      <small>{t('静默驻留托盘，45 秒后低优先级扫描，不弹出主窗口。', 'Stay in the tray and scan at low priority after 45 seconds.')}</small>
                      {login === 'legacy' && <small>{t('当前为普通登录启动。开启可切换为静默扫描。', 'Standard startup is active. Turn on to switch to silent scanning.')}</small>}
                      {login === 'blocked' && <small>{t('已被 Windows 禁用，请在系统启动应用设置中启用', 'Enable this app in Windows Startup settings.')}</small>}
                      {login === 'other' && <small>{t('已注册其他路径，开启将改用当前程序', 'Another path is registered. Turn on to use this copy.')}</small>}
                      {loginError && <small role="alert">{t('无法读取或更改登录启动设置', 'Cannot read or change login startup')} ({loginError})</small>}
                    </span>
                    <input
                      type="checkbox"
                      checked={login === 'on'}
                      disabled={['loading', 'unknown', 'blocked'].includes(login)}
                      onChange={(e) => void syncLogin(e.target.checked)}
                    />
                  </label>
                  <label>
                    {t('手动启动应用时自动扫描', 'Scan on manual startup')}
                    <input
                      type="checkbox"
                      checked={settings.autoScan}
                      onChange={(e) => {
                        const next = { ...settings, autoScan: e.target.checked }
                        configure(next)
                        act('update_settings', { settings: next })
                      }}
                    />
                  </label>
                  <label>
                    <span>
                      {t('低内存模式', 'Low memory mode')}
                      <small>
                        {t(
                          '关闭窗口时释放界面，仅保留托盘图标',
                          'Release the window on close and keep the tray icon',
                        )}
                      </small>
                    </span>
                    <input
                      type="checkbox"
                      checked={settings.closeToTrayDestroyWebview}
                      onChange={(e) => {
                        const next = {
                          ...settings,
                          closeToTrayDestroyWebview: e.target.checked,
                        }
                        configure(next)
                        act('update_settings', { settings: next })
                      }}
                    />
                  </label>
                </div>
                <h3>{t('诊断', 'Diagnostics')}</h3>
                <div className="prefsGroup">
                  <label>
                    {t('演示模式', 'Demo')}
                    <input
                      type="checkbox"
                      checked={demo}
                      disabled={scanning}
                      onChange={() => {
                        go(-1)
                        act('load_demo_mode', { enabled: !demo })
                        show('')
                      }}
                    />
                  </label>
                  <div className="diagnostic">
                    smd-helper{' '}
                    <span>
                      {helper === undefined
                        ? t('检测中…', 'Checking…')
                        : helper
                          ? t('已连接', 'Connected')
                          : t('不可用', 'Unavailable')}
                    </span>
                  </div>
                  <div className="diagnostic">
                    {t('扫描引擎', 'Scan engine')}
                    <span>{demo ? 'Demo' : r?.engine || t('暂无数据', 'No data')}</span>
                  </div>
                </div>
                <h3>{t('版本与更新', 'Version and updates')}</h3>
                <UpdateCard t={t} release={release} demo={demo} />
              </div>
              <footer>
                <button className="primary" onClick={() => show('')}>
                  {t('完成', 'Done')}
                </button>
              </footer>
            </dialog>
          ) : (
            modal && (
              <div
                className="overlay"
                onMouseDown={(e) => {
                  if (e.target === e.currentTarget) show('')
                }}
              >
                <div className="dialog card">
                  <CleanSheet
                    items={plan.items}
                    t={t}
                    cancel={() => show('')}
                    start={() => {
                      show('')
                      act('start_clean', {
                        itemIds: plan.items.map((i) => i.id),
                        estimate: plan.estimate,
                      })
                    }}
                  />
                </div>
              </div>
            )
          )}
        </>
      )}
      {error && (
        <div className="toast">
          {error}
          <button onClick={() => fail('')}>
            <X size={14} />
          </button>
        </div>
      )}
    </div>
  )
}
class Boundary extends Component<{ children: React.ReactNode }> {
  state = { message: '' }
  static getDerivedStateFromError(error: Error) {
    return { message: error.message }
  }
  render() {
    return this.state.message ? (
      <div className="center">
        <h2>SuckYourDisk</h2>
        <p>{this.state.message}</p>
        <button onClick={() => location.reload()}>Reload / 重新加载</button>
      </div>
    ) : (
      this.props.children
    )
  }
}
createRoot(document.getElementById('root')!).render(
  <Boundary>
    <App />
  </Boundary>,
)
function openPreferences(dialog: HTMLDialogElement | null) {
  if (!dialog) return
  dialog.showModal()
  return () => dialog.close()
}
