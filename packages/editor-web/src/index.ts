/**
 * `@catchlight/editor-web`: the assembled editor with its default theme, and
 * the hooks and unstyled parts it is made of. Theme through the `--cl-*` custom
 * properties on `.catchlight`; rules live in `@layer catchlight`, so any
 * unlayered host rule wins.
 */

export { CatchlightEditor } from "./editor/CatchlightEditor.js";
export type { CatchlightEditorProps } from "./editor/CatchlightEditor.js";

/** Hosts must `import "@catchlight/editor-web/theme.css"`; `CatchlightEditor` is unstyled without it. */
export const themeStylesheet = "@catchlight/editor-web/theme.css";

export * from "./parts/index.js";
