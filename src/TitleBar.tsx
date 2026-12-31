import { useEffect, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import type { Lang } from './lib/data'

const main = isTauri() ? getCurrentWindow() : null

export function TitleBar({ t }: { t: Lang }) {
  const [maximized, setMaximized] = useState(false)
  useEffect(() => {
    if (!main) return
    const sync = () => main.isMaximized().then(setMaximized)
    void sync()
    window.addEventListener('resize', sync)
    return () => window.removeEventListener('resize', sync)
  }, [])

  const minimize = t('最小化', 'Minimize')
  const toggle = maximized ? t('还原', 'Restore') : t('最大化', 'Maximize')
  const close = t('关闭', 'Close')
  return (
    <div className="titleBar" data-tauri-drag-region>
      <div className="brand"><span />SuckYourDisk</div>
      {main && (
        <>
          <button title={minimize} aria-label={minimize} onClick={() => main.minimize()}>&#xE921;</button>
          <button title={toggle} aria-label={toggle} onClick={() => main.toggleMaximize()}>
            {maximized ? '\uE923' : '\uE922'}
          </button>
          <button className="closeWindow" title={close} aria-label={close} onClick={() => main.close()}>&#xE8BB;</button>
        </>
      )}
    </div>
  )
}
