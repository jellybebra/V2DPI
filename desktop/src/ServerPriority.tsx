import { useState } from "react"
import { ArrowDown, ArrowDownNarrowWide, ArrowUp, ListOrdered, RotateCcw } from "lucide-react"
import { Button } from "./components/ui/button"
import {
  Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader,
  DialogTitle, DialogTrigger,
} from "./components/ui/dialog"
import { FieldError } from "./components/ui/field"
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemTitle } from "./components/ui/item"
import { InlineAction, Tool } from "./Controls"
import { orderByLatency } from "./priority"
import type { ScreenProps } from "./types"

export function ServerPriority({ state, locked, act, error, clearError }: Pick<ScreenProps, "state" | "locked" | "act"> & {
  error: string
  clearError: () => void
}) {
  const [draft, setDraft] = useState<string[] | null>(null)
  const priority = state.priority ?? state.servers.map(server => server.id)
  const servers = draft && new Map(state.servers.map(server => [server.id, server]))
  const changed = draft && (draft.length !== priority.length || draft.some((id, i) => id !== priority[i]))
  function show(open: boolean) {
    if (locked) return
    clearError()
    setDraft(open ? priority : null)
  }
  function move(index: number, direction: number) {
    if (!draft) return
    const next = [...draft]
    const target = index + direction
    next[index] = draft[target]
    next[target] = draft[index]
    setDraft(next)
  }
  async function save() {
    if (draft && await act({ type: "setPriority", ids: draft })) setDraft(null)
  }
  return (
    <Dialog open={draft !== null} onOpenChange={show}>
      <DialogTrigger asChild>
        <InlineAction className="-my-1" aria-label="Порядок серверов" title="Порядок автопереключения" disabled={locked}>
          <ListOrdered />
          <span>Порядок<span className="@max-[15rem]/field-group:hidden"> серверов</span></span>
        </InlineAction>
      </DialogTrigger>
      <DialogContent className="management-dialog">
        <DialogHeader>
          <DialogTitle>Порядок автопереключения</DialogTitle>
          <DialogDescription>V2DPI выбирает первый доступный сервер в списке.</DialogDescription>
        </DialogHeader>
        {draft && servers && (
          <div className="flex items-center justify-between px-6 pb-3">
            <Button
              variant="outline" size="sm"
              title="Сначала серверы с меньшей задержкой, затем без замеров"
              disabled={locked || !state.servers.some(server => !server.probe && server.latency != null)}
              onClick={() => setDraft(orderByLatency(draft, servers))}
            >
              <ArrowDownNarrowWide /> По задержке
            </Button>
            <Button variant="ghost" size="sm" disabled={locked || !changed} onClick={() => setDraft(priority)}>
              <RotateCcw /> Вернуть порядок
            </Button>
          </div>
        )}
        <div className="dialog-body">
          <ItemGroup className="min-w-0 divide-y rounded-md border" aria-label="Порядок автопереключения">
            {draft?.map((id, i) => {
              const server = servers?.get(id)
              const name = server?.name ?? "Сервер удалён"
              return (
                <Item role="listitem" size="sm" key={id} className="flex-nowrap py-1.5">
                  <span className="min-w-5 text-center text-muted-foreground tabular-nums">{i + 1}</span>
                  <ItemContent className="min-w-0 gap-0">
                    <ItemTitle className="block w-full truncate" title={name}>{name}</ItemTitle>
                    <ItemDescription className="block truncate text-xs" title={server?.address}>
                      {server?.address}
                    </ItemDescription>
                  </ItemContent>
                  <span className="text-xs whitespace-nowrap text-muted-foreground tabular-nums">
                    {server?.probe === "checking" ? "Проверка…"
                      : server?.probe === "failed" ? "Ошибка проверки"
                      : server?.latency != null ? server.latency + " мс" : "Нет замера"}
                  </span>
                  <ItemActions className="gap-0.5">
                    <Tool label={"Выше · " + name} disabled={locked || i === 0} onClick={() => move(i, -1)}>
                      <ArrowUp />
                    </Tool>
                    <Tool label={"Ниже · " + name} disabled={locked || i === draft.length - 1} onClick={() => move(i, 1)}>
                      <ArrowDown />
                    </Tool>
                  </ItemActions>
                </Item>
              )
            })}
          </ItemGroup>
          {error && <FieldError>{error}</FieldError>}
        </div>
        <DialogFooter>
          <DialogClose asChild>
            <Button variant="outline" disabled={locked}>Отмена</Button>
          </DialogClose>
          <Button disabled={locked || !changed} onClick={save}>Сохранить</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
