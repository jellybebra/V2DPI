import { useEffect, useState } from "react"
import {
  Activity,
  ArrowDown,
  ArrowUp,
  Check,
  CircleAlert,
  Ellipsis,
  ListOrdered,
  Pencil,
  Plus,
  RefreshCw,
  Server as ServerIcon,
  Trash2,
} from "lucide-react"
import { Button } from "./components/ui/button"
import { Input } from "./components/ui/input"
import { Item, ItemActions, ItemContent, ItemGroup, ItemMedia, ItemTitle } from "./components/ui/item"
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
import { SortableList } from "./SortableList"
import { FinderResults } from "./Finder"
import type { ScreenProps, Server } from "./types"

type Form =
  { type: "add" } | { type: "edit" | "delete"; item: Server; groupId?: string } | { type: "priority" }
type Props = ScreenProps & { finderOptionsPending: boolean; configure: () => void; error: string; clearError: () => void }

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

export function Servers(props: Props) {
  const { state: s, locked, act, configure, error, clearError } = props
  const [form, setForm] = useState<Form | null>(null)
  const [name, setName] = useState(""),
    [link, setLink] = useState("")
  const [draft, setDraft] = useState<string[]>([])
  const [collapsed, setCollapsed] = useState(new Set<string>())
  const groups =
    s.groups ??
    [...new Set(s.servers.map((x) => x.groupId ?? x.group).filter((g): g is string => !!g))].map(
      (id) => {
        const rows = s.servers.filter((x) => (x.groupId ?? x.group) === id)
        return { id, name: rows[0].group ?? id, rows }
      }
    )
  const manual = s.servers.filter((x) => !x.group && !x.groupId)
  const byId = new Map(s.servers.map((x) => [x.id, x]))
  function setGroupOpen(id: string, open: boolean) {
    setCollapsed(previous => {
      const next = new Set(previous)
      if (open) next.delete(id)
      else next.add(id)
      return next
    })
  }
  function open(next: Form) {
    clearError()
    setName(next.type === "edit" ? next.item.name : "")
    setLink("")
    if (next.type === "priority") setDraft(s.priority ?? s.servers.map((x) => x.id))
    setForm(next)
  }
  async function submit() {
    let ok = false
    switch (form?.type) {
      case "priority":
        ok = await act({ type: "setPriority", ids: draft })
        break
      case "delete":
        ok = await act({ type: "removeServer", id: form.item.id, groupId: form.groupId })
        break
      case "add":
        ok = await act({ type: "addServer", name: name.trim(), value: link.trim() })
        break
      case "edit":
        ok = await act({ type: "editServer", id: form.item.id, name: name.trim(), value: link.trim() })
        break
    }
    if (ok) setForm(null)
  }
  function move(i: number, dir: number) {
    const copy = [...draft]
    ;[copy[i], copy[i + dir]] = [copy[i + dir], copy[i]]
    setDraft(copy)
  }
  function row(item: Server, groupId?: string, alias = item.name) {
    const rank = s.priority?.indexOf(item.id) ?? -1
    return (
      <>
        <RowName
          name={alias}
          detail={item.address}
          icon={<ServerIcon />}
          selected={s.selectedServer === item.id}
          disabled={locked || s.auto}
          select={() => act({ type: "selectServer", id: item.id })}
        />
        {s.auto && rank >= 0 && <small>{rank === 0 ? "Основной" : "Резерв " + rank}</small>}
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
                <DropdownMenuItem onSelect={() => open({ type: "edit", item })}>
                  <Pencil />
                  Редактировать…
                </DropdownMenuItem>
              )}
              <DropdownMenuItem
                onSelect={() => open({ type: "delete", item, groupId })}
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
  const inUse = form?.type === "edit" && s.enabled && (s.auto || s.selectedServer === form.item.id)
  return (
    <>
      <header className="page-heading">
        <h1>Серверы</h1>
        <div className="toolbar">
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button
                variant="outline"
                size="icon-sm"
                aria-label="Инструменты серверов"
                title="Инструменты серверов"
              >
                <Ellipsis />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuItem
                disabled={locked || s.servers.length < 2}
                onSelect={() => open({ type: "priority" })}
              >
                <ListOrdered />
                Порядок автопереключения
              </DropdownMenuItem>
              <DropdownMenuItem
                disabled={locked || s.checking || !s.servers.length}
                onSelect={() => act({ type: "check" })}
              >
                <Activity />
                Проверить серверы
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
          <Button
            size="sm"
            disabled={locked}
            aria-label="Добавить сервер"
            onClick={() => open({ type: "add" })}
          >
            <Plus />
            Добавить
          </Button>
        </div>
      </header>
      <GroupBar
        title="Мои серверы"
        icon={<ServerIcon />}
        open={!collapsed.has("")}
        onOpenChange={open => setGroupOpen("", open)}
        actions={
          <Tool
            label="Проверить мои серверы"
            disabled={locked || s.checking || !manual.length}
            onClick={() => act({ type: "checkGroup", id: "" })}
          >
            {manual.some(item => item.probe === "checking") ? <Spinner /> : <Activity />}
          </Tool>
        }
      >
        {manual.length > 0 ? (
          <SortableList
            items={manual}
            label="Ручные серверы"
            onReorder={
              locked ? undefined : (ids) => void act({ type: "reorderServers", groupId: "", ids })
            }
          >
            {(x) => row(x)}
          </SortableList>
        ) : (
          <FieldDescription className="px-4 py-3">Пока нет добавленных серверов</FieldDescription>
        )}
      </GroupBar>
      {groups.map((g) => (
        <GroupBar
          key={g.id}
          title={g.name}
          open={!collapsed.has(g.id)}
          onOpenChange={open => setGroupOpen(g.id, open)}
          actions={
            <>
              <Tool
                label={"Проверить серверы подписки " + g.name}
                disabled={locked || s.checking}
                onClick={() => act({ type: "checkGroup", id: g.id })}
              >
                <Activity />
              </Tool>
              <SubscriptionRefreshButton
                name={g.name}
                loading={s.refreshingGroup === g.id}
                until={s.refreshedUntil?.[g.id]}
                disabled={locked}
                refresh={() => void act({ type: "refreshGroup", id: g.id })}
              />
            </>
          }
        >
          <SortableList
            label={g.name}
            items={g.rows}
            onReorder={
              locked ? undefined : (ids) => void act({ type: "reorderServers", groupId: g.id, ids })
            }
          >
            {(r) => {
              const x = byId.get(r.id)
              return x && row(x, g.id, r.name)
            }}
          </SortableList>
        </GroupBar>
      ))}
      <FinderResults {...props} configure={configure} />
      <Dialog
        open={!!form}
        onOpenChange={(v) => {
          if (!v && !locked) {
            setForm(null)
            clearError()
          }
        }}
      >
        {form && (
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
                      priority: "Порядок автопереключения",
                    }[form.type]
                  }
                </DialogTitle>
                <DialogDescription className={form.type === "delete" || form.type === "priority" ? "" : "sr-only"}>
                  {form.type === "delete"
                    ? form.item.name
                    : form.type === "priority"
                      ? "Этот порядок действует только в режиме «Автопереключение». Если текущий сервер перестанет отвечать, V2DPI переключится на первый доступный сервер в списке."
                      : "Параметры сервера"}
                </DialogDescription>
              </DialogHeader>
              <div className="dialog-body">
                {(form.type === "add" || form.type === "edit") && (
                  <FieldGroup>
                    <Field>
                      <FieldLabel htmlFor="server-name">Название сервера</FieldLabel>
                      <Input id="server-name" value={name} onChange={(e) => setName(e.target.value)} />
                    </Field>
                    {!inUse && (
                      <Field>
                        <FieldLabel htmlFor="server-link">
                          {form.type === "add" ? "Ссылка VLESS или подписки" : "Новая ссылка VLESS"}
                        </FieldLabel>
                        <Input
                          id="server-link"
                          type="password"
                          autoComplete="off"
                          required={form.type === "add"}
                          value={link}
                          placeholder="vless://…"
                          onChange={(e) => setLink(e.target.value)}
                        />
                        {form.type === "edit" && (
                          <FieldDescription>
                            Оставьте ссылку пустой, чтобы изменить только название.
                          </FieldDescription>
                        )}
                      </Field>
                    )}
                  </FieldGroup>
                )}
                {form.type === "priority" && (
                  <ItemGroup
                    className="divide-y rounded-md border"
                    aria-label="Порядок автопереключения"
                  >
                    {draft.map((id, i) => (
                      <Item role="listitem" size="sm" key={id} className="flex-nowrap">
                        <ItemMedia>{i + 1}</ItemMedia>
                        <ItemContent className="min-w-0">
                          <ItemTitle className="block truncate">{byId.get(id)?.name}</ItemTitle>
                        </ItemContent>
                        <ItemActions>
                          <Tool label="Выше" disabled={!i} onClick={() => move(i, -1)}>
                            <ArrowUp />
                          </Tool>
                          <Tool label="Ниже" disabled={i === draft.length - 1} onClick={() => move(i, 1)}>
                            <ArrowDown />
                          </Tool>
                        </ItemActions>
                      </Item>
                    ))}
                  </ItemGroup>
                )}
                {error && <FieldError>{error}</FieldError>}
              </div>
              <DialogFooter>
                <Button
                  type="button"
                  variant="outline"
                  disabled={locked}
                  onClick={() => {
                    setForm(null)
                    clearError()
                  }}
                >
                  Отмена
                </Button>
                <Button disabled={locked}>
                  {form.type === "delete" ? "Удалить" : "Сохранить"}
                </Button>
              </DialogFooter>
            </form>
          </DialogContent>
        )}
      </Dialog>
    </>
  )
}
