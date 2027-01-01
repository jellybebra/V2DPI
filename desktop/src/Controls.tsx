import { Button } from "./components/ui/button"
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "./components/ui/collapsible"
import { ItemContent, ItemDescription, ItemMedia, ItemTitle } from "./components/ui/item"
import { Card } from "./components/ui/card"
import { cn } from "./lib/utils"
import type { ComponentProps, ReactNode } from "react"
import { ChevronRight, CircleCheck, Rss } from "lucide-react"

export function InlineAction({ className, ...props }: ComponentProps<typeof Button>) {
  return (
    <Button
      type="button"
      variant="link"
      size="xs"
      className={cn("text-muted-foreground hover:text-foreground has-[>svg]:px-0", className)}
      {...props}
    />
  )
}

type ToolProps = ComponentProps<typeof Button> & {
  label: string
  children: ReactNode
  compact?: boolean
}
export function Tool({ label, children, compact, ...props }: ToolProps) {
  return (
    <Button
      type="button"
      aria-label={label}
      title={label}
      variant={compact ? "outline" : "ghost"}
      size={compact ? "sm" : "icon-sm"}
      {...props}
    >
      {children}
      {compact && <span className="tool-label">{label}</span>}
    </Button>
  )
}
interface SectionProps {
  title: string
  count?: string
  actions?: ReactNode
  children: ReactNode
}
function SectionHeading({ title, count, icon, actions }: Omit<SectionProps, "children"> & { icon?: ReactNode }) {
  return (
    <div className="catalog-heading">
      <h2>
        {icon}
        <span className="truncate" title={title}>{title}</span>
        {count && <span className="shrink-0 rounded-md bg-muted px-1.5 text-xs font-medium text-muted-foreground tabular-nums">{count}</span>}
      </h2>
      {actions && <div className="section-actions">{actions}</div>}
    </div>
  )
}
export function CatalogSection({ title, count, actions, children }: SectionProps) {
  return (
    <Card className="catalog-section">
      <SectionHeading title={title} count={count} actions={actions} />
      {children}
    </Card>
  )
}
export function GroupBar({
  title,
  count,
  open,
  onOpenChange,
  actions,
  children,
  icon,
}: SectionProps & {
  open: boolean
  onOpenChange: (open: boolean) => void
  icon?: ReactNode
}) {
  return (
    <Collapsible open={open} onOpenChange={onOpenChange} asChild>
      <Card className="catalog-section">
        <SectionHeading
          title={title}
          count={count}
          icon={icon ?? <Rss />}
          actions={
            <>
              {actions}
              {children && (
                <CollapsibleTrigger asChild>
                  <Tool label={(open ? "Свернуть " : "Развернуть ") + title}>
                    <ChevronRight className="section-chevron" />
                  </Tool>
                </CollapsibleTrigger>
              )}
            </>
          }
        />
        {children && (
          <CollapsibleContent forceMount inert={!open}>
            <div className="section-reveal">
              <div className="section-clip">{children}</div>
            </div>
          </CollapsibleContent>
        )}
      </Card>
    </Collapsible>
  )
}
export function RowName({
  name,
  detail,
  selected,
  disabled,
  select,
  icon,
}: {
  name: string
  detail?: string
  selected: boolean
  disabled: boolean
  select: () => void
  icon: ReactNode
}) {
  return (
    <Button
      type="button"
      variant="ghost"
      className="catalog-name"
      title={selected || disabled ? name : "Выбрать " + name}
      aria-label={"Выбрать " + name}
      aria-pressed={selected}
      disabled={disabled}
      onClick={select}
    >
      <ItemMedia variant="icon">{selected ? <CircleCheck /> : icon}</ItemMedia>
      <ItemContent className="min-w-0">
        <ItemTitle className="block w-full truncate">{name}</ItemTitle>
        {detail && <ItemDescription className="block truncate">{detail}</ItemDescription>}
      </ItemContent>
    </Button>
  )
}
