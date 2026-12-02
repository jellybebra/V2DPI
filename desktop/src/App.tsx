import { FileSliders, Server, Settings2 } from "lucide-react"
import { useEffect } from "react"
import { useDefaultLayout } from "react-resizable-panels"
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from "./components/ui/resizable"
import { Spinner } from "./components/ui/spinner"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "./components/ui/tabs"
import { Connection } from "./Connection"
import { Servers } from "./Servers"
import { Profiles } from "./Profiles"
import { Settings } from "./Settings"
import { useFinderOptions } from "./useFinderOptions"
import { FinderSettings } from "./Finder"
import { useDesktop } from "./useDesktop"
import { Button } from "./components/ui/button"

const tabs = [
  ["servers", "Серверы", Server],
  ["profiles", "Профили", FileSliders],
  ["settings", "Настройки", Settings2],
] as const
export default function App() {
  const { snapshot, mode, page, setPage, act, pending, reordering, error, clearError, retry } = useDesktop()
  const { defaultLayout, onLayoutChanged } = useDefaultLayout({
    id: "management-panels",
    panelIds: ["catalog", "connection"],
    onlySaveAfterUserInteractions: true,
  })
  const finderOptions = useFinderOptions(page === "finder" && !!snapshot, mode === "preview", pending || !!snapshot?.busy, act)
  useEffect(() => {
    const scheme = matchMedia("(prefers-color-scheme: dark)")
    const apply = () => document.documentElement.classList.toggle("dark", scheme.matches)
    apply()
    scheme.addEventListener("change", apply)
    return () => scheme.removeEventListener("change", apply)
  }, [])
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
    function paste(event: ClipboardEvent) {
      const field =
        event.target instanceof Element && event.target.closest("input,textarea,[contenteditable=true]")
      if (field || pending || snapshot?.busy || document.querySelector('[role="dialog"]')) return
      const value = event.clipboardData?.getData("text/plain").trim()
      if (!value || !/^(https?:\/\/|vless:\/\/)/i.test(value)) return
      event.preventDefault()
      setPage("servers")
      void act({ type: "addServer", name: "", value })
    }
    document.addEventListener("paste", paste)
    return () => document.removeEventListener("paste", paste)
  }, [act, pending, snapshot?.busy, setPage])
  useEffect(() => {
    document.title = mode === "preview" ? "V2DPI — Предпросмотр" : "V2DPI"
  }, [mode])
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
    locked: pending || snapshot.busy,
    preview: mode === "preview",
    act,
    error,
    clearError,
  }
  return (
    <main className="management">
      <ResizablePanelGroup orientation="horizontal" defaultLayout={defaultLayout} onLayoutChanged={onLayoutChanged}>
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
            </div>
            <TabsContent
              key={page}
              value={page === "finder" ? "servers" : page}
              className={"page page-" + page}
            >
              {page === "servers" && (
                <Servers
                  {...props}
                  finderOptionsPending={finderOptions.dirty}
                  configure={() => {
                    clearError()
                    setPage("finder")
                  }}
                />
              )}
              {page === "profiles" && <Profiles {...props} />}
              {page === "settings" && <Settings {...props} />}
              {page === "finder" && (
                <FinderSettings
                  {...props}
                  preferences={finderOptions}
                  locked={!!snapshot.busy || (pending && !finderOptions.saving)}
                  back={() => {
                    clearError()
                    setPage("servers")
                  }}
                />
              )}
              {error && (
                <p className="error" role="alert">
                  {error}
                </p>
              )}
              {snapshot.notice && (
                <p className="fine" role="status">
                  {snapshot.notice}
                </p>
              )}
            </TabsContent>
          </Tabs>
        </ResizablePanel>
        <ResizableHandle aria-label="Ширина левой панели" />
        <ResizablePanel id="connection" defaultSize="42%" minSize="14.5rem">
          <Connection {...props} reordering={reordering} />
        </ResizablePanel>
      </ResizablePanelGroup>
    </main>
  )
}
