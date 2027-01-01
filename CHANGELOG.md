# Changelog

## [0.17.1] - 2027-01-01

### Fixed

- **Auto-rig**
  - **A second tongue in speech.** D, K, L and TH showed a painted tongue
    over the drawn one, so a tongue came and went as a character spoke.
    Speech moves only the drawn one now. `tongue_out` raises it inside the
    mouth up to 0.2 and sticks it out from there, as one tongue. Rig a
    character again to get this and the fixes below.
  - **A K nearly as wide as an AH.** It opens the mouth as far as an EH now.
  - **Mouths sliding across a tilted face.** In 0.17.0, tilting the head or
    turning the body pulled the mouth aside. It stays in place now.

## [0.17.0] - 2027-01-01

### New

- **Auto-rig**
  - **Blinks and moods from the open lash.** New rigs shut an eye with its
    own lash, drawn as one clean stroke, so no picture of closed eyes is
    needed. Brow and cheek follow the lid; tune them with `lid_pull`. The
    new controls `eye_left_smile` and `eye_right_smile` bend each eye into a
    smile or a droop, open or shut.
  - **Mouths true to their pictures.** Open mouths keep the tongue, gloss,
    lower lip and both rows of teeth they are drawn with, and closed mouths
    are as sharp as open ones. If a layer folder has a `closed` mouth
    picture, the resting mouth takes most of its form from it;
    `--tune mouth_picture=0` keeps the drawn one. Tiny mouths open to a
    normal size.
  - **Shrugs.** `shoulder_left_lift` and `shoulder_right_lift` raise or drop
    a shoulder with its arm, and long hair slides over it.
  - **Blush and elbows on more characters.** A face drawn without a blush
    gets one that the `blush` control shows. An arm drawn whole on an
    `upper-arm-*` layer now bends at the elbow and wrist.
- **Player**
  - **A third of the download.** The browser player is 553 kB compressed
    instead of 1,558. It opens models in about two-thirds of the time and
    draws WebGL2 frames about twice as fast.
- **Core and rendering**
  - **Controls record how far they go.** Each control that moves the head,
    body or a limb says its reach in degrees or face heights, so a gesture
    can look the same on every model. Set it in the Editor's Controls panel
    or with `catchlight-editor-cli humanoid map --travel`. Update players
    first: 0.16 and older cannot read the controls of new rigs.

### Fixed

- **Auto-rig**
  - **Tilts and leans to the wrong side.** On new rigs, `head_roll`,
    `body_roll` and `body_pitch` follow the standard, so clips and face
    trackers made for it tilt a character the right way. Clips tuned by eye
    to an older rig's controls lean the other way after re-rigging.
  - **Kinked sleeves and loose hair tips.** Swung sleeves bend smoothly, and
    the hidden tip of a lock moves along with it.
- **Player**
  - **No blinks during an expression.** Characters keep blinking while they
    look sad, relaxed or surprised. Automatic blinks now ease shut and open
    more slowly.
  - **Wobbling lip sync.** The mouth holds steady while a voice speaks on.
    It follows the voice by 66 ms instead of 49.
- **Editor**
  - **False shake warnings.** The motion check no longer takes a hard swing
    for shaking, which could fail the standard hair clip.
- **Core and rendering**
  - **Crafted model files.** A small file can no longer take gigabytes of
    memory by listing the same bytes many times.

### Removed

- **Auto-rig**
  - **Closed-eye pictures.** `--closed-eyes`, the `closed_eyes` job unit and
    the `blink:l` and `blink:r` attachments are gone, as are
    `ExpressionArt::closed_eyes` and `ExpressionPictures::blinks` in Rust.
    Saved jobs and layer folders that name one still open.
- **Core and rendering**
  - **Format 5 models.** Only 0.2 to 0.4 wrote them. Convert one with
    `catchlight-cli migrate` from 0.16 first.
  - **`image` crate types.** `TextureFormat::to_image_format` is gone, and
    `EncodedTexture` reports errors as `TextureError`.

## [0.16.0] - 2026-12-29

### New

- **Auto-rig**
  - **Shared head shape and neck bend.** Every new rig turns its head as one
    solid shape, with no head reference to draw. Faces drawn turned aside
    rotate to the front even and symmetric, with the hidden ear painted in.
    Tilting bends the neck along its full length.
  - **Eyes hold their aim.** On new rigs, eyes keep looking where the
    drawing looks during a turn, and a full gaze reaches 45 degrees aside.
    Looking at a point works as before. Code setting gaze controls directly
    must now count from where the drawing looks, not from the head; in Rust,
    `Humanoid::aim_tracked` converts a tracked face. Existing models play as
    before until re-rigged, but update players first: 0.15 and older cannot
    read these rigs' controls.
  - **Moving hair shadows and gloss.** Hair shadows on skin and clothes
    swing with their strands, and the gloss ring slides as the head turns.
  - **Sleeves behind the body.** Seam lines in a `body_parts` map mark what
    sits in front, black for arm and white for body, so a sleeve can emerge
    from under a vest.
  - **Faster, customizable rigging.** Rigging is faster. In Rust,
    `catchlight-auto-rig` lets you edit layers, pieces, strands, and motion
    between steps or swap in a step of your own.
- **Player**
  - **Faster SIMD build.** Browsers with SIMD and tail calls, such as Safari
    18.2, load a faster player build; others get the plain one. If you host
    the WASM yourself, `@catchlight/player` now has two files.
- **Editor**
  - **Skip rig steps.** Run `catchlight-editor rig --without <step>` to
    leave out a rigging step.
- **Core and rendering**
  - **Faster posing and loading.** Posing a moving character takes a quarter
    of the time or less, and a test character reaches its first frame in
    half the time.

### Fixed

- **Auto-rig**
  - **Gaps in blinks.** Both lashes stay on the closing eye's edge, leaving
    no dots or gaps around creases and lash wings.
  - **Hair and necks breaking in a tilt.** Touching locks move together,
    hair behind the shoulders stays put, and collars and jaw lines leave no
    patches on the neck.
- **Core and rendering**
  - **Rest pose shift and deform accuracy.** Vertices stay still at rest so
    models match their art, and deforms are more accurate in motion.

### Removed

- **Auto-rig**
  - **Unused head tuning keys.** Keys the new head ignores, such as
    `headwear_follow` and `iris_shift`, are gone. `--tune` lists remaining
    keys on an unknown name, and saved jobs drop old ones.
- **Editor**
  - **The head reference.** `--head-graph`, `CATCHLIGHT_HRNETV2`, its paid
    image, and the 39 MB face landmark download are gone. Saved character
    jobs open without it.
- **Core and rendering**
  - **Earlier evaluation and rendering APIs.** `Puppet::evaluate` replaces
    `compute_transforms` and `combine_deforms`. `Deform` replaces
    `DeformStack`. Use `EncodedTexture::charge` and
    `EncodedTexture::prepare` instead of `prepare_textures`. The camera view
    limit and `CAMERA_RING_SLOTS` are gone.

## [0.15.0] - 2026-12-23

### New

- **Hair swings strand by strand.** In new rigs, strands move on their
  own without leaving holes as they part. Add a `hair_strands` map in the
  layer folder if a lock still breaks.
- **Bodies bend and cloth swings.** Figures drawn in one piece bend along
  the spine while sitting or leaning contact points stay still. Add
  `body_parts` to the torso to bend elbows, or `cloth_sway` to a garment so
  loose pieces swing.
- **Smaller model files.** `.clm` files pack rig data smaller and support
  WebP textures. The native Editor exports WebP by default, lossless for
  characters; turn it off in the command palette. For the CLI, use
  `catchlight-editor-cli export --webp`. 0.14 models still open, but players
  at 0.14 or older cannot read files written by this version; update players
  first.
- **Faster rigging and posing.** Rigging uses every CPU core, and lighter
  meshes cut posing time about in half on test characters.
- **Rig off-front faces.** A face drawn turned, nodded or tilted now turns
  from that angle.

### Fixed

- **Heads, mouths and eyes hold together.** Hair, ears and neck stay joined
  in full turns, and jaw-cut hair no longer slides over the jaw. Mouths open
  along their line, smiles can stay open, and closed eyes leave no scraps
  on the face.
- **Sleeves and collars keep their shape.** Sleeve tips stay in their mesh,
  and overlapping garments do not fold the collar.

### Removed

- **The hair tuning option.** `--tune-hair` and “Tune hair motion” are gone.
  Saved jobs that used the option still load.

## [0.14.0] - 2026-12-20

### New

- **Let an agent build the character while you review.** The Editor now
  opens on a review room, natively and in the browser. Hand your agent a
  drawing or a folder of layers with a few words, and it rigs the
  character with `catchlight-editor-cli`. Each round arrives as review
  clips of the head, face, speech, body and hair, with checks against the
  drawing and a plain list of what changed. Comment on a moment or a spot
  of a clip, drag the art into shape to show what you mean, compare
  versions and accept the one you want. Editing by hand moves behind
  Manual mode.
- **Compose scenes.** Place scenery and several characters on depth planes,
  blur what is out of focus, and pan, zoom or dolly the camera. Stage and
  `ScenePlayer` in `@catchlight/player` play scenes, and the homepage has a
  café scene to explore. Rust code reads them through the new
  `catchlight-extension-scene` crate.
- **Rig more kinds of drawings.** A layer folder needs only a face. Eyes
  may be hidden by a patch, hair or a blindfold, or drawn as dots or shut,
  and an arm or leg may come as one piece. Hair swings lock by lock, and
  arms that cross the body draw in front of it. An import names everything
  wrong with a folder at once.

### Fixed

- **Characters hold together in motion.** A nod up tips the head back
  instead of lifting it, the neck continues behind the head and hair stays
  anchored to the skull. Seams between trouser legs and under sleeves stay
  closed, and open mouths follow the drawn mouth line.
- **Older projects open.** A `.clp` file written by the first project
  format keeps its model and sections, and is upgraded only when a save
  succeeds.
- **`catchlight-editor-cli` takes negative numbers** without an equals
  sign.

### Removed

- **Authoring commands in `catchlight-cli`.** `patch`, `replace-texture`,
  `project tuning --update` and the writing subcommands of `extension`,
  `humanoid`, `expression`, `viseme` and `clip` are gone. Make those
  changes with `catchlight-editor-cli`. `catchlight-cli` still inspects,
  renders, compares and migrates models, and extracts and merges addons.
- **`catchlight-editor-server` on crates.io.** 0.13.0 is its last version
  there. The Editor app carries the same host; for a headless one, build
  the crate from the repository.
- **The earlier authoring skills.** `author-catchlight-character` replaces
  `catchlight-model-from-illustration` and `edit-catchlight-model`.
  `catchlight-editor-cli guide` prints it.

## [0.13.0] - 2026-12-14

### New

- **Keep several models in one project.** A `.clp` file holds each model’s
  saved versions, reviews and character jobs. The Editor saves edits in
  the background. Reopen projects from the browser library or download a
  copy to work on from the command line.
- **Tune a rig without starting over.** Build an articulated character
  from segmented layers and individual expression images. Preview hair,
  mouth and clothing changes with `catchlight-cli project tuning`, then
  apply them to the project or revert them later.
- **Bring characters into TyranoBuilder.** Build the plugin and sample
  scene from `packages/tyrano`. Characters can follow the pointer and
  move their mouths in time with voice playback or text as it appears.

### Fixed

- **Protect saved work.** Save As requires an unused destination, and
  the CLI rejects exports that would overwrite the source. The web
  editor offers a retry if a save fails before a download.
- **Keep the drawing together in motion.** Sleeves stay attached to the
  torso, chin shadows stay on the neck and smiling eyes keep their
  shape through blinks.
- **Release the camera and microphone after setup errors.** If face
  tracking or lip sync fails to start, the browser stops the capture.

### Removed

- **Browser storage and manifest APIs.** `@catchlight/editor-core`
  drops `OpfsStorage` and `Editor.importManifest`. The in-tab editor
  stores projects in IndexedDB. Use `Editor.importProject` to open
  a `.clp` file.

## [0.12.0] - 2026-12-11

### New

- **Inspect a character in motion.** The player exposes each visible part’s
  posed mesh edges and the motion responses that drive the art. On the
  Catchlight homepage, toggle the mesh on the live character or follow the
  making-of walkthrough from the original drawing to the moving model.
- **Tune how the head follows the eyes.** Player integrations can set how
  far a character turns its head when looking toward a target.

### Fixed

- **Head turns and nods keep the drawing together.** Auto-rigged heads nod
  farther while the skull, jaw and neck move together. Ears stay against the
  turned cheek, and the far temple covers the eye as the head turns away.
- **Fine ink and shadows survive layer repair.** Rebuilt layers preserve
  loose hair strokes, gaps between overlapping locks, and the drawn outlines
  of the nose and jaw. The chin shadow continues onto exposed neck skin,
  and a standing collar keeps its lining behind the neck.
- **Blinks and speech close cleanly.** Lash tips tuck into blinks on rigs
  without closed-eye artwork. Lip sync closes the mouth between words and
  preserves the painted line where the lips meet.
- **Thin mesh triangles keep their vertices attached.** The renderer also
  skips parts and mask sources that have no triangles.

### Removed

- **macOS Editor tarballs.** Apple silicon and Intel downloads now ship as
  signed disk images only.

## [0.11.0] - 2026-12-10

Catchlight 0.11.0 fits an auto-rigged head's turns to the head reference
part by part, lets a character be exported, imported and re-prompted, and
ships the macOS Editor as a signed disk image.

### New

- **Head turns follow the head reference part by part.** With a nine-angle
  head reference, each eye, each brow, the nose, the mouth and the jaw now
  move to where the reference draws them at every angle, and the jaw stays
  one smooth curve.
  - **A round back of the head.** The back of the head turns as its own
    round piece, so on the side turned away the ear sits inside the outline
    and the head shows behind it.
  - **References with turned shoulders.** A head reference that draws the
    shoulders turning with the head now keeps its turned views.
- **Edit a character's image prompts.** On the wizard's Generate step, each
  picture's *Prompt* opens for editing. An edited prompt is kept with the
  character and sent by every later run until *Reset to default*.
- **Export and import a character.** A past character exports as one zip
  file holding its drawings, layers and every paid reply. Bring one in with
  *Import…* in *File › Past Character Jobs…*, or drop the zip on the native
  Editor.
- **A signed macOS app.** The native Editor for macOS now comes as a disk
  image, one for Apple silicon and one for Intel, signed and notarized, with
  its own app icon.
- **Editor downloads on the homepage.** The Catchlight site's homepage is
  now the landing page, with the Editor's download for each platform.

### Fixed

- **Rest pose exactly on the art.** An auto-rigged model at rest could carry
  a trace of a neighbouring pose, a few colour levels on scattered pixels.
  A rig built from the same art now rests on it exactly, so its rest pose
  differs from 0.10.0's by that trace.

## [0.10.0] - 2026-12-09

Catchlight 0.10.0 takes one drawing to a rigged model inside the native
Editor: Nano Banana 3 splits the drawing into layers, so See-through layers
no longer have to be prepared by hand.

### New

- **A character from one drawing, in the Editor.** Drop a drawing on the
  native Editor, or choose *File › New Character from Drawing…*. A two-step
  wizard splits it into layers, draws the mouth shapes, closed eyes and head
  turns, and opens the rig. It shows a rough price before anything is paid
  for, and takes your own file for any part.
  - **Nothing paid for is lost.** Every paid reply is saved with its
    versions, and a failed run asks again only for what is missing.
  - **Past jobs.** *File › Past Character Jobs…* reopens, renames or
    deletes a character.
  - **Layered art too.** A See-through PSD or layer folder opens in the same
    wizard, which replaces the import dialog. Rigging in the Editor now
    needs mouth shapes and closed eyes.
- **Split a drawing from the command line.** `catchlight-editor split
  drawing.png -o layers/` writes the folder `catchlight-editor rig` reads,
  in two Nano Banana 3 requests.
- **Head turns fitted to the art.** `--gpt`, `--gemini` and the wizard draw
  a nine-angle head reference, so turns and nods match the character's
  proportions. Reuse one with `--head-graph`, or skip it with `--without
  head-graph`. Reading one downloads a 39 MB face-landmark model once.
- **Gemini beside OpenAI.** Gemini can draw a rig's art: choose it per
  picture in the Editor, or pass `--gemini` to `catchlight-editor rig`. Save
  a key with `catchlight-editor config set-key --gemini` or
  `GEMINI_API_KEY`. The editor protocol's image commands take a `service`.

### Fixed

- **Lip-sync warnings on auto-rigged models.** A fresh rig no longer opens
  with a warning on every viseme setting. Motion is unchanged.
- **Dropping files on the native Editor.** Drops on the welcome card, the
  viewport and the canvas toolbars are now taken.
- **Seam across the hips.** Auto-rigged legs no longer show a thin light
  line where they meet the hips when the model is drawn small.
- **Stripes under the jaw.** A turned or raised head no longer uncovers
  striped, half-transparent skin under the chin.
- **Square viewport corners.** The native Editor's viewport is now rounded
  like the panels around it.

## [0.9.0] - 2026-12-07

Catchlight 0.9.0 wires up standard controls and five emotions on every
auto-rigged model, adds CLI rig tuning, and fixes eye, brow, and mouth
motion. Thanks to @02-dino for the pull requests and gaze report behind
much of this release.

### New

- **Standard controls and emotions on auto-rigged models.**
  `catchlight-editor rig` now maps humanoid controls and includes five
  emotions (`happy`, `angry`, `sad`, `relaxed`, `surprised`), so fresh rigs
  work with `express()` and face tracking out of the box. Built on
  @02-dino's [#5](https://github.com/hyperlogue/catchlight/pull/5).
- **CLI rig tuning.** Pass repeatable `--tune name=value` flags to
  `catchlight-editor rig` (e.g. `gaze_x=0.7`, `brow_scale=1.5`) to override
  rig defaults. Contributed by @02-dino in
  [#4](https://github.com/hyperlogue/catchlight/pull/4).
- **Headwear tracking.** `headwear` layers like hats and hoods now follow
  head turns instead of moving only with the hair (tunable via
  `headwear_follow`). Also from
  [#4](https://github.com/hyperlogue/catchlight/pull/4).
- **Agent skills for rigging and filming.** Added
  `catchlight-model-from-illustration` and `film-with-catchlight-model`
  skills; see the README for setup.
- **Lan's source layers.** The example character's source layers, mouth
  sheet, and closed-eye art now ship in `assets/characters/lan/` alongside
  `assets/characters/lan.clm`.
- **Smaller web bundles.** The browser player and web editor WASM runtimes
  are each roughly a third smaller.

### Fixed

- **Cross-eyed sideways gaze.** Sideways gaze now scales to the space on
  each side of the eye, keeping small or wide-set eyes from crossing or
  clipping into the corners. Reported by @02-dino in
  [#6](https://github.com/hyperlogue/catchlight/issues/6).
- **Brows overlapping eyes.** Brow movement now scales with the face and
  stops above the eyelids, so lowered brows no longer cut into the eyes.
- **Off-center closed mouths.** Mouth detection now handles lip lines that
  fade in the middle instead of anchoring to one side.
- **Missing chin outline.** Face layers cropped at the chin no longer lose
  their outline along the edge.
- **Web player readback timeouts.** Pixel readbacks now time out by
  wall-clock time instead of event-loop ticks, and report how long they
  waited.
- **Nix packages outside the dev shell.** Packaged `catchlight-cli` and
  `catchlight-editor-server` binaries now locate the Vulkan loader
  automatically.

### Removed

- **Old auto-rig param names.** Newly rigged models now use standard
  control names instead of `mouth_expression`, `face_blush`, `eyebrow_*`,
  `cheek_raise_*`, `teeth_upper_height`, and `lip_lower_height` (now
  `mouth_smile`, `blush`, `brow_*`, `cheek_*_raise`, `teeth_upper_raise`,
  and `lip_lower_drop`). Existing models are unchanged.

## [0.8.0] - 2026-12-05

Catchlight 0.8.0 lets a page place overlays by a character's body parts,
keeps the native Editor from losing unsaved work on quit, and makes
auto-rigged drawn mouths open cleanly.

### New

- **Zones in page pixels.** `zoneRect(zone)` in `@catchlight/player` says
  where a zone such as the head is drawn, in CSS pixels from the canvas's
  top-left, so a page can place a speech bubble or other overlay by it.
- **Unsaved work survives a quit.** The native Editor asks whether to save,
  discard, or cancel before quitting or closing its window with unsaved
  changes, as it does when a tab closes, including unapplied mesh drafts.

### Fixed

- **Drawn mouths in auto-rigged models.** Open mouths follow their drawn
  outline round the corners instead of showing a straight bar with streaks,
  pale upper lip lines are read rather than bridged, and a drawn tongue
  keeps its own outline and shading.
- **Snapshots share one GPU device.** `Player.snapshot()` draws every
  thumbnail on one device, one at a time, and recovers from a lost device
  on the next call.
- **WebGL2 contexts are released.** Freeing a WebGL2 player gives its
  context back, so pages that create and drop players no longer run out.
- **Blinks drift apart.** Characters whose blink seeds count up from one no
  longer blink in step.
- **Deform bounds ignore invalid offsets.** Offsets that are not numbers no
  longer poison a deform's bounding box.
- **Launching past a busy editor.** Starting `catchlight-editor` while a
  running editor has every connection in use is refused with a message
  naming it, instead of starting a second editor over its record.
- **Native Editor at rest.** The Editor stops rendering while its viewport
  cannot take a frame, and its start-up check fails when the model cannot
  be drawn.
- **Stage status reports.** Stage no longer drops status reports when its
  window falls behind.

## [0.7.0] - 2026-12-04

Catchlight 0.7.0 makes characters feel alive on a page without host code:
`@catchlight/player` can now ease between expressions, follow the pointer
with its eyes and head, blink on its own, and tell you which body part a
press landed on.

### New

- **Expressions, gaze, and blinking in `@catchlight/player`.**
  `express('happy')` cross-fades to an expression, `lookAt(x, y)` turns the
  eyes and then the head toward a canvas point, and `setBlinking(true)`
  blinks at natural, uneven intervals. Face tracking still takes priority
  over gaze and blink. The same fades, gaze, and blink are available to
  Rust hosts in the expressions and humanoid extensions.
- **Touch detection.** `hitTester().touch(x, y)` lists every part under a
  press, front to back, with its body zones (such as the head) and whether
  the point is above the chest, between chest and waist, or below the
  waist, so a page can react to a pat on the head.
- **Thumbnails without a canvas.** `Player.snapshot()` draws a model at rest
  at a given size without putting a canvas on the page, and `encodeImage()`
  turns a snapshot or `capture()` into a PNG.
- **Framing controls.** `frame(zone, { padding, zoom, offset })` can frame
  a zone larger and off centre, and keeps that framing when the canvas
  resizes. Padding moved from the second argument into these options.
- **Lip sync from a Web Audio node.** Lip sync accepts an `AudioNode` from
  your own audio graph, besides a stream or media element.
- **Clip editing in the CLI.** `catchlight-cli clip set` writes a clip from
  the JSON that `clip list` prints, so clips can be authored or tuned by
  script.

## [0.6.0] - 2026-12-03

Catchlight 0.6.0 replaces the local browser editor with a native desktop
app and splits agent control into `catchlight-editor-cli`. On the web,
`@catchlight/player` can now float interactive characters directly over
your page.

### New

- **Native desktop editor.** `catchlight-editor` now opens a native window
  on Linux, macOS, and Windows. Opening a second model hands off to the
  running window instead of starting another copy, while `rig`, `config`,
  and `gc` stay headless. Get it via `install.sh` / `install.ps1` or
  `npx @catchlight/editor`.
- **Dedicated agent CLI (`catchlight-editor-cli`).** A lightweight headless
  client with no GUI or GPU stack. It finds the running editor
  automatically so coding agents and scripts can edit the model you are
  looking at (run `catchlight-editor-cli guide` for the workflow).
  Available via the install scripts, `npx @catchlight/editor-cli`, or
  `cargo install catchlight-editor-cli`.
- **Floating characters in `@catchlight/player`.** Pass `"transparent"` to
  `setBackground` to render a character directly over your page, use
  `player.hitTester()` to check pointer hits from the current pose without
  a GPU readback, and call `player.capture()` to grab the current frame as
  `ImageData`.

### Fixed

- **iOS Safari rendering and lip sync.** Characters now render over WebGPU
  on iOS Safari, and lip sync unlocks audio on the tap gestures Safari
  requires.
- **Invisible parts catching clicks.** Parts faded out by a binding no
  longer intercept pointer hits or inflate character bounds.
- **Overlapping lip sync drift.** Concurrent lip syncs now share one audio
  delay so mouths stay in step with playback.
- **Faster pose evaluation.** Params with many deforms evaluate faster, and
  zero-effect deforms are skipped.

### Removed

- **Local browser editor and forwarded commands.** `catchlight-editor` no
  longer serves a local web UI (`serve`, `--port`, `--root`, and
  `--no-open` are gone) or forwards editing commands; run commands like
  `node tree` with `catchlight-editor-cli` instead. The browser editor on
  the Catchlight site is unchanged.
- **`catchlight-editor` on crates.io.** The desktop app ships only as
  release binaries and on npm, so `cargo install catchlight-editor` stays
  at 0.5.0.
- **Three-argument `setBackground` in `@catchlight/player`.** Pass one value
  instead: `setBackground([r, g, b])` or `setBackground("transparent")`.
- **Bevy 0.19 and `wgpu` 29 support.** `catchlight-bevy` now targets Bevy
  0.20, and `catchlight-wgpu` targets `wgpu` 30 (`glam` 0.33).
- **Editor server page hosting and launch codes.**
  `catchlight-editor-server` no longer serves the editor page or
  `POST /token` launch codes.

## [0.5.0] - 2026-11-30

Catchlight 0.5.0 adds auto-rigging from See-through layers, a standalone
web player, live lip sync, and camera framing zones. Spine nodes have been
removed in `.clm` format 6 (format 5 models auto-migrate on load). This
release also reorganizes the npm packages and includes breaking Rust and
protocol changes (see Removed below).

### New

- **Auto-rigging from layered art.** Turn
  [See-through](https://github.com/shitagaki-lab/see-through) V3 exports
  (PSD or layer folder) into a rigged `.clm` model with blinks, head and
  body turns, hair motion, and speech. Use "Import from layers" in the
  editor, `catchlight-editor rig`, or the new `catchlight-auto-rig` crate.
  By default, the editor draws closed eyes and mouth shapes with OpenAI's
  paid image API, using your own API key. You can turn either off or use
  your own pictures. On the command line, add `--gpt` to draw them.
  Complex characters may still need manual cleanup.
- **Standalone web player (`@catchlight/player`).** Embed and play `.clm`
  characters on a canvas without shipping the editor, cutting the WASM
  bundle roughly in half. `Player.create` renders with WebGPU or WebGL2
  and handles animation playback, expressions, humanoid controls, and
  camera framing.
- **Live lip sync.** Drive a character's mouth from live audio using
  `startLipSync` in `@catchlight/player` or `LipSync` in
  `catchlight-extension-expressions`. On the web, it works with
  microphones, media streams, and `<audio>`/`<video>` elements, with
  optional audio delay so sound stays in sync with the mouth. Uses a
  compact built-in neural model by default, or a formant-based mode that
  needs no model weights.
- **Zones and landmarks.** Tag body zones (`head`, `full_body`) and pin
  landmarks (`chest`, `waist`) to vertex slots so apps and players can
  frame a character cleanly in any pose. Edit them in the Controls panel
  or with `catchlight-editor humanoid`, or define custom keys such as
  `mystudio.tail`.
- **`catchlight-cli migrate`.** Rewrites older `.clm` files to format 6.
  Format 5 models also auto-migrate on load, dropping spine nodes and
  their bindings while keeping child nodes in place, and report what
  changed.
- **Animation lead-outs.** `AnimationPlayer::release` exits a looping clip
  cleanly by playing its lead-out once and holding the final frame.
- **Bevy multi-camera support.** Puppets now respect each camera's
  viewport and `RenderLayers`.

### Fixed

- **Hardened local editor.** `catchlight-editor` now opens the browser
  with a single-use launch code that expires after 60 seconds, restricts
  file access to one root directory, and rejects shared-writable socket
  directories.
- **Isolated edit panics.** A panic during an edit now closes only that
  session with an error instead of taking down the editor server.
- **Stricter file and request validation.** The `.clm` reader rejects
  non-finite meshes and colors, duplicate sections, IDs over 512 bytes,
  and node trees deeper than 256 levels; puppets ignore non-finite param
  values. The editor rejects unknown request fields, manifest keys, and
  node kinds.
- **Safer mesh generation.** Overly dense mesh requests fail fast instead
  of stalling, with caps of 65,536 vertices per part plus bounded spacing
  and margin. Margins also no longer distort grid meshes.
- **Performance improvements.** Faster mesh dragging, refitting, pose
  recording, weld deformation, animation playback, and texture mipmap
  generation.
- **Session tracking and launcher exit codes.** `catchlight-editor` CLI
  commands no longer reuse a remembered session ID from a different editor
  instance, and stopping the launcher with a signal now exits with that
  signal's code.

### Removed

- **Spine nodes (`.clm` format 6).** Removed the spine node kind along
  with its editor UI, CLI fitting commands, and React `SpinePanel`. Use
  mesh groups with motion responses instead. Older versions of Catchlight
  cannot open format 6 files.
- **Replaced npm packages (`@catchlight/core`, `@catchlight/react`,
  `@catchlight/editor-ui`).** Use `@catchlight/player` for playback only.
  For editing, `@catchlight/editor-core` replaces `@catchlight/core`, and
  `@catchlight/editor-web` (with `@catchlight/editor-web/theme.css`)
  combines `@catchlight/react` and `@catchlight/editor-ui`. Both editor
  packages require `@catchlight/player` as a peer dependency.
- **`--store` flag and open HTTP binding by default.** Renamed `--store`
  to `--root` in `catchlight-editor` and `catchlight-editor-server`
  (defaulting to the opened model's directory or the current directory).
  Listening on a non-local HTTP address in `catchlight-editor-server` now
  requires `--allow-remote`.
- **`catchlight-core` loading and model API changes.** Loading now returns
  `LoadError`, `ReadOptions` replaces separate fragment and budget
  readers, model errors carry typed IDs, and `ModelNode` fields live under
  `.properties` instead of `Deref`. Custom extensions can no longer
  register `catchlight.*` keys.
- **`catchlight-wgpu` setup API changes.** `GpuContext` replaces the
  standalone setup helpers, `SurfaceContext::acquire` returns `Acquired`,
  and `RenderTarget` infers its size from the view. Configure masking via
  `StencilMode`; `CATCHLIGHT_DISABLE_STENCIL` has been removed.
- **Editor protocol and WASM replica changes.** Protocol Rust types have
  changed. On the WASM replica, `needs()` replaces `texturesNeeded` and
  `extensionsNeeded`, `scratchTransform` takes optional fields, and
  playback methods (`play`, `setParam`, etc.) moved to `replica.player()`.
  Pass that player to `Viewport` and free it alongside the replica.
- **Rust versions before 1.98.** Minimum supported Rust version is now
  1.98.

## [0.4.0] - 2026-11-26

This release fixes animation timing and makes the file reader, the importer
and the editor server refuse malformed input instead of hanging or crashing.
It includes breaking changes for Rust callers of `catchlight-core`,
`catchlight-wgpu`, `catchlight-bevy` and `catchlight-extension-animations`
(see Removed below).

### New

- **Motion-driven params in the editor.** Params that a motion response
  drives now appear in their own "Driven by motion" group as live readouts,
  each naming the response that drives it. Pause motion from the dock header
  to pose them by hand.
- **Vertex slots.** The editor, CLI and error messages now call a named
  vertex a "vertex slot", so it is clear what a weld or motion response
  refers to.
- **Bevy scheduling.** Order your own systems before the puppet tick with
  the new `CatchlightSystems::Tick` system set.
- **Driver in `param list`.** `catchlight-editor param list` shows which
  motion response drives each param.

### Fixed

- **Looping clips keep time.** Looping animations ran about 12% fast at
  60 Hz and froze on their last frame on high-refresh displays. A loop now
  keeps its exact length at any frame rate.
- **Model edits in Bevy.** Editing or hot-reloading a model no longer blanks
  the puppet for a frame, re-uploads every texture, or restarts its
  animation.
- **Large models in the browser editor.** Models with more than 2,048
  textures failed to sync to the editor tab.
- **Malformed `.clm` files.** A crafted file could hang the reader. Slot
  lists and texture manifests are now checked before any work is done.
- **Broken imports are refused.** An `.inx` file with a malformed mesh array
  or a ragged binding matrix is now refused with an error that names the bad
  element. Before, it imported a silently wrong mesh or ran out of memory.
- **Editor server stability.** Oversized preview, spine-fit and mesh
  generation requests are refused instead of crashing the editor. The server
  keeps running after a failed connection, and an editor that was killed no
  longer blocks the next one from starting.
- **Safer saves.** Models, review threads, saved versions and rendered files
  are written to a temporary file and moved into place, so a crash or two
  saves at once can no longer leave a truncated file.
- **Render output permissions.** `catchlight-cli render` wrote images,
  videos and manifests readable only by their owner. They now get normal
  file permissions.
- **CLI in pipelines.** `catchlight-cli ... | head` exits quietly with
  status 141 instead of printing a panic. A second Ctrl-C interrupts a render
  that is stuck, and `poses` and `extension get` refuse to write over their
  input model.
- **Clearer CLI errors.** File errors name the file, and
  `catchlight-editor` reports a mistyped argument before it tries to connect.
- **Renderer robustness.** A surface the adapter cannot draw to returns an
  error instead of panicking, BGRA targets read back with the right colours,
  and GPU validation errors in the browser are logged instead of freezing the
  tab.
- **Private socket directory.** The editor's default socket directory is
  created private to its user and refused if someone else owns it.
- **LivLiv packages under a symlinked folder.** Packages inside a symlinked
  directory (such as `/tmp` on macOS) now import.

### Removed

- **Windowing features in `catchlight-bevy`.** The crate no longer turns on
  Bevy's `bevy_window`, `bevy_winit` and `x11` features. Enable them in your
  app, as `DefaultPlugins` users already do.
- **Renderer auto-detect constructors.** `WgpuRenderer::new_autodetect` and
  `Pipelines::new_autodetect` are gone; `new` now picks the right mask path
  and instancing mode for the device's backend. `configure_surface` returns
  a `Result`.
- **Public keyframe field.** `Lane::keyframes` is private. Build lanes with
  `Lane::new`, which keeps keyframes in frame order, and read them with
  `keyframes()`.
- **Loose helpers in `catchlight-core`.** `target_of`, `scalar_cells`,
  `deform_cells` and `mask_mode_name` are now methods on the types they
  describe. `LoadLimitError::resource` is a `LoadResource` instead of a
  string, `Extension::refs_mut` returns a slice, and `Weld`, `WeldPair` and
  the `DeformStack::vert_count` field are no longer public.
- **Rust 2021 builds.** All crates now use Rust edition 2024. They are
  built and tested with Rust 1.98.

## [0.3.0] - 2026-11-26

This release includes breaking changes for Rust callers of `catchlight-core`
and `catchlight-wgpu`, as well as `.clm` files that contain animations (see
Removed below).

### New

- **Review threads.** Leave comments on any part of your model in the editor
  and send them to an AI agent to edit the model live and reply on each
  thread.
- **Saved versions.** Save numbered versions of your model, view older ones
  read-only next to the live model, and restore any of them in a single
  undoable step.
- **Redesigned editor.** A single top bar, edge-to-edge canvas, and tighter
  panels leave much more room for your model on screen.
- **Humanoid controls.** Map your model's params to 35 standard face and body
  controls with `catchlight.humanoid` so any tracking source can drive any
  compatible model.
- **Expressions and visemes.** Define named expressions and 21 standard
  visemes using `catchlight.expressions`, where speech automatically layers
  over your active expression.
- **Portable animations.** Animation clips can now drive humanoid controls,
  expressions, and visemes directly, so clips for blinking, smiling, or
  talking work across any model that supports them.
- **Controls, Expressions, and Animations tabs.** Map humanoid controls, edit
  expressions and visemes, and play clips right from the editor dock while
  seeing changes live in the viewport.
- **Controls and expressions in the CLI.** Manage humanoid mappings,
  expressions, and visemes from `catchlight-cli` and `catchlight-editor`, and
  pose renders directly with `--control`, `--expression`, and `--viseme`.
- **Reference-aware extensions.** Custom `.clm` extensions can now reference
  nodes, params, textures, and slots that stay up to date across renames,
  with no per-extension size limit.
- **Faster puppet creation.** Creating a puppet is roughly 40x faster on
  100-part models, and extra puppets of the same model share the bake so they
  spin up almost instantly.

### Fixed

- **Stepped keys.** Stepped bindings and animation lanes sitting directly on
  a key now use that key's value instead of falling back to the previous one.
- **Helpful Git LFS errors.** `catchlight-cli` now spots unfetched Git LFS
  pointer files and tells you how to pull them instead of failing with a raw
  magic-bytes error.
- **Stricter `.clm` validation.** Files with duplicate binding keys,
  self-masking nodes, or non-finite values are now rejected on load rather
  than breaking at runtime.
- **Addon uninstall and subtree duplication.** Uninstalling an addon now
  cleans up everything added beneath its nodes, and duplicating a subtree
  brings its welds along with it.
- **Large `.clm` files.** Models can now load up to their full size limit
  instead of hitting it halfway, and saving catches oversized sections before
  writing an unreadable file.
- **Max-size opaque textures.** Fully opaque textures at your GPU's maximum
  size now upload cleanly instead of being rejected.
- **Multi-view submissions.** Drawing multiple views in one submission no
  longer lets later views overwrite earlier ones' transforms, opacity, and
  tint.

### Removed

- **Built-in core animations.** Animations now live in the
  `catchlight.animations` extension and play through `AnimationPlayer`, so
  older `.clm` files will drop their stored clips on load and need to be
  re-imported or re-authored.
- **`catchlight-core` API changes.** Error enums and `LoadLimits` are now
  `#[non_exhaustive]`, `update_node_kind` only edits fields on the node's
  current kind, and several unused functions and types have been removed.
- **`catchlight-wgpu` API changes.** Rendering now goes through
  `RenderTarget` and `FrameTargets`, all entry points return `RendererError`,
  and internal GPU types are now private behind `RenderCache`.

## [0.2.2] - 2026-11-22

### New

- **Standalone local editor app.** Run the Catchlight editor directly on your
  desktop with zero setup. Running `catchlight-editor` (or simply
  `npx @catchlight/editor`) launches the visual web editor on `127.0.0.1` and
  opens it in your default browser. It introduces an interactive, multi-actor
  workflow where you can visually inspect and edit 2.5D character models in
  real time while an AI coding agent works alongside you on the exact same
  session. Prebuilt native binaries are available for Linux (x64, arm64),
  macOS (Apple Silicon, Intel), and Windows (x64) via standalone install
  scripts or Cargo.
- **Real-time AI agent collaboration.** Pair directly with AI coding assistants
  to automate model inspection and rigging. Run `catchlight-editor guide` to
  view agent workflows, or install the official agent skill (`npx skills add
  hyperlogue/catchlight --skill edit-catchlight-model`) so assistants like
  Claude or Antigravity can query parameters, pose deformation meshes, adjust
  dynamics, and apply edits live inside your running editor session.
- **Cross-platform Windows and macOS support for the editor & CLI.** The editor
  server and `catchlight-editor-cli` now communicate over local HTTP with
  automatic discovery in addition to Unix sockets. This brings full interactive
  model editing, command-line control, and agent automation to Windows and macOS
  without requiring Linux or WSL.
- **Lossless video export with alpha transparency.** The animation renderer
  (`catchlight-cli render --animation`) now supports exporting to FFV1 video in
  a Matroska container (`.mkv`). This provides true bit-for-bit lossless video
  output while fully preserving alpha transparency, making it ideal for
  archival, professional compositing, and video editing workflows alongside
  existing MP4, WebM, and GIF export formats.
- **Bundled WebAssembly in `@catchlight/core`.** The core web package now ships
  with the compiled WebAssembly engine bundled directly under
  `@catchlight/core/wasm` alongside an explicit initialization loader. This
  eliminates separate WASM build and distribution steps when embedding
  Catchlight character rendering into web apps.
- **Expressive face tracking with eyebrow dynamics.** The interactive webcam
  demo now tracks and drives character eyebrows to faithfully mirror your facial
  expressions, paired with improved jitter filtering for noticeably smoother
  and more stable real-time face puppeteering.

### Removed

- **Embeddable React editor component renamed to `@catchlight/editor-ui`.** The
  embeddable React component library has moved from `@catchlight/editor` to
  `@catchlight/editor-ui` to reserve the `@catchlight/editor` package name for
  the standalone local editor app. Existing web integrations should import
  `CatchlightEditor` and its theme stylesheet from `@catchlight/editor-ui`
  (e.g., `import { CatchlightEditor } from "@catchlight/editor-ui"` and
  `@catchlight/editor-ui/theme.css`).

[0.17.1]: https://github.com/hyperlogue/catchlight/compare/v0.17.0...v0.17.1
[0.17.0]: https://github.com/hyperlogue/catchlight/compare/v0.16.0...v0.17.0
[0.16.0]: https://github.com/hyperlogue/catchlight/compare/v0.15.0...v0.16.0
[0.15.0]: https://github.com/hyperlogue/catchlight/compare/v0.14.0...v0.15.0
[0.14.0]: https://github.com/hyperlogue/catchlight/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/hyperlogue/catchlight/compare/v0.12.0...v0.13.0
[0.12.0]: https://github.com/hyperlogue/catchlight/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/hyperlogue/catchlight/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/hyperlogue/catchlight/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/hyperlogue/catchlight/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/hyperlogue/catchlight/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/hyperlogue/catchlight/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/hyperlogue/catchlight/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/hyperlogue/catchlight/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/hyperlogue/catchlight/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/hyperlogue/catchlight/compare/v0.2.2...v0.3.0
[0.2.2]: https://github.com/hyperlogue/catchlight/releases/tag/v0.2.2
