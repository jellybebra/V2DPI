import type { Server } from "./types"

export function orderByLatency(ids: readonly string[], servers: ReadonlyMap<string, Server>) {
  function latency(id: string) {
    const server = servers.get(id)
    return server?.probe ? null : server?.latency
  }
  // Keep the user's order for equal measurements and for all unmeasured servers.
  return [...ids].sort((a, b) => {
    const left = latency(a)
    const right = latency(b)
    if (left == null) return right == null ? 0 : 1
    return right == null ? -1 : left - right
  })
}
