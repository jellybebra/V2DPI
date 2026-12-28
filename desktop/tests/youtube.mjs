import test from "node:test"
import assert from "node:assert/strict"
import { youtubeRules } from "../src/youtubeRules.ts"
import dns from "../../profiles/dns.json" with { type: "json" }
import services from "../../profiles/services.json" with { type: "json" }

const summarize = rules => youtubeRules(JSON.stringify({routing:{rules}, youtubeStartupRetry:true}))

test("Blocked YouTube probes must not also appear as reachable via the relay", () => {
  const probes = dns.youtubeCaches.domain.map(host => host.replace(".googlevideo.com", ".c.youtube.com"))
  const {groups,retry} = summarize([
    {domain:probes,action:"reject",port:443},
    {domain:dns.youtubeCaches.domain,action:"reject",port:443},
    {domain:dns.youtubeRegionalTcp.domain,network:"tcp",port:443,outbound:"dpi"},
    {domain_regex:["^rr[^.]*---sn-(" + dns.youtubeGroups.groups.join("|") + ")\\.googlevideo\\.com$"],action:"reject",port:443},
    services.youtubeRelay,
  ])
  assert.equal(retry,true)
  const counts = groups.map(([,names]) => names.length)
  assert.deepEqual(counts,[20,20,4,1,2])
  assert.ok(groups.at(-1)[1].every(host => !probes.includes(host)))
})

test("Only explicit TCP video rules count, including single hosts", () => {
  const host = dns.youtubeRegionalTcp.domain[0]
  assert.deepEqual(summarize([
    {domain:host,network:"udp",action:"reject",port:443},
    {domain:host,network:"tcp",outbound:"dpi",port:443},
    {domain:host,action:"reject",port:443},
  ]).groups, [["TCP через DPI",[host]]])
  assert.deepEqual(youtubeRules("{}"),{groups:[],retry:false})
})
