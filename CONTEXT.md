# Catchlight

Catchlight is a software stack for 2.5D character animation: a character is a
tree of nodes whose textured 2D meshes are deformed and stacked in depth to
suggest 3D movement.

## Language

### The model

**Model**:
A complete character — its node tree, params and their bindings, textures,
welds and extensions — as authored, plus what
is derived from them without any pose. The one form everything else comes
from: the file stores it, the editor host changes it, puppets animate it,
render caches are built from it.
_Avoid_: rig, document

**Model file**:
A model as stored on disk, in `.clm`, the only format a player loads.
_Avoid_: document

**Project**:
What an author works in: one or more models and whatever is kept with their
authoring. It is saved as it is edited, and one program writes it at a time
while others may read it. A player loads the model file exported from a Project.
Only authoring tools read the Project itself.
_Avoid_: document, workspace

**Project store**:
Where a Project's bytes are kept: small records and content-named blobs
behind one interface, which gives them no meaning. A project file is one, a
browser's own storage another, and a host may supply its own.

**Project file**:
A Project in one file on disk, in `.clp`: the store the native Editor uses,
and how a Project moves between machines and stores.

**Generation**:
A model's edit count: every change to the model moves it, and a generation
is never reused, not even after an undo. What is derived from a model —
a bake, a render cache — is valid for one generation.
_Avoid_: revision (that's a session's publication number), version

**Id**:
The identity of a node, param, texture or vertex slot: a string, chosen by the
author or generated, that never changes on its own and is stored with the
model. A generated node Id is its parent's Id, a slash, then the kind and a
random suffix — `head/part-3f9a2c1e`, say; that prefix is a reading aid, not
a path, and stays as-is when the node moves. Only the author renames an Id,
and renaming breaks any addon that referenced the old one.
_Avoid_: ref, index, name

**Name**:
The label a human sees on a node or param. Free to change and free to
repeat; no part of a model refers to a node or param by name. Animations,
expressions and visemes are named differently: each is addressed by its
name, which no other of its kind in the model shares.
_Avoid_: id

**Node**:
One element of a model's tree. Every node has an Id, a name, a transform, a
z order, a kind, and whether it is enabled; its place among its siblings is
part of the model too.

**Root**:
The one node of a complete model with no parent. It is always there and
cannot be removed or moved.

**Enabled**:
A node setting: a disabled node, and everything beneath it, is not drawn.
A disabled motion response stops responding, and so do the responses that
follow it; a disabled part is left out of its welds.
_Avoid_: visible, hidden

**Kind**:
What a node is — group, part, composite, mesh group or motion response.

**Group**:
A node with no geometry of its own; it exists to position its children.
_Avoid_: empty

**Part**:
A node that draws a mesh with a texture, its albedo. A part with no albedo
draws nothing.
_Avoid_: layer, sprite

**Composite**:
A node that renders its subtree as one image before blending it into the
scene, so opacity, tint, blend mode and masks apply to the subtree as a whole.

**Blend mode**:
How a drawable's pixels combine with what is already drawn beneath it —
normal, multiply, screen, overlay, the dodges and burns, and the rest.

**Tint**:
A colour a drawable's pixels are multiplied by. A **screen tint** is a
colour screened over them instead. Like opacity, authored on the drawable
and not inherited.

**Mesh group**:
A node whose mesh deforms the geometry beneath it: every vertex of a part or
mesh group beneath it, reached without passing through a group, follows the
triangle it currently sits in, after the vertex's own deforms, so a child's
deforms compose with the group's. A group beneath it is moved whole, if
translate children is on. A mesh group is never drawn.
_Avoid_: deformer, warp, dynamic mesh group (every mesh group is)

**Motion response**:
A driver node whose scalar spring follows a weighted combination of
**inputs** — posed params, projected vertex slots and its immediate parent
response — and writes the lag (followed value minus target) to an optional
**output** param. A child reads the parent's unclipped followed value. The
lag returns to zero at a held pose. A param that is a response's output
belongs to the response: animations do not write it, and every binding it
drives holds its target's identity at zero lag, so the response changes
nothing at rest.

**Meshed node**:
A node that carries a mesh — a part or a mesh group.
_Avoid_: drawable (that's what the renderer draws)

**Drawable**:
A node the renderer draws: a part or a composite.

**Opacity**:
How solid a drawable is. Authored on the drawable and not inherited: a
part's opacity is its own, and a composite's applies to its subtree as one
image.
_Avoid_: alpha (that's a pixel channel)

**Lock to root**:
A node setting: the node is placed relative to the frame the whole model is
drawn in, ignoring every ancestor's transform, the root's included.

**Translate children**:
A mesh group setting, on for a newly created mesh group. Its deform
translates each group it reaches as a whole, carrying the group's
descendants with it. Turning the setting off leaves group transforms in
place.

**Propagate mesh group**:
A composite setting, off by default: whether a mesh group above the composite
deforms the nodes inside it.

**Transform**:
A node's placement relative to its parent — translation, rotation and scale.
Translate children is the only way a deform moves a transform, and only the
posed one; the authored transform is never changed by posing.

**Z order**:
A number every node carries; higher draws in front. A node's z order adds to
its parent's, and the total orders drawables among their siblings in the
draw: a composite is ordered as one unit, and its children only among
themselves. Ties keep sibling order. On a node that is not drawn, z order
only offsets its descendants.
_Avoid_: zsort

**Mesh**:
A meshed node's 2D geometry: vertices, triangles and an origin, plus texture
coordinates when it is drawn with a texture.

**Texture**:
An image a part draws with; several parts may share one. The model stores it
exactly as it was given and never re-encodes it. A texture no part uses any
longer is removed.

**Mask**:
A drawable's rule for being clipped by another drawable's shape: the source,
and whether what the source covers is kept (**mask**) or cut away (**dodge
mask**). A drawable may have several, applied in order, and never masks
itself.
_Avoid_: mask binding

**Vertex slot**:
A handle on a part, identified by an Id unique within the part, filled by one
of the part's vertices or left unfilled, so welds and motion responses can
refer to vertices by Id. A **slot** for short. Whoever owns the part fills
its slots; re-authoring the mesh empties every slot, and the author must fill
them again.
_Avoid_: named vertex (a slot outlives its vertex), seam (that's the join a
weld closes), vertex ref

**Weld**:
A pairing of two different parts, vertex slot by vertex slot: each pair
names a slot on each side and a weight, the first part's share of the meeting
point. Each pair of vertices is pulled toward a shared point after all other
deformation, so the join stays closed. One weld per pair of parts, and a slot
in at most one of its pairs.
_Avoid_: glue

### Params and posing

**Param**:
A named scalar the author exposes for posing, with a range and a default
value. Bindings read a param's current value.
_Avoid_: parameter, axis

**Binding**:
One param driving one property of one node — its target — or two params
driving it jointly. Each binding owns its key positions along each
driving param and its interpolation mode; their combinations form the grid
whose cells the current values interpolate between. Several bindings on one
target combine: positions, rotations, scales and z order add; opacity and
tint multiply.
_Avoid_: mask binding (that's a mask), child binding (that's a pin)

**Target**:
The property a binding drives: a node's deform, or one scalar — a component
of its translation, rotation or scale, its z order, opacity or a tint
channel.

**Key position**:
A position owned by one binding, normalized 0..1 across a driving param's
range, at which that binding may hold authored cells.
_Avoid_: axis point

**Cell**:
One point of a binding's grid, holding one value — authored or derived. A
deform binding's cell holds an offset for every vertex.

**Keypoint**:
A cell whose value the author set. Cells that are not keypoints are derived
from the keypoints around them.

**Interpolation mode**:
How values between keys are read: nearest, linear, stepped or cubic.
Bindings and lanes each carry one. **Stepped** holds a key's value from its
own position until the next key.

**Deform**:
A per-vertex offset applied to a node's mesh. A node's deform is the sum of
the deforms from every source acting on it: bindings, mesh groups, welds
and scratch.
_Avoid_: warp

**Pose**:
An assignment of values to a model's params; a param the pose leaves out
reads its default. A *posed* puppet has had a pose applied.

**Base value**:
The value a node property has in the model, before any pose is applied.
_Avoid_: base (alone — say base value or base model)

**Rest**:
The state of a puppet whose params are all at their defaults and whose
drivers have all settled. Distinct from **rest geometry**, a mesh as drawn
before any deform.

**Key pose**:
A pose holding a binding's driving inputs at one of that binding's grid
positions, with every other param at its default and no driver running.
A sampler may visit the union of positions across bindings; that union does
not own or change any binding's grid.
_Avoid_: keyframe (that's animation), sweep

**Authored**:
Set directly by a person and stored as they set it.

**Derived**:
Computed from authored values by a rule; it can always be recomputed and is
never edited directly.

**Driver**:
A writer of param values that claims them rather than setting the pose. A
motion response is the only driver; an animation sets the pose and is not
one.

**Contribution**:
One driver's weighted claim on a param. Claims are blended by weight in no
particular order; the posed value fills whatever weight the claims leave
under one, so a claim of full weight overrides the pose.
_Avoid_: claim (as a separate concept — a claim is a contribution)

### Animating

**Puppet**:
A model being animated: its pose, its drivers' state, its scratch, and the
evaluated frame. The model itself is never changed by
animating it, and several puppets can animate one model.
_Avoid_: instance, actor

**Bake**:
What a model is compiled into for puppets to evaluate, made once per
generation and shared by every puppet of that model. A puppet whose model
has moved on rebakes at its next tick.

**Evaluated frame**:
The transforms, z orders, colours and deforms a puppet's last tick produced
— what a render cache is refreshed from.

**Tick**:
Evaluating a puppet's next frame from the pose it was given: rebake if the
model changed and step the drivers, which claim params; then, if anything
changed, apply the pose through bindings, apply
scratch, resolve transforms, and deform by mesh groups and welds in that
order.

**Pin**:
A mesh group's hold on one vertex beneath it — the triangle it is followed
from — found from rest geometry once per bake. A mesh group's pin is only a
starting point for a moving vertex. At rest the evaluator reuses the
baked weights. Never authored.
_Avoid_: attachment (that's bytes beside a command), child binding

**Scratch**:
An edit in progress, shown live on a puppet and never in the model: a
deform or a transform under a drag. A scratch transform lasts until it is
cleared; a scratch deform also ends when the puppet rebakes. Dragging a
param is not scratch: it changes the pose.
_Avoid_: preview (that's a rendered image), draft, optimistic update

**Render cache**:
The renderer's own derived copy of a model — prepared from the model,
shared by every puppet of it, refreshed from a puppet every frame, rebuilt
when the model's generation changes. Never authoritative.

**Camera**:
The view a frame is drawn through: a centre and a height in world units,
the width following the target. World space is Y-up and the camera never
flips it. Its centre and height together are its framing.
_Avoid_: view

**Render list**:
What the render cache collects from a posed puppet: its drawables in the
order they are drawn, with the masking and compositing each one needs.
_Avoid_: draw list, scene

**Animation**:
A named, timed sequence of values with a length in frames: an optional
lead-in played once, then the **loop region** between it and an optional
lead-out, repeated. A model keeps its animations in the official
`catchlight.animations` extension, and no two share a name. Playing one
sets a puppet's pose before each tick.

**Lane**:
One animation's track over a single target — a param, a control, or the
weight of an expression or a viseme — with its own interpolation mode. A
lane on a control, expression or viseme plays on any model that has it.

**Keyframe**:
A value the author set on a lane at one frame of an animation. Before the
first keyframe and after the last, the lane holds the nearest one.
_Avoid_: keypoint (that's an authored binding cell)

### Authoring

**Import**:
Creating catchlight data from something else: a model in a foreign format
(inochi2d) converted to a model file; loose artwork added as new
parts to an open model; or a manifest or a structure with its images made
into a new session. A structure that is a fragment can instead be installed
into an existing session.

**Character job**:
Everything made for one character drawing, kept with the model it makes in
that model's Project: the drawing, its layer sets, the pictures drawn from
them, every paid response and the rig settings. A model has at most one job,
whose name is its session's title. Each of its files has versions, one of
them current. A version is **generated** when it came from an image model,
**given** when the person supplied it, and **outdated** when what it was made
from is no longer current; the model is outdated when the files or settings
it was rigged from are. Nothing paid for is lost: a paid run needs a model
kept in a Project, and each response is committed to it before the next
request is sent. Rigging again replaces the model, after saving it as a
version unless it is still empty; a version holds the job's record too.
_Avoid_: job (alone — that's background work in the Editor), wizard

**Layer set**:
The editor keeps the character job’s layer images, canvas, placement and
depth together. Each image can be replaced or reverted independently.
Before rigging, the editor converts the set to a segmented stack in paint
order, with a name, texture and placement per piece.
_Avoid_: split (that's making one), export

**Job unit**:
One paid request a character job can run: the body, the face, the mouth
shapes or the closed eyes. A unit brings the units it needs into the same
run: a face without a usable body response brings the body, a body brings the
face, and a picture without a layer set brings both.
_Avoid_: step, task

**Brief**:
What the person gives a new character for an agent to make it from: the
drawing or layer set handed to its character job and a few words. Kept with
the review, never in the model, and not carried into a fork. Outside manual
mode the Editor starts every character from one. It sets no budget: what an
agent may spend on paid image requests is between the person and their
agent harness.
_Avoid_: prompt (that's what a job unit sends), form, wizard

**Design preferences**:
A few short lines on what one person wants in their characters, kept in
their own configuration folder rather than any Project, and read by agents
at the start of every character. Only `preferences get` prints them. When a
correction repeats, an agent asks to add a line; only the person's yes
changes them.
_Avoid_: taste note, profile, memory

**Manifest**:
A JSON description of a model as loose textures, params and nodes, with
meshes generated from the textures rather than authored. Written by hand or
exported from a session; lossy, where a model file is not.

**Base model**:
The model an addon is authored against and installed into.
_Avoid_: base (alone — say base value or base model), host

**Addon**:
A fragment — a subtree with its bindings, welds, textures and maintained
extensions, its animations among them — authored against a base model and
installed into
it. It names what it needs from the base by Id, carries no params, and never
changes the base's params. Each extension it carries is merged into the base
by its module, which may refuse; one the program has not registered refuses
the install. Each binding and weld it carries touches a node it provides.
Two addons that provide the same Id are alternatives: only one can be
installed at a time.

**Fragment**:
The shape of an addon: a model whose every root names a parent it does not
carry. A complete model has one root with no parent, and a model is one
shape or the other, never guessed.
_Avoid_: partial model, subtree

**Requirement**:
Something an addon names but does not carry, which must be present in the
base it is installed into: a node, a drawable a mask names, a part a weld
names, a vertex slot on such a part, or a param. Found by scanning, never
declared. Textures are never requirements: an addon carries its own.
_Avoid_: dependency

**Install**:
Merging an addon into a model as one edit, after checking that every
requirement is present and no Id the addon provides is already taken.
_Avoid_: merge (the CLI's verb for it)

**Uninstall**:
Undoing an install: removing every node it added with its whole current
subtree, the bindings, welds and textures it brought, and what each
extension merged from it.

**Extract**:
Copying a subtree out of a model as an addon, leaving the model unchanged:
the subtree, the bindings on it, the welds touching it and the textures it
draws. Extensions stay behind.

**Extension**:
Data on a whole model, filed under a key that is its owner first, then a dot
— `acme.camera` — with a JSON or byte value. An **official extension** is one
under `catchlight.`, the format's own; any other is a **vendor extension**.
For vendor keys, prefer a reverse-domain prefix such as `org.example` in
`org.example.camera`. This convention is optional for both model and Project
extensions.
A **plain** extension is only carried. A **maintained** one also has a
version and a reference table: a program that has its module reads it as
typed data, and the module keeps it consistent with the model. One the
program has no module for, at a newer version, or that fails to decode is
carried unchanged.
_Avoid_: metadata, custom data, plugin

**Extension module**:
The code that understands one extension: its key, its **version**, how it
**migrates** older versions forward, and its policies. It lives outside the
core, which knows no extension by name. A program that installs addons or
checks models **registers** the modules it wants applied to extensions it
does not name itself. A module never refuses an edit: what an edit leaves dangling is **stale**, and
the module decides what to do with it — repair it, drop it, or warn. Nor
does it assume its data matches the model it is loaded with; it checks on
load and reports what is stale as warnings, never as a failure to load.
_Avoid_: plugin

**Reference table**:
The Ids an extension refers to, stored beside its data, which names them
only by their place in the table. The core keeps every reference table
current — rewriting an Id that changes, marking one that is removed —
whether or not the extension is registered.

**Humanoid**:
The official `catchlight.humanoid` extension, which makes a human-like model
drivable by any app that speaks the standard controls, Stage among them, by
mapping each control the model supports onto one of its params.
_Avoid_: avatar, character config

**Control**:
One input of the humanoid standard — head yaw, left eye open, mouth open and
the rest of a fixed list. A control runs -1..1 with 0 as its neutral; a
**one-sided** control, such as mouth open, uses only 0..1.
_Avoid_: param (that's the model's own), control parameter

**Control mapping**:
A control's link to one param: the param values the control's -1, 0 and +1
land on, linear between them. The 0 stop need not be the param's default,
and a stop may lie outside the param's range.
_Avoid_: binding (that's a param driving a node)

**Travel**:
How far a control's -1 and +1 take the model from how it is drawn: in degrees
for a turn, in heights of the drawn face for a shift. Every mapping of a
control that turns or shifts the body records it, so that one gesture can look
alike on models whose limits differ.
_Avoid_: range (that's a param's), amplitude

**Gaze**:
Where the eyes look, by two controls an eye: aside and up. On a model whose
eyes **hold their aim** it counts from where the drawing looks, 45 degrees at
1, so a turn of the head alone leaves them on what they look at; on any other
model it counts from the head.
_Avoid_: eye position, look direction

**Zone**:
A stretch of the body the humanoid data marks as a list of nodes, such as
the head: everything drawn by the parts at or under them, in any pose. Its
key is a standard one, which means the same on every model, or a **custom
key**, the author's own, which always has a dot (`mystudio.tail`). No
standard key has one. Landmark keys follow the same rule.
_Avoid_: region, anatomy, body part

**Landmark**:
A point on the body, such as the waist, that the humanoid data pins to a
vertex slot, so it moves with the art.
_Avoid_: marker, anchor

**Band**:
Where a point lies by height against the chest and waist landmarks: above
the chest, from the chest to the waist, or below the waist. Known only when
both are marked.
_Avoid_: region, section

**Expression**:
A named pose a model carries in the official `catchlight.expressions`
extension, faded in by a weight from 0 to 1. Each of its **settings** gives
a value to a control or to one of the model's own params, so an expression
can reach what the standard does not name. Expressions layer: several can
hold a weight at once. A standard name, an emotion such as happy, means the
same on every model; a model may add names of its own.
_Avoid_: preset, pose (alone), blendshape

**Viseme**:
A mouth pose for one group of speech sounds that look alike, kept beside a
model's expressions and made of settings like theirs, under a standard name.
Lip sync fades between visemes, and they apply over the expressions, so
speech takes the mouth while a sound plays and the expression returns
between sounds.
_Avoid_: mouth shape, phoneme (that's the sound, not its look)

**Lip sync**:
Visemes following a voice as it is heard, read from its sound alone: the
spectrum gives the mouth's shape (open, wide, round, or a fricative's) and
the loudness how far it plays. It raises viseme weights over the live inputs
and is never written to the model.
_Avoid_: lip flap, mouth tracking

**Live input**:
A value a program gives a puppet for a frame without storing it in the
model: a control's value, or the weight of an expression or a viseme. Stage
takes them from tracking and the Editor from its sliders. While an animation
plays, its lane on the same control, expression or viseme wins.
_Avoid_: preview (that's a rendered image), tracking (that's one source)

### Applications

**Editor**:
Catchlight's authoring application, where a person and an agent work on the
same model through shared editor-host sessions. It runs locally against a
connected editor host, or in the browser alone as the demo.
_Avoid_: studio (that's filming)

**Studio**:
Catchlight's planned filming application, not yet built: it renders a
model's animations offline as shots and composes them into a finished video,
exact frame by frame. It films a model and never authors one.
_Avoid_: editor (that's authoring), stage (that's live)

**Stage**:
Catchlight's live-streaming application (`catchlight-stage`). It animates a
puppet from webcam or phone tracking and can send transparent frames to
OBS through the [Catchlight Stage source](crates/catchlight-obs/README.md).
It performs a model and never authors one.
_Avoid_: studio (that's filming)

### Editing

**Editor host**:
The one thing that edits: it holds sessions, takes commands and keeps each
session's history. It runs in the tab or as a local server, and every client
speaks to it the same way.
_Avoid_: editor (that's the application), engine, backend

**Session**:
One open model in the editor host, with its history, its revision, and the
Project it is kept in, if any.

**History**:
A session's record of its edits, which can be undone, redone or jumped
through. Bounded: the oldest entries fall away. Each entry keeps its
**author**, the person or an agent as its client declared, and the author's
**note**: one line on why. Undo and redo move between entries and change
neither.

**Revision**:
A session's increasing publication number, advanced by a changed edit or
history navigation. Session replies and feeds identify the revision they
capture; failed and no-op edits leave it unchanged. An edit may name the
revision it expects, and fails if the session has moved past it.
_Avoid_: version (that's a kept snapshot), generation (that's the model's
edit count)

**Version**:
A numbered snapshot of a model's bytes, saved on purpose by the person or an
agent with an optional label and summary. Numbered 1, 2, 3… per model and
never reused or changed; kept with the model like its review, so it
outlives the session, and not carried into a fork. Saving one is not an
edit: it moves no revision; it is kept in the session's Project with the
model. **Restoring** one is an edit that replaces the model, undone like any
other; **viewing** one opens it as a read-only session beside the live one.
_Avoid_: revision (that's the session's edit counter), snapshot, checkpoint

**Fork**:
A new session started from another session's model at a given revision,
with a history of its own. It has no Project until first saved.

**Store**:
Where the editor host's own files live. A path on the wire names a file in
the store, never one a client holds.
_Avoid_: filesystem

**Open**:
Reading a file from the store into sessions: a project file opens each of
its models in a session. A Project held by another writer normally opens
read-only. Opening a model file by path is read-only. Importing its bytes
into a new session creates an editable copy.
_Avoid_: load (that's the runtime reading a file), import

**Save**:
Giving a session a Project that saves edits automatically. Saving an
existing Project to a new, unused path switches its sessions to the copy.
Saving with the current path or no path waits for pending edits to reach
the Project. None of these operations advances the session revision.

**Export**:
Handing a session's model out as a payload — a model file, or a manifest
with its textures — without saving the session.

**Replica**:
A tab's own copy of one session's model, with a puppet posing it: fed by the
editor host and never edited locally, so it answers reads and draws frames
without a round trip.
_Avoid_: mirror, cache, local model

**Structure**:
A model with the bytes of its textures and byte extensions taken out. It is
what a feed carries and what the first section of a model file holds, packed.
_Avoid_: skeleton, metadata

**Feed**:
Bringing a replica to a revision: the structure at that revision, plus any
bytes it names that the replica lacks. Feeds of one session never overlap
and never go backwards.
_Avoid_: sync, push

**Command**:
One request to the editor host. Only an **edit** can advance a session's
revision. Edits also cover opening, saving and closing sessions.
**Presence** shares view state. **Review** and **version** commands update
threads and saved versions without changing the model. A **query** changes
no session. Replica queries are pure functions of
the model and can be answered locally; server queries need the editor host's
sessions, store or renderer.
_Avoid_: request (that's the envelope), action, document command

**Edit batch**:
Several edits sent as one command and applied as one history step, or only
checked.

**Attachment**:
Bytes that arrive beside a command, under a name the command declares — a
texture, a model file, a manifest. Nothing is ever staged: bytes enter only
inside the command that uses them.
_Avoid_: upload, blob, staged file

**Payload**:
Bytes that leave beside a reply — an exported model, a preview's image or
an extension's bytes.
_Avoid_: attachment (that's the way in), body

**Presence**:
A session's shared pose, camera and selection, as last published by any
client. Published, never saved, never undone. An agent's presence names the
agent; a view **following** an agent takes up each pose and camera it
publishes until the person moves either themselves.

**Review**:
A session's threads, its review clips, and the agents attending to them.
Shared like presence and kept with the model: never an edit, never undone,
never in the model file, and not carried into a fork.
_Avoid_: chat, annotations

**Kept**:
What the editor host keeps with a model between runs, its review, its
versions and its character job: files of the model in its Project, saved
with it and carried wherever the Project goes, never in a model file. A
session in no Project holds them until it is first saved to one; a client is
told only how long they last.
_Avoid_: sidecar, cache

**Thread**:
One conversation in a review about one target, open or resolved. It keeps the
pose it was opened at. Only the person resolves a thread; a reply from the
person reopens it.
_Avoid_: issue, ticket

**Target**:
What a thread is about: a node, a param, a texture, a vertex slot, or the
model as a whole. Named by Id, so a thread follows a rename; a target the
model no longer holds is **missing** until an undo brings it back.
_Avoid_: anchor

**Comment**:
One message on a thread, from the person or from an agent, stamped with the
revision its author was looking at. A person's comment is **unsent** when
written, **sent** once they hand the review to the agents, and **delivered**
when an agent acknowledges having received it, not when it merely reads it;
an agent's comment is delivered as written. A repeated write under the same
**retry key** from the same author lands once. A comment
may carry a few images in place of or beside its text, kept with the review
and never in the model, and may point at a version, such as the one holding
a fix. It may name where it is about: a moment or a span of a review clip,
the camera it was seen through, and a spot. An agent's comment may offer
versions as options, which makes it a question; the person's pick is a
reply pointing at one.
_Avoid_: note, message

**Agent**:
Whoever answers a review from outside the tab, known by a stable id (its
harness session) and shown by a name that may change.

**Listening**:
An agent is listening while it waits for comments to be sent, and **working**
on a thread while it holds the thread's claim.

**Claim**:
One agent's renewable lease on a thread: other agents leave the thread to it
until it replies, releases it or lets the lease lapse. Acknowledging
comments claims their threads.
_Avoid_: lock, assignment

**Review clip**:
A short clip an agent writes to show its work: lanes like an animation's,
an optional moving camera and an optional sound whose lip sync moves the
mouth, played once from start to end with no lead-in or loop. Kept with the
review, never in the model, never undone and not carried into a fork;
writing it again under its Id replaces it whole and bumps its revision.
_Avoid_: animation (that's in the model), recording, take

**Clip library**:
The review clips the editor host makes from what a model has, for a
version: the standard clips, a clip talking to a sound, a use clip, and
replays. Each plays only the controls, expressions and visemes the model
has, so one recipe plays on any mapped character, and the same model makes
the same clip. It names the moments worth a frame of a review sheet, such
as each extreme held.
_Avoid_: presets, templates (alone)

**Standard clips**:
The clips every first round brings, written once on the standard controls:
a rest hold, a head sweep, eyes and brows, visemes, the expressions, body
and arms, hair and clothes in motion, and the idle. Each moves a control
to both of the extremes its mapping reaches, through a camera on the face
or the full body taken from the zones and landmarks.

**Use clip**:
One general template of the character in use: talking, idling, glancing
and an expression or two, for the agent to edit to the brief.

**Replay**:
A review clip put again as it is for a newer version, naming the clip and
revision it plays again, so the person sees the two side by side. Comments
made on the old one keep naming it.
_Avoid_: copy, rerun

**Moment**:
One time in a review clip, in seconds from its start, at the clip revision
it was seen in.
_Avoid_: anchor, timestamp

**Span**:
The stretch of a review clip between two moments.
_Avoid_: range, region (that's a loop region)

**Spot**:
A point or a box on a frame, in world units, with the parts under it.
_Avoid_: anchor, pin (that's a mesh group's hold on a vertex)

**Nudge**:
The shape the person dragged the art into at a moment, or at a thread's
pose, held as scratch and carried by a comment: each part's vertex offsets
in its own frame and its transform's change. The agent builds it into the
model; the person's drag never reaches it. Arrange mode's arrow-key nudge
is a different thing: an edit.
_Avoid_: attachment (that's bytes beside a command), preview, suggestion

**Preview**:
A rendered image of a session's model at a given pose, through a camera.
_Avoid_: scratch (that's the live edit)

**Review sheet**:
One image of several frames of a clip in a grid, each at a time the reply
names, read left to right and top to bottom. A time draws the same frame
however it is reached: the clip is simulated from its start on a fixed
60 Hz clock.
_Avoid_: contact sheet, strip, filmstrip

**Check**:
A judgement an agent runs on its own work before a round: the rest pose
against the drawing, seams over a clip's frames or the standard poses, or
motion over a clip. Each says pass, warn or fail with numbers, and where
each problem is: a time or pose, parts and a box in world units. `check
all` keeps what it found beside a version, never in the model.
_Avoid_: lint, validation (that's the model check of its structure)

**Standard pose**:
One of the poses seams are checked over when no clip is given: rest, then
each mapped control at its half and full values, the head's corners, and
the face's.
_Avoid_: keyframe, sweep (that's a param swept through its range)

**Keep**:
Rendering a chosen few parts and nothing else, over transparency. Masks
still clip the kept parts unless they are stripped too.
_Avoid_: solo, isolate (that's rendering a composite on its own), extract
(that's cutting an addon out)
