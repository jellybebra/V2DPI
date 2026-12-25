import { invoke } from "@tauri-apps/api/core"
import { ChevronRight, CircleCheck, Clock3, History, RotateCcw, SkipForward, TimerReset } from "lucide-react"
import { useEffect, useState } from "react"
import { Button } from "./components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from "./components/ui/dialog"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "./components/ui/tabs"
import type { Profile, ScreenProps, YouTubeEvent } from "./types"
import { YouTubeStats, useCacheArchive } from "./CacheStatistics"
import { youtubeRules } from "./youtubeRules"
import { getPreviewProfileDocument } from "./preview"

function YouTubeIcon() {
  return (
    <svg aria-hidden="true" viewBox="0 0 24 24" className="size-5">
      <rect x="1" y="4.25" width="22" height="15.5" rx="4.5" fill="#ff0033" />
      <path d="M10 8.5v7l6-3.5Z" fill="white" />
    </svg>
  )
}

const formatTime = new Intl.DateTimeFormat("ru-RU", { hour: "2-digit", minute: "2-digit", second: "2-digit" })
const skips = (n: number) => n === 1 ? "1 пропуск" : `${n} пропуска`

function EventRow({ event: e }: { event: YouTubeEvent }) {
  const labels = {
    retry: [TimerReset, "Повторная попытка", "Нет ответа 1,2 с. Соединение закрыто для повтора."],
    exclude: [Clock3, "Временное исключение", "Два зависания за две минуты. До трёх пропусков за минуту."],
    expire: [Clock3, e.remaining ? "Исключение снято" : "Счётчик обнулён", e.remaining ? "Прошла минута. Сервер снова участвует в подключениях." : "За две минуты сбой не повторился."],
    statsReset: [RotateCcw, "Статистика сброшена", "Замеры текущего подключения удалены вручную. Исключения сохранены."],
    forget: [History, "Удалены старые замеры", "Достигнут лимит в 32 сервера."],
    skip: [SkipForward, "Запрос пропущен", e.remaining ? "Ещё " + skips(e.remaining) : "Лимит исчерпан. Исключение снято."],
    restore: [RotateCcw, "Возвращён вручную", "Исключение снято пользователем."],
    reset: [RotateCcw, "Счётчик сброшен", "Первый сбой снят вручную."],
    evict: [History, "Запись удалена", "Освобождено место для нового сервера."],
    traffic: [CircleCheck, "Данные поступают", "Получено не менее 16 КиБ."],
  } as const satisfies Record<YouTubeEvent["kind"], readonly [typeof Clock3, string, string]>
  const [Icon, title, reason] = labels[e.kind] ?? [History, "Событие кэша", ""]
  return <li className="flex items-start gap-3 py-3">
    <Icon className={`mt-0.5 size-4 shrink-0 ${e.kind === "exclude" ? "text-amber-600 dark:text-amber-400" : e.kind === "traffic" ? "text-emerald-600 dark:text-emerald-400" : "text-muted-foreground"}`} />
    <div className="min-w-0 flex-1">
      <div className="flex items-baseline justify-between gap-2">
        <span className="font-medium">{title}</span>
        <time className="text-xs tabular-nums text-muted-foreground">{formatTime.format(e.at)}</time>
      </div>
      {e.host && <p className="select-text break-all text-xs leading-5">{e.host}</p>}
      <p className="text-xs leading-5 text-muted-foreground">{reason}</p>
    </div>
  </li>
}

function ProfileRules({ profile, preview }: Pick<ScreenProps, "preview"> & { profile: Profile }) {
  const [info, setInfo] = useState<ReturnType<typeof youtubeRules>>()
  const [failed, setFailed] = useState(false)
  useEffect(() => {
    let current = true
    async function read() {
      const json = preview ? profile.document ?? getPreviewProfileDocument(profile.name)
        : await invoke<string>("profile_document", { id: profile.id })
      if (current) setInfo(youtubeRules(json))
    }
    read().catch(() => { if (current) setFailed(true) })
    return () => { current = false }
  }, [profile.id, profile.name, profile.document, preview])
  if (failed) return <p role="alert">Не удалось загрузить правила профиля</p>
  if (!info) return <p role="status">Загрузка…</p>
  const { groups, retry } = info
  return <div className="divide-y">
    <div className="pb-3 text-xs leading-5 text-muted-foreground">
      <p className="break-words">{profile.name} · TCP/443</p>
      <p>Автоповтор YouTube {retry ? "включён" : "выключен"}</p>
    </div>
    {groups.some(([, items]) => items.length) ? groups.map(([title, items]) => items.length > 0 &&
      <details key={title} className="py-3">
        <summary className="cursor-pointer break-words font-medium">{title} <span className="ml-1 text-muted-foreground">{items.length}</span></summary>
        <ul className="mt-2 select-text space-y-1 break-all text-xs leading-5 text-muted-foreground">
          {items.map((item, i) => <li key={i}>{item}</li>)}
        </ul>
      </details>) : <p className="py-4 text-muted-foreground">В профиле нет отдельных правил для кэшей.</p>}
  </div>
}

export function YouTubeCaches({ state, preview, act, locked, error, clearError }: ScreenProps & {
  error: string
  clearError: () => void
}) {
  const active = Object.entries(state.youtubeExclusions ?? {})
  const profile = state.profiles.find(p => p.id === state.selectedProfile)
  const status = state.youtubeStatus
  const events = status?.events ?? []
  const pending = Object.entries(status?.recorded ?? {}).filter(([host]) => !state.youtubeExclusions?.[host])
  const archive = useCacheArchive(status)
  const showLive = state.enabled && (active.length || status || !profile?.recommended || state.routes?.youtube === "zapret")
  if (!profile || (!archive.saved && !showLive)) return null
  return <Dialog onOpenChange={clearError}>
    <DialogTrigger asChild>
      <Button variant="ghost" size="sm" className="gap-1.5 rounded-full text-muted-foreground" aria-label={`Кэши YouTube, исключено ${active.length}`}>
        <YouTubeIcon /> Кэши YouTube
        {active.length > 0 && <span className="min-w-5 rounded-full bg-muted px-1 text-xs leading-5 tabular-nums text-foreground">{active.length}</span>}
        <ChevronRight className="size-3.5" />
      </Button>
    </DialogTrigger>
    <DialogContent className="gap-4 sm:max-w-[35rem]">
      <DialogHeader>
        <DialogTitle className="flex items-center gap-2"><YouTubeIcon />Кэши YouTube</DialogTitle>
        <DialogDescription>Видео по TCP · {preview ? "Пример данных" : status ? "Текущее подключение" : "Профиль"}</DialogDescription>
      </DialogHeader>
      <Tabs defaultValue={active.length || pending.length ? "active" : status ? "history" : archive.saved ? "stats" : "rules"} className="min-w-0 text-sm">
        <TabsList className="w-full dark:[&_[data-state=active]]:bg-background">
          <TabsTrigger value="active">Исключения{active.length ? ` · ${active.length}` : ""}</TabsTrigger>
          <TabsTrigger value="history">История</TabsTrigger>
          <TabsTrigger value="stats">Статистика</TabsTrigger>
          <TabsTrigger value="rules">Правила</TabsTrigger>
        </TabsList>
        <TabsContent value="active" className="max-h-[50vh] overflow-y-auto">
          {active.length ? <>
            <p className="py-2 text-xs leading-5 text-muted-foreground">V2DPI вернёт сервер через минуту или после трёх пропусков.</p>
            <ul className="divide-y">
              {active.map(([host, remaining]) =>
                <li key={host} className="flex items-center justify-between gap-3 py-3">
                  <div className="min-w-0">
                    <div className="select-text break-all font-medium">{host}</div>
                    <div className="mt-1 text-xs tabular-nums text-muted-foreground">
                      Ещё {skips(remaining)}{status?.recorded[host] ? " · до " + formatTime.format(status.recorded[host] + 60_000) : ""}
                    </div>
                  </div>
                  <Button variant="outline" size="sm" disabled={locked} aria-label={`Вернуть ${host}`}
                    onClick={() => act({ type: "restoreYoutube", host })}>Вернуть</Button>
                </li>)}
            </ul>
          </> : !pending.length && <p className="py-8 text-center text-muted-foreground">Временных исключений нет</p>}
          {pending.length > 0 && <>
            <h3 className="pt-3 font-medium">Один сбой · без исключения</h3>
            <p className="mt-1 text-xs text-muted-foreground">Два сбоя за две минуты с интервалом от 8 секунд приведут к исключению.</p>
            <ul className="divide-y">
              {pending.map(([host, at]) => <li key={host} className="flex items-center justify-between gap-3 py-3">
                <div className="min-w-0">
                  <div className="select-text break-all font-medium">{host}</div>
                  <div className="mt-1 text-xs tabular-nums text-muted-foreground">Сбой в {formatTime.format(at)} · действует до {formatTime.format(at + 120_000)}</div>
                </div>
                <Button variant="outline" size="sm" disabled={locked} aria-label={`Сбросить счётчик ${host}`}
                  onClick={() => act({ type: "restoreYoutube", host })}>Сбросить</Button>
              </li>)}
            </ul>
          </>}
        </TabsContent>
        <TabsContent value="history" className="min-w-0">
          {events.length ? <ul className="max-h-[44vh] divide-y overflow-y-auto pr-1">{events.map((event, i) =>
            <EventRow key={`${event.at}-${i}`} event={event} />)}</ul> :
            <p className="py-8 text-center text-muted-foreground">{status ? "Событий пока нет" : "Журнал этого подключения недоступен"}</p>}
          {status && <div className="flex items-center justify-between gap-2 border-t pt-3">
            <span className="text-xs text-muted-foreground">До отключения хранятся последние 64 события.</span>
            <Button size="sm" variant="outline" disabled={!events.length || locked} onClick={() => act({ type: "clearYoutubeHistory" })}>Очистить историю</Button>
          </div>}
        </TabsContent>
        <TabsContent value="stats" className="max-h-[58vh] overflow-y-auto">
          <YouTubeStats archive={archive} status={status} act={act} locked={locked} />
        </TabsContent>
        <TabsContent value="rules" className="max-h-[56vh] overflow-y-auto pt-2">
          <ProfileRules key={profile.id} profile={profile} preview={preview} />
        </TabsContent>
      </Tabs>
      {error && <p role="alert" className="error">{error}</p>}
    </DialogContent>
  </Dialog>
}
