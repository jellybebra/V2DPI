import { useEffect, useRef, useState } from "react"
import {
  Activity,
  Check,
  CircleAlert,
  Ellipsis,
  Eye,
  EyeOff,
  Pencil,
  Plus,
  RefreshCw,
  Search,
  Server as ServerIcon,
  Trash2,
  X,
} from "lucide-react"
import { Button } from "./components/ui/button"
import { Input } from "./components/ui/input"
import { ItemActions } from "./components/ui/item"
import { Field, FieldDescription, FieldError, FieldGroup, FieldLabel } from "./components/ui/field"
import { Spinner } from "./components/ui/spinner"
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
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "./components/ui/dropdown-menu"
import { GroupBar, RowName, Tool } from "./Controls"
import { serverGroups } from "./serverGroups"
import { SortableList } from "./SortableList"
import type { ScreenProps, Server } from "./types"

export type ServerForm =
  | { type: "add" }
  | { type: "edit"; item: Server }
  | { type: "delete"; item: Server; groupId?: string; groupName?: string }
type Props = ScreenProps & { openForm: (form: ServerForm) => void }

function SubscriptionRefreshButton({ name, loading, until = 0, disabled, refresh }: {
  name: string
  loading: boolean
  until?: number
  disabled: boolean
  refresh: () => void
}) {
  const [checked, setChecked] = useState(() => until > Date.now())
  useEffect(() => {
    const remaining = until - Date.now()
    setChecked(remaining > 0)
    if (remaining <= 0) return
    const timer = window.setTimeout(() => setChecked(false), remaining)
    return () => window.clearTimeout(timer)
  }, [until])

  const success = checked && until > Date.now()
  const label = loading ? "Обновление подписки " + name : success ? "Подписка обновлена · " + name : "Обновить подписку " + name
  return (
    <Tool label={label} aria-busy={loading} disabled={disabled || loading} onClick={refresh}>
      {loading ? <Spinner aria-hidden="true" /> : success ? <Check className="text-green-600 dark:text-green-400" /> : <RefreshCw />}
    </Tool>
  )
}

export function Servers({ state: s, locked, act, openForm }: Props) {
  const [collapsed, setCollapsed] = useState(new Set<string>())
  const [searchCollapsed, setSearchCollapsed] = useState(new Set<string>())
  const [query, setQuery] = useState("")
  const search = useRef<HTMLInputElement>(null)
  const filtering = !!query.trim()
  const groups = serverGroups(s.servers, s.groups, query)

  useEffect(() => {
    function focusFilter(event: KeyboardEvent) {
      if (!search.current || !(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey ||
        event.code !== "KeyF" || document.querySelector('[role="dialog"], [role="menu"], [role="listbox"]')) return
      event.preventDefault()
      search.current.focus()
      search.current.select()
    }
    window.addEventListener("keydown", focusFilter)
    return () => window.removeEventListener("keydown", focusFilter)
  }, [])

  function updateQuery(value: string) {
    setQuery(value)
    setSearchCollapsed(new Set())
  }
  function clearFilter() {
    updateQuery("")
    search.current?.focus()
  }
  function setGroupOpen(id: string, open: boolean) {
    const update = filtering ? setSearchCollapsed : setCollapsed
    update(previous => {
      const next = new Set(previous)
      if (open) next.delete(id)
      else next.add(id)
      return next
    })
  }
  function row(item: Server, groupId?: string, groupName?: string) {
    return (
      <>
        <RowName
          name={item.name}
          detail={item.address}
          icon={<ServerIcon />}
          selected={s.selectedServer === item.id}
          disabled={locked || s.auto}
          select={() => act({ type: "selectServer", id: item.id })}
        />
        {item.probe === "checking" ? (
          <Spinner aria-label="Проверка" />
        ) : item.probe === "failed" ? (
          <CircleAlert size={14} className="shrink-0 text-muted-foreground" aria-label="Проверка не удалась" />
        ) : (
          item.latency != null && <small>{item.latency} мс</small>
        )}
        <ItemActions>
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Tool label={"Действия с сервером " + item.name} disabled={locked}>
                <Ellipsis />
              </Tool>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              {(!groupId || item.groupId === groupId || (!item.groupId && item.group === groupId)) && (
                <DropdownMenuItem onSelect={() => openForm({ type: "edit", item })}>
                  <Pencil />
                  Редактировать…
                </DropdownMenuItem>
              )}
              <DropdownMenuItem
                variant="destructive"
                className="[--destructive:var(--color-red-700)] dark:[--destructive:var(--color-red-400)]"
                onSelect={() => openForm({ type: "delete", item, groupId, groupName })}
              >
                <Trash2 />
                Удалить…
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </ItemActions>
      </>
    )
  }
  return (
    <>
      <header className="page-heading">
        <h1>Серверы</h1>
        <Button
          size="sm"
          disabled={locked}
          aria-label="Добавить сервер"
          onClick={() => openForm({ type: "add" })}
        >
          <Plus />
          Добавить
        </Button>
      </header>
      {s.servers.length || query ? (
        <div className="relative flex items-center text-muted-foreground">
          <Search aria-hidden="true" className="pointer-events-none absolute left-3 size-4" />
          <Input
            ref={search}
            type="search"
            aria-label="Фильтр сохранённых серверов"
            aria-keyshortcuts="Control+f Meta+f"
            placeholder="Название, адрес или подписка"
            className="bg-card pr-14 pl-9 text-sm text-foreground [&::-webkit-search-cancel-button]:hidden"
            value={query}
            autoComplete="off"
            spellCheck={false}
            onChange={event => updateQuery(event.target.value)}
            onKeyDown={event => {
              if (event.key === "Escape" && query) {
                event.preventDefault()
                clearFilter()
              }
            }}
          />
          {query ? (
            <Tool className="absolute right-0.5" label="Очистить фильтр" onClick={clearFilter}><X /></Tool>
          ) : (
            <kbd className="pointer-events-none absolute right-3 rounded border px-1.5 font-sans text-xs">
              {navigator.platform.includes("Mac") ? "⌘ F" : "Ctrl+F"}
            </kbd>
          )}
        </div>
      ) : (
        <div className="rounded-xl border border-dashed px-4 py-6 text-center text-sm">
          <p className="font-medium">Нет сохранённых серверов</p>
          <p className="mt-1 text-muted-foreground">Добавьте ссылку VLESS или подписку. Бесплатные серверы можно найти ниже.</p>
        </div>
      )}
      {filtering && (
        <p role="status" className={groups.length ? "sr-only" : "py-4 text-center text-sm text-muted-foreground"}>
          {groups.length ? `Найдено записей: ${groups.reduce((n, group) => n + group.rows.length, 0)}` : (
            <>Совпадений нет. <Button variant="link" className="h-auto p-0" onClick={clearFilter}>Сбросить фильтр</Button></>
          )}
        </p>
      )}
      {groups.map(({ id, name, rows, total }) => (
        <GroupBar
          key={id}
          title={name}
          icon={id ? undefined : <ServerIcon />}
          count={rows.length === total ? String(total) : `${rows.length} из ${total}`}
          open={!(filtering ? searchCollapsed : collapsed).has(id)}
          onOpenChange={open => setGroupOpen(id, open)}
          actions={
            <>
              <Tool
                label={id ? "Проверить серверы подписки " + name : "Проверить мои серверы"}
                disabled={locked || s.checking}
                onClick={() => act({ type: "checkGroup", id })}
              >
                {rows.some(item => item.probe === "checking") ? <Spinner /> : <Activity />}
              </Tool>
              {id && (
                <SubscriptionRefreshButton
                  name={name}
                  loading={s.refreshingGroup === id}
                  until={s.refreshedUntil?.[id]}
                  disabled={locked}
                  refresh={() => void act({ type: "refreshGroup", id })}
                />
              )}
            </>
          }
        >
          <SortableList
            label={id ? name : "Ручные серверы"}
            items={rows}
            onReorder={
              locked || filtering ? undefined : ids => void act({ type: "reorderServers", groupId: id, ids })
            }
          >
            {item => row(item, id || undefined, name)}
          </SortableList>
        </GroupBar>
      ))}
    </>
  )
}

export function ServerDialog({ form, state: s, locked, act, error, onClose }: ScreenProps & {
  form: ServerForm
  error: string
  onClose: () => void
}) {
  const [name, setName] = useState(form.type === "edit" ? form.item.name : "")
  const [link, setLink] = useState("")
  const [visible, setVisible] = useState(false)
  const subscription = form.type === "add" && /^https?:\/\//i.test(link.trim())
  const inUse = form.type === "edit" && s.enabled && s.needsVless !== false && (s.auto || s.selectedServer === form.item.id)
  const missingInput = form.type === "add" ? !link.trim() : form.type === "edit" && !link.trim() && !name.trim()
  async function submit() {
    if (locked || missingInput) return
    let ok = false
    switch (form.type) {
      case "delete":
        ok = await act({ type: "removeServer", id: form.item.id, groupId: form.groupId })
        break
      case "add":
        ok = await act({ type: "addServer", name: subscription ? "" : name.trim(), value: link.trim() })
        break
      case "edit":
        ok = await act({ type: "editServer", id: form.item.id, name: name.trim(), value: link.trim() })
        break
    }
    if (ok) onClose()
  }
  const nameField = (
    <Field>
      <FieldLabel htmlFor="server-name">
        Название сервера
        {form.type === "add" && <span className="font-normal text-muted-foreground">необязательно</span>}
      </FieldLabel>
      <Input id="server-name" disabled={locked} value={name} onChange={(e) => setName(e.target.value)} />
      {inUse && (
        <FieldDescription>
          Сервер используется. Чтобы заменить ссылку, отключите V2DPI или выберите другой сервер вручную.
        </FieldDescription>
      )}
    </Field>
  )
  return (
    <Dialog open onOpenChange={open => { if (!open && !locked) onClose() }}>
      <DialogContent className={form.type === "delete" ? "management-dialog compact-dialog" : "management-dialog"}>
        <form
          onSubmit={(e) => {
            e.preventDefault()
            void submit()
          }}
        >
          <DialogHeader>
            <DialogTitle>
              {
                {
                  add: "Добавить сервер или подписку",
                  edit: "Изменить сервер",
                  delete: "Удалить сервер?",
                }[form.type]
              }
            </DialogTitle>
            <DialogDescription className={form.type === "delete" ? "" : "sr-only"}>
              {form.type === "delete" ? (
                <>
                  <span className="block font-medium text-foreground">{form.item.name}</span>
                  {form.item.address}{form.groupName && ` · ${form.groupName}`}
                </>
              ) : "Параметры сервера"}
            </DialogDescription>
          </DialogHeader>
          <div className="dialog-body">
            {(form.type === "add" || form.type === "edit") && (
              <FieldGroup className="gap-5">
                {form.type === "edit" && nameField}
                {!inUse && (
                  <Field>
                    <FieldLabel htmlFor="server-link">
                      {form.type === "add" ? "Ссылка VLESS или ссылка на подписку" : "Новая ссылка VLESS"}
                    </FieldLabel>
                    <div className="relative flex items-center">
                      <Input
                        id="server-link"
                        type={visible ? "text" : "password"}
                        className="pr-10"
                        autoComplete="off"
                        autoCapitalize="none"
                        spellCheck={false}
                        disabled={locked}
                        required={form.type === "add"}
                        value={link}
                        placeholder={form.type === "add" ? "vless://… или https://…" : "vless://…"}
                        onPaste={() => setVisible(false)}
                        onChange={(e) => {
                          setLink(e.target.value)
                          if (!e.target.value) setVisible(false)
                        }}
                      />
                      <Tool
                        className="absolute right-0.5 text-muted-foreground"
                        label={visible ? "Скрыть ссылку" : "Показать ссылку"}
                        disabled={!link || locked}
                        onClick={() => setVisible(!visible)}
                      >
                        {visible ? <EyeOff /> : <Eye />}
                      </Tool>
                    </div>
                    {form.type === "edit" && (
                      <FieldDescription>
                        Оставьте ссылку пустой, чтобы изменить только название.
                      </FieldDescription>
                    )}
                  </Field>
                )}
                {form.type === "add" && (subscription ? (
                  <FieldDescription role="status">Названия серверов загрузятся из подписки.</FieldDescription>
                ) : nameField)}
              </FieldGroup>
            )}
            {error && <FieldError>{error}</FieldError>}
          </div>
          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              disabled={locked}
              onClick={onClose}
            >
              Отмена
            </Button>
            <Button
              variant={form.type === "delete" ? "destructive" : "default"}
              className={form.type === "delete" ? "bg-red-700 hover:bg-red-800 dark:bg-red-700" : undefined}
              disabled={locked || missingInput}
            >
              {form.type === "delete" ? "Удалить" : "Сохранить"}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
