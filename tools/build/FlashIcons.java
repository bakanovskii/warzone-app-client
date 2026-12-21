import com.jpexs.decompiler.flash.SWF;
import com.jpexs.decompiler.flash.exporters.FrameExporter;
import com.jpexs.decompiler.flash.exporters.modes.SpriteExportMode;
import com.jpexs.decompiler.flash.exporters.settings.SpriteExportSettings;
import com.jpexs.decompiler.flash.tags.DefineSpriteTag;
import java.awt.Rectangle;
import java.awt.RenderingHints;
import java.awt.image.BufferedImage;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Locale;
import javax.imageio.ImageIO;

// The mobile export includes padding. FFDec adds different margins for filters
// and shadows, so fit the visible pixels uniformly inside the old silhouette.
class FlashIcons {
    private static Rectangle bounds(BufferedImage image, int minAlpha) throws IOException {
        int left = image.getWidth(), top = image.getHeight(), right = -1, bottom = -1;
        for (int y = 0; y < image.getHeight(); y++) {
            for (int x = 0; x < image.getWidth(); x++) {
                if ((image.getRGB(x, y) >>> 24) <= minAlpha) continue;
                left = Math.min(left, x);
                top = Math.min(top, y);
                right = Math.max(right, x);
                bottom = Math.max(bottom, y);
            }
        }
        if (right < left) throw new IOException("Empty icon");
        return new Rectangle(left, top, right - left + 1, bottom - top + 1);
    }

    private static void write(BufferedImage icon, String[] request) throws IOException {
        var original = ImageIO.read(Path.of(request[1]).toFile());
        var box = bounds(original, 0);
        var out = new BufferedImage(original.getWidth() * 2, original.getHeight() * 2,
                                    BufferedImage.TYPE_INT_ARGB);
        double scale = 2 * Math.min(box.getWidth() / icon.getWidth(), box.getHeight() / icon.getHeight());
        if (scale > 1) throw new IOException("Insufficient vector density for " + request[0]);
        var g = out.createGraphics();
        g.setRenderingHint(RenderingHints.KEY_INTERPOLATION, RenderingHints.VALUE_INTERPOLATION_BICUBIC);
        g.translate(2 * box.getCenterX() - icon.getWidth() * scale / 2,
                    2 * box.getCenterY() - icon.getHeight() * scale / 2);
        g.scale(scale, scale);
        g.drawImage(icon, 0, 0, null);
        g.dispose();
        ImageIO.write(out, "png", Path.of(request[2]).toFile());
    }

    public static void main(String[] args) throws Exception {
        var requests = new HashMap<String, List<String[]>>();
        for (var line : Files.readAllLines(Path.of("icons.tsv"))) {
            var fields = line.split("\t");
            requests.computeIfAbsent(fields[0], k -> new ArrayList<>()).add(fields);
        }
        var frames = new FrameExporter();
        for (var path : args) {
            SWF swf;
            try (var input = Files.newInputStream(Path.of(path))) {
                swf = new SWF(input, false);
            }
            var characters = swf.getCharacters(false);
            for (var entry : characters.entrySet()) {
                if (!(entry.getValue() instanceof DefineSpriteTag sprite)) continue;
                for (String name : sprite.getClassNames()) {
                    var jobs = requests.remove(name.toLowerCase(Locale.ROOT));
                    if (jobs == null) continue;
                    var artwork = sprite;
                    int spriteId = entry.getKey();
                    if (name.equals("bc_gui_002_shop_bookmark_icon_items")) {
                        // The verified 2013 shop links the same plate and bolt (#70)
                        // at depth 8 in all three states of #71. The button below
                        // it is supplied by the mobile layout.
                        if (spriteId != 71 || sprite.frameCount != 3
                                || !(characters.get(70) instanceof DefineSpriteTag icon)) {
                            throw new IOException("Unexpected resource bookmark");
                        }
                        artwork = icon;
                        spriteId = 70;
                    }
                    if (artwork.frameCount != 1) throw new IOException("Animated icon: " + name);
                    int size = 0;
                    for (var job : jobs) {
                        var image = ImageIO.read(Path.of(job[1]).toFile());
                        size = Math.max(size, Math.max(image.getWidth(), image.getHeight()));
                    }
                    var r = artwork.getRect();
                    // Render above the final pixel density, even for small Flash symbols.
                    // Several dialog assets have almost transparent square filter
                    // bounds. Fit to the artwork and allow for the discarded margin.
                    boolean dialog = jobs.get(0).length > 3 && jobs.get(0)[3].equals("dialog");
                    double zoom = (dialog ? 5.0 : 3.0) * size * 20 / Math.max(r.getWidth(), r.getHeight());
                    var png = new SpriteExportSettings(SpriteExportMode.PNG, zoom, 2);
                    var files = frames.exportSpriteFrames(null, "art", swf, spriteId,
                                                          List.of(0), 0, png, null);
                    var image = ImageIO.read(files.get(0));
                    var b = bounds(image, dialog ? 30 : 0);
                    var crop = image.getSubimage(b.x, b.y, b.width, b.height);
                    for (var job : jobs) write(crop, job);
                }
            }
        }
        if (!requests.isEmpty()) throw new IOException("Missing icons: " + requests.keySet());
    }
}
