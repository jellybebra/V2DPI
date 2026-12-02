import { useState } from "react"
import { invoke } from "@tauri-apps/api/core"
import { ClipboardCopy, Download } from "lucide-react"
import { Button } from "./components/ui/button"
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "./components/ui/dialog"
import { Textarea } from "./components/ui/textarea"
import { copyText, saveTextFile } from "./profileFiles"
import type { Snapshot } from "./types"

export function ReportButton({ preview, state }: { preview: boolean; state: Snapshot }) {
  const [report, setReport] = useState<string | null>(null)
  const [status, setStatus] = useState("")
  const [loading, setLoading] = useState(false)
  async function open() {
    setStatus("")
    setLoading(true)
    try {
      setReport(
        preview
          ? [
              "V2DPI · Предпросмотр",
              "Время отчёта (UTC): " + new Date().toISOString(),
              "Прокси: " + (state.enabled ? "подключён" : "отключён"),
              "",
              "Последние проверки серверов",
              ...state.servers.map(
                (s, i) =>
                  "Сервер " + (i + 1) + ": " + (s.latency != null ? s.latency + " мс" : "нет результата"),
              ),
            ].join("\n")
          : await invoke<string>("connection_report"),
      )
    } catch (e) {
      setStatus(String(e))
    } finally {
      setLoading(false)
    }
  }
  async function share(copy: boolean) {
    if (!report) return
    try {
      if (copy) {
        await copyText(report)
        setStatus("Отчёт скопирован")
      } else {
        setStatus("")
        await saveTextFile(report, "V2DPI-report", "report")
      }
    } catch (e) {
      setStatus(String(e))
    }
  }
  return (
    <>
      <Button size="sm" variant="outline" disabled={loading} onClick={() => void open()}>
        Отчёт о подключении…
      </Button>
      {!report && status && (
        <p role="alert" className="error">
          {status}
        </p>
      )}
      <Dialog
        open={report !== null}
        onOpenChange={(open) => {
          if (!open) {
            setReport(null)
            setStatus("")
          }
        }}
      >
        <DialogContent className="management-dialog" aria-describedby={undefined}>
          <DialogHeader>
            <DialogTitle>Отчёт о подключении</DialogTitle>
          </DialogHeader>
          <div className="dialog-body">
            <Textarea
              readOnly
              aria-label="Текст отчёта"
              value={report ?? ""}
              spellCheck={false}
              className="field-sizing-fixed h-[38vh] resize-none font-mono text-xs"
            />
            {status && (
              <p role="status" className="fine">
                {status}
              </p>
            )}
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => void share(false)}>
              <Download />
              Сохранить…
            </Button>
            <Button onClick={() => void share(true)}>
              <ClipboardCopy />
              Скопировать
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  )
}
