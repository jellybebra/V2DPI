type Rule = {
  domain?: string[] | string
  domain_regex?: string[] | string
  action?: string
  outbound?: string
  network?: string
  port?: number
  override_address?: string
}

const names = (v: Rule["domain"]) => Array.isArray(v) ? v : v ? [v] : []

// Display the explicit 443 rules in priority order. Do not execute user regexes.
export function youtubeRules(json: string) {
  const doc = JSON.parse(json)
  const rules: Rule[] = doc.routing?.rules ?? []
  const groups = new Map<string, string[]>()
  const seen = new Set<string>()
  function add(label: string, value: string) {
    const list = groups.get(label) ?? []
    list.push(value)
    groups.set(label, list)
  }
  for (const r of rules) {
    if (r.port !== 443 || (r.network && r.network !== "tcp")) continue
    for (const host of names(r.domain)) {
      if (seen.has(host)) continue
      if (host.endsWith(".googlevideo.com")) {
        if (r.action === "reject") add("Заблокированные видеосерверы", host)
        else if (r.outbound === "dpi") add("TCP через DPI", host)
      } else if (host.endsWith(".c.youtube.com")) {
        if (r.action === "reject") add("Отклонённые проверки доступности", host)
        else if (r.override_address?.endsWith(".googlevideo.com"))
          add("Проверки через " + r.override_address, host)
      }
      if (r.action === "reject" || r.outbound) seen.add(host)
    }
    if (r.action === "reject") {
      for (const mask of names(r.domain_regex)) {
        if (mask.includes("googlevideo")) add("Маски блокировки", mask)
      }
    }
  }
  return {groups: [...groups], retry: doc.youtubeStartupRetry === true}
}
