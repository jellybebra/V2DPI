export type Page = "servers" | "profiles" | "settings" | "finder"
export interface Server {
  id: string
  name: string
  address: string
  group?: string | null
  groupId?: string | null
  latency?: number | null
  probe?: "failed" | "checking" | null
}
export interface Group { id: string; name: string; rows: {id:string; name:string}[] }
export interface Profile { id: string; name: string; recommended?: boolean; detail?: string | null; document?: string }
export interface Found { id: string; name: string; detail: string; saved: boolean }
export interface FinderOptions {
  sourceText: string
  countries: string
  requireUdp: boolean
  continuous: boolean
  speedTest: boolean
  publish: boolean
  worker: string
  readToken: string
  writeToken: string
  r2: boolean
}
export interface Finder {
  results?: Found[]
  running: boolean
  phase: string
  tested: number
  candidates: number
  found: number
  message?: string | null
  hasSources?: boolean
}
export interface Snapshot {
  update?: {version:string; status:string; available:boolean; busy:boolean}
  port?: number
  autostart?: boolean
  priority?: string[]
  groups?: Group[]
  finder: Finder
  servers: Server[]
  profiles: Profile[]
  selectedServer: string | null
  selectedProfile: string | null
  enabled: boolean
  busy: boolean
  checking: boolean
  auto: boolean
  notice?: string | null
}
export type Action =
  | { type: "toggle" | "check" | "startFinder" | "stopFinder" | "refreshProfiles" | "installUpdate" | "checkUpdate" | "copySubscription" }
  | { type: "copyProfile" | "removeProfile" | "addFound" | "copyFound" | "checkGroup" | "refreshGroup"; id: string }
  | { type: "renameProfile"; id: string; name: string }
  | { type: "saveProfile"; id:string; json:string }
  | { type: "selectServer" | "selectProfile"; id: string }
  | { type: "removeServer"; id: string; groupId?:string }
  | { type: "addServer"; value: string; name: string }
  | { type: "editServer"; id:string; value:string; name:string }
  | { type: "setAuto" | "setAutostart"; enabled: boolean }
  | { type: "setPort"; port: number }
  | { type: "reorderServers"; groupId:string; ids:string[] }
  | { type: "reorderProfiles"; ids:string[] }
  | { type: "setPriority"; ids:string[] }
  | { type: "saveFinderOptions"; options: FinderOptions }
  | { type: "openNative"; page: Page }
export type Act = (action: Action) => Promise<boolean>
export interface ScreenProps {
  state: Snapshot
  act: Act
  locked: boolean
  preview: boolean
}
