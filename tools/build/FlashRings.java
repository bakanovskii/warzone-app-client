import com.jpexs.decompiler.flash.SWF;
import com.jpexs.decompiler.flash.exporters.FrameExporter;
import com.jpexs.decompiler.flash.exporters.modes.SpriteExportMode;
import com.jpexs.decompiler.flash.exporters.settings.SpriteExportSettings;
import com.jpexs.decompiler.flash.tags.DefineSpriteTag;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;

// Rasterise the vector artwork once. The client animates the scale of frame 1.
class FlashRings {
    public static void main(String[] args) throws Exception {
        var frames = new FrameExporter();
        for (String arg : args) {
            SWF swf;
            try (var input = Files.newInputStream(Path.of(arg))) {
                swf = new SWF(input, false);
            }
            for (var entry : swf.getCharacters(false).entrySet()) {
                if (!(entry.getValue() instanceof DefineSpriteTag sprite)) continue;
                for (String name : sprite.getClassNames()) {
                    boolean target = name.equals("bc_gui_cursorRoundAttack_base");
                    boolean ring = name.matches("bc_gui_004_selection_objectSelection[1-4]x[1-4]_(green|red|blue)");
                    boolean area = name.matches("bc_gui_004_selection_hitArea_(n|no|o|so|s|sw|w|nw)");
                    boolean border = name.equals("bc_gui_004_selections_territoryExpansionBorders");
                    boolean placement = name.matches("bc_gui_004_editor_(can_exist|can_not_exist_no_anim)");
                    if (!(target || ring || area || border || placement)) continue;
                    int count = border ? 12 : 1;
                    if (sprite.frameCount != (ring ? 60 : count) || (target && entry.getKey() != 85))
                        throw new IllegalArgumentException(name);
                    var settings = new SpriteExportSettings(SpriteExportMode.PNG, target ? 4 : border ? 1 : 2, 1);
                    var files = frames.exportSpriteFrames(null, "rings", swf, entry.getKey(),
                        count == 1 ? List.of(0) : null, 0, settings, null);
                    if (files.size() != count) throw new IllegalArgumentException(name);
                    for (var file : files) {
                        String suffix = count == 1 ? ".png" : "_" + file.getName();
                        Files.move(file.toPath(), Path.of(name + suffix));
                    }
                }
            }
        }
    }
}
