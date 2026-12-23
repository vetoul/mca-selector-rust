// Compare name matching and menu filters against the Java 2.9 structure registry.
import com.google.gson.JsonParser;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.TreeSet;
import net.querz.mcaselector.config.ConfigProvider;
import net.querz.mcaselector.version.mapping.registry.StructureRegistry;

public final class StructureOracle {
    private static String key(String name) {
        return name.chars().anyMatch(Character::isUpperCase) ? name : "minecraft:" + name;
    }

    public static void main(String[] args) {
        int code = 1;
        try {
            System.setProperty("logDir", Path.of(".").toAbsolutePath().toString());
            var names = new TreeSet<String>();
            try (var reader = new InputStreamReader(StructureRegistry.class.getResourceAsStream(
                    "/mapping/registry/structures.json"), StandardCharsets.UTF_8)) {
                for (var value : JsonParser.parseReader(reader).getAsJsonArray()) {
                    var group = value.getAsJsonObject();
                    names.add(key(group.get("name").getAsString()));
                    if (group.has("alt")) {
                        for (var alt : group.getAsJsonArray("alt")) names.add(key(alt.getAsString()));
                    }
                }
            }
            names.add("mod:shipwreck");
            var groups = new ArrayList<String>();
            StructureRegistry.forEachDisplayName((label, icon) -> groups.add(icon.id()));
            System.out.println("GROUPS " + String.join(" ", groups));
            var enabled = ConfigProvider.GLOBAL.getStructureIcons();
            for (String name : names) {
                var states = new StringBuilder();
                for (boolean base : new boolean[]{true, false}) {
                    for (String group : groups) enabled.put(group, base);
                    // Check the whole menu, then flip just one switch at a time.
                    states.append(StructureRegistry.getIcon(name, 0.125f) != null ? '1' : '0');
                    for (String group : groups) {
                        enabled.put(group, !base);
                        states.append(StructureRegistry.getIcon(name, 0.125f) != null ? '1' : '0');
                        enabled.put(group, base);
                    }
                }
                System.out.println("ICON " + name + " " + states);
            }
            // Icon parents are not aliases for filtering or removing references.
            var spellings = new TreeSet<>(names);
            for (String name : names) {
                if (name.startsWith("minecraft:")) spellings.add(name.substring(10));
            }
            spellings.addAll(java.util.List.of("Village", "VILLAGE", "minecraft:Village",
                    "Tower", "tower", "minecraft:tower", "mod:Tower", "mod:tower", "mod:TOWER"));
            for (String name : spellings) {
                var matches = new TreeSet<>(StructureRegistry.getAlts(name));
                System.out.println("ALIASES " + name + " " + String.join(" ", matches));
            }
            code = 0;
        } catch (Throwable error) {
            error.printStackTrace();
        }
        System.exit(code);
    }
}
