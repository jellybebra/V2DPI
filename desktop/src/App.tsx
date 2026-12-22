import { FileSliders, Server, Settings2 } from "lucide-react"
import { useEffect, useState, type ReactNode } from "react"
import { ScrollArea } from "radix-ui"
import type { Page, Routes } from "./types"
import { invoke, isTauri } from "@tauri-apps/api/core"
import { getCurrentWindow } from "@tauri-apps/api/window"
import { ProfileImport, type ImportRequest } from "./ProfileImport"
import { useDefaultLayout } from "react-resizable-panels"
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from "./components/ui/resizable"
import { Spinner } from "./components/ui/spinner"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "./components/ui/tabs"
import { Connection } from "./Connection"
import { Servers, ServerDialog, type ServerForm } from "./Servers"
import { Profiles } from "./Profiles"
import { Settings } from "./Settings"
import { AppUpdateControl } from "./AppUpdateControl"
import { useFinderOptions } from "./useFinderOptions"
import { FinderSettings } from "./Finder"
import { useDesktop } from "./useDesktop"
import { Button } from "./components/ui/button"
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "./components/ui/dialog"

const tabs = [
  ["servers", "Серверы", Server],
  ["profiles", "Профили", FileSliders],
  ["settings", "Настройки", Settings2],
] as const
function PagePanel({ page, children }: { page: Page; children: ReactNode }) {
  return (
    <ScrollArea.Root type="scroll" className="min-h-0 min-w-0" scrollHideDelay={450}>
      <TabsContent value={page === "finder" ? "servers" : page} asChild>
        <ScrollArea.Viewport className="size-full" disableImplicitContentElement>
          <ScrollArea.Content
            className={`page page-${page}`}
            style={{ display: page === "settings" ? "flex" : "block" }}
          >
            {children}
          </ScrollArea.Content>
        </ScrollArea.Viewport>
      </TabsContent>
      {(["vertical", "horizontal"] as const).map((orientation) => (
        <ScrollArea.Scrollbar key={orientation} orientation={orientation} className="page-scrollbar">
          <ScrollArea.Thumb className="page-scroll-thumb" />
        </ScrollArea.Scrollbar>
      ))}
    </ScrollArea.Root>
  )
}

export default function App() {
  const { snapshot, mode, page, setPage, act, pending, reordering, error, clearError, retry } =
    useDesktop()
  const [importRequest, setImportRequest] = useState<ImportRequest | null>(null)
  const [protonRequest, setProtonRequest] = useState<Routes>()
  const [serverForm, setServerForm] = useState<ServerForm | null>(null)
  function openServerForm(form: ServerForm) {
    clearError()
    setServerForm(form)
  }
  const theme = snapshot?.theme ?? "system"
  const { defaultLayout, onLayoutChanged } = useDefaultLayout({
    id: "management-panels",
    panelIds: ["catalog", "connection"],
    onlySaveAfterUserInteractions: true,
  })
  const finderOptions = useFinderOptions(
    !!snapshot,
    page === "finder",
    mode === "preview",
    pending || !!snapshot?.busy,
    act
  )
  useEffect(() => {
    const scheme = matchMedia("(prefers-color-scheme: dark)")
    if (isTauri()) void getCurrentWindow().setTheme(theme === "system" ? null : theme)
    const apply = () =>
      document.documentElement.classList.toggle(
        "dark",
        theme === "dark" || (theme === "system" && scheme.matches)
      )
    apply()
    scheme.addEventListener("change", apply)
    return () => scheme.removeEventListener("change", apply)
  }, [theme])
  const [opening, setOpening] = useState(() => isTauri() && navigator.platform.startsWith("Win"))
  const ready = !!snapshot || !!error
  useEffect(() => {
    if (!opening || !ready) return
    // The first content painted by WebView2 is the real page or a retryable error.
    let cancelled = false
    const observer = new PerformanceObserver((list) => {
      if (list.getEntriesByName("first-contentful-paint").length) void show()
    })
    async function show() {
      observer.disconnect()
      clearTimeout(timer)
      try {
        await invoke("window_ready", { dark: document.documentElement.classList.contains("dark") })
        if (!cancelled) setOpening(false)
      } catch {
        // A failed reveal must not strand the hidden window. The tray also has a startup timeout.
        if (!cancelled) timer = setTimeout(show, 500)
      }
    }
    // Hidden WebViews may defer paint notifications until they become visible.
    let timer = setTimeout(show, 250)
    observer.observe({ type: "paint", buffered: true })
    return () => {
      cancelled = true
      observer.disconnect()
      clearTimeout(timer)
    }
  }, [opening, ready])
  useEffect(() => {
    function shortcut(e: KeyboardEvent) {
      if ((e.metaKey || e.ctrlKey) && e.key === "," && !document.querySelector('[role="dialog"]')) {
        e.preventDefault()
        setPage("settings")
      }
    }
    window.addEventListener("keydown", shortcut)
    return () => window.removeEventListener("keydown", shortcut)
  }, [setPage])
  useEffect(() => {
    function blocked(target: EventTarget | null) {
      const dialog = document.querySelector('[role="dialog"]')
      return (
        pending ||
        snapshot?.busy ||
        dialog?.getAttribute("aria-busy") === "true" ||
        (dialog && !dialog.hasAttribute("data-profile-import")) ||
        (target instanceof Element && target.closest("input,textarea,[contenteditable=true]"))
      )
    }
    function receive(source: File | string) {
      const importing = !!document.querySelector("[data-profile-import]")
      const link = typeof source === "string" && /^(https?:\/\/|vless:\/\/)/i.test(source.trim())
      if (
        source instanceof File ||
        importing ||
        (page === "profiles" && !link) ||
        (typeof source === "string" && /^(?:\{|~~~|\x60{3})/.test(source.trim()))
      ) {
        setPage("profiles")
        clearError()
        setImportRequest((previous) => ({ target: previous?.target, source }))
        return true
      }
      if (link) {
        setPage("servers")
        void act({ type: "addServer", name: "", value: source.trim() })
        return true
      }
      return false
    }
    function paste(event: ClipboardEvent) {
      if (blocked(event.target)) return
      const source = event.clipboardData?.files[0] ?? event.clipboardData?.getData("text/plain")
      if (source && receive(source)) event.preventDefault()
    }
    async function pasteShortcut(event: KeyboardEvent) {
      if (
        event.code !== "KeyV" ||
        event.altKey ||
        event.shiftKey ||
        event.repeat ||
        blocked(event.target)
      )
        return
      // macOS ordinarily treats Control-V as a text navigation command.
      if (
        (isTauri() && (event.ctrlKey || event.metaKey)) ||
        (navigator.platform.includes("Mac") && event.ctrlKey)
      ) {
        event.preventDefault()
        try {
          const value = isTauri()
            ? await invoke<string>("read_pasted_text")
            : await navigator.clipboard.readText()
          if (value) receive(value)
        } catch (e) {
          setPage("profiles")
          setImportRequest((previous) => ({ target: previous?.target, error: String(e) }))
        }
      }
    }
    function drop(event: DragEvent) {
      if (!event.dataTransfer?.types.includes("Files")) return
      event.preventDefault()
      if (event.type !== "drop" || blocked(null)) return
      const file = event.dataTransfer.files[0]
      if (file) receive(file)
    }
    document.addEventListener("paste", paste)
    document.addEventListener("keydown", pasteShortcut)
    document.addEventListener("dragover", drop)
    document.addEventListener("drop", drop)
    return () => {
      document.removeEventListener("paste", paste)
      document.removeEventListener("keydown", pasteShortcut)
      document.removeEventListener("dragover", drop)
      document.removeEventListener("drop", drop)
    }
  }, [act, pending, snapshot?.busy, page, setPage, clearError])
  useEffect(() => {
    document.title = mode === "preview" ? "V2DPI — Предпросмотр" : "V2DPI"
  }, [mode])
  if (opening && !ready) return null
  if (!snapshot)
    return (
      <main className="loading">
        {error ? (
          <>
            <p role="alert">{error}</p>
            <Button onClick={retry}>Повторить</Button>
          </>
        ) : (
          <Spinner aria-label="Загрузка" />
        )}
      </main>
    )
  const props = {
    state: snapshot,
    locked: pending || snapshot.busy || finderOptions.closing,
    preview: mode === "preview",
    act,
    error,
    clearError,
  }
  return (
    <main className="management">
      <ResizablePanelGroup
        orientation="horizontal"
        defaultLayout={defaultLayout}
        onLayoutChanged={onLayoutChanged}
      >
        <ResizablePanel id="catalog" defaultSize="58%" minSize="26.5rem">
          <Tabs
            className="left-panel"
            value={page === "finder" ? "servers" : page}
            onValueChange={(id) => {
              const tab = tabs.find(([key]) => key === id)
              if (tab) {
                setPage(tab[0])
                clearError()
              }
            }}
          >
            <div className="tabs-bar">
              <TabsList variant="line" aria-label="Разделы">
                {tabs.map(([id, label, Icon]) => (
                  <TabsTrigger
                    key={id}
                    value={id}
                    onClick={() => {
                      if (page === "finder" && id === "servers") {
                        setPage("servers")
                        clearError()
                      }
                    }}
                  >
                    <Icon />
                    {label}
                  </TabsTrigger>
                ))}
              </TabsList>
              <AppUpdateControl
                update={snapshot.update}
                locked={props.locked}
                install={() => void act({ type: "installUpdate" })}
              />
            </div>
            <PagePanel key={page} page={page}>
              {snapshot.update?.error && <p className="error" role="alert">{snapshot.update.error}</p>}
              {page === "servers" && (
                <Servers
                  {...props}
                  openForm={openServerForm}
                  finderOptionsPending={finderOptions.dirty}
                  configure={() => {
                    clearError()
                    setPage("finder")
                  }}
                />
              )}
              {page === "profiles" && (
                <Profiles
                  {...props}
                  setupProton={routes => { clearError(); setProtonRequest(routes) }}
                  addServer={() => openServerForm({ type: "add" })}
                  onImport={(target) => {
                    clearError()
                    setImportRequest({ target })
                  }}
                />
              )}
              {page === "settings" && <Settings {...props} />}
              {page === "finder" && (
                <FinderSettings
                  {...props}
                  preferences={finderOptions}
                  locked={!!snapshot.busy || finderOptions.closing || (pending && !finderOptions.saving)}
                  back={() => {
                    clearError()
                    setPage("servers")
                  }}
                />
              )}
              {(error || finderOptions.closeError) && (
                <p className="error" role="alert">
                  {finderOptions.closeError || error}
                </p>
              )}
              {snapshot.notice && (
                <p className="fine" role="status">
                  {snapshot.notice}
                </p>
              )}
            </PagePanel>
          </Tabs>
        </ResizablePanel>
        <ResizableHandle aria-label="Ширина левой панели" />
        <ResizablePanel id="connection" defaultSize="42%" minSize="14rem">
          <Connection {...props} protonRequest={protonRequest} closeProton={() => setProtonRequest(undefined)} reordering={reordering} pending={pending} addServer={() => openServerForm({ type: "add" })} />
        </ResizablePanel>
      </ResizablePanelGroup>
      {serverForm && (
        <ServerDialog {...props} form={serverForm} onClose={() => { setServerForm(null); clearError() }} />
      )}
      {importRequest && (
        <ProfileImport
          {...props}
          request={importRequest}
          onClose={() => {
            clearError()
            setImportRequest(null)
          }}
        />
      )}
      {finderOptions.confirmClose && (
        <Dialog open onOpenChange={finderOptions.cancelClose}>
          <DialogContent className="management-dialog compact-dialog" aria-describedby={undefined} showCloseButton={false}>
            <DialogHeader>
              <DialogTitle>Параметры поиска не сохранены</DialogTitle>
            </DialogHeader>
            <DialogFooter>
              <Button onClick={finderOptions.cancelClose}>Вернуться</Button>
              <Button variant="outline" onClick={finderOptions.discardAndClose}>
                Закрыть без сохранения
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}
    </main>
  )
}
