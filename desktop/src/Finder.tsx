import { useState } from "react"
import { ChevronLeft, Copy, Radar, Play, SlidersHorizontal, Square } from "lucide-react"
import { Button } from "./components/ui/button"
import { Spinner } from "./components/ui/spinner"
import { Switch } from "./components/ui/switch"
import { Input } from "./components/ui/input"
import { Field, FieldDescription, FieldLabel, FieldSet } from "./components/ui/field"
import {
  Item,
  ItemActions,
  ItemContent,
  ItemDescription,
  ItemGroup,
  ItemTitle,
} from "./components/ui/item"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "./components/ui/select"
import { Textarea } from "./components/ui/textarea"
import { CatalogSection, GroupBar, Tool } from "./Controls"
import type { useFinderOptions } from "./useFinderOptions"
import type { ScreenProps } from "./types"

export function FinderResults({
  state: s,
  locked,
  act,
  configure,
  finderOptionsPending,
}: ScreenProps & { finderOptionsPending: boolean; configure: () => void }) {
  const [open, setOpen] = useState(true)
  const f = s.finder
  return (
    <GroupBar
      title="Бесплатные серверы"
      icon={f.running ? <Spinner aria-label="Идёт поиск" /> : <Radar />}
      open={open}
      onOpenChange={setOpen}
      actions={
        <>
          <Tool label="Параметры поиска" onClick={configure}>
            <SlidersHorizontal />
          </Tool>
          <Tool
            label={f.running ? "Остановить поиск" : "Начать поиск"}
            disabled={locked || (!f.running && (finderOptionsPending || f.hasSources === false))}
            onClick={() => {
              setOpen(true)
              void act({ type: f.running ? "stopFinder" : "startFinder" })
            }}
          >
            {f.running ? <Square /> : <Play />}
          </Tool>
        </>
      }
    >
      <div className="finder-results">
        {(f.phase || !f.results?.length) && (
          <FieldDescription className="wrap-anywhere">{f.phase || "Нет результатов поиска"}</FieldDescription>
        )}
        {f.candidates > 0 && (
          <div className="mt-1 grid gap-1">
            <FieldDescription className="tabular-nums">Проверено {f.tested} из {f.candidates}</FieldDescription>
            {f.running && f.tested < f.candidates && (
              <progress
                className="finder-progress"
                aria-label="Проверено серверов"
                max={f.candidates}
                value={f.tested}
              />
            )}
          </div>
        )}
        {!!f.results?.length && (
          <ItemGroup>
            {f.results.map((item) => (
              <Item key={item.id} role="listitem">
                <ItemContent>
                  <ItemTitle>{item.name}</ItemTitle>
                  <ItemDescription title={item.detail}>{item.detail}</ItemDescription>
                </ItemContent>
                <ItemActions>
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={locked || item.saved}
                    onClick={() => act({ type: "addFound", id: item.id })}
                  >
                    {item.saved ? "Добавлен" : "Добавить"}
                  </Button>
                  <Tool
                    label="Скопировать VLESS-ссылку"
                    onClick={() => act({ type: "copyFound", id: item.id })}
                  >
                    <Copy />
                  </Tool>
                </ItemActions>
              </Item>
            ))}
          </ItemGroup>
        )}
        {f.message && <FieldDescription role="status">{f.message}</FieldDescription>}
      </div>
    </GroupBar>
  )
}
export function FinderSettings({
  state: s,
  locked,
  act,
  preferences,
  back,
}: ScreenProps & { preferences: ReturnType<typeof useFinderOptions>; back: () => void }) {
  const { draft: opts, field } = preferences
  const toggles = [
    ["requireUdp", "Проверять UDP"],
    ["speedTest", "Замер скорости"],
    ["continuous", "Непрерывный поиск"],
    ["publish", "Публикация в Cloudflare"],
  ] as const
  return (
    <>
      <header className="page-heading finder-title">
        <Tool label="Назад к серверам" onClick={back}>
          <ChevronLeft />
        </Tool>
        <h1>Параметры поиска</h1>
      </header>
      {(preferences.loadError || preferences.saveFailed) && (
        <div className="flex items-center gap-2">
          <span role="alert">{preferences.loadError || "Изменения не сохранены"}</span>
          <Button size="sm" variant="outline" onClick={preferences.retry}>Повторить</Button>
        </div>
      )}
      {s.finder.running && <FieldDescription>Остановите поиск, чтобы изменить настройки.</FieldDescription>}
      {!opts && !preferences.loadError && <Spinner aria-label="Загрузка параметров поиска" />}
      {opts && (
        <FieldSet disabled={locked || s.finder.running} onBlur={preferences.flush}>
          <CatalogSection title="Источники">
            <div className="fields">
              <Field>
                <FieldLabel htmlFor="source-text">Подписки и VLESS-ссылки</FieldLabel>
                <Textarea
                  id="source-text"
                  rows={7}
                  aria-describedby="sources-help"
                  className="field-sizing-fixed font-mono"
                  spellCheck={false}
                  value={opts.sourceText}
                  onChange={(e) => field("sourceText", e.target.value)}
                />
                <FieldDescription id="sources-help">
                  Одна ссылка на строку. Чтобы отключить ссылку, поставьте # в начале строки.
                </FieldDescription>
              </Field>
              <Input
                aria-label="Страны выхода"
                value={opts.countries}
                placeholder="Страны выхода, например DE, NL"
                onChange={(e) => field("countries", e.target.value)}
              />
            </div>
          </CatalogSection>
          <CatalogSection title="Проверки и публикация">
            <div className="fields">
              {toggles.map(([key, title]) => (
                <Field key={key} orientation="horizontal">
                  <Switch
                    id={key}
                    checked={opts[key]}
                    disabled={locked || s.finder.running}
                    onCheckedChange={(v) => field(key, v)}
                  />
                  <FieldLabel htmlFor={key}>{title}</FieldLabel>
                </Field>
              ))}
              {opts.publish && (
                <>
                  <Field>
                    <FieldLabel htmlFor="finder-worker">HTTPS-адрес Worker</FieldLabel>
                    <Input
                      id="finder-worker"
                      type="url"
                      value={opts.worker}
                      placeholder="https://example.com"
                      onChange={(e) => field("worker", e.target.value)}
                    />
                  </Field>
                  <Field>
                    <FieldLabel htmlFor="finder-write-token">Ключ записи</FieldLabel>
                    <Input
                      type="password"
                      id="finder-write-token"
                      autoComplete="off"
                      value={opts.writeToken}
                      onChange={(e) => field("writeToken", e.target.value)}
                    />
                  </Field>
                  <Field>
                    <FieldLabel htmlFor="finder-read-token">Ключ чтения</FieldLabel>
                    <Input
                      type="password"
                      id="finder-read-token"
                      autoComplete="off"
                      value={opts.readToken}
                      onChange={(e) => field("readToken", e.target.value)}
                    />
                  </Field>
                  <Field>
                    <FieldLabel htmlFor="finder-storage">Хранилище Worker</FieldLabel>
                    <Select
                      value={opts.r2 ? "r2" : "kv"}
                      disabled={locked || s.finder.running}
                      onValueChange={(v) => field("r2", v === "r2")}
                    >
                      <SelectTrigger id="finder-storage">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="kv">Workers KV</SelectItem>
                        <SelectItem value="r2">R2</SelectItem>
                      </SelectContent>
                    </Select>
                  </Field>
                  <Button
                    type="button"
                    className="self-start"
                    size="sm"
                    variant="outline"
                    disabled={
                      locked ||
                      s.finder.running ||
                      preferences.dirty ||
                      !opts.worker.startsWith("https://") ||
                      opts.readToken.length !== 43
                    }
                    onClick={() => act({ type: "copySubscription" })}
                  >
                    Скопировать ссылку подписки
                  </Button>
                </>
              )}
            </div>
          </CatalogSection>
        </FieldSet>
      )}
    </>
  )
}
