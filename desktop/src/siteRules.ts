import type { SiteRule } from "./types"

export function domainOf(value: string) {
  const input = value.trim()
  const invalid = Error("Укажите домен или ссылку на сайт")
  if (!input || /^\//.test(input) || /[\s\\]/.test(input) || /^[a-z]+:\/\//i.test(input) && !/^https?:/i.test(input)) throw invalid
  let url: URL
  try { url = new URL(/^https?:\/\//i.test(input) ? input : "https://" + input) }
  catch { throw invalid }
  const host = url.hostname.replace(/\.$/, "")
  if (url.username || url.password || host.length > 253 || !host.includes(".") ||
      /(?:^|\.)(?:\d+|local|localhost|internal|lan|home\.arpa|onion)$/.test(host) ||
      !host.split(".").every(label => /^[a-z\d](?:[a-z\d-]{0,61}[a-z\d])?$/.test(label))) throw invalid
  return host
}

export const ruleId = (rule: SiteRule) => [rule.domain, rule.port, rule.network].join(":")

export function mergeRules(current: SiteRule[], incoming: SiteRule[]) {
  const next = new Map(current.map(rule => [ruleId(rule), rule]))
  for (const rule of incoming) next.set(ruleId(rule), rule)
  const rules = Array.from(next.values())
  if (rules.length > 256) throw Error("Допускается до 256 правил")
  if (rules.some(r => r.outbound === "zapret" && rules.some(s => s.domain === r.domain && s !== r)))
    throw Error("Уберите правила для отдельных портов этого домена перед подбором обхода")
  return rules
}

export function parseRules(text: string, canVless: boolean): SiteRule[] {
  const invalid = Error("Ожидается список правил в формате myRules")
  let data
  try { data = JSON.parse(text) } catch { throw invalid }
  if (data && typeof data === "object" && Object.keys(data).some(key => key !== "myRules")) {
    throw Error("Для «Моих правил» нужен JSON только с полем myRules")
  }
  if (!Array.isArray(data?.myRules) || !data.myRules.length || data.myRules.length > 256) throw invalid
  const seen = new Set<string>()
  return data.myRules.map((item: SiteRule) => {
    if (!item || typeof item.domain !== "string" ||
      Object.keys(item).some(k => !["domain","outbound","port","network","strategy"].includes(k)) ||
      !["direct","warp","vless","zapret"].includes(item.outbound) ||
      (item.port !== undefined && (!Number.isInteger(item.port) || item.port < 1 || item.port > 65535)) ||
      (item.network !== undefined && !["tcp","udp"].includes(item.network)) ||
      (item.outbound === "zapret"
        ? item.port || item.network || typeof item.strategy !== "string" || !/^[a-f0-9]{16}$/.test(item.strategy)
        : item.strategy !== undefined)) throw invalid
    if (!canVless && item.outbound === "vless") throw Error("Сначала выберите сервер VLESS")
    const rule = { ...item, domain: domainOf(item.domain) }
    if (item.domain !== rule.domain) throw Error("В JSON укажите только домен в нижнем регистре ASCII")
    if (seen.has(ruleId(rule))) throw Error("Повтор правила для " + item.domain)
    seen.add(ruleId(rule))
    return rule
  })
}
