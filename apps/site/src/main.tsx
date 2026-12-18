import { createRoot } from "react-dom/client";
import "./site.css";
import "./home.css";
import { Home } from "./home.js";
import { report, showLoading } from "./loading.js";

// index.html chooses the page before the first paint.
if (document.documentElement.dataset.page === "home") {
  createRoot(document.getElementById("editor")!).render(<Home />);
} else {
  const mode = new URLSearchParams(location.search).get("demo");
  const demo = mode === "face" || mode === "lipsync" || mode === "scene"
    ? import("./performance.js").then(({ start }) => start(mode))
    : import("./demo.js").then(({ start }) => start());
  void demo.catch(cause => {
    showLoading("Could not open Catchlight", "Reload the page to try again.");
    document.getElementById("loading-progress")?.setAttribute("hidden", "");
    report(cause);
  });
}
