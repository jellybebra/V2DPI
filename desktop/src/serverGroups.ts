import type { Group, Server } from "./types"

interface ServerGroup {
  id: string
  name: string
  rows: Server[]
  total: number
}

export function serverGroups(servers: Server[], groups: Group[] | undefined, query: string) {
  const filter = query.trim().toLowerCase()
  const matches = (text: string) => text.toLowerCase().includes(filter)
  const result: ServerGroup[] = []
  function add(id: string, name: string, servers: Server[]) {
    const rows = !filter || matches(name)
      ? servers
      : servers.filter(server => matches(server.name) || matches(server.address))
    if (rows.length) result.push({ id, name, rows, total: servers.length })
  }

  add("", "Мои серверы", servers.filter(server => !server.group && !server.groupId))
  if (groups) {
    // A server can appear under different names in several subscriptions.
    const byId = new Map(servers.map(server => [server.id, server]))
    for (const group of groups) {
      const rows: Server[] = []
      for (const row of group.rows) {
        const server = byId.get(row.id)
        if (server) rows.push({ ...server, name: row.name })
      }
      add(group.id, group.name, rows)
    }
  } else {
    const subscriptions = new Map<string, Server[]>()
    for (const server of servers) {
      const id = server.groupId ?? server.group
      if (!id) continue
      if (!subscriptions.has(id)) subscriptions.set(id, [])
      subscriptions.get(id)!.push(server)
    }
    for (const [id, rows] of subscriptions) add(id, rows[0].group ?? id, rows)
  }
  return result
}
