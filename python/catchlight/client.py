"""A blocking client over one transport.

Paths are made absolute before they are sent, because a relative key would
resolve against the server's root rather than this script's directory.
"""

from __future__ import annotations

import json
import os
import warnings
from collections.abc import Iterable, Iterator, Mapping, Sequence
from contextlib import contextmanager
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, TypeVar

from .protocol_gen import (
    Camera,
    CheckAll,
    CheckGet,
    CheckMotion,
    CheckRest,
    CheckRun,
    CheckSeams,
    Command,
    MotionCheck,
    ResponseBodyCheckMotion,
    ResponseBodyCheckRest,
    ResponseBodyCheckRun,
    ResponseBodyCheckSeams,
    RestCheck,
    SeamsCheck,
    ErrorCode,
    EditApply,
    EditCommand,
    EditValidate,
    EditOp,
    EditGoto,
    EditHistoryGet,
    ModelAt,
    ModelDiff,
    LimitInfo,
    ModelExport,
    SceneGet,
    SceneSet,
    ScenePanel,
    SceneApply,
    SceneAsset,
    CastGet,
    CastUpdate,
    ResponseBodyScene,
    ResponseBodyCasts,
    Undo,
    Redo,
    Status,
    ExtensionDelete,
    ExtensionGet,
    ExtensionInfo,
    ExtensionKey,
    ExtensionRef,
    ExtensionWarningInfo,
    ExtensionWarnings,
    ClipInfo,
    ClipList,
    ZoneInfo,
    LandmarkInfo,
    ControlMappingInfo,
    ExpressionDelete,
    ExpressionGroup,
    ExpressionInfo,
    ExpressionList,
    ExpressionSet,
    ExpressionSetting,
    HumanoidGet,
    HumanoidMap,
    HumanoidMarkZone,
    HumanoidMarkLandmark,
    HumanoidUnmap,
    HumanoidUnmarkZone,
    HumanoidUnmarkLandmark,
    VisemeAddStandard,
    ResponseBodyClips,
    ResponseBodyExpression,
    ResponseBodyExpressionDeleted,
    ResponseBodyExpressions,
    ResponseBodyExtensionWarnings,
    ResponseBodyHumanoid,
    ResponseBodyHumanoidMapped,
    ResponseBodyHumanoidZoneMarked,
    ResponseBodyHumanoidZoneUnmarked,
    ResponseBodyHumanoidLandmarkMarked,
    ResponseBodyHumanoidLandmarkUnmarked,
    ResponseBodyHumanoidUnmapped,
    ResponseBodyVisemesAdded,
    ExtensionSetBytes,
    ExtensionSetJson,
    ExtensionSetMaintained,
    Extensions,
    CommandExtensionSet,
    ImportJson,
    ImportTexture,
    NodeAdd,
    NodeKindArg,
    NodeId,
    LiveInput,
    ParamPose,
    Preview,
    PreviewBackground,
    ReplyErr,
    ReplyOk,
    ResponseBody,
    ExtensionValueInfoBytes,
    ExtensionValueInfoJson,
    ExtensionValueInfoMaintained,
    ResponseBodyExtension,
    ResponseBodyExtensions,
    ResponseBodyNode,
    ResponseBodyPreview,
    ResponseBodySaved,
    ResponseBodySession,
    ResponseBodySessionFork,
    ResponseBodyModelExport,
    ResponseBodyEditResults,
    ResponseBodyEditValidated,
    ResponseBodyEditHistory,
    ResponseBodyModelDiff,
    ResponseBodyTexture,
    ResponseBodyReview,
    ResponseBodyReviewAcked,
    ResponseBodyReviewClaimed,
    ResponseBodyReviewFetched,
    ResponseBodyReviewImage,
    ResponseBodyReviewPending,
    ResponseBodyReviewThread,
    ResponseBodyVersion,
    ResponseBodyVersions,
    Review,
    ReviewAuthor,
    ReviewAuthorAgent,
    ReviewAuthorHuman,
    ReviewAck,
    ReviewClaim,
    ReviewCommentAdd,
    ReviewFetch,
    ReviewGet,
    ReviewImageAdd,
    ReviewImageGet,
    ReviewIdentity,
    ReviewPoll,
    ReviewRelease,
    ReviewSubmit,
    ReviewTarget,
    ReviewTargetModel,
    ReviewThread,
    ReviewThreadAdd,
    ReviewThreadSet,
    ThreadId,
    ThreadStatus,
    ExportClm,
    ExportTextures,
    Save,
    SessionClose,
    SessionId,
    SessionNew,
    SessionFork,
    SessionSourceClm,
    SessionSourceJson,
    SessionSourceManifest,
    SessionOpen,
    TexId,
    TextureAdd,
    TextureAlpha,
    TextureEncoding,
    VersionAccept,
    VersionSupersede,
    VersionGet,
    VersionInfo,
    VersionList,
    VersionOpen,
    VersionRestore,
    VersionSave,
    BindingAdd,
    BindingCellWrite,
    BindingCellsGet,
    BindingCellsSet,
    BindingCellsUnset,
    BindingDelete,
    BindingInfo,
    BindingInterpolationSet,
    BindingKeyDelete,
    BindingKeyInsert,
    BindingKeyMove,
    BindingList,
    BindingTarget,
    CameraKey,
    CharacterJobCancel,
    CharacterJobCreate,
    CharacterJobFileGet,
    CharacterJobFileGive,
    CharacterJobFileSelect,
    CharacterJobGet,
    CharacterJobInfo,
    CharacterJobRepaint,
    CharacterJobRig,
    CharacterJobRun,
    CharacterJobSettingsSet,
    ClipData,
    ClipFrames,
    ClipLane,
    ClipRemove,
    ClipRecipe,
    ClipRender,
    ClipSet,
    ExportManifest,
    ExpressionArtDraw,
    ExpressionArtKind,
    GeometryField,
    GeometryGet,
    ImageModelGet,
    ImageModelSet,
    ImageService,
    IndexRange,
    Interpolate,
    JobServiceChoice,
    BriefGet,
    BriefInfo,
    BriefSet,
    PreferencesAdd,
    PreferencesGet,
    PreferencesSet,
    CharacterJobSettingsSet,
    JobSettings,
    JobUnit,
    MaskAdd,
    MaskDelete,
    MaskMode,
    MeshGet,
    MeshInfo,
    MeshSet,
    ModelGet,
    MotionResponse,
    MotionResponseSet,
    NodeDelete,
    NodeDuplicate,
    NodePatch,
    NodeReorder,
    NodeReparent,
    NodeSet,
    NodeTree,
    ParamDelete,
    ParamId,
    ParamSet,
    Presence,
    PresenceGet,
    PresenceSet,
    PreviewOptions,
    Rename,
    RenameId,
    ResponseBodyBindingCells,
    ResponseBodyBindings,
    ResponseBodyBrief,
    ResponseBodyCharacterJob,
    ResponseBodyCharacterJobFile,
    ResponseBodyCharacterJobRepainted,
    ResponseBodyCharacterJobRigged,
    ResponseBodyCharacterJobRun,
    ResponseBodyClipRemoved,
    ResponseBodyClipRender,
    ResponseBodyClipSet,
    ResponseBodyEmptied,
    ResponseBodyExpressionArt,
    ResponseBodyGeometrySample,
    ResponseBodyImageModel,
    ResponseBodyMeshInfo,
    ResponseBodyModelStructure,
    ResponseBodyNudgeRender,
    ResponseBodyPresence,
    ResponseBodyReviewClip,
    ResponseBodyReviewClipPut,
    ResponseBodyReviewClipSound,
    ResponseBodyReviewClips,
    ResponseBodyReviewClipsMade,
    ResponseBodySessions,
    ResponseBodySlot,
    ResponseBodySlots,
    ResponseBodyStatus,
    ResponseBodyPreferences,
    ResponseBodyPreferencesSaved,
    ResponseBodyTextureBytes,
    ResponseBodyTextures,
    ResponseBodyTree,
    ResponseBodyTuning,
    ResponseBodyWelds,
    ReviewClip,
    ReviewClipGet,
    ReviewClipInfo,
    ReviewClipList,
    ReviewClipMake,
    ReviewClipMove,
    ProgressGet,
    ResponseBodyProgress,
    TaskProgress,
    ReviewClipPut,
    ReviewClipRemove,
    ReviewClipSoundGet,
    ReviewCommentDelete,
    ReviewCommentEdit,
    ReviewNudgeRender,
    ReviewPlace,
    ReviewStatus,
    ReviewThreadDelete,
    SessionInfo,
    SessionList,
    SlotAdd,
    SlotClear,
    SlotDelete,
    SlotFill,
    SlotId,
    SlotInfo,
    SlotPair,
    Slots,
    StatusInfo,
    TexInfo,
    TextureGet,
    TextureList,
    TreeNode,
    TuningGet,
    TuningPreview,
    TuningUpdate,
    VertexWeight,
    WeldDelete,
    WeldInfo,
    WeldSet,
    Welds,
    parse_reply,
)
from .transport import ByteTransport, Transport

__all__ = ["AGENT", "Client", "Maintained", "ProtocolError"]

_Body = TypeVar("_Body")

AGENT = ReviewIdentity(id="agent", name="agent")
"""The agent a review call acts as unless told otherwise."""


@dataclass(frozen=True)
class Maintained:
    """A maintained extension: a payload, the version of its format, and the
    reference table the editor keeps current as the model's Ids change.

    `payload` is any JSON value, or `bytes`. A reference the model lacks is
    kept, never refused.
    """

    version: int
    payload: Any
    refs: list[ExtensionRef] = field(default_factory=list)


class ProtocolError(RuntimeError):
    """The editor refused a command. `code` is what to branch on."""

    def __init__(
        self, code: ErrorCode, message: str, *,
        op_index: int | None = None, limit: LimitInfo | None = None,
    ) -> None:
        super().__init__(f"{code.value}: {message}")
        self.code = code
        self.message = message
        self.op_index = op_index
        self.limit = limit


class MigrationWarning(UserWarning):
    """Opening a model saved in an older format changed it; the message says
    how. One per kind of change, so a model with many changes warns a few
    times."""


class Client:
    """`agent` is who its edits are recorded as in the session's history, as
    review comments name it; `None` records them as the person's."""

    def __init__(self, transport: Transport, *, agent: ReviewIdentity | None = AGENT) -> None:
        self._transport = transport
        self._revisions: dict[SessionId, int] = {}
        self.agent = agent
        self._note: str | None = None

    def __enter__(self) -> Client:
        return self

    def __exit__(self, *_exc: object) -> None:
        self.close()

    def close(self) -> None:
        self._transport.close()

    # -- the one send

    @contextmanager
    def noting(self, note: str) -> Iterator[None]:
        """Every edit sent inside is kept in history with `note`, one line on
        why, and shown to the person beside who made it."""
        before, self._note = self._note, note
        try:
            yield
        finally:
            self._note = before

    def _wire(self, command: Command, note: str | None) -> dict[str, Any]:
        """An edit, or a character job's settings, goes with who sends it
        and why; any other command alone."""
        wire = command.to_wire()
        if isinstance(command, (EditCommand, CharacterJobSettingsSet)):
            stamp: dict[str, Any] = {"author": _author(self.agent).to_wire()}
            if (why := note or self._note) is not None:
                stamp["note"] = why
            wire["stamp"] = stamp
        return wire

    def send(self, command: Command, *, note: str | None = None) -> ResponseBody:
        """Raises `ProtocolError` if the editor refused the command. `note`
        is one line on why, for an edit; see `noting`."""
        reply = parse_reply(self._transport.request(self._wire(command, note)))
        if isinstance(reply, ReplyErr):
            raise ProtocolError(
                reply.code, reply.message, op_index=reply.op_index, limit=reply.limit
            )
        if not isinstance(reply, ReplyOk):
            raise ProtocolError(
                ErrorCode.BAD_REQUEST,
                f"expected a reply to {type(command).CMD}, got an event",
            )
        self._record(command, reply)
        return reply.body

    def send_with(
        self,
        command: Command,
        attachments: Mapping[str, bytes] | None = None,
        *,
        note: str | None = None,
    ) -> tuple[ResponseBody, bytes | None]:
        wire, payload = self._transport.request_with(self._wire(command, note), attachments)
        reply = parse_reply(wire)
        if isinstance(reply, ReplyErr):
            raise ProtocolError(
                reply.code, reply.message, op_index=reply.op_index, limit=reply.limit
            )
        if not isinstance(reply, ReplyOk):
            raise ProtocolError(
                ErrorCode.BAD_REQUEST,
                f"expected a reply to {type(command).CMD}, got an event",
            )
        self._record(command, reply)
        return reply.body, payload

    def revision(self, session: SessionId) -> int | None:
        return self._revisions.get(session)

    def _record(self, command: Command, reply: ReplyOk) -> None:
        """Opening a version or forking reports the resulting session’s revision."""
        if isinstance(command, SessionClose):
            self._revisions.pop(command.session, None)
            return
        if reply.rev is None:
            return
        if isinstance(reply.body, ResponseBodySessionFork):
            self._revisions[reply.body.session] = reply.rev
            self._revisions[reply.body.source.session] = reply.body.source.rev
            return
        if isinstance(reply.body, ResponseBodySession):
            self._revisions[reply.body.session] = reply.rev
            return
        session = getattr(command, "session", None)
        if session is not None:
            self._revisions[session] = reply.rev

    def require_revision(self, session: SessionId, if_rev: int | None = None) -> int:
        """An explicit guard, else the last captured revision.

        A stale known revision is kept so the server refuses the write.
        """
        if if_rev is not None:
            return if_rev
        if session not in self._revisions:
            self.send(Status(session=session))
        revision = self.revision(session)
        if revision is None:
            raise ProtocolError(ErrorCode.BAD_REQUEST, "reply omitted session revision")
        return revision

    # -- sessions

    def new(self, name: str | None = None) -> SessionId:
        """`name` is a title only; nothing addresses it."""
        return _session(self.send(SessionNew(name=name)))

    def open(self, path: str | os.PathLike[str], *, unlocked: bool = False) -> SessionId:
        """A `.clp` project opens to be edited, and a `.clm` model to be
        read: fork that to edit it. A project another program writes opens
        read-only unless `unlocked` takes the writing over.

        Over HTTP `path` is a key under the server's own root instead."""
        key = os.fspath(path) if isinstance(self._transport, ByteTransport) else _absolute(path)
        return _session(self.send(SessionOpen(path=key, unlocked=unlocked)))

    def close_session(self, session: SessionId, *, force: bool = False) -> None:
        """A session kept in a project is saved first, and stays open if
        that fails unless `force`. The edits of one kept nowhere are lost."""
        self.send(SessionClose(session=session, force=force))

    def session_list(self) -> list[SessionInfo]:
        """Every open session, the person's included."""
        return self._expect(SessionList(), ResponseBodySessions).sessions

    def status(self, session: SessionId) -> StatusInfo:
        return self._expect(Status(session=session), ResponseBodyStatus).status

    # -- output

    def save(self, session: SessionId, key: str | None = None) -> str:
        """Keeps the session in a `.clp` project at `key`, which saves it
        from then on as it is edited. With no key, waits until its project
        holds every edit."""
        return _saved(self.send(Save(session=session, path=key)))

    def export(
        self,
        session: SessionId,
        key: str,
        *,
        textures: ExportTextures | None = None,
        version: int | None = None,
    ) -> str:
        """Writes the model, or a saved `version` of it, as a `.clm` at `key`
        in the server's store, its textures as the model holds them unless
        `textures` says otherwise."""
        return _saved(self.send(ExportClm(
            session=session, path=key, textures=textures, version=version,
        )))

    def export_manifest(self, session: SessionId, key: str) -> str:
        """Writes the editable JSON manifest at `key` in the server's store,
        with its textures beside it."""
        return _saved(self.send(ExportManifest(session=session, path=key)))

    def export_to(
        self,
        session: SessionId,
        path: str | os.PathLike[str],
        *,
        textures: ExportTextures | None = None,
    ) -> str:
        """Writes the model as a `.clm` at `path`. Over HTTP the model is
        fetched and written locally."""
        target = _absolute(path)
        transport = self._transport
        if isinstance(transport, ByteTransport):
            Path(target).write_bytes(self.export_model(session, textures=textures))
            return target
        return self.export(session, target, textures=textures)

    # -- content

    def add_part(
        self,
        session: SessionId,
        parent: NodeId = "root",
        name: str | None = None,
    ) -> NodeId:
        body = self.send(
            NodeAdd(session=session, parent=parent, kind=NodeKindArg.PART, name=name)
        )
        if not isinstance(body, ResponseBodyNode):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"node_add answered {body!r}")
        return body.node

    def add_texture(
        self,
        session: SessionId,
        node: NodeId,
        path: str | os.PathLike[str],
    ) -> TexId:
        source = Path(_absolute(path))
        body, _ = self.send_with(
            TextureAdd(
                session=session,
                node=node,
                encoding=_encoding_of(source),
            ),
            {"texture": source.read_bytes()},
        )
        if not isinstance(body, ResponseBodyTexture):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"texture_add answered {body!r}")
        return body.texture

    # -- reading the model

    def node_tree(self, session: SessionId) -> TreeNode:
        return self._expect(NodeTree(session=session), ResponseBodyTree).root

    def model_structure(
        self,
        session: SessionId,
        *,
        if_rev: int | None = None,
        node: NodeId | None = None,
        detail: bool = True,
    ) -> ResponseBodyModelStructure:
        """The model as the `.clm` structure's JSON, with its textures' headers
        but not their bytes: only `node`'s subtree when given. Without
        `detail`, meshes and deform offsets are given as their counts, which
        keeps a large model under the reply limit."""
        return self._expect(
            ModelGet(session=session, if_rev=if_rev, node=node, detail=detail),
            ResponseBodyModelStructure,
        )

    def mesh(self, session: SessionId, node: NodeId, *, if_rev: int | None = None) -> MeshInfo:
        return self._expect(
            MeshGet(session=session, node=node, if_rev=if_rev), ResponseBodyMeshInfo
        ).mesh

    def geometry(
        self,
        session: SessionId,
        nodes: Sequence[NodeId],
        fields: Sequence[GeometryField],
        *,
        pose: Mapping[str, float] | None = None,
        vertices: IndexRange | None = None,
        triangles: IndexRange | None = None,
        if_rev: int | None = None,
    ) -> ResponseBodyGeometrySample:
        """Each node's mesh as `pose` deforms it, in the frames `fields` name."""
        return self._expect(
            GeometryGet(
                session=session,
                if_rev=if_rev,
                pose=[ParamPose(param=p, value=v) for p, v in (pose or {}).items()],
                nodes=list(nodes),
                fields=list(fields),
                vertices=vertices,
                triangles=triangles,
            ),
            ResponseBodyGeometrySample,
        )

    def textures(self, session: SessionId) -> list[TexInfo]:
        return self._expect(TextureList(session=session), ResponseBodyTextures).textures

    def texture_bytes(
        self, session: SessionId, texture: TexId, *, out: str | os.PathLike[str] | None = None,
    ) -> bytes:
        """A texture's bytes as the model stores them, PNG, TGA or WebP;
        written to `out` too when given."""
        body, payload = self.send_with(TextureGet(session=session, texture=texture))
        if not isinstance(body, ResponseBodyTextureBytes) or payload is None:
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"texture_get answered {body!r}")
        if out is not None:
            Path(_absolute(out)).write_bytes(payload)
        return payload

    # -- nodes

    def node_set(
        self, session: SessionId, node: NodeId, patch: NodePatch | None = None, **fields: Any
    ) -> None:
        """Changes the fields of `patch` that are set, or those given by name,
        such as `opacity=0.5`; the rest stay."""
        if patch is not None:
            fields = {**{f: getattr(patch, f) for f in patch.__dataclass_fields__}, **fields}
        self.send(NodeSet(session=session, node=node, **fields))

    def node_reparent(self, session: SessionId, node: NodeId, to: NodeId) -> None:
        self.send(NodeReparent(session=session, node=node, to=to))

    def node_reorder(self, session: SessionId, node: NodeId, index: int) -> None:
        """Moves `node` within its parent's children; the index clamps to the end."""
        self.send(NodeReorder(session=session, node=node, index=index))

    def node_duplicate(self, session: SessionId, node: NodeId) -> NodeId:
        """Copies the subtree as `node`'s next sibling, with fresh Ids; the copy's root."""
        body = self.send(NodeDuplicate(session=session, node=node))
        if not isinstance(body, ResponseBodyNode):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"node_duplicate answered {body!r}")
        return body.node

    def node_delete(self, session: SessionId, node: NodeId) -> list[TexId]:
        """The textures that went with it, which nothing else drew."""
        body = self.send(NodeDelete(session=session, node=node))
        return body.dropped if isinstance(body, ResponseBodyNode) else []

    def rename(self, session: SessionId, rename: Rename) -> None:
        """Changes an Id and every reference the model holds to it. Nothing
        outside the model follows, so addons that named the old Id break."""
        self.send(RenameId(session=session, rename=rename))

    def mask_add(
        self, session: SessionId, node: NodeId, source: NodeId, mode: MaskMode = MaskMode.MASK
    ) -> None:
        self.send(MaskAdd(session=session, node=node, source=source, mode=mode))

    def mask_delete(self, session: SessionId, node: NodeId, index: int) -> None:
        self.send(MaskDelete(session=session, node=node, index=index))

    def motion_response_set(
        self, session: SessionId, node: NodeId, response: MotionResponse
    ) -> None:
        self.send(MotionResponseSet(session=session, node=node, response=response))

    # -- params

    def param_set(
        self,
        session: SessionId,
        param: ParamId,
        *,
        name: str | None = None,
        min: float | None = None,
        max: float | None = None,
        default: float | None = None,
    ) -> None:
        """Changes what is given. Key positions are normalized, so a new range
        does not move them."""
        self.send(
            ParamSet(session=session, param=param, name=name, min=min, max=max, default=default)
        )

    def param_delete(self, session: SessionId, param: ParamId) -> None:
        self.send(ParamDelete(session=session, param=param))

    # -- bindings

    def binding_add(
        self,
        session: SessionId,
        node: NodeId,
        param: ParamId,
        target: BindingTarget,
        *,
        param_y: ParamId | None = None,
        key_positions: Sequence[Sequence[float]] | None = None,
    ) -> None:
        """An un-authored binding; each axis's normalized key positions
        default to its two ends."""
        self.send(
            BindingAdd(
                session=session,
                param=param,
                param_y=param_y,
                node=node,
                target=target,
                key_positions=None if key_positions is None else [list(k) for k in key_positions],
            )
        )

    def binding_delete(
        self,
        session: SessionId,
        node: NodeId,
        param: ParamId,
        target: BindingTarget,
        *,
        param_y: ParamId | None = None,
    ) -> None:
        self.send(
            BindingDelete(session=session, param=param, param_y=param_y, node=node, target=target)
        )

    def binding_interpolation_set(
        self,
        session: SessionId,
        node: NodeId,
        param: ParamId,
        target: BindingTarget,
        mode: Interpolate,
        *,
        param_y: ParamId | None = None,
    ) -> None:
        self.send(
            BindingInterpolationSet(
                session=session, param=param, param_y=param_y, node=node, target=target, mode=mode
            )
        )

    def bindings(self, session: SessionId, node: NodeId) -> list[BindingInfo]:
        """`node`'s bindings, each with its authored key grid."""
        return self._expect(BindingList(session=session, node=node), ResponseBodyBindings).bindings

    def binding_cells(
        self,
        session: SessionId,
        node: NodeId,
        param: ParamId,
        target: BindingTarget,
        cells: Sequence[tuple[int, int]],
        *,
        param_y: ParamId | None = None,
        include_derived: bool = False,
        vertices: IndexRange | None = None,
        if_rev: int | None = None,
    ) -> ResponseBodyBindingCells:
        """`vertices` pages a deform binding's offsets."""
        return self._expect(
            BindingCellsGet(
                session=session,
                if_rev=if_rev,
                param=param,
                param_y=param_y,
                node=node,
                target=target,
                cells=list(cells),
                include_derived=include_derived,
                vertices=vertices,
            ),
            ResponseBodyBindingCells,
        )

    def binding_cells_set(
        self,
        session: SessionId,
        node: NodeId,
        param: ParamId,
        target: BindingTarget,
        cells: Sequence[BindingCellWrite],
        *,
        param_y: ParamId | None = None,
        if_rev: int | None = None,
    ) -> None:
        """A binding the node lacks is added with its axes' two ends."""
        self.send(
            BindingCellsSet(
                session=session,
                if_rev=self.require_revision(session, if_rev),
                param=param,
                param_y=param_y,
                node=node,
                target=target,
                cells=list(cells),
            )
        )

    def binding_cells_unset(
        self,
        session: SessionId,
        node: NodeId,
        param: ParamId,
        target: BindingTarget,
        cells: Sequence[tuple[int, int]],
        *,
        param_y: ParamId | None = None,
        if_rev: int | None = None,
    ) -> None:
        """Un-authors the cells, which go back to being derived."""
        self.send(
            BindingCellsUnset(
                session=session,
                if_rev=self.require_revision(session, if_rev),
                param=param,
                param_y=param_y,
                node=node,
                target=target,
                cells=list(cells),
            )
        )

    def binding_key_insert(
        self,
        session: SessionId,
        node: NodeId,
        param: ParamId,
        target: BindingTarget,
        axis: ParamId,
        value: float,
        *,
        param_y: ParamId | None = None,
        if_rev: int | None = None,
    ) -> None:
        """Inserts a key position at normalized `value` in [0, 1] on `axis`,
        one of the binding's params."""
        self.send(
            BindingKeyInsert(
                session=session,
                if_rev=if_rev,
                param=param,
                param_y=param_y,
                node=node,
                target=target,
                axis=axis,
                value=value,
            )
        )

    def binding_key_delete(
        self,
        session: SessionId,
        node: NodeId,
        param: ParamId,
        target: BindingTarget,
        axis: ParamId,
        index: int,
        *,
        param_y: ParamId | None = None,
        if_rev: int | None = None,
    ) -> None:
        """Removes a key position and its authored cells; an axis keeps at
        least one."""
        self.send(
            BindingKeyDelete(
                session=session,
                if_rev=if_rev,
                param=param,
                param_y=param_y,
                node=node,
                target=target,
                axis=axis,
                index=index,
            )
        )

    def binding_key_move(
        self,
        session: SessionId,
        node: NodeId,
        param: ParamId,
        target: BindingTarget,
        axis: ParamId,
        index: int,
        value: float,
        *,
        param_y: ParamId | None = None,
        if_rev: int | None = None,
    ) -> None:
        """Moves a key position to normalized `value`, keeping it between its
        neighbours."""
        self.send(
            BindingKeyMove(
                session=session,
                if_rev=if_rev,
                param=param,
                param_y=param_y,
                node=node,
                target=target,
                axis=axis,
                index=index,
                value=value,
            )
        )

    # -- meshes

    def mesh_set(
        self,
        session: SessionId,
        node: NodeId,
        verts: Sequence[tuple[float, float]],
        uvs: Sequence[tuple[float, float]],
        indices: Sequence[tuple[int, int, int]],
        origin: tuple[float, float] = (0.0, 0.0),
        *,
        deform_mapping: Sequence[Sequence[VertexWeight]] | None = None,
        if_rev: int | None = None,
    ) -> list[SlotId]:
        """Replaces a part's or mesh group's mesh, re-fitting its deform
        bindings; the slots the new mesh emptied."""
        return self._expect(
            MeshSet(
                session=session,
                if_rev=if_rev,
                node=node,
                verts=list(verts),
                uvs=list(uvs),
                indices=list(indices),
                origin=origin,
                deform_mapping=None
                if deform_mapping is None
                else [list(weights) for weights in deform_mapping],
            ),
            ResponseBodyEmptied,
        ).slots

    # -- slots and welds

    def slot_add(self, session: SessionId, node: NodeId, slot: SlotId | None = None) -> SlotId:
        """Without `slot`, the editor picks a free Id."""
        return self._expect(SlotAdd(session=session, node=node, slot=slot), ResponseBodySlot).slot.slot

    def slot_fill(self, session: SessionId, node: NodeId, slot: SlotId, vertex: int) -> None:
        self.send(SlotFill(session=session, node=node, slot=slot, vertex=vertex))

    def slot_clear(self, session: SessionId, node: NodeId, slot: SlotId) -> None:
        """Unfills the slot; welds naming it skip it until it is filled again."""
        self.send(SlotClear(session=session, node=node, slot=slot))

    def slot_delete(self, session: SessionId, node: NodeId, slot: SlotId) -> None:
        """Removes the slot, and with it the weld pairs that named it."""
        self.send(SlotDelete(session=session, node=node, slot=slot))

    def slots(self, session: SessionId, node: NodeId) -> list[SlotInfo]:
        return self._expect(Slots(session=session, node=node), ResponseBodySlots).slots

    def weld_set(
        self, session: SessionId, a: NodeId, b: NodeId, pairs: Sequence[SlotPair] = ()
    ) -> None:
        """Welds two parts, replacing any weld between them. Each pair names a
        slot on `a` and one on `b`; none records the weld and joins nothing."""
        self.send(WeldSet(session=session, a=a, b=b, pairs=list(pairs)))

    def weld_delete(self, session: SessionId, a: NodeId, b: NodeId) -> None:
        self.send(WeldDelete(session=session, a=a, b=b))

    def welds(self, session: SessionId) -> list[WeldInfo]:
        return self._expect(Welds(session=session), ResponseBodyWelds).welds

    # -- complete session sources and subtree installation

    def from_file(
        self, path: str | os.PathLike[str], *, name: str | None = None,
    ) -> SessionId:
        """The new session is kept in no project until it is saved; unlike
        opening the `.clm`, it takes edits."""
        body, _ = self.send_with(
            SessionNew(name=name, source=SessionSourceClm()),
            {"model": Path(_absolute(path)).read_bytes()},
        )
        return _session(body)

    def from_json(
        self,
        structure: Mapping[str, Any] | str,
        textures: Mapping[str, str | os.PathLike[str]]
        | Iterable[tuple[str, str | os.PathLike[str]]] = (),
        *,
        name: str | None = None,
        alpha: TextureAlpha = TextureAlpha.STRAIGHT,
    ) -> SessionId:
        """Binary extensions need a CLM source; JSON lacks their payloads."""
        declared, attachments = _structure_attachments(structure, textures, alpha)
        body, _ = self.send_with(
            SessionNew(name=name, source=SessionSourceJson(textures=declared)),
            attachments,
        )
        return _session(body)

    def from_manifest(
        self, manifest_path: str | os.PathLike[str], *, name: str | None = None,
    ) -> SessionId:
        source = Path(_absolute(manifest_path))
        manifest = source.read_bytes()
        attachments: dict[str, bytes] = {"manifest": manifest}
        for reference in _texture_references(manifest, source):
            attachments[f"texture:{reference}"] = (source.parent / reference).read_bytes()
        body, _ = self.send_with(
            SessionNew(name=name, source=SessionSourceManifest()), attachments
        )
        return _session(body)

    def import_json(
        self,
        session: SessionId,
        structure: Mapping[str, Any] | str,
        textures: Mapping[str, str | os.PathLike[str]]
        | Iterable[tuple[str, str | os.PathLike[str]]] = (),
        *,
        parent: NodeId,
        if_rev: int | None = None,
        alpha: TextureAlpha = TextureAlpha.STRAIGHT,
    ) -> None:
        """Existing IDs must not collide with the installed roots."""
        declared, attachments = _structure_attachments(structure, textures, alpha)
        self.send_with(
            ImportJson(
                session=session, parent=parent,
                if_rev=self.require_revision(session, if_rev), textures=declared,
            ),
            attachments,
        )

    def fork(
        self, session: SessionId, *, name: str | None = None,
        if_rev: int | None = None,
    ) -> SessionId:
        body = self.send(SessionFork(
            session=session, if_rev=self.require_revision(session, if_rev), name=name,
        ))
        if not isinstance(body, ResponseBodySessionFork):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"session_fork answered {body!r}")
        return body.session

    def export_model(
        self, session: SessionId, *, if_rev: int | None = None,
        textures: ExportTextures | None = None,
    ) -> bytes:
        body, payload = self.send_with(ModelExport(
            session=session, if_rev=self.require_revision(session, if_rev), textures=textures,
        ))
        if not isinstance(body, ResponseBodyModelExport) or payload is None:
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"model_export answered {body!r}")
        if len(payload) != body.byte_length:
            raise ProtocolError(ErrorCode.BAD_REQUEST, "model_export byte length mismatch")
        return payload

    def scene(self, session: SessionId) -> dict[str, Any]:
        return self._expect(SceneGet(session=session), ResponseBodyScene).data

    def scene_set(
        self, session: SessionId, layout: dict[str, Any] | None, *, if_rev: int | None = None,
    ) -> dict[str, Any]:
        command = SceneSet(
            session=session, if_rev=self.require_revision(session, if_rev), layout=layout,
        )
        return self._expect(command, ResponseBodyScene).data

    def casts(self, session: SessionId) -> dict[str, Any]:
        return self._expect(CastGet(session=session), ResponseBodyCasts).data

    def cast_update(self, session: SessionId, update: dict[str, Any]) -> dict[str, Any]:
        command = CastUpdate(session=session, update=update)
        return self._expect(command, ResponseBodyCasts).data

    def scene_panel(self, session: SessionId, selection: NodeId | None = None) -> dict[str, Any]:
        command = ScenePanel(session=session, selection=selection)
        return self._expect(command, ResponseBodyScene).data

    def scene_apply(
        self, session: SessionId, change: dict[str, Any], *, if_rev: int,
    ) -> dict[str, Any]:
        body = self.send(SceneApply(session=session, if_rev=if_rev, change=change))
        if not isinstance(body, (ResponseBodyScene, ResponseBodyCasts)):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"scene_apply answered {body!r}")
        return body.data

    def scene_asset(self, session: SessionId, model: str, *, if_rev: int) -> bytes:
        body, data = self.send_with(SceneAsset(session=session, model=model, if_rev=if_rev))
        if not isinstance(body, ResponseBodyModelExport) or data is None or len(data) != body.byte_length:
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"invalid scene_asset reply {body!r}")
        return data

    # -- atomic edits and branching history

    def apply(
        self, session: SessionId, edits: Sequence[EditOp], *,
        if_rev: int | None = None, validate: bool = False,
    ) -> ResponseBodyEditResults | ResponseBodyEditValidated:
        """`ProtocolError.op_index` identifies a failed operation. With
        `validate`, nothing is applied and the reply says whether applying
        would change the model."""
        command = EditValidate if validate else EditApply
        body = self.send(command(
            session=session, if_rev=self.require_revision(session, if_rev),
            edits=list(edits),
        ))
        wanted = ResponseBodyEditValidated if validate else ResponseBodyEditResults
        if not isinstance(body, wanted):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"{command.CMD} answered {body!r}")
        return body

    def undo(self, session: SessionId, *, if_rev: int | None = None) -> None:
        self.send(Undo(session=session, if_rev=self.require_revision(session, if_rev)))

    def redo(self, session: SessionId, *, if_rev: int | None = None) -> None:
        self.send(Redo(session=session, if_rev=self.require_revision(session, if_rev)))

    def goto(
        self, session: SessionId, revision: int, *, if_rev: int | None = None,
    ) -> None:
        self.send(EditGoto(
            session=session, revision=revision,
            if_rev=self.require_revision(session, if_rev),
        ))

    def history(self, session: SessionId) -> ResponseBodyEditHistory:
        body = self.send(EditHistoryGet(session=session))
        if not isinstance(body, ResponseBodyEditHistory):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"edit_history_get answered {body!r}")
        return body

    def diff(
        self, session: SessionId, from_: ModelAt, to: ModelAt | None = None
    ) -> ResponseBodyModelDiff:
        """What changed from one of the session's models to another, the live
        one when `to` is absent: each item, and a few plain lines."""
        body = self.send(ModelDiff(session=session, from_=from_, to=to))
        if not isinstance(body, ResponseBodyModelDiff):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"model_diff answered {body!r}")
        return body

    # -- rendering

    def preview(
        self,
        session: SessionId,
        pose: Mapping[str, float] | None = None,
        size: tuple[int, int] | None = None,
        camera: Camera | None = None,
        out: str | os.PathLike[str] | None = None,
        *,
        controls: Mapping[str, float] | None = None,
        expressions: Mapping[str, float] | None = None,
        visemes: Mapping[str, float] | None = None,
        keep: Sequence[NodeId] | None = None,
        background: PreviewBackground | None = None,
        version: int | None = None,
    ) -> bytes:
        """Posed and drawn as `catchlight-cli render` takes the same: params,
        then controls, expressions and visemes by name through the model's
        mappings; only the `keep` parts, over transparency unless
        `background` says otherwise. `camera` absent frames the editor's
        default, not any tab's view. `version` draws that saved version's
        model rather than the live one."""

        def named(inputs: Mapping[str, float] | None) -> list[LiveInput]:
            return [LiveInput(name=n, value=v) for n, v in (inputs or {}).items()]

        body, payload = self.send_with(
            Preview(
                session=session,
                pose=[ParamPose(param=p, value=v) for p, v in (pose or {}).items()],
                controls=named(controls),
                expressions=named(expressions),
                visemes=named(visemes),
                keep=None if keep is None else list(keep),
                background=background,
                size=size,
                camera=camera,
                version=version,
            )
        )
        if not isinstance(body, ResponseBodyPreview) or payload is None:
            raise ProtocolError(
                ErrorCode.BAD_REQUEST, f"preview answered {body!r} with no png"
            )
        if out is not None:
            Path(_absolute(out)).write_bytes(payload)
        return payload

    # -- presence

    def presence_set(
        self,
        session: SessionId,
        pose: Mapping[str, float] | None = None,
        camera: Camera | None = None,
        selection: NodeId | None = None,
        *,
        agent: ReviewIdentity | None = AGENT,
    ) -> None:
        """Shows the person a pose, camera and selection while their Editor
        follows `agent`; `None` publishes as the person. Never an edit."""
        self.send(
            PresenceSet(
                session=session,
                pose=[ParamPose(param=p, value=v) for p, v in (pose or {}).items()],
                camera=camera,
                selection=selection,
                agent=agent,
            )
        )

    def presence(self, session: SessionId) -> Presence | None:
        """The latest presence anyone published on the session."""
        return self._expect(PresenceGet(session=session), ResponseBodyPresence).presence

    # -- tuning

    def tuning(self, session: SessionId, definition: str | None = None) -> Any:
        """The tuning controls, their selections and the manual edits that
        pause them, as `catchlight-cli project tuning` reports them;
        `definition` adds one control's targets and samples."""
        return self._expect(TuningGet(session=session, definition=definition), ResponseBodyTuning).report

    def tuning_update(
        self, session: SessionId, update: Mapping[str, Any], *, if_rev: int | None = None
    ) -> Any:
        """Applies `update`, which holds the `edits`, `detach`,
        `definitions`, `keep_offsets` and `selections` to apply, as one
        undoable edit; the report after it."""
        return self._expect(
            TuningUpdate(
                session=session, if_rev=self.require_revision(session, if_rev), update=dict(update)
            ),
            ResponseBodyTuning,
        ).report

    def tuning_preview(
        self,
        session: SessionId,
        update: Mapping[str, Any],
        *,
        if_rev: int | None = None,
        render: PreviewOptions | None = None,
        out: str | os.PathLike[str] | None = None,
    ) -> tuple[Any, bytes | None]:
        """What `tuning_update` would leave, conflicts included, changing
        nothing; with `render`, a PNG of the model it would leave."""
        body, payload = self.send_with(
            TuningPreview(
                session=session,
                if_rev=self.require_revision(session, if_rev),
                update=dict(update),
                render=render,
            )
        )
        if not isinstance(body, ResponseBodyTuning):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"tuning_preview answered {body!r}")
        if out is not None and payload is not None:
            Path(_absolute(out)).write_bytes(payload)
        return body.report, payload

    # -- extensions

    def extension_set(self, session: SessionId, key: ExtensionKey, value: Any) -> None:
        """`bytes` becomes a byte extension, a `Maintained` a maintained one;
        anything else is JSON.

        The `catchlight.` prefix is reserved and refused.
        """
        if isinstance(value, Maintained):
            inline = not isinstance(value.payload, (bytes, bytearray))
            self.send_with(
                CommandExtensionSet(
                    session=session,
                    key=key,
                    value=ExtensionSetMaintained(
                        version=value.version,
                        refs=list(value.refs),
                        value=value.payload if inline else None,
                    ),
                ),
                None if inline else {"value": bytes(value.payload)},
            )
        elif isinstance(value, (bytes, bytearray)):
            self.send_with(
                CommandExtensionSet(session=session, key=key, value=ExtensionSetBytes()),
                {"value": bytes(value)},
            )
        else:
            self.send_with(
                CommandExtensionSet(
                    session=session, key=key, value=ExtensionSetJson(value=value)
                )
            )

    def extension_get(self, session: SessionId, key: ExtensionKey) -> Any:
        """A JSON value, `bytes`, or a `Maintained` with its reference table."""
        body, payload = self.send_with(ExtensionGet(session=session, key=key))
        if not isinstance(body, ResponseBodyExtension):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"extension_get answered {body!r}")
        if isinstance(body.value, ExtensionValueInfoJson):
            return body.value.value
        if isinstance(body.value, ExtensionValueInfoMaintained):
            if body.value.value is None and payload is None:
                raise ProtocolError(
                    ErrorCode.BAD_REQUEST, f"{key}: a byte payload came back with no bytes"
                )
            return Maintained(
                version=body.value.version,
                payload=body.value.value if body.value.value is not None else payload,
                refs=list(body.value.refs),
            )
        if payload is None:
            raise ProtocolError(
                ErrorCode.BAD_REQUEST, f"{key}: a bytes extension came back with no bytes"
            )
        return payload

    def extension_delete(self, session: SessionId, key: ExtensionKey) -> None:
        """Raises if the model does not carry `key`."""
        self.send(ExtensionDelete(session=session, key=key))

    def extensions(self, session: SessionId) -> list[ExtensionInfo]:
        body = self.send(Extensions(session=session))
        if not isinstance(body, ResponseBodyExtensions):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"extensions answered {body!r}")
        return body.extensions

    def extension_warnings(self, session: SessionId) -> list[ExtensionWarningInfo]:
        """Every finding about the maintained extensions; never a refusal."""
        body = self.send(ExtensionWarnings(session=session))
        if not isinstance(body, ResponseBodyExtensionWarnings):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"extension_warnings answered {body!r}")
        return body.warnings

    # -- official extensions

    def humanoid(self, session: SessionId) -> ResponseBodyHumanoid:
        """The control mappings, marked zones and landmarks, and every
        standard control, zone and landmark."""
        return self._expect(HumanoidGet(session=session), ResponseBodyHumanoid)

    def humanoid_map(
        self,
        session: SessionId,
        control: str,
        param: ParamId,
        *,
        stops: tuple[float, float, float] | None = None,
        travel: tuple[float, float] | None = None,
        nonstandard: bool = False,
    ) -> ResponseBodyHumanoidMapped:
        """Without `stops`, a two-sided control spans the param's min, default
        and max, and a one-sided one rests at the default and reaches the end
        of the range farther from it. `travel` is how far -1 and +1 move the
        model, in the control's `travel_unit`; without it the control keeps
        what it had on this param, or takes the auto-rig's usual.
        A control outside the standard list needs `nonstandard`."""
        return self._expect(
            HumanoidMap(
                session=session,
                control=control,
                param=param,
                stops=stops,
                travel=travel,
                nonstandard=nonstandard,
            ),
            ResponseBodyHumanoidMapped,
        )

    def humanoid_unmap(self, session: SessionId, control: str) -> ControlMappingInfo:
        """Returns the removed mapping; the last one takes the extension."""
        body = self._expect(
            HumanoidUnmap(session=session, control=control), ResponseBodyHumanoidUnmapped
        )
        return body.mapping

    def humanoid_mark_zone(
        self,
        session: SessionId,
        zone: str,
        nodes: list[NodeId],
        *,
        nonstandard: bool = False,
    ) -> ResponseBodyHumanoidZoneMarked:
        """Marks a zone as every part at or under `nodes`, replacing what it
        was. The key is `head`, `full_body`, or one of your own with a dot,
        such as `mystudio.tail`; any other word needs `nonstandard`."""
        return self._expect(
            HumanoidMarkZone(
                session=session, zone=zone, nodes=nodes, nonstandard=nonstandard
            ),
            ResponseBodyHumanoidZoneMarked,
        )

    def humanoid_unmark_zone(self, session: SessionId, zone: str) -> ZoneInfo:
        """Returns the removed marking; the last mapping or mark takes the
        extension."""
        body = self._expect(
            HumanoidUnmarkZone(session=session, zone=zone),
            ResponseBodyHumanoidZoneUnmarked,
        )
        return body.unmarked

    def humanoid_mark_landmark(
        self,
        session: SessionId,
        landmark: str,
        part: NodeId,
        vertex: int,
        *,
        nonstandard: bool = False,
    ) -> ResponseBodyHumanoidLandmarkMarked:
        """Pins a landmark to `vertex` of `part`, filling the part's
        `landmark-<key>` slot, and replacing what it was pinned to. The key
        is `chest`, `waist`, or one of your own with a dot, such as
        `mystudio.tail_tip`; any other word needs `nonstandard`."""
        return self._expect(
            HumanoidMarkLandmark(
                session=session,
                landmark=landmark,
                part=part,
                vertex=vertex,
                nonstandard=nonstandard,
            ),
            ResponseBodyHumanoidLandmarkMarked,
        )

    def humanoid_unmark_landmark(self, session: SessionId, landmark: str) -> LandmarkInfo:
        """Returns the removed landmark; its slot stays on the part, and the
        last mapping or mark takes the extension."""
        body = self._expect(
            HumanoidUnmarkLandmark(session=session, landmark=landmark),
            ResponseBodyHumanoidLandmarkUnmarked,
        )
        return body.unmarked

    def clips(self, session: SessionId) -> list[ClipInfo]:
        """The model's clips with what each lane drives, in the model's order."""
        return self._expect(ClipList(session=session), ResponseBodyClips).clips

    def clip_set(self, session: SessionId, clip: ClipData) -> ResponseBodyClipSet:
        """Creates a model animation, or replaces the one of its name in place."""
        return self._expect(ClipSet(session=session, clip=clip), ResponseBodyClipSet)

    def clip_remove(self, session: SessionId, name: str) -> ClipData:
        """The removed animation; the last one takes the extension."""
        return self._expect(ClipRemove(session=session, name=name), ResponseBodyClipRemoved).clip

    def expressions(self, session: SessionId) -> ResponseBodyExpressions:
        """Both groups with their settings, and the standard names."""
        return self._expect(ExpressionList(session=session), ResponseBodyExpressions)

    def expression_set(
        self,
        session: SessionId,
        name: str,
        settings: Sequence[ExpressionSetting],
        *,
        group: ExpressionGroup = ExpressionGroup.EXPRESSION,
        nonstandard: bool = False,
    ) -> ResponseBodyExpression:
        """Creates or replaces an expression, or a viseme with `group`, its
        settings kept in the order given."""
        return self._expect(
            ExpressionSet(
                session=session,
                group=group,
                name=name,
                settings=list(settings),
                nonstandard=nonstandard,
            ),
            ResponseBodyExpression,
        )

    def expression_delete(
        self,
        session: SessionId,
        name: str,
        *,
        group: ExpressionGroup = ExpressionGroup.EXPRESSION,
    ) -> ExpressionInfo:
        """Returns the removed member; the last of both groups takes the
        extension."""
        body = self._expect(
            ExpressionDelete(session=session, group=group, name=name),
            ResponseBodyExpressionDeleted,
        )
        return body.expression

    def viseme_add_standard(
        self, session: SessionId, *, replace: bool = False
    ) -> ResponseBodyVisemesAdded:
        """Adds the standard visemes after the existing ones; an existing one
        of a standard name is skipped, or replaced with `replace`."""
        return self._expect(
            VisemeAddStandard(session=session, replace=replace), ResponseBodyVisemesAdded
        )

    def _expect(self, command: Command, kind: type[_Body]) -> _Body:
        body = self.send(command)
        if not isinstance(body, kind):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"{command.CMD} answered {body!r}")
        return body

    # -- review

    def review(self, session: SessionId) -> Review:
        """Every thread, and the agents attending to the session."""
        body = self.send(ReviewGet(session=session))
        if not isinstance(body, ResponseBodyReview):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"review_get answered {body!r}")
        return body.review

    def review_open(
        self,
        session: SessionId,
        body: str = "",
        *,
        target: ReviewTarget | None = None,
        agent: ReviewIdentity | None = AGENT,
        pose: Sequence[ParamPose] = (),
        attach: Sequence[ReviewAttachment] = (),
        key: str | None = None,
        version: int | None = None,
        place: ReviewPlace | None = None,
        options: Sequence[int] = (),
    ) -> ReviewThread:
        """Start a thread, on the whole model unless `target` names something.

        `agent=None` writes as the person, whose comments wait for `review_send`.
        `pose` is what the author was looking at; the thread keeps it.
        `attach` is up to four PNG, JPEG or WebP images, each a path or the
        file's bytes; with one, `body` may be empty. Repeating the call with
        the same `key` returns the thread it opened and opens nothing.
        `version` points the comment at a saved version, such as the fix.
        `place` is a moment or span of a review clip, a camera and a spot on
        the frame. `options` are saved versions an agent offers to pick from.
        """
        return _thread(
            self.send(
                ReviewThreadAdd(
                    session=session,
                    target=target if target is not None else ReviewTargetModel(),
                    author=_author(agent),
                    body=body,
                    pose=list(pose),
                    images=self._review_images(session, attach),
                    key=key,
                    version=version,
                    place=place,
                    options=list(options),
                )
            )
        )

    def review_reply(
        self,
        session: SessionId,
        thread: ThreadId,
        body: str = "",
        *,
        agent: ReviewIdentity | None = AGENT,
        attach: Sequence[ReviewAttachment] = (),
        key: str | None = None,
        version: int | None = None,
        save_version: str | bool = False,
        place: ReviewPlace | None = None,
        options: Sequence[int] = (),
    ) -> ReviewThread:
        """An agent's reply releases its claim on the thread. The person picks
        one of a question's options by replying with `version` set to it.

        `attach`, `key`, `version`, `place` and `options` are as for
        `review_open`.
        `save_version` saves the model as a new version first, labelled
        when it is a string, and points the reply at it; with `key`, a
        retry saves nothing twice.
        """
        if save_version is not False:
            version = self.version_save(
                session,
                label=save_version if isinstance(save_version, str) else None,
                agent=agent,
                key=key,
            ).version
        return _thread(
            self.send(
                ReviewCommentAdd(
                    session=session,
                    thread=thread,
                    author=_author(agent),
                    body=body,
                    images=self._review_images(session, attach),
                    key=key,
                    version=version,
                    place=place,
                    options=list(options),
                )
            )
        )

    def review_thread_delete(self, session: SessionId, thread: ThreadId) -> None:
        self.send(ReviewThreadDelete(session=session, thread=thread))

    def review_comment_delete(self, session: SessionId, thread: ThreadId, comment: int) -> None:
        """Deleting a thread's only comment deletes the thread."""
        self.send(ReviewCommentDelete(session=session, thread=thread, comment=comment))

    def review_comment_edit(
        self, session: SessionId, thread: ThreadId, comment: int, body: str
    ) -> ReviewThread:
        """Changes the words of the person's comment while it is unsent."""
        return _thread(
            self.send(
                ReviewCommentEdit(session=session, thread=thread, comment=comment, body=body)
            )
        )

    def review_status(
        self, session: SessionId, line: str | None = None, *, agent: ReviewIdentity = AGENT
    ) -> None:
        """Says in one line what `agent` is doing, shown beside it while it
        listens; `None` or a blank line clears it."""
        self.send(ReviewStatus(session=session, agent=agent, activity=line))

    def _review_images(
        self, session: SessionId, attach: Sequence[ReviewAttachment]
    ) -> list[int]:
        images: list[int] = []
        for source in attach:
            data = (
                bytes(source)
                if isinstance(source, (bytes, bytearray))
                else Path(_absolute(source)).read_bytes()
            )
            body, _ = self.send_with(ReviewImageAdd(session=session), {"image": data})
            if not isinstance(body, ResponseBodyReviewImage):
                raise ProtocolError(ErrorCode.BAD_REQUEST, f"review_image_add answered {body!r}")
            images.append(body.image.image)
        return images

    def review_image(self, session: SessionId, image: int) -> bytes:
        """The bytes of an image a comment lists."""
        _, payload = self.send_with(ReviewImageGet(session=session, image=image))
        if payload is None:
            raise ProtocolError(
                ErrorCode.BAD_REQUEST, f"review image {image} came back with no bytes"
            )
        return payload

    def review_send(self, session: SessionId) -> None:
        """Hand the person's unsent comments to the agent."""
        self.send(ReviewSubmit(session=session))

    def review_poll(self, session: SessionId, *, agent: ReviewIdentity = AGENT) -> int:
        """How many threads wait for `agent`; also its listening heartbeat."""
        body = self.send(ReviewPoll(session=session, agent=agent))
        if not isinstance(body, ResponseBodyReviewPending):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"review_poll answered {body!r}")
        return body.pending

    def review_fetch(
        self, session: SessionId, *, agent: ReviewIdentity = AGENT
    ) -> ResponseBodyReviewFetched:
        """The threads waiting for `agent`, the new comments still `sent`.

        Nothing is delivered until `review_ack(batch)`: fetching again first
        returns the same comments.
        """
        body = self.send(ReviewFetch(session=session, agent=agent))
        if not isinstance(body, ResponseBodyReviewFetched):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"review_fetch answered {body!r}")
        return body

    def review_ack(
        self, session: SessionId, batch: str, *, agent: ReviewIdentity = AGENT
    ) -> ResponseBodyReviewAcked:
        """Deliver a fetched batch and claim its threads where nobody else does.

        Raises `BATCH_STALE` when the batch changed since it was fetched.
        """
        body = self.send(ReviewAck(session=session, agent=agent, batch=batch))
        if not isinstance(body, ResponseBodyReviewAcked):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"review_ack answered {body!r}")
        return body

    def review_claim(
        self, session: SessionId, threads: Sequence[ThreadId], *, agent: ReviewIdentity = AGENT
    ) -> int:
        """Take or renew claims on `threads`; the lease in seconds.

        Raises `THREAD_CLAIMED` when another agent holds one.
        """
        body = self.send(ReviewClaim(session=session, agent=agent, threads=list(threads)))
        if not isinstance(body, ResponseBodyReviewClaimed):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"review_claim answered {body!r}")
        return body.lease_seconds

    def review_release(
        self, session: SessionId, threads: Sequence[ThreadId], *, agent: ReviewIdentity = AGENT
    ) -> None:
        """Give up `agent`'s own claims on `threads`."""
        self.send(ReviewRelease(session=session, agent=agent, threads=list(threads)))

    def resolve(
        self, session: SessionId, thread: ThreadId, *, resolved: bool = True
    ) -> ReviewThread:
        """The person's call; an agent leaves threads open."""
        status = ThreadStatus.RESOLVED if resolved else ThreadStatus.OPEN
        return _thread(
            self.send(ReviewThreadSet(session=session, thread=thread, status=status))
        )


    # -- review clips

    def review_clip_put(
        self,
        session: SessionId,
        title: str,
        timestep: float,
        length: int,
        lanes: Sequence[ClipLane] = (),
        *,
        camera: Sequence[CameraKey] = (),
        sound: ReviewAttachment | None = None,
        version: int | None = None,
        note: str | None = None,
        key: str | None = None,
        clip: int | None = None,
        no_sound: bool = False,
        agent: ReviewIdentity | None = AGENT,
    ) -> ResponseBodyReviewClipPut:
        """Writes a review clip, or replaces `clip` whole. `timestep` is
        seconds per frame and `length` frames. `sound` is a WAV file, a path
        or its bytes, played with lip sync. `version` is the saved version it
        was written for. Replacing `clip` without `sound` keeps its sound
        unless `no_sound`. Repeating the call with the same `key` changes
        nothing and answers the clip again."""
        command = ReviewClipPut(
            session=session,
            clip=clip,
            title=title,
            timestep=timestep,
            length=length,
            lanes=list(lanes),
            camera=list(camera),
            author=_author(agent),
            version=version,
            note=note,
            key=key,
            no_sound=no_sound,
        )
        attachments = None if sound is None else {"sound": _bytes_of(sound)}
        body, _ = self.send_with(command, attachments)
        if not isinstance(body, ResponseBodyReviewClipPut):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"review_clip_put answered {body!r}")
        return body

    def review_clip_make(
        self,
        session: SessionId,
        recipe: ClipRecipe,
        *,
        sound: ReviewAttachment | None = None,
        version: int | None = None,
        dry_run: bool = False,
        agent: ReviewIdentity | None = AGENT,
    ) -> ResponseBodyReviewClipsMade:
        """Writes review clips from the clip library, made from what the
        model has: the standard set (`ClipRecipeStandard`), a clip talking to
        `sound`, a WAV file (`ClipRecipeTalk`), a template of the brief's use
        (`ClipRecipeUse`), or the clips the person commented on put again
        (`ClipRecipeReplay`). They are for `version`, the newest when absent.
        `dry_run` writes nothing and answers what would be written. Making
        the same clip again for the same version writes nothing."""
        command = ReviewClipMake(
            session=session,
            recipe=recipe,
            author=_author(agent),
            version=version,
            dry_run=dry_run,
        )
        attachments = None if sound is None else {"sound": _bytes_of(sound)}
        body, _ = self.send_with(command, attachments)
        if not isinstance(body, ResponseBodyReviewClipsMade):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"review_clip_make answered {body!r}")
        return body

    def review_clip_move(
        self, session: SessionId, clips: Sequence[int], version: int,
    ) -> ResponseBodyReviewClipsMade:
        """Moves clips not yet presented to `version`, in place: a standard
        clip is remade from its model, any other keeps its keys."""
        return self._expect(
            ReviewClipMove(session=session, clips=list(clips), version=version),
            ResponseBodyReviewClipsMade,
        )

    def review_clip(
        self, session: SessionId, clip: int, *, revision: int | None = None,
    ) -> ReviewClip:
        """The clip as it is now, or at an earlier `revision` the review keeps."""
        return self._expect(
            ReviewClipGet(session=session, clip=clip, revision=revision), ResponseBodyReviewClip,
        ).clip

    def review_clips(self, session: SessionId) -> list[ReviewClipInfo]:
        """Every review clip, oldest first: what each lane drives, not its keys."""
        return self._expect(ReviewClipList(session=session), ResponseBodyReviewClips).clips

    def review_clip_remove(self, session: SessionId, clip: int) -> None:
        """Comments made at its moments keep naming it."""
        self.send(ReviewClipRemove(session=session, clip=clip))

    def review_clip_sound(
        self, session: SessionId, clip: int, *, out: str | os.PathLike[str] | None = None
    ) -> bytes:
        """A review clip's sound, its WAV file's bytes."""
        body, payload = self.send_with(ReviewClipSoundGet(session=session, clip=clip))
        if not isinstance(body, ResponseBodyReviewClipSound) or payload is None:
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"review_clip_sound_get answered {body!r}")
        if out is not None:
            Path(_absolute(out)).write_bytes(payload)
        return payload

    def clip_render(
        self,
        session: SessionId,
        frames: ClipFrames,
        *,
        clip: int | None = None,
        animation: str | None = None,
        version: int | None = None,
        camera: Camera | None = None,
        size: tuple[int, int] | None = None,
        columns: int | None = None,
        transparent: bool = False,
        clip_revision: int | None = None,
        focus: str | None = None,
        still: bool = False,
        labels: bool = False,
        out: str | os.PathLike[str] | None = None,
    ) -> bytes:
        """Draws review clip `clip`, or the model's `animation`, as a PNG: one
        frame, or a review sheet of several. It plays from its start on the
        fixed 60 Hz clock, so a time always draws the same frame. `version`
        draws that saved version's model; `camera` replaces the clip's own,
        and `focus` frames on a humanoid zone such as `head`. `clip_revision`
        draws an earlier revision of the clip, `still` holds motion responses
        still, and `labels` writes each cell's time on it."""
        body, payload = self.send_with(
            ClipRender(
                session=session,
                clip=clip,
                animation=animation,
                frames=frames,
                version=version,
                camera=camera,
                size=size,
                columns=columns,
                transparent=transparent,
                clip_revision=clip_revision,
                focus=focus,
                still=still,
                labels=labels,
            )
        )
        if not isinstance(body, ResponseBodyClipRender) or payload is None:
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"clip_render answered {body!r}")
        if out is not None:
            Path(_absolute(out)).write_bytes(payload)
        return payload

    def review_nudge_render(
        self,
        session: SessionId,
        thread: ThreadId,
        *,
        comment: int | None = None,
        camera: Camera | None = None,
        size: tuple[int, int] | None = None,
        out: str | os.PathLike[str] | None = None,
    ) -> bytes:
        """Draws the nudge on a comment, the thread's first unless `comment`
        names one, beside the frame it was made on, as a PNG: that frame at
        the left, nudged at the right. Changes nothing. The nudge itself is
        the comment's `place.nudge`: per vertex offsets in each part's own
        frame, and changes to its transform."""
        body, payload = self.send_with(
            ReviewNudgeRender(
                session=session, thread=thread, comment=comment, camera=camera, size=size
            )
        )
        if not isinstance(body, ResponseBodyNudgeRender) or payload is None:
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"review_nudge_render answered {body!r}")
        if out is not None:
            Path(_absolute(out)).write_bytes(payload)
        return payload

    # -- character jobs

    def brief(self, session: SessionId) -> BriefInfo | None:
        """The session's brief: the art the person handed over and their
        words. Read it at the start of work on a character."""
        return self._expect(BriefGet(session=session), ResponseBodyBrief).brief

    def brief_set(
        self,
        session: SessionId,
        *,
        art: str | None = None,
        art_version: int | None = None,
        words: str | None = None,
    ) -> BriefInfo:
        """Changes the brief; what is not given stays. `art` is the job's
        `drawing` or `layers/`, at `art_version` or the current one."""
        brief = self._expect(
            BriefSet(
                session=session,
                art=art,
                art_version=art_version,
                words=words,
            ),
            ResponseBodyBrief,
        ).brief
        if brief is None:
            raise ProtocolError(ErrorCode.BAD_REQUEST, "brief_set answered with no brief")
        return brief

    def preferences(self) -> str:
        """The person's design preferences, kept in their configuration
        folder and in no project; empty when they have none. Read them at the
        start of every character. Only this call returns their text."""
        return self._expect(PreferencesGet(), ResponseBodyPreferences).text

    def preferences_set(self, text: str) -> int:
        """Replaces the person's design preferences; a blank text clears
        them. Only when the person asks. Returns how many lines they hold."""
        return self._expect(PreferencesSet(text=text), ResponseBodyPreferencesSaved).lines

    def preferences_add(self, line: str) -> int:
        """Adds `line` to the end of the person's design preferences, once
        they agreed to it. Returns how many lines they hold."""
        return self._expect(PreferencesAdd(line=line), ResponseBodyPreferencesSaved).lines

    def character_job(self, session: SessionId) -> CharacterJobInfo | None:
        """The session's character job, if its model has one."""
        return self._expect(CharacterJobGet(session=session), ResponseBodyCharacterJob).job

    def character_job_create(
        self,
        session: SessionId,
        *,
        drawing: ReviewAttachment | None = None,
        layers: str | os.PathLike[str] | None = None,
        file_name: str | None = None,
    ) -> None:
        """Starts the session's job from a drawing, from `layers` (a colour PSD,
        a See-through folder or a layer folder with `layers.json`), or from
        nothing. `file_name` is where they came from, as the versions list
        says; the drawing's or the layers' own name when absent. The session
        must be kept in a `.clp` project before anything is generated."""
        attachments: dict[str, bytes] = {}
        if drawing is not None:
            attachments["drawing"] = _bytes_of(drawing)
        if layers is not None:
            attachments.update(_layer_attachments(layers))
        named = layers if layers is not None else drawing
        if file_name is None and isinstance(named, (str, os.PathLike)):
            file_name = Path(named).name
        self.send_with(CharacterJobCreate(session=session, file_name=file_name), attachments)

    def character_job_settings_set(
        self, session: SessionId, settings: JobSettings | None = None, **fields: Any
    ) -> None:
        """Changes the rig settings, services, prompts and the units a whole
        run asks for: those set in `settings`, or given by name, such as
        `blush=True`. Everything given is checked before anything changes."""
        if settings is not None:
            fields = {**{f: getattr(settings, f) for f in settings.__dataclass_fields__}, **fields}
        self.send(CharacterJobSettingsSet(session=session, **fields))

    def character_job_run(
        self,
        session: SessionId,
        units: Sequence[JobUnit] = (),
        *,
        services: Sequence[JobServiceChoice] = (),
        if_revision: int | None = None,
    ) -> ResponseBodyCharacterJobRun:
        """Starts a run of `units` and those they need, or of the whole job,
        and answers at once; `character_job` tells how it goes. Each request
        is paid. `services` hold for this run only."""
        return self._expect(
            CharacterJobRun(
                session=session,
                units=list(units),
                services=list(services),
                if_revision=if_revision,
            ),
            ResponseBodyCharacterJobRun,
        )

    def character_job_cancel(self, session: SessionId) -> None:
        """Stops the run before its next request; what it paid for is kept."""
        self.send(CharacterJobCancel(session=session))

    def character_job_file_select(self, session: SessionId, key: str, version: int) -> None:
        """Makes `version` of the file `key` current; `layers/` takes a layer set."""
        self.send(CharacterJobFileSelect(session=session, key=key, version=version))

    def character_job_file_give(
        self,
        session: SessionId,
        key: str,
        source: ReviewAttachment,
        *,
        file_name: str | None = None,
    ) -> ResponseBodyCharacterJobFile:
        """Gives `source`, a path or bytes, as the current version of the file
        `key`. For `layers/`, `source` is a colour PSD, a See-through folder or
        a layer folder with `layers.json`."""
        if key in ("layers/", "layers"):
            if isinstance(source, (bytes, bytearray)):
                attachments = {"psd": bytes(source)}
            else:
                attachments = _layer_attachments(source)
        else:
            attachments = {"file": _bytes_of(source)}
        if file_name is None and isinstance(source, (str, os.PathLike)):
            file_name = Path(source).name
        body, _ = self.send_with(
            CharacterJobFileGive(session=session, key=key, file_name=file_name), attachments
        )
        if not isinstance(body, ResponseBodyCharacterJobFile):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"character_job_file_give answered {body!r}")
        return body

    def character_job_file(
        self,
        session: SessionId,
        key: str,
        version: int | None = None,
        *,
        out: str | os.PathLike[str] | None = None,
    ) -> bytes:
        """A file of the job: `version`, else the current one. A layer comes
        on its canvas; `layers/` is the layer set put together."""
        body, payload = self.send_with(
            CharacterJobFileGet(session=session, key=key, version=version)
        )
        if payload is None:
            raise ProtocolError(
                ErrorCode.BAD_REQUEST, f"character_job_file_get answered {body!r} with no bytes"
            )
        if out is not None:
            Path(_absolute(out)).write_bytes(payload)
        return payload

    def character_job_repaint(
        self,
        session: SessionId,
        keys: Sequence[str],
        *,
        within: tuple[int, int, int, int] | None = None,
        erode: int | None = None,
        preview: str | os.PathLike[str] | None = None,
    ) -> ResponseBodyCharacterJobRepainted:
        """Repaints each layer `keys` names (`layers/<tag>`) with the
        drawing's colour wherever it shows at rest and gives the result as its
        current version. With `preview`, a path, draws each layer before and
        after there and changes nothing."""
        body, payload = self.send_with(
            CharacterJobRepaint(
                session=session,
                keys=list(keys),
                within=within,
                erode=erode,
                preview=preview is not None,
            )
        )
        if not isinstance(body, ResponseBodyCharacterJobRepainted):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"character_job_repaint answered {body!r}")
        if preview is not None:
            if payload is None:
                raise ProtocolError(
                    ErrorCode.BAD_REQUEST, "character_job_repaint answered with no picture"
                )
            Path(_absolute(preview)).write_bytes(payload)
        return body

    def character_job_rig(
        self, session: SessionId, *, replace_hand_edits: bool = False
    ) -> ResponseBodyCharacterJobRigged:
        """Rigs the model from the job's current files and settings, as one
        undoable edit, after saving the model as an automatic version. What
        was set by hand since the last rig is carried onto the new one, and
        the reply lists what was and was not; `replace_hand_edits` starts
        clean."""
        return self._expect(
            CharacterJobRig(session=session, replace_hand_edits=replace_hand_edits),
            ResponseBodyCharacterJobRigged,
        )

    # -- image models

    def image_model(self, service: ImageService | None = None) -> ResponseBodyImageModel:
        """Which of `service`'s models draws, OpenAI's when absent, and where
        its key comes from; never the key."""
        return self._expect(ImageModelGet(service=service), ResponseBodyImageModel)

    def image_model_set(
        self, model: str, *, service: ImageService | None = None
    ) -> ResponseBodyImageModel:
        """Chooses `service`'s model for this user. Keys stay the person's to
        set, in the Editor."""
        return self._expect(ImageModelSet(service=service, model=model), ResponseBodyImageModel)

    def expression_art_draw(
        self,
        art: ExpressionArtKind,
        *,
        psd: ReviewAttachment | None = None,
        info: ReviewAttachment | None = None,
        drawing: ReviewAttachment | None = None,
        head: ReviewAttachment | None = None,
        textures: Mapping[str, ReviewAttachment] | None = None,
        service: ImageService | None = None,
        out: str | os.PathLike[str] | None = None,
    ) -> bytes:
        """Draws one picture for a See-through model from its artwork: a
        `psd`, or `info` with each layer in `textures`. A paid image edit."""
        attachments = {
            name: _bytes_of(source)
            for name, source in (("psd", psd), ("info", info), ("drawing", drawing), ("head", head))
            if source is not None
        }
        for layer, source in (textures or {}).items():
            attachments[f"texture:{layer}"] = _bytes_of(source)
        body, payload = self.send_with(ExpressionArtDraw(art=art, service=service), attachments)
        if not isinstance(body, ResponseBodyExpressionArt) or payload is None:
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"expression_art_draw answered {body!r}")
        if out is not None:
            Path(_absolute(out)).write_bytes(payload)
        return payload

    # -- versions

    def version_save(
        self,
        session: SessionId,
        *,
        label: str | None = None,
        summary: str | None = None,
        agent: ReviewIdentity | None = AGENT,
        key: str | None = None,
    ) -> VersionInfo:
        """Keep the model as it is now as the next numbered version.

        Moves no revision; it is kept in the session's project with the
        model. `agent=None` saves as the
        person. Repeating the call with the same `key` and label returns the
        version it saved and saves nothing.
        """
        return _version(self.send(VersionSave(
            session=session, label=label, summary=summary, author=_author(agent), key=key,
        )))

    def versions(self, session: SessionId) -> ResponseBodyVersions:
        """The session's versions, oldest first, and how long they are kept."""
        body = self.send(VersionList(session=session))
        if not isinstance(body, ResponseBodyVersions):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"version_list answered {body!r}")
        return body

    def version_bytes(self, session: SessionId, version: int) -> bytes:
        """A version's `.clm`, byte for byte as it was saved."""
        body, payload = self.send_with(VersionGet(session=session, version=version))
        info = _version(body)
        if payload is None or len(payload) != info.byte_length:
            raise ProtocolError(
                ErrorCode.BAD_REQUEST, f"version {version} came back without its bytes"
            )
        return payload

    def version_restore(
        self, session: SessionId, version: int, *, if_rev: int | None = None
    ) -> VersionInfo:
        """Replace the model with a version's as one undoable edit."""
        return _version(self.send(VersionRestore(session=session, version=version, if_rev=if_rev)))

    def version_open(self, session: SessionId, version: int) -> SessionId:
        """A read-only session showing the version; it refuses every edit."""
        return _session(self.send(VersionOpen(session=session, version=version)))

    def version_accept(self, session: SessionId, version: int | None) -> int | None:
        """Mark `version` as the one the person accepts, or with `None` clear
        the mark; the version accepted now.

        Accepting is the person's call: run it only when they ask.
        """
        body = self.send(VersionAccept(session=session, version=version))
        if not isinstance(body, ResponseBodyVersions):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"version_accept answered {body!r}")
        return body.accepted

    def version_supersede(self, session: SessionId, version: int) -> VersionInfo:
        """Marks a version never presented as saved on the editor's own, out
        of the person's list; refused once a clip or comment names it."""
        return _version(self.send(VersionSupersede(session=session, version=version)))

    def progress(self, session: SessionId) -> TaskProgress | None:
        """The stages of the rig or check run on the session now, or last."""
        return self._expect(ProgressGet(session=session), ResponseBodyProgress).task

    # -- checks

    def _check(
        self,
        command: Command,
        image: bytes | str | os.PathLike[str] | None,
        sheet: str | os.PathLike[str] | None,
    ) -> ResponseBody:
        attachments = None
        if image is not None:
            data = image if isinstance(image, bytes) else Path(_absolute(image)).read_bytes()
            attachments = {"image": data}
        body, payload = self.send_with(command, attachments)
        if sheet is not None and payload is not None:
            Path(_absolute(sheet)).write_bytes(payload)
        return body

    def check_rest(
        self,
        session: SessionId,
        *,
        version: int | None = None,
        image: bytes | str | os.PathLike[str] | None = None,
        rect: tuple[float, float, float, float] | None = None,
        sheet: str | os.PathLike[str] | None = None,
    ) -> RestCheck:
        """The rest pose against the character job's drawing, or `image`
        laid over `rect` of the world: the share of the character's pixels
        that differ after a 1 px allowance, grouped by part. `sheet` writes
        the drawing, the rest pose and where they differ side by side."""
        body = self._check(
            CheckRest(
                session=session,
                version=version,
                image=image is not None,
                rect=rect,
                sheet=sheet is not None,
            ),
            image,
            sheet,
        )
        if not isinstance(body, ResponseBodyCheckRest):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"check_rest answered {body!r}")
        return body.check

    def check_seams(
        self,
        session: SessionId,
        *,
        version: int | None = None,
        clip: int | None = None,
        animation: str | None = None,
        sheet: str | os.PathLike[str] | None = None,
    ) -> SeamsCheck:
        """Gaps, tears and detached pieces over every frame of review clip
        `clip` or `animation`, or over the standard poses. `sheet` writes a
        review sheet of the problems, each boxed at its frame."""
        body = self._check(
            CheckSeams(
                session=session,
                version=version,
                clip=clip,
                animation=animation,
                sheet=sheet is not None,
            ),
            None,
            sheet,
        )
        if not isinstance(body, ResponseBodyCheckSeams):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"check_seams answered {body!r}")
        return body.check

    def check_motion(
        self,
        session: SessionId,
        *,
        version: int | None = None,
        clip: int | None = None,
        animation: str | None = None,
        sheet: str | os.PathLike[str] | None = None,
    ) -> MotionCheck:
        """Jitter, motion that never settles and parts that jump over review
        clip `clip` or `animation`, held at its end until it should be
        still."""
        body = self._check(
            CheckMotion(
                session=session,
                version=version,
                clip=clip,
                animation=animation,
                sheet=sheet is not None,
            ),
            None,
            sheet,
        )
        if not isinstance(body, ResponseBodyCheckMotion):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"check_motion answered {body!r}")
        return body.check

    def check_all(
        self,
        session: SessionId,
        *,
        version: int | None = None,
        clips: Sequence[int] = (),
        animations: Sequence[str] = (),
        image: bytes | str | os.PathLike[str] | None = None,
        rect: tuple[float, float, float, float] | None = None,
        sheet: str | os.PathLike[str] | None = None,
    ) -> CheckRun:
        """Every check. With `version`, what it finds is kept beside that
        version for the person's round card; without `clips`, it checks the
        review clips written for that version. Run it before presenting a
        round."""
        body = self._check(
            CheckAll(
                session=session,
                version=version,
                clips=list(clips),
                animations=list(animations),
                image=image is not None,
                rect=rect,
                sheet=sheet is not None,
            ),
            image,
            sheet,
        )
        if not isinstance(body, ResponseBodyCheckRun) or body.run is None:
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"check_all answered {body!r}")
        return body.run

    def check_get(self, session: SessionId, version: int) -> CheckRun | None:
        """What `check_all` kept beside `version`, if it ran."""
        body = self.send(CheckGet(session=session, version=version))
        if not isinstance(body, ResponseBodyCheckRun):
            raise ProtocolError(ErrorCode.BAD_REQUEST, f"check_get answered {body!r}")
        return body.run


ReviewAttachment = bytes | bytearray | str | os.PathLike[str]


def _bytes_of(source: ReviewAttachment) -> bytes:
    if isinstance(source, (bytes, bytearray)):
        return bytes(source)
    return Path(_absolute(source)).read_bytes()


def _layer_attachments(layers: str | os.PathLike[str]) -> dict[str, bytes]:
    """A colour PSD as `psd`, or each file of a See-through or layer folder the
    editor may take, named from the folder as a folder picker names them."""
    root = Path(_absolute(layers))
    if not root.is_dir():
        return {"psd": root.read_bytes()}
    attachments: dict[str, bytes] = {}
    for path in sorted(root.rglob("*")):
        lower = path.name.lower()
        if (
            path.is_file()
            and lower.endswith((".png", ".json", ".psd"))
            and not lower.endswith(("_depth.png", "_depth.psd"))
        ):
            named = path.relative_to(root.parent).as_posix()
            attachments[f"folder:{named}"] = path.read_bytes()
    return attachments


def _version(body: ResponseBody) -> VersionInfo:
    if not isinstance(body, ResponseBodyVersion):
        raise ProtocolError(ErrorCode.BAD_REQUEST, f"expected a version, got {body!r}")
    return body.version


def _author(agent: ReviewIdentity | None) -> ReviewAuthor:
    if agent is None:
        return ReviewAuthorHuman()
    return ReviewAuthorAgent(id=agent.id, name=agent.name)


def _thread(body: ResponseBody) -> ReviewThread:
    if not isinstance(body, ResponseBodyReviewThread):
        raise ProtocolError(ErrorCode.BAD_REQUEST, f"expected a review thread, got {body!r}")
    return body.thread


def _structure_attachments(
    structure: Mapping[str, Any] | str,
    textures: Mapping[str, str | os.PathLike[str]]
    | Iterable[tuple[str, str | os.PathLike[str]]],
    alpha: TextureAlpha,
) -> tuple[list[ImportTexture], dict[str, bytes]]:
    body = structure if isinstance(structure, str) else json.dumps(structure)
    pairs = textures.items() if isinstance(textures, Mapping) else textures
    declared: list[ImportTexture] = []
    attachments: dict[str, bytes] = {"structure": body.encode()}
    for texture, path in pairs:
        source = Path(_absolute(path))
        declared.append(ImportTexture(
            texture=TexId(texture), encoding=_encoding_of(source), alpha=alpha,
        ))
        attachments[f"texture:{texture}"] = source.read_bytes()
    return declared, attachments


def _encoding_of(path: Path) -> TextureEncoding:
    match path.suffix.lower():
        case ".tga":
            return TextureEncoding.TGA
        case ".webp":
            return TextureEncoding.WEBP
        case _:
            return TextureEncoding.PNG


def _texture_references(manifest: bytes, source: Path) -> list[str]:
    """Verbatim: the editor matches attachments by the manifest's spelling."""
    try:
        parsed = json.loads(manifest)
    except ValueError as err:
        raise ProtocolError(ErrorCode.MANIFEST, f"{source}: {err}") from err
    textures = parsed.get("textures", []) if isinstance(parsed, dict) else []
    return [t["path"] for t in textures if isinstance(t, dict) and "path" in t]


def _absolute(path: str | os.PathLike[str]) -> str:
    return os.path.abspath(os.fspath(path))


def _session(body: ResponseBody) -> SessionId:
    if not isinstance(body, ResponseBodySession):
        raise ProtocolError(ErrorCode.BAD_REQUEST, f"expected a session, got {body!r}")
    for message in body.warnings:
        # Points at the caller of `open` or `from_file`, not at this helper.
        warnings.warn(message, MigrationWarning, stacklevel=3)
    return body.session


def _saved(body: ResponseBody) -> str:
    if not isinstance(body, ResponseBodySaved):
        raise ProtocolError(ErrorCode.BAD_REQUEST, f"expected a saved path, got {body!r}")
    return body.path
