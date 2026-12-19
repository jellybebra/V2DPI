import { invoke, isTauri } from "@tauri-apps/api/core"
import type { ProtonPeer } from "./types"

export interface ProtonNode extends ProtonPeer { country: string; city: string }

export function originalServer(text: string) {
  if (!text.includes("[Interface]")) return null
  return text.match(/^\s*#\s*([A-Z-]{2,24}#\d+)\s*$/m)?.[1] ?? "Из файла"
}

export async function protonServers(): Promise<ProtonNode[]> {
  if (isTauri()) return invoke("proton_servers")
  // The browser-only design preview has no native network bridge.
  return ["US-FREE#46", "US-FREE#112", "CA-FREE#25", "US-FREE#115"].map(name => ({
    name, country: name.slice(0, 2), city: "",
    ip: "192.0.2.1", publicKey: "",
  }))
}

export function flag(code: string) {
  return /^[A-Z]{2}$/.test(code)
    ? String.fromCodePoint(...Array.from(code, c => 0x1f1e6 + c.charCodeAt(0) - 65))
    : ""
}

export type Metric = { ms: number; country: string } | null
export type Candidate = { id: string; name: string; city?: string; node?: ProtonNode }

export function selectionFor(item: Candidate, source?: string) {
  if (item.id === "current") return undefined
  const n = item.node
  return { source, server: n && { name: n.name, ip: n.ip, publicKey: n.publicKey } }
}

export async function checkProton(item: Candidate, hop: string, source?: string): Promise<Metric> {
  if (!isTauri()) throw Error("Проверка доступна в приложении V2DPI")
  const payload = { selection: selectionFor(item, source), hop }
  const reply = await invoke<{metric: Metric}>("probe_proton", { payload })
  return reply.metric
}
