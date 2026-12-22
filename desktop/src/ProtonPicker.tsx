import { useEffect, useId, useRef, useState } from "react"
import { invoke, isTauri } from "@tauri-apps/api/core"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "./components/ui/select"
import { Check, ChevronDown, ExternalLink, Settings2 } from "lucide-react"
import { Button } from "./components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "./components/ui/dialog"
import { DropdownMenu, DropdownMenuContent, DropdownMenuTrigger, DropdownMenuItem, DropdownMenuLabel, DropdownMenuSeparator } from "./components/ui/dropdown-menu"
import { Field, FieldLabel, FieldError } from "./components/ui/field"
import { ProtonServers } from "./ProtonServers"
import { flag, withoutProton, selectionFor, type Candidate, type Metric, originalServer, protonServers, type ProtonNode } from "./proton"
import type { Act, ProtonInfo, ProtonSelection, Routes } from "./types"

type Hop = NonNullable<Routes["wireguardVia"]>
const regions = new Intl.DisplayNames(["ru"], { type: "region" })
const countryName = (code: string) => code === "US" ? "США" : regions.of(code) ?? code
const countryOf = (name?: string | null) => name?.match(/^[A-Z]{2}/)?.[0] ?? "US"
const freeNode = (name?: string | null) => !name || name === "Из файла" || name.includes("-FREE")

export function ProtonPicker({ routes, saved, act, request, closeRequest, disabled, error, clearError }: {
  routes: Routes
  saved?: ProtonInfo | null
  act: Act
  request?: Routes
  closeRequest: () => void
  disabled: boolean
  error: string
  clearError: () => void
}) {
  const active = routes.wireguardVia
  const current = saved?.selected || saved?.original
  const [open, setOpen] = useState(false)
  const [menuOpen, setMenuOpen] = useState(false)
  const hop = request?.wireguardVia ?? active ?? "warp"
  const [message, setMessage] = useState("")
  const [source, setSource] = useState("")
  const [imported, setImported] = useState<string | null>(null)
  const [removing, setRemoving] = useState(false)
  const [nodes, setNodes] = useState<ProtonNode[]>([])
  const [results, setResults] = useState<Record<string, Metric>>({})
  const tested = useRef<{ hop: Hop; at: number } | null>(null)
  const [testing, setTesting] = useState(false)
  const [loading, setLoading] = useState(false)
  const [failed, setFailed] = useState(false)
  const [linkError, setLinkError] = useState(false)
  const [country, setCountry] = useState("US")
  const [choice, setChoice] = useState("auto")
  const revision = useRef(0)
  const config = useRef<string | undefined>(undefined)
  const file = useRef<HTMLInputElement>(null)
  const id = useId()

  async function refresh() {
    setLoading(true)
    setFailed(false)
    try { setNodes(await protonServers()) }
    catch { setFailed(true) }
    finally { setLoading(false) }
  }
  useEffect(() => {
    if (request) show(true)
  }, [request])

  function show(value: boolean) {
    if (value && (tested.current?.hop !== hop || Date.now() - tested.current.at > 300000)) setResults({})
    if (!value && config.current) setResults({})
    ++revision.current
    config.current = undefined
    setSource("")
    setImported(null)
    setMessage("")
    clearError()
    setTesting(false)
    setRemoving(false)
    if (!value) closeRequest()
    setOpen(value)
    setLinkError(false)
    setCountry(freeNode(current) ? countryOf(current) : "US")
    setChoice(!freeNode(current) ? "auto" : saved?.selected ? "current" : saved?.original ? "file" : "auto")
    if (value && saved && !loading && !nodes.length) void refresh()
  }
  async function read(file: File) {
    const request = ++revision.current
    clearError()
    setLinkError(false)
    setResults({})
    config.current = undefined
    setSource("")
    setImported(null)
    if (!/\.conf$/i.test(file.name)) return setMessage("Выберите файл .conf из Proton VPN")
    if (file.size > 16384) return setMessage("Файл больше 16 КБ")
    try {
      const text = (await file.text()).trim()
      if (request !== revision.current) return
      const name = originalServer(text)
      if (!name || !text.includes("[Peer]")) return setMessage("Выберите файл WireGuard .conf из Proton VPN")
      config.current = text
      if (!nodes.length && !loading) void refresh()
      setSource(file.name)
      setImported(name)
      setCountry(freeNode(name) ? countryOf(name) : "US")
      setChoice(freeNode(name) ? "file" : "auto")
      setMessage("")
    } catch {
      if (request === revision.current) setMessage("Не удалось прочитать файл .conf")
    }
  }
  const original = source ? imported : saved?.original
  const countries = [...new Set([country, ...nodes.map(n => n.country)])]
    .sort((a, b) => countryName(a).localeCompare(countryName(b), "ru"))
  const options = nodes.filter(n => n.country === country)
    .sort((a, b) => (a.city || "").localeCompare(b.city || "", "en"))
  const items: Candidate[] = []
  if (saved?.selected && !source && countryOf(saved.selected) === country && freeNode(saved.selected)) {
    items.push({ id: "current", name: saved.selected, city: "текущий" })
  }
  if (original && countryOf(original) === country && freeNode(original)) {
    items.push({ id: "file", name: original, city: original === "Из файла" ? "" : "из файла" })
  }
  for (const node of options) {
    if (node.name !== original && (source || node.name !== saved?.selected)) {
      items.push({id: node.name, name: node.name, city: node.city, node})
    }
  }
  const selected = items.find(n => n.id === choice)
  const random = items.filter(n => n.node && (results[n.name] === undefined || results[n.name]?.country === country))
  const canSave = (source || saved) && !message && !testing && (choice === "auto" ? random.length : selected)
  async function apply(proton?: ProtonSelection, removeProton = false) {
    const next = removeProton ? withoutProton(routes) : request ?? routes
    if (await act({ type: "configureProfile", routes: next, proton, removeProton })) {
      if (removeProton) setResults({})
      config.current = undefined
      show(false)
    }
  }
  function save() {
    const item = choice === "auto" ? random[Math.floor(Math.random() * random.length)] : selected
    if (item) void apply(selectionFor(item, config.current))
  }
  const quick = new Map<string, Candidate[]>()
  function add(item: Candidate) {
    const code = countryOf(item.name)
    if (!quick.has(code)) quick.set(code, [])
    quick.get(code)!.push(item)
  }
  if (current) add({ id: "current", name: current })
  if (saved?.original && saved.original !== current && freeNode(saved.original)) {
    add({ id: "file", name: saved.original })
  }
  if (menuOpen) for (const node of nodes) {
    if (node.name !== current && node.name !== saved?.original) add({ id: node.name, name: node.name, node })
  }
  const shortName = current?.match(/^([A-Z]{2})-FREE(#\d+)$/)
  return (
    <>
      {active && <Field>
        <FieldLabel htmlFor={id}>Сервер Proton VPN</FieldLabel>
        <DropdownMenu open={menuOpen} onOpenChange={opening => {
          setMenuOpen(opening)
          if (opening && saved && !nodes.length && !loading) void refresh()
        }}>
          <DropdownMenuTrigger asChild>
            <Button id={id} variant="outline" aria-label="Сервер Proton VPN" disabled={disabled}
              className="justify-between font-normal">
              <span className="truncate">
                {shortName ? flag(shortName[1]) + " " + countryName(shortName[1]) + " " + shortName[2] : current || "Выбрать сервер"}
              </span>
              <ChevronDown className="opacity-50" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" side="top" className="w-(--radix-dropdown-menu-trigger-width) max-h-[min(22rem,var(--radix-dropdown-menu-content-available-height))]">
            <DropdownMenuItem className="sticky -top-1 z-10 bg-popover" onSelect={() => show(true)}>
              <Settings2 />Настройки Proton VPN…
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            {loading && <DropdownMenuLabel>Загрузка…</DropdownMenuLabel>}
            {failed && <DropdownMenuItem onSelect={() => void refresh()}>Повторить загрузку</DropdownMenuItem>}
            {[...quick].map(([code, list]) => (
              <div key={code}>
                <DropdownMenuLabel className="text-xs text-muted-foreground">{countryName(code)}</DropdownMenuLabel>
                {list.map(item => (
                  <DropdownMenuItem key={item.id} onSelect={() => {
                    if (item.id !== "current") void apply(selectionFor(item))
                  }}>
                    {flag(code)} {item.name}
                    {item.id === "current" && <Check className="ml-auto" />}
                  </DropdownMenuItem>
                ))}
              </div>
            ))}
          </DropdownMenuContent>
        </DropdownMenu>
      </Field>}
      <Dialog open={open} onOpenChange={value => { if (!disabled) show(value) }}>
        <DialogContent className="max-h-[96vh] overflow-y-auto gap-3 p-5 sm:max-w-md">
          <DialogHeader>
            <DialogTitle>Proton VPN</DialogTitle>
            <DialogDescription className={saved && !source && !removing ? "sr-only" : "break-words"}>
              {removing
                ? active ? "Удалить конфигурацию? Все маршруты Proton VPN во встроенном профиле переключатся на VLESS." : "Удалить конфигурацию Proton VPN с устройства?"
                : source || (saved ? "Конфигурация сохранена" : "Выберите файл WireGuard из Proton VPN.")}
            </DialogDescription>
          </DialogHeader>
          {!removing && <>
            <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
              <input type="file" ref={file} hidden accept=".conf" onChange={e => {
                const f = e.target.files?.[0]
                e.target.value = ""
                if (f) void read(f)
              }} />
              <Button variant="outline" disabled={disabled || testing} onClick={() => file.current?.click()}>
                {source || saved ? "Заменить .conf" : "Выбрать .conf"}
              </Button>
              <a className="inline-flex items-center gap-1 text-sm text-primary hover:underline"
                href="https://account.protonvpn.com/downloads" target="_blank" rel="noopener noreferrer"
                onClick={e => {
                  if (!isTauri()) return
                  e.preventDefault()
                  setLinkError(false)
                  void invoke("open_proton_downloads").catch(() => setLinkError(true))
                }}>
                Скачать .conf в Proton VPN <ExternalLink className="size-3.5" aria-hidden="true" />
              </a>
            </div>
            {linkError && <FieldError>Откройте в браузере account.protonvpn.com/downloads</FieldError>}
            {message && <FieldError>{message}</FieldError>}
            {(source || saved) && <div className="grid gap-2 text-sm">
              <label htmlFor={id + "-country"} className="font-medium">Страна</label>
              <Select value={country} disabled={disabled || testing || !nodes.length} onValueChange={v => { setCountry(v); setChoice("auto") }}>
                <SelectTrigger className="w-full" id={id + "-country"}><SelectValue /></SelectTrigger>
                <SelectContent position="popper" className="max-h-60">
                  {countries.map(code => <SelectItem key={code} value={code} textValue={countryName(code)}>{flag(code)} {countryName(code)}</SelectItem>)}
                </SelectContent>
              </Select>
              <ProtonServers skipActive={active && routes.chatgpt === "vless" && !source ? current ?? undefined : undefined}
                key={hop + "-" + revision.current} items={items} country={country}
                choice={choice} choose={setChoice} loading={loading} refresh={() => void refresh()}
                hop={hop} disabled={disabled} hasKey={!!(source || saved) && !message}
                results={results} setResults={setResults} source={() => config.current}
                onBusy={busy => { if (busy) tested.current = {hop, at: Date.now()}; setTesting(busy) }} busy={testing} />
              {original && freeNode(original) && countryOf(original) !== country && <Button variant="link" disabled={testing} size="xs" className="justify-self-start px-0"
                onClick={() => { setCountry(countryOf(original)); setChoice("file") }}>
                Вернуться к серверу из файла
              </Button>}
              {failed && <FieldError>Не удалось обновить каталог Gluetun. Повторите загрузку или загрузите .conf.</FieldError>}
            </div>}
          </>}
          {error && <FieldError>{error}</FieldError>}
          <DialogFooter>
            {saved && !removing && <Button variant="ghost" className="mr-auto" disabled={disabled || testing} onClick={() => setRemoving(true)}>Удалить .conf</Button>}
            <Button variant="outline" disabled={disabled} onClick={() => removing ? setRemoving(false) : show(false)}>Отмена</Button>
            {removing ? <Button variant="destructive" disabled={disabled} onClick={() => void apply(undefined, true)}>Удалить</Button>
              : (source || saved) && <Button disabled={disabled || !canSave}
                  onClick={save}>{!saved ? "Подключить" : "Сохранить"}</Button>}
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  )
}
