# @catchlight/editor-core

Web-platform glue for Catchlight editor sessions, backends and storage. It
builds on `@catchlight/player`, its peer, and exports all of it too. A page
that only plays characters needs the player alone.

The package includes a release-built WASM runtime at
`@catchlight/editor-core/wasm`. It has the player's classes, so load it in
place of the player's.
Importing the package root does not load or initialize it.
`@catchlight/editor-core/fakes` provides test doubles.

```sh
npm install @catchlight/editor-core @catchlight/player
```

Initialize the runtime explicitly in your browser application:

```ts
import { Editor, InTabBackend, MemoryStorage } from '@catchlight/editor-core';
import init, * as wasm from '@catchlight/editor-core/wasm';

await init();
const editor = await Editor.create(
  wasm,
  new InTabBackend(new wasm.CatchlightEditor(), new MemoryStorage(), {
    clp: async () => {
      const clp = await import('@catchlight/editor-core/clp');
      await clp.default();
      return clp;
    },
  }),
);
```

Projects autosave to IndexedDB by default, falling back to memory when
IndexedDB is unavailable. The `clp` loader initializes SQLite on demand
for `.clp` import and export. Omit it if you only use the browser library.

The default initializer loads the adjacent `catchlight_bg.wasm` asset. Bundlers
such as Vite emit that asset with the JavaScript. Serve it as `application/wasm`
for streaming compilation. For custom hosting, pass
`await init({ module_or_path: new URL('/assets/catchlight.wasm', location.href) })`.
The binary is exported as
`@catchlight/editor-core/wasm/catchlight_bg.wasm` for asset copying or bundler
URL imports. Keep the loader and binary from the same release.

You can still pass a custom implementation of `WasmModule` to `Editor.create`.
React hosts can pass the resulting editor to `CatchlightEditor` from
`@catchlight/editor-web`, importing `@catchlight/editor-web/theme.css` for its theme.

[Project and demo](https://github.com/hyperlogue/catchlight#readme).
Licensed under MIT OR Apache-2.0; license texts and third-party notices are
included in the published package.
