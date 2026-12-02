import { useEffect, useRef, useState } from "react"
import { invoke, isTauri } from "@tauri-apps/api/core"
import { ChevronDown, Download, FolderOpen } from "lucide-react"
import { Button } from "@/components/ui/button"
import { FieldError } from "@/components/ui/field"
import { Textarea } from "@/components/ui/textarea"
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"

const maxFileSize = 2 * 1024 * 1024

export function getPreviewProfileDocument(name: string) {
  return JSON.stringify(
    {
      name: name || "Новый профиль",
      fastRetry: false,
      routing: { rules: [], final: "direct" },
      dns: { servers: [{ type: "local", tag: "local" }], final: "local" },
      dpiArguments: [],
      lists: {},
    },
    null,
    2,
  )
}

interface EditorProps {
  id: string
  name: string
  mode: "native" | "preview"
  initialPreviewDocument?: string
  error?: string
  clearError?: () => void
  onSave: (id: string, document: string) => Promise<boolean>
  onClose: () => void
}

export default function ProfileEditor(props: EditorProps) {
  const { id, mode, onClose, onSave } = props
  const initialPreview = useRef(props.initialPreviewDocument ?? getPreviewProfileDocument(props.name))
  const [original, setOriginal] = useState<string | null>(null)
  const [draft, setDraft] = useState("")
  const [problem, setProblem] = useState("")
  const [working, setWorking] = useState(false)
  const [discard, setDiscard] = useState(false)
  const fileInput = useRef<HTMLInputElement>(null)

  useEffect(() => {
    let closed = false
    const load =
      mode === "native" ? invoke<string>("profile_document", { id }) : Promise.resolve(initialPreview.current)
    load
      .then((document) => {
        if (!closed) {
          setOriginal(document)
          setDraft(document)
        }
      })
      .catch((e) => {
        if (!closed) setProblem(String(e))
      })
    return () => {
      closed = true
    }
  }, [id, mode])

  function change(text: string) {
    setDraft(text.replace(/^\uFEFF/, ""))
    setProblem("")
    props.clearError?.()
    setDiscard(false)
  }
  function close() {
    if (working) return
    if (original !== null && draft !== original) setDiscard(true)
    else onClose()
  }
  async function importFile(file?: File) {
    setWorking(true)
    try {
      if (file && file.size > maxFileSize) throw Error("Размер файла превышает 2 МиБ.")
      const text = file
        ? new TextDecoder("utf-8", { fatal: true }).decode(await file.arrayBuffer())
        : await invoke<string | null>("import_profile_file")
      if (text !== null) change(text)
    } catch (e) {
      setProblem(e instanceof Error ? e.message : String(e))
    } finally {
      setWorking(false)
    }
  }
  async function exportFile() {
    setWorking(true)
    try {
      const file = new Blob([draft], { type: "application/json;charset=utf-8" })
      if (file.size > maxFileSize) throw Error("Размер документа превышает 2 МиБ.")
      if (isTauri()) await invoke("export_profile_file", { json: draft })
      else {
        const url = URL.createObjectURL(file)
        const link = document.createElement("a")
        link.download = "v2dpi-profile.json"
        link.href = url
        link.click()
        window.setTimeout(() => URL.revokeObjectURL(url), 1000)
      }
    } catch (e) {
      setProblem(e instanceof Error ? e.message : String(e))
    } finally {
      setWorking(false)
    }
  }
  async function save() {
    if (working || original === null) return
    setWorking(true)
    setProblem("")
    try {
      if (new Blob([draft]).size > maxFileSize) throw Error("Размер документа превышает 2 МиБ.")
      const parsed = JSON.parse(draft)
      if (!parsed || typeof parsed.name !== "string" || !parsed.name.trim())
        throw Error("Укажите название в поле name.")
      if (await onSave(id, draft)) onClose()
    } catch (e) {
      setProblem(e instanceof Error ? e.message : String(e))
    } finally {
      setWorking(false)
    }
  }

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close()
      }}
    >
      <DialogContent className="management-dialog editor-dialog" aria-describedby={undefined}>
        <DialogHeader>
          <DialogTitle>{id ? props.name : "Новый профиль"}</DialogTitle>
        </DialogHeader>
        <div className="dialog-body">
          {original === null && !problem && <p role="status">Загрузка профиля…</p>}
          {original !== null && (
            <Textarea
              aria-label="JSON конфигурации"
              aria-invalid={Boolean(problem || props.error)}
              aria-describedby={problem || props.error ? "profile-error" : undefined}
              className="field-sizing-fixed h-[45vh] min-h-24 resize-none bg-muted/35 font-mono text-sm leading-6"
              spellCheck={false}
              autoCorrect="off"
              autoCapitalize="off"
              wrap="off"
              readOnly={working}
              value={draft}
              onChange={(event) => change(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                  event.preventDefault()
                  void save()
                }
              }}
            />
          )}
          {(problem || props.error) && <FieldError id="profile-error">{problem || props.error}</FieldError>}
        </div>
        <input
          ref={fileInput}
          type="file"
          accept=".json,application/json"
          hidden
          onChange={(event) => {
            const file = event.target.files?.[0]
            if (file) void importFile(file)
            event.target.value = ""
          }}
        />
        <DialogFooter className="sm:justify-between">
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="outline" disabled={working || original === null}>
                Файл
                <ChevronDown />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="start">
              <DropdownMenuItem
                onSelect={() => {
                  if (isTauri()) void importFile()
                  else fileInput.current?.click()
                }}
              >
                <FolderOpen />
                Открыть файл…
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => void exportFile()}>
                <Download />
                Сохранить в файл…
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
          <div className="flex justify-end gap-2">
            <Button variant="outline" disabled={working} onClick={close}>
              Отмена
            </Button>
            <Button disabled={working || original === null} onClick={() => void save()}>
              {working ? "Подождите…" : "Сохранить"}
            </Button>
          </div>
        </DialogFooter>
        <Dialog open={discard} onOpenChange={setDiscard}>
          <DialogContent className="management-dialog compact-dialog">
            <DialogHeader>
              <DialogTitle>Закрыть без сохранения?</DialogTitle>
              <DialogDescription>Изменения в профиле будут потеряны.</DialogDescription>
            </DialogHeader>
            <DialogFooter>
              <Button variant="outline" onClick={() => setDiscard(false)}>Продолжить редактирование</Button>
              <Button onClick={onClose}>Закрыть</Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      </DialogContent>
    </Dialog>
  )
}
