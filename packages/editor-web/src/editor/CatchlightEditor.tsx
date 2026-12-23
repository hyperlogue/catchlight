/** A close moves the screen to a live session before an effect frees the old replica. */
import { opensLayers, opensModel, ProtocolError } from "@catchlight/editor-core";
import type { Editor, ParamId, Session, SessionInfo } from "@catchlight/editor-core";
import {
  AnimationsPanel,
  ManualSwitch,
  RoomProvider,
  ScenePanel,
  AssetsPanel,
  EditingProvider,
  useEditing,
  WorkspaceModes,
  EditingBar,
  MeshTools,
  MeshInspector,
  RecordingInspector,
  RecordingKeys,
  meshBounds,
  fitCamera,
  BindingsPanel,
  ARTWORK_ACCEPT,
  ControlsPanel,
  Disclosure,
  EditorProvider,
  EmptyState,
  ExpressionsPanel,
  ExtensionsPanel,
  FileOpen,
  FileSave,
  ProjectList,
  Icon,
  IconButton,
  Modal,
  ModelHealth,
  NodeTree,
  MotionToggle,
  ParamsPanel,
  PresenceProvider,
  PropertiesPanel,
  ReviewPanel,
  ReviewProvider,
  ReviewStatus,
  useReview,
  SearchField,
  SessionList,
  WeldsPanel,
  downloadName,
  keptInProject,
  saveState,
  kindIcons,
  kindLabels,
  useEditor,
  useFileSave,
  useProjectLibrary,
  useLayerImport,
  useParams,
  usePosePublisher,
  usePlayingClip,
  usePoseSweep,
  useSelection,
  useSessions,
  useViewportCamera,
  useWorkspaceActions,
  usePanelSize,
  useDismissMenus,
  usePreviewExport,
  captureCanvas,
  useVersions,
  useVersionView,
  VersionBanner,
  VersionSelect,
} from "../lib/index.js";
import type { IconName, ProjectLibraryState, Reviewer, SaveOutcome, VersionsState, VersionView } from "../lib/index.js";
import { useCallback, useEffect, useId, useRef, useState } from "react";
import type { CSSProperties, ReactNode } from "react";
import { Stage, Environment } from "./stage.js";
import { CommandPalette, Shortcuts } from "./dialogs.js";
import { ReviewRoom } from "./review-room.js";
import { ImportPanel } from "./import-panel.js";
import { Notification } from "./notification.js";
import type { PaletteAction } from "./dialogs.js";

const logoUrl = new URL("./logo.svg", import.meta.url)
  .href;

export interface CatchlightEditorProps {
  editor: Editor;
  className?: string;
  onOpenStarter?: () => Promise<Session>;
  /**
   * How an agent joins `session`, shown in the Review tab while none is
   * attending: the host knows where its editor runs and which agents it
   * offers. Without it the tab only says that no agent is connected.
   */
  agentConnect?: (session: Session) => ReactNode;
  /**
   * The person using this tab, as the host knows them: stamped on the
   * comments they write, so a review shared by several people tells them
   * apart. Without it every person's comment reads as "You".
   */
  reviewer?: Reviewer;
  /**
   * Starts in Manual mode, the editing UI. Off, the Editor opens on the
   * review room, where the person watches what an agent made and comments.
   */
  manual?: boolean;
  /**
   * Shown across the review room under its top bar, inside the room's
   * providers, so it can use [`useRoom`] and [`useReview`]: the site's demo
   * puts the transport of its recorded session here.
   */
  banner?: ReactNode;
}

/** The Model tab lists them all. */
function migrated(warnings: readonly string[]): string | undefined {
  const [first] = warnings;
  if (first === undefined) return undefined;
  const more = warnings.length - 1;
  return more === 0 ? first : `${first} (${more} more in the Model tab.)`;
}

export function CatchlightEditor({
  editor,
  className,
  onOpenStarter,
  agentConnect,
  reviewer,
  manual,
  banner,
}: CatchlightEditorProps) {
  return (
    <div className={className ? `catchlight ${className}` : "catchlight"}>
      <EditorProvider editor={editor}>
        <Shell
          {...(onOpenStarter ? { onOpenStarter } : {})}
          {...(agentConnect ? { agentConnect } : {})}
          {...(reviewer ? { reviewer } : {})}
          manual={manual ?? false}
          banner={banner}
        />
      </EditorProvider>
    </div>
  );
}
function Shell({
  onOpenStarter,
  agentConnect,
  reviewer,
  manual: startManual,
  banner,
}: Pick<CatchlightEditorProps, "onOpenStarter" | "agentConnect" | "reviewer" | "banner"> & { manual: boolean }) {
  const editor = useEditor();
  const [manual, setManual] = useState(startManual);
  const beforeSend = useRef<((session: Session) => Promise<void>) | undefined>(undefined);
  const attachFrames = useCallback(
    (target: Session) => beforeSend.current?.(target) ?? Promise.resolve(),
    [],
  );
  const library = useProjectLibrary();
  const listed = useSessions().sessions;
  // A version open for viewing is shown in place of its model, never as a tab.
  const sessions = listed.filter((s) => !s.viewing);
  const [session, setSession] = useState<Session>();
  const current = sessions.find((s) => s.session === session?.id);
  const [reported, setProblem] = useState<{ message: string; download?: string }>();
  const retry = reported?.download;
  const [dismissedSave, dismissSave] = useState<{ session: number; rev: number }>();
  const unsaved = library.available && !reported && current?.save_problem &&
    (dismissedSave?.session !== current.session || dismissedSave.rev !== current.rev);
  const problem = reported?.message ?? (unsaved
    ? `Could not save “${current.title}” (${current.save_problem}). Keep this tab open. ` +
      (current.file ? "The editor will retry automatically." : "The editor will retry on your next edit.")
    : undefined);
  const [notice, setNotice] = useState<string>();
  /** What opening an older file changed; stays until dismissed. */
  const [migration, setMigration] = useState<{ session: number; text: string }>();
  const [closing, setClosing] = useState<number>();
  const [confirmClose, setConfirmClose] = useState<SessionInfo>();
  const [reviewAsked, setReviewAsked] = useState(0);
  const askReview = useCallback(() => setReviewAsked((n) => n + 1), []);
  const dismissed = useRef(new Set<number>());
  /** Sessions whose migration notice this page has already shown. */
  const warned = useRef(new Set<number>());
  /**
   * The first time this page shows `next`, tells what opening it changed. A
   * notice already up for `next` stays, since the page's own open and the
   * attach that follows a close can both arrive for one session.
   */
  const showMigration = useCallback((next: Session) => {
    const text = warned.current.has(next.id) ? undefined : migrated(next.openWarnings);
    if (text) warned.current.add(next.id);
    setMigration((shown) =>
      text ? { session: next.id, text } : shown?.session === next.id ? shown : undefined,
    );
  }, []);
  const request = useRef(0);
  const failed = useCallback(
    (cause: unknown) =>
      setProblem({ message: cause instanceof Error ? cause.message : String(cause) }),
    [],
  );
  const downloadProject = async (key: string) => {
    setProblem((current) => current?.download === key ? undefined : current);
    try {
      await library.download(key);
      setNotice(`Downloaded ${downloadName(key)}`);
    } catch (cause) {
      setNotice(undefined);
      setProblem({ message: cause instanceof Error ? cause.message : String(cause), download: key });
    }
  };
  const retrySave = async (active: Session) => {
    try {
      setNotice(`Saved ${downloadName(await editor.saveSession(active))}`);
    } catch (cause) {
      // The session list keeps the current storage error and the retry button visible.
      if (!(cause instanceof ProtocolError && cause.code === "io")) failed(cause);
    }
  };
  const opened = useCallback((next: Session) => {
    ++request.current;
    setProblem(undefined);
    setNotice(undefined);
    showMigration(next);
    setSession(next);
  }, [showMigration]);
  const choose = useCallback(
    (info: SessionInfo) => {
      const generation = ++request.current;
      void editor.attachSession(info).then((next) => {
        if (generation === request.current) opened(next);
      }, failed);
    },
    [editor, opened, failed],
  );
  const create = useCallback(() => {
    void editor.newSession().then(opened, failed);
  }, [editor, opened, failed]);
  const unsavedClose = useRef(new Set<number>());
  const close = useCallback(
    (info: SessionInfo) => {
      setConfirmClose(undefined);
      // Asked about above: closing it loses what its Project would not take.
      if (info.save_problem) unsavedClose.current.add(info.session);
      if (session?.id !== info.session) {
        void editor
          .closeSession(info.session, { force: unsavedClose.current.has(info.session) })
          .catch(failed);
        return;
      }
      const next = sessions.find(
        (s) => s.session !== info.session && !dismissed.current.has(s.session),
      );
      const finish = (attached?: Session) => {
        dismissed.current.add(info.session);
        ++request.current;
        setSession(attached);
        setNotice(undefined);
        setMigration(undefined);
        setClosing(info.session);
      };
      if (next) void editor.attachSession(next).then(finish, failed);
      else finish();
    },
    [session, sessions, editor, failed],
  );
  const latestClose = useRef(close);
  latestClose.current = close;
  const requestClose = useCallback(
    (info: SessionInfo) => {
      // Applying a guarded mesh draft can dirty the model before this runs.
      void editor.listSessions().then((listed) => {
        const current = listed.find((s) => s.session === info.session);
        if (!current) return;
        // What is kept in a Project is saved as it closes, unless saving fails.
        if (current.save_problem || (current.dirty && !keptInProject(current))) setConfirmClose(current);
        else latestClose.current(current);
      }, failed);
    },
    [editor, failed],
  );
  useEffect(() => {
    if (closing === undefined) return;
    setClosing(undefined);
    void editor.closeSession(closing, { force: unsavedClose.current.has(closing) }).catch(failed);
  }, [closing, editor, failed]);
  useEffect(() => {
    if (session) return;
    const first = sessions.find((s) => !dismissed.current.has(s.session));
    if (!first) return;
    let live = true;
    const generation = request.current;
    void editor.attachSession(first).then((next) => {
      if (!live || generation !== request.current) return;
      showMigration(next);
      setSession(next);
    }, failed);
    return () => {
      live = false;
    };
  }, [session, sessions, editor, failed, showMigration]);
  const versions = useVersions(session, failed, reviewer);
  const view = useVersionView(session, versions, failed);
  const shown = view.viewing?.session ?? session;
  const openVersion = useCallback(
    (number: number) => {
      const version = versions.versions.find((v) => v.version === number);
      if (version) view.open(version);
      else failed(new Error(`Version ${number} is not among this model's versions.`));
    },
    [versions.versions, view, failed],
  );
  useEffect(() => session?.onError(failed), [session, failed]);
  useEffect(() => (shown !== session ? shown?.onError(failed) : undefined), [shown, session, failed]);
  useEffect(() => {
    const before = (e: BeforeUnloadEvent) => {
      if (sessions.some((s) => s.dirty)) {
        e.preventDefault();
        e.returnValue = "";
      }
    };
    // Whatever this tab saves itself is written before it goes.
    const leaving = () => void editor.flush();
    window.addEventListener("beforeunload", before);
    window.addEventListener("pagehide", leaving);
    return () => {
      window.removeEventListener("beforeunload", before);
      window.removeEventListener("pagehide", leaving);
    };
  }, [sessions, editor]);
  useEffect(() => {
    if (!notice) return;
    const timer = setTimeout(() => setNotice(undefined), 4500);
    return () => clearTimeout(timer);
  }, [notice]);
  return (
    <PresenceProvider session={shown}>
      <EditingProvider session={shown} onError={failed} onNotice={setNotice}>
        <ReviewProvider
          session={session}
          onError={failed}
          onAttention={askReview}
          onOpenVersion={openVersion}
          onBeforeSend={attachFrames}
          {...(reviewer ? { reviewer } : {})}
        >
        {!manual && session ? (
          <RoomProvider live={session} onError={failed} {...(reviewer ? { reviewer } : {})}>
          <ReviewRoom
            live={session}
            title={current?.title}
            agentConnect={agentConnect}
            onManual={setManual}
            onError={failed}
            beforeSend={beforeSend}
            banner={banner}
            tabs={
              <nav data-catchlight-model-tabs="" aria-label="Open models">
                <SessionList.Root current={session.id} onSelect={choose} onClose={requestClose} />
              </nav>
            }
          />
          </RoomProvider>
        ) : (
        <Workspace
          manual={manual}
          onManual={setManual}
          library={{ ...library, download: downloadProject }}
          session={shown}
          live={session}
          versions={versions}
          versionView={view}
          reviewer={reviewer}
          reviewAsked={reviewAsked}
          info={current}
          onOpened={opened}
          onNew={create}
          onChoose={choose}
          onClose={requestClose}
          onError={failed}
          onNotice={setNotice}
          {...(onOpenStarter ? { onOpenStarter } : {})}
          {...(agentConnect ? { agentConnect } : {})}
        />
        )}
        </ReviewProvider>
      </EditingProvider>
      {(problem || notice || migration) && (
        <Notification>
          <div
            data-catchlight-toast=""
            data-error={problem ? "" : undefined}
            role={problem ? "alert" : "status"}
          >
            <Icon name={problem || !notice ? "warning" : "check"} />
            <span
              {...(problem
                ? { "data-catchlight-problem": "" }
                : { "data-catchlight-notice": "" })}
            >
              {problem ?? notice ?? migration?.text}
              {retry && current?.file === retry && current.save_problem
                ? " Use Download model for a .clm copy of just this model and its artwork."
                : null}
            </span>
            {retry && (
              <button type="button" onClick={() => void downloadProject(retry)}>
                Retry download
              </button>
            )}
            {unsaved && session && (
              <button type="button" onClick={() => void retrySave(session)}>
                Retry save
              </button>
            )}
            <IconButton
              icon="close"
              label="Dismiss notification"
              onClick={() => {
                if (unsaved) dismissSave({ session: current.session, rev: current.rev });
                setProblem(undefined);
                setNotice(undefined);
                setMigration(undefined);
              }}
            />
          </div>
        </Notification>
      )}
      {confirmClose && (
        <CloseDialog
          info={confirmClose}
          onCancel={() => setConfirmClose(undefined)}
          onClose={() => close(confirmClose)}
          onError={failed}
        />
      )}
    </PresenceProvider>
  );
}
function CloseDialog({
  info,
  onCancel,
  onClose,
  onError,
}: {
  info: SessionInfo;
  onCancel: () => void;
  onClose: () => void;
  onError: (cause: unknown) => void;
}) {
  const editor = useEditor();
  const [session, setSession] = useState<Session>();
  useEffect(() => {
    let live = true;
    void editor.attachSession(info).then((s) => {
      if (live) setSession(s);
    }, onError);
    return () => {
      live = false;
    };
  }, [editor, info, onError]);
  return (
    <Modal title="Save your changes?" onClose={onCancel}>
      <p>
        {info.save_problem
          ? `“${info.title}” could not be saved: ${info.save_problem}`
          : `“${info.title}” has changes that haven’t been saved.`}
      </p>
      {session && (
        <FileSave.Root
          session={session}
          defaultName={downloadName(info.file ?? info.title)}
          onSaved={onClose}
          onError={onError}
        >
          Save and close
        </FileSave.Root>
      )}
      <div data-catchlight-dialog-actions="">
        <button type="button" onClick={onCancel}>
          Keep editing
        </button>
        <button type="button" data-catchlight-danger="" onClick={onClose}>
          Close without saving
        </button>
      </div>
    </Modal>
  );
}
type WorkspaceProps = {
  manual: boolean;
  onManual: (on: boolean) => void;
  library: ProjectLibraryState;
  /** What the stage shows: the live model, or a version of it read-only. */
  session: Session | undefined;
  /** The model being edited, whose review and versions these are. */
  live: Session | undefined;
  versions: VersionsState;
  versionView: VersionView;
  reviewer: Reviewer | undefined;
  info: SessionInfo | undefined;
  onOpened: (s: Session) => void;
  onNew: () => void;
  onChoose: (s: SessionInfo) => void;
  onClose: (s: SessionInfo) => void;
  onError: (e: unknown) => void;
  onNotice: (s: string) => void;
  onOpenStarter?: () => Promise<Session>;
  agentConnect?: (session: Session) => ReactNode;
  /** Bumped each time review asks to be shown. */
  reviewAsked: number;
};
function Workspace({
  manual,
  onManual,
  library,
  session,
  live,
  versions,
  versionView,
  reviewer,
  reviewAsked,
  info,
  onOpened,
  onNew,
  onChoose,
  onClose,
  onError,
  onNotice,
  onOpenStarter,
  agentConnect,
}: WorkspaceProps) {
  const editor = useEditor();
  const { node, select } = useSelection();
  const editing = useEditing()!;
  const actions = useWorkspaceActions(session, onError);
  const modelView = useViewportCamera();
  const meshView = useViewportCamera();
  const view = editing.mode === "mesh" ? meshView : modelView;
  const { save } = useFileSave(session);
  const [tool, setTool] = useState<"select" | "hand">("select");
  const mesh = editing.mode === "mesh";
  const setMesh = (next: boolean) =>
    editing.requestMode(next ? "mesh" : "arrange");
  const [grid, setGrid] = useState(false);
  const [left, setLeft] = useState<"structure" | "assets">("structure");
  const [right, setRight] = useState<"properties" | "model" | "review">("properties");
  const review = useReview();
  const [dock, setDock] = useState<
    "params" | "bindings" | "controls" | "expressions" | "animations" | "scene"
  >("params");
  const [dockOpen, setDockOpen] = useState(true);
  const [focus, setFocus] = useState(false);
  const [search, setSearch] = useState("");
  const { param, selectParam: setParam } = editing;
  const [dialog, setDialog] = useState<"save" | "commands" | "help" | "layers" | "projects">();
  const viewing = versionView.viewing;
  const [saveVersionAsked, setSaveVersionAsked] = useState(0);
  const askSaveVersion = () => {
    if (live && !viewing) setSaveVersionAsked((n) => n + 1);
  };
  const [dragOver, setDragOver] = useState(false);
  const [mobilePanel, setMobilePanel] = useState<"structure" | "properties">();
  const structurePanelId = useId();
  const propertiesPanelId = useId();
  const panelTrigger = useRef<HTMLButtonElement | null>(null);
  const togglePanel = (panel: "structure" | "properties", trigger: HTMLButtonElement) => {
    panelTrigger.current = trigger;
    setMobilePanel((open) => open === panel ? undefined : panel);
  };
  const file = useRef<HTMLInputElement>(null);
  const art = useRef<HTMLInputElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const workspace = useRef<HTMLDivElement>(null);
  const focusCanvas = useCallback(() => {
    const meshCanvas = workspace.current?.querySelector<SVGSVGElement>("[data-catchlight-mesh-canvas] > svg");
    (meshCanvas ?? canvas.current)?.focus();
  }, []);
  const closePanel = useCallback(() => {
    setMobilePanel(undefined);
    if (document.querySelector("dialog[open]")) return;
    const trigger = panelTrigger.current;
    if (trigger?.getClientRects().length && !trigger.matches(":disabled") &&
      !trigger.closest("[inert]") && getComputedStyle(trigger).visibility !== "hidden")
      trigger.focus();
    else focusCanvas();
  }, [focusCanvas]);
  useDismissMenus(workspace);
  useEffect(() => {
    if (mesh && document.activeElement === canvas.current) focusCanvas();
  }, [mesh, focusCanvas]);
  useEffect(() => {
    if (mobilePanel === "structure" && (mesh || editing.busy)) closePanel();
  }, [mobilePanel, mesh, editing.busy, closePanel]);
  useEffect(() => {
    const queries = [matchMedia("(max-width: 1000px)"), matchMedia("(max-width: 600px)")];
    const close = () => { if (mobilePanel) closePanel(); };
    queries.forEach((query) => query.addEventListener("change", close));
    return () => queries.forEach((query) => query.removeEventListener("change", close));
  }, [mobilePanel, closePanel]);
  useEffect(() => {
    if (!mobilePanel) return;
    const id = mobilePanel === "structure" ? structurePanelId : propertiesPanelId;
    const panel = document.getElementById(id);
    if (!panel) return;
    const controls = () => [...panel.querySelectorAll<HTMLElement>(
      'button, input, select, textarea, summary, a[href], [tabindex]',
    )].filter((element) => element.tabIndex >= 0 && !element.matches(":disabled") &&
      !element.closest("[inert]") && element.getClientRects().length > 0 &&
      getComputedStyle(element).visibility !== "hidden");
    controls()[0]?.focus();
    const keydown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || document.querySelector("dialog[open]")) return;
      if (event.key === "Escape") {
        event.preventDefault();
        closePanel();
      } else if (event.key === "Tab") {
        const items = controls();
        const first = items[0], last = items[items.length - 1];
        if (!panel.contains(document.activeElement) ||
          document.activeElement === (event.shiftKey ? first : last)) {
          event.preventDefault();
          (event.shiftKey ? last : first)?.focus();
        }
      }
    };
    document.addEventListener("keydown", keydown);
    return () => document.removeEventListener("keydown", keydown);
  }, [mobilePanel, structurePanelId, propertiesPanelId, closePanel]);
  useEffect(() => {
    // Threads stay where they were read while the selection moves under them.
    if (right === "review") return;
    workspace.current
      ?.querySelector(
        '[data-catchlight-panel="right"] [data-catchlight-panel-scroll]',
      )
      ?.scrollTo({ top: 0 });
  }, [node, session, right, editing.mode]);
  const showReview = useCallback(() => {
    setRight("review");
    setFocus(false);
    if (matchMedia("(max-width: 600px)").matches) setMobilePanel("properties");
  }, []);
  useEffect(() => {
    if (reviewAsked > 0) showReview();
  }, [reviewAsked, showReview]);
  const commentOnSelection = () =>
    review?.compose(node ? { kind: "node", node } : { kind: "model" });
  const structureSize = usePanelSize("structure", 248, 180, 400, "x");
  const propertiesSize = usePanelSize("properties", 304, 256, 460, "x", -1);
  const dockSize = usePanelSize("posing tools", 220, 110, 420, "y", -1);
  const capture = usePreviewExport(canvas);
  const captureStage = useCallback(() => captureCanvas(canvas.current), []);
  const sweep = usePoseSweep(session, param);
  const playingClip = usePlayingClip(session);
  const fit = useCallback(() => {
    if (editing.mesh) {
      const element = workspace.current?.querySelector(
        "[data-catchlight-mesh-canvas]",
      );
      if (element) {
        const bounds = meshBounds(editing.mesh);
        const next = fitCamera(
          bounds,
          { width: element.clientWidth, height: element.clientHeight },
        );
        if (next) {
          view.setCamera(next);
          view.onFit(next, bounds);
        }
      }
    } else if (session) view.fit(session);
  }, [session, view, editing.mesh]);
  useEffect(() => {
    sweep.setPlaying(false);
    if (editing.mode === "record") {
      setDock("bindings");
      setDockOpen(true);
    } else if (editing.mode === "arrange") setDock("params");
  }, [editing.mode]);
  const saved = useCallback(
    (outcome: SaveOutcome) => {
      onNotice(
        outcome.downloaded
          ? `Downloaded ${downloadName(outcome.key)}`
          : `Saved ${downloadName(outcome.key)}`,
      );
      setDialog(undefined);
    },
    [onNotice],
  );
  const quickSave = useCallback(() => {
    if (viewing) return;
    const run = () => {
      if (session)
        // A tab that keeps its own Projects has nothing to save; what a person wants from it is the file.
        if (info && keptInProject(info) && !library.available) void editor.saveSession(session).catch(onError);
        else void save(downloadName(info?.file ?? info?.title ?? "untitled")).then(saved, onError);
    };
    if (editing.mesh?.dirty) editing.guard(run);
    else run();
  }, [editor, session, info, save, saved, onError, editing, viewing, library.available]);
  useEffect(() => {
    setSearch("");
  }, [session]);
  const zoom = (factor: number) =>
    view.setCamera({
      ...view.camera,
      height: Math.min(1e7, Math.max(0.001, view.camera.height / factor)),
    });
  const exportPng = () =>
    editing.guard(
      () =>
        void capture(downloadName(info?.title ?? "model")).then(
          () => onNotice("Preview exported as PNG"),
          onError,
        ),
    );
  const openModel = () => editing.guard(() => file.current?.click());
  const layerImport = useLayerImport();
  const importLayers = () => editing.guard(() => setDialog("layers"));
  const latestEditing = useRef(editing);
  latestEditing.current = editing;
  const startImport = () =>
    editing.guard(() => {
      void layerImport.start().then((imported) => {
        if (!imported) return;
        setDialog((open) => (open === "layers" ? undefined : open));
        const { mesh, busy } = latestEditing.current;
        if (mesh?.dirty || busy) onNotice("The import is ready in its own tab.");
        else onOpened(imported);
      });
    });
  const newModel = () => editing.guard(onNew);
  const importImages = () => editing.guard(() => art.current?.click());
  const saveCopy = () => editing.guard(() => setDialog("save"));
  const downloads = library.available && !!info && keptInProject(info);
  const showProjects = () => editing.guard(() => setDialog("projects"));
  const downloadProject = () => {
    const key = info?.file;
    if (key) void library.download(key);
  };
  const commands: PaletteAction[] = [
    {
      name: "Open model…",
      detail: library.available ? "Load a .clm or .clp file" : "Load a .clm file",
      icon: "group",
      key: "⌘ O",
      run: openModel,
    },
    ...(library.available
      ? ([
          {
            name: "Your projects…",
            detail: "Models kept in this browser",
            icon: "group",
            run: showProjects,
          },
          {
            name: "Download project",
            detail: "A .clp file with everything in it",
            icon: "download",
            run: downloadProject,
            disabled: !info || !keptInProject(info),
          },
        ] satisfies PaletteAction[])
      : []),
    {
      name: "New model",
      detail: "Start with an empty canvas",
      icon: "plus",
      run: newModel,
    },
    {
      name: downloads ? "Download model" : "Save model",
      detail: "Download a .clm file",
      icon: "save",
      key: "⌘ S",
      run: quickSave,
      disabled: !session,
    },
    {
      name: "Import from layers…",
      detail: "Rig a See-through PSD or folder",
      icon: "spark",
      run: importLayers,
    },
    {
      name: "Import artwork…",
      detail: "PNG, TGA or WebP images",
      icon: "upload",
      run: importImages,
      disabled: !session,
    },
    {
      name: "Export preview",
      detail: "Save the current view as PNG",
      icon: "download",
      run: () => void exportPng(),
      disabled: !session,
    },
    {
      name: "Fit model in view",
      detail: "Frame the complete model",
      icon: "fit",
      key: "F",
      run: fit,
      disabled: !session,
    },
    {
      name: "Reset pose",
      detail: "Restore every param to its default",
      icon: "reset",
      run: actions.resetPose,
      disabled: !session || mesh,
    },
    {
      name: "Undo",
      detail: "Undo the last model edit",
      icon: "undo",
      key: "⌘ Z",
      run: actions.undo,
      disabled: !actions.canUndo,
    },
    {
      name: "Redo",
      detail: "Restore an undone edit",
      icon: "redo",
      key: "⇧ ⌘ Z",
      run: actions.redo,
      disabled: !actions.canRedo,
    },
    {
      name: "Edit mesh on artwork",
      detail: "Place vertices without stretching the image",
      icon: "mesh",
      key: "M",
      run: () => setMesh(!mesh),
      disabled:
        !session ||
        (!mesh && (editing.info?.kind !== "part" || !editing.info.texture)),
    },
    {
      name: node ? "Comment on selection" : "Comment on the model",
      detail: "Start a review thread for your agent",
      icon: "comment",
      key: "C",
      run: commentOnSelection,
      disabled: !session,
    },
    {
      name: "Send review to agent",
      detail: review?.unsent ? `${review.unsent} unsent` : "Nothing new to send",
      icon: "send",
      run: () => void review?.send(),
      disabled: !review?.unsent,
    },
    {
      name: "Show review",
      detail: "Threads and agent status",
      icon: "comment",
      run: showReview,
      disabled: !session,
    },
    {
      name: "Save version…",
      detail: "Keep the model as it is now, to come back to",
      icon: "history",
      key: "⌥ ⌘ S",
      run: askSaveVersion,
      disabled: !live || !!viewing,
    },
    ...(viewing
      ? [
          {
            name: "Back to current",
            detail: "Stop viewing the saved version",
            icon: "history" as const,
            run: versionView.back,
          },
          {
            name: "Restore this version",
            detail: "Replace the model with it, as one undoable edit",
            icon: "history" as const,
            run: () => void versionView.restore(),
          },
        ]
      : []),
    {
      name: "Toggle focus mode",
      detail: "Make room for the canvas",
      icon: "panel",
      key: "⇧ F",
      run: () => setFocus(!focus),
    },
  ];
  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      const target = e.target as HTMLElement | null;
      const typing =
        target?.matches("input,textarea,select") || target?.isContentEditable;
      const mod = e.ctrlKey || e.metaKey;
      const key = e.key.toLowerCase();
      if (dialog || document.querySelector("dialog[open]")) return;
      if (mod && key === "k") {
        e.preventDefault();
        setDialog("commands");
        return;
      }
      // By code: Option+S types "ß" on a Mac.
      if (mod && e.altKey && e.code === "KeyS") {
        e.preventDefault();
        askSaveVersion();
        return;
      }
      if (mod && key === "s") {
        e.preventDefault();
        if (e.shiftKey) saveCopy();
        else quickSave();
        return;
      }
      if (mod && key === "o") {
        e.preventDefault();
        openModel();
        return;
      }
      if (typing) return;
      if (mod && key === "z") {
        e.preventDefault();
        void (e.shiftKey ? actions.redo() : actions.undo());
      } else if (mod && key === "d") {
        e.preventDefault();
        void actions.duplicate();
      } else if (key === "delete" || key === "backspace") {
        e.preventDefault();
        void actions.remove();
      } else if (key === "v") setTool("select");
      else if (key === "h") setTool("hand");
      else if (key === "f") {
        e.preventDefault();
        if (e.shiftKey) setFocus(!focus);
        else fit();
      } else if (key === "m") setMesh(!mesh);
      else if (key === "r") {
        if (editing.mode !== "record") editing.requestMode("record");
        else if (editing.recording) editing.stop();
        else editing.arm();
      } else if (key === "g") setGrid(!grid);
      else if (key === "c" && !mod && session) {
        e.preventDefault();
        commentOnSelection();
      }
      else if (key === "?") setDialog("help");
      else if (key === "escape") {
        if (mesh) editing.requestMode("arrange");
        else if (editing.recording) editing.stop();
        else select(undefined);
        setMobilePanel(undefined);
      } else if (key === "+" || key === "=") {
        e.preventDefault();
        zoom(1.2);
      } else if (key === "-") {
        e.preventDefault();
        zoom(1 / 1.2);
      } else if (node && target?.closest("[data-catchlight-stage]")) {
        const n = e.shiftKey ? 10 : 1;
        const delta: Record<string, [number, number]> = {
          arrowleft: [-n, 0],
          arrowright: [n, 0],
          arrowup: [0, n],
          arrowdown: [0, -n],
        };
        if (delta[key]) {
          e.preventDefault();
          void actions.nudge(...delta[key]);
        }
      }
    };
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  });
  const menuItem = (
    label: string,
    icon: IconName,
    action: () => unknown,
    disabled = false,
    shortcut?: string,
  ) => (
    <button
      type="button"
      disabled={disabled}
      onClick={(e) => {
        e.currentTarget.closest("details")?.removeAttribute("open");
        action();
      }}
    >
      <Icon name={icon} />
      <span>{label}</span>
      {shortcut && <kbd>{shortcut}</kbd>}
    </button>
  );
  return (
    <div
      ref={workspace}
      style={
        {
          "--cl-panel-width": `${structureSize.size}px`,
          "--cl-properties-width": `${propertiesSize.size}px`,
          "--cl-dock-height": `${dockSize.size}px`,
        } as CSSProperties
      }
      data-catchlight-workspace=""
      data-viewing={viewing ? "" : undefined}
      data-mode={editing.mode}
      data-recording={editing.recording ? "" : undefined}
      data-focus={focus ? "" : undefined}
      data-dock-open={dockOpen ? "" : undefined}
      data-mobile-panel={mobilePanel}
    >
      <header data-catchlight-toolbar="">
        <a
          data-catchlight-brand=""
          href="#"
          aria-label="Catchlight home"
          onClick={(e) => {
            e.preventDefault();
            setDialog("commands");
          }}
        >
          <img
            data-catchlight-logo=""
            src={logoUrl}
            alt=""
            width="20"
            height="20"
          />
          <span data-catchlight-wordmark="">catchlight</span>
        </a>
        <div data-catchlight-main-menus="">
          <details data-catchlight-menu="">
            <summary>
              File
              <Icon name="down" width="11" height="11" />
            </summary>
            <div role="group" aria-label="File actions">
              {menuItem("New model", "plus", newModel)}
              {menuItem("Open model…", "group", openModel, false, "⌘ O")}
              {menuItem("Import from layers…", "spark", importLayers)}
              {menuItem("Import artwork…", "upload", importImages, !session)}
              <hr />
              {menuItem("Save", "save", quickSave, !session, "⌘ S")}
              {menuItem("Save as…", "save", saveCopy, !session)}
              {menuItem(
                "Export preview…",
                "download",
                () => void exportPng(),
                !session,
              )}
            </div>
          </details>
          <details data-catchlight-menu="">
            <summary>
              Edit
              <Icon name="down" width="11" height="11" />
            </summary>
            <div>
              {menuItem("Undo", "undo", actions.undo, !actions.canUndo, "⌘ Z")}
              {menuItem(
                "Redo",
                "redo",
                actions.redo,
                !actions.canRedo,
                "⇧ ⌘ Z",
              )}
              <hr />
              {menuItem(
                "Duplicate",
                "duplicate",
                actions.duplicate,
                !actions.canDuplicate,
                "⌘ D",
              )}
              {menuItem(
                "Delete",
                "trash",
                actions.remove,
                !actions.canRemove,
                "⌫",
              )}
            </div>
          </details>
        </div>
        <nav data-catchlight-model-tabs="" aria-label="Open models">
          <SessionList.Root
            current={live?.id}
            onSelect={(s) => editing.guard(() => onChoose(s))}
            onClose={(s) => editing.guard(() => onClose(s))}
          />
          <IconButton
            data-catchlight-new=""
            icon="plus"
            label="New model"
            onClick={newModel}
          />
        </nav>
        {live && (
          <VersionSelect
            versions={versions}
            current={viewing?.version.version}
            onSelect={(version) => (version ? versionView.open(version) : versionView.back())}
            reviewer={reviewer}
            saveRequested={saveVersionAsked}
          />
        )}
        <div data-catchlight-history-tools="">
          <IconButton
            icon="undo"
            label="Undo (Ctrl/⌘ Z)"
            disabled={!actions.canUndo || actions.busy || editing.busy || !!viewing}
            onClick={actions.undo}
          />
          <IconButton
            icon="redo"
            label="Redo (Ctrl/⌘ Shift Z)"
            disabled={!actions.canRedo || actions.busy || editing.busy || !!viewing}
            onClick={actions.redo}
          />
        </div>
        <button
          type="button"
          data-catchlight-command-trigger=""
          onClick={() => setDialog("commands")}
        >
          <Icon name="search" width="15" height="15" />
          <span>Search</span>
          <kbd>⌘ K</kbd>
        </button>
        <ReviewStatus onOpen={showReview} />
        {live && <ManualSwitch on={manual} onChange={onManual} />}
        <span data-catchlight-save-state="">
          <i
            data-dirty={
              editing.mesh?.dirty || (!viewing && info && saveState(info).attention) ? "" : undefined
            }
          />
          {viewing
            ? "Viewing a saved version"
            : session
            ? editing.mesh?.dirty
              ? "Mesh draft · not applied"
              : info
                ? saveState(info).text
                : "No changes"
            : "No model open"}
        </span>
        <button
          type="button"
          data-catchlight-save=""
          disabled={!session || !!viewing}
          onClick={quickSave}
        >
          <Icon name={downloads ? "download" : "save"} width="15" height="15" />
          {downloads ? "Download" : "Save"}
          <span data-catchlight-save-label=""> model</span>
        </button>
        <label data-catchlight-hidden-file="">
          <FileOpen.Root ref={file} onOpened={onOpened} onError={onError} />
        </label>
        <input
          ref={art}
          type="file"
          accept={ARTWORK_ACCEPT}
          multiple
          aria-label="Import artwork"
          data-catchlight-hidden-file=""
          onChange={(e) => {
            const files = Array.from(e.currentTarget.files ?? []);
            e.currentTarget.value = "";
            editing.guard(() => {
              void actions.importImages(files);
            });
          }}
        />
      </header>
      {mobilePanel && (
        <button
          type="button"
          data-catchlight-panel-scrim=""
          aria-label="Dismiss side panel"
          onClick={closePanel}
        />
      )}
      <aside
        id={structurePanelId}
        data-catchlight-panel="left"
        inert={mesh || editing.busy || !!viewing}
        role={mobilePanel === "structure" ? "dialog" : undefined}
        aria-modal={mobilePanel === "structure" ? true : undefined}
        aria-label="Structure"
      >
        <div data-catchlight-resize="left" {...structureSize.handle} />
        <div data-catchlight-panel-tabs="">
          <button
            type="button"
            data-active={left === "structure" ? "" : undefined}
            onClick={() => setLeft("structure")}
          >
            Structure
          </button>
          <button
            type="button"
            data-active={left === "assets" ? "" : undefined}
            onClick={() => setLeft("assets")}
          >
            Artwork
          </button>
          <IconButton
            icon="close"
            label="Close structure panel"
            data-catchlight-mobile-only=""
            onClick={closePanel}
          />
        </div>
        {left === "structure" ? (
          <>
            <div data-catchlight-tree-tools="">
              <SearchField
                label="Search nodes"
                placeholder="Find a node…"
                value={search}
                onValueChange={setSearch}
              />
              <details data-catchlight-menu="">
                <summary aria-label="Add node">
                  <Icon name="plus" />
                </summary>
                <div>
                  {(
                    [
                      "group",
                      "part",
                      "composite",
                      "mesh_group",
                      "motion_response",
                    ] as const
                  ).map((kind) => (
                    <button
                      type="button"
                      key={kind}
                      disabled={!session}
                      onClick={(e) => {
                        e.currentTarget
                          .closest("details")
                          ?.removeAttribute("open");
                        void actions.add(kind);
                      }}
                    >
                      <Icon name={kindIcons[kind]} />
                      <span>{kindLabels[kind]}</span>
                    </button>
                  ))}
                </div>
              </details>
            </div>
            <div data-catchlight-tree-scroll="">
              {session ? (
                <NodeTree.Root
                  session={session}
                  filter={search}
                  onError={onError}
                />
              ) : (
                <EmptyState icon="group" title="No model open">
                  Open or create a model to inspect its node tree.
                </EmptyState>
              )}
            </div>
            <div data-catchlight-tree-footer="">
              <button
                type="button"
                data-catchlight-import-artwork=""
                onClick={importImages}
                disabled={!session}
              >
                <Icon name="upload" width="15" height="15" />
                Import artwork
              </button>
              <IconButton
                icon="duplicate"
                label="Duplicate selected node"
                disabled={!actions.canDuplicate}
                onClick={actions.duplicate}
              />
              <IconButton
                icon="trash"
                label="Delete selected node"
                disabled={!actions.canRemove}
                onClick={actions.remove}
              />
            </div>
          </>
        ) : (
          <div data-catchlight-panel-scroll="">
            {session ? (
              <AssetsPanel session={session} />
            ) : (
              <EmptyState icon="part" title="No artwork yet">
                Open a model or create a new one to import your images.
              </EmptyState>
            )}
            <button
              type="button"
              data-catchlight-action=""
              data-catchlight-import-artwork=""
              disabled={!session}
              onClick={importImages}
            >
              <Icon name="upload" />
              Import artwork
            </button>
          </div>
        )}
      </aside>
      <main data-catchlight-center="">
        <EditingBar />
        {mesh && <MeshTools />}
        <div
          data-catchlight-stage-wrap=""
          data-drop={dragOver ? "" : undefined}
          onDragOver={(e) => {
            if (e.dataTransfer.types.includes("Files")) {
              e.preventDefault();
              setDragOver(true);
            }
          }}
          onDragLeave={(e) => {
            if (!e.currentTarget.contains(e.relatedTarget as Node))
              setDragOver(false);
          }}
          onDrop={(e) => {
            e.preventDefault();
            setDragOver(false);
            const files = Array.from(e.dataTransfer.files);
            editing.guard(() => {
              const model = opensModel(files);
              if (model)
                void model
                  .arrayBuffer()
                  .then((bytes) => editor.openFile(new Uint8Array(bytes), model.name))
                  .then(onOpened, onError);
              else if (opensLayers(files)) {
                setDialog("layers");
                if (!layerImport.busy) void layerImport.chooseLayers(files);
              }
              else if (session) void actions.importImages(files);
              else
                onError(
                  new Error(
                    "Create a model first, then drop your artwork here.",
                  ),
                );
            });
          }}
        >
          <div data-catchlight-canvas-toolbar="">
            <WorkspaceModes />
            <div data-catchlight-canvas-actions="">
              <button
                type="button"
                data-catchlight-panel-toggle="structure"
                aria-label="Toggle structure panel"
                aria-expanded={mobilePanel === "structure"}
                aria-controls={structurePanelId}
                disabled={mesh || editing.busy}
                onClick={(event) => togglePanel("structure", event.currentTarget)}
              >
                <Icon name="group" />
                <span>Parts</span>
              </button>
              <button
                type="button"
                data-catchlight-panel-toggle="properties"
                aria-label="Toggle properties panel"
                aria-expanded={mobilePanel === "properties"}
                aria-controls={propertiesPanelId}
                onClick={(event) => togglePanel("properties", event.currentTarget)}
              >
                <Icon name="settings" />
                <span>Properties</span>
              </button>
              <div data-catchlight-tool-group="">
                <IconButton
                  icon="grid"
                  label="Show grid (G)"
                  aria-pressed={grid}
                  disabled={mesh}
                  onClick={() => setGrid(!grid)}
                />
                <IconButton
                  icon="panel"
                  label="Focus mode (Shift F)"
                  aria-pressed={focus}
                  onClick={() => setFocus(!focus)}
                />
              </div>
            </div>
          </div>
          {viewing && (
            <VersionBanner
              version={viewing.version}
              busy={versions.busy}
              onRestore={() => void versionView.restore()}
              onBack={versionView.back}
            />
          )}
          <Stage
            session={session}
            view={modelView}
            meshView={meshView}
            tool={tool}
            grid={grid}
            canvas={canvas}
            onError={onError}
          />
          {session && !mesh && (
            <>
              <div data-catchlight-scene-label="">
                <span>SCENE</span>
                <span>/</span>
                {editing.info?.name ?? info?.title}
              </div>
              <div data-catchlight-canvas-tools="">
                <IconButton
                  icon="select"
                  label="Select and move (V)"
                  aria-pressed={tool === "select"}
                  onClick={() => setTool("select")}
                />
                <IconButton
                  icon="hand"
                  label="Pan (H)"
                  aria-pressed={tool === "hand"}
                  onClick={() => setTool("hand")}
                />
              </div>
            </>
          )}
          <div data-catchlight-zoom-tools="">
            <IconButton
              icon="minus"
              label="Zoom out"
              onClick={() => zoom(1 / 1.2)}
            />
            <button
              type="button"
              data-catchlight-zoom=""
              onClick={fit}
              title="Fit model in view"
            >
              {view.zoom === undefined
                ? "100%"
                : `${Math.round(view.zoom * 100)}%`}
            </button>
            <IconButton icon="plus" label="Zoom in" onClick={() => zoom(1.2)} />
            <IconButton
              data-catchlight-fit=""
              icon="fit"
              label="Fit model (F)"
              onClick={fit}
              disabled={!session}
            />
          </div>
          {!session && (
            <div data-catchlight-welcome="">
              <span data-catchlight-welcome-symbol="">
                <img
                  data-catchlight-logo=""
                  src={logoUrl}
                  alt=""
                  width="56"
                  height="56"
                />
              </span>
              <p data-catchlight-eyebrow="">REAL-TIME 2.5D CHARACTER ENGINE</p>
              <h1>
                Your characters,
                <br />
                <em>brought to life.</em>
              </h1>
              <div>
                <button type="button" data-primary="" onClick={newModel}>
                  <Icon name="plus" />
                  Create a model
                </button>
                <button type="button" onClick={openModel}>
                  <Icon name="group" />
                  Open a model
                </button>
                <button type="button" onClick={importLayers}>
                  <Icon name="spark" />
                  Import from layers
                </button>
              </div>
              {onOpenStarter && (
                <button
                  type="button"
                  data-catchlight-text-button=""
                  onClick={() => void onOpenStarter().then(onOpened, onError)}
                >
                  Open starter model{" "}
                  <Icon name="arrow" width="14" height="14" />
                </button>
              )}
              {library.projects.length > 0 && (
                <button type="button" data-catchlight-text-button="" onClick={showProjects}>
                  Your projects ({library.projects.length}){" "}
                  <Icon name="arrow" width="14" height="14" />
                </button>
              )}
              <small>
                Or drop a .clm file or a See-through PSD anywhere on the canvas
              </small>
            </div>
          )}
          {dragOver && (
            <div data-catchlight-drop-hint="">
              <Icon name="upload" width="30" height="30" />
              <strong>Drop files to open or import</strong>
              <span>Model files, See-through layers or PNG / TGA artwork</span>
            </div>
          )}
          {session && (
            <div data-catchlight-canvas-hint="">
              <kbd>Space</kbd> + drag to pan<span>·</span>Scroll to zoom
            </div>
          )}
        </div>
        <section
          data-catchlight-dock=""
          data-open={dockOpen ? "" : undefined}
          aria-label="Posing tools"
        >
          {dockOpen && (
            <div data-catchlight-resize="dock" {...dockSize.handle} />
          )}
          <div data-catchlight-dock-header="">
            <div data-catchlight-panel-tabs="">
              <button
                type="button"
                data-active={dock === "params" ? "" : undefined}
                onClick={() => {
                  setDock("params");
                  setDockOpen(true);
                }}
              >
                <Icon name="settings" width="14" height="14" />
                Params
              </button>
              <button
                type="button"
                data-active={dock === "bindings" ? "" : undefined}
                onClick={() => {
                  setDock("bindings");
                  setDockOpen(true);
                }}
              >
                <Icon name="link" width="14" height="14" />
                {editing.mode === "record" ? "Keypoints" : "Bindings"}
              </button>
              {editing.mode !== "record" && (
                <>
                  <button
                    type="button"
                    data-active={dock === "controls" ? "" : undefined}
                    onClick={() => {
                      setDock("controls");
                      setDockOpen(true);
                    }}
                  >
                    <Icon name="control" width="14" height="14" />
                    Controls
                  </button>
                  <button
                    type="button"
                    data-active={dock === "expressions" ? "" : undefined}
                    onClick={() => {
                      setDock("expressions");
                      setDockOpen(true);
                    }}
                  >
                    <Icon name="face" width="14" height="14" />
                    Expressions
                  </button>
                  <button
                    type="button"
                    data-active={dock === "animations" ? "" : undefined}
                    onClick={() => {
                      setDock("animations");
                      setDockOpen(true);
                    }}
                  >
                    <Icon name="film" width="14" height="14" />
                    Animations
                  </button>
                  <button
                    type="button"
                    data-active={dock === "scene" ? "" : undefined}
                    onClick={() => {
                      setDock("scene");
                      setDockOpen(true);
                    }}
                  >
                    <Icon name="composite" width="14" height="14" />
                    Scene
                  </button>
                </>
              )}
            </div>
            <div data-catchlight-dock-actions="">
              <button
                type="button"
                disabled={!session || !param || editing.mode !== "arrange" || sweep.held}
                title={sweep.held ? "A motion response moves this param. Pause motion to sweep it." : undefined}
                aria-pressed={sweep.playing}
                onClick={() => sweep.setPlaying(!sweep.playing)}
              >
                <Icon
                  name={sweep.playing ? "pause" : "play"}
                  width="13"
                  height="13"
                />
                {sweep.playing ? "Stop sweep" : "Play sweep"}
              </button>
              {playingClip !== undefined && (
                <button
                  type="button"
                  data-catchlight-clip-stop=""
                  title={`Stop the animation “${playingClip}”`}
                  onClick={() => session?.stop()}
                >
                  <Icon name="stop" width="13" height="13" />
                  <span>Stop {playingClip}</span>
                </button>
              )}
              {session && (
                <DrivenMotionToggle session={session} editing={editing.mode !== "arrange"} />
              )}
              <IconButton
                data-catchlight-pose-reset=""
                icon="reset"
                label="Reset pose"
                disabled={!session || mesh}
                onClick={actions.resetPose}
              />
              <IconButton
                icon={dockOpen ? "down" : "chevron"}
                label={
                  dockOpen ? "Collapse posing tools" : "Expand posing tools"
                }
                onClick={() => setDockOpen(!dockOpen)}
              />
            </div>
          </div>
          {dockOpen && (
            <div data-catchlight-dock-body="">
              {mesh ? (
                <p data-catchlight-mesh-pose-held="">
                  Pose held while editing topology. Apply or cancel your mesh to
                  return.
                </p>
              ) : session ? (
                dock === "params" ? (
                  <ParamsPanel
                    key={session.id}
                    session={session}
                    selected={param}
                    onSelect={setParam}
                    onSelectNode={select}
                    onError={onError}
                  />
                ) : editing.mode === "record" ? (
                  <RecordingKeys />
                ) : dock === "controls" ? (
                  <ControlsPanel
                    key={session.id}
                    session={session}
                    onError={onError}
                    selected={node}
                    onSelectNode={select}
                  />
                ) : dock === "expressions" ? (
                  <ExpressionsPanel key={session.id} session={session} onError={onError} />
                ) : dock === "scene" ? (
                  <ScenePanel key={session.id} session={session} selected={node} onError={onError} />
                ) : dock === "animations" ? (
                  <AnimationsPanel key={session.id} session={session} onError={onError} />
                ) : (
                  <BindingsPanel
                    session={session}
                    node={node}
                    param={param}
                    onError={onError}
                  />
                )
              ) : (
                <p data-catchlight-empty="">
                  Open a model to edit params, bindings, and controls.
                </p>
              )}
            </div>
          )}
        </section>
      </main>
      <aside
        id={propertiesPanelId}
        data-catchlight-panel="right"
        role={mobilePanel === "properties" ? "dialog" : undefined}
        aria-modal={mobilePanel === "properties" ? true : undefined}
        aria-label="Properties"
      >
        <div data-catchlight-resize="right" {...propertiesSize.handle} />
        <div data-catchlight-panel-tabs="">
          <button
            type="button"
            data-active={
              right === "properties" ||
              (right === "model" && editing.mode !== "arrange")
                ? ""
                : undefined
            }
            onClick={() => setRight("properties")}
          >
            Properties
          </button>
          <button
            type="button"
            disabled={editing.mode !== "arrange"}
            data-active={
              right === "model" && editing.mode === "arrange" ? "" : undefined
            }
            onClick={() => setRight("model")}
          >
            Model
          </button>
          <button
            type="button"
            data-catchlight-review-tab=""
            data-active={right === "review" ? "" : undefined}
            data-attention={review?.replied ? "" : undefined}
            onClick={() => setRight("review")}
          >
            Review
            {!!review && review.replied + review.unsent > 0 && (
              <small>{review.replied + review.unsent}</small>
            )}
          </button>
          <IconButton
            icon="close"
            label="Close properties panel"
            data-catchlight-mobile-only=""
            onClick={closePanel}
          />
        </div>
        <div data-catchlight-panel-scroll="" inert={!!viewing && right !== "review"}>
          {session && live ? (
            right === "review" ? (
              <ReviewPanel
                session={live}
                connect={agentConnect?.(live)}
                capture={captureStage}
              />
            ) : mesh ? (
              <MeshInspector />
            ) : editing.mode === "record" ? (
              <RecordingInspector />
            ) : right === "properties" ? (
              <>
                {!!editing.emptiedSlots.length && (
                  <div data-catchlight-warning="" role="status">
                    Mesh applied. Reassign slots:{" "}
                    {editing.emptiedSlots.join(", ")}. Open the Slots section
                    below.
                  </div>
                )}
                <PropertiesPanel session={session} onError={onError} />
              </>
            ) : (
              <>
                <ModelHealth session={session} />
                <Disclosure title="Connections">
                  <WeldsPanel session={session} onError={onError} />
                </Disclosure>
                <Disclosure title="Extensions" defaultOpen={false}>
                  <ExtensionsPanel session={session} onError={onError} />
                </Disclosure>
              </>
            )
          ) : (
            <EmptyState title="No model open">
              Node properties and model diagnostics appear here.
            </EmptyState>
          )}
        </div>
      </aside>
      <footer data-catchlight-status="">
        <div>
          <span data-catchlight-status-title="">
            {info?.title ?? "No model open"}
          </span>
          <span data-catchlight-status-selection="">
            {node ? `selected ${node.split("/").pop()}` : "Nothing selected"}
          </span>
        </div>
        <div>
          <Environment />
          <IconButton
            icon="help"
            label="Keyboard shortcuts (?)"
            onClick={() => setDialog("help")}
          />
        </div>
      </footer>
      {session && <PosePublisher session={session} />}
      {dialog === "save" && session && (
        <Modal title="Save a copy" onClose={() => setDialog(undefined)}>
          <p data-catchlight-hint="">
            Your .clm file contains the complete model and its artwork.
          </p>
          <FileSave.Root
            session={session}
            defaultName={downloadName(
              info?.file ?? info?.title ?? "untitled.clm",
            )}
            onSaved={saved}
            onError={onError}
          >
            Save model
          </FileSave.Root>
        </Modal>
      )}
      {dialog === "projects" && (
        <Modal title="Your projects" onClose={() => setDialog(undefined)}>
          <p data-catchlight-hint="">
            {library.projects.length > 0
              ? "Kept in this browser and saved as you edit. Download a .clp file to take one elsewhere."
              : "Nothing is kept here yet. A model is kept in this browser from its first edit."}
          </p>
          <ProjectList.Root
            downloadProject={library.download}
            onOpened={(opened) => {
              setDialog(undefined);
              onOpened(opened);
            }}
            onError={onError}
          />
        </Modal>
      )}
      {dialog === "layers" && (
        <ImportPanel
          layerImport={layerImport}
          onImport={startImport}
          onClose={() => setDialog(undefined)}
        />
      )}
      {dialog === "commands" && (
        <CommandPalette
          session={session}
          actions={commands}
          onClose={() => setDialog(undefined)}
        />
      )}
      {dialog === "help" && <Shortcuts onClose={() => setDialog(undefined)} />}
    </div>
  );
}
function PosePublisher({ session }: { session: Session }) {
  usePosePublisher(session);
  return null;
}

/** Shown only for a model with a param a motion response drives. */
function DrivenMotionToggle({ session, editing }: { session: Session; editing: boolean }) {
  const driven = useParams(session).some((p) => p.driven_by);
  return driven ? <MotionToggle session={session} editing={editing} /> : null;
}
