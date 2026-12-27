export type Page = "servers" | "profiles" | "settings" | "finder"
export type Theme = "light" | "dark" | "system"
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
export interface AppUpdate {
  version: string
  status: string
  available: boolean
  busy: boolean
  nextVersion?: string | null
  phase?: "download" | "verify" | "install" | null
  received?: number | null
  total?: number | null
  error?: string | null
}
type Tunnel = "vless" | "warp"
type Exit = Tunnel | "proton"
type Service = "zapret" | Exit
export interface SiteRule {
  domain: string
  outbound: "direct" | "vless" | "warp" | "zapret"
  port?: number
  network?: "tcp" | "udp"
  strategy?: string
}
export interface Routes {
  myRules?: SiteRule[]
  wireguardVia?: "warp"
  chatgpt?: "vless" | "proton"
  foreign?: "vless" | "proton"
  youtube: Service
  discord: Service
  telegram: "ws" | Exit
  telegramFallback?: "direct" | "warp" | "vless"
  meta: Service
  twitter: Service
  other: Service | "mixed" | "mixedWarp" | "mixedProton"
  ru: "direct" | Exit
  remaining: "direct" | Exit
}
export interface ProtonInfo { original?: string | null; selected?: string | null }
export interface ProtonPeer { name: string; ip: string; publicKey: string }
export interface ProtonSelection { source?: string; server?: ProtonPeer }
export interface YouTubeEvent {
  at: number
  host: string
  kind: "statsReset" | "forget" | "retry" | "exclude" | "expire" | "skip" | "restore" | "reset" | "traffic" | "evict"
  remaining: number
}
export interface Snapshot {
  youtubeStatus?: {
    network?: string | null
    session?: number
    stats?: import("./cacheArchive").Totals
    recorded: Record<string, number>; events: YouTubeEvent[] } | null
  youtubeExclusions?: Record<string, number>
  proton?: ProtonInfo | null
  routes?: Routes
  telegramAuto?: string | null
  catalogUpdate?: { available: boolean; busy: boolean; error?: string | null }
  update?: AppUpdate
  theme?: Theme
  hideOnStartup?: boolean
  showInDock?: boolean
  connectionReport?: boolean
  port?: number
  autostart?: boolean
  priority?: string[]
  groups?: Group[]
  refreshingGroup?: string | null
  refreshedUntil?: Record<string, number>
  finder: Finder
  servers: Server[]
  profiles: Profile[]
  needsVless?: boolean
  selectedServer: string | null
  selectedProfile: string | null
  enabled: boolean
  recovering?: boolean
  busy: boolean
  checking: boolean
  auto: boolean
  notice?: string | null
}
export type Action =
  | { type: "clearYoutubeStatistics" }
  | { type: "clearYoutubeHistory" }
  | { type: "restoreYoutube"; host: string }
  | { type: "setTheme"; theme: Theme }
  | { type: "setHideOnStartup" | "setShowInDock"; enabled: boolean }
  | { type: "configureProfile"; routes: Routes; proton?: ProtonSelection; removeProton?: boolean }
  | { type: "importProfile"; json: string; id?: string }
  | { type: "toggle" | "check" | "startFinder" | "stopFinder" | "checkProfiles" | "refreshProfiles" | "installUpdate" | "checkUpdate" | "copySubscription" }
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
