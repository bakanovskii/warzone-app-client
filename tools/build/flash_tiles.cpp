// Build deterministic, guttered atlases for the 8 by 4 JPEG3 tiles of bg_defaultmap.
#include <algorithm>
#include <array>
#include <cstdint>
#include <cstdio>
#include <fstream>
#include <iostream>
#include <map>
#include <stdexcept>
#include <string>
#include <vector>
#include <jpeglib.h>
#include <png.h>
#include <zlib.h>

namespace {
using Pixel = std::uint32_t;
constexpr int width = 15776, height = 7947;
std::vector<Pixel> backdrop(width *height);

Pixel at(int x, int y) {
    return x < 0 || y < 0 || x >= width || y >= height ? 0 : backdrop[y * width + x];
}

void load(int origin_x, int origin_y, int half_width, int half_height) {
    std::ifstream input("src.bin", std::ios::binary);
    input.exceptions(std::ios::badbit | std::ios::failbit);
    for (int tile = 0; tile < 32; ++tile) {
        // Producer writes four native-endian uint32s, JPEG data and a zlib alpha plane.
        std::array<std::uint32_t, 4> header;
        input.read(reinterpret_cast<char *>(header.data()), sizeof(header));
        auto [x, y, jpeg, alpha] = header;
        std::vector<unsigned char> data(std::size_t(jpeg) + alpha);
        input.read(reinterpret_cast<char *>(data.data()), data.size());

        jpeg_decompress_struct image{};
        jpeg_error_mgr errors{};
        image.err = jpeg_std_error(&errors);
        jpeg_create_decompress(&image);
        jpeg_mem_src(&image, data.data(), jpeg);
        jpeg_read_header(&image, true);
        image.out_color_space = JCS_EXT_RGBA;
        auto w = image.image_width, h = image.image_height;
        if (w > 2000 || h > 2000 || x > width - w || y > height - h)
            throw std::runtime_error("Invalid map image dimensions");
        jpeg_start_decompress(&image);
        uLongf n = w * h;
        std::vector<unsigned char> mask(n);
        if (uncompress(mask.data(), &n, data.data() + jpeg, alpha) != Z_OK || n != w * h)
            throw std::runtime_error("Invalid alpha plane");
        for (unsigned j = 0; j < h; ++j) {
            auto row = reinterpret_cast<JSAMPROW>(&backdrop[(y + j) * width + x]);
            jpeg_read_scanlines(&image, &row, 1);
            for (unsigned i = 0; i < w; ++i) {
                unsigned char a = mask[j * w + i];
                row[4 * i + 3] = a;
                if (!a)
                    std::fill_n(row + 4 * i, 3, 0);
            }
        }
        jpeg_finish_decompress(&image);
        jpeg_destroy_decompress(&image);
    }
    std::string water;
    std::ifstream("mask") >> water;
    if (water.size() != 10000)
        throw std::runtime_error("Invalid grid");
    for (int x = 0; x < 100; x++)
        for (int y = 0; y < 100; y++) {
            auto pixel = at(origin_x + half_width * (x - y), origin_y + half_height * (x + y));
            const auto *rgba = reinterpret_cast<unsigned char *>(&pixel);
            if (rgba[3] < 128 || (rgba[0] < 65) != (water[x * 100 + y] == '1'))
                throw std::runtime_error("Flash map is misaligned with the water grid");
        }
}
struct Block {
    int x, y;
};
using Key = std::vector<Pixel>;
} // namespace
int main(int argc, char **argv) try {
    if (argc != 5)
        throw std::runtime_error("Expected PC map origin and half-tile dimensions");
    const int origin_x = std::stoi(argv[1]), origin_y = std::stoi(argv[2]);
    const int half_width = std::stoi(argv[3]), half_height = std::stoi(argv[4]);
    if (half_width <= 0 || half_height <= 0)
        throw std::runtime_error("Invalid PC half-tile dimensions");
    load(origin_x, origin_y, half_width, half_height);
    const double slope = static_cast<double>(half_height) / half_width;
    // The mobile fog sprites overlap along four diagonals. Exclude only the
    // outside part of the PC backdrop, keeping the cut inside the opaque band.
    for (int y = 0; y < height; y++)
        for (int x = 0; x < width; x++) {
            double a = y - origin_y + 80.064516 + (x - origin_x) * slope;
            double b = y - origin_y + 11.935484 - (x - origin_x) * slope;
            if (a < 930 || a > 6180 || b < 487 || b > 5320)
                backdrop[y * width + x] = 0;
        }
    std::ofstream index("index.tsv");
    index.exceptions(std::ios::badbit | std::ios::failbit);
    int page = 0;
    std::vector<Block> work;
    for (int y = 0; y < height; y += 128)
        for (int x = 0; x < width; x += 128)
            work.push_back({x, y});
    for (int size : {128, 64, 32}) {
        int pitch = size + 2, cols = 1024 / pitch, cap = cols * cols;
        std::map<Key, std::vector<Block>> groups;
        for (auto b : work) {
            Key key(pitch * pitch);
            bool any = false;
            for (int j = -1; j <= size; j++)
                for (int i = -1; i <= size; i++) {
                    Pixel p = at(b.x + i, b.y + j);
                    if (p && i >= 0 && i < size && j >= 0 && j < size)
                        any = true;
                    key[(j + 1) * pitch + i + 1] = p;
                }
            if (any)
                groups[std::move(key)].push_back(b);
        }
        work.clear();
        std::vector<Pixel> atlas(cap * pitch * pitch);
        int slot = 0;
        auto save = [&] {
            if (!slot)
                return;
            png_image img{};
            img.version = PNG_IMAGE_VERSION;
            img.width = cols * pitch;
            img.height = ((slot + cols - 1) / cols) * pitch;
            img.format = PNG_FORMAT_RGBA;
            std::string path = "page" + std::to_string(page) + ".png";
            if (!png_image_write_to_file(&img, path.c_str(), 0, atlas.data(), 0, nullptr))
                throw std::runtime_error(img.message);
            page++;
            slot = 0;
            std::fill(atlas.begin(), atlas.end(), 0);
        };
        for (auto &[data, blocks] : groups) {
            if (size > 32 && blocks.size() < (size == 128 ? 12u : 5u)) {
                for (auto b : blocks)
                    for (int i : {0, size / 2})
                        for (int j : {0, size / 2})
                            work.push_back({b.x + i, b.y + j});
                continue;
            }
            int x = slot % cols * pitch, y = slot / cols * pitch;
            for (int r = 0; r < pitch; r++)
                std::copy_n(&data[r * pitch], pitch, &atlas[(y + r) * cols * pitch + x]);
            for (auto b : blocks) {
                index << page << " " << x + 1 << " " << y + 1 << " " << size << " " << b.x << " "
                      << b.y << "\n";
            }
            slot++;
            if (slot == cap)
                save();
        }
        save();
    }
} catch (const std::exception &e) {
    std::cerr << e.what() << "\n";
    return 1;
}
