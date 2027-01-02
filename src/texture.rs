//! Image layers on parts: a title on a book spine, a label, a sign, a painting. A layer is an
//! image projected straight onto the part from a rectangle in its local space, so it needs no
//! UV unwrap, survives mesh edits and costs no triangles. The viewport shader, the texture
//! baker and the tests all evaluate a layer the same way (`TextureLayer::sample`).
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// Layers per part. The viewport shader has this many slots.
pub const MAX_LAYERS: usize = 16;
/// Longest side of a layer image, in pixels.
pub const MAX_IMAGE_SIDE: u32 = 2048;

/// Straight-alpha sRGB pixels, row by row from the top.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl TextureImage {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, String> {
        if width == 0 || height == 0 || width > MAX_IMAGE_SIDE || height > MAX_IMAGE_SIDE {
            return Err(format!("Images must be between 1 and {MAX_IMAGE_SIDE} pixels on each side"));
        }
        if rgba.len() != (width * height * 4) as usize {
            return Err("Image data does not match its size".into());
        }
        Ok(Self { width, height, rgba })
    }

    /// Reads a PNG file, shrinking it to `MAX_IMAGE_SIDE` if it is larger.
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let reader = image::ImageReader::open(path)
            .map_err(|e| format!("Could not read {} as a PNG image: {e}", path.display()))?
            .with_guessed_format()
            .map_err(|e| format!("Could not read {} as a PNG image: {e}", path.display()))?;
        let (w, h) = reader
            .into_dimensions()
            .map_err(|e| format!("Could not read {} as a PNG image: {e}", path.display()))?;
        const MAX_LOAD_SIDE: u32 = 16384;
        const MAX_LOAD_PIXELS: u64 = 8192 * 8192;
        if w == 0 || h == 0 || w > MAX_LOAD_SIDE || h > MAX_LOAD_SIDE || (w as u64) * (h as u64) > MAX_LOAD_PIXELS {
            return Err(format!(
                "Image {} ({w}x{h}) is too large to load (at most {MAX_LOAD_SIDE}px per side and as many pixels as 8192x8192)",
                path.display()
            ));
        }
        let image = image::open(path).map_err(|e| format!("Could not read {} as a PNG image: {e}", path.display()))?;
        let image = if image.width().max(image.height()) > MAX_IMAGE_SIDE {
            image.thumbnail(MAX_IMAGE_SIDE, MAX_IMAGE_SIDE)
        } else {
            image
        };
        let rgba = image.into_rgba8();
        Self::new(rgba.width(), rgba.height(), rgba.into_raw())
    }

    pub fn to_png(&self) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        image::write_buffer_with_format(
            &mut std::io::Cursor::new(&mut bytes),
            &self.rgba,
            self.width,
            self.height,
            image::ExtendedColorType::Rgba8,
            image::ImageFormat::Png,
        )
        .map_err(|e| e.to_string())?;
        Ok(bytes)
    }

    pub fn from_png(bytes: &[u8]) -> Result<Self, String> {
        let reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
        let (w, h) = reader.into_dimensions().map_err(|e| e.to_string())?;
        if w == 0 || h == 0 || w > MAX_IMAGE_SIDE || h > MAX_IMAGE_SIDE {
            return Err(format!("Images must be between 1 and {MAX_IMAGE_SIDE} pixels on each side"));
        }
        let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(MAX_IMAGE_SIDE);
        limits.max_image_height = Some(MAX_IMAGE_SIDE);
        reader.limits(limits);
        let rgba = reader.decode().map_err(|e| e.to_string())?.into_rgba8();
        Self::new(rgba.width(), rgba.height(), rgba.into_raw())
    }

    /// Stable 128-bit content hash (32 lowercase hex chars) over dimensions and RGBA pixels.
    pub fn content_hash(&self) -> String {
        const OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
        const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
        let mut h = OFFSET;
        for b in self.width.to_le_bytes().into_iter().chain(self.height.to_le_bytes()) {
            h ^= b as u128;
            h = h.wrapping_mul(PRIME);
        }
        for &b in &self.rgba {
            h ^= b as u128;
            h = h.wrapping_mul(PRIME);
        }
        format!("{h:032x}")
    }

    /// Bilinear sample at `u`, `v` in 0..1 (0, 0 = top-left): linear RGB and alpha.
    pub fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        let x = (u * self.width as f32 - 0.5).clamp(0.0, self.width as f32 - 1.0);
        let y = (v * self.height as f32 - 0.5).clamp(0.0, self.height as f32 - 1.0);
        let (x0, y0) = (x.floor() as u32, y.floor() as u32);
        let (x1, y1) = ((x0 + 1).min(self.width - 1), (y0 + 1).min(self.height - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let texel = |px: u32, py: u32| {
            let i = ((py * self.width + px) * 4) as usize;
            [
                srgb_to_linear(self.rgba[i]),
                srgb_to_linear(self.rgba[i + 1]),
                srgb_to_linear(self.rgba[i + 2]),
                self.rgba[i + 3] as f32 / 255.0,
            ]
        };
        let (a, b, c, d) = (texel(x0, y0), texel(x1, y0), texel(x0, y1), texel(x1, y1));
        [0, 1, 2, 3].map(|k| {
            (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy
        })
    }
}

pub fn srgb_to_linear(value: u8) -> f32 {
    let c = value as f32 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn linear_to_srgb8(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

#[derive(Default)]
struct SerializePool {
    /// Content hash -> `"png:<base64>"`, ordered deterministically for stable file output.
    images: BTreeMap<String, String>,
    /// Pointer identity cache so repeated `Arc<TextureImage>` avoids re-hashing pixels.
    by_ptr: HashMap<(usize, u32, u32), String>,
}

thread_local! {
    static SERIALIZE_POOL: RefCell<Option<SerializePool>> = const { RefCell::new(None) };
    static DESERIALIZE_POOL: RefCell<Option<HashMap<String, Arc<TextureImage>>>> = const { RefCell::new(None) };
}

struct SerializePoolGuard(Option<SerializePool>);

impl SerializePoolGuard {
    fn enter() -> Self {
        let prev = SERIALIZE_POOL.with(|slot| slot.borrow_mut().replace(SerializePool::default()));
        Self(prev)
    }

    fn finish(mut self) -> BTreeMap<String, String> {
        let current = SERIALIZE_POOL.with(|slot| {
            let prev = self.0.take();
            std::mem::replace(&mut *slot.borrow_mut(), prev)
        });
        current.map(|p| p.images).unwrap_or_default()
    }
}

impl Drop for SerializePoolGuard {
    fn drop(&mut self) {
        if let Some(prev) = self.0.take() {
            SERIALIZE_POOL.with(|slot| *slot.borrow_mut() = Some(prev));
        } else {
            SERIALIZE_POOL.with(|slot| {
                // Only clear if finish() did not already restore `None`.
                let _ = slot.borrow_mut().take();
            });
        }
    }
}

struct DeserializePoolGuard(Option<HashMap<String, Arc<TextureImage>>>);

impl DeserializePoolGuard {
    fn enter(pool: HashMap<String, Arc<TextureImage>>) -> Self {
        let prev = DESERIALIZE_POOL.with(|slot| slot.borrow_mut().replace(pool));
        Self(prev)
    }
}

impl Drop for DeserializePoolGuard {
    fn drop(&mut self) {
        let prev = self.0.take();
        DESERIALIZE_POOL.with(|slot| *slot.borrow_mut() = prev);
    }
}

fn encode_png_data_uri(image: &TextureImage) -> Result<String, String> {
    use base64::Engine;
    let png = image.to_png()?;
    Ok(format!("png:{}", base64::engine::general_purpose::STANDARD.encode(png)))
}

fn decode_png_data_uri(text: &str) -> Result<TextureImage, String> {
    use base64::Engine;
    let data = text.strip_prefix("png:").ok_or_else(|| "expected a png: image".to_string())?;
    let png = base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| e.to_string())?;
    TextureImage::from_png(&png)
}

/// Serialize a JSON object while deduplicating `TextureLayer` images into a top-level
/// `"image_pool"` map referenced via `"ref:<hash>"`.
pub fn to_vec_pooled<T: Serialize>(value: &T) -> Result<Vec<u8>, String> {
    let guard = SerializePoolGuard::enter();
    let result = serde_json::to_vec(value).map_err(|e| e.to_string());
    let pool = guard.finish();
    let mut bytes = result?;
    if !pool.is_empty() && bytes.last() == Some(&b'}') {
        bytes.pop();
        if bytes.last() != Some(&b'{') {
            bytes.push(b',');
        }
        bytes.extend_from_slice(b"\"image_pool\":");
        serde_json::to_writer(&mut bytes, &pool).map_err(|e| e.to_string())?;
        bytes.push(b'}');
    }
    Ok(bytes)
}

#[derive(Deserialize)]
struct ImagePoolHeader {
    #[serde(default)]
    image_pool: BTreeMap<String, String>,
}

/// Deserialize a JSON value supporting both pooled `"image_pool"` / `"ref:<hash>"` entries
/// (sharing `Arc<TextureImage>` across references) and legacy inline `"png:<base64>"` layers.
pub fn from_slice_pooled<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    let has_pool = bytes.windows(12).any(|w| w == b"\"image_pool\"");
    if !has_pool {
        return serde_json::from_slice(bytes).map_err(|e| e.to_string());
    }
    let header: ImagePoolHeader = match serde_json::from_slice(bytes) {
        Ok(h) => h,
        Err(_) => return serde_json::from_slice(bytes).map_err(|e| e.to_string()),
    };
    if header.image_pool.is_empty() {
        return serde_json::from_slice(bytes).map_err(|e| e.to_string());
    }
    let mut decoded = HashMap::with_capacity(header.image_pool.len());
    for (hash, encoded) in header.image_pool {
        let img = decode_png_data_uri(&encoded)
            .map_err(|e| format!("Invalid image_pool entry '{hash}': {e}"))?;
        decoded.insert(hash, Arc::new(img));
    }
    let _guard = DeserializePoolGuard::enter(decoded);
    serde_json::from_slice(bytes).map_err(|e| e.to_string())
}

/// Stored in project and asset files as `"ref:<hash>"` (when pooled) or inline `"png:<base64>"`.
mod png_text {
    use super::{DESERIALIZE_POOL, SERIALIZE_POOL, TextureImage, decode_png_data_uri, encode_png_data_uri};
    use serde::{Deserialize, Deserializer, Serializer};
    use std::sync::Arc;

    pub fn serialize<S: Serializer>(image: &Arc<TextureImage>, s: S) -> Result<S::Ok, S::Error> {
        let pooled = SERIALIZE_POOL.with(|slot| -> Result<Option<String>, String> {
            let mut borrow = slot.borrow_mut();
            let Some(pool) = borrow.as_mut() else {
                return Ok(None);
            };
            let ptr_key = (Arc::as_ptr(image) as usize, image.width, image.height);
            let hash = if let Some(existing) = pool.by_ptr.get(&ptr_key) {
                existing.clone()
            } else {
                let h = image.content_hash();
                pool.by_ptr.insert(ptr_key, h.clone());
                h
            };
            if !pool.images.contains_key(&hash) {
                let encoded = encode_png_data_uri(image)?;
                pool.images.insert(hash.clone(), encoded);
            }
            Ok(Some(format!("ref:{hash}")))
        }).map_err(serde::ser::Error::custom)?;
        if let Some(reference) = pooled {
            s.serialize_str(&reference)
        } else {
            let encoded = encode_png_data_uri(image).map_err(serde::ser::Error::custom)?;
            s.serialize_str(&encoded)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<TextureImage>, D::Error> {
        let text = String::deserialize(d)?;
        if let Some(hash) = text.strip_prefix("ref:") {
            let found = DESERIALIZE_POOL.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .and_then(|pool| pool.get(hash).map(Arc::clone))
            });
            return found.ok_or_else(|| {
                serde::de::Error::custom(format!("Unknown image_pool reference: {hash}"))
            });
        }
        decode_png_data_uri(&text).map(Arc::new).map_err(serde::de::Error::custom)
    }
}

/// An image projected onto a part. The image's top-left corner sits at `origin` (part-local
/// space), its top edge runs along `u_axis` and its left edge along `v_axis`; both vectors
/// carry the image's size. It lands on faces that look back along the projection (outward
/// normal `v_axis x u_axis`) and lie within `depth` of the image plane.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TextureLayer {
    pub name: String,
    #[serde(with = "png_text")]
    pub image: Arc<TextureImage>,
    pub origin: Vec3,
    pub u_axis: Vec3,
    pub v_axis: Vec3,
    pub depth: f32,
    pub opacity: f32,
}

/// How squarely a face must look at the image to receive it (cosine of the angle).
pub const FACING: f32 = 0.3;

impl TextureLayer {
    pub fn normal(&self) -> Vec3 {
        self.v_axis.cross(self.u_axis).normalize_or_zero()
    }

    /// Vector dot products with these axes recover the image coordinates.
    pub fn projection_axes(&self, normal: Vec3) -> (Vec3, Vec3) {
        let u = normal.cross(self.v_axis);
        let v = self.u_axis.cross(normal);
        (u / u.dot(self.u_axis), v / v.dot(self.v_axis))
    }

    pub fn validate(&self) -> Result<(), String> {
        let finite = self.origin.is_finite() && self.u_axis.is_finite() && self.v_axis.is_finite();
        let normal = self.normal();
        let (u, v) = self.projection_axes(normal);
        if !finite || self.u_axis.length() < 1e-6 || self.v_axis.length() < 1e-6
            || normal == Vec3::ZERO || !u.is_finite() || !v.is_finite()
        {
            return Err(format!("Texture layer '{}' has no usable rectangle", self.name));
        }
        if !(self.depth.is_finite() && self.depth > 0.0 && self.opacity.is_finite()) {
            return Err(format!("Texture layer '{}' has an invalid depth or opacity", self.name));
        }
        let image = &self.image;
        if image.width == 0
            || image.height == 0
            || image.width.max(image.height) > MAX_IMAGE_SIDE
            || image.rgba.len() != (image.width * image.height * 4) as usize
        {
            return Err(format!("Texture layer '{}' has an invalid image", self.name));
        }
        Ok(())
    }

    /// Image coordinates of a local point, when the layer covers it on a face with `normal`.
    pub fn uv(&self, point: Vec3, normal: Vec3) -> Option<(f32, f32)> {
        let towards = self.normal();
        let offset = point - self.origin;
        if normal.dot(towards) < FACING || offset.dot(towards).abs() > self.depth {
            return None;
        }
        let (u_axis, v_axis) = self.projection_axes(towards);
        let u = offset.dot(u_axis);
        let v = offset.dot(v_axis);
        ((0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v)).then_some((u, v))
    }

    /// Linear RGB and coverage (alpha times opacity) at a local point, if the layer is there.
    pub fn sample(&self, point: Vec3, normal: Vec3) -> Option<[f32; 4]> {
        let (u, v) = self.uv(point, normal)?;
        let [r, g, b, a] = self.image.sample(u, v);
        Some([r, g, b, a * self.opacity.clamp(0.0, 1.0)])
    }

    /// The layer on a copy of the part whose mesh was moved by `m`. On a mirrored copy the image
    /// moves to the other side but is not reversed, so text can still be read.
    pub fn moved(&self, m: Mat4) -> Self {
        let mut layer = self.clone();
        layer.origin = m.transform_point3(self.origin);
        layer.u_axis = m.transform_vector3(self.u_axis);
        layer.v_axis = m.transform_vector3(self.v_axis);
        if m.determinant() < 0.0 {
            layer.origin += layer.u_axis;
            layer.u_axis = -layer.u_axis;
        }
        layer.depth = m.transform_vector3(self.normal() * self.depth).dot(layer.normal()).abs();
        layer
    }

    /// Whether both layers cover the same rectangle.
    pub fn same_place(&self, other: &Self) -> bool {
        let size = self.u_axis.length().max(self.v_axis.length());
        [(self.origin, other.origin), (self.u_axis, other.u_axis), (self.v_axis, other.v_axis)]
            .iter()
            .all(|(a, b)| a.distance(*b) < 1e-3 * size)
    }

    /// Length of one image pixel on the surface, in local units.
    pub fn texel_size(&self) -> f32 {
        (self.u_axis.length() / self.image.width as f32).min(self.v_axis.length() / self.image.height as f32)
    }
}

/// The colour of a surface point once every layer is laid over `base`, first layer lowest.
pub fn apply_layers(layers: &[TextureLayer], base: [f32; 3], point: Vec3, normal: Vec3) -> [f32; 3] {
    layers.iter().fold(base, |color, layer| match layer.sample(point, normal) {
        Some([r, g, b, a]) => [
            color[0] + (r - color[0]) * a,
            color[1] + (g - color[1]) * a,
            color[2] + (b - color[2]) * a,
        ],
        None => color,
    })
}

// ---------------------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------------------

pub struct TextStyle {
    /// Linear RGB of the letters.
    pub color: [f32; 3],
    /// Linear RGB behind the letters; `None` leaves it transparent so the part shows through.
    pub background: Option<[f32; 3]>,
    pub bold: bool,
    /// Empty border as a fraction of the shorter image side.
    pub padding: f32,
}

/// Draws `text` as large as fits a `width` x `height` image, centred. `\n` starts a new line.
pub fn render_text(text: &str, width: u32, height: u32, style: &TextStyle) -> Result<TextureImage, String> {
    use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
    // Tabs and other wide spaces are drawn as a space, and signs that only join letters not at all.
    // Neither are other invisible signs that come along with copied text, such as word joiners.
    let joins = |c: char| {
        matches!(c, '\u{AD}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}'
            | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{E0000}'..='\u{E0FFF}')
    };
    let plain = |line: &str| -> String {
        line.trim().chars().filter(|&c| !joins(c)).map(|c| if c.is_whitespace() { ' ' } else { c }).collect()
    };
    let lines: Vec<String> = text.lines().map(plain).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() {
        return Err("The text is empty".into());
    }
    if width == 0 || height == 0 || width > MAX_IMAGE_SIDE || height > MAX_IMAGE_SIDE {
        return Err(format!("Images must be between 1 and {MAX_IMAGE_SIDE} pixels on each side"));
    }
    let pixels = (width as usize) * (height as usize);
    let image = TextureImage::new(width, height, vec![0; pixels * 4])?;
    let font_bytes: &[u8] = if style.bold {
        include_bytes!("../assets/fonts/FiraSans-SemiBold.ttf")
    } else {
        include_bytes!("../assets/fonts/FiraSans-Regular.ttf")
    };
    let font = FontRef::try_from_slice(font_bytes).map_err(|e| e.to_string())?;
    // The font draws a box with a question mark for these.
    let mut unknown: Vec<char> = lines.iter().flat_map(|l| l.chars()).filter(|&c| font.glyph_id(c).0 == 0).collect();
    unknown.sort_unstable();
    unknown.dedup();
    if !unknown.is_empty() {
        let listed: Vec<String> = unknown.iter().take(10).map(|c| format!("'{}'", c.escape_debug())).collect();
        let more = if unknown.len() > 10 { " and others" } else { "" };
        return Err(format!(
            "The font has no {}{more}. It has Latin, Greek and Cyrillic letters and common signs; for others make a PNG and pass image_path",
            listed.join(", ")
        ));
    }

    // Measure at a reference size, then scale so the widest line and the stack both fit.
    let line_width = |line: &str, scale: f32| -> f32 {
        let scaled = font.as_scaled(PxScale::from(scale));
        let mut width = 0.0;
        let mut previous = None;
        for c in line.chars() {
            let id = font.glyph_id(c);
            if let Some(p) = previous {
                width += scaled.kern(p, id);
            }
            width += scaled.h_advance(id);
            previous = Some(id);
        }
        width
    };
    let reference = 100.0_f32;
    let widest = lines.iter().map(|l| line_width(l, reference)).fold(1.0_f32, f32::max);
    let line_height = {
        let scaled = font.as_scaled(PxScale::from(reference));
        scaled.height() + scaled.line_gap()
    };
    let pad = style.padding.clamp(0.0, 0.45) * width.min(height) as f32;
    let (room_w, room_h) = ((width as f32 - 2.0 * pad).max(1.0), (height as f32 - 2.0 * pad).max(1.0));
    let scale = reference * (room_w / widest).min(room_h / (line_height * lines.len() as f32));
    let scaled = font.as_scaled(PxScale::from(scale));
    let step = scaled.height() + scaled.line_gap();
    let top = (height as f32 - step * lines.len() as f32) * 0.5 + scaled.line_gap() * 0.5;

    let mut coverage = vec![0.0_f32; (width * height) as usize];
    for (row, line) in lines.iter().enumerate() {
        let mut x = (width as f32 - line_width(line, scale)) * 0.5;
        let baseline = top + step * row as f32 + scaled.ascent();
        let mut previous = None;
        for c in line.chars() {
            let id = font.glyph_id(c);
            if let Some(p) = previous {
                x += scaled.kern(p, id);
            }
            let glyph = id.with_scale_and_position(PxScale::from(scale), ab_glyph::point(x, baseline));
            if let Some(outline) = font.outline_glyph(glyph) {
                let bounds = outline.px_bounds();
                outline.draw(|gx, gy, c| {
                    let (px, py) = (bounds.min.x as i32 + gx as i32, bounds.min.y as i32 + gy as i32);
                    if px >= 0 && py >= 0 && (px as u32) < width && (py as u32) < height {
                        let slot = &mut coverage[(py as u32 * width + px as u32) as usize];
                        *slot = slot.max(c);
                    }
                });
            }
            x += scaled.h_advance(id);
            previous = Some(id);
        }
    }

    let mut image = image;
    let ink = style.color.map(linear_to_srgb8);
    for (i, &cover) in coverage.iter().enumerate() {
        let pixel = &mut image.rgba[i * 4..i * 4 + 4];
        match style.background {
            Some(background) => {
                // Blend in linear light so thin strokes keep their weight.
                let mixed = [0, 1, 2].map(|k| background[k] + (style.color[k] - background[k]) * cover);
                pixel[..3].copy_from_slice(&mixed.map(linear_to_srgb8));
                pixel[3] = 255;
            }
            None => {
                pixel[..3].copy_from_slice(&ink);
                pixel[3] = (cover * 255.0).round() as u8;
            }
        }
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checker() -> Arc<TextureImage> {
        // 2x2: red, green / blue, transparent.
        Arc::new(TextureImage::new(2, 2, vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 0, 0, 0, 0]).unwrap())
    }

    fn front_layer() -> TextureLayer {
        // On the +Z face of a unit cube centred at the origin, seen from +Z.
        TextureLayer {
            name: "Label".into(),
            image: checker(),
            origin: Vec3::new(-0.5, 0.5, 0.5),
            u_axis: Vec3::new(1.0, 0.0, 0.0),
            v_axis: Vec3::new(0.0, -1.0, 0.0),
            depth: 0.05,
            opacity: 1.0,
        }
    }

    #[test]
    fn a_layer_lands_only_on_the_face_it_looks_at() {
        let layer = front_layer();
        layer.validate().unwrap();
        assert_eq!(layer.normal(), Vec3::Z);
        // Top-left quarter of the front face is the red pixel.
        let red = layer.sample(Vec3::new(-0.25, 0.25, 0.5), Vec3::Z).unwrap();
        assert!(red[0] > 0.99 && red[1] < 0.01 && red[3] > 0.99);
        let blue = layer.sample(Vec3::new(-0.25, -0.25, 0.5), Vec3::Z).unwrap();
        assert!(blue[2] > 0.99 && blue[0] < 0.01);
        // Not on the back face, a side face, or outside the rectangle.
        assert!(layer.sample(Vec3::new(-0.25, 0.25, -0.5), Vec3::NEG_Z).is_none());
        assert!(layer.sample(Vec3::new(-0.25, 0.25, -0.5), Vec3::Z).is_none(), "too deep");
        assert!(layer.sample(Vec3::new(0.5, 0.25, 0.4), Vec3::X).is_none());
        assert!(layer.sample(Vec3::new(0.7, 0.25, 0.5), Vec3::Z).is_none());
        // The transparent pixel leaves the part's colour alone; the red one replaces it.
        let base = [0.2, 0.3, 0.4];
        assert_eq!(apply_layers(&[layer.clone()], base, Vec3::new(0.25, -0.25, 0.5), Vec3::Z), base);
        assert_eq!(apply_layers(&[layer.clone()], base, Vec3::new(-0.25, 0.25, 0.5), Vec3::Z), [1.0, 0.0, 0.0]);
        assert!((layer.texel_size() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn layers_survive_a_save_and_text_is_drawn() {
        let json = serde_json::to_string(&front_layer()).unwrap();
        assert!(json.contains("\"png:"));
        let back: TextureLayer = serde_json::from_str(&json).unwrap();
        assert_eq!(back.image, front_layer().image);

        let style = TextStyle { color: [1.0; 3], background: None, bold: true, padding: 0.1 };
        let title = render_text("Moby\nDick", 256, 128, &style).unwrap();
        let inked = title.rgba.chunks_exact(4).filter(|p| p[3] > 128).count();
        assert!(inked > 500 && inked < 256 * 128 / 2, "{inked} inked pixels");
        // Nothing touches the padding border.
        assert!((0..256).all(|x| title.rgba[(x * 4 + 3) as usize] == 0));
        let solid = TextStyle { color: [0.0; 3], background: Some([1.0; 3]), bold: false, padding: 0.1 };
        let label = render_text("EXIT", 128, 64, &solid).unwrap();
        assert!(label.rgba.chunks_exact(4).all(|p| p[3] == 255));
        assert!(label.rgba.chunks_exact(4).any(|p| p[0] < 40) && label.rgba[0] == 255);
        assert!(render_text("  ", 64, 64, &style).is_err());

        // Letters the font lacks are named instead of drawn as boxes, whatever the weight.
        for bold in [false, true] {
            let style = TextStyle { bold, ..style };
            let refused = |text: &str| render_text(text, 128, 64, &style).unwrap_err();
            let message = refused("Tea 茶 and 茶 ★");
            assert!(message.contains("no '★', '茶'.") && message.contains("image_path"), "{message}");
            assert!(refused("一二三四五六七八九十百").contains("and others"));
            assert!(refused("\u{200B}").contains("empty"));
            // A sign that cannot be seen is named by its number.
            assert!(refused("a\u{7}").contains("no '\\u{7}'."), "{}", refused("a\u{7}"));
            let copied = render_text("a\u{2060}\u{AD}\u{202A}\u{2009}b\u{202C}", 128, 64, &style).unwrap();
            assert_eq!(copied, render_text("a b", 128, 64, &style).unwrap());
            render_text("Čapek ß Ωμέγα Жук № 5 → 20 € “½”", 256, 64, &style).unwrap();
            assert_eq!(render_text("a\tb\u{FE0F}", 128, 64, &style).unwrap(), render_text("a b", 128, 64, &style).unwrap());
        }
        assert!(TextureImage::new(4096, 16, Vec::new()).is_err());
        let style = TextStyle { color: [1.0; 3], background: None, bold: true, padding: 0.1 };
        assert!(render_text("Hi", 0, 64, &style).is_err());
        assert!(render_text("Hi", 65_536, 65_536, &style).is_err());
        assert!(render_text("Hi", MAX_IMAGE_SIDE + 1, 16, &style).is_err());
    }

    #[test]
    fn from_png_rejects_oversized_dimensions_from_header() {
        // Minimal valid-header PNG claiming 4096x4096 (exceeds MAX_IMAGE_SIDE = 2048) with no
        // compressed pixel data: must be rejected from IHDR without trying to allocate 64 MB.
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        png.extend_from_slice(&13u32.to_be_bytes());
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(b"IHDR");
        ihdr.extend_from_slice(&4096u32.to_be_bytes());
        ihdr.extend_from_slice(&4096u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        png.extend_from_slice(&ihdr);
        png.extend_from_slice(&0xf2a3_2417u32.to_be_bytes());
        // Empty IDAT header so the PNG reader stops scanning header chunks and returns IHDR dimensions.
        png.extend_from_slice(&0u32.to_be_bytes());
        png.extend_from_slice(b"IDAT");
        png.extend_from_slice(&0x35af_061eu32.to_be_bytes());
        let err = TextureImage::from_png(&png).unwrap_err();
        assert!(err.contains(&MAX_IMAGE_SIDE.to_string()), "{err}");
    }

    #[test]
    fn image_coordinates_follow_skewed_axes() {
        let mut layer = front_layer();
        layer.v_axis += layer.u_axis * 0.5;
        layer.validate().unwrap();
        let point = layer.origin + layer.u_axis * 0.75 + layer.v_axis * 0.75;
        assert_eq!(layer.uv(point, Vec3::Z), Some((0.75, 0.75)));
    }

    #[test]
    fn load_shrinks_8k_pictures_and_refuses_larger_ones() {
        let path = std::env::temp_dir().join(format!("rust_modeler_8k_{}.png", std::process::id()));
        image::GrayImage::from_pixel(8192, 8192, image::Luma([128])).save(&path).unwrap();
        let loaded = TextureImage::load(&path).map(|t| (t.width, t.height));
        image::GrayImage::from_pixel(8200, 8200, image::Luma([128])).save(&path).unwrap();
        let refused = TextureImage::load(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded, Ok((MAX_IMAGE_SIDE, MAX_IMAGE_SIDE)));
        assert!(refused.unwrap_err().contains("too large"));
    }

    #[test]
    fn pooled_serialization_deduplicates_identical_images_and_shares_arc() {
        let mut rgba = vec![0u8; 64 * 64 * 4];
        for y in 0..64u32 {
            for x in 0..64u32 {
                let i = ((y * 64 + x) * 4) as usize;
                rgba[i] = (x.wrapping_mul(17) ^ y.wrapping_mul(31)) as u8;
                rgba[i + 1] = (x.wrapping_mul(29).wrapping_add(y.wrapping_mul(13))) as u8;
                rgba[i + 2] = (x.wrapping_add(y).wrapping_mul(7)) as u8;
                rgba[i + 3] = 255;
            }
        }
        let img = Arc::new(TextureImage::new(64, 64, rgba.clone()).unwrap());
        // Include both shared Arcs and a distinct Arc with identical pixels.
        let img_dup = Arc::new(TextureImage::new(64, 64, rgba).unwrap());
        let layer_with = |name: &str, image: Arc<TextureImage>| TextureLayer {
            name: name.into(),
            image,
            origin: Vec3::new(-0.5, 0.5, 0.5),
            u_axis: Vec3::new(1.0, 0.0, 0.0),
            v_axis: Vec3::new(0.0, -1.0, 0.0),
            depth: 0.05,
            opacity: 1.0,
        };
        #[derive(Serialize, Deserialize)]
        struct Bundle {
            layers: Vec<TextureLayer>,
        }
        let bundle = Bundle {
            layers: (0..6)
                .map(|i| layer_with(&format!("l{i}"), if i == 5 { Arc::clone(&img_dup) } else { Arc::clone(&img) }))
                .collect(),
        };
        let plain = serde_json::to_vec(&bundle).unwrap();
        let pooled = to_vec_pooled(&bundle).unwrap();
        let pooled_again = to_vec_pooled(&bundle).unwrap();
        assert_eq!(pooled, pooled_again, "pooled serialization must be deterministic");
        assert!(
            pooled.len() * 2 < plain.len(),
            "expected pooled ({} B) < 50% of plain ({} B)",
            pooled.len(),
            plain.len()
        );
        let text = std::str::from_utf8(&pooled).unwrap();
        assert!(text.contains("\"image_pool\""));
        assert!(text.contains("\"ref:"));

        let restored: Bundle = from_slice_pooled(&pooled).unwrap();
        assert_eq!(restored.layers.len(), 6);
        for layer in &restored.layers[1..] {
            assert!(Arc::ptr_eq(&restored.layers[0].image, &layer.image));
        }
        assert_eq!(restored.layers[0].image, img);

        // Legacy inline `"png:"` files still deserialize through `from_slice_pooled`.
        let legacy: Bundle = from_slice_pooled(&plain).unwrap();
        assert_eq!(legacy.layers.len(), 6);
        assert_eq!(legacy.layers[0].image, img);
    }
}
