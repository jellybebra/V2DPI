import { Plus, Power } from "lucide-react"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "./components/ui/select"
import { ProtonPicker } from "./ProtonPicker"
import { ServerPriority } from "./ServerPriority"
import type { Routes, ScreenProps } from "./types"

import { Button } from "./components/ui/button"
import { YouTubeCaches } from "./YouTubeCaches"
import { Spinner } from "./components/ui/spinner"
import { Field, FieldGroup, FieldLabel, FieldTitle } from "./components/ui/field"
import { useId, useMemo, type ReactNode } from "react"
import { getPreviewProfileDocument, usesVless } from "./preview"

interface PickerProps {
  title: string
  placeholder: string
  selected: string
  disabled: boolean
  choices: { id: string; name: string }[]
  choose: (value: string) => void
  activeServer?: string
  children?: ReactNode
}
function Picker({ title, placeholder, selected, disabled, choices, choose, activeServer, children }: PickerProps) {
  const id = useId()
  return (
    <Field>
      <div className="flex items-center justify-between gap-2">
        <FieldLabel htmlFor={id}>{title}</FieldLabel>
        {children}
      </div>
      <Select disabled={disabled} value={selected} onValueChange={choose}>
        <SelectTrigger id={id} className="w-full" title={activeServer} data-has-options={choices.length > 0 || undefined}>
          {activeServer && (
            <span role="status" aria-label="Активный сервер" className="min-w-0 flex-1 truncate text-left">
              <span>{activeServer}</span>
            </span>
          )}
          <SelectValue placeholder={placeholder}>
            {activeServer ? (
              <span className="text-xs text-muted-foreground">Авто<span className="auto-suffix">переключение</span></span>
            ) : undefined}
          </SelectValue>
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
  const activeServer = s.auto && s.enabled ? s.servers.find(server => server.id === s.selectedServer) : undefined
  const routes = selected?.recommended ? s.routes : undefined
  const serverTitle = routes?.wireguardVia || (needsVless && !s.auto && !s.selectedServer) ? "Сервер VLESS" : "Сервер"
  const servers = s.servers.length >= 2 ? [{ id: "#auto", name: "Автопереключение" }, ...s.servers] : s.servers
  return (
    <aside aria-label="Подключение" className="connection-panel" data-reordering={reordering && !s.busy || undefined}>
      <div className="power-area">
        {!s.recovering && !waitingForServer && !s.busy && (
          <p role="status" className="mb-4 flex items-center gap-2 self-end text-sm font-medium">
            <span aria-hidden="true" className={`size-2 rounded-full ${s.enabled ? "bg-emerald-600 dark:bg-emerald-400" : "bg-muted-foreground"}`} />
            {s.enabled ? "V2DPI включён" : "V2DPI выключен"}
          </p>
        )}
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
            : <YouTubeCaches preview={preview} state={s} act={act} locked={locked} error={error} clearError={clearError} />}
        </div>
      </div>
      <FieldGroup className={routes?.wireguardVia ? "with-proton" : undefined}>
        {s.servers.length ? (
          <Picker
            title={serverTitle}
            placeholder="Выбрать сервер"
            selected={s.auto ? "#auto" : (s.selectedServer ?? "")}
            activeServer={activeServer?.name}
            disabled={locked}
            choices={servers}
            choose={(id) =>
              act(id === "#auto" ? { type: "setAuto", enabled: true } : { type: "selectServer", id })
            }
          >
            {s.auto && s.servers.length >= 2 && (
              <ServerPriority state={s} locked={locked} act={act} error={error} clearError={clearError} />
            )}
          </Picker>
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
