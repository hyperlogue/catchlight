import type { Editor } from "@catchlight/editor-core";
import { createContext, useCallback, useContext, useSyncExternalStore } from "react";
import type { ReactNode } from "react";

const EditorContext = createContext<Editor | undefined>(undefined);

export interface EditorProviderProps {
  editor: Editor;
  children?: ReactNode;
}

export function EditorProvider({ editor, children }: EditorProviderProps): ReactNode {
  return <EditorContext.Provider value={editor}>{children}</EditorContext.Provider>;
}

/** Throws without an `EditorProvider`. */
export function useEditor(): Editor {
  const editor = useContext(EditorContext);
  if (!editor) throw new Error("no <EditorProvider>: every catchlight hook needs an Editor");
  return editor;
}

/**
 * `"webgpu"` or `"webgl2"` once the first viewport has a device, for display.
 * The device can arrive before this subscribes: WebGL2 resolves within a
 * microtask of the first attach.
 */
export function useGpuTier(): string | undefined {
  const editor = useEditor();
  const subscribe = useCallback((changed: () => void) => editor.onGpuChanged(changed), [editor]);
  return useSyncExternalStore(subscribe, () => editor.gpuTier());
}
