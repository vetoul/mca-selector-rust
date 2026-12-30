// Java 2.9 can drop a one-character final field when it splits a path.
// Use the editor's compiled path. JSON numbers are indices, strings are
// names (including literal "[1]"). The raw text stays available to scripts.
@CompileStatic
final class McaSelectorPath extends PathOverlay {
    private String layer = ''
    private Object[] steps
    private boolean countEntries
    private Object identity = new Object()

    // Overlay.clone() creates a plain PathOverlay with no compiled path.
    // Keep same() symmetric without relying on the JAR's private UUID field.
    @Override
    boolean same(Object other) {
        return other instanceof McaSelectorPath && identity.is(((McaSelectorPath) other).identity)
    }

    @Override
    McaSelectorPath clone() {
        McaSelectorPath copy = new McaSelectorPath()
        copy.identity = identity
        copy.layer = layer
        copy.countEntries = countEntries
        // A recompile replaces this array. Its strings and integers are immutable.
        copy.steps = steps
        copy.setActive(isActive())
        copy.setMinInt(min())
        copy.setMaxInt(max())
        copy.setRawMin(getRawMin())
        copy.setRawMax(getRawMax())
        copy.setMinHue(getMinHue())
        copy.setMaxHue(getMaxHue())
        copy.setRawMultiValues(getRawMultiValues())
        String[] names = multiValues()
        copy.setMultiValues(names == null ? null : Arrays.copyOf(names, names.length))
        return copy
    }

    void install(String raw, String encoded) {
        applyPath(raw, JsonParser.parseString(encoded).getAsJsonObject())
    }

    private void applyPath(String raw, JsonObject spec) {
        layer = spec.get('root').getAsString()
        countEntries = spec.get('size').getAsBoolean()
        JsonArray path = spec.getAsJsonArray('path')
        steps = new Object[path.size()]
        String[] values = new String[steps.length + 1]
        values[0] = layer
        for (int i = 0; i < steps.length; i++) {
            JsonPrimitive part = path.get(i).getAsJsonPrimitive()
            if (part.isNumber()) {
                int index = part.getAsInt()
                steps[i] = Integer.valueOf(index)
                values[i + 1] = '[' + Integer.toString(index) + ']'
            } else {
                steps[i] = part.getAsString()
                values[i + 1] = (String) steps[i]
            }
        }
        if (countEntries) values[steps.length] += '.size'
        setMultiValues(values)
        setRawMultiValues(raw)
    }

    @Override
    int parseValue(ChunkData data) {
        if (steps == null) return 0
        Chunk source = layer == 'region' ? data.region() : layer == 'poi' ? data.poi() : data.entities()
        Tag value = source?.getData()
        for (Object step : steps) {
            if (step instanceof String && value instanceof CompoundTag) {
                value = ((CompoundTag) value).get((String) step)
            } else if (step instanceof Integer && value instanceof CollectionTag) {
                int index = (Integer) step
                CollectionTag items = (CollectionTag) value
                if (index >= items.size()) return 0
                value = (Tag) items.get(index)
            } else {
                return 0
            }
        }
        if (!countEntries) return value instanceof NumberTag ? ((NumberTag) value).asInt() : 0
        if (value instanceof CompoundTag) return ((CompoundTag) value).size()
        return value instanceof CollectionTag ? ((CollectionTag) value).size() : 0
    }

    // A script may replace its own preset during a scan. The pipe can still
    // contain the rest of the current batch, so parse locally using the same
    // grammar and limits as overlay_data::NbtPath. Keep escaped "[1]" a name.
    private static final java.util.regex.Pattern INDEX =
        java.util.regex.Pattern.compile('\\[([0-9]+)\\]')

    private static JsonObject compilePath(String raw) {
        if (raw == null || raw.length() > 65536 || raw.getBytes('UTF-8').length > 65536) return null
        int slash = raw.indexOf('/')
        if (slash < 0) return null
        String root = raw.substring(0, slash)
        if (root != 'region' && root != 'entities' && root != 'poi') return null

        JsonArray parts = new JsonArray()
        boolean size = false
        boolean escaped = false
        StringBuilder field = new StringBuilder()
        for (int i = slash + 1; i <= raw.length(); i++) {
            if (i < raw.length()) {
                char ch = raw.charAt(i)
                if (ch == ('\\' as char)) {
                    if (++i == raw.length()) return null
                    escaped = true
                    field.append(raw.charAt(i))
                    continue
                }
                if (i == raw.length() - 5 && raw.startsWith('.size', i)) {
                    size = true
                    i = raw.length()
                } else if (ch != ('/' as char)) {
                    field.append(ch)
                    continue
                }
            }
            if (field.length() == 0 || parts.size() == 64) return null
            String name = field.toString()
            def index = INDEX.matcher(name)
            if (!escaped && index.matches()) {
                try {
                    parts.add(Integer.valueOf(index.group(1)))
                } catch (NumberFormatException overflow) {
                    return null
                }
            } else {
                parts.add(name)
            }
            field.setLength(0)
            escaped = false
        }
        JsonObject spec = new JsonObject()
        spec.addProperty('root', root)
        spec.addProperty('size', size)
        spec.add('path', parts)
        return spec
    }

    @Override
    boolean setMultiValuesString(String raw) {
        JsonObject spec = compilePath(raw)
        if (spec == null) {
            layer = ''
            countEntries = false
            steps = null
            setMultiValues(new String[0])
            setRawMultiValues(raw)
            return false
        }
        applyPath(raw, spec)
        return true
    }

    private static String node(Object step) {
        return step instanceof Integer ? '[' + step.toString() + ']' : (String) step
    }

    @Override
    String toString() {
        List<String> path = new ArrayList<>()
        if (steps != null) for (Object step : steps) path.add(node(step))
        return 'root: ' + layer + ', path: ' + path + ', size: ' + countEntries
    }

    @Override
    void writeCustomJSON(JsonObject obj) {
        JsonArray path = new JsonArray()
        if (steps != null) for (Object step : steps) path.add(node(step))
        obj.add('path', path)
        obj.addProperty('root', layer)
        obj.addProperty('size', countEntries)
        // OverlayAdapter also writes this property. Include it in standalone
        // snapshots so an escaped field named "[1]" survives the round trip.
        obj.addProperty('rawMultiValues', getRawMultiValues())
    }

    @Override
    void readCustomJSON(JsonObject obj) {
        // A script can reuse the same preset. The inherited reader appends
        // nodes and cannot handle numeric arrays or escaped index-like names.
        setMultiValuesString(null)
        if (obj == null || !obj.has('path') || !obj.get('path').isJsonArray()
                || !obj.has('root') || !obj.get('root').isJsonPrimitive()) return
        JsonArray path = obj.getAsJsonArray('path')
        String root = obj.get('root').getAsString()
        if (path.size() == 0 || path.size() > 64 ||
                (root != 'region' && root != 'poi' && root != 'entities')) return
        def flag = obj.get('size')
        if (flag != null && !flag.isJsonNull() && !flag.isJsonPrimitive()) return
        boolean size = flag != null && flag.isJsonPrimitive() && flag.getAsBoolean()

        // Trust the raw spelling only when it describes these exact nodes.
        // A script may have changed the structured path since serialization.
        def raw = obj.get('rawMultiValues')
        if (raw != null && raw.isJsonPrimitive() && setMultiValuesString(raw.getAsString())) {
            JsonObject check = new JsonObject()
            writeCustomJSON(check)
            if (layer == root && countEntries == size && check.get('path') == path) return
            setMultiValuesString(null)
        }

        // Java 2.9 also writes bare path arrays. Rebuild an unambiguous
        // expression and let the normal parser enforce index and byte limits.
        StringBuilder text = new StringBuilder(root)
        for (int i = 0; i < path.size(); i++) {
            if (!path.get(i).isJsonPrimitive() || !path.get(i).getAsJsonPrimitive().isString()) return
            String name = path.get(i).getAsString()
            if (name.isEmpty() || name.length() + text.length() >= 65536) return
            String field = name.replace('\\', '\\\\').replace('/', '\\/')
            if (!size && i == path.size() - 1 && field.endsWith('.size')) {
                field = field.substring(0, field.length() - 5) + '\\.size'
            }
            text.append('/').append(field)
        }
        if (size) text.append('.size')
        setMultiValuesString(text.toString())
    }
}
