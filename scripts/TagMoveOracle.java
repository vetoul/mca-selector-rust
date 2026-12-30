// Exercise the unmodified Java 2.9 tree on the same in-memory drops as
// numbered_drops_match_java_tree_and_survive_reopening in rust/tests/tags.rs
// and list_insertions_match_java_and_reopen_in_saved_copies in rust/src/tag_drag_tests.rs.
// The package gives this test access to the original editor's tree items.
package net.querz.mcaselector.ui.component;

import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.TimeUnit;
import javafx.application.Platform;
import javafx.scene.control.TreeItem;
import net.querz.nbt.CompoundTag;
import net.querz.nbt.ListTag;
import net.querz.nbt.Tag;

public class TagMoveOracle {
    private static final PrintWriter output = new PrintWriter(System.out, true, StandardCharsets.UTF_8);

    private static NBTTreeView.NBTTreeItem find(TreeItem<NBTTreeView.NamedTag> row, Tag tag) {
        if (row.getValue().getRef() == tag) return (NBTTreeView.NBTTreeItem) row;
        for (var child : row.getChildren()) {
            var match = find(child, tag);
            if (match != null) return match;
        }
        return null;
    }

    private static void verify(String name, int occupied, boolean lift) {
        var root = new CompoundTag();
        var nested = new CompoundTag();
        root.put("box", nested);
        var source = lift ? nested : root;
        var destination = lift ? root : nested;
        var moving = new CompoundTag();
        moving.putInt("marker", 2026);
        source.put(name, moving);
        for (int i = 0; i < occupied; i++) {
            destination.putInt(i == 0 ? name : name + i, 10 + i);
        }
        String sentinel = name + (occupied + 1);
        destination.putInt(sentinel, 700);
        String expected = occupied == 0 ? name : name + occupied;

        var view = new NBTTreeView();
        view.load(root);
        var dst = find(view.getRoot(), destination);
        var src = find(view.getRoot(), moving);
        dst.setExpanded(true);
        dst.moveHere(src, -1);
        if (source.containsKey(name) || destination.get(expected) != moving ||
                destination.getInt(sentinel) != 700 || src.getParent() != dst ||
                moving.getInt("marker") != 2026) {
            throw new AssertionError("wrong destination for " + expected);
        }
        for (int i = 0; i < occupied; i++) {
            if (destination.getInt(i == 0 ? name : name + i) != 10 + i) {
                throw new AssertionError("overwritten original");
            }
        }
        if (occupied > 0 && view.getSelectionModel().getSelectedItem() != src) {
            throw new AssertionError("wrong selected row");
        }
        output.println((lift ? "parent" : "sibling") + " name=" + name +
                " occupied=" + occupied + " moved=" + expected);
    }

    // The tree accepts a gap in the original list. Check both the tree and
    // the saved tag against the final index expected by the Rust editor.
    private static void verifyList(int from, int gap, int destination) {
        var root = new CompoundTag();
        var list = new ListTag();
        var expected = new java.util.ArrayList<Integer>();
        for (int i = 0; i < 64; i++) {
            list.addInt(i);
            expected.add(i);
        }
        root.put("rows", list);
        var view = new NBTTreeView();
        view.load(root);
        var target = find(view.getRoot(), list);
        var source = find(target, list.get(from));
        target.moveHere(source, gap);
        expected.add(destination, expected.remove(from));
        if (list.size() != expected.size() || target.getChildren().size() != expected.size()) {
            throw new AssertionError("list size changed");
        }
        for (int i = 0; i < list.size(); i++) {
            if (list.getInt(i) != expected.get(i) ||
                    target.getChildren().get(i).getValue().getRef() != list.get(i)) {
                throw new AssertionError("unexpected list order at " + i);
            }
        }
        output.println("list from=" + from + " gap=" + gap + " destination=" + destination);
    }

    public static void main(String[] args) throws Exception {
        var done = new CompletableFuture<Void>();
        Platform.startup(() -> {
            try {
                for (var name : new String[]{"opaque", "Key9", "世界", ""}) {
                    for (int occupied : new int[]{0, 1, 2, 9, 100}) {
                        verify(name, occupied, true);
                        verify(name, occupied, false);
                    }
                }
                for (var move : new int[][]{
                        {1, 52, 51}, {1, 53, 52}, {52, 1, 1}, {52, 2, 2},
                        {0, 64, 63}, {63, 0, 0}, {0, 1, 0}, {1, 1, 1}}) {
                    verifyList(move[0], move[1], move[2]);
                }
                Platform.runLater(() -> done.complete(null));
            } catch (Throwable error) {
                done.completeExceptionally(error);
            }
        });
        try {
            done.get(45, TimeUnit.SECONDS);
        } finally {
            Platform.exit();
        }
        output.println("Verified 40 Java NBT tree moves and 8 list insertions without overwrites");
    }
}
