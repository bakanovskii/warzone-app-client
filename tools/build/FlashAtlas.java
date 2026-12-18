import java.awt.Rectangle;
import java.awt.image.BufferedImage;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Comparator;
import javax.imageio.ImageIO;

// Pack each activity into one texture. Discard transparent margins, keeping the
// per-frame offset from the SWF registration point in the sidecar.
class FlashAtlas {
    record Frame(int number, BufferedImage image, Rectangle crop) {}

    static Rectangle bounds(BufferedImage image, int skip) {
        int left = image.getWidth(), top = image.getHeight(), right = -1, bottom = -1;
        for (int y = skip; y < image.getHeight(); y++) {
            for (int x = 0; x < image.getWidth(); x++) {
                if ((image.getRGB(x, y) >>> 24) == 0) continue;
                left = Math.min(left, x);
                right = Math.max(right, x);
                top = Math.min(top, y);
                bottom = Math.max(bottom, y);
            }
        }
        // Keep the duration of a blank frame.
        return right < 0 ? new Rectangle(0, skip, 1, 1)
            : new Rectangle(left, top, right - left + 1, bottom - top + 1);
    }

    static void pack(Path input, Path output, int count, int step, int skip) throws Exception {
        var frames = new ArrayList<Frame>();
        for (int i = 1; i <= count; i += step) {
            var image = ImageIO.read(input.resolve(i + ".png").toFile());
            frames.add(new Frame(frames.size(), image, bounds(image, skip)));
        }
        frames.sort(Comparator.comparingInt((Frame f) -> f.crop.height).reversed());
        var atlas = new BufferedImage(2048, 2048, BufferedImage.TYPE_INT_ARGB);
        String[] index = new String[frames.size()];
        int x = 1, y = 1, width = 0, bottom = 0;
        for (var frame : frames) {
            var r = frame.crop;
            if (x + r.width >= atlas.getWidth()) {
                x = 1;
                y = bottom + 2;
            }
            if (y + r.height >= atlas.getHeight()) throw new IllegalArgumentException(input.toString());
            int[] pixels = frame.image.getRGB(r.x, r.y, r.width, r.height, null, 0, r.width);
            atlas.setRGB(x, y, r.width, r.height, pixels, 0, r.width);
            index[frame.number] = x+" "+y+" "+r.width+" "+r.height+" "+r.x+" "+r.y;
            width = Math.max(width, x + r.width);
            bottom = Math.max(bottom, y + r.height);
            x += r.width + 2;
        }
        Files.writeString(Path.of(output + ".txt"), String.join("\n", index));
        ImageIO.write(atlas.getSubimage(0, 0, width + 1, bottom + 1), "png",
                      Path.of(output + ".png").toFile());
    }

    public static void main(String[] args) throws Exception {
        ImageIO.setUseCache(false);
        for (int i = 0; i < args.length; i += 5) {
            pack(Path.of(args[i]), Path.of(args[i + 1]), Integer.parseInt(args[i + 2]),
                 Integer.parseInt(args[i + 3]), Integer.parseInt(args[i + 4]));
        }
    }
}
