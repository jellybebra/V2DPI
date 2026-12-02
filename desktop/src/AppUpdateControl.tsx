import { Download } from "lucide-react"
import { Tool } from "./Controls"
import { Spinner } from "./components/ui/spinner"
import type { AppUpdate } from "./types"

const phaseLabels = { download: "Загрузка", verify: "Проверка", install: "Установка" }

interface AppUpdateControlProps {
  update?: AppUpdate
  locked: boolean
  install: () => void
}

export function AppUpdateControl({ update, locked, install }: AppUpdateControlProps) {
  if (!update || (!update.available && !update.phase)) return null

  const { received, total } = update
  const percent =
    total != null && total > 0 && received != null
      ? Math.min(100, Math.max(0, Math.floor((100 * received) / total)))
      : undefined
  const phase = update.phase ?? (update.busy && percent != null ? "download" : undefined)
  if (phase) {
    const measured = phase === "download" && percent != null
    const status = phaseLabels[phase] + " обновления V2DPI"
    const detail =
      measured && received != null && total != null
        ? `${percent} % · ${(received / 1048576).toFixed(1)} из ${(total / 1048576).toFixed(1)} МиБ`
        : update.status || status
    return (
      <div
        className="app-update-progress"
        role="progressbar"
        aria-label={status}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={measured ? percent : undefined}
        aria-valuetext={detail}
        title={detail}
      >
        {measured ? (
          <>
            <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
              <circle cx="10" cy="10" r="8" opacity=".2" />
              <circle
                cx="10" cy="10" r="8" pathLength="100"
                strokeDasharray="100" strokeDashoffset={100 - percent}
                transform="rotate(-90 10 10)"
              />
            </svg>
            <span>{percent}%</span>
          </>
        ) : (
          <>
            <Spinner aria-hidden="true" />
            <span>{phaseLabels[phase]}</span>
          </>
        )}
      </div>
    )
  }

  const action = update.error ? "Повторить обновление V2DPI" : "Обновить V2DPI"
  const label = update.nextVersion ? `${action} до ${update.nextVersion}` : action
  return (
    <Tool className="app-update-button" label={label} disabled={locked || update.busy} onClick={install}>
      <Download aria-hidden="true" />
    </Tool>
  )
}
