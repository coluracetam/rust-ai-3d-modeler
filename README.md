<img src="docs/guide/icon.svg" alt="The Anima Engine logo: a winking low-poly fox with a gap in its grin and a gold tooth" width="160" height="160">

# Anima Engine

### 📖 [Read the Anima Engine manual](https://coluracetam.github.io/rust-ai-3d-modeler/)

Everything the app does, step by step and with clips: installing it, connecting your agent, selecting, commenting, reviewing, the asset library with its collections and folders, saving and export. It also lists [every button and field](https://coluracetam.github.io/rust-ai-3d-modeler/controls.html) and [every agent tool](https://coluracetam.github.io/rust-ai-3d-modeler/tools.html).

---

**Anima Engine** is an **AI-driven 3D Modeling, Voxel Sculpting & Spatial Review Studio** written in Rust (`wgpu` + `egui` + `winit`), featuring a built-in **Model Context Protocol (MCP) server** (`rust_modeler --mcp`) and an interactive **Smart Section Selection & Spatial Commenting GUI**.

Instead of forcing users to manually extrude vertices or wrestle with complex 3D gizmos, **Anima Engine** implements an **AI-Agent-Driven 3D Workflow**:
1. **The AI Agent builds, sculpts, textures, and renders the 3D model** via MCP tools (`add_primitive`, `add_lathe`, `add_sweep`, `boolean`, `mirror_object`, `array_object`, `edit_mesh` incl. `bevel`, `sculpt_stroke`, `voxel_brush`, `voxel_remesh`, `set_material`, `capture_viewport`, `import_model`, `export_model`).
2. **The User inspects the 3D scene in the live GUI**, selects one or more **connected parts**, **crease-bounded surfaces**, **whole layers**, **painted regions** or **boxed areas**—even across multiple objects at once—and writes **Spatial 3D Comments** (or **Scene comments**), optionally with reference images. By default, the user saves drafts and sends them individually or together.
3. **Any AI Agent (Claude Code, OpenAI Codex, Google Antigravity, Cursor)** waits with `wait_for_feedback`, activates the user's exact 3D face selections via `select_comment_region`, applies the requested changes inside a revision, verifies them with `capture_viewport` / `capture_studio`, and submits the revision with `finish_revision`. The user compares (including a draggable before/after split), accepts, or requests changes—which reopens the comment and wakes the agent again.

## How to select and comment

You point at what should change and say what you want. The agent gets your words together with the exact faces you picked. Start the studio with `cargo run` — it opens straight into the **Asset library** (stocked with an **Examples** collection on your first run) where you can open an asset or click **New empty project** — then follow the four steps below. Press `F1` in the app for every shortcut.

This is the whole loop, from marking a place to accepting the result:

![Marking a spot on a table with a 3D box, asking for a vase with three tulips, watching the agent build it, dragging the divider between before and after, and accepting](docs/images/guide/comment-workflow.gif)

**Moving around:** middle-drag or `Alt`+drag orbits, right-drag pans, scroll zooms, and `F` frames the selection.

### 1. Select what you mean

Pick a tool from the strip on the left of the 3D view, or press its number. `Tab` steps through them.

### ⭐ 3D box (`6`): point at anything, even empty space

> [!TIP]
> **Not sure which tool to use? Start with the 3D box.** The other tools can only pick what is already there. The 3D box also marks a place where nothing exists yet, and tells the agent how big the new thing should be.

![Placing a 3D box on a table, lifting it, resizing it with the coloured dots, typing an exact size, naming it Flower vase and looking at it from above](docs/images/guide/select-3d-box.gif)

| You want to | Do this |
| :--- | :--- |
| Place the box | Press `6` and click a surface. The box centres on that spot, so half of it starts inside the surface. |
| Move it | Drag the **purple** dot in the centre. It follows the mouse across your view, so look from the side to lift the box and from above to slide it. |
| Resize one side | Drag a coloured dot: **red** for width (X), **green** for height (Y), **blue** for depth (Z). The opposite side stays where it is. |
| Set an exact size | Click **X**, **Y** or **Z** at the top of the view and type, or drag the number sideways. |
| Name it | Fill in **Name this region**. The agent sees the name with your comment. |
| Remove it | Click the bin next to the name, or press `Esc`. |

**Two more things it is good at:**

| Take everything inside | Use the same box again |
| :--- | :--- |
| ![Shrinking a 3D box around part of a shelf until only the books are selected, then turning the view](docs/images/guide/select-3d-box-inside.gif) | ![Clicking an armchair, the floor and a table to move the same named box between them](docs/images/guide/select-3d-box-move.gif) |
| Shrink the box around a group to select just those<br>pieces, across several objects if you need to. | Click another surface and the box jumps over to it,<br>keeping the size and the name you gave it. |

**What counts as inside.** A face is selected when its middle is inside the box. Faces hidden behind others count too, so you don't have to turn the view to reach them. Parts you have hidden are left out. The box always lines up with the X, Y and Z axes, and there is one box at a time.

**What the agent gets.** The box's name, position and size in the scene, plus the exact faces inside it, or a note that the space is empty. "Put a vase here" is then a complete request. Click **Locate** on the comment later to bring its box back.

### The other selection tools

With the tools you click with, whatever you are about to select lights up in cyan first.

| `1` Part: one connected piece | `2` Surface: up to the next sharp edge |
| :--- | :--- |
| ![Clicking three books adds them to the selection, and clicking one again removes it](docs/images/guide/select-part.gif) | ![Clicking the table top and the lamp shade, then lowering the crease angle so a click picks one strip](docs/images/guide/select-surface.gif) |
| Click a piece to select it. Click it again to take it out. | Lower **Crease** to stop at gentler edges, raise it to flow over them. |
| **`3` Layer: the whole object** | **`4` Box: everything you drag over** |
| ![Clicking one book selects every book in the object](docs/images/guide/select-layer.gif) | ![Dragging boxes over two rows of books, then removing a few with Ctrl and drag](docs/images/guide/select-box.gif) |
| One click takes every piece of the object. | Picks visible faces only. Turn on **Through** to include hidden ones.<br>`Ctrl+C` switches this tool on and off. |
| **`5` Face: single polygons** | **Adjust any selection** |
| ![Clicking floor tiles, then turning on Path to fill the tiles between clicks](docs/images/guide/select-face.gif) | ![Growing a selection on an armchair, shrinking it, inverting it, and selecting all faces that point the same way](docs/images/guide/refine-selection.gif) |
| With **Path** on, each click also fills the faces since the last one. | Use the bar at the bottom of the view, or the keys below. |

**Adding and removing.** **Add** is on by default, so each click adds to the selection, across different objects too. With **Add** off, a click starts over and `Shift`+click adds. `Ctrl`+click, or `Ctrl`+drag with Box, always removes. `Esc` clears everything.

**Adjusting.** The bar at the bottom of the view shows what is selected and lets you change it:

| Do this | Key | What happens |
| :--- | :--- | :--- |
| Grow / shrink | `]` / `[` | Adds or removes one ring of faces around the edge |
| Invert | `I` | Swaps selected and unselected faces on the selected parts |
| Select similar | wand button | Adds faces with a similar direction, size or colour |
| Select all | `A` | Takes every face of the active part |

### 2. Write a comment

Select something, press `M` (or click **Comment** in the bottom bar), type, and press `Ctrl+Enter` (`⌘+Enter` on a Mac). The comment is saved as a draft and pinned to that spot. Nothing reaches the agent yet, so you can collect as many as you like.

![Selecting a lamp shade and a table top and saving a draft comment on each](docs/images/guide/comment-draft.gif)

To comment on the model as a whole, choose **Whole scene** instead of **Selection**.

**Add detail when words are not enough:**

- **Name or remove regions** labels each place you selected, so you can write "swap the left one and the right one".
- **Snapshot** attaches the current view. You can also drop reference images on the window or enter an **Image path**.
- **Dimensions & constraints** holds exact sizes, such as "opening +20 mm".
- **Send immediately** skips the draft and sends this comment when you post it.

![Naming two selected books, attaching a snapshot and sending the comment immediately](docs/images/guide/comment-details.gif)

### 3. Send it and answer questions

**Send all** hands your drafts to the agent (with a single draft the button says **Send to agent**), and **Send** on a card sends just that one. [Connect an agent](#connect-an-ai-coding-agent-via-mcp) and ask it to wait for your feedback. If it has a question, the comment moves to **Your turn** and you can **Reply** right there.

![Sending three drafts, then answering a question from the agent](docs/images/guide/comment-send.gif)

Pin colours show where each comment stands:

| Pin | Meaning |
| :--- | :--- |
| Amber | Draft, not sent |
| Grey | Sent |
| Blue | The agent is working on it |
| Teal | Your turn: a question or work to review |

If a comment says **Geometry changed**, the faces it was pinned to are gone. Select the new place and click **Attach current selection**.

### 4. Compare before and after

When the work is ready, click **Review changes**. The view moves to what changed and splits in two: before on the left of the divider, after on the right. Drag the divider across the model to see exactly what is different.

![Dragging the divider right to see the old lamp and table, then left to see the new ones, flipping with Space, and accepting](docs/images/guide/comment-review.gif)

| Do this | What happens |
| :--- | :--- |
| Drag the divider | Wipes between before (left) and after (right) |
| `Space` | Flips the whole view between before and after |
| **Before** / **Split** / **After** | Shows one side only, or both with the divider |
| Click a part under "changed parts" | Moves the view to that part |
| `F` | Moves the view back to everything that changed |
| `Esc` | Closes the comparison so you can decide later |

You can turn, pan and zoom while comparing. Then decide:

- **Accept** keeps the result and closes the comment.
- **Request changes** undoes the work and sends your notes to the agent, which tries again. You compare the new version the same way.

![Asking for yellow tulips and a smaller vase, watching the agent rebuild them, comparing again and accepting](docs/images/guide/comment-request-changes.gif)

## Asset library: collections and folders

Anima Engine launches directly into the full-window **Asset library**, so every session starts by picking an asset to open or clicking **New empty project** to start from a blank scene. **Continue** goes back to what you had last, and when an agent starts to work on the scene the library makes way for it. First-time installs automatically seed an **Examples** collection from [`assets/library/`](assets/library/) (`Clockwork Astral Cathedral`, `Brass Desk Lamp`, `Oak Barrel`, and `Velvet Reading Chair`).

The library has collections, and a collection has folders and assets. Save models you want to use again, make a collection for each game, and export all the models of a game together. Every scene and every agent shares the library. The manual explains [all of it](https://coluracetam.github.io/rust-ai-3d-modeler/#library), with the details left out here.

```text
Asset library
├── Castle game              a collection
│   ├── Buildings            a folder
│   │   └── Watchtower       an asset
│   └── Props
│       ├── Barrel
│       └── Lighting         a folder in a folder
│           └── Torch
└── No collection            what you have not sorted yet
```

### Saved projects are there by themselves

Every project you save is in the library too, and each save updates it. Choose a collection and folder when you make the project, or find it under **No collection** and click **Move to…** on its card. When the library already has an asset with that name, the app asks once which one it is.

Hover over **Save** to see which asset and folder it updates. If several assets share that name, click **Save to…** beside **Save** and choose the one to replace. The project remembers that choice for future saves.

The library keeps up to 10 earlier versions of an asset. The clock on its card brings one back.

### Save a model and use it again

Select some parts, open the **Library** tab and click **Save model to library**. Give the asset a name, a collection and, if you like, a folder. **Library** in the top bar, or `Ctrl+L`, shows everything you have, and **Add** puts a copy where you last clicked.

When you change a copy inside a bigger scene, select it: **Update in library** appears beside **Save** and saves it over its asset in one click.

![Saving a lamp to the folder Lighting of the collection Living room, then adding an armchair from the library to the scene](docs/images/guide/library.gif)

### Make a collection

Click the plus beside **Collections**, then choose its assets from a list of everything you have.

![Making the collection Castle game and switching on a barrel, a torch, a chest, a tower and a crate](docs/images/guide/library-collection.gif)

### Sort it into folders

**New folder** makes a folder, and a name such as `Props/Lighting` makes a folder in a folder. Drag assets onto a folder to move them.

![Making the folders Buildings, Props and Lighting, then dragging five assets into them](docs/images/guide/library-folders.gif)

### Use one asset in several collections

The stack on a card lists your collections and their folders. The asset is shared, not copied, and has one place in each collection.

![Switching on the collection Beach level for a wooden crate, choosing its folder Props, and starting a new collection with a palm tree](docs/images/guide/library-share.gif)

### Rename and delete

Choose a collection or folder, then use the pencil or the bin beside its name. Assets are never deleted with it: from a folder they move up one level, and from a collection they stay in the library.

![Renaming the folder Props to Objects, deleting the folder Lighting, then deleting the collection Living room and finding its assets under No collection](docs/images/guide/library-tidy.gif)

### Tell your agent what to change

**Comment** beside a collection or folder, or the speech bubble on a card, starts a comment on it. Drafts, sending, replies and **Mark done** work as they do for a scene. The comments stay with the library, so they are there in every project, and they are numbered `L01`, `L02` and so on.

![The library with the feedback column on the right: the agent has asked a question about a lamp and finished a comment on the folder Furniture](docs/images/guide/library-feedback.png)

### Export to Godot or Blender

Choose a collection and click **Export**. Each asset becomes its own `.glb` in the collection's own folders, such as `castle_game/props/lighting/torch.glb`.

![Exporting the five assets of Castle game into a Godot project](docs/images/guide/library-export.gif)

**Or ask your agent:** "Sort the assets of Castle game into folders", "Save this lamp in Castle game, under Props/Lighting", "Export Castle game to ~/games/castle/assets".

## Anima Engine review workspace

The studio has a single slim header (project menu, library, command search, undo/redo, save), a searchable scene outliner with Parts/Inspect/Saved tabs and per-part colour swatches, and separate Comments and Revisions tabs. Viewport tools float over the 3D view: a vertical tool strip (selection modes, measure, fly, frame, shortcuts), a context bar with the active tool's options, view controls (shading, edges, grid, ghosting, section plane, camera), an orientation gizmo you can click to look along an axis, and a selection chip with grow / shrink / comment / clear. Selected parts glow with a teal rim and selected faces are tinted and outlined. The viewport has a studio backdrop and a soft contact shadow. Icons come from Phosphor (`egui-phosphor`); typography uses embedded Fira Sans (licence in `assets/fonts/OFL.txt`).

- **Command palette:** `Ctrl+K` (`⌘K` on a Mac, where `⌘` replaces `Ctrl` in the shortcuts for commands, saving, projects, the library and undo; or the search box in the header) runs any command by name: selection modes, views, shading, overlays, save/open/export, send to agent, and more.

- **Projects:** Project → Save/Open uses `.spatial.json` files containing geometry, comments, camera, saved selections/views, and revision history. Bulk geometry arrays are stored as compressed base64 blocks inside the JSON, finished revisions keep only the parts they changed, and only the two most recent reviewed revisions keep geometry (older ones keep their summary). Older projects are migrated on load: a 331 MB project became 34 MB and loads about ten times faster. Saves are atomic and retain a `.bak` copy. Named projects also write `.autosave` recovery files; Project → Recover autosave restores one. `Ctrl/Cmd+S` saves.
- **Writing feedback** — Press `M` or click **New comment**. Choose **Selection** to follow the current selection or **Whole scene** to leave an unpinned comment. Drop reference images on the window, enter an **Image path**, or take a viewport **Snapshot**. Use `Ctrl/Cmd+Enter` to activate the primary action.
- **Drafts** — **Save draft** stores the comment in the project. **Edit draft** changes the wording without moving the pin. Use **Send to agent** for a single draft. With multiple drafts, **Send** on a card publishes just that draft and **Send all** publishes the full batch, including drafts hidden by filters. **Send immediately** publishes only the new comment. Unsent drafts are excluded from the default `get_comments` results.
- **Whose turn it is** — The Active list starts with **Your turn** (work to review and questions from the agent), then your **Drafts**, then what is **With the agent**, with a line that says whether an agent has read it, is working on it or is not listening. Click a card to open its thread and light up its pin; pins are amber for drafts, grey for sent, blue for in progress and teal when it is your turn. A reply goes to the agent at once, and reopens a comment that was done. A deleted comment can be brought back with **Undo** in the confirmation.
- **Finding feedback** — Click a viewport pin to open a thread or **Locate** to frame its target. Click the count beside a part to see its open comments without changing the selection. **Selected** follows the currently selected parts. Search covers comment numbers, part and region names, updates and replies. Unfinished text survives switching threads within the current session. Save a draft before switching projects or quitting.
- **Review:** **Review changes** opens before and after side by side with everything that changed in view; `Space` flips between them, `F` frames the changes again, `Esc` goes back to the scene, and a click on a changed part shows just that one. Accept or **Request changes** right there in the viewport. Comments move through Sent → In progress → Ready for review → Done, and one revision can answer several of them. Replies stay with the comment. A linked revision shows the original request above the agent summary. Click its comment number to read the full thread. Revisions offer Before / Split / After comparison (drag the divider to wipe between them), changed-part highlighting, screenshot evidence, Accept, **Request changes** (reverts and posts your notes as a reply, reopening the comment for the agent), and Revert. Comparisons do not modify live geometry. Finish or cancel an in-progress revision before opening another project; review submitted work before making further geometry changes.
- **Reliable targets:** Targets include topology fingerprints and face signatures. Unchanged faces can be remapped after index changes. Ambiguous or replaced regions are marked **Needs reattachment**; select a replacement and choose Attach current selection. Legacy spatial comments without fingerprints also require reattachment rather than guessing. Disconnected selected islands within one object remain separate targets.
- **Inspection:** Search parts, double-click to frame, isolate every selected object, save selections and camera views, ghost unselected geometry, or inspect interiors with a movable X/Y/Z section plane. Clipped-away surfaces cannot intercept picking.
- **Measurements:** Inspect & measure lets you pick two points for distance or three for an angle at the middle point. Display units are meters, centimeters, millimeters, or inches; world coordinates remain meters. Attach measurements and dimension constraints to feedback.
- **Agent activity:** Expensive live operations run in a background worker. The review panel shows the current operation, elapsed time, errors, and recent activity. Cancel discards the pending result without changing live geometry; the underlying computation may finish in the background. Cancel revision restores the geometry from before the whole revision.
- **Undo and redo** treat each named revision as one step. Within a project, undo keeps newer comments and your current camera view. Undoing or redoing a project switch restores the view you had when you left that project. The undo history lasts for the session. You can also revert a saved pending revision after restarting.

Example project in the new review workspace:

![Anima Engine revision review](docs/images/anima_engine_review.png)

### Agent revision protocol

```text
wait_for_feedback { since_batch? }        # blocks until the user sends comments
select_comment_region { comment_id }
report_progress { text, comment_id }      # tells the user what you are doing now
begin_revision { label, comment_ids }
... geometry / sculpt / material operations ...
capture_viewport { path }
finish_revision { revision_id, summary, screenshots: [path] }
wait_for_feedback { since_batch: <feedback_batch from the last call> }
```

`wait_for_feedback` polls the editor (or the headless scene file) every half second, so the GUI never blocks. It returns the open comments plus `feedback_batch`; pass that number back as `since_batch` to wait for the next batch. It also wakes when the user replies in a thread, reopens a comment, or accepts, reverts or requests changes on a revision (`last_review` says which). On timeout it returns `woke: false`; call it again. When the user closes the window it returns `window_closed: true`, and the agent can stop.

**Say it once.** Tell your agent "Listen for my comments in Anima Engine and keep listening until I tell you to stop", or type `/mcp__rust-modeler__listen` in Claude Code. The server reminds the agent to go back to waiting after every revision and question, so you do not have to send it to the app again. How long one wait lasts depends on the agent's program: an hour in Claude Code (which moves it to the background, so you can go on chatting), 50 seconds in Codex, 10 minutes elsewhere. For Codex, allow longer waits in `~/.codex/config.toml`, so that it does not have to ask every minute:

```toml
[mcp_servers.rust-modeler]
command = "/path/to/rust-ai-3d-modeler/target/debug/rust_modeler"
args = ["--mcp"]
tool_timeout_sec = 3600
env = { RUST_MODELER_WAIT_SECONDS = "3500" }
```

While the agent works, the window shows what it is doing (reading, thinking, building, looking, checking or writing), on which comment and for how long: in the header, on a card above the comments, on the comment and its pin, in the status bar and in the window title. It works that out from the tool calls; between two calls it can only say "Thinking". `report_progress` puts the agent's own words there. After three minutes without a call the window says that there is no sign of the agent.

The user reviews the result in the Revisions tab. `accept_revision`, `revert_revision`, `cancel_revision`, `get_revisions`, `preview_revision`, `update_comment`, `reattach_comment`, `save_project`, `open_project`, and `cancel_operation` are also available through MCP and `--cmd`. The legacy `resolve_comment` tool remains available for comments without a revision. A live editor error or timeout is returned to the caller; commands are not silently replayed headlessly against an older live editor.

Generate an offscreen screenshot of the actual interface without changing the open scene:

```bash
cargo run --offline -- --preview-studio /tmp/anima-engine.png
# Add --review-tab for revisions, or --project /path/to/project.spatial.json.
```

`capture_studio` exposes the same UI capture over MCP, with configurable dimensions and tab (`0` comments, `1` revisions). Pass `compare_revision` (and optionally `split`) to capture a before/after wipe of a revision.

---

## 📸 Showcase: Clockwork Astral Cathedral & Floating Archipelago

Included out-of-the-box in the starter **Examples** collection under [`assets/library/`](assets/library/) (alongside the brass desk lamp, oak barrel, and velvet reading chair) as well as [`assets/scenes/clockwork_astral_cathedral_scene.json`](assets/scenes/clockwork_astral_cathedral_scene.json) (~16,972 faces across 14 procedural & sculpted layers with tri-planar 3D shaders, emissive glow, and baked ambient occlusion / curvature wear):

| Wide Studio Render | Close-Up Architectural Detail |
| :---: | :---: |
| ![Clockwork Astral Cathedral Wide](docs/images/cathedral_archipelago_wide.png) | ![Clockwork Astral Cathedral Closeup](docs/images/cathedral_archipelago_closeup.png) |

---

## ✨ Key Features

### 1. 💬 AI-Driven Spatial Comment & Multi-Selection Workflow
- **Smart Selection Modes** (Viewport tool strip & Shortcuts `1`–`6` / `Tab`):
  - **`Part (1)`** *(Default)*: **1-click selects the entire connected 3D piece** under the cursor (e.g., a single tree, gear, column, flying buttress, crystal, step, or airship inside a multi-part layer). Uses 2mm spatial vertex welding (`Mesh::quantize_pos`) so faceted meshes with split vertices select cleanly as a single 3D piece.
  - **`Surface (2)`**: **1-click flood-fills a contiguous wall, roof slope, step top, or smooth surface** bounded by sharp edges (`Crease: 5°..85°` slider).
  - **`Layer (3)`**: **1-click selects all faces of the clicked object layer**.
  - **`Box (4 or Ctrl+C)`**: Drag a rectangle to select every *visible* face inside it (occlusion and the section plane are respected; enable **Select through** to include hidden faces). Drag more boxes to mark several places at once — with Multi-select on or Shift held each box adds, Ctrl+drag removes. Every separate patch becomes its own comment target, so the AI agent gets one anchor and bounding box per place. `Ctrl+C` toggles back to the previous mode.
  - **`Face (5)`**: Click single polygons. With **Path** on, each click also selects the shortest run of faces from the previous click.
  - **`3D box (6)`**: Place a resizable, nameable volume anywhere, **even in empty space**, to show where something new belongs and how big it should be. It selects every face whose centre is inside, hidden ones included, across all visible parts. See [how to use it](#-3d-box-6-point-at-anything-even-empty-space).
- **Free-Fly Navigation (`` ` `` or the viewport's **Fly** button)**: Game-style noclip camera for moving through large scenes. The cursor is captured; the mouse looks around, `W A S D` / arrows move, `Q` / `E` (or `Space`) go down/up, `Shift` is fast, `Ctrl` slow, and the scroll wheel sets the speed. Click selects whatever is under the crosshair with the current selection mode. `Esc`, `` ` `` or right-click leaves fly mode, and the orbit pivot moves to the surface you were looking at.
- **Live 3D Hover Preview**: Hovering over any part in `Part`, `Surface`, or `Layer` mode lights up the candidate selection in **electric cyan wireframe** before you click.
- **Multi-Selection for a Single Comment (`➕ Multi-Select`)**:
  - With `➕ Multi-Select` enabled (default), clicking multiple parts or surfaces—**even across completely different object layers**—accumulates them into a single selection. Clicking an already-selected part toggles it off.
  - The composer lists selected parts. Expand **Name or remove** to label individual regions, center the camera on one, or remove it from the selection.
  - Submitting a comment creates a `SpatialComment` containing `targets: Vec<CommentTargetSection>` with exact per-object `selected_faces`, 3D `world_anchor` / `local_anchor` coordinates, `surface_normal`, and local bounding boxes (`local_bounds_min` / `local_bounds_max`).
- **Whole scene**: Leave high-level instructions affecting the entire 3D model without pinning a specific surface.
- **Topological Grow / Shrink (`]` / `[`, or the selection chip)**: Expand or contract any face selection by one ring of neighboring faces.

### 2. 🎨 Tri-Planar 3D Procedural Shaders, Emissive Materials & Vertex Baking
- **8 Real-Time WGSL Tri-Planar 3D Procedural Patterns** (`src/shader.wgsl` — no UV unwrapping required):
  - `none` (Solid / Vertex Color)
  - `checker` (3D Checkerboard Tiles)
  - `bricks` (Staggered Masonry Bricks with Mortar Grooves)
  - `stone_blocks` (Ashlar Castle Stone Blocks with Per-Block Variation)
  - `wood_grain` (Concentric Timber Rings & Fibrous Grain)
  - `marble` (Turbulent Veined Marble)
  - `hex_grid` (Arcane / Sci-Fi Hexagonal Lattice)
  - `rune_circuit` (Glowing Concentric Rune & Circuit Channels)
- **Automatic Mesh Ambient Occlusion & Curvature Edge Wear (`bake_ao_and_curvature`)**:
  - Computes per-vertex concavity/convexity from neighbor umbrellas and bakes dark crevice shading + highlighted worn ridges into vertex colors.
- **Directional Top-Coat & Height Gradient Painting (`paint_gradient_and_normal_coat`)**:
  - Automatically coats upward-facing normals (moss, snow, dust, gold trim) and vertical height gradients.
- **Emissive Glow (`emission_color`, `emission_strength`)**:
  - Full HDR-style emissive glow for lanterns, crystals, portals, and arcane rings.

### 3. 🔨 Polygonal Mesh Modeling, Dynamic-Topology Sculpting & SDF Voxel Engine (via MCP)
- **Polygonal Mesh Engine (`src/mesh.rs`)**:
  - Primitives: `cube`, `sphere`, `cylinder`, `plane`, `torus`, `voxel_sphere`.
  - Operations (`edit_mesh`): `extrude`, `inset`, `bevel` (chamfer the border of the selected region), `bevel_edges` (flat or round bevels on every sharp edge), `solidify` (walls for an open surface), `bisect` (cut along a plane), `subdivide` (Catmull-Clark style quad/tri subdivision), `translate_selected`, `scale_selected`, `rotate_selected`, `delete_selected`, `select_by_normal`, `select_all`, `clear_selection`. Widths and distances are metres at the size the part has in the scene, so a cube stretched into a board gets even bevels.
- **Higher-level modeling (`src/modeling.rs`)**:
  - `boolean`: BSP-tree CSG union / subtract / intersect between two parts (windows, holes, grooves, joins). Only the overlap region is clipped, pieces of the same face are joined again, and non-overlapping parts are joined directly, so results stay light. Closed parts give a closed result, at any size.
  - `mirror_object`: reflect a part across a local axis, merged into the same mesh (without a wall between the halves, or doubled faces where the part is symmetric already) or as a new part.
  - `array_object`: linear, radial or spiral repeats (offset in metres along the part's own axes + rotation + scale per step), as separate parts or one mesh.
  - `add_lathe`: revolve a `[radius, height]` profile into vases, columns, bowls, finials.
  - `add_sweep`: sweep a round or custom cross-section along a 3D path for rails, pipes, branches, handles, mouldings (twist, taper and a changing thickness supported).
- **3D Surface Sculpting + Dynamic Topology (`src/voxel.rs`)**:
  - Brushes (`sculpt_stroke`): `draw`, `inflate`, `smooth`, `flatten`, `grab`, `pinch`, `crease` with X/Y/Z mirror symmetry and **Dyntopo** automatic local edge-split tessellation.
- **Volumetric SDF Voxel Engine (`src/voxel.rs`)**:
  - CSG operations (`voxel_brush`): `add_sphere`, `subtract_sphere`, `add_box`, `subtract_box`, `smooth_field`, `paint_color`.
  - Dual meshing modes: **Smooth Dual Surface Nets** (`smooth`) and **Blocky Voxel Cubes** (`blocky`), plus arbitrary-mesh **Voxel Remeshing** (`voxel_remesh`), which merges overlapping pieces, closes small holes and keeps vertex colours.
  - `voxel_brush` also works on mesh parts: the part is converted into voxels in place, and the grid grows when an added shape reaches past it.
- **Headless & Live Viewport Screenshot Rendering (`capture_viewport`)**:
  - Renders the 3D scene via `wgpu` to a `.png` file so AI agents can visually inspect their work from any camera angle.
- **Import / Export (`.obj`, `.stl`, `.glb` glTF 2.0)**:
  - Full round-trip import and export in [`src/io.rs`](src/io.rs). A file with several objects comes in as a group of parts that keep their names, places, colours and materials (`.glb`, and `.obj` with its `.mtl`). PNG pictures inside a `.glb` give each corner its colour.
- **Texture baking for game export (`bake_texture`)**:
  - Turn on **Bake colours into a texture** in either export dialog or set `bake_texture: true` on `export_model` or `library_export` to keep paint, procedural patterns, text and image layers. For example, a brick wall with a painted sign keeps the brickwork under the sign. Without baking, a `.glb` keeps only the part and vertex colours and warns about omitted patterns and layers.
  - Baking simplifies each part towards `max_triangles`, leaves out hidden faces, unwraps the remaining surfaces and stores their colours in one PNG inside the file (`TEXCOORD_0` and a base colour texture).
  - `texture_size` (1024, 2048 or 4096) is the largest texture allowed; a smaller one is written when it already holds all the painted detail. Identical parts share texture space, one-colour surfaces share a small swatch, and the rest get texels in proportion to how finely they are painted.
  - Shapes are not simplified past recognition: when the budget is smaller than the model allows, the export stops there and says so in `warnings`. Parts only hide each other's faces in a merged export; separate parts stay complete so they can be moved in the game. See [`src/bake.rs`](src/bake.rs).
  - Use a vertex-colour export to reimport painted models into this studio. Baked textures are intended for Godot and Blender; they come back as one colour per corner.

---

## 🚀 Quick Start

### Build & Run
```bash
# Run all unit tests
cargo test

# Launch Anima Engine
cargo run
```

### Connect an AI Coding Agent via MCP

#### 1. Claude Code
This repository includes a root [`.mcp.json`](.mcp.json) and [`CLAUDE.md`](CLAUDE.md). When you open this directory in **Claude Code**, it will automatically detect the `rust-modeler` MCP server, or you can register it explicitly:
```bash
# macOS / Linux
cargo build --manifest-path "/path/to/repo/Cargo.toml"
claude mcp add rust-modeler -- sh "/path/to/repo/scripts/mcp.sh"

# Windows (PowerShell / cmd)
cargo build --manifest-path "C:\path\to\repo\Cargo.toml"
claude mcp add rust-modeler -- "C:\path\to\repo\scripts\mcp.cmd"
```

#### 2. OpenAI Codex / Cursor / Windsurf
Read [`AGENTS.md`](AGENTS.md) (automatically loaded by Codex and compatible agents). You can invoke any MCP tool either over stdio (`sh scripts/mcp.sh` on macOS/Linux, `scripts\mcp.cmd` or `target\debug\rust_modeler.exe --mcp` on Windows) or directly from the shell via `--cmd`:
```bash
./target/debug/rust_modeler --cmd '{"tool":"get_comments","args":{}}'
./target/debug/rust_modeler --cmd '{"tool":"get_scene_info","args":{}}'
```

#### 3. Google Antigravity
Includes a pre-packaged Antigravity plugin in [`.agents/plugins/rust-modeler-mcp/`](.agents/plugins/rust-modeler-mcp/).

---

## 🛠 Complete MCP Tool Reference

| Tool Name | Purpose | Key Arguments |
| :--- | :--- | :--- |
| `get_scene_info` | Inspect all objects, transforms, materials, vertex/face counts, `unresolved_comments`, and `active_selection`. With more than 40 parts, only the main facts of each | `group`, `object_ids`, `offset` |
| `wait_for_feedback` | Block until the user sends comments, replies, or decides about a revision, then return the open comments and `feedback_batch` | `since_batch?: int`, `timeout_seconds?: float` |
| `report_progress` | Tell the user in a few plain words what you are doing now. Changes nothing in the scene | `text: string`, `comment_id?: int`, `step?: int`, `steps?: int` |
| `get_comments` | List sent spatial & general comments, including `targets` (multi-part selections), 3D anchors, face indices and `attachments` (reference image paths), and the comments on the asset library, with `library` naming the collection, folder or asset | `include_resolved?: bool`, `include_drafts?: bool` |
| `send_comments` | Send all draft comments as one batch (the GUI's Send to agent) | *(none)* |
| `clear_selection` | Clear face selections, the selected part and the focused comment (do this before review screenshots) | *(none)* |
| `request_changes` | Revert a ready revision and reopen its comments with the user's notes | `revision_id: int`, `notes?: string` |
| `select_comment_region` | Highlight all `targets` (`selected_faces`) of a `comment_id` and focus the camera | `comment_id: int`, `focus_camera?: bool` |
| `resolve_comment` | Mark a `comment_id` resolved and attach an `agent_reply` explaining the changes made | `comment_id: int`, `resolved?: bool`, `reply?: string` |
| `add_comment` | Programmatically add a spatial section comment or general scene comment | `comment: string`, `is_general?: bool`, `object_id?: int`, `local_point?: [x,y,z]`, `radius?: float` |
| `capture_viewport` | Render the 3D viewport to a PNG file and return the picture, for AI visual self-inspection | `path?: string`, `width?: int`, `height?: int`, `yaw_deg?: float`, `pitch_deg?: float`, `distance?: float`, `target?: [x,y,z]`, `shading?: string`, `frame?: string` (`scene` \| `selection` \| `object` \| `comment`), `comment_id?: int` |
| `launch_gui_window` | Spawn the live 3D Modeler GUI window if not already open | *(none)* |
| `clear_scene` | Remove all objects from the scene (undoable) | *(none)* |
| `add_primitive` | Add a `cube`, `sphere`, `cylinder`, `plane`, `torus`, or `voxel_sphere` | `shape: string`, `name?: string`, `size?: float`, `radius?: float`, `height?: float`, `subdivisions?: int`, `position?: [x,y,z]`, `rotation_deg?: [x,y,z]`, `scale?: [x,y,z]`, `color?: [r,g,b]` |
| `transform_object` | Move, rotate, scale, rename, or show/hide an object | `object_id?: int`, `name?: string`, `position?: [x,y,z]`, `translate_delta?: [x,y,z]`, `rotation_deg?: [x,y,z]`, `scale?: [x,y,z]`, `new_name?: string`, `visible?: bool` |
| `set_material` | Set PBR material, 3D procedural shader `pattern`, emissive glow, and bake vertex AO / edge wear / top-coat | `object_id?: int`, `color?: [r,g,b]`, `secondary_color?: [r,g,b]`, `roughness?: float`, `metallic?: float`, `flat_shading?: bool`, `sharp_angle_deg?: float` (edges that turn more are shaded sharp, default 40), `pattern?: string`, `texture_scale?: float`, `emission_color?: [r,g,b]`, `emission_strength?: float`, `bake_ao?: bool`, `ao_strength?: float`, `wear_strength?: float`, `bottom_color?: [r,g,b]` / `top_color?: [r,g,b]` (vertical gradient), `top_coat_color?: [r,g,b]` (snow, moss or dust on what faces up in the scene) |
| `boolean` | CSG between two parts; the target keeps the result, the tool part is removed unless `keep_tool` | `object_id?: int`, `tool_object_id: int`, `operation: string` (`union` \| `subtract` \| `intersect`), `keep_tool?: bool` |
| `mirror_object` | Mirror a part across a local axis | `object_id?: int`, `axis: string`, `merge?: bool` |
| `array_object` | Repeat a part with a per-step offset / rotation / scale | `object_id?: int`, `count: int`, `offset?: [x,y,z]`, `rotation_deg?: [x,y,z]`, `scale?: float`, `merge?: bool`, `instanced?: bool` |
| `add_lathe` | Revolve a `[radius, height]` profile around Y | `profile: [[r,h],...]`, `profile_commands?`, `curve?: string`, `segments?: int`, `angle_deg?: float`, `cap?: bool`, `name?`, `color?`, `position?` |
| `add_sweep` | Sweep a cross-section along a path | `path: [[x,y,z],...]`, `radius?: float`, `sides?: int`, `profile?: [[x,y],...]`, `profile_shape?`, `profile_commands?`, `curve?: string`, `scale_curve?: [[t,scale],...]`, `closed?: bool`, `cap?: bool`, `twist_deg?: float`, `end_scale?: float`, `name?`, `color?`, `position?` |
| `edit_mesh` | Polygonal mesh modeling on selected faces or faces matching a normal | `object_id?: int`, `operation: string` (`extrude`, `inset`, `bevel`, `bevel_edges`, `solidify`, `bisect`, `subdivide`, `translate_selected`, `scale_selected`, `rotate_selected`, `delete_selected`, `select_by_normal`, `select_all`, `clear_selection`, `bridge`, `fill_holes`, `weld`, `flip_normals`, `smooth`, `subdivide_smooth`, `decimate`), `select_faces?: int[]`, `select_faces_by_normal?: [x,y,z]`, `distance?: float`, `inset_factor?: float`, `width?: float` (bevel, bevel_edges), `segments?: int` / `angle_deg?: float` (bevel_edges), `thickness?: float` / `offset?: float` (solidify), `plane_point?` / `plane_normal?: [x,y,z]` / `clear_inner?` / `clear_outer?: bool` (bisect), `ratio?: float` / `triangles?: int` (decimate), `delta?: [x,y,z]` |
| `query_geometry` | Read real geometry: world bounds and size, per-face centre / normal / area, connected regions of the selection | `object_id?: int`, `scope?: string` (`object` \| `selection` \| `faces`), `faces?: int[]`, `max_faces?: int`, `include_vertices?: bool` |
| `measure` | Gap, overlap and distance between two parts, or the length along points | `object_id?: int`, `other_object_id?: int`, `points?: [[x,y,z],...]` |
| `check_mesh` | Holes, flipped / inside-out faces, zero-area faces, overlapping and floating parts, with the fix for each, plus `weight`: total triangles against a game budget and the heaviest parts. Of more than 40 parts, only those with issues, 40 at a time | `object_id?: int`, `offset?: int`, `triangle_budget?: int` |
| `select_faces` | Select faces by box, sphere, connected piece, surface, normal, similarity, path, invert, grow or shrink | `mode: string`, `op?: string` (`replace` \| `add` \| `subtract`), `object_id?: int`, `min?`, `max?`, `center?`, `radius?`, `seed_face?: int`, `normal?`, `by?: string` |
| `add_mesh` | Create a part from raw vertices and polygon faces (no `.obj` round trip) | `vertices: [[x,y,z],...]`, `faces: [[i,...],...]`, `vertex_colors?`, `name?`, `color?`, `position?` |
| `add_extrude` | Raise a 2D outline into a solid, with optional holes, bevelled edges, taper and twist | `height: float`, one of `profile: [[x,z],...]`, `profile_shape: {type, ...}` (`circle` \| `ellipse` \| `polygon` \| `rounded_rect` \| `star` \| `gear` \| `arch`) or `profile_commands: [{cmd, ...}]` (`move` \| `line` \| `quad` \| `cubic` \| `arc`), `curve?: string` (`polyline` \| `catmull_rom` \| `bezier`), `holes?: [...]`, `bevel_size?: float`, `bevel_segments?: int`, `top_scale?: float`, `twist_deg?: float`, `segments?: int`, `cap?: bool` |
| `add_loft` | Skin a surface through cross-section rings | `sections: [[[x,y,z],...],...]`, `curve?: string`, `resample_points?: int`, `cap?: bool`, `closed?: bool` |
| `deform_object` | Bend, twist, taper, roughen (`displace`) or reshape with a `lattice` a part or its selected faces | `mode: string`, `axis?: string`, `toward?: string`, `angle_deg?: float`, `factor?: float`, `amplitude?: float`, `frequency?: float`, `octaves?: int`, `seed?: int`, `resolution?: [nx,ny,nz]`, `points?: [{ijk, delta}]` |
| `add_sdf_mesh` | Build one closed, organic shape from a tree of simple solids that melt into each other, with colours that blend. [Every node](https://coluracetam.github.io/rust-ai-3d-modeler/tools.html#add_sdf_mesh) | `sdf: {op, …}`, `resolution?: int`, `max_triangles?: int`, `bounds_min?: [x,y,z]`, `bounds_max?: [x,y,z]`, `smooth_iterations?: int` |
| `set_parent` | Make parts move, turn, scale and hide with another one, or detach them. Positions stay in world space | `object_id?: int`, `group?: string`, `object_ids?: [int]`, `parent_id?: int`, `keep_world_transform?: bool` |
| `set_pivot` | Set the point a part turns and scales around, such as a hinge | `object_id?: int`, `pivot?: [x,y,z]`, `preset?: string`, `keep_world_position?: bool` |
| `instantiate_object` | Make linked copies that share one shape: changing one changes them all | `object_id?: int`, `count?: int`, `position?: [x,y,z]`, `offset?: [x,y,z]`, `rotation_deg?`, `scale?`, `color?`, `parent_id?: int`, `name?: string` |
| `make_unique` | Give linked copies a shape of their own | `object_id?: int`, `group?: string`, `object_ids?: [int]` |
| `run_geometry_script` | Make one or many parts with a small script, for what needs loops, formulas or chance. It sees only its parameters, never files or the scene. [Every function](https://coluracetam.github.io/rust-ai-3d-modeler/tools.html#run_geometry_script) | `code: string`, `params?: {…}`, `group?: string`, `clear_group?: bool`, `name?: string`, `parametric?: bool`, `position?: [x,y,z]` |
| `update_part_recipe` | Change the sizes of a part made by a generator or a script without building it again; its modifiers are applied again | `object_id?: int`, `params?: {…}`, `code?: string`, `kind?: string`, `replace?: bool` |
| `set_modifiers` | Give a part a list of modifiers that can be changed later: bevels, arrays, mirrors, deformers and holes that follow the part they are cut with | `object_id?: int`, `modifiers: [{type, enabled?, …}]` |
| `add_modifier` / `remove_modifier` | Add one modifier to the list, or take one back | `object_id?: int`, `modifier: {type, …}`, `index?: int` |
| `apply_modifiers` | Make a plain mesh of the part as it looks now | `object_id?: int` |
| `join_objects` | Make one part out of several; the first keeps its id, place and material | `object_ids: int[]` or `group: string`, `new_name?: string` |
| `separate_object` | Make every loose piece, or the selected faces, a part of its own | `object_id?: int`, `mode?: string` (`loose` \| `selected`), `new_name?: string` |
| `align_object` | Line a part up with another, stack it, or rest it on the ground | `object_id?: int`, `target_object_id?: int`, `x?` / `y?` / `z?`: `min` \| `center` \| `max` \| `before` \| `after` \| `ground`, `gap?: float` |
| `scatter_object` | Spread copies of a part over another part's surface (seeded) | `object_id?: int`, `target_object_id: int`, `count?: int`, `seed?: int`, `scale_min?`, `scale_max?`, `min_normal_y?: float`, `merge?: bool`, `instanced?: bool` |
| `paint_faces` | Colour only the selected (or listed) faces of a part | `color: [r,g,b]`, `object_id?: int`, `faces?: int[]`, `blend?: float` |
| `capture_views` | Render several angles into one contact-sheet PNG | `path?: string`, `views?: string[]`, `frame?: string` (`scene` \| `selection` \| `object` \| `comment`), `comment_id?: int`, `cell_width?: int`, `cell_height?: int` |
| `batch` | Run many tool calls in one round trip. A failure undoes the whole batch, unless `stop_on_error` is `false` | `commands: [{tool, args}]`, `stop_on_error?: bool` |
| `sculpt_stroke` | Apply 3D sculpting brush (`draw`, `inflate`, `smooth`, `flatten`, `grab`, `pinch`, `crease`) with optional `dyntopo` | `object_id?: int`, `brush: string`, `point?: [x,y,z]`, `points?: [[x,y,z],...]`, `radius?: float`, `strength?: float`, `symmetry_x?: bool`, `dyntopo?: bool` |
| `voxel_brush` | Volumetric SDF CSG (`add_sphere`, `subtract_sphere`, `add_box`, `subtract_box`, `smooth_field`, `paint_color`); a mesh part is converted into voxels first | `object_id?: int`, `operation: string`, `center?: [x,y,z]`, `centers?: [[x,y,z],...]`, `radius?: float`, `color?: [r,g,b]`, `meshing_mode?: string` (`smooth` \| `blocky`), `resolution?: int` (`12..128`, for the conversion) |
| `voxel_remesh` | Remesh any object into one closed, uniform mesh; `warnings` names detail thinner than a voxel | `object_id?: int`, `resolution?: int` (`12..128`) |
| `set_camera_and_viewport` | Orbit/zoom camera, place a first-person camera (`eye` + `look_at`), set view preset (`front`, `right`, `top`), or switch shading (`lit`, `clay`, `wireframe`) | `target?: [x,y,z]`, `distance?: float`, `yaw_deg?: float`, `pitch_deg?: float`, `eye?: [x,y,z]`, `look_at?: [x,y,z]`, `preset?: string`, `shading?: string`, `wireframe_overlay?: bool`, `show_grid?: bool` |
| `import_model` / `export_model` | Import or export `.obj`, `.stl`, or `.glb` (glTF 2.0) files. `.glb` export is game-ready for Godot and Blender: named nodes, materials, vertex colours, optional merging, collision shapes, a triangle budget and texture baking (`bake_texture`: low-poly mesh with UVs and one embedded colour texture, so painted detail survives the budget) | `path: string`; import: `name?: string`, `scale?: float` (0.001 for millimetres), `merge?: bool`; any export: `scale?: float`, `origin?: string` (`keep` \| `base`), `all?` / `object_ids?` / `names?` / `group?` / `selection?`; `.glb` export: `merge?: bool`, `collision?: string` (`none` \| `box` \| `convex` \| `part_boxes` \| `mesh`), `max_triangles?: int`, `bake_texture?: bool`, `texture_size?: int` (1024 \| 2048 \| 4096), `target?: string` (`godot` \| `blender`), `root_name?` |
| `set_texture` | Put text or a PNG image on a part without adding geometry (titles, labels, signs): projected onto a side of the part, the selected faces or an explicit rectangle; up to 4 layers per part; exported through `bake_texture` | `object_id?: int`, `text?: string` or `image_path?: string`, `side?: string` (`front` \| `back` \| `left` \| `right` \| `top` \| `bottom`), `region?: [l,t,r,b]`, `rotate_deg?: 0\|90\|180\|270`, `text_color?`, `background?`, `fit?`, `depth?`, `opacity?`, `layer?: string`, `clear?: bool` |
| `undo` / `redo` | Step backward or forward through the undo history | *(none)* |
| `list_projects` / `new_project` / `open_project` / `save_project` | Projects live in the projects folder (`~/.local/share/rust_modeler/projects` on Unix, `%LOCALAPPDATA%\rust_modeler\projects` on Windows). List them, start one by name (`save: true` creates its file at once), or switch (`save_current: true` saves the one being left first) | `name?: string`, `path?: string`, `save?: bool`, `save_current?: bool`, `recover?: bool` |
| `delete_object` | Delete a part, or several as one undo step (for example a whole inserted asset) | `object_id?: int`, `name?: string`, `object_ids?: [int]`, `group?: string`, `delete_children?: bool` |
| `library_list` | List the asset library: its collections and folders, and every asset with the ones it is in | `collection?: string`, `section?: string`, `search?: string` |
| `library_show` | Open the full library view in the GUI | *(none)* |
| `library_save_asset` | Save the whole model (`all: true`) or chosen parts as one reusable asset; without `all` / `object_ids` / `names` / `group` the current selection is saved | `name: string`, `section?: string`, `subsection?: string`, `all?: bool`, `object_ids?: [int]`, `names?: [string]`, `group?: string`, `description?`, `tags?: [string]`, `collection?: string`, `overwrite?: bool`, `thumbnail?: bool` |
| `library_insert_asset` | Add a copy of an asset to the scene, base centre at `position` | `asset: string` (`Section/Subsection/Name` or a unique name), `position?: [x,y,z]`, `rotation_y_deg?: float`, `scale?: float` |
| `library_export` | Export library assets as `.glb` files for Godot (snake_case names, merged parts, optional collision; reports each `res://` path) or Blender (original names, separate parts) | `directory: string`, `asset?: string`, `collection?`, `section?`, `subsection?`, `target?: string` (`godot` \| `blender`), `collision?: string`, `merge?: bool`, `max_triangles?: int`, `bake_texture?: bool`, `texture_size?: int`, `scale?: float` |
| `library_create_section` / `library_delete_section` | Create a section or subsection, a place on disk for the files of assets; delete an empty one | `section: string`, `subsection?: string` |
| `library_edit_collection` / `library_delete_collection` | Create or rename a collection or a folder in it (`Castle game/Props`) and add, move or remove assets; delete one, keeping its assets | `collection: string`, `add?: [string]`, `remove?: [string]`, `new_name?: string` |
| `library_move_asset` / `library_delete_asset` | Move or rename an asset; delete moves it to the library's `.trash` folder | `asset: string`, `section?`, `subsection?`, `name?` |

---

## 📂 Architecture Overview

See [`AGENTS.md`](AGENTS.md) for a deep dive into every module, data structure, IPC protocol, and workflow for AI agents.
