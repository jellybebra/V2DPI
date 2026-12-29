import test from "node:test"
import assert from "node:assert/strict"
import { youtubeRules } from "../src/youtubeRules.ts"
import dns from "../../profiles/dns.json" with { type: "json" }

const summarize = rules => youtubeRules(JSON.stringify({routing:{rules}, youtubeStartupRetry:true}))

test("Blocked YouTube probes must not also appear as reachable via the relay", () => {
  const probes = dns.youtubeCaches.domain.map(host => host.replace(".googlevideo.com", ".c.youtube.com"))
  const backup = dns.youtubeBackupTcp.domain
  const blocked = dns.youtubeCaches.domain.filter(host => !backup.includes(host))
  const {groups,retry} = summarize([
    {domain:probes,action:"reject",port:443},
    {domain:blocked,action:"reject",port:443},
    {domain:[...dns.youtubeRegionalTcp.domain,...backup],network:"tcp",port:443,outbound:"dpi"},
    {domain:backup,network:"udp",action:"reject",port:443},
    {domain_regex:["^rr[^.]*---sn-(" + dns.youtubeGroups.groups.join("|") + ")\\.googlevideo\\.com$"],action:"reject",port:443},
  ])
  assert.equal(retry,true)
  const counts = groups.map(([,names]) => names.length)
  assert.deepEqual(counts,[37,36,6,1])
  assert.ok(groups[2][1].includes("rr5---sn-gvnuxaxjvh-3ggz.googlevideo.com"))
  assert.ok(!groups[2][1].includes("rr4---sn-gvnuxaxjvh-3ggz.googlevideo.com"))
  assert.ok(groups[0][1].includes("rr4---sn-aj5go5-53.c.youtube.com"))
  assert.ok(!groups[1][1].includes("rr4---sn-aj5go5-53.googlevideo.com"))
  assert.ok(groups[2][1].includes("rr4---sn-aj5go5-53.googlevideo.com"))
  assert.ok(groups[0][1].includes("rr4---sn-aj5goc-5j.c.youtube.com"))
  assert.ok(groups[1][1].includes("rr3---sn-5go7yner.googlevideo.com"))
})

test("Older profiles show a relay only for probes without an earlier rejection", () => {
  const blocked = "rr4---sn-aj5goc-5j.c.youtube.com"
  const other = "rr1---sn-aj5goc-5j.c.youtube.com"
  const {groups} = summarize([
    {domain:[blocked],action:"reject",port:443},
    {domain:[blocked,other],outbound:"dpi",port:443,override_address:"edge.googlevideo.com"},
  ])
  assert.deepEqual(groups.map(([,names]) => names),[[blocked],[other]])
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
