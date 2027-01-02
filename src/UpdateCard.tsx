import { invoke } from '@tauri-apps/api/core'
import { useState } from 'react'
import { Lang } from './lib/data'
type Release = { newer: boolean; latest: string; current: string; notes: string }
export function useRelease() {
  const [info, set] = useState<Release | null>(),
    [loading, busy] = useState(false)
  async function check() {
    busy(true)
    try {
      set(await invoke<Release | null>('check_updates', { automatic: false }))
    } catch {
      set(null)
    } finally {
      busy(false)
    }
  }
  return { info, loading, check }
}
export function UpdateCard({
  t,
  release: { info, loading, check },
  demo,
}: {
  t: Lang
  release: ReturnType<typeof useRelease>
  demo: boolean
}) {
  const status = demo
    ? t('演示模式下不可用', 'Unavailable in demo mode')
    : loading
      ? t('正在检查…', 'Checking…')
      : info === undefined
        ? t('仅手动检查', 'Manual checks only')
        : info === null
          ? t('暂时无法检查更新', 'Check unavailable')
          : info.newer
            ? t('发现新版本', 'New version') + ' ' + info.latest
            : t('已是最新版本', 'Up to date')
  return (
    <div className="prefsGroup">
      <div className="versionRow">
        <span>
          SuckYourDisk　v{info?.current || '0.1.4'}
          <small role="status">{status}</small>
        </span>
        <button disabled={demo || loading} onClick={check}>
          {t('检查更新', 'Check for updates')}
        </button>
      </div>
      {!demo && !loading && info?.newer && (
        <>
          <p className="notes" tabIndex={0}>
            {info.notes}
          </p>
          <button onClick={() => invoke('open_release')}>
            {t('下载并手动安装', 'Download and install manually')}
          </button>
        </>
      )}
    </div>
  )
}
