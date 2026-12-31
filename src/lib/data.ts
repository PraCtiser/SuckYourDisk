import { Hammer, Film, Package, Cpu, Scale, AppWindow, Layers, Shield, Info } from 'lucide-react'
export const kinds = [
  'project',
  'media',
  'devCache',
  'model',
  'largeFile',
  'app',
  'appData',
  'browser',
  'system',
]
export const icons = [Hammer, Film, Package, Cpu, Scale, AppWindow, Layers, Shield, Info]
export const colors = [
  '#007AFF',
  '#FF2D55',
  '#FF9500',
  '#AF52DE',
  '#A2845E',
  '#5856D6',
  '#30B0C7',
  '#32ADE6',
  '#8E8E93',
  '#34C759',
]
export const night = [
  '#0A84FF',
  '#FF375F',
  '#FF9F0A',
  '#BF5AF2',
  '#AC8E68',
  '#5E5CE6',
  '#40C8E0',
  '#64D2FF',
  '#98989D',
  '#30D158',
]
export type Item = {
  id: string
  label: string
  reason: string
  restore: string
  path: string
  bytes: number
  records: number
  estimate: number
  estimateIsLowerBound: boolean
  tier: string
  warnings: string[]
  covers: string[]
  action: Record<string, unknown> | null
  app: string
}
export type Thing = {
  id: string
  kind: string
  title: string
  bytes: number
  reclaimable: number
  path: string
  detail: string
  items: Item[]
  activitySource: string
  lastActive: number
}
export type Volume = {
  mountPoint: string
  name: string
  total: number
  free: number
  used: number
  id: string
  fsType: string
  isSystem: boolean
}
export type Report = {
  engine: string
  root: string
  volume: Volume
  things: Thing[]
  deniedDirs: number
  logicalBytes: number
  scannedFiles: number
  userFiles: number
}
export type Run = {
  state: string
  rows: { item: Item; state: string; error: string; freed: number }[]
  freed: number
}
export type Model = {
  scope: string
  hasReport: boolean
  volumes: { volume: Volume; files: number; live: boolean; engine: string }[]
  privacyScanned: boolean
  demo: boolean
  live: string
  revision: number
  phase: string | Partial<Record<'scanning' | 'recognizing' | 'saving', { files: number; bytes: number }>>
  report: Report | null
  selected: string[]
  plan: { items: Item[]; estimate: number }
  run: Run | null
}
export type Lang = (zh: string, en: string) => string
export function fmt(b: number) {
  const i = Math.min(4, Math.floor(Math.log(Math.max(1, Math.abs(b))) / Math.log(1024)))
  return (b / 1024 ** i).toFixed(i ? 1 : 0) + ' ' + ['B', 'KiB', 'MiB', 'GiB', 'TiB'][i]
}
export type Act = (cmd: string, args?: Record<string, unknown>) => Promise<void>
