import assert from "node:assert/strict"
import test from "node:test"
import { previewAction, previewFinderOptions } from "../src/preview.ts"

test("Automatic selection follows priority only while connected and survives a server removal", () => {
  const initial = {
    servers: [{ id: "one" }, { id: "two" }, { id: "three" }],
    priority: ["one", "two", "three"],
    selectedProfile: "builtin", enabled: true, selectedServer: "three", auto: false, finder: {},
  }
  const auto = previewAction(initial, { type: "setAuto", enabled: true })
  assert.equal(auto.selectedServer, "one")
  const reordered = previewAction(auto, { type: "setPriority", ids: ["two", "three", "one"] })
  assert.equal(reordered.selectedServer, "two")
  const off = previewAction(reordered, { type: "toggle" })
  assert.equal(off.selectedServer, null)
  const removed = previewAction(off, { type: "removeServer", id: "two" })
  assert.deepEqual(removed.priority, ["three", "one"])
  const on = previewAction(removed, { type: "toggle" })
  assert.equal(on.selectedServer, "three")
  const manual = previewAction(on, { type: "selectServer", id: "one" })
  assert.equal(manual.auto, false)
  assert.equal(manual.selectedServer, "one")
})

test("Adding, deleting and re-adding a search result keeps the list and priority in sync", () => {
  const initial = {
    servers: [], priority: [], selectedServer: null, auto: false,
    finder: { results: [{ id: "found", name: "Test", saved: false }] },
  }
  const add = { type: "addFound", id: "found" }
  const added = previewAction(initial, add)
  assert.equal(added.selectedServer, "found")
  assert.equal(added.finder.results[0].saved, true)
  assert.deepEqual(added.priority, ["found"])
  const removed = previewAction(added, { type: "removeServer", id: "found" })
  assert.equal(removed.finder.results[0].saved, false)
  assert.deepEqual(removed.servers, [])
  assert.deepEqual(previewAction(removed, add), added)
})

test("Blank or disabled sources do not enable search", () => {
  const options = previewFinderOptions()
  const hasSources = sourceText => previewAction({ finder: {} }, {
    type: "saveFinderOptions", options: { ...options, sourceText },
  }).finder.hasSources
  assert.equal(hasSources("  \n  # https://example.com/sub\r\n"), false)
  assert.equal(hasSources("# disabled\nhttps://example.com/sub"), true)
})
