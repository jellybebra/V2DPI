import assert from "node:assert/strict"
import test from "node:test"
import { withProtonRoute, withoutProton } from "../src/proton.ts"

const initial = {
  youtube: "zapret", discord: "zapret", telegram: "ws", meta: "zapret", twitter: "zapret",
  rkn: { withZapret: "zapret", withoutZapret: "auto" }, ru: "direct", remaining: "direct",
}

test("Either RKN group can keep Proton active without changing ChatGPT or the other group", () => {
  for (const key of ["withZapret", "withoutZapret"]) {
    const rkn = { ...initial.rkn, [key]: "proton" }
    const enabled = withProtonRoute(initial, { rkn })
    assert.equal(enabled.wireguardVia, "warp")
    assert.equal(enabled.chatgpt, "vless")
    assert.deepEqual(withProtonRoute(enabled, { discord: "warp" }).rkn, rkn)
    assert.deepEqual(withProtonRoute(enabled, { rkn: initial.rkn }), initial)
    const removed = withoutProton(enabled)
    assert.deepEqual(removed, { ...initial, rkn: { ...initial.rkn, [key]: "vless" } })
    assert.equal(enabled.rkn[key], "proton")
  }
})

test("Removing the Proton configuration resets both selected RKN routes", () => {
  const both = withProtonRoute(initial, { rkn: { withZapret: "proton", withoutZapret: "proton" } })
  const one = withProtonRoute(both, { rkn: { ...both.rkn, withoutZapret: "warp" } })
  assert.equal(one.wireguardVia, "warp")
  assert.deepEqual(withoutProton(both).rkn, { withZapret: "vless", withoutZapret: "vless" })
})
