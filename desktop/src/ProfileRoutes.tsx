import { ChatGPTRoute } from "./ChatGPTRoute"
import { useId } from "react"
import { RadioGroup } from "radix-ui"
import { AtSign, Camera, Gamepad2, Globe, MapPin, Play, Send } from "lucide-react"
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "./components/ui/select"
import type { Act, ProtonInfo, Routes } from "./types"

const tunnels = { warp: "WARP", vless: "VLESS" }
const traffic = { direct: "Напрямую", ...tunnels }
const service = { zapret: "zapret", ...tunnels }
const other = {
  zapret: "zapret",
  mixedWarp: "zapret + WARP",
  warp: "WARP",
  mixed: "zapret + VLESS",
  vless: "VLESS",
}
const rows = [
  ["youtube", "YouTube", Play, service],
  ["discord", "Discord", Gamepad2, service],
  ["telegram", "Telegram", Send, { ws: "WebSocket", ...tunnels }],
  ["meta", "Instagram", Camera, service],
  ["twitter", "X (Twitter)", AtSign, service],
  ["other", "Ресурсы, заблокированные РКН", null, other],
  ["ru", "Трафик РФ", MapPin, traffic],
  ["remaining", "Остальной трафик", Globe, traffic],
] as const

export function ProfileRoutes({
  routes,
  act,
  disabled,
  canVless,
  saved, error, clearError,
}: {
  routes: Routes
  act: Act
  disabled: boolean
  saved?: ProtonInfo | null
  error: string
  clearError: () => void
  canVless: boolean
}) {
  const id = useId()
  function change(patch: Partial<Routes>) {
    const next = { ...routes, ...patch }
    void act({ type: "configureProfile", routes: next })
  }
  function otherSites(label: string) {
    return (
      <div key="other" className="divide-y">
        <div className="route-row">
          <label className="text-balance" htmlFor={id}>{label}</label>
          <Select
            value={routes.other}
            disabled={disabled}
            onValueChange={(v) => change({ other: v as Routes["other"] })}
          >
            <SelectTrigger size="sm" id={id}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent align="end" position="popper">
              {Object.entries(other).map(([v, name]) => (
                <SelectItem
                  key={v}
                  value={v}
                  disabled={!canVless && (v === "vless" || v === "mixed")}
                >
                  {name}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <div className="route-row">
          <div>
            Ресурсы, требующие зарубежный IP
            <p className="text-balance text-xs font-normal text-muted-foreground">
              Claude, Gemini, Notion и другие
            </p>
          </div>
          <span
            className="text-right text-xs"
            title="Для этих сайтов нужен сервер с IP за пределами РФ"
          >
            {canVless ? "VLESS" : "Нужен зарубежный сервер"}
          </span>
        </div>
      </div>
    )
  }
  return (
    <div className="profile-routes">
      <ChatGPTRoute {...{routes, saved, act, disabled, canVless, error, clearError}} />
      {rows.map(([field, label, Icon, options]) =>
        field === "other" ? (
          otherSites(label)
        ) : (
          <div className="route-row" key={field}>
            <span className="route-label">
              <Icon aria-hidden="true" />
              {label}
            </span>
            <RadioGroup.Root
              orientation="horizontal"
              aria-label={label}
              disabled={disabled}
              className="route-options"
              value={routes[field] ?? ""}
              onValueChange={(v) => change({ [field]: v })}
            >
              {Object.entries(options).map(([v, name]) => (
                <RadioGroup.Item key={v} value={v} disabled={!canVless && v === "vless"}>
                  {name}
                </RadioGroup.Item>
              ))}
            </RadioGroup.Root>
          </div>
        )
      )}
    </div>
  )
}
