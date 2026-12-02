import { useState } from "react"
import { Check } from "lucide-react"
import type { ScreenProps } from "./types"
import { Button } from "./components/ui/button"
import { Field, FieldGroup, FieldLabel } from "./components/ui/field"
import { Input } from "./components/ui/input"
import { Item, ItemActions, ItemContent, ItemDescription, ItemTitle } from "./components/ui/item"
import { Switch } from "./components/ui/switch"
import { CatalogSection, Tool } from "./Controls"

export function Settings({ state: s, act, locked }: ScreenProps) {
  const [draft, setDraft] = useState<string | null>(null)
  return (
    <>
      <header className="page-heading">
        <h1>Настройки</h1>
      </header>
      <CatalogSection title="Приложение">
        <FieldGroup className="fields">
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
              if (draft !== null && (await act({ type: "setPort", port: Number(draft) }))) setDraft(null)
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
            </ItemContent>
            <ItemActions>
              <Button
                size="sm"
                variant="outline"
                disabled={locked || s.update.busy}
                onClick={() => act({ type: s.update?.available ? "installUpdate" : "checkUpdate" })}
              >
                {s.update.busy ? "Подождите…" : s.update.available ? "Обновить" : "Проверить"}
              </Button>
            </ItemActions>
          </Item>
        </CatalogSection>
      )}
    </>
  )
}
