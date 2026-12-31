import assert from "node:assert/strict"
import test from "node:test"
import { serverGroups } from "../src/serverGroups.ts"

const manual = { id: "local", name: "Дом", address: "ams.example:443" }
const first = { id: "a", name: "Берлин", address: "ber.example:443", group: "EU", groupId: "feed" }
const second = { id: "b", name: "Париж", address: "par.example:8443", group: "EU", groupId: "feed" }
const servers = [first, manual, second]

test("Saved server filter matches visible names, addresses and subscriptions without reordering", () => {
  const catalog = query => serverGroups(servers, undefined, query)
  assert.deepEqual(catalog("  "), [
    { id: "", name: "Мои серверы", rows: [manual], total: 1 },
    { id: "feed", name: "EU", rows: [first, second], total: 2 },
  ])
  assert.deepEqual(catalog("  ПаРИж "), [{ id: "feed", name: "EU", rows: [second], total: 2 }])
  assert.deepEqual(catalog("BER.")[0].rows, [first])
  assert.deepEqual(catalog("eu")[0].rows, [first, second])
  assert.deepEqual(catalog("feed"), [])
  assert.deepEqual(catalog("ДОМ")[0].rows, [manual])
})

test("Shared servers use each subscription's own name and order", () => {
  const groups = [
    { id: "feed", name: "EU", rows: [second, first] },
    { id: "alt", name: "Office", rows: [{ id: "a", name: "Рабочий" }] },
  ]
  const all = serverGroups(servers, groups, "")
  assert.deepEqual(all[1].rows, [second, first])
  const matches = serverGroups(servers, groups, "рабочий")
  assert.deepEqual(matches, [
    { id: "alt", name: "Office", rows: [{ ...first, name: "Рабочий" }], total: 1 },
  ])
  assert.equal(first.name, "Берлин")
  assert.equal(serverGroups(servers, groups, ":443").length, 3)
})
