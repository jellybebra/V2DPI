import { useState } from "react"
import { Check } from "lucide-react"
import type { ScreenProps } from "./types"
import { Button } from "./components/ui/button"
import { Field, FieldGroup, FieldLabel } from "./components/ui/field"
import { Input } from "./components/ui/input"
import { Item, ItemActions, ItemContent, ItemDescription, ItemTitle } from "./components/ui/item"
import { Switch } from "./components/ui/switch"
import { CatalogSection, Tool } from "./Controls"
import { ReportButton } from "./ReportButton"

export function Settings({ state: s, act, locked, preview }: ScreenProps) {
  const [draft, setDraft] = useState<string | null>(null)
  return (
    <>
      <header className="page-heading">
        <h1>Настройки</h1>
      </header>
      <CatalogSection title="Приложение">
        <FieldGroup className="fields">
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
            onSubmit={async (e) => {
              e.preventDefault()
              if (draft !== null && (await act({ type: "setPort", port: Number(draft) })))
                setDraft(null)
            }}
          >
            <Field orientation="horizontal">
              <FieldLabel htmlFor="port">Локальный порт</FieldLabel>
              <div className="flex items-center gap-1">
                <Input
                  id="port"
                  className="w-24"
                  type="number"
                  min={1024}
                  max={65535}
                  value={draft ?? s.port ?? ""}
                  required
                  disabled={locked || s.port == null}
                  onChange={(e) => setDraft(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Escape") setDraft(null)
                  }}
                />
                {draft !== null && Number(draft) !== s.port && (
                  <Tool type="submit" label="Сохранить порт" disabled={locked}>
                    <Check />
                  </Tool>
                )}
              </div>
            </Field>
          </form>
        </FieldGroup>
      </CatalogSection>
      {s.update && (
        <CatalogSection title="Обновления">
          <Item>
            <ItemContent>
              <ItemTitle>
                Версия <span className="font-normal text-muted-foreground">{s.update.version}</span>
              </ItemTitle>
              {s.update.status && (
                <ItemDescription role="status" className="line-clamp-none break-words">
                  {s.update.status}
                </ItemDescription>
              )}
              {s.update.total != null && s.update.received != null && (
                <div className="grid gap-1">
                  <progress
                    className="h-1.5 w-full accent-primary"
                    aria-label="Скачивание обновления"
                    value={s.update.received}
                    max={s.update.total}
                  />
                  <small className="text-muted-foreground tabular-nums">
                    {(s.update.received / 1048576).toFixed(1)} из{" "}
                    {(s.update.total / 1048576).toFixed(1)} МиБ
                  </small>
                </div>
              )}
            </ItemContent>
            {!s.update.busy && (
              <ItemActions>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={locked}
                  onClick={() =>
                    act({ type: s.update?.available ? "installUpdate" : "checkUpdate" })
                  }
                >
                  {s.update.available ? "Обновить" : "Проверить"}
                </Button>
              </ItemActions>
            )}
          </Item>
        </CatalogSection>
      )}
      {s.connectionReport && (
        <CatalogSection title="Диагностика">
          <div className="flex flex-wrap gap-2 p-4">
            <Button
              size="sm"
              variant="outline"
              disabled={locked || s.checking || !s.servers.length}
              onClick={() => act({ type: "check" })}
            >
              {s.checking ? "Идёт проверка…" : "Проверить серверы"}
            </Button>
            <ReportButton preview={preview} state={s} />
          </div>
        </CatalogSection>
      )}
    </>
  )
}
