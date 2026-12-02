import { useState } from "react"
import { Copy, Ellipsis, FileSliders, Pencil, Plus, RefreshCw, Trash2 } from "lucide-react"
import { SortableList } from "./SortableList"
import { availableProfileName } from "./preview"
import ProfileEditor from "./ProfileEditor"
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
import type { Profile, ScreenProps } from "./types"

export function Profiles({
  state: s,
  locked,
  act,
  preview,
  error,
  clearError,
}: ScreenProps & { error: string; clearError: () => void }) {
  const [editor, setEditor] = useState<string | null>(null)
  const [form, setForm] = useState<{ item: Profile; remove: boolean } | null>(null)
  const [name, setName] = useState("")
  const editing = s.profiles.find((p) => p.id === editor)
  const close = () => {
    clearError()
    setForm(null)
    setEditor(null)
  }
  return (
    <>
      <header className="page-heading">
        <h1>Профили</h1>
        <Tool
          compact
          variant="default"
          label="Добавить профиль"
          disabled={locked}
          onClick={() => {
            clearError()
            setEditor("")
          }}
        >
          <Plus />
        </Tool>
      </header>
      {[true, false].map((rec) => {
        const items = s.profiles.filter((p) => !!p.recommended === rec)
        if (!rec && !items.length) return null
        return (
          <CatalogSection
            key={String(rec)}
            title={rec ? "Рекомендуемые" : "Мои профили"}
            actions={
              rec && (
                <Tool
                  className="text-muted-foreground"
                  label="Обновить рекомендуемые профили"
                  disabled={locked}
                  onClick={() => act({ type: "refreshProfiles" })}
                >
                  <RefreshCw />
                </Tool>
              )
            }
          >
            <SortableList
              items={items}
              label={rec ? "Рекомендуемые" : "Мои профили"}
              onReorder={rec || locked ? undefined : (ids) => void act({ type: "reorderProfiles", ids })}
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
                        {!rec && (
                          <DropdownMenuItem
                            onSelect={() => {
                              clearError()
                              setEditor(item.id)
                            }}
                          >
                            <Pencil />
                            Редактировать…
                          </DropdownMenuItem>
                        )}
                        <DropdownMenuItem onSelect={() => act({ type: "copyProfile", id: item.id })}>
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
      {editor !== null && (
        <ProfileEditor
          id={editor}
          key={editor}
          mode={preview ? "preview" : "native"}
          name={editing?.name ?? availableProfileName(s.profiles, "Новый профиль")}
          initialPreviewDocument={editing?.document}
          error={error}
          clearError={clearError}
          onSave={(id, json) => act({ type: "saveProfile", id, json })}
          onClose={close}
        />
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
                <DialogTitle>{form.remove ? "Удалить профиль?" : "Переименовать профиль"}</DialogTitle>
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
                <Button disabled={locked}>
                  {form.remove ? "Удалить" : "Сохранить"}
                </Button>
              </DialogFooter>
            </form>
          </DialogContent>
        )}
      </Dialog>
    </>
  )
}
