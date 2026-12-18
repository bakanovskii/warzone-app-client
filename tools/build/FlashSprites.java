import com.jpexs.decompiler.flash.SWF;
import com.jpexs.decompiler.flash.exporters.FrameExporter;
import com.jpexs.decompiler.flash.exporters.ImageExporter;
import com.jpexs.decompiler.flash.exporters.modes.ImageExportMode;
import com.jpexs.decompiler.flash.exporters.modes.SpriteExportMode;
import com.jpexs.decompiler.flash.exporters.settings.ImageExportSettings;
import com.jpexs.decompiler.flash.exporters.settings.SpriteExportSettings;
import com.jpexs.decompiler.flash.tags.DefineSpriteTag;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Locale;

// Export complete timelines and their registration points in a single headless JVM.
// Never play the SWF or run ActionScript.
class FlashSprites {
    public static void main(String[] args) throws Exception {
        var frames = new FrameExporter();
        var png = new SpriteExportSettings(SpriteExportMode.PNG, 1, 1);
        try (var bounds = Files.newBufferedWriter(Path.of("bounds.txt"))) {
            for (String arg : args) {
                var file = Path.of(arg);
                var name = file.getFileName().toString();
                var stem = name.substring(0, name.length() - 4);
                SWF swf;
                try (var input = Files.newInputStream(file)) {
                    swf = new SWF(input, false);
                }
                for (var entry : swf.getCharacters(false).entrySet()) {
                    if (!(entry.getValue() instanceof DefineSpriteTag sprite)) continue;
                    int id = entry.getKey();
                    var r = sprite.getRect();
                    bounds.write(String.format(Locale.ROOT, "%s %d %d %s %s %s %s %s%n",
                        name, id, sprite.frameCount, swf.frameRate, r.Xmin / 20.0,
                        r.Ymin / 20.0, r.Xmax / 20.0, r.Ymax / 20.0));
                    var symbol = sprite.getCharacterExportFileName();
                    if (!symbol.matches("[a-zA-Z0-9_]+")) throw new IllegalArgumentException(symbol);
                    // Opponent harvesters only need parked vehicles. The long
                    // production loops are used exclusively by the owning base.
                    if (stem.equals("bs_animations_010_harvester_black")
                            && !(symbol.endsWith("_idle") || symbol.endsWith("_complete"))) continue;
                    var folder = Path.of(sprite.getClassNames().isEmpty() ? stem : "art");
                    Files.createDirectories(folder);
                    frames.exportSpriteFrames(null, folder.toString(), swf, id, null, 0, png, null);
                }
                if (stem.equals("bs_animations_007_cannon_turret")) {
                    new ImageExporter().exportImages(null, "bitmaps", swf.getTags(),
                        new ImageExportSettings(ImageExportMode.PNG), null);
                }
            }
        }
    }
}
