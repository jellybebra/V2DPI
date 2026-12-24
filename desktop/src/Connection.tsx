import { ChevronRight, Plus, Power } from "lucide-react"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "./components/ui/select"
import { ProtonPicker } from "./ProtonPicker"
import type { Routes, ScreenProps } from "./types"

import { Button } from "./components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from "./components/ui/dialog"
import { Spinner } from "./components/ui/spinner"
import { Field, FieldGroup, FieldLabel, FieldTitle } from "./components/ui/field"
import { useId, useMemo } from "react"
import { getPreviewProfileDocument, usesVless } from "./preview"

interface PickerProps {
  title: string
  placeholder: string
  selected: string
  disabled: boolean
  choices: { id: string; name: string }[]
  choose: (value: string) => void
}
function Picker({ title, placeholder, selected, disabled, choices, choose }: PickerProps) {
  const id = useId()
  return (
    <Field>
      <FieldLabel htmlFor={id}>{title}</FieldLabel>
      <Select disabled={disabled} value={selected} onValueChange={choose}>
        <SelectTrigger id={id} className="w-full" data-has-options={choices.length > 0 || undefined}>
          <SelectValue placeholder={placeholder} />
        </SelectTrigger>
        <SelectContent position="popper" align="start">
          {choices.map((x) => (
            <SelectItem key={x.id} value={x.id}>
              {x.name}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </Field>
  )
}
function YouTubeIcon() {
  return (
    <svg aria-hidden="true" viewBox="0 0 24 24" className="size-5">
      <rect x="1" y="4.25" width="22" height="15.5" rx="4.5" fill="#ff0033" />
      <path d="M10 8.5v7l6-3.5Z" fill="white" />
    </svg>
  )
}

function YouTubeExclusions({ state, act, locked, error, clearError }: Omit<ScreenProps, "preview"> & {
  error: string
  clearError: () => void
}) {
  const entries = Object.entries(state.youtubeExclusions ?? {})
  if (!entries.length) return null
  return (
    <Dialog onOpenChange={clearError}>
      <DialogTrigger asChild>
        <Button variant="ghost" size="sm" className="gap-1.5 rounded-full text-muted-foreground"
          aria-label={`Временные исключения YouTube, ${entries.length}`}>
          <YouTubeIcon />
          Исключения
          <span className="min-w-5 rounded-full bg-muted px-1 text-xs leading-5 tabular-nums text-foreground">{entries.length}</span>
          <ChevronRight className="size-3.5" />
        </Button>
      </DialogTrigger>
      <DialogContent className="gap-3 sm:max-w-[33rem]">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2"><YouTubeIcon />Временные исключения YouTube</DialogTitle>
          <DialogDescription>Эти серверы дважды не ответили при запуске видео. После трёх пропусков каждый вернётся в работу автоматически.</DialogDescription>
        </DialogHeader>
        <ul className="max-h-[55vh] divide-y overflow-y-auto">
          {entries.map(([host, remaining]) => (
            <li key={host} className="flex items-center justify-between gap-3 py-3 last:pb-1">
              <div className="min-w-0">
                <div className="select-text break-all text-sm font-medium">{host}</div>
                <div className="mt-1 text-xs text-muted-foreground">
                  Ещё {remaining} {remaining === 1 ? "пропуск" : "пропуска"}
                </div>
              </div>
              <Button variant="outline" size="sm" disabled={locked} aria-label={`Вернуть ${host}`}
                onClick={() => act({ type: "restoreYoutube", host })}>Вернуть</Button>
            </li>
          ))}
        </ul>
        {error && <p role="alert" className="error">{error}</p>}
      </DialogContent>
    </Dialog>
  )
}

export function Connection({ state: s, locked, act, reordering, preview, pending, addServer, protonRequest, closeProton, error, clearError }: ScreenProps & {
  protonRequest?: Routes
  closeProton: () => void
  error: string
  clearError: () => void
  reordering: boolean
  pending: boolean
  addServer: () => void
}) {
  const label = s.recovering ? "Отменить" : s.busy ? "Подождите…" : s.enabled ? "Отключить" : "Подключить"
  const selected = s.profiles.find(p => p.id === s.selectedProfile)
  const needsVless = useMemo(() => {
    if (!preview) return !!s.needsVless
    return !!selected && usesVless(selected.document ?? getPreviewProfileDocument(selected.name))
  }, [selected, preview, s.needsVless])
  const waitingForServer = needsVless && s.enabled && s.auto && !s.selectedServer
  const routes = selected?.recommended ? s.routes : undefined
  const serverTitle = routes?.wireguardVia || (needsVless && !s.auto && !s.selectedServer) ? "Сервер VLESS" : "Сервер"
  const servers = s.servers.length >= 2 ? [{ id: "#auto", name: "Автопереключение" }, ...s.servers] : s.servers
  return (
    <aside aria-label="Подключение" className="connection-panel" data-reordering={reordering && !s.busy || undefined}>
      <div className="power-area">
        <Button
          variant={s.enabled && !waitingForServer ? "default" : "outline"}
          className="power-button size-36 flex-col gap-3 rounded-full ring-[6px] ring-muted focus-visible:ring-ring/50"
          aria-pressed={s.enabled}
          disabled={s.recovering ? pending : locked}
          onClick={() => act({ type: "toggle" })}
        >
          {s.busy || waitingForServer ? <Spinner className="size-9" /> : <Power className="size-9" strokeWidth={1.75} />}
          {label}
        </Button>
        <div className="power-status">
          {s.recovering || waitingForServer
            ? <p role="status">{s.recovering ? "Восстановление сети…" : "Ожидание сервера"}</p>
            : s.enabled && <YouTubeExclusions state={s} act={act} locked={locked} error={error} clearError={clearError} />}
        </div>
      </div>
      <FieldGroup className={routes?.wireguardVia ? "with-proton" : undefined}>
        {s.servers.length ? (
          <Picker
            title={serverTitle}
            placeholder="Выбрать сервер"
            selected={s.auto ? "#auto" : (s.selectedServer ?? "")}
            disabled={locked}
            choices={servers}
            choose={(id) =>
              act(id === "#auto" ? { type: "setAuto", enabled: true } : { type: "selectServer", id })
            }
          />
        ) : (
          <Field>
            <FieldTitle>{serverTitle}</FieldTitle>
            <Button variant="outline" className="justify-start border-dashed" disabled={locked} onClick={addServer}>
              <Plus aria-hidden="true" />
              Добавить сервер
            </Button>
          </Field>
        )}
        {routes && (
          <ProtonPicker routes={routes} saved={s.proton} act={act} disabled={locked}
            request={protonRequest} closeRequest={closeProton} error={error} clearError={clearError} />
        )}
        <Picker
          title="Профиль"
          placeholder="Выбрать профиль"
          selected={s.selectedProfile ?? ""}
          disabled={locked || !s.profiles.length}
          choices={s.profiles}
          choose={(id) => act({ type: "selectProfile", id })}
        />
      </FieldGroup>
    </aside>
  )
}
