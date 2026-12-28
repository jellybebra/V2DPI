import { useRef, useState } from "react"
import { Check, Copy, Plus, Radar, Search, Server, SlidersHorizontal, Square } from "lucide-react"
import { Button } from "./components/ui/button"
import { DialogClose, DialogContent, DialogFooter, DialogHeader, DialogTitle, DialogTrigger } from "./components/ui/dialog"
import { Spinner } from "./components/ui/spinner"
import { Switch } from "./components/ui/switch"
import { Input } from "./components/ui/input"
import { Field, FieldDescription, FieldError, FieldLabel, FieldSet } from "./components/ui/field"
import {
  Item,
  ItemActions,
  ItemContent,
  ItemDescription,
  ItemGroup,
  ItemMedia,
  ItemTitle,
} from "./components/ui/item"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "./components/ui/select"
import { Textarea } from "./components/ui/textarea"
import { GroupBar, InlineAction, Tool } from "./Controls"
import type { useFinderOptions } from "./useFinderOptions"
import type { ScreenProps } from "./types"

export function FinderResults({
  state: s,
  locked,
  act,
  finderOptionsPending,
}: ScreenProps & { finderOptionsPending: boolean }) {
  const [open, setOpen] = useState(true)
  const progress = useRef<HTMLDivElement>(null)
  const f = s.finder
  const hasProgress = f.running || !!f.phase || f.candidates > 0
  const hasDetails = hasProgress || !!f.results?.length || !!f.message

  async function toggleSearch() {
    setOpen(true)
    if (f.running) {
      await act({ type: "stopFinder" })
    } else if (await act({ type: "startFinder" })) {
      requestAnimationFrame(() => progress.current?.scrollIntoView({ block: "nearest" }))
    }
  }

  return (
    <GroupBar
      title="Бесплатные серверы"
      icon={f.running ? <Spinner aria-label="Идёт поиск" /> : <Radar />}
      open={open}
      onOpenChange={setOpen}
      actions={
        <>
          <InlineAction
            className="finder-search"
            aria-label={f.running ? "Остановить поиск" : undefined}
            disabled={locked || (!f.running && (finderOptionsPending || f.hasSources === false))}
            onClick={toggleSearch}
          >
            {f.running ? <><Square />Остановить</> : <><Search />Найти серверы</>}
          </InlineAction>
          <DialogTrigger asChild>
            <Tool label="Параметры поиска">
              <SlidersHorizontal />
            </Tool>
          </DialogTrigger>
        </>
      }
    >
      {hasDetails && (
        <div className="finder-results divide-y">
          {hasProgress && (
            <div ref={progress} className="grid scroll-mb-4 gap-2 px-4 py-3 text-xs text-muted-foreground">
              <div className="flex flex-wrap justify-between gap-x-3 gap-y-1">
                <span className="wrap-anywhere">{f.phase || "Идёт поиск"}</span>
                {f.candidates > 0 && <span className="tabular-nums">Проверено {f.tested} из {f.candidates}</span>}
              </div>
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
                <Item key={item.id} role="listitem" className="catalog-row">
                  <ItemMedia variant="icon"><Server /></ItemMedia>
                  <ItemContent className="min-w-0 gap-0.5">
                    <ItemTitle className="block w-full truncate" title={item.name}>{item.name}</ItemTitle>
                    <ItemDescription className="text-xs" title={item.detail}>{item.detail}</ItemDescription>
                  </ItemContent>
                  <ItemActions>
                    <InlineAction
                      disabled={locked || item.saved}
                      onClick={() => act({ type: "addFound", id: item.id })}
                    >
                      {item.saved ? <><Check />Добавлен</> : <><Plus />Добавить</>}
                    </InlineAction>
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
          {f.message && <FieldDescription className="wrap-anywhere px-4 py-3" role="status">{f.message}</FieldDescription>}
        </div>
      )}
    </GroupBar>
  )
}
export function FinderSettings({
  state: s,
  locked,
  act,
  preferences,
  error,
}: ScreenProps & { preferences: ReturnType<typeof useFinderOptions>; error: string }) {
  const { draft: opts, field } = preferences
  const toggles = [
    ["requireUdp", "Проверять UDP"],
    ["speedTest", "Замер скорости"],
    ["continuous", "Непрерывный поиск"],
    ["publish", "Публикация в Cloudflare"],
  ] as const
  return (
    <DialogContent className="management-dialog finder-dialog" aria-describedby={undefined}>
      <DialogHeader>
        <DialogTitle>Параметры поиска</DialogTitle>
      </DialogHeader>
      <div className="dialog-body">
        {s.finder.running && <FieldDescription>Остановите поиск, чтобы изменить настройки.</FieldDescription>}
        {!opts && !preferences.loadError && <Spinner aria-label="Загрузка параметров поиска" />}
        {opts && (
          <FieldSet className="min-w-0 gap-4" disabled={locked || s.finder.running} onBlur={preferences.flush}>
            <Field className="gap-2">
              <FieldLabel htmlFor="source-text">Подписки и VLESS-ссылки</FieldLabel>
              <Textarea
                id="source-text"
                rows={5}
                aria-describedby="sources-help"
                className="field-sizing-fixed font-mono text-sm"
                spellCheck={false}
                value={opts.sourceText}
                onChange={(e) => field("sourceText", e.target.value)}
              />
              <FieldDescription id="sources-help">
                По одной ссылке на строку. Знак # в начале отключает ссылку.
              </FieldDescription>
            </Field>
            <Field className="gap-2">
              <FieldLabel htmlFor="finder-countries">Страны выхода</FieldLabel>
              <Input
                id="finder-countries"
                value={opts.countries}
                placeholder="Например, DE, NL"
                onChange={(e) => field("countries", e.target.value)}
              />
            </Field>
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
          </FieldSet>
        )}
      </div>
      <DialogFooter className="items-center">
        <FieldError className="mr-auto max-h-24 min-w-0 overflow-auto wrap-anywhere">
          {preferences.loadError || preferences.closeError || error || (preferences.saveFailed && "Изменения не сохранены")}
        </FieldError>
        {(preferences.loadError || preferences.saveFailed) && (
          <Button variant="outline" onClick={preferences.retry}>Повторить</Button>
        )}
        <DialogClose asChild>
          <Button disabled={preferences.saveFailed}>Готово</Button>
        </DialogClose>
      </DialogFooter>
    </DialogContent>
  )
}
