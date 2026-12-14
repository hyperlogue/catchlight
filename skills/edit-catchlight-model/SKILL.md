---
name: edit-catchlight-model
description: Edit and rig characters in Catchlight `.clp` projects, or inspect and preview `.clm` models in the Catchlight Editor, sharing the session with the user's Editor window. Use when the user mentions Catchlight, a `.clp` or `.clm` file, or asks you to work on a character in the editor.
---

Run `catchlight-editor-cli guide` once per session and follow it: it covers
starting or finding the editor, choosing a session, reading the model, editing
it while the user watches, and saving. It comes from the installed binary, so it
always matches the commands available.

If `catchlight-editor-cli` is not on `PATH`, run the latest release with npm and
use that same prefix for every later command:

```sh
npx --yes @catchlight/editor-cli@latest guide
```

With Bun:

```sh
bunx @catchlight/editor-cli@latest guide
```

Or install both binaries, the `catchlight-editor` app and the
`catchlight-editor-cli` client (Linux and macOS; Windows uses `install.ps1` from
the same release with `irm … | iex`):

```sh
curl -fsSL https://github.com/hyperlogue/catchlight/releases/latest/download/install.sh | sh
```

Open a `.clp` project to edit it. A `.clm` opens read-only. To edit one,
run `catchlight-editor-cli session fork` and save the copy to an unused
project path with `catchlight-editor-cli save /absolute/path/character.clp`.
Use `export` to produce a playable `.clm`.

Once you are on a session, run `catchlight-editor-cli review listen`. It
returns at once; each time the user sends comments from their Editor, a notice
arrives in your session with the `review fetch --attachments-dir <dir>` command
to run. Do not wait or poll in between. If `listen` exits 5, your harness
cannot receive notices: run
`catchlight-editor-cli review watch --attachments-dir <dir>` in the background
instead; it returns with the comments. Act only on exit 0 of `fetch` or
`watch`; on 4 or 1 run `review fetch` again, as the guide's review section
explains. Open every image it saved before acting. Change the model, answer
each thread with `catchlight-editor-cli review reply <thread> -m "…" --key <k>`,
adding `--attach <image>` when a `preview --out` render shows the result, and,
if you used `watch`, watch again. When a batch of threads is done, save a
version and point the replies at it: `--save-version <label>` on the first
reply saves it, `--version <n>` on the others references it, and the user can
open it from the reply. Repeat a failed reply with the same `--key`. Leave
resolving to the user.

Use `catchlight-editor-cli help <command>` for a command's flags.
