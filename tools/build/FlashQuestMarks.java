import com.jpexs.decompiler.flash.SWF;
import com.jpexs.decompiler.flash.exporters.FrameExporter;
import com.jpexs.decompiler.flash.exporters.modes.SpriteExportMode;
import com.jpexs.decompiler.flash.exporters.settings.SpriteExportSettings;
import com.jpexs.decompiler.flash.tags.DefineSpriteTag;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Locale;

// Render quest clips and map hints at 3x without changing their Flash registration.
class FlashQuestMarks {
    public static void main(String[] args) throws Exception {
        var path = Path.of(args[0]);
        SWF swf;
        try (var input = Files.newInputStream(path)) {
            swf = new SWF(input, false);
        }
        var frames = new FrameExporter();
        var png = new SpriteExportSettings(SpriteExportMode.PNG, 3, 1);
        // Legacy clip 77 supplies the letters. The green background is
        // frame one of the nested "bg" clip in the same verified library.
        if (path.endsWith("bc_gui_icons_000_main_legacy.swf")) {
            // The same library supplies full and small energy cans, clips 66 and 153.
            for (int id : new int[]{77, 87, 66, 153})
                frames.exportSpriteFrames(null, "art", swf, id,
                    java.util.List.of(0), 0, png, null);
            return;
        }
        try (var bounds = Files.newBufferedWriter(Path.of("bounds.txt"))) {
            for (var entry : swf.getCharacters(false).entrySet()) {
                if (!(entry.getValue() instanceof DefineSpriteTag sprite)) continue;
                if (sprite.getClassNames().stream().noneMatch(n ->
                    n.matches("bc_gui_icons_002_quest_markup_quests_(progress_animation|v_icon_animation_v2)") ||
                    n.matches("bc_gui_012_(progress_animation|quests_V_icon_animation_v2)") ||
                    n.matches("bc_gui_icons_000_main_(busy|unit_complete|hint_(heal|oil|metal_iron|repair|research|revenue)_animation)"))) continue;
                var r = sprite.getRect();
                bounds.write(String.format(Locale.ROOT, "%s %d %d %s %s %s%n",
                    path.getFileName(), entry.getKey(), sprite.frameCount, swf.frameRate,
                    r.Xmin / 20.0, r.Ymin / 20.0));
                // Frames 1 and 50 have the same translation. FFDec advances
                // the two-frame "bg" child to green and red respectively.
                var mapHint = path.endsWith("bc_gui_icons_000_main.swf");
                frames.exportSpriteFrames(null, "art", swf, entry.getKey(),
                    mapHint ? java.util.List.of(0, 49) : null, 0, png, null);
            }
        }
    }
}
