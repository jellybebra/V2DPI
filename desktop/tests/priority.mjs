import assert from "node:assert/strict"
import test from "node:test"
import { orderByLatency } from "../src/priority.ts"

test("Latency sort keeps manual tie order and leaves the original priority untouched", () => {
  const servers = new Map([
    ["ams", { latency: 32 }], ["hel", { latency: 24 }], ["fra", { latency: 24 }],
  ])
  const priority = Object.freeze(["ams", "fra", "hel"])
  assert.deepEqual(orderByLatency(priority, servers), ["fra", "hel", "ams"])
})

test("Missing, failed and pending measurements follow measured servers in their draft order", () => {
  const servers = new Map([
    ["new", { latency: null }], ["failed", { probe: "failed" }],
    ["checking", { probe: "checking", latency: 8 }], ["ok", { latency: 42 }],
  ])
  const priority = ["checking", "new", "ok", "failed", "missing"]
  assert.deepEqual(orderByLatency(priority, servers), ["ok", "checking", "new", "failed", "missing"])
})
