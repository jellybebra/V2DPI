import { useId, useLayoutEffect, useRef } from "react"
import {
  AtSign, Bot, Camera, CornerDownRight, Earth, Gamepad2, Globe, MapPin, Play, Send, ShieldCheck, ShieldX,
} from "lucide-react"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "./components/ui/select"
import { withProtonRoute } from "./proton"
import type { Routes } from "./types"

const exits = { warp: "WARP", vless: "VLESS", proton: "Proton VPN" }
const foreign = { vless: "VLESS", proton: "Proton VPN" }
const traffic = { direct: "Напрямую", ...exits }
const service = { zapret: "zapret", ...exits }
const fallback = { warp: "WARP", vless: "VLESS" }
const autoTitle = "Действуют общие правила, включая «Трафик РФ» и «Остальной трафик»"

const rows = [
  ["chatgpt", "ChatGPT", Bot, foreign],
  ["youtube", "YouTube", Play, service],
  ["discord", "Discord", Gamepad2, service],
  ["telegram", "Telegram", Send, { ws: "WebSocket", ...exits }],
  ["telegramFallback", "Резерв Telegram", CornerDownRight, fallback],
  ["meta", "Instagram", Camera, service],
  ["twitter", "X (Twitter)", AtSign, service],
  ["withZapret", "Доступное через zapret (РКН)", ShieldCheck, service],
  ["withoutZapret", "Недоступное через zapret (РКН)", ShieldX, { ...exits, auto: "Без правила" }],
  ["foreign", "Требуется зарубежный IP", Earth, foreign],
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
  // The trigger can be temporarily disabled when the menu closes.
  const pendingFocus = useRef<HTMLElement | null>(null)
  useLayoutEffect(() => {
    if (disabled) return
    if (document.activeElement === document.body) pendingFocus.current?.focus({ preventScroll: true })
    pendingFocus.current = null
  })
  return (
    <div className="profile-routes">
      {rows.map(([field, label, Icon, options]) => {
        const reserve = field === "telegramFallback"
        if (reserve && routes.telegram !== "ws") return null
        const rkn = field === "withZapret" || field === "withoutZapret"
        const triggerId = `${id}-${field}`
        const update = (value: string) => {
          pendingFocus.current = document.getElementById(triggerId)
          change(withProtonRoute(routes, rkn
            ? { rkn: { ...routes.rkn, [field]: value } }
            : { [field]: value }))
        }
        const selected = rkn ? routes.rkn[field]
          : routes[field] ?? (reserve ? "warp" : field === "chatgpt" && routes.wireguardVia ? "proton" : "vless")
        return (
          <div className="route-row" key={field}>
            <Select value={selected} onValueChange={update} disabled={disabled}>
              <SelectTrigger id={triggerId} aria-label={label}
                title={selected === "auto" ? autoTitle : undefined}>
                <span className="route-label">
                  <Icon aria-hidden="true" />
                  {label}
                </span>
                <SelectValue />
              </SelectTrigger>
              <SelectContent align="end" position="popper" className="route-menu">
                {Object.entries(options).map(([v, name]) => (
                  <SelectItem key={v} value={v} title={v === "auto" ? autoTitle : undefined}
                    disabled={!canVless && v === "vless"}>
                    {name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        )
      })}
    </div>
  )
}
