import { useEffect, useRef, useState } from "react"
import { invoke, isTauri } from "@tauri-apps/api/core"
import { ChevronDown, ChevronRight, FileInput, ListFilter, LoaderCircle, Plus, Trash2, WandSparkles } from "lucide-react"
import { Tool } from "./Controls"
import { Button } from "./components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "./components/ui/dialog"
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuRadioGroup,
  DropdownMenuRadioItem, DropdownMenuSeparator, DropdownMenuTrigger,
} from "./components/ui/dropdown-menu"
import { FieldError } from "./components/ui/field"
import { Input } from "./components/ui/input"
import { domainOf, mergeRules, parseRules, ruleId } from "./siteRules"
import { readProfileFile } from "./profileFiles"
import type { Act, Routes, SiteRule } from "./types"

type Exit = SiteRule["outbound"]
const exits = { vless: "VLESS", warp: "WARP", direct: "Напрямую", zapret: "zapret" }
interface Props {
  routes: Routes
  act: Act
  disabled: boolean
  enabled: boolean
  canVless: boolean
  error: string
  clearError: () => void
}

export function MyRules(props: Props) {
  const [open, setOpen] = useState(false)
  const count = props.routes.myRules?.length
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <button className="my-rules-row" disabled={props.disabled} onClick={() => { props.clearError(); setOpen(true) }}>
        <ListFilter />Мои правила<span className="ml-auto text-muted-foreground">{count || ""}</span><ChevronRight />
      </button>
      {open && <Editor {...props} close={() => setOpen(false)} />}
    </Dialog>
  )
}

function Editor({ routes, act, canVless, enabled, error, clearError, close, disabled }: Props & {close: () => void}) {
  const [rules, setRules] = useState(routes.myRules ?? [])
  const [input, setInput] = useState("")
  const [exit, setExit] = useState<Exit>(canVless ? "vless" : "warp")
  const [message, setMessage] = useState("")
  const [problem, setProblem] = useState("")
  const [testing, setTesting] = useState<string | null>(null)
  const file = useRef<HTMLInputElement>(null)
  const busy = testing !== null || disabled
  // A probe never adds the default proxy as a side effect of Save.
  const [probed, setProbed] = useState(false)
  const running = useRef(false)
  function stopPicking() {
    if (!running.current) return
    running.current = false
    void invoke("stop_strategy")
  }
  useEffect(() => stopPicking, [])
  const dirty = JSON.stringify(rules) !== JSON.stringify(routes.myRules ?? [])
  function reset() { clearError(); setProblem(""); setMessage("") }
  function fail(e: unknown) { setProblem(e instanceof Error ? e.message : String(e)) }
  function add() {
    reset()
    try {
      const domain = domainOf(input)
      const merged = mergeRules(rules, [{ domain, outbound: exit }])
      setRules(merged)
      setInput("")
      return merged
    } catch (e) { fail(e) }
  }
  async function save() {
    if (probed && input.trim()) return
    const next = input.trim() ? add() : rules
    if (next && await act({ type: "configureProfile", routes: { ...routes, myRules: next } })) close()
  }
  async function load(source?: File) {
    reset()
    try {
      const json = source ? await readProfileFile(source) : await invoke<string | null>("import_profile_file")
      if (!json) return
      const incoming = parseRules(json, canVless)
      setRules(mergeRules(rules, incoming))
      setMessage("Проверьте импортированные правила")
    } catch (e) { fail(e) }
  }
  async function pick(rule?: SiteRule) {
    reset()
    running.current = true
    if (!rule) setProbed(true)
    try {
      const domain = rule?.domain ?? domainOf(input)
      if (rules.some(r => r.domain === domain && (r.network || r.port))) {
        throw Error("Уберите правила для отдельных портов этого домена перед подбором обхода")
      }
      if (!rule) setInput(domain)
      setTesting(rule ? ruleId(rule) : "new")
      const result = await invoke<{status?: number; strategy?: string}>("pick_strategy", { domain })
      if (!running.current) return
      if (result.strategy) {
        setRules(mergeRules(rules, [{ domain, outbound: "zapret", strategy: result.strategy }]))
        if (!rule) setInput("")
        setMessage("Две успешные проверки HTTPS для " + domain)
      } else if (result.status) {
        setMessage("Сайт ответил напрямую (HTTP " + result.status + "). Правила не изменены.")
      } else setMessage("Подходящий вариант zapret не найден")
    } catch (e) { if (running.current) fail(e) }
    finally { running.current = false; setTesting(null) }
  }
  function selector(rule?: SiteRule) {
    const value = rule?.outbound ?? exit
    const label = rule ? "Маршрут " + rule.domain : "Маршрут для нового домена"
    if (testing === (rule ? ruleId(rule) : "new")) {
      return (
        <Button type="button" size="sm" variant="outline" className="rule-route" aria-label="Остановить подбор" onClick={stopPicking}>
          <LoaderCircle className="animate-spin" />Остановить
        </Button>
      )
    }
    function change(outbound: Exit) {
      reset()
      if (rule) setRules(rules.map(r => r === rule ? { ...r, outbound, strategy: undefined } : r))
      else { setExit(outbound); setProbed(false) }
    }
    return (
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button type="button" size="sm" variant="outline" aria-label={label} aria-description={exits[value]} disabled={busy}
            className="rule-route justify-between font-normal">
            {exits[value]}<ChevronDown className="opacity-50" />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end" className="min-w-40">
          <DropdownMenuRadioGroup value={value} onValueChange={v => change(v as Exit)}>
            {Object.entries(exits).filter(([id]) => id !== "zapret" || value === id).map(([id, title]) =>
              <DropdownMenuRadioItem key={id} value={id} disabled={id === "vless" && !canVless}>{title}</DropdownMenuRadioItem>
            )}
          </DropdownMenuRadioGroup>
          {!rule?.network && !rule?.port && <>
            <DropdownMenuSeparator />
            <DropdownMenuItem disabled={(!rule && !input.trim()) || !enabled || !isTauri()} onSelect={() => void pick(rule)}
              title={!isTauri() ? "Доступно в приложении" : !enabled ? "Подключите V2DPI" : "Проверить HTTPS напрямую и с zapret"}>
              <WandSparkles />Подобрать обход
            </DropdownMenuItem>
          </>}
        </DropdownMenuContent>
      </DropdownMenu>
    )
  }
  return (
    <DialogContent className="my-rules-dialog" onEscapeKeyDown={e => { if (busy) e.preventDefault() }}
      showCloseButton={!busy} onInteractOutside={e => { if (dirty || busy || input) e.preventDefault() }}>
      <DialogHeader>
        <DialogTitle>Мои правила</DialogTitle>
        <DialogDescription>Ручной маршрут действует и для поддоменов. При обновлении профиля правила сохраняются.</DialogDescription>
      </DialogHeader>
      <form className="site-rule" onSubmit={e => { e.preventDefault(); if (!busy) add() }}>
        <Input aria-label="Домен или ссылка" placeholder="Домен или ссылка" autoComplete="off" autoCapitalize="none"
          className="h-8 text-sm" spellCheck={false} value={input} disabled={busy}
          onChange={e => { reset(); setProbed(false); setInput(e.target.value) }} />
        {selector()}
        <Button size="icon-sm" disabled={!input.trim() || busy} type="submit" title="Добавить" aria-label="Добавить правило"><Plus /></Button>
      </form>
      {(problem || error) ? <FieldError>{problem || error}</FieldError> : message && <p role="status" className="text-sm text-muted-foreground">{message}</p>}
      {rules.length > 0 && <div className="min-h-0 divide-y overflow-y-auto border-y">
        {rules.map(rule => (
          <div className="site-rule py-2" key={ruleId(rule)}>
            <div className="min-w-0">
              <div className="truncate text-sm font-medium" title={rule.domain}>{rule.domain}</div>
              <div className="text-xs text-muted-foreground">{rule.strategy ? "Точное имя · HTTPS" : [rule.network?.toUpperCase(), rule.port && "Порт " + rule.port].filter(Boolean).join(" · ")}</div>
            </div>
            {selector(rule)}
            <Tool disabled={busy} label={"Удалить " + rule.domain} onClick={() => { reset(); setRules(rules.filter(r => r !== rule)) }}><Trash2 /></Tool>
          </div>
        ))}
      </div>}
      <div className="flex items-center justify-end gap-2">
        <Button variant="ghost" className="-ml-2 mr-auto text-muted-foreground" aria-label="Импорт JSON"
          disabled={busy} onClick={() => isTauri() ? void load() : file.current?.click()}>
          <FileInput /><span className="max-[440px]:sr-only">Импорт JSON</span>
        </Button>
        <input ref={file} type="file" accept=".json" hidden onChange={e => {
          const source = e.target.files?.[0]
          if (source) void load(source)
          e.target.value = ""
        }}/>
        <Button variant="outline" disabled={busy} onClick={close}>Отмена</Button>
        <Button disabled={busy || (input.trim() ? probed : !dirty)} onClick={save}>Сохранить</Button>
      </div>
    </DialogContent>
  )
}
