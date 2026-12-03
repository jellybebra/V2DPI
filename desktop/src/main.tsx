import { createRoot } from "react-dom/client"
import "@fontsource-variable/inter/wght.css"
import "./style.css"
import App from "./App"

document.documentElement.classList.toggle("windows", navigator.platform.startsWith("Win"))

createRoot(document.getElementById("root")!).render(<App />)
