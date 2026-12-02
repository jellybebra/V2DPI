import { useRef, useState, type DragEvent, type ReactNode } from "react"

import { Item, ItemGroup } from "./components/ui/item"

interface ListProps<T> {
  items: T[]
  children: (item: T) => ReactNode
  onReorder?: (ids: string[]) => void
  label?: string
  className?: string
}

export function SortableList<T extends { id: string }>({
  items,
  children,
  onReorder,
  label,
  className,
}: ListProps<T>) {
  const dragged = useRef<string | null>(null)
  const [insertion, setInsertion] = useState<number | null>(null)
  const enabled = !!onReorder && items.length > 1

  function finish() {
    dragged.current = null
    setInsertion(null)
  }

  function move(source: string, index: number) {
    const ids = items.map((item) => item.id)
    const from = ids.indexOf(source)
    if (!enabled || from < 0 || from === index || index < 0 || index >= ids.length) return
    ids.splice(from, 1)
    ids.splice(index, 0, source)
    onReorder?.(ids)
  }

  function insertionAt(event: DragEvent<HTMLDivElement>, index: number) {
    const row = event.currentTarget.getBoundingClientRect()
    return event.clientY < row.top + row.height / 2 ? index : index + 1
  }

  return (
    <ItemGroup
      role="list"
      aria-label={label}
      className={className}
      onDragLeave={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setInsertion(null)
      }}
    >
      {items.map((item, index) => (
        <Item
          role="listitem"
          size="sm"
          key={item.id}
          className="catalog-row"
          draggable={enabled}
          data-drop={insertion === index ? "before" : insertion === items.length && index === items.length - 1 ? "after" : undefined}
          aria-keyshortcuts={enabled ? "Alt+ArrowUp Alt+ArrowDown" : undefined}
          onDragStart={(event) => {
            if (!enabled) return
            dragged.current = item.id
            event.dataTransfer.effectAllowed = "move"
            event.dataTransfer.setData("application/x-v2dpi-row", item.id)
          }}
          onDragOver={(event) => {
            if (!enabled || dragged.current === null) return
            event.preventDefault()
            event.dataTransfer.dropEffect = "move"
            const slot = insertionAt(event, index)
            const from = items.findIndex(row => row.id === dragged.current)
            setInsertion(slot === from || slot === from + 1 ? null : slot)
          }}
          onDrop={(event) => {
            if (dragged.current === null) return
            event.preventDefault()
            const slot = insertionAt(event, index)
            const from = items.findIndex(row => row.id === dragged.current)
            move(dragged.current, slot > from ? slot - 1 : slot)
            finish()
          }}
          onDragEnd={finish}
          onKeyDown={(event) => {
            if (!enabled || !event.altKey || (event.key !== "ArrowUp" && event.key !== "ArrowDown")) return
            event.preventDefault()
            move(item.id, index + (event.key === "ArrowUp" ? -1 : 1))
          }}
        >
          {children(item)}
        </Item>
      ))}
    </ItemGroup>
  )
}
