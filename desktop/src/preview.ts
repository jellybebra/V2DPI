import { invoke, isTauri } from "@tauri-apps/api/core"
import type { Action, FinderOptions, Routes, Snapshot } from "./types"

export function usesVless(json: string) {
  const doc = JSON.parse(json)
  const vless = (tag?: string) => tag === "vless"
  const check = (r: {outbound?: string; rules?: typeof doc.routing.rules}): boolean =>
    vless(r.outbound) || !!r.rules?.some(check)
  return vless(doc.routing.final) || doc.routing.rules.some(check) || doc.telegramWsFallback === "vless" ||
    doc.dns.servers.some((s: {detour?: string}) => vless(s.detour))
}

export async function previewRoutes(current: Snapshot, routes: Routes): Promise<Snapshot> {
  const builtIn = current.profiles.find(p => p.recommended)!
  type BuiltIn = { routes: Routes; entry: { document: object }; telegramAuto?: string }
  const built: BuiltIn = isTauri()
    ? await invoke<BuiltIn>("preview_profile", { routes })
    : await fetch("/__preview/profile", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(routes) }).then(async r => {
        if (!r.ok) throw Error(await r.text())
        return r.json()
      })
  const json = JSON.stringify(built.entry.document, null, 2)
  return {
    ...current, telegramAuto: built.telegramAuto,
    youtubeStatus: routes.youtube === "zapret" ? current.youtubeStatus : undefined, youtubeExclusions: routes.youtube === "zapret" ? current.youtubeExclusions : undefined, routes: built.routes, selectedProfile: builtIn.id, needsVless: usesVless(json),
    profiles: current.profiles.map(p => p.recommended ? { ...p, document: json } : p),
  }
}

const cities = [
  ["🇳🇱 Амстердам", "ams", "Нидерланды", 32], ["🇫🇮 Хельсинки", "hel", "Финляндия", 24],
  ["🇩🇪 Франкфурт", "fra", "Германия", 46], ["🇸🇪 Стокгольм", "sto", "Швеция", 38],
] as const
const previewRelease = "0.1.1"

let options: FinderOptions = {sourceText:"https://example.com/sub", countries:"", requireUdp:true, continuous:true, speedTest:false, publish:false, worker:"", readToken:"", writeToken:"", r2:false}
export function previewFinderOptions() { return {...options} }
export async function createPreview(): Promise<Snapshot> {
  const now = Date.now()
  const a = "rr1---sn-hxb54vo-3gg6.googlevideo.com"
  const b = "rr1---sn-gvnuxaxjvh-3gg6.googlevideo.com"
  const c = "rr2---sn-gvnuxaxjvh-3gg6.googlevideo.com"
  const theme = localStorage.getItem("preview-theme")
  const updated = localStorage.getItem("preview-app-version") === previewRelease
  const routes: Routes = {
    youtube: "zapret", discord: "zapret", telegram: "ws", meta: "zapret", twitter: "zapret",
    rkn: { withZapret: "zapret", withoutZapret: "warp" }, ru: "direct", remaining: "direct",
  }
  const initial = await previewRoutes({
    theme: theme === "light" || theme === "dark" ? theme : "system",
    hideOnStartup: localStorage.getItem("preview-hide-on-startup") !== "false", connectionReport: true,
    showInDock: navigator.platform.includes("Mac") ? localStorage.getItem("preview-show-in-dock") === "true" : undefined,
    servers: cities.map(([name, id, , latency], i) => ({ id, name, group: i ? "example.com" : null, groupId: i ? "feed":null, latency, address: id + ".example.com:443" })),
    priority: cities.map(([, id]) => id),
    profiles: [
      { id: "builtin", name: "Встроенный профиль", recommended: true },
      { id: "personal", name: "Рабочий", detail: "Личный профиль" },
    ],
    catalogUpdate: { available: true, busy: false },
    selectedProfile: "builtin", selectedServer: "ams", auto: false, enabled: true, busy: false,
    youtubeExclusions: { [a]: 3, [b]: 1 },
    youtubeStatus: {
      network: "de453891dc11248573aee693", session: now - 240000,
      stats: {
        [a]: {starts: 8,millis: 1344,retries: 4,exclusions:2,skips:0},
        [b]: {starts: 2,millis: 680,retries: 2,exclusions:1,skips:2},
        [c]: {starts: 4,millis: 800,retries: 1,exclusions:0,skips:0},
      },
      recorded: { [a]: now - 12000, [b]: now - 45000, [c]: now - 50000 },
      events: [
        { host: a, kind: "exclude", at: now - 12000, remaining: 3 },
        { host: a, kind: "retry", at: now - 23000, remaining: 0 },
        { host: b, kind: "skip", at: now - 25000, remaining: 1 },
        { host: a, kind: "expire", at: now - 30000, remaining: 3 },
        { host: b, kind: "skip", at: now - 36000, remaining: 2 },
        { host: b, kind: "exclude", at: now - 45000, remaining: 3 },
        { host: c, kind: "retry", at: now - 50000, remaining: 0 },
        { host: b, kind: "retry", at: now - 56000, remaining: 0 },
        { host: a, kind: "exclude", at: now - 90000, remaining: 3 },
        { host: a, kind: "retry", at: now - 101000, remaining: 0 },
        { host: a, kind: "traffic", at: now - 164000, remaining: 0 },
      ],
    },
    port: 49956, autostart: false, checking: false,
    update: { version: updated ? previewRelease : "0.1.0", nextVersion: updated ? null : previewRelease, available: !updated, busy: false, status: "" },
    finder: { running: false, phase: "", tested: 0, candidates: 0, found: 0 },
  }, routes)
  // Include a legacy personal copy so the opt-in migration can be tried without a live helper.
  const legacy = JSON.parse(initial.profiles[0].document!)
  legacy.name = initial.profiles[1].name
  for (const section of [legacy.routing, legacy.dns]) {
    section.rules = section.rules.filter((rule: {domain?: string[]}) => !rule.domain?.includes(a))
  }
  initial.profiles[1].document = JSON.stringify(legacy)
  return initial
}

function reorder<T extends {id:string}>(all: T[], member: (item:T) => boolean, ids: string[]): T[] {
  const current = new Map(all.filter(member).map(item => [item.id, item]))
  if (current.size !== ids.length || new Set(ids).size !== ids.length || ids.some(id => !current.has(id))) {
    throw Error("Список изменился. Повторите перестановку.")
  }
  let index = 0
  return all.map(item => member(item) ? current.get(ids[index++])! : item)
}

export function availableProfileName(profiles: Snapshot["profiles"], requested: string, copy = false) {
  const names = new Set(profiles.map(profile => profile.name.toLocaleLowerCase()))
  if (!copy && !names.has(requested.toLocaleLowerCase())) return requested
  const base = requested.replace(/ \(\d+\)$/, "")
  for (let n = 2; ; n++) {
    const suffix = " (" + n + ")"
    const candidate = [...base].slice(0, 100 - suffix.length).join("") + suffix
    if (!names.has(candidate.toLocaleLowerCase())) return candidate
  }
}

function checkProfileName(profiles: Snapshot["profiles"], id: string, name: string) {
  if (!name.trim() || [...name].length > 100) throw Error("Введите название длиной до 100 символов")
  if (profiles.some(p => p.id !== id && p.name.toLocaleLowerCase() === name.toLocaleLowerCase())) {
    throw Error("Профиль с таким названием уже существует")
  }
}

export function previewAction(current: Snapshot, action: Action): Snapshot {
  const s = structuredClone(current)
  s.notice = null
  switch (action.type) {
    case "setTheme": s.theme = action.theme; localStorage.setItem("preview-theme", action.theme); break
    case "setHideOnStartup": s.hideOnStartup = action.enabled; localStorage.setItem("preview-hide-on-startup", String(action.enabled)); break
    case "setShowInDock": s.showInDock = action.enabled; localStorage.setItem("preview-show-in-dock", String(action.enabled)); break
    case "importProfile": return previewAction(current, {type: "saveProfile", id: action.id ?? "", json: action.json})
    case "clearYoutubeStatistics":
      if (s.youtubeStatus) {
        s.youtubeStatus.stats = {}
        s.youtubeStatus.events.unshift({ host:"",kind:"statsReset",at:Date.now(),remaining:0 })
      }
      break
    case "clearYoutubeHistory":
      if (s.youtubeStatus) s.youtubeStatus.events = []
      break
    case "restoreYoutube":
      if (s.youtubeStatus?.recorded[action.host]) {
        delete s.youtubeStatus.recorded[action.host]
        s.youtubeStatus.events.unshift({ host: action.host, kind: s.youtubeExclusions?.[action.host] ? "restore" : "reset", at: Date.now(), remaining: 0 })
      }
      if (s.youtubeExclusions) delete s.youtubeExclusions[action.host]
      break
    case "toggle":
      if (!s.enabled && !s.selectedProfile) throw Error("Сначала выберите профиль")
      s.enabled = !s.enabled
      s.youtubeStatus = s.enabled && s.routes?.youtube === "zapret" ? { events: [], recorded: {} } : undefined
      s.youtubeExclusions = undefined
      break
    case "selectServer": s.selectedServer = action.id; s.auto = false; break
    case "selectProfile":
      s.selectedProfile = action.id
      s.youtubeExclusions = undefined
      s.youtubeStatus = s.enabled && s.profiles.find(p => p.id === action.id)?.recommended && s.routes?.youtube === "zapret"
        ? { events: [], recorded: {} } : undefined
      break
    case "setAuto": s.auto = action.enabled; break
    case "reorderProfiles":
      s.profiles = reorder(s.profiles, item => !item.recommended, action.ids)
      break
    case "reorderServers": {
      const group = s.groups?.find(item => item.id === action.groupId)
      if (group) group.rows = reorder(group.rows, () => true, action.ids)
      else s.servers = reorder(s.servers, item => (item.groupId ?? item.group ?? "") === action.groupId, action.ids)
      break
    }
    case "setPriority": s.priority = [...action.ids]; break
    case "checkGroup":
      s.servers.forEach((server, i) => {
        if ((server.groupId ?? server.group ?? "") === action.id) server.latency = 28 + i * 7
      })
      break
    case "refreshGroup":
      s.refreshingGroup = null
      s.refreshedUntil = { ...s.refreshedUntil, [action.id]: Date.now() + 2000 }
      break
    case "checkUpdate": if(s.update)s.update.status="Предпросмотр использует тестовую версию";break
    case "installUpdate":
      if (s.update?.available && !s.update.busy) {
        s.update = { ...s.update, phase: "download", busy: true, received: 0, total: 32 * 1048576 }
      }
      break
    case "copyFound": case "copySubscription": throw Error("В предпросмотре нет рабочей ссылки")
    case "saveFinderOptions":
      options = { ...action.options }
      s.finder.hasSources = options.sourceText.split(/\r?\n/).some(line => /^[^#\s]/.test(line.trim()))
      break
    case "saveProfile": {
      const doc = JSON.parse(action.json)
      if(typeof doc.name!=="string" || !doc.name.trim())throw Error("Укажите название профиля")
      const p=action.id ? s.profiles.find(x=>x.id===action.id) : undefined
      if (action.id && !p) throw Error("Профиль уже удалён")
      if (p?.recommended) throw Error("Для редактирования создайте копию профиля")
      checkProfileName(s.profiles, action.id, doc.name)
      if(p){p.name=doc.name;p.document=action.json}
      else s.profiles.push({id:crypto.randomUUID(),name:doc.name,document:action.json})
      break
    }
    case "removeServer": {
      s.servers = s.servers.filter(x => x.id !== action.id)
      s.priority = s.priority?.filter(id => id !== action.id)
      const result = s.finder.results?.find(row => row.id === action.id)
      if (result) result.saved = false
      if (s.selectedServer === action.id) s.selectedServer = s.servers[0]?.id ?? null
      if (s.servers.length < 2) s.auto = false
      break
    }
    case "editServer":
      if(!action.value) {
        const p = s.servers.find(x=>x.id===action.id)
        if(!p || !action.name)throw Error("Укажите название сервера")
        p.name=action.name;break
      }
      // A replacement link uses the same validation as a new server.
    case "addServer": {
      let url: URL
      try { url = new URL(action.value) } catch { throw Error("Введите ссылку VLESS") }
      if (["https:", "http:"].includes(url.protocol)) throw Error("Загрузка подписок доступна в основном приложении")
      if (url.protocol !== "vless:" || !url.hostname || !url.username) throw Error("Введите ссылку VLESS с адресом сервера")
      const id = action.type==="editServer" ? action.id : crypto.randomUUID()
      const item = { id, name: action.name || decodeURIComponent(url.hash.slice(1)) || url.hostname, address: url.hostname + ":" + (url.port || 443) }
      if(action.type==="editServer")s.servers=s.servers.map(x=>x.id===id?{...x,...item}:x)
      else {
        s.servers.push(item)
        s.priority?.push(id)
      }
      s.selectedServer ??= id
      break
    }
    case "setPort": s.port = action.port; break
    case "setAutostart": s.autostart = action.enabled; break
    case "addFound": {
      const row = s.finder.results?.find(r => r.id === action.id)
      if (!row || row.saved) throw Error("Сервер уже добавлен")
      s.servers.push({ id: row.id, name: row.name, address: row.id + ".example.com:443" })
      s.priority?.push(row.id)
      s.selectedServer ??= row.id
      row.saved = true
      break
    }
    case "check":
      s.notice = "Показаны тестовые значения задержки"
      break
    case "refreshProfiles": {
      if (s.catalogUpdate?.available) {
        s.catalogUpdate.available = false
      }
      break
    }
    case "copyProfile": {
      const original = s.profiles.find(p => p.id === action.id)
      if (original) {
        const name = availableProfileName(s.profiles, original.name, true)
        const document = original.document ? JSON.stringify({...JSON.parse(original.document),name}, null, 2) : undefined
        s.profiles.push({ ...original, name, document, id: crypto.randomUUID(), recommended: false })
      }
      break
    }
    case "removeProfile": s.profiles = s.profiles.filter(p => p.id !== action.id); break
    case "renameProfile": {
      const p = s.profiles.find(p => p.id === action.id)
      if (p) {
        checkProfileName(s.profiles, p.id, action.name)
        p.name = action.name
        if (p.document) p.document = JSON.stringify({...JSON.parse(p.document), name:p.name}, null, 2)
      }
      break
    }
    case "startFinder":
      s.finder = { running: true, phase: "Проверка · Тестовый сервер 1", tested: 0, candidates: 4, found: 0 }
      break
    case "stopFinder": s.finder.running = false; s.finder.phase = "Остановлен"; break
  }
  // All simulated servers are reachable. The native bridge reports the actual active ID.
  if (s.auto) s.selectedServer = s.enabled ? (s.priority?.[0] ?? s.servers[0]?.id ?? null) : null
  return s
}

export function advancePreviewUpdate(s: Snapshot): Snapshot {
  const update = s.update
  if (!update?.phase) return s
  if (update.phase === "download" && update.received != null && update.total) {
    const received = Math.min(update.total, update.received + 4 * 1048576)
    return { ...s, update: { ...update, received, phase: received === update.total ? "verify" : "download" } }
  }
  if (update.phase === "verify") return { ...s, update: { ...update, phase: "install" } }
  localStorage.setItem("preview-app-version", previewRelease)
  return { ...s, update: { version: previewRelease, status: "", available: false, busy: false } }
}

export function getPreviewProfileDocument(name: string) {
  return JSON.stringify(
    {
      name: name || "Новый профиль",
      fastRetry: false,
      routing: { rules: [], final: "direct" },
      dns: { servers: [{ type: "tcp", tag: "direct-doh", server: "127.0.0.1" }], final: "direct-doh", rules: [] },
      dpiArguments: ["--filter-tcp=443", "--skip"],
      lists: {},
    },
    null,
    2,
  )
}
