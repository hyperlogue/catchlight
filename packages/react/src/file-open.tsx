/**
 * Opens a picked model, or rigs a picked See-through PSD or its layer files.
 * The input is reset so picking the same file again fires again.
 */

import type { Session } from "@catchlight/core";
import type { ChangeEvent, ComponentProps } from "react";

import { useEditor } from "./editor-context.js";

// `onError` is also a DOM event on every element; this one wins.
export interface FileOpenRootProps
  extends Omit<ComponentProps<"input">, "type" | "onChange" | "onError"> {
  onOpened?: (session: Session) => void;
  onError?: (cause: unknown) => void;
}

export function FileOpenRoot({ onOpened, onError, ...rest }: FileOpenRootProps) {
  const editor = useEditor();

  const handleChange = (event: ChangeEvent<HTMLInputElement>): void => {
    const files = Array.from(event.currentTarget.files ?? []);
    event.currentTarget.value = "";
    if (files.length === 0) return;
    void (async () => {
      try {
        onOpened?.(await editor.openFiles(files));
      } catch (cause) {
        if (onError) onError(cause);
        else console.warn("catchlight: opening the file failed", cause);
      }
    })();
  };

  return (
    <input
      type="file"
      accept=".clm,.psd,.json,.png"
      multiple
      data-catchlight-file-open=""
      onChange={handleChange}
      {...rest}
    />
  );
}

export const FileOpen = { Root: FileOpenRoot };
