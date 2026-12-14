# @catchlight/editor-web

A React 19 editor for Catchlight characters. `CatchlightEditor` is the finished
editor with a default theme; the hooks and unstyled parts it is made of are
exported beside it.

```sh
npm install @catchlight/editor-web @catchlight/editor-core @catchlight/player react react-dom
```

```tsx
import type { Editor } from '@catchlight/editor-core';
import { CatchlightEditor } from '@catchlight/editor-web';
import '@catchlight/editor-web/theme.css';

export function App({ editor }: { editor: Editor }) {
  return <CatchlightEditor editor={editor} />;
}
```

The host makes `editor`, choosing its backend and initializing the WASM runtime
in `@catchlight/editor-core/wasm` as in the
[editor-core example](https://github.com/hyperlogue/catchlight/blob/main/packages/editor-core/README.md).
To build your own editor, pass `editor` to `EditorProvider` and compose the
unstyled parts without the theme.

This package has no native server or application launcher; those are in
`@catchlight/editor`.

[Project and demo](https://github.com/hyperlogue/catchlight#readme).
Licensed under MIT OR Apache-2.0; license texts and third-party notices are
included in the published package.
