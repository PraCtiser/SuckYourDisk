import { useMemo, useState, useEffect, useRef } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { File, FolderOpen, Plus, X } from 'lucide-react'
import { squarify, Box } from './lib/squarify'
import { fmt, kinds, Lang, Act } from './lib/data'
type Node = {
  path: string
  dir: boolean
  name: string
  bytes: number
  kind: string
  aggregate?: boolean
  children: Node[]
}
export function Thumb({ path, demo }: { path: string; demo: boolean }) {
  const [fail, set] = useState(false)
  return fail || demo ? (
    <File size={22} />
  ) : (
    <img
      loading="lazy"
      src={'http://thumb.localhost/' + encodeURIComponent(path)}
      onError={() => set(true)}
    />
  )
}
export function TreemapView({
  root,
  t,
  palette,
  act,
  demo,
  revision,
}: {
  root: string
  t: Lang
  palette: string[]
  act: Act
  demo: boolean
  revision: number
}) {
  const [trail, go] = useState([root]),
    [nodes, set] = useState<Node[]>([]),
    [hover, hit] = useState<Node>(),
    [file, show] = useState<Node>(),
    [menu, pop] = useState<{ x: number; y: number; n: Node }>()
  const ref = useRef<HTMLCanvasElement>(null),
    [size, resize] = useState({ w: 0, h: 0, d: 1 })
  const [loaded, ready] = useState(''),
    [error, setError] = useState('')
  const [retry, reload] = useState(0)
  const path = trail.at(-1)!
  const key = JSON.stringify([trail, revision, retry])
  const enabled = key === loaded
  useEffect(() => {
    let active = true
    pop(undefined)
    setError('')
    ready('')
    invoke<Node[]>('get_treemap_children', { path })
      .then((v) => {
        if (active) {
          set(v)
          ready(key)
        }
      })
      .catch((e) => {
        if (active) setError(String(e))
      })
    show(undefined)
    hit(undefined)
    return () => {
      active = false
    }
  }, [key])
  useEffect(() => {
    const esc = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        show(undefined)
        pop(undefined)
      }
    }
    window.addEventListener('keydown', esc)
    return () => window.removeEventListener('keydown', esc)
  }, [])

  useEffect(() => {
    const c = ref.current!
    const obs = new ResizeObserver(() => {
      const w = c.clientWidth,
        h = c.clientHeight,
        d = devicePixelRatio
      resize((old) => (old.w === w && old.h === h && old.d === d ? old : { w, h, d }))
    })
    obs.observe(c)
    return () => obs.disconnect()
  }, [])
  const boxes = useMemo(() => {
    const result: (Box & { node: Node; parent?: Node })[] = []
    function layer(data: Node[], b: Box, parent?: Node) {
      for (const box of squarify(data, b.w, b.h, b.x, b.y)) {
        const { x, y, w, h, node: n } = box
        if (w < 1 || h < 1) continue
        result.push({ ...box, parent })
        if (!parent && w > 85 && h > 58 && n.children.length)
          layer(n.children, { x: x + 4, y: y + 23, w: w - 8, h: h - 27 }, n)
      }
    }
    layer(nodes, { x: 0, y: 0, ...size })
    return result
  }, [nodes, size])
  useEffect(() => {
    const c = ref.current!,
      ctx = c.getContext('2d')!
    const w = Math.round(size.w * size.d),
      h = Math.round(size.h * size.d)
    if (c.width !== w) c.width = w
    if (c.height !== h) c.height = h
    ctx.setTransform(size.d, 0, 0, size.d, 0, 0)
    ctx.clearRect(0, 0, size.w, size.h)
    for (const { x, y, w, h, node: n, parent } of boxes) {
      const inherit = parent && palette[kinds.indexOf(parent.kind)]
      const color = palette[kinds.indexOf(n.kind)] || inherit || palette[9]
      ctx.save()
      ctx.beginPath()
      ctx.roundRect(x + 1, y + 1, Math.max(0, w - 2), Math.max(0, h - 2), Math.min(7, w / 3, h / 3))
      ctx.clip()
      ctx.fillStyle = color
      ctx.globalAlpha = parent ? 0.68 : 0.86
      ctx.fillRect(x, y, w, h)
      ctx.globalAlpha = 1
      ctx.fillStyle = '#0002'
      ctx.fillRect(x, y, w, h)
      ctx.fillStyle = 'white'
      ctx.font = '600 12px Segoe UI, sans-serif'
      if (w > 40 && h > 20) {
        ctx.fillText(n.name, x + 7, y + 16)
        if (h > 42 && !n.children.length) ctx.fillText(fmt(n.bytes), x + 7, y + 34)
      }

      ctx.restore()
    }
  }, [boxes, palette, size])
  const highlight = hover && boxes.find((b) => b.node === hover)
  function find(e: React.MouseEvent) {
    if (!enabled) return
    const { offsetX: x, offsetY: y } = e.nativeEvent
    for (let i = boxes.length - 1; i >= 0; i--) {
      const b = boxes[i]
      if (x >= b.x && x < b.x + b.w && y >= b.y && y < b.y + b.h) return b.node
    }
  }
  function open(n?: Node) {
    pop(undefined)
    if (!n || n.aggregate) return
    if (n.dir) go([...trail, n.path])
    else show(n)
  }
  return (
    <div className="map" onClick={() => pop(undefined)}>
      <div className="flex gap-1 overflow-auto">
        {trail.map((p, i) => (
          <button key={p} onClick={() => go(trail.slice(0, i + 1))}>
            {p === '__all__' ? t('全部', 'All') : i ? '› ' + (p.split('\\').at(-1) || p) : p}
          </button>
        ))}
      </div>
      <div className="mapArea">
        {error && <button onClick={() => reload(retry + 1)}>{error} / Retry</button>}
        <canvas
          style={{ visibility: enabled ? 'visible' : 'hidden' }}
          ref={ref}
          onMouseLeave={() => hit(undefined)}
          onMouseMove={(e) => {
            const next = find(e)
            if (next?.path !== hover?.path || next?.aggregate !== hover?.aggregate) hit(next)
          }}
          onClick={(e) => open(find(e))}
          onContextMenu={(e) => {
            e.preventDefault()
            const n = find(e)
            if (n && !n.aggregate)
              pop({
                x: Math.min(innerWidth - 225, e.clientX),
                y: Math.min(innerHeight - 120, e.clientY),
                n,
              })
          }}
        />
        {highlight && (
          <div
            className="mapHover"
            style={{
              left: highlight.x + 1,
              top: highlight.y + 1,
              width: highlight.w - 2,
              height: highlight.h - 2,
            }}
          />
        )}
      </div>
      <small>
        {hover
          ? hover.path + ' · ' + fmt(hover.bytes)
          : t('单击目录下钻，右键定位', 'Click to explore · Right click to reveal')}
      </small>
      {menu && (
        <div className="glass menu" style={{ left: menu.x, top: menu.y }}>
          <button onClick={() => open(menu.n)}>{t('打开', 'Open')}</button>
          <button disabled={demo} onClick={() => act('reveal_in_explorer', { path: menu.n.path })}>
            {t('在资源管理器中显示', 'Reveal in Explorer')}
          </button>
        </div>
      )}
      {file && (
        <div className="glass float flex items-center gap-3">
          <Thumb key={file.path} path={file.path} demo={demo} />
          <div className="grow min-w-0 truncate">
            {file.name} · {fmt(file.bytes)}
            <small>{file.path}</small>
          </div>
          <button disabled={demo} onClick={() => act('reveal_in_explorer', { path: file.path })}>
            <FolderOpen />
          </button>
          <button
            className="primary"
            onClick={() => act('add_file', { path: file.path }).then(() => show(undefined))}
          >
            <Plus />
            {t('加入清理', 'Add to cleanup')}
          </button>
          <button onClick={() => show(undefined)}>
            <X />
          </button>
        </div>
      )}
    </div>
  )
}
