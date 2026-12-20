import { createRoot } from "react-dom/client";
import { BrowserApp } from "./app";
import { loadServerTheme } from "@/lib/theme";
import { ErrorScreen, watchErrors } from "./health";

const root = document.getElementById("root");
if (!root) throw new Error("Mint's browser root is missing.");
watchErrors();
void loadServerTheme();
createRoot(root).render(<ErrorScreen><BrowserApp /></ErrorScreen>);
