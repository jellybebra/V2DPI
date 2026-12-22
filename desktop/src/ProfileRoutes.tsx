import { useId } from "react"
import { RadioGroup } from "radix-ui"
import { AtSign, Bot, Camera, Gamepad2, Globe, MapPin, Play, Send, Shield } from "lucide-react"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "./components/ui/select"
import { withProtonRoute } from "./proton"
import type { Routes } from "./types"

const hops = { warp: "WARP", vless: "VLESS" }
const exits = { ...hops, proton: "Proton VPN" }
const foreign = { vless: "VLESS", proton: "Proton VPN" }
const traffic = { direct: "Напрямую", ...exits }
const service = { zapret: "zapret", ...exits }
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
  ["wireguardVia", "Proton VPN", Shield, hops],
  ["youtube", "YouTube", Play, service],
  ["discord", "Discord", Gamepad2, service],
  ["telegram", "Telegram", Send, { ws: "WebSocket", ...exits }],
  ["meta", "Instagram", Camera, service],
  ["twitter", "X (Twitter)", AtSign, service],
  ["other", "Ресурсы, заблокированные РКН", null, other],
  ["foreign", "Ресурсы, требующие зарубежный IP", null, foreign],
  ["ru", "Трафик РФ", MapPin, traffic],
  ["remaining", "Остальной трафик", Globe, traffic],
] as const

export function ProfileRoutes({routes, change, disabled, canVless}: {
  routes: Routes
  change: (routes: Routes) => void
  disabled: boolean
  canVless: boolean
}) {
  const id = useId()
  return (
    <div className="profile-routes">
      {rows.map(([field, label, Icon, options]) => {
        if (field === "wireguardVia" && !routes.wireguardVia) return null
        const update = (value: string) => change(withProtonRoute(routes, { [field]: value }))
        const selected = routes[field] ?? (field === "chatgpt" && routes.wireguardVia ? "proton" : "vless")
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
            {Icon ? <span className="route-label"><Icon aria-hidden="true" />{label}</span> : (
              <div>Зарубежный IP<p className="text-xs font-normal text-muted-foreground">Claude, Gemini, Notion и другие</p></div>
            )}
            <RadioGroup.Root orientation="horizontal" aria-label={label} disabled={disabled}
              className="route-options" data-count={entries.length} value={selected} onValueChange={update}>
              {entries.map(([v, name]) => (
                <RadioGroup.Item key={v} value={v} disabled={!canVless && v === "vless"}>{name}</RadioGroup.Item>
              ))}
            </RadioGroup.Root>
          </div>
        )
      })}
    </div>
  )
}
