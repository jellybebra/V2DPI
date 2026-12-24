import { fileURLToPath } from "node:url"
import { execFile } from "node:child_process"
import { defineConfig, type Connect } from "vite"
import react from "@vitejs/plugin-react"
import tailwindcss from "@tailwindcss/vite"

// Use the very same catalog composer in the browser preview as in the app.
function profilePreview({ middlewares }: { middlewares: Connect.Server }) {
  middlewares.use("/__preview/profile", async (req, res) => {
    if (req.method !== "POST" || req.headers["content-type"] !== "application/json") {
      res.writeHead(400).end("Некорректные параметры маршрутизации")
      return
    }
    let body = ""
    req.setEncoding("utf8")
    for await (const chunk of req) {
      body += chunk
      if (body.length > 128 * 1024) return res.writeHead(413).end()
    }
    const child = execFile(
      "cargo",
      ["run", "--quiet", "--locked", "-p", "v2dpi-update", "--", "catalog-preview", "-"],
      { maxBuffer: 2 * 1024 * 1024 },
      (error, stdout, stderr) => {
        if (error) res.writeHead(400).end(stderr || error.message)
        else res.writeHead(200, { "Content-Type": "application/json" }).end(stdout)
      }
    )
    child.stdin?.on("error", () => {}).end(body)
  })
}

export default defineConfig({
  plugins: [
    react(),
    tailwindcss(),
    {
      name: "profile-preview",
      configureServer: profilePreview,
      configurePreviewServer: profilePreview,
    },
  ],
  resolve: { alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) } },
  server: { host: "127.0.0.1", port: 15473, strictPort: true },
})
