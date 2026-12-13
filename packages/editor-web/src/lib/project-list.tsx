/**
 * The Projects this tab keeps for itself: listed, opened, renamed, deleted
 * and downloaded as `.clp` files. An editor whose backend keeps its Projects
 * has none to show here.
 */

import type { Session } from "@catchlight/editor-core";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { ComponentProps, FormEvent } from "react";

import { useEditor } from "./editor-context.js";
import { downloadBytes } from "./file-save.js";
import { useSessions } from "./sessions.js";

export interface KeptProject {
  key: string;
  /** The key without its extension. */
  name: string;
  /** Open in this editor: it can be shown and downloaded, not renamed or deleted. */
  open: boolean;
}

export interface ProjectLibraryState {
  available: boolean;
  projects: KeptProject[];
  refresh(): Promise<void>;
  open(key: string): Promise<Session>;
  rename(key: string, name: string): Promise<string>;
  remove(key: string): Promise<void>;
  download(key: string): Promise<void>;
}

export function useProjectLibrary(): ProjectLibraryState {
  const editor = useEditor();
  const { sessions } = useSessions();
  const [keys, setKeys] = useState<string[]>([]);

  const request = useRef(0);
  const refresh = useCallback(async (): Promise<void> => {
    const generation = ++request.current;
    const listed = await editor.listProjects();
    if (generation === request.current) setKeys(listed);
  }, [editor]);

  // A session's first edit is what puts it in the library.
  useEffect(() => {
    void refresh().catch((cause: unknown) => {
      console.warn("catchlight: listing projects failed", cause);
    });
  }, [refresh, sessions]);

  return useMemo(() => {
    const open = new Set(sessions.map((info) => info.file));
    return {
      available: editor.keepsProjects,
      projects: keys.map((key) => ({ key, name: projectName(key), open: open.has(key) })),
      refresh,
      open: (key) => editor.openSession(key),
      rename: async (key, name) => {
        const to = await editor.renameProject(key, name);
        await refresh();
        return to;
      },
      remove: async (key) => {
        await editor.deleteProject(key);
        await refresh();
      },
      download: async (key) => downloadBytes(await editor.exportProject(key), key),
    };
  }, [editor, keys, sessions, refresh]);
}

export function projectName(key: string): string {
  return key.replace(/\.clp$/i, "");
}

// `onError` is also a DOM event on every element; this one wins.
export interface ProjectListRootProps extends Omit<ComponentProps<"ul">, "children" | "onError"> {
  onOpened?: (session: Session) => void;
  onError?: (cause: unknown) => void;
  downloadProject?: (key: string) => Promise<void>;
}

export function ProjectListRoot({ onOpened, onError, downloadProject, ...rest }: ProjectListRootProps) {
  const library = useProjectLibrary();
  const [asking, setAsking] = useState<{ key: string; what: "rename" | "delete" }>();
  const [busy, setBusy] = useState(false);

  const run = (work: () => Promise<unknown>): void => {
    if (busy) return;
    setBusy(true);
    void work()
      .then(
        () => setAsking(undefined),
        (cause: unknown) => {
          if (onError) onError(cause);
          else console.warn("catchlight: the project could not be changed", cause);
        },
      )
      .finally(() => setBusy(false));
  };

  const rename = (key: string) => (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const name = new FormData(event.currentTarget).get("name");
    if (typeof name !== "string" || name.trim() === "" || name.trim() === projectName(key)) {
      setAsking(undefined);
      return;
    }
    run(() => library.rename(key, name.trim()));
  };

  return (
    <ul data-catchlight-project-list="" {...rest}>
      {library.projects.map(({ key, name, open }) => (
        <li data-catchlight-project="" data-open={open ? "" : undefined} key={key}>
          {asking?.key === key && asking.what === "rename" ? (
            <form data-catchlight-project-rename="" onSubmit={rename(key)}>
              <input name="name" aria-label={`New name for ${name}`} defaultValue={name} autoFocus disabled={busy} />
              <button type="submit" disabled={busy}>
                Rename
              </button>
              <button type="button" onClick={() => setAsking(undefined)} disabled={busy}>
                Cancel
              </button>
            </form>
          ) : asking?.key === key ? (
            <>
              <span>Delete {name}? This cannot be undone.</span>
              <button
                type="button"
                data-catchlight-project-delete=""
                disabled={busy}
                onClick={() => run(() => library.remove(key))}
              >
                Delete
              </button>
              <button type="button" onClick={() => setAsking(undefined)} disabled={busy}>
                Cancel
              </button>
            </>
          ) : (
            <>
              <button
                type="button"
                data-catchlight-project-open=""
                disabled={busy}
                onClick={() => run(async () => onOpened?.(await library.open(key)))}
              >
                {name}
              </button>
              {open && <small>Open</small>}
              <button
                type="button"
                aria-label={`Download ${name} as a .clp file`}
                disabled={busy}
                onClick={() => run(() => (downloadProject ?? library.download)(key))}
              >
                Download
              </button>
              <button
                type="button"
                aria-label={`Rename ${name}`}
                disabled={busy || open}
                onClick={() => setAsking({ key, what: "rename" })}
              >
                Rename
              </button>
              <button
                type="button"
                aria-label={`Delete ${name}`}
                disabled={busy || open}
                onClick={() => setAsking({ key, what: "delete" })}
              >
                Delete
              </button>
            </>
          )}
        </li>
      ))}
    </ul>
  );
}

export const ProjectList = { Root: ProjectListRoot };
