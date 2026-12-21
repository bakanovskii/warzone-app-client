import com.jpexs.decompiler.flash.SWF;
import com.jpexs.decompiler.flash.configuration.Configuration;
import com.jpexs.decompiler.flash.exporters.FrameExporter;
import com.jpexs.decompiler.flash.exporters.modes.SpriteExportMode;
import com.jpexs.decompiler.flash.exporters.settings.SpriteExportSettings;
import com.jpexs.decompiler.flash.tags.DefineSpriteTag;
import com.jpexs.decompiler.flash.tags.base.PlaceObjectTypeTag;
import com.jpexs.decompiler.flash.tags.base.ShapeTag;
import com.jpexs.decompiler.flash.types.FILLSTYLE;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Set;

// Export only the static backgrounds and separate control states from verified sources.
// All edits are in memory. The original symbols keep their scale and button bevels.
class FlashDialogs {
    private static SWF read(String file) throws Exception {
        try (var input = Files.newInputStream(Path.of(file))) {
            var movie = new SWF(input, false);
            // The landscapes are small embedded JPEGs. Avoid nearest-neighbour
            // sampling while rendering the surrounding vector art at 2x.
            for (var character : movie.getCharacters(false).values()) {
                if (!(character instanceof ShapeTag shape)) continue;
                for (var fill : shape.getShapes().fillStyles.fillStyles) {
                    if (fill.fillStyleType == FILLSTYLE.NON_SMOOTHED_CLIPPED_BITMAP) {
                        fill.fillStyleType = FILLSTYLE.CLIPPED_BITMAP;
                    } else if (fill.fillStyleType == FILLSTYLE.NON_SMOOTHED_REPEATING_BITMAP) {
                        fill.fillStyleType = FILLSTYLE.REPEATING_BITMAP;
                    }
                }
            }
            return movie;
        }
    }

    private static void export(SWF swf, int id, String name, int zoom, Integer... staticDepths) throws Exception {
        var sprite = (DefineSpriteTag) swf.getCharacter(id);
        var keep = Set.of(staticDepths);
        for (int i = sprite.getTags().size() - 1; i >= 0; --i) {
            var tag = sprite.getTags().get(i);
            if (tag instanceof PlaceObjectTypeTag place && !keep.contains(place.getDepth())) {
                sprite.removeTag(i);
            }
        }
        sprite.resetTimeline();
        var png = new SpriteExportSettings(SpriteExportMode.PNG, zoom, 2);
        var files = new FrameExporter().exportSpriteFrames(null, name, swf, id, null, 0, png, null);
        if (files.size() != 1) throw new IllegalArgumentException(name);
        Files.move(files.get(0).toPath(), Path.of(name + ".png"));
    }

    public static void main(String[] args) throws Exception {
        // Preserve the logical frames at all scales. Small vector buttons can
        // afford 3x detail without tripling the area of every large panel.
        Configuration.disableBitmapSmoothing.set(false);
        var capacity = read(args[0]);
        // In the FFDec render of ConfirmPartialLoss the inset camouflage
        // mask extends over the right bevel. Centre just the mask inside the
        // 438-point frame, leaving the photograph and the frame untouched.
        var body = (DefineSpriteTag) capacity.getCharacter(22);
        for (var tag : body.getTags()) {
            if (tag instanceof PlaceObjectTypeTag item && item.getDepth() == 5
                    && item.getCharacterId() == 20 && item.getClipDepth() == 9) {
                item.getMatrix().translateX -= 105; // 5.25 points in SWF twips
            }
        }
        body.resetTimeline();
        // ConfirmPartialLoss. Keep the two medallions but leave their
        // resource, amounts and localized controls to the client.
        export(capacity, 56, "capacity_loss", 2, 43, 53, 58, 78, 90, 91, 105);
        export(capacity, 32, "capacity_get", 3, 1);
        export(capacity, 35, "capacity_cancel", 3, 1);
        export(capacity, 47, "capacity_iron", 3, 5);
        export(capacity, 49, "capacity_fuel", 3, 11);
        export(capacity, 62, "storage", 2, 1, 15, 16, 21);
        export(capacity, 68, "house", 2, 1, 15, 16, 21);
        export(capacity, 17, "capacity_ok", 3, 1);
        export(capacity, 9, "close", 3, 7);
        // The three landscapes are the frames of the nested "image" clip (sprite 28).
        // Select the first placement for each export without advancing the other clips.
        var names = new String[]{"speed_oil", "speed_iron", "speed_factory"};
        for (int i = 0; i < names.length; ++i) {
            var speed = read(args[1]);
            var landscape = (DefineSpriteTag) speed.getCharacter(28);
            var first = (PlaceObjectTypeTag) landscape.getTags().get(0);
            first.setCharacterId(23 + 2 * i);
            landscape.resetTimeline();
            // Depths 41 (buildingContainer) and 49 (Pbg_mc) hold the
            // object platform. The other orders use the bare white gradient.
            // Export the richer state first since export removes placements.
            if (i == 2) {
                export(speed, 70, "speed_object", 2, 1, 22, 27, 28, 39, 41, 49, 83);
            }
            export(speed, 70, names[i], 2, 1, 22, 27, 28, 39, 83);
            if (i == 0) {
                export(speed, 61, "speed_buy", 3, 1);
                export(speed, 53, "speed_stop", 3, 1);
                // are_you_sure → buttons. Use the up-state wrappers, not
                // the 78x30 source skins, to preserve their scale-9 bevels.
                export(speed, 17, "speed_panel", 3, 12);
                export(speed, 8, "speed_yes", 3, 1);
                export(speed, 13, "speed_no", 3, 1);
            }
        }
    }
}
