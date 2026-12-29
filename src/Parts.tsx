import { memo, useMemo, useState, useEffect, useRef } from 'react'
import { Check, ChevronRight, FolderOpen, Moon, X } from 'lucide-react'

import { Thing, Item, fmt, Lang, Act, Run } from './lib/data'
import { Thumb } from './Tree'
export function BigNumber({ value }: { value: number }) {
  const [shown, set] = useState(0),
    current = useRef(0)
  useEffect(() => {
    if (current.current === value) return
    if (Math.abs(current.current - value) < 1024 || fmt(current.current) === fmt(value)) {
      current.current = value
      set(value)
      return
    }
    let id = 0
    let start = performance.now(),
      initial = current.current
    function frame(now: number) {
      const k = Math.min(1, (now - start) / 320)
      current.current = initial + (value - initial) * (1 - (1 - k) ** 4)
      set(current.current)
      if (k < 1) id = requestAnimationFrame(frame)
    }
    id = requestAnimationFrame(frame)
    return () => cancelAnimationFrame(id)
  }, [value])
  const [num, unit] = fmt(shown).split(' ')
  return (
    <span className="big">
      {num}
      <em>{unit}</em>
    </span>
  )
}
function amount(i: Item, t: Lang) {
  return i.records ? i.records.toLocaleString() + t(' 条', ' records') : fmt(i.bytes)
}
function label(i: Item, t: Lang) {
  const labels: Record<string, string> = {
    uninstall: t('标准卸载并回收残留数据', 'Uninstall and recycle residual data'),
    cache: t('仅清缓存', 'Caches only'),
    urls: t('浏览记录', 'History'),
    downloads: t('下载记录', 'Download history'),
    cookies: 'Cookies',
    autofill: t('表单自动填充', 'Form history'),
  }
  if (i.app === 'uninstall') return i.label.replace(/uninstall$/, labels.uninstall)
  return (
    labels[
      (
        {
          moz_places: 'urls',
          moz_cookies: 'cookies',
          moz_formhistory: 'autofill',
        } as Record<string, string>
      )[i.label] || i.label
    ] || i.label
  )
}
export const ThingRow = memo(function ThingRow({
  x,
  t,
  act,
  selected,
  demo,
}: {
  x: Thing
  t: Lang
  act: Act
  selected: Set<string>
  demo: boolean
}) {
  const [open, toggle] = useState(false)
  const [limit, more] = useState(30)
  const ids = useMemo(
      () =>
        x.items
          .filter((i) => i.action && i.app !== 'uninstall' && i.tier !== 'erase' && !i.covers.length)
          .map((i) => i.id),
      [x],
    ),
    all = ids.length > 0 && ids.every((i) => selected.has(i))
  const badges: Record<string, string> = {
    lossless: t('无损', 'Lossless'),
    regenerable: t('可再生', 'Rebuildable'),
    yours: t('进回收站', 'Recycle Bin'),
    erase: t('永久清除', 'Erase'),
    guide: t('指引', 'Guide'),
  }
  return (
    <article className="card row">
      <div className="flex items-center gap-3">
        <input
          type="checkbox"
          className="round"
          disabled={!ids.length}
          checked={all}
          onChange={() => act('set_selection_batch', { ids, selected: !all })}
        />
        <button className="plain grow text-left min-w-0" onClick={() => toggle(!open)}>
          <div className="grow min-w-0">
            <b>{x.title}</b>
            {x.detail === 'running' && (
              <span className="tag warn">{t('运行中，清理时跳过', 'Running · skipped')}</span>
            )}
            {x.detail.startsWith('idle') && (
              <span className="tag">{t('闲置超过 90 天', 'Idle over 90 days')}</span>
            )}
            {x.detail === 'sleeping' && (
              <span className="tag">
                <Moon size={12} />
                {t('沉睡', 'Sleeping')}
              </span>
            )}
            <small title={x.path}>
              {x.path} {x.activitySource}
            </small>
          </div>
          <b>
            {fmt(x.reclaimable)}
            <small>
              {t('占用', 'Used')} {fmt(x.bytes)}
            </small>
          </b>
          <ChevronRight size={17} style={{ transform: open ? 'rotate(90deg)' : '' }} />
        </button>
      </div>
      {open &&
        x.items.slice(0, limit).map((i) => (
          <div
            className="item flex gap-3 items-center"
            key={i.id}
            onContextMenu={(e) => {
              e.preventDefault()
              if (!demo) act('reveal_in_explorer', { path: i.path })
            }}
          >
            <input
              type="checkbox"
              disabled={!i.action}
              checked={selected.has(i.id)}
              onChange={() => act('toggle_selection', { id: i.id })}
            />
            <Thumb path={i.path} demo={demo} />
            <div className="grow min-w-0">
              <b>{label(i, t)}</b>
              <span className={'tag ' + i.tier}>
                {i.app === 'uninstall' && i.action ? t('卸载', 'Uninstall') : badges[i.tier]}
              </span>
              <small title={i.path}>{i.path}</small>
              {i.reason !== i.restore && <small>{i.reason}</small>}
              <code>{i.restore}</code>
              {i.warnings.map((w) => (
                <p key={w} className="warn">
                  {w}
                </p>
              ))}
            </div>
            {amount(i, t)}
            <button disabled={demo} onClick={() => act('reveal_in_explorer', { path: i.path })}>
              <FolderOpen size={15} />
            </button>
          </div>
        ))}
      {open && x.items.length > limit && (
        <button onClick={() => more(x.items.length)}>
          {t('展开其余 ' + (x.items.length - limit) + ' 项', 'Show remaining ' + (x.items.length - limit))}
        </button>
      )}
    </article>
  )
})
export const SelectedList = memo(function SelectedList({ items, act }: { items: Item[]; act: Act }) {
  return (
    <div className="selected">
      {items.map((i) => (
        <div key={i.id} className="flex gap-2 items-center">
          <button onClick={() => act('toggle_selection', { id: i.id })}>
            <X size={13} />
          </button>
          <span className="truncate grow" title={i.path}>
            {i.path}
          </span>
          {i.records ? i.records.toLocaleString() : fmt(i.bytes)}
        </div>
      ))}
    </div>
  )
})
export function CleanSheet({
  items,
  t,
  cancel,
  start,
}: {
  items: Item[]
  t: Lang
  cancel: () => void
  start: () => void
}) {
  return (
    <>
      <h2>{t('确认清理', 'Review cleanup')}</h2>
      <small>
        {t(
          '保护系统目录、同步目录、密钥与 Git 源码。回收站中的文件仍占用空间。',
          'System folders, sync roots, keys and tracked project outputs are protected. Recycled files still use space.',
        )}
      </small>
      {[
        t('永久清除', 'Erase permanently'),
        t('卸载应用', 'Uninstall'),
        t('直接删除', 'Delete directly'),
        t('工具命令', 'Tool commands'),
        t('移到回收站', 'Recycle'),
      ].map((name, j) => {
        const list = items.filter(
          (i) =>
            (i.tier === 'erase'
              ? 0
              : i.app === 'uninstall'
                ? 1
                : i.action && 'command' in i.action
                  ? 3
                  : i.tier === 'yours'
                    ? 4
                    : 2) === j,
        )
        return (
          <section key={name}>
            <h4>
              {name} · {list.length}
            </h4>
            {list.map((i) => (
              <div key={i.id} className={i.app === 'treemap' ? 'highlight' : ''}>
                <div className="flex gap-2">
                  <span className="grow break-all">
                    {label(i, t)} · {i.path}
                  </span>
                  {amount(i, t)}
                </div>
                <code>{i.restore}</code>
                <p className="warn">{i.warnings.join(' ')}</p>
              </div>
            ))}
          </section>
        )
      })}
      <div className="flex justify-end gap-2">
        <button onClick={cancel}>{t('取消', 'Cancel')}</button>
        <button className="primary" onClick={start}>
          {t('清理', 'Clean')}
        </button>
      </div>
    </>
  )
}
export function CleanRunView({ run, t, act }: { run: Run; t: Lang; act: Act }) {
  const recycled = run.rows
    .filter((r) => r.state === 'done' && r.item.tier === 'yours' && r.item.app !== 'uninstall')
    .reduce((s, r) => s + r.item.bytes, 0)
  const done = run.state !== 'running',
    total = run.rows.reduce((s, r) => s + (r.item.estimate || r.item.bytes || 1), 0)
  let offset = 0
  const list = useRef<HTMLDivElement>(null)
  useEffect(() => {
    list.current?.querySelector('.running')?.scrollIntoView({ block: 'nearest' })
  }, [run])
  return (
    <div className="run">
      <div className={'ring ' + (done ? '' : 'pulse')}>
        <svg viewBox="0 0 200 200">
          {run.rows.map((r) => {
            const arc = ((r.item.estimate || r.item.bytes || 1) / total) * 100
            const start = offset
            offset += arc
            return (
              <circle
                key={r.item.id}
                cx="100"
                cy="100"
                r="90"
                fill="none"
                pathLength="100"
                stroke={
                  {
                    pending: '#8994a42e',
                    running: '#007aff',
                    done: '#34c759',
                    failed: '#ff453a',
                  }[r.state]
                }
                strokeWidth="11"
                strokeDasharray={Math.max(0.01, arc - Math.min(arc * 0.1, 0.45)) + ' 100'}
                strokeDashoffset={-start}
              />
            )
          })}
        </svg>
        <div>
          {done && !run.rows.some((r) => r.state === 'failed') && run.state === 'finished' ? (
            <Check size={65} color="#34c759" />
          ) : (
            <BigNumber value={run.freed} />
          )}
        </div>
      </div>
      <h2>
        {done
          ? run.state === 'stopped'
            ? t('已停止', 'Stopped')
            : t('清理结束', 'Finished')
          : t('正在清理', 'Cleaning')}
      </h2>
      <p>
        {t('实测已腾出', 'Space freed')} {fmt(run.freed)}
      </p>
      {done && recycled > 0 && (
        <p>
          {t(
            '移到回收站的约 ' + fmt(recycled) + ' 要清空回收站后才会腾出来',
            'Empty the Recycle Bin to free about ' + fmt(recycled),
          )}
        </p>
      )}
      <div ref={list} className="selected">
        {run.rows.map((r) => (
          <div className={r.state} key={r.item.id}>
            <div className="flex gap-4">
              <span className="grow truncate">{r.item.path}</span>
              {
                (
                  {
                    pending: t('等待', 'Pending'),
                    running: t('执行中', 'Running'),
                    done: t('完成', 'Done'),
                    failed: t('未完成', 'Failed'),
                  } as Record<string, string>
                )[r.state]
              }{' '}
              · {fmt(r.freed)}
            </div>
            <p className="warn">{r.error}</p>
          </div>
        ))}
      </div>
      <button className="primary" onClick={() => act(done ? 'close_clean_run' : 'stop_clean')}>
        {done ? t('完成', 'Done') : t('停止', 'Stop')}
      </button>
    </div>
  )
}
