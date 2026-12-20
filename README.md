# MCA Selector

A native Windows editor for Java Edition Anvil worlds, written in Rust. This is an independent, in-development rewrite of [Querz/MCA Selector](https://github.com/Querz/mcaselector). The desktop app uses GPUI with Direct3D, wgpu compute for activity shading, Rayon for background work and SQLite for terrain tiles.

**Use closed, disposable copies.** The current editor always creates a new output. Keep an independent backup. A world being saved by Minecraft or a server can change between reads. Game compatibility has not been validated across all supported versions.

When the world opens, the editor records the size and modification time of `level.dat` and the active dimension’s terrain, entity and POI region files, including external chunk files. World edits and exports recheck this information before staging and before publishing. Imports check both worlds. A changed terrain chunk mask also stops the operation when the region is read. If a change is reported, close other editors, reload with **F5** and review the selection. These checks can miss writes that preserve metadata and the same occupied slots. They cannot prevent concurrent writes.

When copying large files such as other dimensions or mod data, the status bar shows MiB for each file of at least 16 MiB. Esc can interrupt a copy while the file is still being transferred.

## Windows preview

Open **MCA Selector.exe**, then choose **Open world** or **Try sample world**. The sample is generated locally. Choose a folder containing a Java save, a dimension directory or a standalone region directory. Use **Switch dimension** when multiple dimensions are present.

**Open recent** (Ctrl+Shift+O or the arrow beside **Open world**) remembers the last ten opened world paths and dimensions in `%LOCALAPPDATA%\MCA Selector\recent.sqlite`. Choose **Clear** in that panel to forget the list. Entries stay local and are accessed only when you open one. The app never automatically reopens the last world.

Choose **Language** in the toolbar to switch between 19 locales. Narrow windows show the current two-letter code in its place. This preference is saved separately from the map view. Use `"MCA Selector.exe" --locale de_DE` to override it for one launch. Translations cover the main map, selection, transfers, structure markers and NBT editor controls. Some advanced settings, dialogs and diagnostics still use English. Query syntax and NBT identifiers do not change with the interface language.

Use **View → Save view defaults** to remember the two grids, coordinates, structure visibility, terrain height and mode, shading and overlay across restarts. The local settings database is separate from the terrain cache. It excludes world paths, selections and editing commands.

| Control | Effect |
|---|---|
| Left drag, right drag | Add or subtract chunks. At low zoom, select whole regions. |
| B or Shift + left or right drag | B toggles the brush. Paint or erase a continuous freehand stroke. Esc cancels the stroke. |
| Scroll wheel, middle drag | Zoom around the pointer, pan |
| WASD or arrow keys, Shift | Pan, hold Shift for larger steps |
| Ctrl+P | Save a PNG of the current map view, including visible selections, coordinates, markers and grids. |
| Ctrl+G, Ctrl+0 | Jump to coordinates, reset zoom to 100% |
| E | Open or close view settings |
| F5 | Reindex the open dimension and refresh the map. Retains the camera, selection masks and undo history. Counts adjust to the new terrain. |
| K | Cycle block coordinates through Dynamic, Edge, Grid and Off. Dynamic puts labels on the edges when zoomed out. |
| M | Show structure starts. The View panel lists visible types and counts. Toggle individual types or restore all of them. |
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
| Ctrl+F, Ctrl+N, Ctrl+H | Focus the query, field changes or overlay controls |
| Ctrl+D, Ctrl+M | Save a new world with the selection removed or two chunks swapped |
| Ctrl+K, Ctrl+Shift+K, Ctrl+J | Clear cached tiles for visible regions, this dimension or selected regions |
| Page Up, Page Down | Raise or lower the Y limit |
| Top, Layer, Caves | Show the surface, one horizontal slice, or the first floor below a roof and gap |
| Click filter, type or paste, Enter | Replace the filter and run it. Esc during a scan cancels it and discards partial results. |
| Filter options | Expand matches by 0 to 128 chunks, or search inside the current selection. With both options enabled, expansion stays inside the selection. |
| Grow current selection | Expand the selected area by the chosen radius. Works with inverted selections. |

Choose **Replace**, **Add** or **Subtract** before running a filter or loading a CSV. The operation preserves inverted selections and applies in a single undo step. **Options** lets you restrict the search to selected chunks or expand matches by a radius. **Grow current selection** expands the existing generated chunks without running the filter.

To adjust a numeric threshold, run a single condition on the whole dimension, then change its value or comparison. The desktop remembers the most recent eligible field in memory, with a 32 MiB limit on column storage. Eligible fields are InhabitedTime, LastUpdate, DataVersion, LightPopulated, Compression, Border, xPos, yPos and zPos. A search inside the current selection can reuse that index. A restricted search never widens the scan to build one. Larger indexes are discarded. Opening a world, reloading it or clearing cached tiles also discards this index. Before returning results the editor checks file metadata against the opened world. Direct filter exports and trims always run a fresh query.

**Edit rules** opens a visual version of the text filter. Choose a field, comparison and value. Select a condition or group, then use **+ AND**, **+ OR** or **NOT** to build a nested expression. Selecting AND or OR lets you switch the group operator. **Use filter** updates the query text. **Run filter** also starts a scan. **Cancel** leaves the previous text intact. To start over, clear the text before opening the editor. Text-only scripts starting with `Script:` stay in the text editor. Player paths, CSV selections and custom scripts are resolved when you run the filter.

**Options → Export matches** writes the matching chunks to a new folder. **Save copy without matches** creates a new world with those chunks removed. Both commands respect the radius and **Search inside selection**. The dialog shows how many chunks match. Replace, Add and Subtract only affect selection changes. Direct outputs leave the map selection and its undo history alone. Press Esc during the scan to discard the result or cancel the folder dialog before writing.

**View → Java shortcuts** assigns Ctrl+Z to coordinates, Ctrl+Y to structure markers and Ctrl+E to CSV export. Use the sidebar for selection undo and redo in this mode. Text fields and NBT editing keep their own shortcuts. Save view defaults to retain the choice.

**View** accepts block coordinates such as `120, -40`, chunk addresses such as `c 9 -8` and region addresses such as `r -1 0`. The default activity range is 0 to 12,000 inhabited ticks. Switch metrics with **Next** and choose custom minimum and maximum values. **Smooth overlay** switches to a continuous blue-to-red heatmap at half opacity. **Save view defaults** remembers the choice. Hover over terrain for the underlying value.

**Overlay presets** let you compare different ranges or block lists. Under **View**, choose **Next** to browse every metric. Choose **Hues** to set custom gradient endpoints from 0 to 1. Use **Apply overlay** to preview changes or **Add preset** to keep the range in your list. Pick a saved range to apply it. Use the square on its left to include or exclude it from keyboard rotation and × to remove it. The current range stays on screen when you remove a preset. **Save view defaults** stores the list for the next session. The list holds up to 64 presets within the 64 KiB settings limit. Scripts stay out of saved settings.

**View → Low detail zoom level** chooses when to show occupied chunks directly from the region headers. The default is 16 blocks per pixel, or one pixel per chunk. At 1, occupied chunks are shown even at close range. Choose × to keep rendering terrain. An active overlay uses terrain so you can inspect its values. Enter a six-digit RGB color such as `#367287` and choose a solid or checkered background. **Save view defaults** remembers your display choices.

At distant zoom levels, partial selections and paste previews use transparent masks. Below 0.75 pixels per chunk, each sample represents a 2 × 2 area. Below 0.375 it represents a 4 × 4 area. The desktop reuses identical masks within a 16 MiB pixel budget. At the limit, additional regions use average coverage.

**View → Save screenshot** captures the current frame at display resolution. It can include partial previews during loading. The app reads only its own GPU scene and crops away the toolbar and sidebar. **Save PNG** exports the selected terrain at full block resolution instead. This PNG export includes the active data overlay, height and shading settings. It omits the grid and selection outlines and leaves gaps between selected chunks transparent. The background pattern and low-detail view only affect the desktop and screenshots.

The map samples terrain and activity at up to 16 blocks per pixel across as many as 8,192 visible regions. Above this limit or below eight pixels per region, the map switches to a coverage image capped at 4 MiB. Fit includes even widely separated outposts. On sparse maps, blue marks occupied regions and green marks selected regions. In region mode, Ctrl+click a location or hover over it and press Ctrl+0 to jump to 100% zoom. Zoom in to 64 visible regions or fewer for full detail and structure markers.

**View** also lets you build or clear the terrain cache for selected regions, or for the active dimension if there is no selection. Clearing evicts all stored terrain views of the affected regions. Visible tiles render again immediately. The SQLite cache holds up to 2,048 detail tiles and 8,192 small previews independently. Cached terrain and the sample live under `%LOCALAPPDATA%\MCA Selector`.

For **Sum selection**, select chunks, enable **Activity**, then open **View**. Choose an overlay and apply any changes. The sum uses raw values before the gradient is applied and shows the minimum, maximum and number of generated chunks. **Copy total** copies the decimal integer. Press **Esc** to cancel a scan. Changing the selection discards the result. The CLI prints only the total. Omit both the query and CSV to cover the whole dimension. Negative values and totals beyond 64 bits are supported. Errors decoding selected data stop the scan.

**Tools** opens the copy and edit panel. Use **Import folder** to load a source at its original coordinates or copy a selection and press **Ctrl+V** to center it on the map. The gold area shows the source footprint. Set **Source sections** to an inclusive range or leave `:` to import all. The Y controls shift content by 16 blocks per step. Press **Ctrl+V** again to save a new world. Overwrite is off by default. **Limit to selection** clips the destination. On Windows, Ctrl+C copies a selection as CSV with a local reference for pasting between native windows. Large selections use a short summary in place of the CSV. The latest copied source path, dimension and region masks are stored in `%LOCALAPPDATA%\MCA Selector\clipboard.sqlite`. Source paths are never read from clipboard text. The source world must stay available and closed. The same panel can swap two selected chunks, apply field changes and compact a world.

**Tools → Edit fields** opens the current change command as a list. Choose **Add field**, select a field and enter a value. A new field starts blank. Selecting the same field again reopens its row. With exactly one existing terrain chunk selected, the editor shows its coordinates and stored value for timestamps, compression, status, version, time counters and population or lighting flags. **Use current** copies that value to the draft. **Missing** means the tag is absent. **Remove field** drops a row from the draft. **Use fields** validates the whole list and updates the text command. **Cancel** leaves the command unchanged. Choose **Save edited copy** or press Enter in the command box to pick a new output folder for the selected chunks. Use the text editor for standalone scripts.

On Windows, **Tools → Copy for Java** places a single MCA Selector 2.9 selection on the clipboard. It includes the local paths of the source dimension's region, POI and entity folders. Only use it when you intend to share those paths. In the Java editor, paste as usual. For the other direction, copy in Java and use **Tools → Paste from Java**. Select the matching source world or dimension when prompted. Rust decodes region masks and ignores all incoming path data. It bounds the selection to generated terrain, then lets you position the import. The Java format is limited to 32 MiB and 200,000 regions. Use selection CSV for other releases and larger transfers.

**Edit chunk NBT** opens terrain and any available POI and entity records. Double-click a container to open it or a scalar to edit it. Drag indexed rows to reorder a list or array. Drop a named tag onto a sibling compound to move it inside, or onto **Parent** to move it back up. A duplicate destination name cancels the move. The editor shows 10 entries at a time. Edit scalars using SNBT syntax such as `123L`, `1b`, or `"minecraft:full"`. Use **Set value** to stage a change. You can add, rename and delete named tags, and append or reorder indexed items. **Ctrl+Z** undoes a staged change. **Ctrl+S** saves a separate world. The editor checks binary round trips and detects changed source records. It cannot validate arbitrary Minecraft or mod schemas.

Long arrays open as signed **Raw** words. Choose a bit width from 1 to 64, then **Padded** for independent words or **Overlap** for a continuous bit stream. Index zero starts at the low bit of the first word. The table shows all complete fields, including any unused slots in the last word. For example, a 37-word padded heightmap at 9 bits has 256 logical columns and three spare slots. **Go to index** jumps directly to a zero-based array position. Enter a decimal value and use **Set field** to change those bits. Page Up and Page Down move between pages.

**Export chunks** produces region files for importing. **Save copy without selection** produces a new world directory with selected records omitted in the active dimension. Select a new, unused output name outside the input directory.

When saving a world or exporting chunks, the status bar shows the layer and number of prepared region files. Choose **Cancel** or press **Esc** to stop before the final rename. Allow the editor to finish removing temporary files. A cancelled save keeps the original selection or NBT draft and never publishes the copy. Once the final rename begins, cancellation is disabled.

**Save PNG**, **Save CSV** and **Build cache** also accept Esc. PNG progress counts image rows. CSV and cache progress count regions. Cancelling leaves no partial exported image or CSV. Completed terrain tiles remain available in the cache. Attempting to close the window during an output operation keeps the editor open for cleanup. Closing with unsaved NBT changes offers to keep the draft or discard it.

## Command line

Use `mca-selector-cli.exe` from the Windows package. Run `--help` for options. These examples assume you have a closed working copy called `WorldCopy` and unused output names.

```powershell
./mca-selector-cli.exe -m scan -w WorldCopy
./mca-selector-cli.exe -m select -w WorldCopy -q 'InhabitedTime < "1 minute" AND Status = full' -o short.csv
./mca-selector-cli.exe -m sum -w WorldCopy -s short.csv --overlay-type InhabitedTime
./mca-selector-cli.exe -m image -w WorldCopy -s short.csv --render-height 64 -o map.png
./mca-selector-cli.exe -m image -w WorldCopy -s short.csv --overlay-type InhabitedTime --overlay-min-value 0 --overlay-max-value 1200 -o heatmap.png
./mca-selector-cli.exe -m export -w WorldCopy -s short.csv -o Selected
./mca-selector-cli.exe -m delete -w WorldCopy -s short.csv -o Trimmed
./mca-selector-cli.exe -m import -w Trimmed --source-world Selected -o Restored
./mca-selector-cli.exe -m import -w WorldCopy --source-world Selected --x-offset -32 --z-offset 1 -o Shifted
./mca-selector-cli.exe -m import -w WorldCopy --source-world Selected --sections '0:3,6' --y-offset 4 --overwrite -o Stacked
./mca-selector-cli.exe -m swap -w WorldCopy -s pair.csv -o Swapped
./mca-selector-cli.exe -m change -w WorldCopy -s short.csv --fields "InhabitedTime=1200,Compression=ZLIB" -o Edited
./mca-selector-cli.exe -m compact -w WorldCopy -o Compacted
./mca-selector-cli.exe -m cache -w WorldCopy --dimension the_nether
./mca-selector-cli.exe -m clear-cache -w WorldCopy -s short.csv
./mca-selector-cli.exe -m cache -w WorldCopy -o TileImages --zoom-level 4
```

* `--region`, `--poi` and `--entities` override individual input directories. Keep `--world` set to the main directory. With `--region` a standard region subfolder is optional. Imports accept `--source-region`, `--source-poi` and `--source-entities` alongside `--source-world`. Use `--input` as an alias for a selection file.
* For separate export folders, use `--output-region`, `--output-poi` and `--output-entities`. Paths are relative to your working directory unless absolute. All targets must be new and disjoint. You can place them under the new output or in other existing parent directories. Every layer is staged before publication. A split export across multiple directories cannot be atomic. A failed rename triggers rollback, but interruption or a filesystem error may leave one or more completed layers. Check all destinations before using the result.
* Add `--debug` to record timings, counts, worker configuration and success or failure in `%LOCALAPPDATA%\MCA Selector\cli.log`. On the desktop it records index completion, first terrain, viewport completion, failed tile count and timing between GPUI render calls during loading. These intervals include the wait for background work. The `desktop_filter` line reports the background selection time, whether the filter reused an index, and the amount of retained column data. The timing log omits paths, script text, queries and chunk contents.
* `-m printTranslation --locale fr_FR`, `-m printTranslationKeys` and `-m printMissingTranslations` report the Java 2.9 language resources. These commands cover 216 reference keys. Additional native labels live in `rust/data/native.tsv`. To extract all 19 reference files, run `-m printTranslation --locale updateResources -o NewLanguageFolder`. The destination must be new.
* `--process-threads` controls Rayon workers. `--write-threads` limits concurrent region file syncs to 1–128 (default 4). Output publication waits for the write queue to drain. Use `--output-world` as an alias for `--output` when exporting chunks.
* Filters include coordinates, DataVersion, InhabitedTime, LastUpdate, Timestamp (epoch seconds or local `YYYY-MM-DD HH:MM:SS`), Compression, LightPopulated, Border, Circle, Selection, PlayerLocation, PlayerSpawn, Status, Palette, Biome, Structures, Entities, #Entities, #ProtoEntities and #TileEntities. Use parentheses, AND, OR, !, numeric comparisons, contains, !contains and intersects. Use `Selection = "path/to/selection.csv"` for membership and `Selection != "path/to/selection.csv"` for exclusion. Older Rust `contains` and `!contains` aliases still load. Some filters only cover modern storage layouts.
* Use **Options → Include linked structures** to extend the current selection before moving or deleting chunks. The editor reads the entire dimension and follows links between references and matching starts, including overlapping structures. Esc cancels the scan. Ctrl+Z undoes the result. The CLI equivalent is `-m select -w WorldCopy -s seed.csv --include-structures -o expanded.csv`. Expansion happens after other filters and can go beyond the seed mask. Review the resulting CSV or map before editing. Missing references, missing starts and bounding boxes without links cannot establish a connection.
* `Structures contains mineshaft` follows nonempty reference arrays and selects a structure's footprint. Use `StructureStarts contains mineshaft` for its starting chunks. Some starts are in partly generated chunks that have no visible terrain. The map displays colored dots at low zoom and letter badges at high zoom. A plus indicates multiple starts in one chunk. Hover to read the identifiers. The CLI selection mode includes matching vacant slots in sparse regions for CSV compatibility. The desktop filter and data operations are limited to generated terrain.
* Player filters read UUID-named files, for example `PlayerLocation contains "WorldCopy/playerdata;minecraft:overworld"`. Numeric dimensions such as `-1` are supported.
* CSV uses the original semicolon-separated format with optional `inverted` header. `--radius` expands a finite selection by up to 128 chunks.
* Import fills absent chunks unless `--overwrite` is specified. Use `--source-selection` for the source and `--selection` to restrict destinations. The two dimensions can be set independently with `--source-dimension` and `--dimension`. X and Z offsets are in chunks.
* Vertical shifts use 16-block sections. `--sections` selects source heights, including open ranges such as `:-1` or `4:`. A partial overwrite replaces just the shifted range and its entities, ticks and POI. Imported data must fit the target dimension. Validate the height limits of custom dimensions before opening a result. Section merges support 1,024- and 1,536-entry legacy 3D biome arrays and custom 1.17 dimensions with a verifiable origin. Each section moves 64 biome cells. New chunks use zero in uncovered grid cells. Existing chunks keep their other cells. Merges reject conflicting DataVersions and incompatible biome grids. Section edits invalidate lighting and height caches. For inferred origins the editor rebuilds the heights before saving.
* Partial imports copy structure pieces intersecting the input heights and keep destination pieces that extend outside the overwritten heights. A piece that crosses a boundary keeps its full bounding box. References follow imported starts. References in the edited chunks to fully overwritten starts are removed. Malformed bounds or conflicting pieces abort the copy. Include the full footprint when moving structures, since references outside the selection stay untouched.
* Swap requires exactly two existing chunks. Moves translate known positions in terrain, entities, structure data and POI, including external records. The editor follows passenger trees, patrol and projectile targets, bee nests, spawners, villager and sniffer memories, falling blocks and lodestone compasses inside inventories and bundles. Positions tagged with a different dimension stay unchanged. Positions in the source dimension follow the offset and destination dimension. Structure block relative offsets, commands and custom item data stay unchanged. The editor recognizes the [updated position fields](https://www.minecraft.net/en-us/article/minecraft-snapshot-24w06a) and [item components](https://www.minecraft.net/en-us/article/minecraft-java-edition-1-20-5).
* When importing from a different save, live entities and their passengers receive fresh UUIDs, even at zero offset. This prevents a clone or a previous export from duplicating an existing entity ID. Within one save, entities whose originals remain in place also receive fresh UUIDs, including copies into another dimension. The editor first indexes the affected entities and adjusts known links such as leashes between copied mobs. Swaps and moves that remove the original keep its ID. Links to external players stay unchanged. Ambiguous duplicate UUIDs in the copy set stop the operation. The index uses memory proportional to the copied IDs. A separate save is always treated as a copy, even when the intent is to restore a backup. Links from outside the imported set may need repair. Unknown mod references and maps are left as supplied.
* Change supports InhabitedTime, LastUpdate, LightPopulated, TerrainPopulated, isLightOn, DataVersion, Status, Timestamp, Compression, Biome, RemoveLightingInfo, DeleteEntities, DeleteSections, DeleteStructureReference, FixStructureReferences, ReplaceBlocks, FixHeightmaps, FixStatus, ForceBlend and PreventRetrogen. For numeric biome arrays, use the registered biome name or a numeric ID. Use `--force` to create missing scalar fields. Changing a DataVersion number does not migrate a chunk.
* Numeric biome filters and changes use the chunk’s data version. For example, `Biome=3` stores ID 3 in numeric arrays, `minecraft:mountains` in the earliest named section palettes and `minecraft:windswept_hills` after the [21w40a biome renames and merges](https://www.minecraft.net/en-us/article/minecraft-snapshot-21w40a). Java 2.9 still writes `minecraft:mountains` on the tested newer releases. Literal names stay exact in named palettes. When writing a new name into a numeric array, a renamed biome uses its base ID. IDs −1 and 47 have no corresponding vanilla palette entry from DataVersion 2838 onward, so a write to those palettes stops before publication.
* Biome changes leave absent fields alone unless `--force` is set. Force creates missing byte columns, integer columns or three-dimensional grids on older chunks and missing palettes in existing sections on newer chunks. Existing grid lengths and extension tags in palette compounds survive. Byte arrays store IDs above 127 as unsigned values. For byte arrays only, the invalid marker `-1` and raw ID 255 select the same cells. See [upstream fix #642](https://github.com/Querz/mcaselector/pull/642) for the corresponding Java issue.
* The `LightPopulated` filter and change field use the chunk's data version. Versions through 1465 use `LightPopulated`, versions 1466–1920 have no flag and versions from 1921 use `isLightOn`. Missing flags read as zero. `--force` creates only a flag supported by that version. The explicit field `isLightOn` addresses the literal tag. `RemoveLightingInfo` clears section light arrays and resets the version-specific flag.
* `FixHeightmaps=1` recomputes terrain heights, ocean floor and motion blocking with and without leaves. Standard dimensions use nine bits per column. The legacy grid length and modern post-processing layers can provide a different width even when the upper air sections are missing. For custom 1.17 grids without `yPos`, every column of the original world surface must agree with the terrain on a single section-aligned origin. If this is ambiguous or an edit removes the last surface, the editor stops. Buried modded blocks are safe when all requested heights are already resolved above them. When an unknown block could affect a height, explicit repair stops and automatic repair after replacement leaves the maps absent for the modded game to rebuild.
* Legacy block queries, counts and replacements recognize powered controls, weighted plates, occupied beds, filled brewing stands, pillar axes and additional aliases such as `spawner`, `redstone_wire` and `short_grass`. The six powered observer states in the validation fixture now match `Palette contains observer`. Java 2.9 misses all six. Aliases can overlap. For example, the historic mushroom block names include some stem states. Conflicting numeric replacement rules abort the entire edit. Use a single target for a shared state and review the selection first.
* `--fields 'ReplaceBlocks="grass_block=stone,sand=gold_block",FixStatus=true'` replaces blocks simultaneously in stored sections and repairs empty statuses on chunks with sections. A target may include a block-state compound and optional block entity, for example `barrel={Name:"minecraft:chest",Properties:{facing:"east"}};{id:"minecraft:chest"}`. Changed coordinates lose stale ticks, block entities and POI records. For pre-flattening sections, the editor reads `Blocks`, `Data` and optional `Add` arrays, preserves neighboring metadata and rejects modern state properties. It does not create missing air sections or validate custom IDs against your modpack. Height repair refuses unknown modded block opacity. Terrain rendering reads all 12 ID bits. Unknown numeric IDs use the renderer’s fallback color. The map does not include external modpack color tables.
* `--fields 'DeleteSections="-4:-1,3"'` clears blocks and associated records while retaining modern section biomes. `DeleteStructureReference` removes matching references and starts. Quote comma-separated field values.
* `FixStructureReferences=true` applies the Java CLI's distance rule. If a reference differs from the chunk's stored position by more than eight chunks on either axis, it points the reference at the chunk itself. This can replace valid long-distance references in modded saves. It does not search for missing starts.
* Compact repacks all region files into a fresh copy by default. Supply `--selection` or `--query` to repack only regions touched by that selection. In the desktop app, select chunks before choosing **Compact selected regions**. Files outside the operation keep their exact bytes, including unused sectors. Unmodified chunk payloads retain their encoded bytes and timestamps.
* Cache without an output directory warms SQLite. With `--output` it writes a new folder of region PNGs under the Java world identifier. Set `--zoom-level` to 1, 2, 4, 8, 16 or 32 to select one scale, or omit it for all six. At zoom 32 each pixel samples the first column of a 2 × 2 chunk area. Java 2.9 has a coordinate bug at that level. Cache operations accept `--selection` and `--query`.
* Image overlays support InhabitedTime, Timestamp, LastUpdate, DataVersion, AverageHeight, #Entities, #TileEntities, #Blocks, Path and Script. Set both endpoints. For #Blocks enter a comma-separated list such as `stone,deepslate`. Path reads a number, an array element or a collection count, for example `region/sections/[0]/Y`, `entities/Entities.size` or `poi/Sections/0/Records.size`. Missing values read as zero. Use `--overlay-data` on the CLI. CLI hue options `--overlay-min-hue` and `--overlay-max-hue` use the range 0 to 1. The default `--overlay-style smooth` interpolates samples per region and uses 50% opacity, as in Java 2.9. Non-script overlays read adjacent samples even beyond the selection. Unselected script values count as zero during interpolation. For distinct 68% tints at chunk boundaries use `--overlay-style chunks`.
* Image supports `--render-height`, `--render-layer-only`, `--render-caves` and shading flags. PNG output is streamed in strips of at most 16 MiB. Wider maps render each region once and keep up to 4 MiB of compressed pieces for later strips in memory. Larger buffers use temporary files beside the output, released after each region row. Image exports run overlay scripts on selected chunks only and blend colors in CPU memory. The limits are 262,144 pixels wide and 4,294,967,296 pixels total. Large images may exceed the limits of other viewers.

### Scripts

The native [Rhai](https://github.com/rhaiscript/rhai) engine runs a fresh scope for each generated chunk. Use reviewed local scripts only. Choose **Options → Load filter script**, **Tools → Load change script** or **View → Script → Load overlay script**. Review the file in your text editor before choosing the run, save or apply button. Script overlays last for the session.

```powershell
./mca-selector-cli.exe -m select -w WorldCopy --filter-script visits.rhai -o visits.csv
./mca-selector-cli.exe -m change -w WorldCopy -s visits.csv --change-script update.rhai -o NewWorld
./mca-selector-cli.exe -m image -w WorldCopy --overlay-type Script --overlay-script count.rhai --overlay-min-value 0 --overlay-max-value 32 -o counts.png
```

| File | Example content |
| --- | --- |
| visits.rhai | `region.getLong("InhabitedTime") < 1200` |
| update.rhai | `region.putLong("InhabitedTime", 12345);` |
| count.rhai | `region.getList("sections")?.size() ?? 0` |

Filters return booleans and overlays return integers. Both have read-only access to `region`, `entities` and `poi`. Missing layers and missing child nodes evaluate to `()`. Use `x` and `z` for chunk coordinates. Inline filters support `Custom = "return region.getInt(\"DataVersion\") == 3465"` and `!=`. For changes, `--change-script` runs once per selected coordinate with data. The script can read and edit existing `region`, `entities` and `poi` records together. Each write is visible to later statements. Use `?.` to skip a missing layer. For example, `data.entities()?.getData()?.putLong("ticks", region.getLong("InhabitedTime"))` copies a terrain value to an existing entity record. Use the field names `Custom`, `CustomEntities` and `CustomPOI` for inline edits to the corresponding layer, for example `--fields 'Custom="region.putLong(\"InhabitedTime\", 19);",CustomEntities="entities.remove(\"extra\");"'`. Each inline change sees only its own layer. Use typed scalar setters, such as `putByte`, `putInt`, `putString`, or `remove` on compounds. An error aborts the new copy. Check that your edited tags make sense for the target game version.

The script host accepts `var` and `def` bindings, `null` for absent nodes, scalar tag constructors and `valueOf`. Use a typed getter such as `getLongTag` to test for a specific stored type. Numeric scalar getters such as `getInt` convert a number using Java narrowing rules. A missing or incompatible scalar now stops the operation. Call `getIntOrDefault("counter", 0)` if absence is expected. `containsNumber`, `contains("field", Tag.Type.INT)`, list `contains`, compound `containsValue` and copying a scalar with `put` are supported. For example, the following filter checks the first section of a chunk with a modern biome palette.

```groovy
var sections = region.getListTag("sections");
var palette = sections?.get(0)?.getCompoundTag("biomes")?.getListTag("palette");
return palette != null && palette.contains(StringTag.valueOf("minecraft:plains"));
```

For Java command lines, `--script` aliases the change script in change mode and the filter script elsewhere. The loader accepts the original editor's imports, empty before/after hooks and a single `boolean filter(ChunkData data)`, `void apply(ChunkData data)` or `int get(ChunkData data)` wrapper around a compatible expression. For example, `return data.region().getData().getInt("DataVersion") > 3000;` works in a filter. For scripts using Groovy libraries, shared state or nonempty lifecycle hooks, see **Trusted Groovy scripts on the CLI** below. Native scripts are limited to 64 KiB of UTF-8, 50,000 engine operations per chunk and 1 MiB of edits per script invocation across all layers of a chunk.

The standalone filter and change templates support the [region callback](https://github.com/Querz/mcaselector/wiki/Chunk-Filter#boolean-matchesregionint-x-int-z) documented after Java 2.9. The callback receives signed **region** coordinates. Each region spans 32 × 32 chunks. In this example it runs the chunk filter only west of region X zero.

```groovy
boolean matchesRegion(int x, int z) {
    return x < 0;
}

boolean filter(ChunkData data) {
    return data.region().getData().getLong("InhabitedTime") < 1200;
}
```

A false result skips decoding the region. A change operation copies the excluded region file intact. A callback error stops the operation and discards the staged output. The callback runs in its own scope with only `x` and `z` and the normal engine limits. It cannot access chunk data. Inline Custom clauses and overlays do not accept this callback.

### Trusted Groovy scripts on the CLI

Use this option only for a jar and scripts you have reviewed and trust. **They run with your account's permissions**, including file and network access. A script can modify files itself, even in a selection operation. Work on disposable copies with independent backups. MCA Selector can discard its own staged output if a script fails. It cannot undo the script's own side effects.

The desktop and normal CLI use the native engine. To run existing standalone Groovy programs with imports, shared fields and lifecycle hooks, supply a local [MCA Selector 2.9 jar](https://github.com/Querz/mcaselector/releases/tag/2.9) and Java via `JAVA_HOME` or `PATH`. This option uses the jar's [Apache Groovy](https://groovy-lang.org/) runtime and Querz chunk API. The ZIP does not include Java or the jar.

```powershell
$jar = 'C:\Tools\mcaselector-2.9.jar'
./mca-selector-cli.exe -m select -w WorldCopy --trusted-groovy-jar $jar --filter-script visits.groovy -o visits.csv
./mca-selector-cli.exe -m change -w WorldCopy -s visits.csv --trusted-groovy-jar $jar --change-script update.groovy -o NewWorld
./mca-selector-cli.exe -m sum -w WorldCopy --trusted-groovy-jar $jar --overlay-type Script --overlay-script count.groovy
```

The option applies only to files passed explicitly with `--filter-script`, `--change-script`, `--overlay-script` or `--script`. Inline queries and fields stay on the native engine. A file extension never enables Groovy. Each file gets its own headless process and binding. The input limit is 64 KiB of UTF-8 per script. The JVM heap limit is 512 MiB. The native operation and edit budgets do not apply.

* Filters and changes call optional `before()` once, `matchesRegion(int x, int z)` per included region, and `after()` once following successful processing. Check for missing layers, including empty coordinates within the selected regions. Use `boolean filter(ChunkData data)` or `void apply(ChunkData data)`. Output records must remain compounds. The adapter supports updating existing records, timestamps and compression. Removing a record requires a separate delete operation.
* Overlays use `int get(ChunkData data)` on selected generated terrain. Use a function independent of region order. Overlay scans may request regions in any order.
* Standard script output goes to stderr. The adapter transfers chunk contents in memory. It does not initialize the Java desktop or its current-world configuration. Scripts that depend on that application state, JavaFX or additional libraries may need changes.

## Development and verification

Use stable Rust with the MSVC x64 toolchain, Visual Studio C++ build tools and a Windows SDK. Run the following in PowerShell 7.

```powershell
cargo build --locked --release
cargo test --locked --release
cargo test --locked --release --lib -- --ignored --nocapture
cargo clippy --release --locked --all-targets -- -D warnings
./scripts/package.ps1
```

The ignored test needs a Direct3D 12 adapter. The package is written to `target/package/MCA-Selector-Windows-x64.zip`. The Cargo binary is `target/release/mca-selector.exe`. Use `--no-default-features` for a CLI-only build. See [measurements and reproduction](BENCHMARKS.md).

## Coverage and limitations

To verify both filter outputs, generate a fixture with `-m fixture --side 4 --terrain -o Isles`. Open it and use the default `InhabitedTime < 1200` filter with radius zero and **Search inside selection** off. Choose **Export matches** and **Save copy without matches** with separate new paths. Run `python scripts/validate_filter_outputs.py Isles EXPORTED_PATH TRIMMED_PATH`. The script verifies the 1,634 matches, the 14,750 retained chunks, the original compressed bytes and timestamps, and the copied level metadata.

To check the field editor, generate a new fixture with `-m fixture --side 1 --terrain -o GuiFields`. Run the default filter with radius zero on the entire fixture, then open **Tools → Edit fields**. Set InhabitedTime to 1200 and add LastUpdate with value 56789. Choose **Use fields**, then **Save edited copy** to a new folder. Run `python scripts/validate_field_output.py GuiFields EDITED_PATH` with nbtlib and NumPy. It checks both long values on 85 selected chunks, the other tags, all 939 untouched payloads, timestamps and level.dat.

The Cargo suite uses synthetic fixtures. For an independent check with the [FastAnvil 1.19.4 fixture](https://github.com/owengage/fastnbt/blob/60c7ee0de70c7ce6bfffc553fe372f834c3b32e9/fastanvil/resources/1.19.4.mca), install Python 3.10+, NumPy and nbtlib 2.0.4, then run `python scripts/validate_anvil.py "target/package/MCA Selector/mca-selector-cli.exe" PATH_TO_1.19.4.mca`. The script checks the fixture digest, operates on temporary copies and verifies the saved blocks and properties, untouched chunks, timestamps, heightmap idempotence, structure references and all nine start positions. It also checks 288 structure pieces, six entrances and 44 references in a partial underground transfer.

Use `scripts/OverlayOracle.java` to compare sums against unmodified 2.9 on a terrain-only test fixture. With a JDK, the 2.9 JAR and JavaFX on Windows, run the following from the checkout. Use the same JavaFX module path as the image benchmarks.

```powershell
javac -cp mcaselector-2.9.jar -d target scripts/OverlayOracle.java
java --module-path $mods --add-modules javafx.controls,javafx.swing -cp "mcaselector-2.9.jar;target" OverlayOracle "target/package/MCA Selector/mca-selector-cli.exe" "TerrainFixture"
```

This samples every seventh region slot. All ten totals agree for 2,352 island chunks. On the pinned 1.19.4 fixture, nine agree and Java skips 4,096 deepslate blocks in a single-entry palette without packed data. The oracle reports that exception only for the pinned SHA-256 and the exact known totals. The independent Python verifier checks all 847,495 matching blocks in those 96 chunks. With [upstream change #641](https://github.com/Querz/mcaselector/pull/641) all ten match. These correctness comparisons are separate from performance testing.

Run `python scripts/validate_transfers.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_2.9.jar` to check nested targets, passenger positions, equipment and compasses on temporary saves. The verifier builds expected NBT separately from each tool's output. It also checks fresh UUIDs for a vehicle and passenger at two offsets, an unchanged player ID and a leash. Java 2.9 leaves the leash targeting the source entity in these fixtures.

Run `python scripts/validate_layers.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_2.9.jar` with nbtlib and NumPy to check entity filtering, byte-for-byte export of three separate region files and a standalone script that reads and writes across all three layers. The script runs in Rust and Java on separate temporary copies. The verifier checks every tag and its type. The Rust integration tests also exercise alternate import paths, overlays, map export, cache isolation and rollback on conflicts.

For a Windows clipboard format check, set `$env:MCA_SELECTOR_REFERENCE_JAR` to the absolute path of the 2.9 JAR and run `cargo test --release --locked --bin mca-selector java_clipboard:: -- --include-ignored --nocapture` with a JDK. The test uses the JDK's Windows transfer implementation in memory and checks the registered format, six selections in both directions and Unicode paths. It does not read or write your live clipboard. Java is only used by this optional test.

Run `python scripts/validate_filters.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_2.9.jar --javafx MODULE_PATH` for 26 queries covering the Java filter fields and a nested expression. The script generates 1,024 chunks with independent entity files, player records and a selection CSV. Rust matched the expected coordinates in every case. Java 2.9 matched 25. For `xPos >= 8` Java 2.9 stops at the first nonmatching column and omits 768 chunks. The [newer upstream code](https://github.com/Querz/mcaselector/blob/4ff128860c8c51b5c8f267ae0b23920229a10418/src/main/java/net/querz/mcaselector/filter/filters/XPosFilter.java#L27-L39) checks all 32 columns. The validator reports this one specific 2.9 discrepancy and fails on any other mismatch.

Run `python scripts/validate_biomes.py PATH_TO_CLI REGISTRY_FOLDER --jar PATH_TO_MCA_SELECTOR_2.9.jar` to check numeric biome changes. Save the three registry JSON files from misode/mcmeta as [1.18-registries.json](https://github.com/misode/mcmeta/blob/1.18-registries/worldgen/biome/data.json), [1.19.4-registries.json](https://github.com/misode/mcmeta/blob/1.19.4-registries/worldgen/biome/data.json) and [1.21.4-registries.json](https://github.com/misode/mcmeta/blob/1.21.4-registries/worldgen/biome/data.json). The verifier checks the Git blob IDs and compares each written name with that release’s registry. It also checks all unrelated tags, timestamps, re-selection and two unsupported IDs on synthetic data. The optional jar comparison changes a separate copy. The [PaperMC converter for 2838](https://github.com/PaperMC/DataConverter/blob/master/src/main/java/ca/spottedleaf/dataconverter/minecraft/versions/V2838.java) served as a cross-check for the rename behavior.

Run `python scripts/validate_lighting.py` PATH_TO_CLI PATH_TO_MCA_SELECTOR_2.9.jar` for 27 generated chunks including stale and missing lighting flags. Java and Rust select the same six chunks. The script independently verifies normal changes, forced changes, lighting removal, all unrelated tags, timestamps and the original file.

For the generated 1.12.2 fixture, run `python scripts/validate_legacy.py "target/package/MCA Selector/mca-selector-cli.exe" PATH_TO_MCA_SELECTOR_2.9.jar` with the same Python dependencies. It checks 65,536 block states, all timestamps, unselected payloads, numeric biome changes and four selection queries against the Java CLI. Omit the JAR for a Rust-only check.

Run `python scripts/validate_legacy_states.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_SOURCE PATH_TO_LEGACY_JSON --jar PATH_TO_MCA_SELECTOR_2.9.jar` with the [2.9 checkout](https://github.com/Querz/mcaselector/tree/88884a9b41dc834189eb90a872388fb226d77985) and [PrismarineJS's MIT-licensed legacy registry](https://github.com/PrismarineJS/minecraft-data/blob/0472b895985a7be903a86dfd8ce814c1edb8d8d2/data/pc/common/legacy.json). The independent registry is a test input. Its JSON is not bundled. The test checks both Git blob IDs and 193 additional mappings, counts and replaces 782,336 blocks and compares 191 controls with the same low ID bytes and nonzero `Add` nibbles. It also checks that overlapping rules leave no output.

With Pillow 10 or newer installed, use `python scripts/validate_overlays.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_2.9.jar --javafx $mods` to compare decoded RGBA pixels across full and sparse selections, a reversed hue range, and a slice above the terrain.

Use `python scripts/validate_script_tags.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_2.9.jar` for five more filters and a change script on 512 selected chunks. The [upstream custom-filter tutorial](https://github.com/Querz/mcaselector/wiki/Custom-Filter-Tutorial) describes the palette lookup. The script verifies both versions against the expected selection and all 1,024 typed chunk trees.

Run `python scripts/validate_groovy.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_2.9.jar` with a trusted jar to exercise the optional runtime. The verifier creates its own temporary scripts and worlds. It checks shared state, imports, three NBT layers, an overlay sum, a region gate and late failures.

Run `python scripts/validate_scripts.py "target/package/MCA Selector/mca-selector-cli.exe" PATH_TO_MCA_SELECTOR_2.9.jar` for six inline filters, file-based filtering, typed NBT edits, unselected payload checks and a scripted image comparison on generated data. A four-region fixture also verifies 512 selected chunks, 1,024 changed chunks and three untouched files for the region callback. Only temporary copies receive edits.

Two larger public [rust-anvil samples](https://github.com/wurstmineberg/rust-anvil/tree/8e76a37d0bf1e804b7d1cd1ef5ebca0abc56daba/assets) are available from Wurstmineberg under the [MIT license](https://github.com/wurstmineberg/rust-anvil/blob/8e76a37d0bf1e804b7d1cd1ef5ebca0abc56daba/LICENSE). Run `python scripts/validate_rust_anvil.py PATH_TO_CLI ASSETS_DIRECTORY --jar PATH_TO_MCA_SELECTOR_2.9.jar --javafx MODULE_PATH` with Pillow and the dependencies above. It checks both SHA-256 digests before use, makes temporary copies, compares selections and RGBA pixels with Java, verifies changed NBT independently and checks each compacted record against the source. One region lacks trailing sector padding. The reader accepts a complete final record in this case and rejects a short payload.

For seven additional public chunks, run `python scripts/validate_versions.py PATH_TO_CLI PATH_TO_FASTNBT --jar PATH_TO_MCA_SELECTOR_2.9.jar --javafx MODULE_PATH` with Pillow and the same Python dependencies. Supply a [pinned FastNBT checkout](https://github.com/owengage/fastnbt/tree/60c7ee0de70c7ce6bfffc553fe372f834c3b32e9) or a folder containing the files listed in that script. It verifies each Git blob, constructs temporary regions at the stored coordinates, changes InhabitedTime, verifies every other tag, queries the results and compares rendered pixels. It checks byte-for-byte preservation of pristine chunk records, repairs one deliberately cleared heightmap per copy, compares every tag, rejects a conflicting grid origin and checks a generated 1.14.4 chunk with alternating column tints.

The custom-height 1.17.1 fixture contains 2,560 numeric biome cells. All of them have biome ID 19. Java 2.9 falls back to ID zero for this array length, so its grass colors differ at 117 of 256 pixels. With 1,024-cell control grids of ID 19 and ID zero, each renderer reproduces the other's colors exactly. Rust preserves the fixture's stored tint. Changing the 512 underground cells leaves the surface unchanged. Tests shift nonuniform grids between the bottom and top of the 640-block dimension.

Independent checks include Java 2.9 CSV comparisons, cross-codec reads, renderer pixel comparisons, malformed regions, external records, staged outputs and cross-dimension preservation. The executable is a preview. Known gaps include cross-boundary structures outside the selection, Groovy scripts tied to Java desktop state, some older block and biome mappings, complete localization and broad real-save testing. Do not use it as the only copy of a world.

## Attribution

[Querz/MCA Selector](https://github.com/Querz/mcaselector) supplies the reference behavior, formats and color mapping data, numeric block and biome registries, versioned heightmap tables and the [19 language files](https://github.com/Querz/mcaselector/tree/88884a9b41dc834189eb90a872388fb226d77985/src/main/resources/lang) in `rust/data/lang`. Thanks to the [upstream translation contributors](https://github.com/Querz/mcaselector/wiki/Translation). Rebuild the generated tables with `python scripts/legacy.py PATH_TO_JAVA_CHECKOUT` and `python scripts/heightmaps.py PATH_TO_JAVA_CHECKOUT` from tag 2.9. [Broken-Deer's conic-worldmap](https://github.com/conic-apps/conic-worldmap) supplies the rendering core and mappings. Our [fork](https://github.com/vetoul/conic-worldmap/tree/mca-selector-streaming) adds streaming NBT input in physical file order, vertical views, multi-resolution sampling, parser limits, compact and padded palette decoding, 1.13–1.14 integer biome columns, custom-height grids, [12-bit legacy IDs](https://github.com/conic-apps/conic-worldmap/pull/6), [Java modified UTF-8](https://github.com/conic-apps/conic-worldmap/pull/7), [opaque black terrain](https://github.com/conic-apps/conic-worldmap/pull/8) and cache fixes. Windows clipboard access uses [clipboard-win](https://github.com/DoumanAsh/clipboard-win/tree/a71229f8eab05000491982a0e6b4b3e66b3e0c6c) under the [Boost Software License](licenses/BSL-1.0.txt). See the [Querz](licenses/mca-selector.txt) and [Conic](licenses/conic-worldmap.txt) MIT notices. The package includes third-party dependency notices. This independent project is unaffiliated with Mojang, Microsoft and the upstream maintainers.
