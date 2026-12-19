import { useCallback, useEffect, useRef, useState } from "react"
import { invoke, isTauri } from "@tauri-apps/api/core"
import { listen } from "@tauri-apps/api/event"
import { originalServer } from "./proton"
import { advancePreviewUpdate, createPreview, previewAction, previewRoutes } from "./preview"
import type { Action, Page, Snapshot } from "./types"

export function useDesktop() {
  const [page, setPage] = useState<Page>("servers")
  const [mode, setMode] = useState<"preview" | "native">("preview")
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null)
  const [error, setError] = useState("")
  const [pendingAction, setPendingAction] = useState<Action["type"] | null>(null)
  const [attempt, setAttempt] = useState(0)
  const locked = useRef(false)
  const revision = useRef(0)
  useEffect(() => {
    let closed = false
    let unsubscribe: (() => void) | undefined
    let timer: ReturnType<typeof setTimeout>
    async function start() {
      if (isTauri()) {
        const stop = await listen<Page>("navigate", (event) => setPage(event.payload))
        if (closed) {
          stop()
          return
        }
        unsubscribe = stop
        const info = await invoke<{ mode: "native" | "preview"; page: Page }>("startup")
        if (closed) return
        setMode(info.mode)
        setPage(info.page)
        if (info.mode === "native") {
          let loaded = false
          async function refresh() {
            const startRevision = revision.current
            if (!locked.current && (!loaded || !document.hidden)) {
              try {
                const state = await invoke<Snapshot>("snapshot")
                if (!closed && revision.current === startRevision) {
                  setSnapshot(state)
                  loaded = true
                }
              } catch (e) {
                if (!closed) setError(String(e))
              }
            }
            if (!closed) timer = setTimeout(refresh, 800)
          }
          await refresh()
          return
        }
      }
      const preview = await createPreview()
      if (!closed) setSnapshot(preview)
    }
    start().catch((e) => {
      if (!closed) setError(String(e))
    })
    return () => {
      closed = true
      unsubscribe?.()
      clearTimeout(timer)
    }
  }, [attempt])
  const previewUpdateRunning = mode === "preview" && !!snapshot?.update?.phase
  useEffect(() => {
    if (!previewUpdateRunning) return
    const timer = setInterval(() => setSnapshot(s => s && advancePreviewUpdate(s)), 600)
    return () => clearInterval(timer)
  }, [previewUpdateRunning])
  useEffect(() => {
    if (mode !== "preview" || !snapshot?.finder.running) return
    const timer = setInterval(
      () =>
        setSnapshot((s) => {
          if (!s?.finder.running) return s
          const tested = s.finder.tested + 1
          const running = tested < s.finder.candidates
          const id = "test-" + tested
          const result = {
            id,
            name: "Тестовый сервер " + tested,
            detail: id + ".example.com",
            saved: s.servers.some((x) => x.id === id),
          }
          return {
            ...s,
            finder: {
              ...s.finder,
              results: [...(s.finder.results ?? []), result],
              tested,
              found: tested,
              running,
              phase: running ? "Проверка · Тестовый сервер " + (tested + 1) : "Поиск завершён",
            },
          }
        }),
      700
    )
    return () => clearInterval(timer)
  }, [mode, snapshot?.finder.running])
  const act = useCallback(
    async (action: Action) => {
      if (locked.current || !snapshot) return false
      locked.current = true
      ++revision.current
      setPendingAction(action.type)
      setError("")
      if (action.type === "refreshGroup") {
        setSnapshot({
          ...snapshot,
          refreshingGroup: action.id,
          refreshedUntil: { ...snapshot.refreshedUntil, [action.id]: 0 },
        })
      }
      try {
        if (mode === "preview" && action.type === "configureProfile") {
          const next = await previewRoutes(snapshot, action.routes)
          if (action.removeProton) next.proton = null
          if (action.proton) next.proton = {
            original: action.proton.source ? originalServer(action.proton.source) : snapshot.proton?.original,
            selected: action.proton.server?.name,
          }
          setSnapshot(next)
          return true
        }
        if (mode === "preview" && action.type === "refreshGroup") {
          await new Promise((resolve) => setTimeout(resolve, 350))
          setSnapshot(current => current && previewAction(current, action))
          return true
        }
        const next =
          mode === "native"
            ? await invoke<Snapshot>("action", { payload: action })
            : previewAction(snapshot, action)
        setSnapshot(next)
        return true
      } catch (e) {
        if (action.type === "refreshGroup") {
          setSnapshot((s) => s && { ...s, refreshingGroup: null })
        }
        setError(e instanceof Error ? e.message : String(e))
        return false
      } finally {
        locked.current = false
        setPendingAction(null)
      }
    },
    [mode, snapshot]
  )
  return {
    page,
    setPage,
    mode,
    snapshot,
    act,
    pending: pendingAction !== null,
    reordering: pendingAction === "reorderServers" || pendingAction === "reorderProfiles",
    error,
    clearError: () => setError(""),
    retry: () => {
      setError("")
      setAttempt((n) => n + 1)
    },
  }
}
