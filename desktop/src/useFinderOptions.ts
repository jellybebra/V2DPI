import { useEffect, useEffectEvent, useState } from "react"
import { invoke } from "@tauri-apps/api/core"
import { getCurrentWindow } from "@tauri-apps/api/window"
import { previewFinderOptions } from "./preview"
import type { Act, FinderOptions } from "./types"

export function useFinderOptions(ready: boolean, active: boolean, preview: boolean, locked: boolean, act: Act) {
  const [draft, setDraft] = useState<FinderOptions | null>(null)
  const [saved, setSaved] = useState<FinderOptions | null>(null)
  const [failed, setFailed] = useState<FinderOptions | null>(null)
  const [saving, setSaving] = useState(false)
  const [delay, setDelay] = useState(0)
  const [loadError, setLoadError] = useState("")
  const [closing, setClosing] = useState<"flush" | "confirm" | "discard" | null>(null)
  const [closeError, setCloseError] = useState("")
  const dirty = draft !== saved
  const saveFailed = !!failed && failed === draft

  // On Windows closing the window terminates the WebView, including any pending saves.
  useEffect(() => {
    if (preview || !navigator.platform.startsWith("Win")) return
    const listener = getCurrentWindow().onCloseRequested(event => {
      event.preventDefault()
      setCloseError("")
      setClosing(current => current ?? "flush")
    }).catch(error => setCloseError(String(error)))
    return () => { void listener.then(stop => stop?.()) }
  }, [preview])

  useEffect(() => {
    if (closing !== "discard" && !(closing === "flush" && !dirty)) return
    void getCurrentWindow().destroy().catch(error => {
      setClosing(null)
      setCloseError(String(error))
    })
  }, [closing, dirty])

  useEffect(() => {
    if (!ready || draft || loadError) return
    let cancelled = false
    const load = preview ? Promise.resolve(previewFinderOptions()) : invoke<FinderOptions>("finder_options")
    load.then(options => {
      if (!cancelled) {
        setDraft(options)
        setSaved(options)
      }
    }).catch(error => {
      if (!cancelled) setLoadError(String(error))
    })
    return () => { cancelled = true }
  }, [ready, preview, draft, loadError])

  const persist = useEffectEvent(async (options: FinderOptions) => {
    setSaving(true)
    if (await act({ type: "saveFinderOptions", options })) setSaved(options)
    else setFailed(options)
    setSaving(false)
  })
  useEffect(() => {
    if (!draft || !dirty || saving || closing === "confirm" || closing === "discard") return
    if (locked || saveFailed) {
      if (closing) setClosing("confirm")
      return
    }
    // Saving an older draft leaves dirty set, so closing will also flush the newest edit.
    const timer = window.setTimeout(() => { void persist(draft) }, active && !closing ? delay : 0)
    return () => window.clearTimeout(timer)
  }, [active, draft, dirty, saving, locked, saveFailed, delay, closing])

  function field<K extends keyof FinderOptions>(key: K, value: FinderOptions[K]) {
    setDraft(current => current && { ...current, [key]: value })
    setFailed(null)
    setDelay(typeof value === "string" ? 350 : 0)
  }

  return {
    draft, field, dirty, saving, loadError, saveFailed, closeError,
    closing: !!closing,
    confirmClose: closing === "confirm",
    cancelClose: () => setClosing(null),
    discardAndClose: () => setClosing("discard"),
    flush: () => setDelay(0),
    retry: () => { setLoadError(""); setFailed(null); setDelay(0) },
  }
}
