import { useEffect, useRef, useState } from "react"
import { invoke, isTauri } from "@tauri-apps/api/core"
import { FolderOpen } from "lucide-react"
import { Button } from "./components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "./components/ui/dialog"
import { FieldError } from "./components/ui/field"
import { availableProfileName } from "./preview"
import { maxFileSize, readProfileFile } from "./profileFiles"
import type { Profile, ScreenProps } from "./types"

function parseProfile(text: string) {
  if (new Blob([text]).size > maxFileSize) throw Error("Размер профиля превышает 2 МиБ.")
  const raw = text
    .trim()
    .replace(/^(?:\x60{3}|~~~)(?:json)?\s*\n([\s\S]*?)\n?(?:\x60{3}|~~~)$/i, "$1")
  let doc
  try {
    doc = JSON.parse(raw)
  } catch {
    throw Error("Не удалось прочитать JSON профиля.")
  }
  if (
    !doc ||
    typeof doc.name !== "string" ||
    !doc.name.trim() ||
    !doc.routing ||
    !doc.dns ||
    !Array.isArray(doc.dpiArguments)
  )
    throw Error("Выберите JSON-файл профиля V2DPI.")
  return doc as Record<string, unknown> & { name: string }
}

export interface ImportRequest {
  source?: string | File
  target?: Profile
  error?: string
}

export function ProfileImport({
  request,
  onClose,
  state,
  locked,
  act,
  error,
  clearError,
}: ScreenProps & {
  request: ImportRequest
  onClose: () => void
  error: string
  clearError: () => void
}) {
  const [profile, setProfile] = useState<ReturnType<typeof parseProfile> | null>(null)
  const [problem, setProblem] = useState("")
  const [reading, setReading] = useState(false)
  const input = useRef<HTMLInputElement>(null)
  const target = request.target
  const name =
    target?.name ?? (profile && availableProfileName(state.profiles, profile.name.trim()))
  const busy = locked || reading

  function failed(e: unknown) {
    setProfile(null)
    setProblem(e instanceof Error ? e.message : String(e))
  }

  useEffect(() => {
    let closed = false
    setProblem(request.error ?? "")
    setProfile(null)
    setReading(false)
    const source = request.source
    if (source === undefined) return
    setReading(true)
    const load = typeof source === "string" ? Promise.resolve(source) : readProfileFile(source)
    load
      .then(parseProfile)
      .then((doc) => {
        if (!closed) setProfile(doc)
      })
      .catch((e) => {
        if (!closed) failed(e)
      })
      .finally(() => {
        if (!closed) setReading(false)
      })
    return () => {
      closed = true
    }
  }, [request])

  async function pick(file?: File) {
    clearError()
    setProblem("")
    setReading(true)
    try {
      const json = file
        ? await readProfileFile(file)
        : await invoke<string | null>("import_profile_file")
      if (json !== null) setProfile(parseProfile(json))
    } catch (e) {
      failed(e)
    } finally {
      setReading(false)
    }
  }
  function chooseFile() {
    if (isTauri()) void pick()
    else input.current?.click()
  }
  async function save() {
    if (busy || !profile || !name) return
    const json = JSON.stringify({ ...profile, name })
    const ok = await act({ type: "importProfile", id: target?.id, json })
    if (ok) onClose()
  }

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !busy) onClose()
      }}
    >
      <DialogContent
        data-profile-import=""
        aria-busy={busy}
        className="management-dialog compact-dialog"
        aria-describedby={undefined}
      >
        <DialogHeader>
          <DialogTitle>
            {target ? "Заменить «" + target.name + "»" : "Добавить профиль"}
          </DialogTitle>
        </DialogHeader>
        <div className="dialog-body">
          {profile ? (
            <>
              <div className="break-words font-medium">{profile.name}</div>
              {name !== profile.name && (
                <p className="text-sm text-muted-foreground">Будет сохранён как «{name}».</p>
              )}
              {target && state.enabled && target.id === state.selectedProfile && (
                <p className="text-sm text-muted-foreground">
                  После замены V2DPI переподключится с этим профилем.
                </p>
              )}
            </>
          ) : (
            <div className="grid min-h-32 place-content-center justify-items-center gap-3 rounded-lg border border-dashed p-3">
              <Button variant="outline" disabled={busy} onClick={chooseFile}>
                <FolderOpen />
                Выбрать файл…
              </Button>
              <p className="text-center text-sm text-muted-foreground">
                Перетащите JSON сюда или нажмите{" "}
                {navigator.platform.includes("Mac") ? "⌘V или Ctrl+V" : "Ctrl+V"}.
              </p>
            </div>
          )}
          {(problem || error) && <FieldError role="alert">{problem || error}</FieldError>}
          <input
            ref={input}
            hidden
            type="file"
            accept=".json,application/json"
            onChange={(e) => {
              const file = e.target.files?.[0]
              e.target.value = ""
              if (file) void pick(file)
            }}
          />
        </div>
        {profile && (
          <DialogFooter className="sm:justify-between">
            <Button variant="outline" disabled={busy} onClick={chooseFile}>
              Другой файл…
            </Button>
            <Button disabled={busy} onClick={() => void save()}>
              {target ? "Заменить" : "Добавить"}
            </Button>
          </DialogFooter>
        )}
      </DialogContent>
    </Dialog>
  )
}
