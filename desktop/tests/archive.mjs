import test from "node:test"
import assert from "node:assert/strict"
import { networkTotals, updateSessions } from "../src/cacheArchive.ts"

const now = Date.now()
const host = "rr1---sn-hxb54vo-3gg6.googlevideo.com"
const network = "0123456789abcdef01234567"
const stats = { [host]:{starts:3, millis:600, retries:2, exclusions:1, skips:1} }
const live = { stats, network, session:now-1000, events:[{host,kind:"traffic"}], recent:{[host]:2} }
test("cumulative samples replace the previous poll without storing events or decisions", () => {
  const saved = updateSessions([],live,now)
  assert.deepEqual(updateSessions(saved,live,now), [{network,session:live.session,stats}])
  assert.deepEqual(updateSessions(saved,{...live, stats:{}},now), [])
  assert.deepEqual(updateSessions([], {...live,network:null},now), [])
})
test("aggregate each network separately, including sessions after reconnect", () => {
  const other = "abcdef0123456789abcdef01"
  const saved = updateSessions([live, {...live,network:other}], {...live,session:now},now)
  assert.deepEqual(networkTotals(saved,other),stats)
  assert.deepEqual(networkTotals(saved,network)[host], {starts:6,millis:1200,retries:4,exclusions:2,skips:2})
})
test("discard old, invalid and excessive sessions", () => {
  const saved = Array.from({length:50},(_,i)=>({...live, session:now-i}))
  assert.equal(updateSessions(saved,null,now).length,32)
  assert.deepEqual(updateSessions([null, {}, live,{...live,stats:{"example.org":stats[host]}}],null,now+7*86400000),[])
  assert.deepEqual(updateSessions([], {...live,stats:{"example.org":stats[host]}},now),[])
})

test("drop extra fields from saved sessions and count each network session once", () => {
  const extra = {...live, stats: {[host]: {...stats[host], additionalField: "ignored"}}}
  const clean = [{ network, session: live.session, stats }]
  assert.deepEqual(updateSessions([extra, extra], null, now), clean)
  assert.deepEqual(updateSessions([live], extra, now), clean)
  assert.deepEqual(updateSessions([live], {...live, stats: {[host]: {}}}, now), clean)
})
