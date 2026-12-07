import directProfile from "../../profiles/direct-zapret.json?raw"
import warpProfile from "../../profiles/warp-zapret.json?raw"
import fullProfile from "../../profiles/all-vless.json?raw"
import splitProfile from "../../profiles/all-except-ru-vless.json?raw"
import zapretProfile from "../../profiles/youtube-3ggl-direct.json?raw"
import blockedProfile from "../../profiles/blocked.json?raw"
import type { Action, FinderOptions, Snapshot } from "./types"

const cities = [
  ["🇳🇱 Амстердам", "ams", "Нидерланды", 32], ["🇫🇮 Хельсинки", "hel", "Финляндия", 24],
  ["🇩🇪 Франкфурт", "fra", "Германия", 46], ["🇸🇪 Стокгольм", "sto", "Швеция", 38],
] as const
const previewRelease = "0.1.1"

let options: FinderOptions = {sourceText:"https://example.com/sub", countries:"", requireUdp:true, continuous:true, speedTest:false, publish:false, worker:"", readToken:"", writeToken:"", r2:false}
export function previewFinderOptions() { return {...options} }
export function createPreview(): Snapshot {
  const theme = localStorage.getItem("preview-theme")
  const updated = localStorage.getItem("preview-app-version") === previewRelease
  return {
    theme: theme === "light" || theme === "dark" ? theme : "system",
    hideOnStartup: localStorage.getItem("preview-hide-on-startup") !== "false", connectionReport: true,
    showInDock: navigator.platform.includes("Mac") ? localStorage.getItem("preview-show-in-dock") === "true" : undefined,
    servers: cities.map(([name, id, , latency], i) => ({ id, name, group: i ? "example.com" : null, groupId: i ? "feed":null, latency, address: id + ".example.com:443" })),
    profiles: [
      { id:"direct-zapret", name:"Напрямую + zapret", document:directProfile, recommended:true },
      { id:"warp-zapret", name:"WARP + zapret", document:warpProfile, recommended:true },
      { id: "blocked", name: "Заблокированное", document: blockedProfile, recommended: true },
      { id: "zapret", name: "Заблокированное + zapret", document: zapretProfile, recommended: true },
      { id: "split", document: splitProfile, name: "Всё, кроме РФ", detail: "Российские ресурсы и локальная сеть доступны напрямую", recommended: true },
      { id: "full", document: fullProfile, name: "Всё", detail: "Весь публичный трафик через выбранный сервер", recommended: true },
      { id: "personal", name: "Рабочий", detail: "Личный профиль" },
    ],
    catalogUpdate: { available: true, busy: false },
    selectedProfile: "split", selectedServer: "ams", auto: false, enabled: true, busy: false,
    port: 49956, autostart: false, checking: false,
    update: { version: updated ? previewRelease : "0.1.0", nextVersion: updated ? null : previewRelease, available: !updated, busy: false, status: "" },
    finder: { running: false, phase: "", tested: 0, candidates: 0, found: 0 },
  }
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
    case "toggle":
      if (!s.enabled && !s.selectedProfile) throw Error("Сначала выберите профиль")
      s.enabled = !s.enabled
      break
    case "selectServer": s.selectedServer = action.id; s.auto = false; break
    case "selectProfile": s.selectedProfile = action.id; break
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
    case "setPriority": s.priority=action.ids;break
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
    case "saveFinderOptions": options={...action.options};s.finder.hasSources=!!options.sourceText.trim();break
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
    case "removeServer":
      s.servers = s.servers.filter(x => x.id !== action.id)
      if (s.selectedServer === action.id) s.selectedServer = s.servers[0]?.id ?? null
      if (s.servers.length < 2) s.auto = false
      break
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
      else s.servers.push(item)
      s.selectedServer ??= id
      break
    }
    case "setPort": s.port = action.port; break
    case "setAutostart": s.autostart = action.enabled; break
    case "addFound": {
      const row = s.finder.results?.find(r => r.id === action.id)
      if (!row || row.saved) throw Error("Сервер уже добавлен")
      s.servers.push({ id: row.id, name: row.name, address: row.id + ".example.com:443" })
      row.saved = true
      break
    }
    case "check":
      s.notice = "Показаны тестовые значения задержки"
      break
    case "refreshProfiles": {
      if (s.catalogUpdate?.available) {
        const updated = s.profiles.find(p => p.id === "split" && p.recommended)
        if (updated) {
          const document = JSON.parse(updated.document ?? getPreviewProfileDocument(updated.name))
          document.fastRetry = true
          updated.document = JSON.stringify(document, null, 2)
        }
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
    case "openNative": throw Error("Системное окно доступно при запуске из меню V2DPI")
  }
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
