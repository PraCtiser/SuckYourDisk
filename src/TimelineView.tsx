import { invoke } from '@tauri-apps/api/core'
import { useState, useEffect } from 'react'
import { Lang, fmt, kinds } from './lib/data'
const keys = ['project', 'media', 'devCache', 'model', 'appData'] as const
type Kind = (typeof keys)[number]
type Day = { day: string; free: number } & Record<Kind, number>
type Detail = {
  previousDay?: string
  changes: { thingId: string; title: string; bytes: number; delta: number; isNew: boolean; kind: Kind }[]
}
const gb = 1e9
const sample: Day[] = Array.from({ length: 14 }, (_, i) => ({
  day: new Date(Date.now() - (13 - i) * 86400000).toISOString().slice(0, 10),
  project: (10 + i * 0.4) * gb,
  media: (i > 6 ? 7 : 3) * gb,
  devCache: (4 + (i % 4)) * gb,
  model: (i > 8 ? 24 : 18) * gb,
  appData: 11 * gb,
  free: (154 - i * 2 - (i % 4)) * gb,
}))
export function TimelineView({
  t,
  names,
  palette,
  demo,
}: {
  t: Lang
  names: string[]
  palette: string[]
  demo: boolean
}) {
  const [days, set] = useState<Day[]>([]),
    [detail, show] = useState<Detail>(),
    [day, choose] = useState(''),
    [more, expand] = useState<string[]>([])
  useEffect(() => {
    let live = true
    ;(demo ? Promise.resolve(sample) : invoke<Day[]>('get_history', { days: 30 })).then((data) => {
      if (live) {
        set(data)
        choose(data.at(-1)?.day || '')
      }
    })
    return () => {
      live = false
    }
  }, [demo])
  useEffect(() => {
    let live = true
    expand([])
    show(undefined)
    if (!day) return
    if (demo) {
      const index = days.findIndex((d) => d.day === day),
        prev = days[index - 1]
      show({
        previousDay: prev?.day,
        changes: keys
          .map((kind, i) => ({
            kind,
            thingId: kind,
            title: ['orbit-web', 'Film 042', 'uv', 'Llama 3', 'WeChat'][i],
            bytes: days[index][kind],
            delta: days[index][kind] - (prev?.[kind] || 0),
            isNew: !prev,
          }))
          .filter((c) => c.delta)
          .sort((a, b) => Math.abs(b.delta) - Math.abs(a.delta)),
      })
    } else
      invoke<Detail>('get_day_detail', { day }).then((d) => {
        if (live) show(d)
      })
    return () => {
      live = false
    }
  }, [day, days, demo])
  const total = (d: Day) => keys.reduce((a, k) => a + d[k], 0)
  const max = Math.max(1, ...days.map(total)),
    high = Math.max(1, ...days.map((d) => Math.ceil(d.free / gb))),
    low = Math.max(0, Math.min(high - 1, ...days.map((d) => Math.floor(d.free / gb))))
  const x = (i: number) => ((i + 0.5) * 720) / days.length,
    y = (d: Day) => 10 + (100 * (high - d.free / gb)) / (high - low)
  const name = (k: Kind) => names[kinds.indexOf(k)],
    color = (k: Kind) => palette[kinds.indexOf(k)]
  return (
    <div className="timeline">
      <h2>{t('谁在吃磁盘', 'What is eating the disk')}</h2>
      <p>
        {days.length
          ? t(
              '近 30 天记录了 ' + days.length + ' 天，选择日期查看变化',
              'Recorded ' + days.length + ' days in the last 30. Select a date to compare.',
            )
          : t('完成扫描后显示每日记录', 'Scan to start daily tracking')}
      </p>
      {!!days.length && (
        <>
          <section className="card">
            <div className="legend">
              {keys.map((k) => (
                <span key={k}>
                  <i style={{ background: color(k) }} />
                  {name(k)}
                </span>
              ))}
            </div>
            <div className="stacks">
              {days.map((d, i) => (
                <button
                  key={d.day}
                  aria-label={d.day}
                  aria-pressed={d.day === day}
                  onClick={() => choose(d.day)}
                  title={[d.day, ...keys.map((k) => name(k) + ' ' + fmt(d[k]))].join('\n')}
                >
                  {keys.map((k) => (
                    <span key={k} style={{ height: (d[k] / max) * 100 + '%', background: color(k) }} />
                  ))}
                  <small>{i % Math.ceil(days.length / 12) === 0 ? d.day.slice(5) : ''}</small>
                </button>
              ))}
            </div>
          </section>
          <section className="card">
            <h3>{t('可用空间', 'Available space')}</h3>
            <div className="freeLine">
              {[high, (high + low) / 2, low].map((v, i) => (
                <small key={i} style={{ top: i * 50 + 'px' }}>
                  {v} GB
                </small>
              ))}
              <svg viewBox="0 0 720 120" preserveAspectRatio="none">
                {[10, 60, 110].map((v) => (
                  <path key={v} d={'M0 ' + v + 'h720'} stroke="var(--line)" />
                ))}
                <polyline
                  fill="none"
                  stroke={palette[9]}
                  strokeWidth="2.5"
                  points={days.map((d, i) => x(i) + ',' + y(d)).join(' ')}
                />
                {days.map((d, i) => (
                  <circle
                    key={d.day}
                    onClick={() => choose(d.day)}
                    cx={x(i)}
                    cy={y(d)}
                    r={day === d.day ? 6 : 3.5}
                    fill={palette[9]}
                  >
                    <title>
                      {d.day} · {fmt(d.free)}
                    </title>
                  </circle>
                ))}
              </svg>
            </div>
          </section>
          <section className="card" key={day}>
            <h3>
              {day} {detail?.previousDay && t('相比 ', 'vs ') + detail.previousDay}
            </h3>
            <div className="change">
              <span>{t('当日逐项变化', 'Daily changes')}</span>
              <span>{t('当日大小', 'Size')}</span>
              <span>{t('变化量', 'Change')}</span>
            </div>
            {detail && !detail.changes.length && <p>{t('暂无变化', 'No changes')}</p>}
            {keys.map((k) => {
              const list = detail?.changes.filter((c) => c.kind === k) || []
              return (
                list.length > 0 && (
                  <details open key={k}>
                    <summary>
                      <i style={{ background: color(k) }} />
                      {name(k)} · {list.length}
                    </summary>
                    {list.slice(0, more.includes(k) ? undefined : 5).map((c) => (
                      <div key={c.thingId} className="change">
                        <span className="truncate" title={c.title}>
                          {c.title}
                        </span>
                        <span>{fmt(c.bytes)}</span>
                        <span className={c.delta > 0 ? 'increase' : 'decrease'}>
                          {c.isNew ? t('新出现', 'new') : (c.delta > 0 ? '+' : '−') + fmt(Math.abs(c.delta))}
                        </span>
                      </div>
                    ))}
                    {list.length > 5 && !more.includes(k) && (
                      <button onClick={() => expand([...more, k])}>
                        {t('还有 ' + (list.length - 5) + ' 个…', list.length - 5 + ' more…')}
                      </button>
                    )}
                  </details>
                )
              )
            })}
          </section>
        </>
      )}
    </div>
  )
}
