import { useId } from "react"
import { RadioGroup } from "radix-ui"
import { AtSign, Bot, Camera, CornerDownRight, Gamepad2, Globe, MapPin, Play, Send } from "lucide-react"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "./components/ui/select"
import { withProtonRoute } from "./proton"
import type { Routes } from "./types"

const exits = { warp: "WARP", vless: "VLESS", proton: "Proton VPN" }
const foreign = { vless: "VLESS", proton: "Proton VPN" }
const traffic = { direct: "Напрямую", ...exits }
const service = { zapret: "zapret", ...exits }
const fallback = { auto: "Авто", direct: "Напрямую", warp: "WARP", vless: "VLESS" }
const other = {
  zapret: "zapret",
  mixedWarp: "zapret + WARP",
  warp: "WARP",
  mixed: "zapret + VLESS",
  vless: "VLESS",
  mixedProton: "zapret + Proton VPN",
  proton: "Proton VPN",
}

const rows = [
  ["chatgpt", "ChatGPT", Bot, foreign],
  ["youtube", "YouTube", Play, service],
  ["discord", "Discord", Gamepad2, service],
  ["telegram", "Telegram", Send, { ws: "WebSocket", ...exits }],
  ["telegramFallback", "Резерв Telegram", CornerDownRight, fallback],
  ["meta", "Instagram", Camera, service],
  ["twitter", "X (Twitter)", AtSign, service],
  ["other", "Ресурсы, заблокированные РКН", null, other],
  ["foreign", "Ресурсы, требующие зарубежный IP", null, foreign],
  ["ru", "Трафик РФ", MapPin, traffic],
  ["remaining", "Остальной трафик", Globe, traffic],
] as const

export function ProfileRoutes({routes, telegramAuto, change, disabled, canVless}: {
  routes: Routes
  telegramAuto?: string | null
  change: (routes: Routes) => void
  disabled: boolean
  canVless: boolean
}) {
  const id = useId()
  const automatic = telegramAuto === "warp" ? "WARP" : telegramAuto === "vless" ? "VLESS"
    : telegramAuto === "direct" ? "Напрямую" : telegramAuto === "dpi" ? "zapret" : "Без резерва"
  return (
    <div className="profile-routes">
      {rows.map(([field, label, Icon, options]) => {
        const reserve = field === "telegramFallback"
        if (reserve && routes.telegram !== "ws") return null
        const update = (value: string) => change(withProtonRoute(routes, {
          [field]: reserve && value === "auto" ? undefined : value,
        }))
        const selected = routes[field] ?? (reserve ? "auto" : field === "chatgpt" && routes.wireguardVia ? "proton" : "vless")
        const entries = Object.entries(options)
        if (field === "other") return (
          <div className="route-row" key={field}>
            <label htmlFor={id}>Заблокировано РКН</label>
            <Select value={selected} disabled={disabled} onValueChange={update}>
              <SelectTrigger size="sm" id={id} aria-label={label}><SelectValue /></SelectTrigger>
              <SelectContent align="end" position="popper">
                {entries.map(([v, name]) => (
                  <SelectItem key={v} value={v} disabled={!canVless && (v === "vless" || v === "mixed")}>{name}</SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        )
        return (
          <div className="route-row" key={field}>
            {Icon ? <span className="route-label"><Icon aria-hidden="true" />
              <span>{label}{reserve && selected === "auto" && (
                <span className="block text-xs font-normal text-muted-foreground">{automatic}</span>
              )}</span>
            </span> : (
              <div>Зарубежный IP<p className="text-xs font-normal text-muted-foreground">Claude, Gemini, Notion и другие</p></div>
            )}
            <RadioGroup.Root orientation="horizontal" aria-label={label} disabled={disabled}
              className="route-options" data-count={entries.length} data-route={field} value={selected} onValueChange={update}>
              {entries.map(([v, name]) => (
                <RadioGroup.Item key={v} value={v} title={v === "auto" ? automatic : undefined}
                  disabled={!canVless && (v === "vless" || (v === "auto" && telegramAuto === "vless"))}>{name}</RadioGroup.Item>
              ))}
            </RadioGroup.Root>
          </div>
        )
      })}
    </div>
  )
}
