import test from "node:test"
import assert from "node:assert/strict"
import { domainOf, mergeRules, parseRules } from "../src/siteRules.ts"

test("Only a public host, never a path, secret or address", () => {
  assert.equal(domainOf(" https://API.Example.org:8443/path?token=secret "), "api.example.org")
  assert.equal(domainOf("пример.рф."), "xn--e1afmkfd.xn--p1ai")
  for (const bad of ["localhost", "localhost.local", "10.0.0.1", "127.1", "0x7f000001", "[::1]", "a..b", "foo.local", "a@b.org", "*.test.com", "ssh://foo.org", "foo.home.arpa"]) {
    assert.throws(() => domainOf(bad), bad)
  }
})

test("Import replaces only matching selectors and preserves unrelated and narrow rules", () => {
  const base = { domain: "example.org", outbound: "direct" }
  const api = { domain: "api.example.org", outbound: "vless" }
  const tls = { ...base, network: "tcp", port: 443 }
  const update = { ...base, outbound: "warp" }
  const incoming = parseRules(JSON.stringify({myRules: [update, tls]}), true)
  assert.deepEqual(mergeRules([api, base], incoming), [api, update, tls])
  assert.throws(() => parseRules(JSON.stringify({myRules: [api]}), false))
  assert.throws(() => mergeRules([tls], [{...base, outbound: "zapret", strategy: "1234567890123456"}]))
})

test("Reject a partial or ambiguous import as a whole", () => {
  const base = { domain: "example.org", outbound: "direct" }
  for (const rule of [base, {...base, port: -1}, {...base, field: "x"}, {...base, outbound: "zapret"},
    {...base, domain: "https://example.net/private"}, {...base, network: "icmp"}]) {
    assert.throws(() => parseRules(JSON.stringify({myRules: [base, rule]}), true))
  }
})

test("Only a rules patch can be imported, never a profile or mixed document", () => {
  const myRules = [{ domain: "example.org", outbound: "warp" }]
  const current = [{ domain: "example.org", outbound: "direct" }]
  const profile = { routing: { rules: [], final: "vless" }, dns: {}, name: "test" }
  for (const data of [profile, { ...profile, myRules }, { myRules, rules: [] }, { myRules: [] }]) {
    assert.throws(() => parseRules(JSON.stringify(data), true))
  }
  assert.deepEqual(mergeRules(current, parseRules(JSON.stringify({myRules}), true)), myRules)
  assert.equal(current[0].outbound, "direct")
})

test("The built-in agent example is an importable rules patch", async () => {
  const { readFile } = await import("node:fs/promises")
  const prompt = await readFile(new URL("../src-tauri/src/my_rules_prompt.txt", import.meta.url), "utf8")
  const example = prompt.split("\n").find(line => line.startsWith("{"))
  assert.equal(parseRules(example, true).length, 2)
})
