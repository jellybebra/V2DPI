import { useState } from "react"
import { ArrowDown, ArrowUp, ListOrdered } from "lucide-react"
import { Button } from "./components/ui/button"
import {
  Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader,
  DialogTitle, DialogTrigger,
} from "./components/ui/dialog"
import { FieldError } from "./components/ui/field"
import { Item, ItemActions, ItemContent, ItemGroup, ItemMedia, ItemTitle } from "./components/ui/item"
import { InlineAction, Tool } from "./Controls"
import type { ScreenProps } from "./types"

export function ServerPriority({ state, locked, act, error, clearError }: Pick<ScreenProps, "state" | "locked" | "act"> & {
  error: string
  clearError: () => void
}) {
  const [draft, setDraft] = useState<string[] | null>(null)
  const names = draft && new Map(state.servers.map(server => [server.id, server.name]))
  function show(open: boolean) {
    if (locked) return
    clearError()
    setDraft(open ? state.priority ?? state.servers.map(server => server.id) : null)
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
        <div className="dialog-body">
          <ItemGroup className="min-w-0 divide-y rounded-md border" aria-label="Порядок автопереключения">
            {draft?.map((id, i) => (
              <Item role="listitem" size="sm" key={id} className="flex-nowrap">
                <ItemMedia>{i + 1}</ItemMedia>
                <ItemContent className="min-w-0">
                  <ItemTitle className="block w-full truncate" title={names?.get(id)}>{names?.get(id)}</ItemTitle>
                </ItemContent>
                <ItemActions>
                  <Tool label="Выше" disabled={locked || i === 0} onClick={() => move(i, -1)}>
                    <ArrowUp />
                  </Tool>
                  <Tool label="Ниже" disabled={locked || i === draft.length - 1} onClick={() => move(i, 1)}>
                    <ArrowDown />
                  </Tool>
                </ItemActions>
              </Item>
            ))}
          </ItemGroup>
          {error && <FieldError>{error}</FieldError>}
        </div>
        <DialogFooter>
          <DialogClose asChild>
            <Button variant="outline" disabled={locked}>Отмена</Button>
          </DialogClose>
          <Button disabled={locked} onClick={save}>Сохранить</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
