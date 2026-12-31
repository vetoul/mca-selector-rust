[MCA Selector](../README.md)

# Desktop guide

This guide follows the development branch. For features available in your release, use the guide included in the Windows ZIP.

## Open a world

Open **MCA Selector.exe**, then choose **Open world** or **Try sample world**. The sample is generated locally. Choose a folder containing a Java save, a dimension directory or a standalone region directory.

If the folder contains several dimensions, click one to open it. The list shows localized names for the Overworld, Nether and End. For other dimensions it shows the folder name or custom ID. The details show the selected terrain path. You can also use **↑**, **↓**, **Home** or **End**, then **Enter** to open or **Esc** to cancel. Only the chosen dimension’s region headers are read. Use **Switch dimension** to return to the list. A check mark identifies the current dimension.

While a world opens, the status bar counts terrain regions as the editor reads their headers. Press **Esc** or click **Cancel** to keep your current map, selection and undo history. This also works when reloading with **F5**, switching dimensions, changing layer folders or reading a source world for import or paste.

The desktop remembers the monitor, normal window size, position and maximized state when you close it. If that monitor is disconnected, the window opens on the primary display. This setting is independent of saved map views. Windows manages snap groups.

If a saved setting fails to load, open **Details** in the status bar to see which setting was affected. Other valid settings still apply. For example, an unreadable timing log won’t reset the map view or saves folder.

You can drag a save folder, `level.dat`, a dimension folder or its `region` directory from Explorer onto the map. Dropping one or more `r.x.z.mca` files from the same `region` directory opens the containing map. With a world open, drop a single CSV onto the map to load it or [combine it with your selection](#select-and-filter-chunks). Dropping it onto a **Selection** rule in **Edit rules** sets the draft path instead.

In builds after v0.1.0, use **Open world** to choose a separate terrain folder such as `terrain-backup`, or drop its `r.x.z.mca` files on the map. The **Terrain** badge means the editor opened every terrain region in that folder. This also applies to a lone `region` folder outside a recognized save. To include sibling POI and entity layers, open the complete save.

Use terrain files only. Renamed POI or entity files can look like terrain files. Keep referenced `.mcc` files alongside their regions. Saving writes the terrain and its external chunks to a new `region` directory and leaves unrelated files behind. When either dimension is unknown, a paste leaves dimension-qualified targets such as lodestone positions unchanged.

To open a world with a saved selection, run this in PowerShell from the extracted folder.

```powershell
& ".\MCA Selector.exe" --world "WorldCopy" --selection "short.csv" --query "xPos < 32" --radius 2
```

Both Windows executables accept `--mode open`. You can also launch the editor with `mca-selector-cli.exe -m open --region "WorldCopy/region"`. Add `--poi` or `--entities` for separate layer folders. For a custom terrain folder name, pass both `--world` and `--region`.

The CSV loads after the world opens. Press **Esc** to cancel the load and keep the map open. The optional query and radius fill in the filter controls. Review them and choose **Run filter** when ready. To restrict the filter to the CSV, turn on **Search inside selection** first.

Open the whole save and choose **Switch dimension** to include the other dimensions and level metadata in a copy. When `test:sky` and `test:sky/moon` both contain terrain, the picker lists them separately. Opening a dimension folder or its `region` directory directly limits the copy to that folder and its contents. If the enclosing save has `level.dat`, the editor recognizes `DIM-1`, `DIM1`, numbered mod folders and `dimensions/<namespace>/<path>`. A detached folder with no identifying save defaults to the Overworld.

If a save has both layouts for the same dimension, look for **Old layout** and **New layout**. For example, the two Nether entries point to `DIM-1` and `dimensions/minecraft/the_nether`. Both use `minecraft:the_nether` for player filters and item data. Check the terrain path before editing.

Older modded saves can have folders such as `DIM7` or `DIM-42`. Look for those names at the end of the dimension list. To find players in a numbered dimension, open the whole save, select that dimension and use `PlayerLocation contains "@world"`.

**Saves folder** on the welcome screen or under **View → World** sets the starting folder for opening worlds, importing chunks and locating the source of a Java clipboard selection. Choose **Reset** for automatic detection. If your folder is unavailable, the dialog tries `%APPDATA%\.minecraft\saves` and then the Windows default. This preference only changes where input dialogs start. It never opens a save or sets an output folder.

**Open recent** (Ctrl+Shift+O or the arrow beside **Open world**) remembers the last ten opened world paths and dimensions in `%LOCALAPPDATA%\MCA Selector\recent.sqlite`. Choose **Clear** in that panel to forget the list. The app never automatically reopens the last world. It remembers each dimension list locally and shares it with a [trusted Groovy script](scripting.md#desktop-commands) only if you choose **World folders** or **Both lists**.

**Open recent**, **Reload**, layer changes and native cross-window paste keep the exact dimension folder. A save can have both `DIM-1` and `dimensions/minecraft/the_nether`. If the selected folder disappears or an older record could refer to either folder, use **Open world** to choose the intended one. Copy the chunks again for cross-window paste.

When using Preview 23 or earlier, check the terrain path before editing a save that changed layouts. Reopen it through **Open world** if necessary. If you edited the wrong dimension, repeat the operation on a fresh copy of the original backup.

Choose **Language** in the toolbar to switch between 19 locales. Narrow windows show the current two-letter code in its place. This preference is saved separately from the map view. Use `"MCA Selector.exe" --locale de_DE` to override it for one launch. Translations cover the main map, selection, transfers, structure markers and NBT editor controls. File dialogs use the language selected when you started the operation for their titles and suggested world names. Windows supplies the system buttons. Save confirmations keep the exact output path, including Unicode names. Progress messages distinguish a copy without the selected chunks from a copy without filter matches. Clipboard messages distinguish a system copy from a selection available only in the current window. If an overlay limit fails to parse, the status bar names the field and shows an example. **Details** keeps the original parser message. Some advanced settings and diagnostics still use English. Query syntax and NBT identifiers do not change with the interface language.

The **View** panel has four tabs. Use **Map** for navigation and markers, **Overlay** for data, **Style** for terrain height, colors and shading, and **World** for folders, processing and cache settings. On the first three tabs, choose **Save view defaults** to remember the two grids, coordinates, structure visibility, terrain height and mode, shading and overlay across restarts. The local settings database is separate from the terrain cache. Map defaults exclude world paths, selections and editing commands. The optional saves folder is stored separately in the same database.

On the selection panel or under **View → Style**, choose **Top** for the surface, **≤ Y** for the highest visible block at or below Y, **Layer** for a single horizontal slice or **Caves** to look for floors under a roof. Adjusting Y from **Top** switches to **≤ Y**. Other modes stay selected.

Drag the slider from −64 to 319 to preview a height. Release to redraw the map or press **Esc** to cancel. For custom heights, click the **Y** field, enter a whole number from −2048 to 2047 and press **Enter**. The thumb stays at the nearest end when the value is outside the slider range. Scroll over the slider or number to move one block at a time. These controls change the view and PNG export. They leave your world and selection intact.

Choose **View → World → Save view** for a dimension you want to see differently. For example, save a slice at Y=64 in the Nether and keep the surface in the Overworld. The app remembers the terrain mode and height, shading, colors, grids, coordinates, markers and overlay settings for that terrain folder in `%LOCALAPPDATA%\MCA Selector\settings.sqlite`. Opening it again fits the camera to the map and restores the saved view. Other folders keep your shared session settings.

**Forget view** removes the saved view and leaves the current map as it is. Reopen the dimension to use the shared settings. **Reload** (F5) keeps your live changes. Keyboard shortcuts, the tile memory limit and the preset list stay shared. Switch away from Script before saving a view.

**Reset view** restores the surface, Y=56 for slices, shading, colors, grids and marker settings. It switches off coordinates and the overlay. Your camera position, selection, overlay inputs and presets, keyboard shortcuts and tile memory limit stay as they are. Choose **Save view defaults** to keep the reset for future sessions or **Save view** to replace the current dimension’s saved view.

For a save with separate folders, open **View → World → Paths** and choose **Region** (terrain), **POI** or **Entities**. The **Custom paths** badge takes you back to those folders. Changing terrain clears the selection and undo history. Changing only POI or entities keeps them. **Reset** restores the standard folder for that layer. Full world copies place the chosen data in standard folders in the output. Check each layer before saving.

You can also launch `"MCA Selector.exe" --world WorldCopy --region Terrain --poi Places --entities Mobs`. Each override must exist. **Reload** and **Open recent** use the chosen paths for that dimension. Opening a world normally or switching dimensions uses standard folders. Native cross-window copy stores the layer paths locally. **Copy for Java** includes all three paths on the clipboard.

On the welcome screen, choose **Settings** or press **Ctrl+,** to set thread limits or turn on **Record timings** before opening a world. Press **Esc** to close the panel. With a world open, **Ctrl+,** opens **View → World** instead.

Under **Processing**, clear **Process threads** for automatic sizing or enter 1–128. Set **Write threads** to limit concurrent region file syncs during a world copy (default 4). Choose **Save** beside **Processing**. The write limit takes effect on the next copy. Restart for a new process limit. `--process-threads` and `--write-threads` override either value for one launch unless you explicitly save the processing settings.

**Max files** keeps prepared terrain from nearby regions for faster height, layer, cave and shading changes. The default is 1. Set 0 to disable reuse or try 4 when viewing a region boundary. The new limit applies on the next redraw after saving. The viewer accepts up to 128 files and budgets 128 MiB for their terrain and palettes, separately from the preview pixel budget. If a region is too large, the viewer draws it from disk and remembers the space it needs until the file changes or leaves the nearby set. Reloading or clearing the map cache discards the prepared terrain. The budget still counts memory held by workers finishing an earlier view. Exports and edits always bypass it.

**Record timings** saves a desktop preference and starts a local timing log. **Show log file** selects `cli.log` in Explorer or opens its folder if no log exists yet. Reopen a world to measure loading from the start. Switch recording off to stop future entries. The file stays on disk. The [CLI guide](cli.md) lists the recorded measurements and the temporary `--debug` option.

## Protect your saves

**Use closed, disposable copies.** World edits and chunk exports always use a new destination. Keep an independent backup. A world being saved by Minecraft or a server can change between reads. Game compatibility has not been validated across all supported versions.

If the editor cannot open a world, detects changed files or rejects a destination, check the status bar for advice in your selected language. Choose **Details** to see the path and underlying error. The map and NBT editor both offer **Copy full message** for long errors. **Back** closes the dialog without changing the clipboard. Check for world paths or private information before sharing a message.

If a filter stops while reading a chunk, the status bar shows its coordinates. **Details** identifies the layer file and the slot in its region header. For example, chunk (−95, 66) occupies slot 65 of `r.-3.2.mca`. A failure in `entities/r.-3.2.mca` concerns the entity data. The terrain for the same coordinates lives in `region/r.-3.2.mca`. For a missing external payload, look for the full `.mcc` path in the message.

A red cross on the terrain map means a chunk couldn’t be read. Hover over the cross for its coordinates. The status bar gives the count for the affected region and the first error. At low zoom, zoom in to see the crosses. If an external chunk file was missing, restore it on a disposable copy and press **F5**. This preview does not repair the world. Invalid region headers can still prevent opening the world.

When you open a world, the editor records the size and modification time of `level.dat` and the active dimension’s terrain, entity and POI files, including external chunks. On NTFS it also checks the file’s change time. This helps detect edits even if another program restores the original modification time. A file attribute change can also trigger a reload request.

Before staging and publishing an edited world or exporting chunks, the editor checks the files again. Imports check both worlds. In builds after v0.1.0, the Windows editor also checks the files directly on NTFS. This catches changes made through another hard link even when the export skips the affected region and its directory entry still shows the old timestamps. A change to the occupied terrain slots also stops the operation when the region is read. Close other editors, press **F5** to reload and review your selection. These checks cannot prevent concurrent writes and can miss edits if the filesystem reports identical metadata and the same occupied slots.

When copying large files such as other dimensions or mod data, the status bar shows MiB for each file of at least 16 MiB. Esc can interrupt a copy while the file is still being transferred.

Use **Save CSV** (Ctrl+S) to keep a selection. To update an existing selection on Windows, choose its `.csv` file and confirm **Replace selection CSV?** after checking the path. **Cancel** keeps the previous file and leaves your selection on the map. The editor refuses to replace linked files, read-only files or CSVs it cannot read as selections. The command line still requires a new output path.

The app warns before closing, switching worlds or dimensions, or changing the terrain folder if the selection is unsaved. Choose **Keep open** or **Cancel** to go back and save it. The warning clears when you open a CSV directly or undo back to the saved selection. Combining selections can change the result. Save again to keep those changes. **F5** keeps your selection and undo history.

## Keyboard and mouse shortcuts

Press once for each toggle, selection change or reload. Holding a key repeats zoom, height adjustments and arrow-key movement. Holding Ctrl+C and releasing Ctrl first keeps the selection intact. Release C and press it again to clear.

Finish a map drag by releasing the button you started with. Other mouse buttons leave that drag alone. To discard a rectangle or brush stroke before committing it, press **Esc**. Switching away from the window also discards an unfinished selection.

While choosing a dimension or a PNG resolution, use the arrow keys to move, **Enter** to confirm or **Esc** to go back. Map shortcuts resume when the chooser closes. **Ctrl+Q** still checks for unsaved work.

Press **F1** on the welcome screen or map, or click **? F1** in the status bar. The panel shows the installed version, credits and common shortcuts. It reflects the **Java shortcuts** setting. **User guide** and **Credits** reveal the bundled files in Explorer. If the files are missing, the corresponding guide opens on GitHub in your default browser. Press **Esc** to close the panel.

In builds after v0.1.0, **Report a bug** opens the [GitHub form](https://github.com/vetoul/mca-selector-rust/issues/new?template=bug.yml) with the app version filled in. The link includes no world data, file paths or logs. You can edit the report before submitting it. Remove private information from screenshots and error messages.

On Windows, **Check for updates** requests the public list of releases from GitHub. This only happens when you click it. The request contains no world names, paths or account credentials. Preview builds can see new previews as well as stable versions. Stable builds check for stable versions only. Click a newer version number to review the release in your browser. The app never downloads or installs an update on its own.

| Control | Effect |
|---|---|
| Left drag, right drag | Add or subtract chunks. Below four pixels per chunk, a new drag selects whole regions. Changing zoom during a drag or brush stroke keeps its starting mode until you release the button. |
| Select empty chunks | Include positions without terrain in rectangles and brush strokes. This is off when you open a world. |
| B or Shift + left or right drag | B toggles the brush. Paint or erase a continuous freehand stroke. Esc cancels the stroke. |
| Mouse wheel | Zoom around the pointer |
| + or =, − | Zoom in or out around the map center. With **Java shortcuts** enabled, each press changes zoom by 5%. |
| Ctrl and + or − | Zoom by a factor of 1.4 in either shortcut layout |
| Middle drag or Ctrl + left drag | Pan without changing the selection, the active tool or the placement of pasted chunks. |
| Precision touchpad | Pan with two fingers. Pinch or hold Ctrl while scrolling to zoom around the pointer. |
| Horizontal wheel or Shift+wheel | Pan horizontally |
| WASD or arrow keys | Hold to pan, combine directions to move diagonally, hold Shift for double speed |
| Ctrl+P | Save a PNG of the current map view, including visible selections, coordinates, markers and grids. |
| Ctrl+G | Enter coordinates. **Enter** keeps your zoom. **Shift+Enter** zooms in to at least 100%. |
| Ctrl+0 | Reset zoom to 100% |
| E | Open or close the **Style** tab for rendering settings |
| Ctrl+, | Open **Settings** on the welcome screen or **World** settings on the map |
| F1 | Open or close the About panel and shortcut list |
| F5 | Reindex the open dimension and refresh the map. Retains the camera, selection masks and undo history. Counts adjust to the new terrain. |
| K | Cycle block coordinates through Dynamic, Edge, Grid and Off. Dynamic puts labels on the edges when zoomed out. |
| M | Show structure starts. **View → Map** lists visible types and counts. Toggle individual types or restore all of them. |
| N | Cycle enabled preset types and terrain. Without presets, cycle the built-in metrics. |
| O | Cycle the enabled presets for the current metric |
| F, G, H | Fit the world, toggle both grids, toggle the activity overlay |
| Ctrl+T, Ctrl+R | Toggle the chunk grid and region grid independently in **View**. Chunk lines appear at four pixels per chunk or closer. |
| Ctrl+A, I, C, Ctrl+Z | Select all, invert, clear, undo |
| Ctrl+Y or Ctrl+Shift+Z | Redo a selection change |
| Shift+I | Invert within regions containing selected chunks |
| Ctrl+C, Ctrl+V | Copy existing chunks, then place them in the current world or another open world |
| Drag preview, arrow keys, Esc | Position the import, nudge one chunk, cancel placement |
| Ctrl+E or Ctrl+B | Inspect the single selected chunk in the NBT editor |
| Ctrl+I, Ctrl+S | Open or save a selection CSV |
| Ctrl+Shift+I, Ctrl+Shift+E | Choose an import folder or export selected chunks |
| Ctrl+U, Ctrl+Shift+U, Ctrl+L | Invert, invert within selected regions or clear |
| Ctrl+Q | Close the window, with the same checks as the title bar close button |
| Ctrl+F, Ctrl+N, Ctrl+H | Focus the query, field changes or overlay controls |
| Ctrl+D, Ctrl+M | Save a new world with the selection removed, two chunks swapped or a chunk moved |
| Ctrl+K, Ctrl+Shift+K, Ctrl+J | Clear cached tiles for visible regions, this dimension or selected regions |
| Page Up, Page Down | Raise or lower Y by one block |
| Top, Layer, Caves | Show the surface, one horizontal slice, or the first floor below a roof and gap |
| Click filter, type or paste, Enter | Replace the filter and run it. Esc during a scan cancels it and discards partial results. |
| Filter options | Expand matches by 0 to 128 chunks, or search inside the current selection. With both options enabled, expansion stays inside the selection. |
| Grow current selection | Expand the selected area by the chosen radius. Works with inverted selections. |

Some touchpad drivers send ordinary wheel events. If scrolling zooms on your device, use middle drag or the arrow keys to pan.

In builds after v0.1.0, keyboard zoom keeps the block and chunk readout under the pointer up to date. You can hold a pan key and zoom at the same time. During a drag, the rectangle, brush or paste preview follows the chunk under the pointer as the scale changes. Press **Ctrl+0** in region mode to center the chunk currently under the pointer at 100%.

With **View → Map → Java shortcuts** enabled, Ctrl+Z hides or restores coordinate labels in the last selected style. Press K to cycle through Dynamic, Edge, Grid and Off. Ctrl+Y toggles structure markers and Ctrl+E exports CSV. Use the sidebar for selection undo and redo in this mode. Text fields and NBT editing keep their own shortcuts. Save view defaults to retain the choice.

## Edit text

Click a field to select its contents. Click again to place the caret, double-click a word or drag to select a range. Ctrl+Left and Ctrl+Right move by word. Hold Shift to extend the selection. Ctrl+Z and Ctrl+Y undo or redo typing within the field. Each direction retains up to 64 edits and 1 MiB of replacement text. A completed input method composition counts as one edit. Esc restores the original text.

When a filter or change command begins with `Script:`, the editor shows a newline shortcut in place of **Edit rules** or **Edit fields**. A standalone change script controls which tags it creates. **Create missing fields** returns to its previous setting when you switch back to field assignments.

In a filter, change command, field value or overlay script, press **Shift+Enter** for a new line. Enter keeps its usual action, which can run the filter or apply an overlay. The active field shows up to six lines. Use ↑ and ↓ to move between lines, Home and End for the current line, or Ctrl+Home and Ctrl+End for the entire field. Hold Shift while moving to select across lines.

For standalone Java scripts that require Groovy, see [Groovy commands and live maps](scripting.md#desktop-commands). The JAR and script run with your account’s permissions.

While editing a [script](scripting.md), use **Ctrl+N** for a new draft, **Ctrl+O** to open a file, **Ctrl+S** to save and **Ctrl+Shift+S** to save under a new name. These shortcuts apply to the active script editor. To save a selection CSV, leave the text field first or use **Save CSV**.

## Select and filter chunks

The world name and selection count stay visible as you scroll the filter controls. Use the mouse wheel, drag the scrollbar or click the track to jump. The selection count includes only generated chunks. In a large world, **<0.1%** means at least one chunk is selected and **>99.9%** means some chunks are still unselected. Only a complete selection shows **100.0%**.

Turn on **Select empty chunks** to draw across unexplored terrain or prepare a CSV for another world. Each drag or brush stroke still takes one undo step. **Save CSV** keeps the selected positions even when the counter reads zero. Turning the option off hides highlights outside existing regions and keeps your selection intact. Selecting empty positions creates no terrain.

A position with no terrain can still hold entities or points of interest (POIs). In builds after v0.1.0, **Export chunks** and **Save copy without selection** work on those records even when the counter reads zero. The save dialog then shows **Entity and POI records only**. An export without terrain contains data files for those layers and shows an empty map when you open it.

At very low zoom, a drag can span millions of missing regions. A rectangle that adds entries to the CSV can cover up to 262,144 regions. Each brush stroke can touch that many regions, with up to 262,144 steps between pointer samples. If a gesture exceeds these limits or goes outside the supported coordinate range, the editor cancels the entire edit. Zoom in or split it into smaller gestures.

**Ctrl+Shift+U** flips all 1,024 positions in each region of a non-inverted selection. This includes empty positions and regions outside the open world. A fully selected region drops out. The status bar counts only generated chunks in this world. Save a CSV to keep the complete set of positions.

Choose a mode before running a filter or combining a CSV with an existing selection. **Replace** starts over with the new results. **Add** includes them in your selection. **Subtract** removes them. **Intersect** keeps only positions in both sets. All four modes preserve inverted selections. You can cancel while the editor combines the results. Your selection and undo history stay unchanged if you cancel. Undo reverses a completed change in one step.

If nothing is selected, opening a CSV loads it exactly as saved. This applies to **Load CSV**, Ctrl+I and files dropped on the map. The editor remembers your mode for the next filter or combined import. Inverted selections and selections of empty chunks still count as existing selections when the counter reads zero.

During a long filter search, a lighter **Selection preview** shows the expected result near the center of the map first. Other regions keep their previous highlights. The selection count and undo history update together when the full search succeeds. Press **Esc** to discard the preview.

The preview covers the terrain or occupied chunks visible when you start the search. The map shows early results for native filters with a radius of 0 to 128 chunks. Each group of regions waits for all nearby matches that could reach it, including those off screen. If widely separated areas reach the preview memory limit, the remaining highlights appear when the search finishes. Scripts, the region coverage overview and direct exports or edits wait for the complete result.

To compare maps, save a selection from the same dimension in a second world. Open a copy of your first world, select an area, choose **Intersect** and load the second world’s CSV. The editor compares chunk coordinates. It does not check the seed or dimension. Review the overlap and use **Save CSV** or **Export chunks**. The separate **Export matches** and **Save copy without matches** actions use the filter results directly.

While a CSV loads, the status bar shows the percentage read. Press **Esc** to cancel and keep your current selection and undo history. **Options** lets you restrict the search to selected chunks or expand matches by a radius. **Grow current selection** expands the existing generated chunks without running the filter.

To keep structures together, select a chunk and open **Options**. **Include linked structures** follows saved references to their matching starts. **Include structure pieces** also selects generated chunks that intersect the saved bounding boxes of individual pieces. This can find parts of a mineshaft beyond its recorded links. Overlapping structures can expand the selection further. Review the result before saving a copy. **Ctrl+Z** undoes the expansion in one step.

Before trimming, choose **Options → Deselect partial structures** to keep a structure that crosses the edge of your selection. For example, if your filter selects three of five chunks in a village, the editor deselects those three. If all five were selected, they stay selected. An overlap with another structure can protect the whole connected group. The scan uses saved references and piece bounds. It cannot identify player builds or reconstruct missing metadata. Review the selection before saving. The status bar shows the net change in selected chunks. **Undo** restores the previous selection in one step.

During a scan, the status bar shows the current operation and how many regions have been checked. **Linking structures** means all regions have been read and the editor is following the links between them. Press **Esc** to discard the pending result.

To select a precise area, choose **Rectangle** in the filter builder or enter `Rectangle contains -53;-51;46;48`. This selects generated chunks from X −53 to 46 and Z −51 to 48, including both edges. Use chunk coordinates for opposite corners. Add `AND Status = full` to keep completed chunks. The rectangle follows the map even when a chunk stores incorrect coordinates. Use `xPos` and `zPos` to check the stored values themselves.

On NTFS, the editor can save each chunk’s activity, last update, generation stage, data version, lighting flag and verified position when it renders a map or scans a region for any of these fields. After a full `InhabitedTime < 1200` search, try `Status = full AND DataVersion < 3465` to find completed chunks saved before Java Edition 1.20.1. The editor can reuse the saved values even after you reopen the world. You can also use **Sum selection** with `LastUpdate` or `InhabitedTime` on a smaller selection. Changing a region file invalidates its saved values.

For example, `xPos = -1 AND InhabitedTime < 1200` can skip chunks outside the requested column when the saved coordinates agree with their map positions. The editor still reads external records and chunks with missing or misplaced coordinates. After a full scan, adjusting the threshold can reuse the activity values in memory. [How these checks work and how to clear them](cli.md#filters-and-selection-files).

To compare generation stages, run `Status = full` across the dimension. Try `Status = noise_biomes` or `Status != full` next. These can reuse the same index. For the exact spelling stored in NBT, use `Status = "'full'"` or `Status = "'minecraft:full'"`. Both spellings of built-in stages share the same index. Queries for custom names read chunks directly.

Try `Status = full AND InhabitedTime < 1200` across the whole dimension. The desktop reads both fields in one scan. Change 1200 to 2400, add a lower bound or switch to `Status = empty`. These searches can reuse the saved values. You can combine previously scanned fields with **AND**, **OR** and **NOT**.

To narrow a previous search, add a map area to your filter. After running `InhabitedTime < 1200` across the dimension, try `Rectangle contains -64;-64;63;63 AND InhabitedTime < 1200`. The desktop can reuse the same activity values for different rectangles, circles, selection files and player locations or spawns. It reads the current selection file or player data for each search.

Recent fields share a 32 MiB budget. The desktop drops the least recently used fields first. For example, if a region contains chunks from two Minecraft versions, the editor can store both versions and one bit per chunk to tell them apart. When most values are zero, it can store just the nonzero values and their chunk positions. Missing chunks, missing coordinates and missing DataVersion tags stay distinct from zero.

Eligible fields are Status (standard generation names with `=` or `!=`), InhabitedTime, LastUpdate, Timestamp, DataVersion, LightPopulated, Compression (equality and inequality), Border, xPos, yPos, zPos, #Entities, #TileEntities and #ProtoEntities. A compression equality filter requires the same codec in every present layer at the chunk. [Entity filters](cli.md#entity-filters-after-preview-22) use the version stored in each terrain chunk to choose the live entity list. Recheck selections saved in Preview 22 before editing.

If part of a filter can skip terrain or entity data, the editor only reuses the index when it has every field. A search inside the current selection can reuse the same index. A restricted search never widens the scan to build one. Larger indexes are discarded. Opening a world, reloading it or clearing cached tiles also discards this index. Before returning results the editor checks file metadata against the opened world. Direct filter exports and trims always run a fresh query.

In **Edit rules**, choose **Status** and use **Choose status** to pick one of 25 generation stages. New status rules start with `=`. Turn on **Exact name** to match only the displayed spelling. The **minecraft:** button adds or removes that prefix without changing the stage. For a custom stage, enter a name such as `mod:phase` or a single-quoted literal such as `'legacy'`. To exclude two stages, join two `!=` rules with **AND**. **Esc** closes the stage list without changing the rule.

If a filter fails, check the status bar. A misspelled field can show a suggested name. A missing or invalid comparison lists the operators that field accepts. If you enter `xPos >=` without a value, the editor shows `xPos >= 0` as an example. If two conditions run together, join them with `AND` or `OR`. Open **Details** for the original error. Suggestions leave the query unchanged.

In **Edit rules** and **Edit fields**, type a translated name or a filter or command identifier in **Find field**. For example, `last up` finds `LastUpdate`, and `#Entities` finds the entity count. Click a result or use **↑**, **↓**, **Page Up** or **Page Down**, then **Enter**. When replacing a condition, the current field starts highlighted. **Esc** clears the search. With an empty search, **Esc** goes back. Choosing a field only changes the draft.

In **Edit rules**, choose a name for **Palette**, **Entities**, **Structures** or **StructureStarts**. Search by identifier, such as `grass block` or `minecraft:zombie_villager`, or use the translated structure name. `village` and `village_plains` are separate filter keys even though they share a map icon. For legacy blocks, search for `#35` to see wool colors or `#35:14` to insert `red_wool`. The filter matches the chosen name. To enter a custom name, type it directly in **Value**.

For **Biome**, open **Choose biome** in either editor. Try `cherry grove`, `minecraft:plains` or an ID like `3`. Current names appear before older ones. An arrow points from an older name to its modern equivalent. Selecting a different name inserts it into the draft. Type a numeric ID directly in **Value** to use [version-specific names](cli.md#filters-and-selection-files), or type a custom identifier such as `mod:valley`.

When replacing a name, the check mark shows the current entry. If the list has no matching name, the picker highlights **Current value**. Press **Enter** to keep the exact text, including any quotes or namespace. Press **Esc** once to clear a search and return to the current value.

In a filter, **Add** or **Add biome** appends a name to the list. **Replace last** changes only the final entry. For example, starting with `plains,forest` and replacing the last biome with `cherry_grove` leaves `plains,cherry_grove`. Use **Ctrl+Z** to undo the change.

**Edit rules** opens a visual version of the text filter. Choose a field, comparison and value. Select a condition or group, then use **+ AND**, **+ OR** or **NOT** to build a nested expression. Selecting AND or OR lets you switch the group operator. **Use filter** updates the query text. **Run filter** also starts a scan. **Cancel** leaves the previous text intact. To start over, clear the text before opening the editor. Text-only scripts starting with `Script:` stay in the text editor. Player paths, CSV selections and custom scripts are resolved when you run the filter.

To edit the draft as text, click the preview below the rule list or press **Ctrl+F**. Press **Shift+Enter** for a new line. **Enter** or **Update rules** returns to the list with your changes. If the syntax is incomplete, correct it in place or press **Esc** to go back to the previous rules. In the list, **Ctrl+Z** undoes a query change in one step. The map selection stays the same until you run a filter.

With the rule list open, use **Ctrl+↑** or **Ctrl+↓** to select a row. **Ctrl+Home** and **Ctrl+End** jump to the first and last rows. **Enter** on a condition selects its value for editing. Press **Enter** again to finish typing. The list scrolls to keep the active row visible after you edit a group.

Use the arrows beside **Cancel** or press **Ctrl+Z** and **Ctrl+Y** to undo and redo changes in this draft. **Ctrl+Shift+Z** also redoes a change. While typing, these shortcuts edit the text in the field. Once you finish typing, one undo reverses that value change. The map selection keeps its own history. The draft history closes when you apply, run or cancel the filter.

Drag a row with a dotted handle to move a condition or an entire group. A line above or below the destination inserts the row there with its existing **AND** or **OR**. Drop in the center of a highlighted group to join it using that group’s operator. Dropping inside **NOT** puts the new condition under the negation. Drag **NOT** itself to move the negated expression as a unit. Hold the pointer at the top or bottom of a long list to scroll. Press **Esc** during a drag to cancel just the move.

Choose **Selection** in the rule editor to use a saved CSV as a condition. Click **Browse…** or drop the CSV onto the rule panel. Use `=` to match chunks in the file or `!=` to exclude them. The current map selection stays intact until you run the filter.

For **PlayerLocation** or **PlayerSpawn**, use **@world** to search the current save and dimension. Join the rules with **OR** to find both player positions and personal respawn points. To search a different folder, click **Browse…** or drop the folder containing the players’ `.dat` files onto the rule panel. Choose the folder with UUID-named `.dat` files, usually `playerdata` or `players/data`. The editor checks the folder again when the filter runs. It keeps an explicit dimension or fills in the current one. Click the value to edit the full path and dimension, for example `D:\Backup\playerdata;-1`. See [player folder options](cli.md) for older saves.

If you drop several items, the editor uses the first matching file or folder. It checks the path in the background. **Use filter** updates the query, **Run filter** reads the data and **Cancel** discards the draft.

**Options → Export matches** writes the matching chunks to a new folder. **Save copy without matches** creates a new world with those chunks removed. Both commands respect the radius and **Search inside selection**. The dialog shows how many chunks match. Replace, Add and Subtract only affect selection changes. Direct outputs leave the map selection and its undo history alone. Press Esc during the scan to discard the result or cancel the folder dialog before writing.

## Navigate and style the map

**View → Map** accepts block coordinates such as `120, -40`, chunk addresses such as `c 9 -8` and region addresses such as `r -1 0`. In builds after v0.1.0, **Go** and **Enter** center the map at the current scale. Use **Shift+Enter** in the coordinate field to zoom in to the destination. It keeps any zoom above 100%.

In builds after v0.1.0, open **View → Overlay** and click the current metric beside **Next**. Search by its translated name or a command ID such as `#Blocks` or `AverageHeight`. Click a result or use the arrow keys and **Enter**. **Esc** clears the search, then goes back. Browsing leaves the map and your settings unchanged. Choosing a different metric loads its defaults. **Next** still cycles through the metrics.

For **Block count**, use **Choose block** to replace the current name. **Add** appends a name and **Replace last** changes the last one in a list. Searching for `#35:14` inserts `red_wool`. You can also type comma-separated block names directly. With the text box focused, **Ctrl+Z** undoes the choice and **Esc** restores the previous list. Press **Enter** or click **Apply overlay** to refresh the map.

The default activity range is 0 to 12,000 inhabited ticks. Set custom minimum and maximum values under **View → Overlay**. **Smooth overlay** switches to a blue-to-red heatmap at half opacity. Built-in metrics blend across region borders on the map and in saved PNGs. If an adjacent file is unreadable, the preview stops blending at that edge. An export that needs the unreadable samples reports the error. Script overlays smooth each region separately. **Save view defaults** remembers the choice.

In builds after v0.1.0, move the pointer over the map to read **Block**, **Chunk** and **Region** in the status bar. Each pair is X, Z. Block −1, −1 belongs to chunk −1, −1 and region −1, −1. At low zoom, a marker can point to a different chunk from the one directly under the cursor. In that case the status bar shows the marker’s chunk and region and omits the block coordinates.

The sidebar shows the active color scale below **Terrain**. Hover over a generated chunk to see its value in the status bar and its position on the scale. Values outside the range stay at the nearest end. Click the scale to open **View → Overlay**. The scale stays outside saved screenshots and exported images.

In builds after v0.1.0, the label above the scale shows the active block names or NBT path. Press **O** to cycle through the enabled presets for the current metric. The label helps distinguish presets with the same range. Click it to open the settings. Typing a new value or trying to apply an invalid one leaves the label unchanged.

Choose **Hues** to set each end of the color scale from 0 to 1. In builds after v0.1.0 you can drag the upper handle for the minimum and the lower handle for the maximum, or type precise values. **Flip gradient** swaps the colors. The scale previews the change as you drag. Press **Esc** during a drag to cancel it. Choose **Apply overlay** to redraw the map.

**Add preset** saves a range or block list. Pick a saved range to apply it. In builds after v0.1.0, edit the values and choose **Update preset** under the selected range to keep its position and rotation setting. Use the square on the left to include or exclude it from keyboard rotation and × to remove it. The current range stays on screen when you remove a preset. **Save view defaults** stores the list for the next session. The list holds up to 64 presets within the 64 KiB settings limit. Scripts stay out of saved settings.

**View → Style → Low detail zoom level** chooses when to show occupied chunks directly from the region headers. The default is 16 blocks per pixel, or one pixel per chunk. At 1, occupied chunks are shown even at close range. Choose × to keep rendering terrain. An active overlay uses terrain so you can inspect its values.

**Low detail color** accepts an opaque RGB color such as `#367287`. Add two hex digits to change opacity, from `00` (transparent) to `FF` (opaque). Try `#36728780` for about 50% opacity. The swatch previews the color against dark and light backgrounds. At zero opacity the occupied chunks blend into the background, but you can still select them. **Save view defaults** remembers the color and opacity.

Click the swatch beside any low-detail, chunk, region or paste color to open the **color picker**. The left sample shows the original color and the right one previews your changes. Drag the red, green, blue and alpha sliders or enter a number from 0 to 255. Alpha controls opacity. Scroll over a slider or its number to adjust that channel one step at a time. Use **Tab** or **Shift+Tab** to move between channels and **↑** or **↓** to adjust a value by one. Hold **Shift** to step by ten. **OK** or **Enter** applies the color. **Cancel** or **Esc** discards the entire draft.

**View → Style → Map tile memory** limits the raw image pixels retained for navigation. Choose 32, 64, 128 or 256 MiB. The default is 64 MiB. Lower settings keep fewer nearby tiles and may use coarser images when many regions are visible. A higher limit can make it quicker to pan back. It allocates space as the map fills. Use **Save view defaults** to keep your choice. The limit excludes graphics driver memory, worker buffers, overlays and the SQLite file. It has no effect on exported images.

When drawing terrain for the first time, the map can calculate overlay values from the chunks it already has open. It keeps up to 1 MiB of recently read values for zooming and changing colors. It can reuse activity, last update, timestamp, data version, block entity count, average height, block counts and paths that start with `region/`. For example, changing the color range for `region/InhabitedTime` can reuse the same values. Switching to `region/LastUpdate` reads the new field.

The map checks the terrain and its external chunks before reusing a region, including across smoothed borders. Reloading a dimension or clearing the terrain cache discards those values. Very long queries, incomplete regions, scripts, entity and POI files, totals and exported maps use fresh reads.

**View → Style → Smooth rendering** blends neighboring terrain pixels on the map. Turn it off for crisp block edges when zoomed in. The setting takes effect immediately and leaves exported PNGs unchanged. New profiles start with sharp edges. Existing saved styles retain smoothing. **Smooth overlay** controls the heatmap separately.

**View → Style → Show nonexistent regions** shades missing region files gray. Empty chunks inside an existing file keep the chosen background pattern. This distinction applies to the tile map and its screenshots. The distant coverage view and exported PNGs are unchanged. The setting starts on for new profiles. Profiles with a previously saved background keep their existing appearance.

At distant zoom levels, partial selections and paste previews use transparent masks. Below 0.75 pixels per chunk, each sample represents a 2 × 2 area. Below 0.375 it represents a 4 × 4 area. The desktop reuses identical masks within a 16 MiB pixel budget. At the limit, additional regions use average coverage.

**Named banners** is available in builds from `main` after v0.1.0. Turn it on under **View → Map** and zoom in to a detailed terrain view. A gold point marks each chunk containing a named, placed banner. Labels appear where space permits. A number such as **+2** means two more banners share the chunk. Move the pointer within the chunk to see the nearest banner’s name and block coordinates in the status bar.

The editor reads the banner block entities in visible regions. You don’t need to register them on an in-game map. Unnamed banners and items in containers are skipped. This layer is off by default. **Save view** and **Save view defaults** remember the switch. Markers are visual aids and do not protect any chunks from deletion.

Changing the overlay, height or shading reuses recent structure and banner scans, including regions with no markers. Press **Ctrl+K** to read them again after an external change.

If a chunk cannot supply markers, the map keeps the readable points and reports the first affected chunk in the status bar. A broken structure entry can still have a valid banner in the same chunk.

Under **View → Map → Structure starts**, turn on the markers and set their size from 16 to 64 pixels. Choose a border from 0 to 5 pixels. Badges shrink to fit the available space and switch to points as you zoom out. The preview shows the requested size. **Reset markers** restores 32 pixels with a one-pixel border.

Choose **Select structures** to switch any of the 26 groups on or off, even before one appears on the map. The number beside the button shows how many groups are enabled. For example, **Shipwreck** covers both ordinary and beached wrecks. Old worlds use a single village marker that stays visible while any village group is enabled.

The list with counts below the groups lets you hide individual variants and modded structures in view. **Show all types** restores both lists. These switches affect markers and hover labels only. They leave chunk filters and structure links unchanged.

Under **View → Style → Selection**, choose separate highlight colors for chunks, full regions and pasted chunks. Click a swatch or enter `#RRGGBB` for the default opacity. Add two digits to set opacity yourself, from `00` (transparent) to `FF` (opaque). A swatch keeps the current opacity. **Reset colors** restores all three defaults. At overview scale, markers use the chosen colors with opacity based on chunk density. Use **Save view defaults** to keep the colors.

**View → Map → Save screenshot** captures the current frame at display resolution. It can include partial previews during loading. The app reads only its own GPU scene and crops away the toolbar and sidebar. **Save PNG** exports the selected terrain at the resolution you choose. This PNG export includes the active data overlay, height and shading settings. It omits the grid and selection outlines and leaves gaps between selected chunks transparent. The background pattern and low-detail view only affect the desktop and screenshots.

The map samples terrain and activity at up to 16 blocks per pixel across as many as 8,192 visible regions. Above this limit or below eight pixels per region, the map switches to a coverage image capped at 4 MiB. Fit includes even widely separated outposts. On sparse maps, blue marks occupied regions and green marks selected regions. In region mode, Ctrl+click a location or hover over it and press Ctrl+0 to jump to 100% zoom. In builds after v0.1.0, Ctrl+click zooms when you release the button. Dragging instead pans the map, even if you release Ctrl first. Zoom in to 64 visible regions or fewer for full detail and structure markers.

**View → World** lets you build or clear the terrain cache for selected regions. With no selection, it applies to the active dimension. The SQLite cache holds up to 2,048 detail tiles and 8,192 small previews. Cached terrain and the sample live under `%LOCALAPPDATA%\MCA Selector`.

Press **Ctrl+K** to clear the visible area, **Ctrl+J** to clear regions with at least one selected chunk, or **Ctrl+Shift+K** to clear this dimension. The command uses the area you chose when you pressed the keys, even if you pan while a render finishes. It clears every zoom and style in that area, keeps other regions cached and redraws visible tiles.

For a trusted Groovy map, choose **View → Overlay → Script → Map with Groovy…**. Review the script and JAR first. **Start Groovy** authorizes repeated calls while you pan, zoom, change the gradient, sum or export. Changing the terrain view, height limit, shading, either grid or the coordinate style ends the session. See [settings visible to Groovy](scripting.md#settings-visible-to-groovy) for the full list. You can also choose **Stop Groovy** in the status bar.

For **Sum selection**, select chunks, enable **Activity**, then open **View → Overlay**. Choose an overlay and apply any changes. The sum uses raw values before the gradient is applied and shows the minimum, maximum and number of sampled coordinates. Entity and POI overlays can include records where terrain is missing. [Script sums](scripting.md) also count selected vacant positions in saved regions. **Copy total** copies the decimal integer. Press **Esc** to cancel a scan. Changing the selection discards the result. The CLI prints only the total. Omit both the query and CSV to cover the whole dimension. Negative values and totals beyond 64 bits are supported. Errors decoding selected data stop the scan.

The editor can calculate **InhabitedTime** and **LastUpdate** totals using values checked by a previous map render, filter or total. On NTFS this works across launches. You can narrow a selection and sum it again. The editor rereads changed regions and checks external chunks separately.

## Copy and import chunks

Choose **Tools → Import folder** to start at the original coordinates. Press **Ctrl+V** to center copied chunks on the map. The placement panel shows the source world and chunk count.

1. With **Move preview** active, left-drag to position the clipboard. Each arrow key moves it one chunk. Middle-drag or choose **Pan** to move the map. **Reset offset** restores the original position on all three axes.
2. Leave **Source sections** at `:` for all sections or enter an inclusive range. Each Y step moves 16 blocks. Turn on **Limit to selection** to restrict destinations. Enable **Overwrite** only to replace occupied chunks. Switches are on when the knob is on the right.
3. Review **Chunks to import**. It counts eligible positions after both restrictions. **Empty locations** counts positions without terrain. **Skipped (occupied)** becomes **To overwrite** when overwriting is enabled. An amber count warns that existing chunks will be replaced. Moving a command block leaves its command text unchanged. Check absolute coordinates before running the copy.
4. Choose **Save import** or press **Ctrl+V** again to save a new world. A zero count disables saving. **Cancel** or **Esc** leaves placement.

In builds after v0.1.0, choose **Edit offset** to enter exact distances from the original position. X and Z use chunks and Y uses sections (−255 to 255). Each unit moves 16 blocks. For example, X `-32`, Y `2`, Z `0` moves the preview 512 blocks west and 32 blocks up. Use **Tab** or **Shift+Tab** to switch fields. **Enter** applies all three values. **Esc** discards the draft and keeps the previous placement. For a horizontal move, the entire clipboard must fit inside the horizontal world limits, even with **Limit to selection** enabled.

**In builds after v0.1.0**, zoom to chunk detail to distinguish eligible positions in the paste color (gold by default) from dimmed, skipped positions. At region scale the preview shows the entire clipboard. The counts describe horizontal placement. Saving also checks section contents and stops if a protected paste would replace entity or POI data at a position without terrain.

With **Move preview** active, right-drag to subtract a rectangle from the map selection or hold **Shift** and right-drag to erase a path. With **Limit to selection** on, this also removes paste destinations, including positions without terrain. Release to commit one undo step, or press **Esc** during the drag to discard it. Removing the last destination keeps the limit on. Undo the change or explicitly switch off the limit to paste again.

**Moving sections vertically in v0.1.0?** Enter both ends of the source range and check that the moved sections fit. With **Overwrite**, an open range can erase the original top section, including chest contents. To copy just that section down one step, use `15` in a standard 1.16.5 world or `19` in a standard 1.18+ Overworld. [Check earlier imports](cli.md#check-older-edits).

If the panel shows **Outside world limits**, move the preview inward or choose **Reset offset**. A horizontal move must keep every selected chunk between −1,875,000 and +1,874,999 on both axes. **Go to** accepts block coordinates from −30,000,000 through +29,999,999. A server can set a smaller playable area.

On Windows, Ctrl+C copies a selection as CSV with a local reference for pasting between native windows. Large selections use a short summary in place of the CSV. The editor stores the latest source path, dimension, region masks and a summary of file metadata in `%LOCALAPPDATA%\MCA Selector\clipboard.sqlite`. Source paths are never read from clipboard text. Keep the source world available and closed.

When you paste between native windows, the editor checks for changes to the selected terrain, entity and POI region files and any external chunk files. An edit anywhere in a shared region file can trigger the warning. Reload the source world and copy again. This check uses file sizes and timestamps. Older clipboard entries lack this information.

The placement preview reads terrain headers only for regions containing copied chunks. When you save, the editor checks the remaining headers and verifies that the source is unchanged. You can cancel while these checks run. A damaged region outside the selection can prevent saving even if the preview looked correct.

Outside placement mode, **Tools** also lets you swap two selected chunks, apply field changes and compact a world.

On Windows, **Tools → Copy for Java** places a single MCA Selector 2.9 selection on the clipboard. It includes the local paths of the source dimension's region, POI and entity folders. Only use it when you intend to share those paths. In the Java editor, paste as usual. For the other direction, copy in Java and use **Tools → Paste from Java**. Select the matching source world or dimension when prompted. Rust decodes region masks and ignores all incoming path data. It bounds the selection to generated terrain, then lets you position the import. The Java format is limited to 32 MiB and 200,000 regions. Use selection CSV for other releases and larger transfers.

**Ctrl+D** saves a copy without the selected chunks. **Tools → Remove chunks and links** also removes [nearby structure references](cli.md#delete-chunks) to those chunks. A village can still have houses outside your selection. Use **Include structure pieces** first if you want to include them.

**Update structure links** in the import panel also updates references in nearby chunks in the saved copy. For example, if you paste a village start near a selection edge, an existing chunk just outside the selection can receive a link to that village. Its blocks stay in place. The option starts off for each placement. Use **Include structure pieces** before copying to bring the buildings too.

In builds after v0.1.0, turn on **Select empty chunks** to move a chunk. Mark one existing chunk and one empty position. Check the direction in **Tools → Move chunk**, then press **Ctrl+M** and save a new world. The old position becomes empty in the copy. Minecraft can generate new terrain there when you visit it.

For a two-chunk swap, **Ctrl+M** changes only the selected chunks. A villager in one of those chunks remembers the new location of a job site in the other. A job site outside the pair keeps its old coordinates. The same rule applies to lodestone compasses, bees’ hive and flower locations, and fence leashes in the two chunks. [Check swaps from earlier previews](cli.md#check-older-edits).

**Tools → Swap with structure links** (or **Move with structure links** for an empty destination) also updates references in neighboring chunks in the new copy. Blocks in those neighbors stay in place. To move an entire build, use **Include structure pieces**, check the selection and copy the chunks together.

For modded structures that span more than eight chunks in either direction, turn on **Include distant links**. In **Tools → World copies**, this affects **Swap with structure links** and **Remove chunks and links**. For an import, turn on **Update structure links** first. Each new placement starts with both switches off.

The wider scan checks the whole dimension. It can take longer and change links far outside the selection. It follows existing references only. It cannot recreate missing links or chunks.

See [import behavior](cli.md#import-and-swap) for vertical slices, structures, entity IDs and dimension changes.

## Edit fields and NBT

In **Edit fields**, choosing a biome keeps the normal version checks. For example, searching for ID `3` shows both `windswept_hills` and `extreme_hills`. Choose the former for modern palettes. Some newer names have a minimum `DataVersion` in place of an ID.

When a biome or generation stage is rejected, the status bar explains whether to check your input or choose a value supported by the chunk’s version. Open **Details** to see the original error. For a mixed-version world, filter by `DataVersion` and edit compatible chunks together. A rejected edit leaves no output copy.

Use `Status=noise_biomes` to find chunks waiting for a Minecraft 26.4 biome upgrade. Until Minecraft finishes the conversion, the map and biome editor use the saved coarse grid. Biome boundaries may shift when the game fills in the finer grid.

**Tools → Edit fields** opens the current command as a list. Choose **Add field**, select a field and enter a value. New fields start blank. Choosing a field again reopens its row. **Remove field** drops that row. Use the text editor for standalone scripts or more than 128 fields.

For **ReplaceBlocks**, click **Choose blocks**. Pick the block to find, then its replacement. Searching for `#35:14` finds `red_wool`. Picking a source that already has an exact rule changes only its replacement. If that rule includes block states or block entity data, the editor highlights the full replacement in **Value** for manual editing. Other rules stay intact.

For **DeleteStructureReference**, use **Choose structure** for the first name. Use **Add** to append another name or **Replace last** to change the final entry in a list. You can also type a custom name such as `'mod:Tower'` in **Value**.

While the value is still focused, **Ctrl+Z** undoes a picker change and **Esc** restores the value from before the choice. **Use fields** checks the draft and copies it to the command box without writing to the world.

Enter `minecraft:(red|blue)_wool=white_wool` in the **ReplaceBlocks** value to change both colors in named palettes. Check the [pattern rules](cli.md#block-name-patterns) before matching a whole family of blocks.

Choose **Edit command** or press **Ctrl+N** while viewing the rows to edit them together. For example, enter `LastUpdate=200,InhabitedTime=600`. **Shift+Enter** adds a line. **Enter** or **Update fields** checks the command and returns to the rows. If a value is rejected, correct it in place or press **Esc** to restore the previous rows. Choose **Use fields** to copy the draft to the main command box. Neither step starts a world edit.

If a field name is unknown, **Edit fields** selects it in the text box. For example, if you enter `LastUdpate=7`, the status bar suggests `LastUpdate`. Type the corrected name to keep the value and surrounding fields. If a command repeats a field that can only appear once, **Use fields** opens the duplicate row for review.

For `ReplaceBlocks` rules with known properties, **Use fields** and **Update fields** can select a misspelled property or an invalid value. In `oak_stairs={Name:oak_stairs, Properties:{facing:'up'}}` the editor selects `'up'`. Type `'west'` and check the draft again. The other rules stay in place. **Details** shows the original parser message.

The editor also points to unmatched quotes and brackets. For example, in `ReplaceBlocks="stone={Name:'dirt']"` it selects the stray `]`. Type `}` and press **Enter** to check the command again. For a missing closing mark, check the caret position before typing, especially when several values share a line.

Select one existing terrain chunk to see its coordinates and stored values for timestamps, compression, status, version, time counters and population or lighting flags. **Missing** means the tag is absent. **Use current** copies the value to your draft. For **Status**, this also enables **Exact name** to preserve the spelling on disk. Choose another stage with **Choose status**. Turn off **Exact name** to use each chunk’s usual spelling in a mixed-version selection. The editor checks that each affected chunk supports the chosen stage. **Exact name** bypasses that check for literal names such as `mod:phase`. An unsupported name may load as `empty` in Minecraft.

**Use fields** validates the list. If a value is missing or invalid, the editor opens its page and selects the value for correction. Check the example in the status bar or open **Details** for the parser message. The text command stays unchanged until the list passes validation. **Cancel** discards the draft.

Under **Save edited copy**, choose **Selection only** to edit the selected coordinates. Pressing Enter in the command box always uses this scope. Choose **Whole dimension** to apply the same changes across the open dimension, even with nothing selected. This includes applicable entity and POI records at positions without terrain. The save dialog shows the scope and dimension. Pick a new output folder. Both options keep your selection and copy other dimensions unchanged.

**Upgrading from Preview 20 or earlier?** Check [filters](cli.md#filters-and-selection-files) and [affected edits](cli.md#field-changes-and-compaction) against your backup. If you find unintended changes, start again from a fresh copy of the backup. A new version cannot restore lost data.

**Check chest and door conversions made in Preview 18.** Converting between regular and trapped chests emptied the edited chests. Changing door materials could break the doors. Preview 19 preserves inventories and door halves. If you used either conversion in an older build, repeat the edit from a backup. Select both chunks of a double chest that spans a chunk boundary.

**Replacing air can fill entire sections.** The rule `air=glass` also fills gaps in the stored terrain. In a fixed-height world that can include all 16 sections of a chunk. Start with one chunk on a copy and check the [height rules](cli.md#field-changes-and-compaction).

**Check village edits made in preview 17 or earlier.** Recoloring a bed or changing a workstation could release a villager’s [claim](cli.md#field-changes-and-compaction). If you still have the original, repeat the edit on a fresh copy with preview 18 or later.

**Check copies made with ReplaceBlocks in preview 16 or earlier.** Recoloring shulker boxes could empty them. Changing a sign’s wood or mount could erase text. Check banner patterns, bed halves and player heads after similar changes. Preview 17 protects these [conversions](cli.md#field-changes-and-compaction). Restore missing data from a backup.

For worlds saved before 1.13, check the [numeric block rules](cli.md#field-changes-and-compaction) first. Use [block properties](cli.md#numeric-block-properties) to set individual values such as rail shape or repeater delay. **Details** names both conflicting rules when a block matches two replacements. For example, remove `planks` if you only meant to change `oak_planks`.

Preview 14 and earlier could apply a `smooth_stone` rule to ordinary stone or treat a mob skull as a player head. Review older edited copies against your backup.

**ForceBlend** changes the version number of chunks with DataVersion 4317–4323 to 4189. This [compatibility workaround](cli.md#field-changes-and-compaction) does not convert their data. If you also need to edit `DataVersion`, do it in a separate operation from `ForceBlend`, `Status` or `FixStatus`.

An inline `Custom` script runs between two groups of field changes. Within each group, the last `ForceBlend` setting wins. A `ForceBlend=0` after the script cannot undo a version change that the script already saw. The editor warns if either group enables blending. `CustomEntities` and `CustomPOI` stay in their current group.

**Edit chunk NBT** opens the **Terrain**, **POI** and **Entities** tabs for one chunk. You can select a single position even when its terrain is missing. The map’s selection count includes only generated terrain.

- To add a missing record, choose **Create empty compound**. Add the fields required by your game version before saving. The editor does not generate terrain or infer a schema.
- To remove one record, return to its root, choose **Remove root** and check the layer and coordinates before confirming. **Esc** cancels. Other layers retain their data. Removing terrain can leave POI and entity records at that position.
- **Ctrl+Z** and **Ctrl+Y** also work on missing layers. **Save copy** writes a new world. If the original record changed or another program filled the slot, reopen the source before editing again.

Double-click a tag name to rename it and press Enter to stage the change. Double-click the value column to open a container or edit a scalar. Press Enter or choose **Set value** to stage the edit.

In builds after v0.1.0, the tag table fits as many full rows as the window allows. Scroll with the wheel or touchpad, drag the scrollbar, or press **Page Up** or **Page Down** to move one screen. Finish editing a text field before scrolling the table. In v0.1.0, use **Previous** and **Next** to move through ten rows at a time.

A single row that scrolls out of view stops being an edit target. For numeric arrays it still anchors a Shift-selection. Scrolling back brings the selected array value into the editor again. A selection of several array entries stays active across screens. Check the selected count before applying a batch edit.

The selected type stays active by default. Entering `2` for a Long keeps it a Long. A matching suffix such as `2L` also works. For a String, type the exact text you want, including any spaces or quotation marks. Adding a sibling or appending a list item while a scalar is selected uses that same type.

Choose **New tag** (**Ctrl+N**) to pick any of the 12 NBT types. A selected compound or list receives a child. For a scalar, the editor adds a sibling, immediately after the selected item in a list. A typed list or open array fixes the type for you. Enter a name for compound fields and a length for zero-filled arrays. Use the arrow keys to choose a type, **Tab** to move between fields, **Ctrl+Enter** to add and **Esc** to cancel. One undo removes the whole addition.

Choose **SNBT** to write a different type, such as `1b`, `"minecraft:full"` or `{}`. The inline insertion controls use SNBT when no scalar is selected. Lists require a single element type. Switching modes reformats an unchanged value and leaves a draft as typed. Selecting a new row returns to its stored type.

Drag a row onto another row’s **Index** or **Type** to reorder a list or array. To move a tag inside a sibling compound or list, drop it on the sibling’s **Value**. Drop it on **Parent** to move it up one level. The editor selects the moved tag. **Ctrl+Z** undoes the move in one step.

In builds after v0.1.0, drag to the top or bottom quarter of a list or array row, or into the gap between rows. A line shows where the tag will go. Hold near the top or bottom of the table to scroll through a long list. Drop in the center of a container’s **Value** to move inside it. Press **Esc** during a drag to cancel the move and keep the editor open.

Lists accept a single tag type and discard names. Even an empty list can have a declared type. A list entry moved into a compound gets the first available name starting with `Unknown`, then `Unknown1`, and so on. If you drag a named tag into a compound where its name is taken, both tags are kept. For example, if `Items` and `Items1` exist, the moved tag becomes `Items2`. Press **Enter** to keep the suggested name or type a different one. Array values stay in their array. Editing, undoing or redoing during a drag cancels the drop.

If a name or SNBT value is rejected, correct it in the same field. The failed edit leaves the chunk and its undo history unchanged. The status bar explains what to check in the selected language. Choose **Details** for the original diagnostic, including the parser message when available.

Outside a text field, use **↑** and **↓** to select rows across pages. **Home** and **End** jump to the first and last entries. Press **Enter** to open a container or edit a scalar. **→** opens a container and **←** or **Backspace** returns to its parent with the container selected. Press **F2** to rename a named tag.

Use **Ctrl+F** in a compound to find a name in that compound. Press **Enter** to select an exact match or the first name containing the text, ignoring case. **F3** cycles through matches in row order. In lists and arrays, **Ctrl+F** jumps to the index field. Enter a zero-based position and press **Enter**.

Select a row and use **Ctrl+C** to copy the whole tag or **Ctrl+X** to cut it. **Delete** removes a row. Use **Ctrl+V** or **Insert** to paste into a selected compound or list. With a scalar selected, paste adds a sibling, immediately after the row for lists and arrays. With no selection, paste adds to the open container. Open an array first to paste one matching value. Use **Raw** to work with whole words in packed arrays.

In builds after v0.1.0, click a layer tab or press **Ctrl+Tab** with the table focused to switch between **Terrain**, **POI** and **Entities**. **Ctrl+Shift+Tab** cycles backward. Each tab remembers the open container, scroll position, search, packed layout and a single visible selection. Switching tabs clears bulk and off-screen selections and discards unapplied name and value edits. Undo and redo take you to the layer that changed.

Click the current layer tab to return to its root with no row selected. Use **Copy root** (**Ctrl+C**) or **Cut root** (**Ctrl+X**) to take the whole record. Confirm the cut or press **Esc** to keep both the record and your previous clipboard.

On a tab with no record, **Paste root** (**Ctrl+V** or **Insert**) creates one from a copied root or compound. A whole record keeps its original root name. A nested compound becomes an unnamed root. Check that the tags make sense for the destination layer. The editor does no terrain, entity or POI conversion. On a tab that already has a record, pasting at the top level adds a child. **Ctrl+Z** undoes each cut or paste in one step.

The tag clipboard stays inside the open editor and works across terrain, POI and entity tabs. It clears when you leave the editor. In a text field, shortcuts use the system clipboard as usual. Duplicate names get the first available number, such as `Items1`. An unnamed list or array item pasted into a compound gets the name `Unknown`. Lists with a declared type reject other types even when empty.

Some nonstandard NBT records contain two fields with the same name in one compound. The editor shows only one of them. In v0.1.0, renaming or removing another field can discard a repeated entry. Keep a backup and check edited copies before using them.

Builds after v0.1.0 preserve unrelated bytes when you rename, remove or add a named field, or change a scalar without changing its type. You can also insert, paste, delete and reorder items within an unambiguous list or numeric array. Deleting the last item keeps the list’s declared type. The editor blocks ambiguous edits and operations that would lose hidden entries. You can still copy an unambiguous field or the entire record.

You can change several numeric array entries at once.

1. Open a byte, int or long array. Click a row, then **Shift-click** another to select a range. **Ctrl-click** adds or removes individual rows. **Shift+↑** and **Shift+↓** extend a range across pages. With the table focused, **Ctrl+A** selects the entire array, including any spare packed fields.
2. Check the selected count. In a raw array, enter a signed decimal number such as `-7` or `12`. The array determines the type. Byte and long arrays also accept `-7b` and `12L` respectively. In a packed layout use an unsigned decimal number.
3. Choose **Set selected values** or press **Enter** in the value box. **Ctrl+Z** undoes the whole batch. Click a single row to return to actions such as move, copy or delete.

If you page away from a single row, you can still **Shift-click** or **Ctrl-click** to include it in a selection. The hidden row cannot be edited or deleted on its own. Page back to edit it. A selection of multiple rows stays active across pages.

**Ctrl+Z** undoes a staged change. **Ctrl+Y** or **Ctrl+Shift+Z** redoes it. A successful new edit clears the redo history. Both directions share a limit of 12 revisions and 16 MiB of serialized edits. In builds after v0.1.0, the editor can free decoded copies of large records and read them back from memory when you undo several edits.

**Ctrl+S** saves a separate world. The editor checks binary round trips and detects changed source records. It cannot validate arbitrary Minecraft or mod schemas.

Long arrays open as signed **Raw** words. Choose a bit width from 1 to 64, then **Padded** for independent words or **Overlap** for a continuous bit stream. In Preview 19, pressing **Enter** in the width box keeps the active layout and defaults to **Padded** from **Raw**. On Preview 18 and earlier, click **Overlap** again after changing the width. Index zero starts at the low bit of the first word. The table shows all complete fields, including any unused slots in the last word. For example, a 37-word padded heightmap at 9 bits has 256 logical columns and three spare slots. **Go to index** jumps directly to a zero-based array position. Enter a decimal value and use **Set field** to change those bits. Page Up and Page Down move between pages.

When you select one packed field, the editor highlights the bits it can change in each **Raw** word. Bit 0 is on the right. For example, field 12 in a 5-bit **Overlap** layout uses bits 60–63 in word 0 and bit 0 in word 1. Selecting several fields shows the total number of selected bits. Padding and unselected fields stay untouched. Apply a new width before editing values.

## Save and export

Choose **Save PNG** to see the image dimensions at each resolution. The editor selects the highest detail that fits the [image limits](cli.md#tile-cache-and-image-export). Choose **1** for one pixel per block or **16** for one pixel per chunk. The arrow keys change resolution. Press **Enter** or click **Save PNG** to choose a filename, or press **Esc** to return to the map. The image includes the active terrain settings and overlay. Zooming the map does not change the export resolution.

**Export chunks** produces region files for importing. **Save copy without selection** produces a new world directory with selected records omitted in the active dimension. Select a new, unused output name outside the input directory.

When saving a world or exporting chunks, the status bar shows the layer and number of prepared region files. Choose **Cancel** or press **Esc** to stop before the final rename. Allow the editor to finish removing temporary files. A cancelled save keeps the original selection or NBT draft and never publishes the copy. Once the final rename begins, cancellation is disabled.

**Save PNG**, **Save CSV** and **Build cache** also accept Esc. PNG progress counts image rows. CSV saves and cache jobs count regions. Cancelling leaves no partial exported image or CSV. Completed terrain tiles remain available in the cache. Attempting to close the window during an output operation keeps the editor open for cleanup. Closing with unsaved NBT changes offers to keep the draft or discard it.

[Command line](cli.md) · [Scripts](scripting.md) · [Known limitations](testing.md#known-limitations)
