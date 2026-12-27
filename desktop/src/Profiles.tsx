import { useEffect, useState } from "react"
import {
  Bot,
  CircleCheck,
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
import { MyRules } from "./MyRules"
import { ProfileRoutes } from "./ProfileRoutes"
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
import type { Action, Profile, Routes, ScreenProps } from "./types"

export function Profiles({
  state: s,
  locked,
  act,
  preview,
  error,
  clearError,
  onImport,
  addServer,
  setupProton,
}: ScreenProps & {
  error: string
  clearError: () => void
  onImport: (target?: Profile) => void
  addServer: () => void
  setupProton: (routes: Routes) => void
}) {
  const [shareStatus, setShareStatus] = useState<{ id: string; message: string } | null>(null)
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
    setShareStatus(null)
    const report = (message: string) => setShareStatus({ id: item.id, message })
    try {
      const json = preview
        ? (item.document ?? getPreviewProfileDocument(item.name))
        : await invoke<string>("profile_document", { id: item.id })
      if (mode === "agent") {
        await invoke("prepare_profile_for_agent", { json, myRules: item.recommended ? s.routes?.myRules ?? [] : null })
        report("Скопировано. Вставьте сообщение в чат с агентом и укажите проблемный сайт.")
      } else if (mode === "copy") {
        await copyText(json)
        report("JSON профиля скопирован")
      } else {
        await saveTextFile(json, item.name, "profile")
      }
    } catch (e) {
      report(e instanceof Error ? e.message : String(e))
    }
  }
  useEffect(() => {
    if (!shareStatus) return
    const timeout = setTimeout(() => setShareStatus(null), 6500)
    return () => clearTimeout(timeout)
  }, [shareStatus])
  const close = () => {
    clearError()
    setForm(null)
  }
  const builtIn = s.profiles.find((p) => p.recommended)
  const selected = !!builtIn && builtIn.id === s.selectedProfile
  const personal = s.profiles.filter((p) => !p.recommended)
  function menu(item: Profile) {
    return (
      <ItemActions>
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Tool
              label={
                item.recommended
                  ? "Действия со встроенным профилем"
                  : "Действия с профилем " + item.name
              }
              disabled={locked}
            >
              <Ellipsis />
            </Tool>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            {item.recommended && selected && s.routes && s.proton && (
              <DropdownMenuItem onSelect={() => setupProton(s.routes!)}>Настройки Proton VPN…</DropdownMenuItem>
            )}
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
            {!item.recommended && (
              <DropdownMenuItem onSelect={() => onImport(item)}>
                <FileInput /> Заменить из файла…
              </DropdownMenuItem>
            )}
            <DropdownMenuItem onSelect={() => act({ type: "copyProfile", id: item.id })}>
              <Copy />
              Создать копию
            </DropdownMenuItem>
            {!item.recommended && (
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
    )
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
      <CatalogSection
        title="Встроенный профиль"
        actions={
          builtIn && (
            <>
              {selected ? (
                <span className="profile-selected">
                  <CircleCheck aria-hidden="true" />
                  Выбран
                </span>
              ) : (
                <Button
                  size="sm"
                  variant="outline"
                  disabled={locked}
                  onClick={() => act({ type: "selectProfile", id: builtIn.id })}
                >
                  Выбрать
                </Button>
              )}
              {menu(builtIn)}
            </>
          )
        }
      >
        {shareStatus && shareStatus.id === builtIn?.id && (
          <p role="status" className="fine px-4">
            {shareStatus.message}
          </p>
        )}
        {s.catalogUpdate?.available && (
          <button
            type="button"
            className="catalog-update-row"
            aria-label="Обновить правила"
            disabled={locked || s.catalogUpdate.busy}
            onClick={() => act({ type: "refreshProfiles" })}
          >
            <Download aria-hidden="true" />
            <span className="text-foreground">Доступно обновление правил</span>
            <span className="catalog-update-action">Обновить</span>
          </button>
        )}
        {(checkError || s.catalogUpdate?.error) && (
          <FieldError className="px-4 py-2">{checkError || s.catalogUpdate?.error}</FieldError>
        )}
        {selected && s.needsVless && !s.selectedServer && !s.auto && (
          <p className="fine px-4" role="status">
            Маршруты VLESS недоступны.{" "}
            {s.servers.length ? (
              "Выберите сервер."
            ) : (
              <button className="underline" onClick={addServer} disabled={locked}>
                Добавить сервер
              </button>
            )}
          </p>
        )}
        {s.routes && (
          <MyRules routes={s.routes} canVless={s.auto || !!s.selectedServer} enabled={s.enabled}
            disabled={locked || !selected} error={error} clearError={clearError} act={act} />
        )}
        {s.routes && (
          <ProfileRoutes
            routes={s.routes}
            telegramAuto={s.telegramAuto}
            change={routes => {
              if (routes.wireguardVia && !s.proton) setupProton(routes)
              else void act({ type: "configureProfile", routes })
            }}
            canVless={s.auto || !!s.selectedServer}
            disabled={locked || !selected}
          />
        )}
      </CatalogSection>
      {personal.length > 0 && (
        <CatalogSection title="Мои профили">
          <SortableList
            items={personal}
            label="Мои профили"
            onReorder={locked ? undefined : (ids) => void act({ type: "reorderProfiles", ids })}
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
                {menu(item)}
              </>
            )}
          </SortableList>
        </CatalogSection>
      )}
      {shareStatus && shareStatus.id !== builtIn?.id && (
        <p role="status" className="fine">
          {shareStatus.message}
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
