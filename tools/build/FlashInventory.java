import com.jpexs.decompiler.flash.SWF;
import com.jpexs.decompiler.flash.configuration.Configuration;
import com.jpexs.decompiler.flash.exporters.FrameExporter;
import com.jpexs.decompiler.flash.exporters.modes.SpriteExportMode;
import com.jpexs.decompiler.flash.exporters.settings.SpriteExportSettings;
import com.jpexs.decompiler.flash.tags.DefineSpriteTag;
import com.jpexs.decompiler.flash.tags.base.PlaceObjectTypeTag;
import java.awt.image.BufferedImage;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Set;
import javax.imageio.ImageIO;

// The later OK panel uses the shop's bronze frame and three inventory symbols.
// All output is built from the local SWFs. Never bake text, counts or reference shots.
class FlashInventory {
    private static SWF read(String file) throws Exception {
        try (var in = Files.newInputStream(Path.of(file))) {
            return new SWF(in, false);
        }
    }

    private static void retainLayers(SWF swf, int id, Integer... layers) {
        var sprite = (DefineSpriteTag) swf.getCharacter(id);
        var keep = Set.of(layers);
        if (!keep.isEmpty()) {
            for (int i = sprite.getTags().size() - 1; i >= 0; --i) {
                if (sprite.getTags().get(i) instanceof PlaceObjectTypeTag tag && !keep.contains(tag.getDepth()))
                    sprite.removeTag(i);
            }
            sprite.resetTimeline();
        }
    }

    private static void export(SWF swf, int id, String name, Integer... layers) throws Exception {
        retainLayers(swf, id, layers);
        var png = new SpriteExportSettings(SpriteExportMode.PNG, 2, 2);
        var files = new FrameExporter().exportSpriteFrames(null, name, swf, id, null, 0, png, null);
        for (int i = 0; i < files.size(); ++i) {
            var frame = ImageIO.read(files.get(i));
            var suffix = files.size() == 1 ? "" : Integer.toString(i);
            if (name.equals("panel")) {
                // The category strip above the shop grid is 48 points taller.
                // Keep the frame aligned with the inventory grid.
                var compact = new BufferedImage(frame.getWidth(), frame.getHeight() - 96, BufferedImage.TYPE_INT_ARGB);
                var g = compact.createGraphics();
                g.drawImage(frame, 0, 0, null);
                g.setComposite(java.awt.AlphaComposite.Src);
                g.setClip(0, 176, compact.getWidth(), compact.getHeight() - 176);
                g.drawImage(frame, 0, -96, null);
                g.dispose();
                frame = compact;
            }
            ImageIO.write(frame, "PNG", Path.of(name + suffix + ".png").toFile());
        }
    }

    public static void main(String[] args) throws Exception {
        Configuration.disableBitmapSmoothing.set(false);
        var shop = read(args[0]);
        // Keep the close button and disabled page controls separate so a
        // pressed tint never extends into the bronze frame.
        export(shop, 171, "panel", 1, 19);
        export(read(args[0]), 171, "arrows", 35, 43);
        export(read(args[0]), 171, "close", 53);
        export(shop, 64, "tab", 7);
        export(shop, 94, "empty");
        export(shop, 122, "stats", 1, 8, 15, 30);
        export(shop, 23, "deploy", 1);
        // The shop's nested item also has example population and upgrade
        // badges. Inventory renders its own stats and count over icon_bg.
        retainLayers(shop, 130, 1);
        export(shop, 154, "card", 3, 4);
        export(shop, 31, "use", 1);
        var inventory = read(args[1]);
        export(inventory, 8, "army");
        export(inventory, 14, "goods");
        export(inventory, 17, "base");
    }
}
