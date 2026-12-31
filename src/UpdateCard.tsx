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
  return (
    <div className="update">
      SuckYourDisk · v{info?.current || '0.1.2'}
      {!demo && info?.newer && (
        <>
          <p>
            {t('新版本', 'Update')} {info.latest}
          </p>
          <p className="notes">{info.notes}</p>
          <button onClick={() => invoke('open_release')}>
            {t('下载并手动安装', 'Download and install manually')}
          </button>
        </>
      )}
      {!demo && info && !info.newer && <small>{t('已是最新版本', 'Up to date')}</small>}
      {!demo && info === null && <small>{t('暂时无法检查更新', 'Check unavailable')}</small>}
      <button disabled={demo || loading} onClick={check}>
        {loading ? '…' : t('检查更新', 'Check for updates')}
      </button>
    </div>
  )
}
