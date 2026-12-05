import { useEffect, useState } from "react"
import {
  Bot,
  ClipboardCopy,
  Copy,
  Download,
  Ellipsis,
  FileInput,
  FileSliders,
  Pencil,
  Plus,
  Trash2,
} from "lucide-react"
import { invoke, isTauri } from "@tauri-apps/api/core"
import { SortableList } from "./SortableList"
import { getPreviewProfileDocument } from "./preview"
import { copyText, saveTextFile } from "./profileFiles"
import { Button } from "./components/ui/button"
import { Input } from "./components/ui/input"
import { ItemActions } from "./components/ui/item"
import { Field, FieldError, FieldLabel } from "./components/ui/field"
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "./components/ui/dialog"
import {
  DropdownMenu,
  DropdownMenuTrigger,
  DropdownMenuContent,
  DropdownMenuItem,
} from "./components/ui/dropdown-menu"
import { CatalogSection, RowName, Tool } from "./Controls"
import type { Action, Profile, ScreenProps } from "./types"

export function Profiles({
  state: s,
  locked,
  act,
  preview,
  error,
  clearError,
  onImport,
}: ScreenProps & { error: string; clearError: () => void; onImport: (target?: Profile) => void }) {
  const [shareStatus, setShareStatus] = useState("")
  const [form, setForm] = useState<{ item: Profile; remove: boolean } | null>(null)
  const [name, setName] = useState("")
  const [checkError, setCheckError] = useState("")
  useEffect(() => {
    if (preview) return
    let active = true
    function check() {
      if (document.hidden) return
      setCheckError("")
      void invoke("action", { payload: { type: "checkProfiles" } satisfies Action }).catch((e) => {
        if (active) setCheckError(String(e))
      })
    }
    check()
    document.addEventListener("visibilitychange", check)
    return () => {
      active = false
      document.removeEventListener("visibilitychange", check)
    }
  }, [preview])
  async function share(item: Profile, mode: "agent" | "copy" | "export") {
    setShareStatus("")
    try {
      const json = preview
        ? (item.document ?? getPreviewProfileDocument(item.name))
        : await invoke<string>("profile_document", { id: item.id })
      if (mode === "agent") {
        await invoke("prepare_profile_for_agent", { json })
        setShareStatus("Скопировано. Вставьте сообщение в чат с агентом и укажите проблемный сайт.")
      } else if (mode === "copy") {
        await copyText(json)
        setShareStatus("JSON профиля скопирован")
      } else {
        await saveTextFile(json, item.name, "profile")
      }
    } catch (e) {
      setShareStatus(e instanceof Error ? e.message : String(e))
    }
  }
  const close = () => {
    clearError()
    setForm(null)
  }
  return (
    <>
      <header className="page-heading">
        <h1>Профили</h1>
        <Tool
          compact
          variant="default"
          label="Добавить"
          disabled={locked}
          onClick={() => onImport()}
        >
          <Plus />
        </Tool>
      </header>
      {[true, false].map((rec) => {
        const items = s.profiles.filter((p) => !!p.recommended === rec)
        if (!rec && !items.length) return null
        return (
          <CatalogSection key={String(rec)} title={rec ? "Рекомендуемые" : "Мои профили"}>
            {rec && s.catalogUpdate?.available && (
              <button
                type="button"
                className="catalog-update-row"
                aria-label="Обновить рекомендуемые профили"
                disabled={locked || s.catalogUpdate.busy}
                onClick={() => act({ type: "refreshProfiles" })}
              >
                <Download aria-hidden="true" />
                <span className="text-foreground">Доступно обновление профилей</span>
                <span className="catalog-update-action">Обновить</span>
              </button>
            )}
            {rec && (checkError || s.catalogUpdate?.error) && (
              <FieldError className="px-4 py-2">{checkError || s.catalogUpdate?.error}</FieldError>
            )}
            <SortableList
              items={items}
              label={rec ? "Рекомендуемые" : "Мои профили"}
              onReorder={
                rec || locked ? undefined : (ids) => void act({ type: "reorderProfiles", ids })
              }
            >
              {(item) => (
                <>
                  <RowName
                    name={item.name}
                    icon={<FileSliders />}
                    selected={s.selectedProfile === item.id}
                    disabled={locked}
                    select={() => act({ type: "selectProfile", id: item.id })}
                  />
                  <ItemActions>
                    <DropdownMenu>
                      <DropdownMenuTrigger asChild>
                        <Tool label={"Действия с профилем " + item.name} disabled={locked}>
                          <Ellipsis />
                        </Tool>
                      </DropdownMenuTrigger>
                      <DropdownMenuContent align="end">
                        {isTauri() && (
                          <DropdownMenuItem onSelect={() => void share(item, "agent")}>
                            <Bot /> Передать агенту
                          </DropdownMenuItem>
                        )}
                        <DropdownMenuItem onSelect={() => void share(item, "export")}>
                          <Download /> Экспортировать файл…
                        </DropdownMenuItem>
                        <DropdownMenuItem onSelect={() => void share(item, "copy")}>
                          <ClipboardCopy /> Скопировать JSON
                        </DropdownMenuItem>
                        {!rec && (
                          <DropdownMenuItem onSelect={() => onImport(item)}>
                            <FileInput /> Заменить из файла…
                          </DropdownMenuItem>
                        )}
                        <DropdownMenuItem
                          onSelect={() => act({ type: "copyProfile", id: item.id })}
                        >
                          <Copy />
                          Создать копию
                        </DropdownMenuItem>
                        {!rec && (
                          <>
                            <DropdownMenuItem
                              onSelect={() => {
                                clearError()
                                setName(item.name)
                                setForm({ item, remove: false })
                              }}
                            >
                              <Pencil />
                              Переименовать…
                            </DropdownMenuItem>
                            <DropdownMenuItem
                              disabled={s.selectedProfile === item.id}
                              onSelect={() => {
                                clearError()
                                setForm({ item, remove: true })
                              }}
                            >
                              <Trash2 />
                              Удалить…
                            </DropdownMenuItem>
                          </>
                        )}
                      </DropdownMenuContent>
                    </DropdownMenu>
                  </ItemActions>
                </>
              )}
            </SortableList>
          </CatalogSection>
        )
      })}
      {shareStatus && (
        <p role="status" className="fine">
          {shareStatus}
        </p>
      )}
      <Dialog
        open={!!form}
        onOpenChange={(v) => {
          if (!v && !locked) close()
        }}
      >
        {form && (
          <DialogContent className="management-dialog compact-dialog">
            <form
              onSubmit={async (e) => {
                e.preventDefault()
                const ok = await act(
                  form.remove
                    ? { type: "removeProfile", id: form.item.id }
                    : { type: "renameProfile", id: form.item.id, name: name.trim() }
                )
                if (ok) close()
              }}
            >
              <DialogHeader>
                <DialogTitle>
                  {form.remove ? "Удалить профиль?" : "Переименовать профиль"}
                </DialogTitle>
                <DialogDescription className={form.remove ? "" : "sr-only"}>
                  {form.item.name}
                </DialogDescription>
              </DialogHeader>
              <div className="dialog-body">
                {!form.remove && (
                  <Field>
                    <FieldLabel htmlFor="profile-name">Название</FieldLabel>
                    <Input
                      id="profile-name"
                      required
                      value={name}
                      onChange={(e) => setName(e.target.value)}
                    />
                  </Field>
                )}
                {error && <FieldError>{error}</FieldError>}
              </div>
              <DialogFooter>
                <Button type="button" disabled={locked} variant="outline" onClick={close}>
                  Отмена
                </Button>
                <Button disabled={locked}>{form.remove ? "Удалить" : "Сохранить"}</Button>
              </DialogFooter>
            </form>
          </DialogContent>
        )}
      </Dialog>
    </>
  )
}
