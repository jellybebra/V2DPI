import { useEffect, useRef, useState, type Dispatch, type SetStateAction } from "react"
import { Activity, Check, LoaderCircle, RefreshCw, Shuffle } from "lucide-react"
import { RadioGroup } from "radix-ui"
import { Button } from "./components/ui/button"
import { FieldError } from "./components/ui/field"
import { checkProton, flag, type Candidate, type Metric } from "./proton"

function Quality({ metric, country }: { metric?: Metric; country: string }) {
  if (metric === undefined) return <span aria-label="Нет замера" className="text-muted-foreground">—</span>
  if (metric === null) return <span className="text-destructive">Нет ответа</span>
  if (metric.country !== country) return <span className="text-amber-600">Выход {flag(metric.country)} {metric.country}</span>
  return <span className="flex items-center gap-1.5 tabular-nums">
    <span className={"size-2 rounded-full " + (metric.ms < 2500 ? "bg-emerald-500" : "bg-amber-500")} />
    {metric.ms} мс
  </span>
}

export function ProtonServers({items, country, choice, choose, loading, refresh, hop, disabled,
  hasKey, source, onBusy, busy, results, setResults, skipActive}: {
  results: Record<string, Metric>; setResults: Dispatch<SetStateAction<Record<string, Metric>>>
  items: Candidate[]; country: string; choice: string; choose: (choice: string) => void
  skipActive?: string
  loading: boolean; refresh: () => void; hop: string; disabled: boolean
  hasKey: boolean; source: () => string | undefined; onBusy: (busy: boolean) => void; busy: boolean
}) {
  const [checking, setChecking] = useState<{ name: string; position: number; total: number }>()
  const stopRequested = useRef(false)
  const [error, setError] = useState("")
  const cancel = useRef(false)
  const list = useRef<HTMLDivElement>(null)
  useEffect(() => () => { cancel.current = true }, [])
  useEffect(() => {
    if (busy) return
    const element = list.current
    if (!element) return
    if (choice === "auto") element.scrollTop = 0
    else element.querySelector('[aria-checked="true"]')?.scrollIntoView({block: "nearest"})
  }, [country, choice, busy])

  function score(item: Candidate) {
    const m = results[item.name]
    return m === undefined ? Infinity : m?.country === country ? m.ms : Number.MAX_SAFE_INTEGER
  }
  const rows = [...items].sort((a,b) => score(a) - score(b))
  // The active peer can only be measured over the system route. Starting a
  // second tunnel with that key would interrupt the first one.
  const testable = items.filter(item => item.name !== skipActive)
  const canStop = checking && checking.position < checking.total

  function stop() {
    stopRequested.current = true
    setChecking(undefined)
  }

  async function measure(nodes: Candidate[]) {
    if (busy) return
    setError("")
    onBusy(true)
    cancel.current = false
    stopRequested.current = false
    const fresh: Record<string, Metric> = {}
    try {
      // Only one candidate at a time. Parallel tunnels contend for Proton Free sessions.
      for (const [index, item] of nodes.entries()) {
        setChecking({ name: item.name, position: index + 1, total: nodes.length })
        fresh[item.name] = await checkProton(item, hop, source())
        if (cancel.current) return
        setResults(prev => ({ ...prev, [item.name]: fresh[item.name] }))
        if (stopRequested.current) return
      }
      if (!cancel.current) {
        const measured = { ...results, ...fresh }
        const working = items.filter(item => measured[item.name]?.country === country)
        const best = working.sort((a,b) => measured[a.name]!.ms - measured[b.name]!.ms)[0]
        const selected = items.find(item => item.id === choice)
        if (best && (!selected || (nodes.includes(selected) && !working.includes(selected)))) choose(best.id)
      }
    } catch (e) {
      if (!cancel.current) setError(String(e))
    } finally {
      if (!cancel.current) {
        setChecking(undefined)
        onBusy(false)
      }
    }
  }

  return <>
    <div className="flex items-center gap-2">
      <span className="mr-auto font-medium">Сервер</span>
      {busy ? (
        <Button variant="outline" size="xs" disabled={!canStop} onClick={stop} className="tabular-nums">
          <LoaderCircle className="animate-spin" />
          {checking ? canStop ? "Остановить" : "Проверка" : "Остановка…"}
          {checking && checking.total > 1 && ` · ${checking.position} из ${checking.total}`}
        </Button>
      ) : (
        <Button variant="outline" size="xs" disabled={disabled || !hasKey || loading || !testable.length}
          title={hasKey ? "Проверить время ответа ChatGPT через " + hop.toUpperCase() : "Выберите файл .conf из Proton VPN"}
          onClick={() => void measure(testable)}>
          <Activity />Проверить все · {hop.toUpperCase()}
        </Button>
      )}
      <Button variant="ghost" size="icon-xs" aria-label="Обновить серверы" title="Обновить серверы"
        disabled={loading || disabled || busy} onClick={() => { setResults({}); setError(""); refresh() }}>
        <RefreshCw className={loading ? "animate-spin" : ""} />
      </Button>
    </div>
    <RadioGroup.Root aria-label="Сервер Proton VPN" value={choice} onValueChange={choose}
      disabled={disabled || busy} ref={list} className="proton-list divide-y overflow-y-auto rounded-md border">
      <RadioGroup.Item value="auto" disabled={!items.some(n => n.node && (results[n.name] === undefined || results[n.name]?.country === country))}
        className="flex h-9 w-full items-center gap-2 px-2 data-[state=checked]:bg-accent hover:bg-muted">
        <span className="w-4"><RadioGroup.Indicator><Check className="size-4" /></RadioGroup.Indicator></span>
        <Shuffle className="size-4"/>{items.length ? "Случайный сервер" : loading ? "Загрузка…" : "Нет серверов"}
      </RadioGroup.Item>
      {rows.map(item => (
        <div key={item.id} className="flex items-center gap-1 pr-1 has-[[aria-checked=true]]:bg-accent">
          <RadioGroup.Item value={item.id} className="flex h-9 min-w-0 flex-1 items-center gap-2 px-2 text-left outline-offset-[-2px] hover:bg-accent">
            <span className="w-4 shrink-0"><RadioGroup.Indicator><Check className="size-4" /></RadioGroup.Indicator></span>
            <span aria-hidden>{flag(item.name.slice(0,2))}</span>
            <span className="shrink-0">{item.name}</span>
            <span className="truncate text-xs text-muted-foreground">{item.city}</span>
            <span className="ml-auto shrink-0 text-xs" aria-live="polite">
              {checking?.name === item.name ? <LoaderCircle aria-label="Проверка" className="size-4 animate-spin" />
                : <Quality metric={results[item.name]} country={country} />}
            </span>
          </RadioGroup.Item>
          <Button size="icon-xs" variant="ghost" className="text-muted-foreground"
            disabled={!hasKey || disabled || busy || item.name === skipActive}
            aria-label={"Проверить " + item.name} title={item.name === skipActive
              ? "Проверка текущего сервера доступна, когда ChatGPT использует Proton VPN"
              : "Проверить " + item.name + " через " + hop.toUpperCase()}
            onClick={() => void measure([item])}><Activity /></Button>
        </div>
      ))}
    </RadioGroup.Root>
    {error && <FieldError>{error}</FieldError>}
  </>
}
