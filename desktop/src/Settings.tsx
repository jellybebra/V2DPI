import { useRef, useState } from "react"
import { Check, X } from "lucide-react"
import type { ScreenProps } from "./types"
import { Field, FieldError, FieldGroup, FieldLabel } from "./components/ui/field"
import { Input } from "./components/ui/input"
import { Switch } from "./components/ui/switch"
import { CatalogSection, Tool } from "./Controls"

function validatePort(value: string) {
  const port = Number(value)
  if (!/^\d+$/.test(value) || port < 1024 || port > 65535)
    return "Введите целое число от 1024 до 65535."
  if (port >= 41000 && port <= 42023)
    return "Порты 41000–42023 зарезервированы V2DPI."
  return null
}

export function Settings({ state: s, act, locked }: ScreenProps) {
  const [draft, setDraft] = useState<string | null>(null)
  const portInput = useRef<HTMLInputElement>(null)
  const portDisabled = locked || s.port == null
  const editing = draft !== null && draft !== String(s.port)
  const portError = editing ? validatePort(draft) : null
  function cancelPort() {
    setDraft(null)
    portInput.current?.focus()
  }
  return (
    <>
      <header className="page-heading">
        <h1>Настройки</h1>
      </header>
      <CatalogSection title="Приложение">
        <FieldGroup className="settings-fields">
          {s.theme && (
            <Field orientation="horizontal">
              <span id="theme-label" className="flex-1 text-sm font-medium">
                Тема
              </span>
              <div className="theme-picker" role="radiogroup" aria-labelledby="theme-label">
                {(
                  [
                    ["light", "Светлая"],
                    ["dark", "Тёмная"],
                    ["system", "Системная"],
                  ] as const
                ).map(([theme, title]) => (
                  <label key={theme}>
                    <input
                      type="radio"
                      name="theme"
                      checked={s.theme === theme}
                      disabled={locked}
                      onChange={() => act({ type: "setTheme", theme })}
                    />
                    <span>{title}</span>
                  </label>
                ))}
              </div>
            </Field>
          )}
          {s.hideOnStartup != null && (
            <Field orientation="horizontal">
              <FieldLabel htmlFor="hide-on-startup">Скрывать окно при запуске</FieldLabel>
              <Switch
                id="hide-on-startup"
                checked={s.hideOnStartup}
                disabled={locked}
                onCheckedChange={(enabled) => act({ type: "setHideOnStartup", enabled })}
              />
            </Field>
          )}
          {s.showInDock != null && (
            <Field orientation="horizontal">
              <FieldLabel htmlFor="dock-icon">Показывать V2DPI в Dock</FieldLabel>
              <Switch
                id="dock-icon"
                checked={s.showInDock}
                disabled={locked}
                onCheckedChange={(enabled) => act({ type: "setShowInDock", enabled })}
              />
            </Field>
          )}
          <Field orientation="horizontal">
            <FieldLabel htmlFor="autostart">Автозапуск</FieldLabel>
            <Switch
              id="autostart"
              disabled={locked || s.autostart == null}
              checked={!!s.autostart}
              onCheckedChange={(enabled) => act({ type: "setAutostart", enabled })}
            />
          </Field>
          <form
            noValidate
            onKeyDown={(e) => {
              if (e.key === "Escape" && !portDisabled) cancelPort()
            }}
            onSubmit={async (e) => {
              e.preventDefault()
              if (!editing || portDisabled || portError) return
              if (await act({ type: "setPort", port: Number(draft) })) setDraft(null)
            }}
          >
            <Field orientation="horizontal">
              <FieldLabel htmlFor="port">Локальный порт</FieldLabel>
              <div className="flex items-center gap-1">
                <Input
                  id="port"
                  ref={portInput}
                  className="order-last w-24"
                  type="number"
                  min={1024}
                  max={65535}
                  value={draft ?? s.port ?? ""}
                  required
                  disabled={portDisabled}
                  aria-invalid={!!portError}
                  aria-describedby={portError ? "port-error" : undefined}
                  onChange={(e) => setDraft(e.target.value)}
                />
                {editing && (
                  <>
                    <Tool type="submit" label="Сохранить порт" disabled={portDisabled || !!portError}>
                      <Check />
                    </Tool>
                    <Tool label="Отменить изменение порта" disabled={portDisabled} onClick={cancelPort}>
                      <X />
                    </Tool>
                  </>
                )}
              </div>
            </Field>
          </form>
        </FieldGroup>
        {portError && (
          <FieldError id="port-error" className="px-4 pb-3 text-xs text-red-700 dark:text-red-400">
            {portError}
          </FieldError>
        )}
      </CatalogSection>
      {s.update?.version && <footer className="settings-version">Версия {s.update.version}</footer>}
    </>
  )
}
