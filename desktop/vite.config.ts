import { fileURLToPath } from "node:url"
import { execFile } from "node:child_process"
import { defineConfig, type Connect } from "vite"
import react from "@vitejs/plugin-react"
import tailwindcss from "@tailwindcss/vite"

// Use the very same catalog composer in the browser preview as in the app.
function profilePreview({ middlewares }: { middlewares: Connect.Server }) {
  middlewares.use("/__preview/profile", (req, res) => {
    const routes = new URL(req.url ?? "/", "http://localhost").searchParams.get("routes")
    if (!routes || routes.length > 512 || !routes.startsWith("{") || routes.includes("\0")) {
      res.writeHead(400).end("Некорректные параметры маршрутизации")
      return
    }
    execFile(
      "cargo",
      ["run", "--quiet", "--locked", "-p", "v2dpi-update", "--", "catalog-preview", routes],
      (error, stdout, stderr) => {
        if (error) res.writeHead(500).end(stderr || error.message)
        else res.writeHead(200, { "Content-Type": "application/json" }).end(stdout)
      }
    )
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
