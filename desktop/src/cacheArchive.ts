import type { Snapshot } from "./types"

export type Measurements = {
  starts: number
  millis: number
  retries: number
  exclusions: number
  skips: number
}
export type Totals = Record<string, Measurements>
export type SavedSession = { network: string; session: number; stats: Totals }
const week = 7 * 86400000
const fields = ["starts","millis","retries","exclusions","skips"] as const

function valid(s: SavedSession, now: number) {
  return s && typeof s.network === "string" && /^[a-f0-9]{24}$/.test(s.network)
    && Number.isSafeInteger(s.session) && s.session > now - week && s.session <= now
    && s.stats && typeof s.stats === "object" && Object.keys(s.stats).length <= 32
    && Object.entries(s.stats).every(([host,m]) =>
      /^rr\d{1,2}---sn-[a-z0-9-]+\.googlevideo\.com$/.test(host)
      && m && fields.every(k => Number.isSafeInteger(m[k]) && m[k] >= 0))
}

// Persist only the counters even if a future helper returns additional fields.
function counters({network, session, stats}: SavedSession): SavedSession {
  const clean: Totals = {}
  for (const [host, {starts, millis, retries, exclusions, skips}] of Object.entries(stats)) {
    clean[host] = {starts, millis, retries, exclusions, skips}
  }
  return {network, session, stats: clean}
}

// Replace a cumulative sample from the same broker instead of counting every poll.
export function updateSessions(saved: SavedSession[], status: Snapshot["youtubeStatus"], now: number) {
  const {network,session,stats} = status ?? {}
  const current = network && session && stats ? {network,session,stats} : undefined
  const keep = new Map<string, SavedSession>()
  for (const sample of current ? [...saved, current] : saved) {
    if (!valid(sample, now)) continue
    const key = sample.network + "/" + sample.session
    if (Object.keys(sample.stats).length) keep.set(key, sample)
    else keep.delete(key)
  }
  return [...keep.values()].sort((a,b) => b.session - a.session).slice(0,32).map(counters)
}

export function networkTotals(saved: SavedSession[], network: string) {
  const result: Totals = {}
  for (const item of saved) {
    if (item.network !== network) continue
    for (const [host, m] of Object.entries(item.stats)) {
      const row = result[host] ??= {starts:0, millis:0, retries:0, exclusions:0, skips:0}
      for (const key of fields) row[key] += m[key]
    }
  }
  return result
}
