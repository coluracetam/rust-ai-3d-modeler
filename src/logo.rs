//! The Anima Engine fox. One list of flat facets draws it in the header, on the window and in the
//! manual (`docs/guide/icon.svg`), so the three cannot drift apart.
use egui::{Color32, ColorImage, Pos2, Rect, TextureHandle, TextureOptions, Vec2};

/// The square the facets are drawn on.
const GRID: f32 = 128.0;

/// Colour and corners, back to front. Every facet is convex, which `covers` relies on.
#[rustfmt::skip]
const FACETS: &[(u32, &[[f32; 2]])] = &[
    // Ears.
    (0xf27430, &[[17.0, 3.0], [54.0, 34.0], [12.0, 62.0]]),
    (0xd4561f, &[[111.0, 3.0], [74.0, 34.0], [116.0, 62.0]]),
    (0x3b2763, &[[23.0, 17.0], [45.0, 36.0], [21.0, 54.0]]),
    (0x3b2763, &[[105.0, 17.0], [83.0, 36.0], [107.0, 54.0]]),
    (0x5b3f95, &[[23.0, 17.0], [33.0, 43.0], [21.0, 54.0]]),
    (0x5b3f95, &[[105.0, 17.0], [95.0, 43.0], [107.0, 54.0]]),
    // Head back plate.
    (0xd4561f, &[[12.0, 48.0], [64.0, 34.0], [64.0, 100.0], [26.0, 90.0], [4.0, 76.0]]),
    (0xa83c1c, &[[116.0, 48.0], [64.0, 34.0], [64.0, 100.0], [102.0, 90.0], [124.0, 76.0]]),
    // Forehead.
    (0xffb36b, &[[42.0, 31.0], [64.0, 27.0], [64.0, 62.0], [48.0, 48.0]]),
    (0xff9147, &[[86.0, 31.0], [64.0, 27.0], [64.0, 62.0], [80.0, 48.0]]),
    (0xff9147, &[[42.0, 31.0], [48.0, 48.0], [12.0, 50.0]]),
    (0xf27430, &[[86.0, 31.0], [80.0, 48.0], [116.0, 50.0]]),
    (0xf27430, &[[12.0, 50.0], [48.0, 48.0], [34.0, 72.0], [4.0, 76.0]]),
    (0xd4561f, &[[116.0, 50.0], [80.0, 48.0], [94.0, 72.0], [124.0, 76.0]]),
    (0xff9147, &[[48.0, 48.0], [64.0, 62.0], [64.0, 80.0], [34.0, 72.0]]),
    (0xf27430, &[[80.0, 48.0], [64.0, 62.0], [64.0, 80.0], [94.0, 72.0]]),
    // Cheeks and jaw.
    (0xfff4e4, &[[4.0, 76.0], [30.0, 68.0], [42.0, 108.0], [21.0, 93.0]]),
    (0xecd7e6, &[[124.0, 76.0], [98.0, 68.0], [86.0, 108.0], [107.0, 93.0]]),
    (0xfff4e4, &[[30.0, 70.0], [64.0, 70.0], [64.0, 122.0], [53.0, 118.0], [36.0, 103.7]]),
    (0xecd7e6, &[[98.0, 70.0], [64.0, 70.0], [64.0, 122.0], [75.0, 118.0], [92.0, 103.7]]),
    // Mouth.
    (0x2b0f33, &[[17.0, 68.0], [111.0, 68.0], [105.0, 82.0], [95.0, 95.0], [80.0, 105.0], [64.0, 108.0], [48.0, 105.0], [33.0, 95.0], [23.0, 82.0]]),
    (0xf0607f, &[[47.0, 104.0], [55.0, 98.0], [64.0, 100.0], [64.0, 108.0], [48.0, 105.0]]),
    (0xc9405f, &[[81.0, 104.0], [73.0, 98.0], [64.0, 100.0], [64.0, 108.0], [80.0, 105.0]]),
    // One lower tooth that sticks up.
    (0xd9d3ee, &[[84.0, 103.0], [87.0, 90.0], [94.0, 96.0]]),
    // Upper teeth, left to right; tops hide under the lip.
    (0xfffdf5, &[[24.0, 72.0], [33.0, 77.0], [29.0, 85.0]]),
    (0xfffdf5, &[[34.0, 76.0], [46.0, 81.0], [41.0, 99.0]]),
    (0xd9d3ee, &[[40.0, 79.0], [46.0, 81.0], [41.0, 99.0]]),
    (0xfffdf5, &[[47.0, 80.0], [55.0, 83.0], [55.0, 94.0], [48.0, 92.0]]),
    (0xfffdf5, &[[56.0, 83.0], [64.0, 84.0], [64.0, 96.0], [57.0, 95.0]]),
    (0xffc83d, &[[71.0, 83.0], [80.0, 80.0], [79.0, 92.0], [71.0, 94.0]]),
    (0xffe9a3, &[[71.0, 83.0], [76.0, 81.0], [73.0, 93.5], [71.0, 94.0]]),
    (0xfffdf5, &[[82.0, 81.0], [94.0, 76.0], [87.0, 96.0]]),
    (0xd9d3ee, &[[82.0, 81.0], [88.0, 79.0], [87.0, 96.0]]),
    (0xfffdf5, &[[95.0, 77.0], [104.0, 72.0], [99.0, 85.0]]),
    // Muzzle over the top of the mouth.
    (0xfff4e4, &[[13.0, 64.0], [22.0, 65.0], [64.0, 74.0], [64.0, 87.0], [50.0, 86.0], [36.0, 81.0], [23.0, 73.0]]),
    (0xecd7e6, &[[115.0, 64.0], [106.0, 65.0], [64.0, 74.0], [64.0, 87.0], [78.0, 86.0], [92.0, 81.0], [105.0, 73.0]]),
    (0xfff4e4, &[[17.0, 65.5], [52.0, 60.0], [64.0, 60.0], [64.0, 84.0]]),
    (0xecd7e6, &[[111.0, 65.5], [76.0, 60.0], [64.0, 60.0], [64.0, 84.0]]),
    // Nose.
    (0x241536, &[[54.0, 62.0], [74.0, 62.0], [77.0, 66.0], [64.0, 77.0], [51.0, 66.0]]),
    (0x8f74dc, &[[56.0, 64.0], [67.0, 64.0], [63.0, 67.0], [58.0, 67.0]]),
    // Left eye, winking.
    (0x241536, &[[23.0, 62.0], [26.0, 53.0], [33.0, 49.0], [33.0, 54.5]]),
    (0x241536, &[[33.0, 49.0], [41.0, 53.0], [46.0, 62.0], [33.0, 54.5]]),
    // Right eye, open.
    (0x241536, &[[82.0, 61.0], [85.0, 52.0], [93.0, 47.0], [101.0, 48.0], [104.0, 56.0], [97.0, 63.0], [88.0, 64.0]]),
    (0x241536, &[[97.0, 47.5], [108.0, 44.0], [104.0, 56.0]]),
    (0x68dec1, &[[86.0, 60.0], [88.0, 53.0], [94.0, 50.0], [100.0, 52.0], [100.0, 57.0], [95.0, 61.5], [89.0, 62.0]]),
    (0x241536, &[[91.0, 61.0], [91.0, 53.0], [94.0, 50.5], [97.0, 53.0], [97.0, 59.0], [94.0, 61.5]]),
    (0xffffff, &[[89.0, 56.0], [91.0, 52.5], [94.0, 54.0], [92.0, 57.0]]),
];

fn rgb(color: u32) -> [u8; 3] {
    let [_, r, g, b] = color.to_be_bytes();
    [r, g, b]
}

/// Draws the fox as large as fits in `rect`. It is a picture with one texel per screen pixel:
/// drawn as shapes, egui's soft edges would leave a dark seam between any two facets.
pub fn paint(ui: &egui::Ui, rect: Rect) {
    let ctx = ui.ctx();
    let scale = ctx.pixels_per_point();
    let size = (rect.width().min(rect.height()) * scale).round().max(1.0) as u32;
    let id = egui::Id::new("anima_logo");
    let drawn = ctx.data(|d| d.get_temp::<(u32, TextureHandle)>(id)).filter(|(at, _)| *at == size);
    let (_, texture) = drawn.unwrap_or_else(|| {
        let image = ColorImage::from_rgba_unmultiplied([size as usize; 2], &pixels(size));
        let new = (size, ctx.load_texture("anima_logo", image, TextureOptions::LINEAR));
        ctx.data_mut(|d| d.insert_temp(id, new.clone()));
        new
    });
    let side = Vec2::splat(size as f32 / scale);
    let corner = ((rect.center() - side / 2.0).to_vec2() * scale).round() / scale;
    let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    ui.painter().image(texture.id(), Rect::from_min_size(corner.to_pos2(), side), whole, Color32::WHITE);
}

/// Whether a convex facet covers this point: it lies on the same side of every edge.
fn covers(points: &[[f32; 2]], x: f32, y: f32) -> bool {
    let (mut left, mut right) = (false, false);
    for (a, b) in points.iter().zip(points.iter().cycle().skip(1)) {
        let side = (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
        left |= side < 0.0;
        right |= side > 0.0;
    }
    left != right
}

/// The colour at a point of the grid, or none beside the fox.
fn color_at(x: f32, y: f32) -> Option<[u8; 3]> {
    FACETS.iter().rev().find(|(_, points)| covers(points, x, y)).map(|(color, _)| rgb(*color))
}

/// The fox as `size` × `size` RGBA pixels.
pub fn pixels(size: u32) -> Vec<u8> {
    const SAMPLES: u32 = 4;
    let step = GRID / (size * SAMPLES) as f32;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut hits) = ([0u32; 3], 0);
            for i in 0..SAMPLES * SAMPLES {
                let at = |pixel: u32, sample: u32| ((pixel * SAMPLES + sample) as f32 + 0.5) * step;
                if let Some(color) = color_at(at(x, i % SAMPLES), at(y, i / SAMPLES)) {
                    hits += 1;
                    for (sum, c) in sum.iter_mut().zip(color) {
                        *sum += c as u32;
                    }
                }
            }
            out.extend(sum.map(|c| (c / hits.max(1)) as u8));
            out.push((hits * 255 / (SAMPLES * SAMPLES)) as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg() -> String {
        let mut out = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {GRID} {GRID}\">\n");
        for (color, points) in FACETS {
            let corners: Vec<String> = points.iter().map(|[x, y]| format!("{x} {y}")).collect();
            out += &format!("<path d=\"M{}Z\" fill=\"#{color:06x}\"/>\n", corners.join(" "));
        }
        out + "</svg>\n"
    }

    #[test]
    fn guide_icon_is_the_logo() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/docs/guide/icon.svg");
        if std::env::var_os("UPDATE_GUIDE").is_some() {
            std::fs::write(path, svg()).unwrap();
        }
        assert!(std::fs::read_to_string(path).unwrap() == svg(), "docs/guide/icon.svg is out of date, run: UPDATE_GUIDE=1 cargo test --locked guide");
    }

    #[test]
    fn logo_facets_are_convex() {
        for (color, points) in FACETS {
            let n = points.len();
            let turns: Vec<f32> = (0..n)
                .map(|i| {
                    let [a, b, c] = [points[i], points[(i + 1) % n], points[(i + 2) % n]];
                    (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0])
                })
                .collect();
            assert!(turns.iter().all(|t| *t >= 0.0) || turns.iter().all(|t| *t <= 0.0), "#{color:06x} {points:?}");
        }
    }

    #[test]
    fn a_point_in_line_with_an_edge_is_outside() {
        let square = [[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]];
        assert!(covers(&square, 1.0, 1.0));
        for [x, y] in [[3.0, 0.0], [-1.0, 0.0], [2.0, 3.0], [3.0, 2.0], [0.0, -1.0]] {
            assert!(!covers(&square, x, y), "{x} {y}");
        }
    }

    #[test]
    fn logo_pixels_have_a_clear_background() {
        let icon = pixels(32);
        assert_eq!(icon.len(), 32 * 32 * 4);
        assert_eq!(icon[3], 0, "the corner is clear");
        assert_eq!(icon[(16 * 32 + 16) * 4 + 3], 255, "the nose is solid");
    }
}
