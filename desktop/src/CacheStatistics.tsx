import { useEffect, useState } from "react"
import { Button } from "./components/ui/button"
import { Switch } from "./components/ui/switch"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "./components/ui/select"
import { updateSessions, networkTotals, type SavedSession } from "./cacheArchive"
import type { ScreenProps, Snapshot } from "./types"

const key = "youtube.tcp.sessions.v1"
function load() {
  const data = localStorage.getItem(key)
  if (data === null) return null
  const parsed = JSON.parse(data)
  if (!Array.isArray(parsed)) throw Error()
  return updateSessions(parsed, null, Date.now())
}

export function useCacheArchive(status: Snapshot["youtubeStatus"]) {
  const [failed, setFailed] = useState(false)
  const [saved, setSaved] = useState<SavedSession[] | null>(() => {
    try { return load() } catch { return null }
  })
  function persist(next: SavedSession[] | null) {
    try {
      if (next === null) localStorage.removeItem(key)
      else localStorage.setItem(key, JSON.stringify(next))
      setSaved(next)
      setFailed(false)
    } catch { setFailed(true) }
  }
  useEffect(() => {
    function refresh() {
      if (!saved) return
      const next = updateSessions(saved, status, Date.now())
      if (JSON.stringify(next) !== localStorage.getItem(key)) persist(next)
    }
    if (!saved) return
    const tick = () => { try { refresh() } catch { setFailed(true) } }
    tick()
    const timer = setInterval(tick, 60000)
    return () => clearInterval(timer)
  }, [status, saved])
  return {saved, failed, toggle: (enable: boolean) => persist(enable ? updateSessions([],status,Date.now()) : null)}
}

export function YouTubeStats({ archive, status, act, locked }: Pick<ScreenProps,"act"|"locked"> & {
  archive: ReturnType<typeof useCacheArchive>
  status: Snapshot["youtubeStatus"]
}) {
  const [choice, setChoice] = useState(() => status ? "live" : archive.saved?.[0]?.network ?? "live")
  const networks = Array.from(new Set(archive.saved?.map(s => s.network)))
  const selected = networks.includes(choice) ? choice : "live"
  const live = selected === "live"
  const rows = Object.entries(live ? status?.stats ?? {} : networkTotals(archive.saved ?? [], selected))
    .sort(([a],[b]) => a.localeCompare(b))
  const networkLabel = (id: string) => (id === status?.network ? "Текущая сеть" : "Сеть") + " · " + id.slice(0,6)
  return <div className="flex max-h-[58vh] flex-col gap-3 pb-1 pt-2">
    <div className="flex items-center justify-between gap-2">
      {networks.length ? <Select value={selected} onValueChange={setChoice}>
        <SelectTrigger size="sm" aria-label="Период статистики"><SelectValue /></SelectTrigger>
        <SelectContent>
          <SelectItem value="live">Текущее подключение</SelectItem>
          {networks.map(id => <SelectItem key={id} value={id}>{networkLabel(id)}</SelectItem>)}
        </SelectContent>
      </Select> : <span className="font-medium">Текущее подключение</span>}
      {live && rows.length > 0 && <Button disabled={locked} size="sm" variant="outline"
        onClick={() => act({type:"clearYoutubeStatistics"})}>Сбросить статистику</Button>}
    </div>
    {rows.length ? <>
      <p className="text-xs leading-5 text-muted-foreground">Время до первых 16 КиБ по TCP. Учитываются только серверы с автоповтором.</p>
      <ul className="min-h-20 divide-y overflow-y-auto pr-1">
        {rows.map(([host,m]) => {
          return <li className="py-2.5 first:pt-0" key={host}>
            <div className="flex items-baseline justify-between gap-2">
              <span className="select-text break-all font-medium">{host.replace(/\.googlevideo\.com$/, "")}</span>
              <span className="shrink-0 text-xs tabular-nums">{m.starts ? Math.round(m.millis / m.starts) + " мс в среднем" : "Нет замеров"}</span>
            </div>
            <p className="mt-1 flex flex-wrap gap-x-4 text-xs tabular-nums text-muted-foreground"><span>Передачи · {m.starts}</span><span>Повторы · {m.retries}</span><span>Исключения · {m.exclusions}</span><span>Пропуски · {m.skips}</span></p>
          </li>
        })}
      </ul>
    </> : <p className="py-5 text-center text-muted-foreground">{status?.stats ? "Замеров пока нет" : "Статистика подключения недоступна"}</p>}
    <div className="flex items-center justify-between gap-3 border-t pt-3">
      <div>
        <label className="font-medium" htmlFor="cache-archive">Сохранять по сетям</label>
        <p className="mt-1 text-xs leading-4 text-muted-foreground">Локально, до 32 подключений за 7 дней. Выключение удалит архив.</p>
      </div>
      <Switch id="cache-archive" checked={!!archive.saved} onCheckedChange={archive.toggle} />
    </div>
    {archive.saved && status && !status.network && <p className="text-xs text-muted-foreground">Сеть не определена. Это подключение не сохранится.</p>}
    {archive.failed && <p role="alert" className="error">Не удалось обновить локальный архив</p>}
  </div>
}
