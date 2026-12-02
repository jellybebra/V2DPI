import { useEffect, useEffectEvent, useState } from "react"
import { invoke } from "@tauri-apps/api/core"
import { previewFinderOptions } from "./preview"
import type { Act, FinderOptions } from "./types"

export function useFinderOptions(active: boolean, preview: boolean, locked: boolean, act: Act) {
  const [draft, setDraft] = useState<FinderOptions | null>(null)
  const [saved, setSaved] = useState<FinderOptions | null>(null)
  const [failed, setFailed] = useState<FinderOptions | null>(null)
  const [saving, setSaving] = useState(false)
  const [delay, setDelay] = useState(0)
  const [loadError, setLoadError] = useState("")
  const dirty = draft !== saved

  useEffect(() => {
    if (!active && !dirty) {
      setDraft(null)
      setSaved(null)
      setLoadError("")
      return
    }
    if (!active || draft || loadError) return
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
  }, [active, preview, draft, dirty, loadError])

  const persist = useEffectEvent(async (options: FinderOptions) => {
    setSaving(true)
    if (await act({ type: "saveFinderOptions", options })) setSaved(options)
    else setFailed(options)
    setSaving(false)
  })
  useEffect(() => {
    if (!draft || !dirty || saving || locked || failed === draft) return
    const timer = window.setTimeout(() => { void persist(draft) }, active ? delay : 0)
    return () => window.clearTimeout(timer)
  }, [active, draft, dirty, saving, locked, failed, delay])

  function field<K extends keyof FinderOptions>(key: K, value: FinderOptions[K]) {
    setDraft(current => current && { ...current, [key]: value })
    setFailed(null)
    setDelay(typeof value === "string" ? 350 : 0)
  }

  return {
    draft, field, dirty, saving, loadError, saveFailed: !!failed && failed === draft,
    flush: () => setDelay(0),
    retry: () => { setLoadError(""); setFailed(null); setDelay(0) },
  }
}
