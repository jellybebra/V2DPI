import { invoke, isTauri } from "@tauri-apps/api/core"

export const maxFileSize = 2 * 1024 * 1024

export async function readProfileFile(file: File): Promise<string> {
  if (file.size > maxFileSize) throw Error("Размер файла превышает 2 МиБ.")
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(await file.arrayBuffer())
  } catch {
    throw Error("Не удалось прочитать файл в кодировке UTF-8.")
  }
}

export async function saveTextFile(text: string, name: string, kind: "profile" | "report") {
  const blob = new Blob([text], {
    type: kind === "profile" ? "application/json" : "text/plain;charset=utf-8",
  })
  if (blob.size > maxFileSize) throw Error("Размер документа превышает 2 МиБ.")
  const stem =
    name
      .replace(/[<>:"/\\|?*\u0000-\u001f]/g, "_")
      .trim()
      .slice(0, 100) || "v2dpi"
  const filename = stem + (kind === "profile" ? ".json" : ".txt")
  if (isTauri()) {
    if (kind === "report") await invoke("export_connection_report", { text })
    else await invoke("export_profile_file", { json: text, name: filename })
    return
  }
  const url = URL.createObjectURL(blob)
  const link = document.createElement("a")
  link.download = filename
  link.href = url
  link.click()
  window.setTimeout(() => URL.revokeObjectURL(url), 1000)
}

export async function copyText(text: string) {
  if (isTauri()) await invoke("copy_text", { text })
  else await navigator.clipboard.writeText(text)
}
