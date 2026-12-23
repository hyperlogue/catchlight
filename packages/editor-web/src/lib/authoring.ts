/** Queries key on their arguments too, so a changed selection reads immediately. */
import { COMMAND_BYTES } from "@catchlight/editor-core";
import type {
  NodeId,
  NodeKind,
  ResponseBody,
  Session,
  SessionEditCommand,
  SessionReplicaQueryCommand,
  StatusInfo,
  TextureEncoding,
  TreeNode,
} from "@catchlight/editor-core";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useRevision } from "./replica.js";
import type { IconName } from "./controls.js";

export type ErrorHandler = (cause: unknown) => void;

/** Responses are ordered by request and cannot overwrite a newer session's status. */
export function useSessionStatus(session: Session | undefined) {
  const [status, setStatus] = useState<StatusInfo>();
  useEffect(() => {
    setStatus(undefined);
    if (!session) return;
    let request = 0,
      live = true;
    const refresh = () => {
      const current = ++request;
      void session
        .queryServer({ cmd: "session_get" })
        .then((body) => {
          if (live && current === request && body.result === "status") setStatus(body.status);
        })
        .catch(() => {
          if (live && current === request) setStatus(undefined);
        });
    };
    const unsubscribe = session.subscribe(refresh);
    refresh();
    return () => {
      live = false;
      unsubscribe();
    };
  }, [session]);
  return status;
}
export function useCommand(session: Session, onError: ErrorHandler) {
  const [pending, setPending] = useState(0);
  const live = useRef({ session, onError });
  live.current = { session, onError };
  const run = useCallback(
    async (
      command: SessionEditCommand,
      attachments?: readonly (readonly [string, Uint8Array])[],
    ): Promise<ResponseBody | undefined> => {
      setPending((n) => n + 1);
      try {
        return attachments || COMMAND_BYTES[command.cmd]
          ? await live.current.session.sendWith(command, attachments ?? [])
          : await live.current.session.send(command);
      } catch (cause) {
        live.current.onError(cause);
        return undefined;
      } finally {
        setPending((n) => n - 1);
      }
    },
    [],
  );
  return { run, busy: pending > 0 };
}
export function useModelQuery<R extends ResponseBody["result"]>(
  session: Session,
  command: SessionReplicaQueryCommand,
  result: R,
): Extract<ResponseBody, { result: R }> {
  const rev = useRevision(session);
  const key = JSON.stringify(command);
  return useMemo(() => {
    const body = session.query(JSON.parse(key) as SessionReplicaQueryCommand);
    if (body.result !== result) throw new Error(`Could not read ${result}.`);
    return body as Extract<ResponseBody, { result: R }>;
  }, [session, rev, key, result]);
}
export function flattenTree(root: TreeNode): TreeNode[] {
  return [root, ...root.children.flatMap(flattenTree)];
}
export const kindLabels: Record<NodeKind, string> = {
  group: "Group",
  part: "Part",
  composite: "Composite",
  mesh_group: "Mesh group",
  motion_response: "Motion response",
};
export const kindIcons: Record<NodeKind, IconName> = {
  group: "group",
  part: "part",
  composite: "composite",
  mesh_group: "mesh",
  motion_response: "response",
};

/** For a file input that takes artwork. */
export const ARTWORK_ACCEPT = ".png,.tga,.webp";

/** How a file's bytes are encoded, by its extension; undefined for a file that is not artwork. */
export function artworkEncoding(name: string): TextureEncoding | undefined {
  const extension = /\.(png|tga|webp)$/i.exec(name)?.[1];
  return extension?.toLowerCase() as TextureEncoding | undefined;
}

/** A part whose image cannot be read is removed. Multiple images import in tree order. */
export async function importArtwork(
  session: Session,
  files: readonly File[],
  parent: NodeId,
): Promise<NodeId | undefined> {
  let last: NodeId | undefined;
  for (const file of files) {
    const encoding = artworkEncoding(file.name);
    if (!encoding)
      throw new Error("Choose PNG, TGA or WebP artwork. Open a .clm file to load a complete model.");
    const created = await session.send({
      cmd: "node_add",
      parent,
      kind: "part",
      name: file.name.replace(/\.[^.]+$/, ""),
    });
    if (created.result !== "node") throw new Error("The image part could not be created.");
    try {
      await session.sendWith(
        {
          cmd: "texture_add",
          node: created.node,
          encoding,
        },
        [["texture", new Uint8Array(await file.arrayBuffer())]],
      );
      await session.send({
        cmd: "mesh_generate",
        node: created.node,
        mode: { mode: "grid", cols: 2, rows: 2 },
      });
      last = created.node;
    } catch (cause) {
      await session.send({ cmd: "node_delete", node: created.node });
      throw cause;
    }
  }
  return last;
}
