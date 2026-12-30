[MCA Selector](../README.md)

# Scripts

## Native scripts

The native [Rhai](https://github.com/rhaiscript/rhai) engine runs each script in a fresh scope. Use reviewed local scripts only. Choose **Options → Load filter script**, **Tools → Load change script** or **View → Overlay → Script → Load overlay script**. Review the file in your text editor before choosing the run, save or apply button. Script overlays last for the session.

Choose **New** to start a script, or click a loaded script to edit it. While the script has focus, **Ctrl+N** starts a draft and **Ctrl+O** opens a script for the same operation. You can cancel either action if there are unsaved edits.

Line numbers stay visible as you move along a long line. The editor colors keywords, calls, quoted text, numbers and comments as you type. Colors are a reading aid. An incomplete or invalid script can still have colored text. Use **Shift+Enter** to add a line. **Escape** restores the previous text while the field still has focus.

**Save script as…** or **Ctrl+Shift+S** creates a new file. To update a script you opened or saved in this session, choose **Save** beside its filename or press **Ctrl+S** while editing it. Check the full path and choose **Replace**. If the file changed on disk, keep your edits under a new name and compare the two files. **New** starts without a destination. Pressing Escape while still editing restores the previous file association.

On Windows, replacement is limited to regular `.rhai`, `.groovy` and `.txt` files. The editor checks the existing text and uses [Windows file replacement](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-replacefilew) with a temporary backup. If another program replaces the file during that step, check the reported folder for a copy named `previous`. Saving writes the script body as UTF-8, keeping indentation and line endings and omitting the editor’s `Script:` prefix for filters and changes. You can save an unfinished draft without running it. Reopening a draft shows any syntax error and leaves the text available to edit. Files must be nonempty UTF-8 text up to 64 KiB.

**Open recent** lists up to ten local file paths for the current kind of script. Filters, changes and overlays have separate lists. Choose an entry to load its current contents for review. Loading does not run the script. If you have unsaved script text, you can cancel before replacing it. **Clear script history** removes only that list, leaving the files and other histories intact.

Closing the app checks all three editors for unsaved scripts. Switching to another overlay or a saved dimension view keeps the overlay draft in memory. Return to **Script** and choose **Apply overlay** to use it. Saving view settings never saves the script.

```powershell
./mca-selector-cli.exe -m select -w WorldCopy --filter-script visits.rhai -o visits.csv
./mca-selector-cli.exe -m change -w WorldCopy -s visits.csv --change-script update.rhai -o NewWorld
./mca-selector-cli.exe -m image -w WorldCopy --overlay-type Script --overlay-script count.rhai --overlay-min-value 0 --overlay-max-value 32 -o counts.png
```

| File | Example content |
| --- | --- |
| visits.rhai | `region.getLong("InhabitedTime") < 1200` |
| update.rhai | `region.putLong("InhabitedTime", 12345);` |
| count.rhai | `region.getListTag("sections")?.size() ?? 0` |

Filters return booleans and overlays return integers. Both have read-only access to `region`, `entities` and `poi`. Missing layers and missing keys read with `get` evaluate to `()`. Direct typed getters require the field to exist. Use `x` and `z` for chunk coordinates. Inline filters support `Custom = "return region.getInt(\"DataVersion\") == 3465"` and `!=`.

In `-m select`, standalone scripts and inline `Custom` clauses can match empty slots in a saved region, including regions with only entity or POI files. The desktop filter script follows the same rule. Try `Custom = "return region == null && poi != null"` to find POI records without terrain. Use `region != null` to require terrain. On slots without terrain, an exception or a non-boolean result fails the script test, so `Custom !=` succeeds. Errors reading required files or decoding NBT still stop the search. Queries used to choose chunks for edits and rendering stay limited to generated terrain.

`data.location()` gives the absolute chunk position from the file and slot. For example, `data.location().chunkToRegion().getX() == -1 && data.location().asChunkIndex() == 1022` selects chunk X = −2 at local Z = 31 in each matching region. Use `getX()`, `getZ()`, `asLong()` or `asRelativeChunk()` to read coordinates. Conversions between blocks, chunks and regions use Java’s signed shifts. Within a filter, `data.selected()` reports whether a selection limits the search. Within a change script, it distinguishes editing selected chunks from editing the whole dimension.

**Sum selection** counts each selected position in a saved region once, including positions with only entities or POI and those with no records. A callback error at a position without terrain contributes zero. Missing or damaged files required for a read can still stop the scan. To count positions without terrain, sum `if region == null { 1 } else { 0 }`. Without a CSV or query, a CLI script sum visits generated terrain only. Map and PNG overlays keep their terrain coverage.

Read `region.getLong("InhabitedTime")` on newer chunks or `region.getCompound("Level").getLong("InhabitedTime")` on older ones. This filter handles either layout.

```groovy
def root = region.getCompoundOrDefault("Level", region);
return root.getLong("InhabitedTime") >= 1200;
```

In builds after v0.1.0, native filters and overlays can check a compound’s keys, count its entries and read typed scalar fields without allocating the contents of lists or arrays. The reader still validates skipped data. Generic `get()`, list and array getters, and edit scripts keep the full tree.

For example, some older chunks store a placeholder long array under `Entities`. This filter distinguishes it from an empty entity list by checking the tag type.

```groovy
def level = region.getCompoundTag("Level");
return level != null && level.contains("Entities", Tag.Type.LONG_ARRAY);
```

## Editing across layers

A standalone `--change-script` or an inline **Custom** field can update terrain, entities and points of interest together. In **Tools → Edit fields**, add **Custom** and enter the following expression to copy the activity counter from modern terrain to an existing entity record.

```groovy
if (region != null && entities != null) {
    entities.putLong("ticks", region.getLong("InhabitedTime"));
}
```

This example skips coordinates missing either record. A missing counter in an existing record raises an error. Use `getLongOrDefault("InhabitedTime", 0)` if zero is an appropriate default. The editor never creates missing layers. A failed script discards the output copy.

The script runs once at each selected coordinate with at least one referenced record. Each write is visible to later statements. Fields above **Custom** run before it and fields below it run afterward. For example, this PowerShell command sets the activity counter to 900, copies 900 into an existing entity record and finally leaves the terrain counter at 42.

```powershell
./mca-selector-cli.exe -m change -w WorldCopy -o Edited --fields 'InhabitedTime=900,Custom="if (region != null && entities != null) { entities.putLong(\"ticks\",region.getLong(\"InhabitedTime\")); }",InhabitedTime=42'
```

Use `CustomEntities` or `CustomPOI` for scripts restricted to one of those layers. Use typed setters such as `putByte`, `putInt` and `putString` on compounds. Check the result in game before relying on the copy.

## NBT values

The script host accepts `var` and `def` bindings, `null` for absent nodes, scalar tag constructors and `valueOf`. Use a typed getter such as `getLongTag` to test for a specific stored type. Numeric scalar getters such as `getInt` convert a number using Java narrowing rules. A missing or incompatible scalar now stops the operation. Call `getIntOrDefault("counter", 0)` if absence is expected. `containsNumber`, `contains("field", Tag.Type.INT)`, list `contains`, compound `containsValue` and copying a scalar with `put` are supported. For example, the following filter checks the first section of a chunk with a modern biome palette.

```groovy
var sections = region.getListTag("sections");
var palette = sections?.get(0)?.getCompoundTag("biomes")?.getListTag("palette");
return palette != null && palette.contains(StringTag.valueOf("minecraft:plains"));
```

### Containers and numeric arrays

A direct `getList`, `getCompound`, `getByteArray`, `getIntArray` or `getLongArray` fails on a missing key or the wrong tag type. If the field is optional, replace `getList("sections")?.size()` with `getListTag("sections")?.size()`. All five getters have a nullable `Tag` form for compound keys. Use `getListOrDefault("sections", null)` or `getCompoundOrDefault(0, null)` to provide a fallback for a key or list index.

Array indices start at zero. A native change script can edit a single signed element without replacing the entire array. This example updates a custom counter and copies the result to another tag.

```groovy
var counts = region.getIntArrayOrDefault("visit_counts", null);
if (counts != null && counts.length > 1) {
    counts[1] = counts[1] + 1;
    region.putIntArray("saved_counts", counts);
}
```

Native array handles refer to the current tag at that path. Read the handle again after replacing a tag or its parent. The native `putByteArray`, `putIntArray` and `putLongArray` methods copy an array of the same type or build one from a list of integers such as `[1, 2, 3]`. Byte values range from −128 to 127. Invalid indices, out-of-range writes and edits to the entity layer’s `Position` abort the copy. The 1 MiB edit budget counts eight bytes per element assignment and the full payload plus tag overhead for a whole-array write.

Use native `putFloat` or `putDouble` to change the sign of a zero explicitly. The Java 2.9 API gives Groovy the same value for both signs. When a Groovy edit leaves a zero at the same compound key or list index, the editor keeps the original sign. Moving a value to a different path can lose that sign.

If you edited custom numeric tags in Preview 19 or earlier, check your backup. A Groovy edit could change the bit pattern of an unrelated NaN.

## Compatibility with Java scripts

For Java command lines, `--script` aliases the change script in change mode and the filter script elsewhere. The loader accepts the original editor's imports, empty before/after hooks and a single `boolean filter(ChunkData data)`, `void apply(ChunkData data)` or `int get(ChunkData data)` wrapper around a compatible expression. For example, `return data.region().getData().getInt("DataVersion") > 3000;` works in a filter. For scripts using Groovy libraries, shared state or nonempty lifecycle hooks, see [Trusted Groovy scripts](#trusted-groovy-scripts). Native scripts are limited to 64 KiB of UTF-8, 50,000 engine operations per chunk and 1 MiB of edits per script invocation across all layers of a chunk.

### Chunk coordinates

**Available in builds from `main` after v0.1.0.** This native filter uses `Point2i` to select chunks whose centers fall within a rectangle around block (−40, 24). The Windows v0.1.0 download can run this example in trusted Groovy mode.

```groovy
import net.querz.mcaselector.io.mca.ChunkData;
import net.querz.mcaselector.util.point.Point2i;

boolean filter(ChunkData data) {
    def center = data.location().chunkToBlock().add(8);
    def distance = center.sub(new Point2i(-40, 24)).abs();
    return distance.getX() <= 64 && distance.getZ() <= 72;
}
```

When a native filter or overlay uses only coordinates, the reader can validate the terrain without building a tree of its tags. A corrupt chunk can still stop the operation.

Use `new Point2i()` for the origin or `new Point2i(x, z)` for a pair of signed 32-bit integers. The methods `add`, `sub`, `mul`, `div` and `mod` accept a point of the same dimension, one number for all axes or one number per axis. They return a new point. The native engine also supports `and`, `shiftLeft`, `shiftRight`, `abs` and point equality.

### Section coordinates

**Available in builds from `main` after v0.1.0.** Use `new Point3i(x, y, z)` for a block or section position. `data.location().toPoint3i(y)` adds a height to the chunk coordinates. Omitting Y sets it to zero. Chunk and region conversions preserve the height. `blockToSection()` divides all three coordinates by 16, rounding down. `sectionToBlock()` returns the lowest block coordinates of the section.

```groovy
import net.querz.mcaselector.io.mca.ChunkData;
import net.querz.mcaselector.util.point.Point3i;

void apply(ChunkData data) {
    Point3i block = data.location().toPoint3i(-17).chunkToBlock();
    def section = block.blockToSection();
    data.region().getData().putInt("LowerY", section.sectionToBlock().getY());
}
```

This example writes an integer tag named `LowerY` with the value −32. Use `toPoint2i()` to keep only X and Z.

Integer `div` rounds toward zero, so use coordinate conversions for negative positions. Both point types also accept floating-point divisors in `div` and `mod`. A decimal argument such as `2.5` or `2.5f` selects single-precision arithmetic for every axis before conversion back to integers. Use trusted Groovy for mutable points, single-argument `Point2i` constructors and `Point2f`.

### Region callbacks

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

## Trusted Groovy scripts

Use this option only for a jar and scripts you have reviewed and trust. **They run with your account's permissions**, including file and network access. A script can modify files itself, even in a selection operation. Work on disposable copies with independent backups. MCA Selector can discard its own staged output if a script fails. It cannot undo the script's own side effects.

The desktop and CLI use the native engine by default. To run existing standalone Groovy programs with imports, shared fields and lifecycle hooks, supply a local [MCA Selector 2.9 jar](https://github.com/Querz/mcaselector/releases/tag/2.9) and Java 21 or newer via `JAVA_HOME` or `PATH`. This option uses the jar's [Apache Groovy](https://groovy-lang.org/) runtime and Querz chunk API. The ZIP does not include Java or the jar.

Some builds include a [precompiled adapter](development.md#optional-groovy-precompilation) to reduce startup time. Each worker writes the adapter classes to a fresh temporary folder and removes the folder on exit. The adapter receives the script and chunk data in memory. If the folder cannot be used, Java compiles the same adapter from source at startup.

On JDK 25 the JVM resolves runtime classes while Groovy reads the application classes from the 2.9 JAR. This lets headless scripts use constants such as `Color.BLACK` without installing JavaFX. The script can still look up JDK resources at run time.

### Desktop commands

Load a standalone script in the corresponding editor. Read the entire script before running it. Choose a JAR for each operation. Check the JAR, terrain folder, script path and any custom saves folder shown in the warning. **Run once** authorizes a single operation. **Start Groovy** authorizes a live map session. Opening a file, viewing history, pressing Enter and applying a normal overlay never start Java.

If another script is open, **Run with drafts** starts the requested operation and shares the listed editors’ text and paths with that worker. This includes unsaved edits and a script kept in the overlay editor while you view another metric. Review the list before choosing this option. **Run once** and **Start Groovy** share only the active editor’s text.

Choose **Recent paths…** to share **Script files**, **World folders** or **Both lists**. Review the counts before starting. Each list is optional and independent of **Run with drafts**. This shares paths and history keys for one operation or live map. The editor reads SQLite without visiting saved paths. A trusted script can still open files itself.

| Editor | Action | Effect |
| --- | --- | --- |
| Filter options | **Filter with Groovy…** | Runs `filter` with the current search scope, radius and selection mode. |
| Tools | **Save copy with Groovy** | Choose **Groovy · Selection only…** or **Groovy · Whole dimension…**. Choose a new output folder to run `apply`. |
| View → Overlay → Script | **Sum with Groovy…** | Runs once per selected coordinate in saved regions and reports the count, total and range. |
| View → Overlay → Script | **Map with Groovy…** | Keeps one `get` script active for this dimension. Zoom in to see values on the terrain. |

You can cancel during processing. On Windows this stops the Java worker and discards any unfinished copy. A script can still make changes outside the copy. No trust decision or JAR path is saved.

### Groovy bindings and callbacks

**Check edits made with Preview 24.** A trusted Groovy change could read a typed empty NBT list as untyped. Copied lists could lose their element types, and overwriting an empty list could leave the previous type in place. If your script inspected or changed empty lists, repeat the edit from an untouched backup with a build that includes the fix.

`getElementType()` reports the stored type in terrain, entities and POI. Reordering records carries the types with them. Returning a new empty `ListTag(Tag.Type.BYTE)` changes the stored type even if no items were added. As in Java 2.9, clearing the last item can reset the type. When a specific type matters, construct the empty list with that type.

Trusted filters, changes and overlays accept NBT text in Java’s modified UTF-8 and ordinary UTF-8. This includes supplementary characters in keys and string values. Each string must fit the 65,535-byte limit after conversion to Java’s encoding. Searching or drawing an overlay leaves the original files untouched.

On sparse worlds, `data.region()` can be null even when entities or points of interest are present. Check it before reading terrain. If a trusted filter or overlay raises a script exception at a position without terrain, the filter returns false or the overlay contributes zero. Later positions still run. Script errors on existing terrain, malformed records and failed edits still stop the operation.

The **trusted Groovy** option in the desktop and CLI accepts callbacks declared as methods or assigned as closures.

For example, this filter selects generated terrain with less than one minute of inhabited time. The `before` hook sets a variable shared with the filter. The final count goes to standard error in the CLI.

```groovy
import net.querz.mcaselector.io.mca.ChunkData
import javax.script.ScriptContext

def count = 0
before = { -> context.setAttribute('limit', 1200L, ScriptContext.ENGINE_SCOPE) }
filter = { ChunkData chunk ->
    def root = chunk.region()?.getData()
    if (root == null || root.getLongOrDefault('InhabitedTime', limit) >= limit) return false
    count++
    return true
}
after = { -> out.println "Matched ${count} chunks" }
```

Use `filter = { ... }` to expose the closure to the engine. Writing `def filter = { ... }` creates a local variable that the engine cannot call. Java 2.9 can produce an empty selection in this case. The Rust editor reports the missing callback and leaves the output unpublished. A method takes precedence over a closure with the same name. Filters and changes can also install their callbacks inside `before()`. Each worker starts with a fresh script context.

### Settings visible to Groovy

Desktop filters, edits, sums and live maps can read the current settings from `net.querz.mcaselector.config.ConfigProvider` during script initialization. Changing these settings while the file chooser or approval prompt is open cancels the request. Settings belong to this worker only.

| Object | Available at startup |
| --- | --- |
| `WORLD` | `renderHeight`, `renderCaves`, `renderLayerOnly`, `shade`, `shadeWater`, `shadeAltitude` |
| `WORLD` | `smoothRendering`, `smoothOverlays`, `showNonexistentRegions`, `structureIconSize`, `structureIconBorderSize`, `renderHeaderOnlyZoomLevel`, `tileMapBackground` |
| `WORLD` | `getDimensionDirectories()` returns the open world’s indexed dimension folders as a list of Java `File` objects. |
| `GLOBAL` | `locale`, `processThreads`, `writeThreads`, `maxLoadedFiles` (the saved **Max files** limit) and `getDebug()` (the **Record timings** switch) |
| `GLOBAL` | `getMcSavesDir()` returns the custom **Saves folder** path. **Auto** and command-line scripts keep the JAR’s default. |
| `GLOBAL` | `showChunkGrid()`, `showRegionGrid()`, `showCoordinates()` and `getCoordinateStyle()` |
| `GLOBAL` | `getStructureIcons()` returns the 26 **Select structures** switches, keyed by names such as `minecraft:shipwreck`. The master switch and individual variant filters are separate. |
| `OVERLAY` | `getOverlays()` returns saved presets in list order, including disabled entries. It returns `null` with no presets and on the command line. |
| `WORLD` and `GLOBAL` | `WORLD.zoomLevelLODColor` and the `GLOBAL` properties `chunkSelectionColor`, `regionSelectionColor` and `pasteChunksColor` |

`DEFAULT_WORLD` holds the most recent **Save view defaults** settings loaded or saved successfully in this window. It is `null` before the first save and in the CLI. It has the same terrain and rendering fields as `WORLD`, including the low-detail color. It has no dimension list, world paths, UUID or cache directories. Changing the active map or saving a dimension’s own view leaves these defaults alone. Modifying them in a script affects only that worker.

The active editor is available through `GLOBAL.getFilterScript()`, `getChangeScript()` or `getOverlayScript()`. The returned `TempScript` contains the approved editor text in `text()` and the associated Java `File` in `file()`, or `null` for a new draft. The editor sends the text in memory. It never reopens the file to run it. `saved()` means that text matches the last snapshot opened or saved in the editor. It cannot detect an external edit on disk.

With **Run with drafts**, the other listed editors use the same `TempScript` format. For example, a filter can read `GLOBAL.getChangeScript().text()`. The bridge compiles only the active script. The active script can still run code it reads. Unshared editors have empty text, a null file and `saved() == false`. The CLI keeps all three empty.

Changing shared text, a file path or the saved state invalidates a pending approval, stops a live map using that snapshot and invalidates its saved total. Sharing lasts for one operation or live map session.

With **Script files**, `GLOBAL.getRecentFilterScripts()`, `getRecentChangeScripts()` and `getRecentOverlayScripts()` each return up to ten Java `File` entries. Use `lastEntry()` for the most recent or `descendingMap().values()` for newest first. New keys are Unix milliseconds, advanced as needed to keep the order. Older entries keep their original sequence numbers. Ordinary approvals and the CLI leave all three lists empty. Opening a script, saving it under a new name or clearing script history invalidates a shared script list.

With **World folders**, `GLOBAL.getRecentWorlds()` returns Java `RecentWorld` entries. Each stores the terrain directory’s parent in `recentWorld()` and the folders known at open time in `dimensionDirectories()`. Even an offline save retains its original list. The most recent entry wins when two opens point to the same terrain folder. The list excludes older entries until you reopen them, along with directory lists that cannot be encoded as Unicode or exceed 1 MiB of JSON. Clearing world history invalidates results and approvals that use it.

Each preset is a Java overlay. `isActive()` reports whether it participates in keyboard rotation. Block lists retain modded identifiers. Saved Path overlays use the [same field and index rules as the map](cli.md#tile-cache-and-image-export). `getRawMin()` and `getRawMax()` return decimal values in the metric’s units. For a bound outside Java’s signed 32-bit range, the corresponding `min()` or `max()` returns `null` and `isValid()` is false. A script can change its own list without changing the editor. Editing the list in the desktop stops a live Groovy map and invalidates earlier totals.

Call `preset.parseValue(data)` to read a saved Path overlay as a Java `int`. Missing fields and out-of-range indices return zero. For example, `region/sections/[0]/Y` reads the first section’s Y coordinate even with the Java 2.9 JAR. One-character names, numeric arrays and escaped field names work in saved paths. Use `preset.setMultiValuesString('region/sections/[0]/Y')` to change a saved Path overlay inside the script. The new path follows the same rules as the map, up to 64 steps and 64 KiB of UTF-8. Check the return value before reading. An invalid path returns `false`, clears the previous path and makes `parseValue` return zero until the next valid path. Changes stay in that script worker.

Use `preset.clone()` to try a different Path without changing the original preset. The clone starts with the same path, display settings and overlay identity. Calling `readCustomJSON` replaces the Path, even when you reuse an existing preset. Keep `rawMultiValues` when saving the JSON. It distinguishes a literal field named `[1]` from array index 1. For older JSON without this field, bracketed numbers are indices.

The dimension list follows Java 2.9’s grouping. Modern Overworld, Nether and End folders come first, then custom dimensions in the editor’s order, then the legacy world root, `DIM-1`, `DIM1` and numbered mod folders such as `DIM7`. Use `WORLD.getWorldDirs()` for the active dimension’s resolved layers. Opening a dimension by itself keeps the list scoped to that folder. CLI scripts see `null` for the list.

The saves folder is the starting directory for the file picker. Use `WORLD.getWorldDirs()` to locate the active world. Changing the saves folder stops a live Groovy map and invalidates earlier totals.

The grid methods report the two switches in **View → Map** even when zoomed out too far to draw the lines. Coordinate styles are `DYNAMIC`, `EDGE` and `GRID`. Hiding labels with the Java shortcut Ctrl+Z sets `showCoordinates()` to false and preserves the style. Choosing Off with K resets the reported style to Java’s default of `DYNAMIC`.

Dynamic Groovy scripts can read the desktop colors without JavaFX. For example, `ConfigProvider.GLOBAL.getChunkSelectionColor().toInt()` returns a signed Java integer with bytes in ARGB order. The same color’s `toString()` returns `0xRRGGBBAA`. The adapter uses the JAR’s four-number `Color` constructor, `setAlphaPercent`, `shade` and `blend`. It also exposes the JAR’s read-only `Color.BLACK`, `Color.DARK_GRAY` and `Color.TRANSPARENT` constants. The CLI keeps the JAR’s default colors.

Dynamic scripts also accept web colors such as `new Color("#369c")`, `new Color("DarkGrey")` and `new Color("rgba(51,102,153,0.8)")`. The headless worker supports the JavaFX 21 names, three-, four-, six- and eight-digit hexadecimal colors, and the `rgb`, `rgba`, `hsl` and `hsla` forms. Alpha comes last in hexadecimal strings. As in JavaFX, `hsl` uses brightness for its third channel.

For JavaFX objects, Java translations, statically compiled color calls and scripts that inspect the full `Color` class, [enable JavaFX graphics](testing.md#images-and-scripts). When JavaFX is available, the worker uses the original constructor. The editor does not install extra modules.

The native Slate background maps to Java’s `BLACK`. Turning off low-detail terrain sets the Java threshold to 64, beyond Java 2.9’s largest tile zoom of 32.

The low-detail color retains the opacity entered in **View → Style**. With `#12345680`, `WORLD.getZoomLevelLODColor().toInt()` returns the ARGB bit pattern `0x80123456`. The saved color is available through `DEFAULT_WORLD` when view defaults exist.

CLI scripts see `--debug`, `--process-threads` and `--write-threads` through `GLOBAL` before the script initializes. Omitted thread counts keep the JAR’s defaults. The debug flag reports whether native timing is enabled and leaves Java’s logger unchanged. CLI filters and edits keep the JAR’s render defaults. For image exports, cave and layer views disable slope and water shading in the script configuration, matching Java 2.9.

### Live map sessions

While **Stop Groovy** appears in the status bar, panning, zooming, adjusting the gradient and refreshing the map can run `get` again. The same session serves **Sum selection** and **Save PNG**. PNG export reads selected terrain. A selection sum also calls `get` at vacant coordinates and where only entities or points of interest exist. To avoid inconsistent results when a tile is revisited, compute each value from its input chunk. An example for worlds with a root-level activity counter follows.

```groovy
import net.querz.mcaselector.io.mca.ChunkData
int get(ChunkData chunk) {
    if (chunk.region() == null) return 0
    return (int) Math.min(2147483647L, chunk.region().getData().getLong('InhabitedTime'))
}
```

Use **Stop Groovy**, **Turn off** or **H** to end the session. The overlay gradient and smoothing can change while the script runs. The script still sees its original `smoothOverlays` value. Changing other settings in the table ends the session because the script may have stored their values when it started. Editing the script, changing metrics, inspecting chunk tags, reloading or changing worlds also ends it. A script error stops the map and shows the error. Cancelling a sum or export during a callback can end the session. Starting another live map requires a fresh approval.

### Command line

Pass the path to the trusted 2.9 jar with `--trusted-groovy-jar` for each command.

```powershell
$jar = 'C:\Tools\mcaselector-2.9.jar'
./mca-selector-cli.exe -m select -w WorldCopy --trusted-groovy-jar $jar --filter-script visits.groovy -o visits.csv
./mca-selector-cli.exe -m change -w WorldCopy -s visits.csv --trusted-groovy-jar $jar --change-script update.groovy -o NewWorld
./mca-selector-cli.exe -m sum -w WorldCopy --trusted-groovy-jar $jar --overlay-type Script --overlay-script count.groovy
```

The CLI option applies only to files passed explicitly with `--filter-script`, `--change-script`, `--overlay-script` or `--script`. Inline queries and fields stay on the native engine. A file extension never enables Groovy. Each file gets its own headless process and binding. The input limit is 64 KiB of UTF-8 per script. The JVM heap limit is 512 MiB. The native operation and edit budgets do not apply.

When you combine a filter and an overlay, the filter must finish successfully before the overlay starts. PNG exports also check the destination and image dimensions before running the overlay. An invalid selection or an existing PNG leaves the overlay script untouched.

Trusted script processes start with a 64 MiB Java heap that can grow to 512 MiB. On compatible JVMs, filters, changes, sums and PNG exports use a fast-start compiler option when the world or selection limits the job to 16,384 chunk positions. The selected chunks can span many regions. For an inverted selection, the editor uses the size of the world because the CSV lists excluded chunks.

For edits that can visit more positions on sparsely populated maps, the editor requests two JVM compiler threads and keeps tiered optimization available. This applies to at most 1,024 regions with at most 16,384 estimated records. The estimate counts every terrain chunk and allows 1,024 records per entity or POI file. Larger jobs and live map overlays use the JVM's compiler defaults. These settings leave script order and the number of file writers unchanged.

The startup options apply when `JAVA_TOOL_OPTIONS`, `JDK_JAVA_OPTIONS` and `_JAVA_OPTIONS` are unset or only configure profile paths, locale, file encoding or JavaFX modules. Use `--module-path="..."` and `--add-modules=javafx.graphics` for JavaFX. Custom VM flags, argument files or unrecognized settings leave initial heap sizing and compilation to your JVM settings. The editor passes your environment through unchanged.

* Groovy filters visit saved regions even if they have only entity or POI files. Selecting within a CSV still visits those records when the generated terrain count is zero. Filters and changes call optional `before()` once, `matchesRegion(int x, int z)` per included region, and `after()` once following successful processing. Check for missing layers, including empty coordinates within the selected regions. Use `boolean filter(ChunkData data)` or `void apply(ChunkData data)`. Only Boolean `true` selects a chunk. A missing return value, a string such as `"true"` or a nonzero number leaves it unselected. The adapter can update existing records, timestamps and compression. Each retained record must be a compound.
* **Removing a single record** in a trusted Groovy `apply` script works in builds after v0.1.0. Call `data.region()?.setData(null)`, `data.entities()?.setData(null)` or `data.poi()?.setData(null)` to omit that layer at the current position in the saved copy. The other layers remain unless your script changes them too. For example, removing terrain alone can leave entities and POI without terrain. The editor omits an empty region file when the last record is removed. Scripts cannot create a missing layer. In v0.1.0, setting the data to `null` stops the job.
* Maps, PNGs and CLI sums without a query or CSV call `int get(ChunkData data)` on generated terrain. In an explicit sum a whole selected region produces 1,024 calls if any of its three files exist. Check each layer for `null` before reading it. With `Integer get(ChunkData data)`, a `null` result counts as zero in the map, exported image and sum. Use a function independent of region order. Overlay scans may request regions in any order.
* Before script initialization, `ConfigProvider.WORLD.getWorldDirs()` points to the input dimension’s resolved terrain, POI and entity folders. This includes custom paths and the source dimension for import filters. Missing sidecar directories return `null`. On Windows, scripts receive ordinary drive paths where possible so Java 21 can compare them with files chosen in the editor. Paths that require the `\\?\` prefix keep it. The jar derives `getWorldUUID()` from the absolute terrain path. These are live input directories. Any direct file writes by the script bypass the editor’s copy and rollback protections.
* Standard script output goes to stderr. The adapter transfers chunks in memory and keeps the output path out of the script binding. The runtime is headless. Scripts that require a running Java desktop, its saved preferences, JavaFX or additional libraries may need changes.
