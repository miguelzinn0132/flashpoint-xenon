//! Ruffle's render backend over gfx.rs.
//!
//! Blend modes that fixed blending can do go straight to the target. Alpha masks, and layers holding the Alpha and Erase
//! modes, are drawn into textures first, in passes put before the one that uses them.

use crate::gfx::{Affine, Blend, Draw, Mask, Pass, REPEAT, SMOOTH, Shader, Square};
use crate::host::{self, Mesh, Texture};
use crate::stamp::{self, Picture, Stamp, picture};
use ruffle_render::backend::{
    BitmapCacheEntry, Context3D, Context3DProfile, PixelBenderOutput, PixelBenderTarget, RenderBackend, ShapeHandle, ShapeHandleImpl,
    ViewportDimensions,
};
use ruffle_render::bitmap::{Bitmap, BitmapHandle, BitmapSource, PixelRegion, PixelSnapping, RgbaBufRead, SyncHandle};
use ruffle_render::commands::{Command, CommandHandler, CommandList, RenderBlendMode};
use ruffle_render::error::Error;
use ruffle_render::matrix::Matrix;
use ruffle_render::pixel_bender::{PixelBenderShader, PixelBenderShaderHandle};
use ruffle_render::pixel_bender_support::PixelBenderShaderArgument;
use ruffle_render::quality::StageQuality;
use ruffle_render::shape_utils::{DistilledShape, GradientType};
use ruffle_render::tessellator::{DrawType, Gradient, ShapeTessellator};
use ruffle_render::transform::Transform;
use std::any::Any;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::Arc;
use swf::{BlendMode, Color};

const MAX_GROUPS: usize = 10;

#[derive(Debug)]
struct Read {
    handle: BitmapHandle,
    region: PixelRegion,
}
impl SyncHandle for Read {}

const ROWS: u32 = 256;
/// Gradients' colours, a row each, in as many pages as they need.
struct Gradients {
    pages: Vec<(Texture, Vec<u32>)>,
}
type SharedGradients = Rc<RefCell<Gradients>>;
impl Gradients {
    fn add(this: &SharedGradients, colors: &[u8]) -> GradientRow {
        let mut all = this.borrow_mut();
        let page = all.pages.iter().position(|p| !p.1.is_empty()).unwrap_or_else(|| {
            all.pages.push((Texture::new(256, ROWS), (0..ROWS).rev().collect()));
            all.pages.len() - 1
        });
        let (texture, free) = &mut all.pages[page];
        let row = free.pop().unwrap_or(0);
        texture.write(0, row, 256, 1, colors, 1024);
        GradientRow { all: this.clone(), page, row, texture: texture.id }
    }
}
struct GradientRow {
    all: SharedGradients,
    page: usize,
    row: u32,
    texture: u32,
}
impl Drop for GradientRow {
    fn drop(&mut self) {
        // A frame still drawing may read the row for a moment after it is given to another gradient.
        self.all.borrow_mut().pages[self.page].1.insert(0, self.row);
    }
}

enum Fill {
    Color,
    Gradient { row: GradientRow, uv: Affine, kind: [f32; 3] },
    Bitmap { handle: Option<BitmapHandle>, uv: Affine, sampler: u32 },
}
struct Part {
    fill: Fill,
    first: u32,
    count: u32,
    mask_count: u32,
    /// Its corners, if it's an upright rectangle.
    rectangle: Option<[(f32, f32); 2]>,
}
struct Shape {
    mesh: Mesh,
    /// Its mesh's bytes; the frame it was last asked for in (`shape_kept`), or made in; whether Ruffle can make it
    /// again, so the mesh may be let go of when there's no room for another (`make_room_for_shapes`).
    bytes: u32,
    used: Cell<u32>,
    remade: bool,
    parts: Vec<Part>,
    /// A small one all of solid colour keeps its triangles, to be filled into a picture on the CPU.
    solid: Option<stamp::Solid>,
}
impl std::fmt::Debug for Shape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Shape({}, {} parts)", self.mesh.id(), self.parts.len())
    }
}
impl ShapeHandleImpl for Shape {}

fn gradient_colors(g: &Gradient) -> Vec<u8> {
    let linear = g.interpolation == swf::GradientInterpolation::LinearRgb;
    let to = |c: u8| {
        let c = f32::from(c) / 255.0;
        if !linear { c } else if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let from = |c: f32| {
        let c = if !linear { c } else if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
        (c * 255.0 + 0.5) as u8
    };
    let stops: Vec<(f32, [f32; 4])> = g
        .records
        .iter()
        .map(|r| (f32::from(r.ratio), [to(r.color.r), to(r.color.g), to(r.color.b), f32::from(r.color.a) / 255.0]))
        .collect();
    let mut out = Vec::with_capacity(1024);
    for x in 0..256 {
        let t = x as f32;
        let after = stops.iter().position(|s| s.0 >= t).unwrap_or(stops.len());
        let c = match (after.checked_sub(1).and_then(|i| stops.get(i)), stops.get(after)) {
            (Some(a), Some(b)) => {
                let k = if b.0 > a.0 { (t - a.0) / (b.0 - a.0) } else { 1.0 };
                std::array::from_fn(|i| a.1[i] + (b.1[i] - a.1[i]) * k)
            }
            (Some(s), None) | (None, Some(s)) => s.1,
            (None, None) => [0.0; 4],
        };
        out.extend([from(c[0]), from(c[1]), from(c[2]), (c[3] * 255.0 + 0.5) as u8]);
    }
    out
}
fn uv_of(m: &[[f32; 3]; 3]) -> Affine {
    Affine { a: m[0][0], b: m[0][1], c: m[1][0], d: m[1][1], tx: m[2][0], ty: m[2][1] }
}
fn affine(m: &Matrix) -> Affine {
    Affine { a: m.a, b: m.b, c: m.c, d: m.d, tx: m.tx.to_pixels() as f32, ty: m.ty.to_pixels() as f32 }
}

/// What the last frame drew, for main.rs to put the pointer and menus over.
#[derive(Default)]
pub struct Frame {
    pub before: Vec<u32>,
    pub draws: Vec<u32>,
    pub clear: [f32; 4],
}

pub struct XenonRenderer {
    size: ViewportDimensions,
    tessellator: ShapeTessellator,
    gradients: SharedGradients,
    tools: Rc<Tools>,
    groups: Vec<Texture>,
    frame: Rc<RefCell<Frame>>,
    quality: SharedQuality,
    /// For tests, --check-stamps: whether what the CPU draws is drawn by the GPU too, and compared.
    check_stamps: bool,
    /// The shapes made, and frames submitted: the host's room for shapes is 24 MB, and Ruffle keeps each shape a game
    /// drew (Bloons TD 5's tracks filled it, white).
    shapes: Vec<std::sync::Weak<Shape>>,
    frames: u32,
}
/// The player's quality for this game, if they chose one: the game's own is passed over then.
pub type SharedQuality = Rc<Cell<Option<StageQuality>>>;
pub fn apply_quality(quality: StageQuality) {
    host::screen_samples(quality.sample_count().min(4));
}
struct Tools {
    square: Square,
}

impl XenonRenderer {
    pub fn new(size: ViewportDimensions, frame: Rc<RefCell<Frame>>, quality: SharedQuality) -> Self {
        Self {
            size,
            tessellator: ShapeTessellator::new(),
            gradients: Rc::new(RefCell::new(Gradients { pages: Vec::new() })),
            tools: Rc::new(Tools { square: Square::new() }),
            groups: Vec::new(),
            frame,
            quality,
            check_stamps: std::env::args().any(|a| a == "--check-stamps"),
            shapes: Vec::new(),
            frames: 0,
        }
    }
    fn make_shape(&mut self, shape: DistilledShape, bitmap_source: &dyn BitmapSource, scale: f32, remade: bool) -> ShapeHandle {
        let drawn = self.tessellator.tessellate_shape_with_scale(shape, bitmap_source, scale);
        let (mut vertices, mut indices, mut parts) = (Vec::new(), Vec::new(), Vec::new());
        let mut solid = Some(stamp::Solid::new());
        for d in drawn.draws {
            if d.indices.is_empty() {
                continue;
            }
            let (base, first) = (vertices.len() as u32, indices.len() as u32);
            vertices.extend(d.vertices.iter().map(|v| {
                let c = v.color;
                [v.x.to_bits(), v.y.to_bits(), u32::from_le_bytes([c.r, c.g, c.b, c.a])]
            }));
            indices.extend(d.indices.iter().map(|i| i + base));
            let fill = match d.draw_type {
                DrawType::Color => Fill::Color,
                DrawType::Gradient { matrix, gradient } => {
                    let g = &drawn.gradients[gradient];
                    let kind = match g.gradient_type {
                        GradientType::Linear => 0.0,
                        GradientType::Radial => 1.0,
                        GradientType::Focal => 2.0,
                    };
                    let spread = match g.repeat_mode {
                        swf::GradientSpread::Pad => 0.0,
                        swf::GradientSpread::Repeat => 1.0,
                        swf::GradientSpread::Reflect => 2.0,
                    };
                    let row = Gradients::add(&self.gradients, &gradient_colors(g));
                    Fill::Gradient { row, uv: uv_of(&matrix), kind: [kind, spread, if kind == 2.0 { g.focal_point.to_f32().clamp(-0.98, 0.98) } else { 0.0 }] }
                }
                DrawType::Bitmap(b) => Fill::Bitmap {
                    handle: bitmap_source.bitmap_handle(b.bitmap_id, self),
                    uv: uv_of(&b.matrix),
                    sampler: if b.is_smoothed { SMOOTH } else { 0 } | if b.is_repeating { REPEAT } else { 0 },
                },
            };
            let corners: Vec<(f32, f32)> = d.vertices.iter().map(|v| (v.x, v.y)).collect();
            let rectangle = stamp::rectangle(&corners, &d.indices);
            if let Some(s) = &mut solid {
                if matches!(fill, Fill::Color) && s.indices.len() + d.indices.len() <= stamp::SOLID_CORNERS {
                    let base = s.points.len() as u32;
                    s.points.extend(&corners);
                    s.colors.extend(d.vertices.iter().map(|v| [v.color.r, v.color.g, v.color.b, v.color.a]));
                    s.indices.extend(d.indices.iter().map(|i| i + base));
                } else {
                    solid = None;
                }
            }
            parts.push(Part { rectangle, fill, first, count: d.indices.len() as u32, mask_count: d.mask_index_count });
        }
        let mut mesh = if indices.is_empty() { Mesh::none() } else { Mesh::new(&vertices, &indices) };
        let bytes = (vertices.len() * 12 + indices.len() * 4) as u32;
        while mesh.id() == 0 && !indices.is_empty() && self.make_room_for_shapes(bytes) {
            mesh = Mesh::new(&vertices, &indices);
        }
        let solid = solid.and_then(stamp::Solid::kept);
        #[expect(clippy::arc_with_non_send_sync, reason = "Ruffle's handles are Arcs")]
        let shape = Arc::new(Shape { mesh, bytes, used: Cell::new(self.frames), remade, parts, solid });
        self.shapes.push(Arc::downgrade(&shape));
        ShapeHandle(shape)
    }
    /// Lets go of the meshes of shapes Ruffle can make again, those asked for longest ago first and none asked for
    /// this frame, until `bytes` and a quarter of the room are free of them; whether any was.
    fn make_room_for_shapes(&mut self, bytes: u32) -> bool {
        self.shapes.retain(|s| s.strong_count() > 0);
        let mut old: Vec<_> = self.shapes.iter().filter_map(|s| s.upgrade())
            .filter(|s| s.remade && s.mesh.id() != 0 && s.used.get() < self.frames).collect();
        old.sort_by_key(|s| s.used.get());
        let (want, mut freed, mut count) = (bytes.max(6 << 20), 0u32, 0);
        for s in old {
            if freed >= want {
                break;
            }
            s.mesh.release();
            freed += s.bytes;
            count += 1;
        }
        if count > 0 {
            eprintln!("no room for a shape: let go of {count}, {:.1} MB, to be made again if shown", freed as f32 / 1048576.0);
        }
        count > 0
    }
    fn check(&mut self, target: &Picture, before: &[u8], commands: CommandList) {
        let (w, h) = target.size();
        let what = format!("{:?}", commands.commands);
        let again = Texture::with_pixels(w, h, before);
        let mut words = Vec::new();
        let pass = self.record(commands, w as f32, h as f32, &mut words, true);
        pass.finish(again.id, None, &mut words);
        host::run(&words);
        let want = again.read(0, 0, w, h);
        let mut wrong = (0, 0);
        target.read(PixelRegion::for_whole_size(w, h), |got, _| {
            for (a, b) in got.iter().zip(&want) {
                let off = a.abs_diff(*b);
                wrong = (wrong.0 + u32::from(off > 2), wrong.1.max(off));
            }
        });
        let turned = what.split(" b: ").skip(1).any(|v| !v.starts_with("0.0,") && !v.starts_with("-0.0,"));
        eprintln!("stamp {w}x{h}{}: {} bytes wrong, by up to {}{}", if turned { ", turned" } else { "" }, wrong.0, wrong.1, if wrong.0 > 0 { what } else { String::new() });
    }
    /// Runs commands into a pass of w by h. Passes they need first go to `before`.
    /// `into_picture`: for BitmapData.draw, whose picture is the layer that erase and alpha act in, as on a layer's.
    fn record(&mut self, commands: CommandList, w: f32, h: f32, before: &mut Vec<u32>, into_picture: bool) -> Pass {
        // Textures of groups are free again once the pass they were for is recorded, so each pass begins with them all.
        let tools = self.tools.clone();
        let mut groups = 0;
        let mut r = Recorder {
            pass: Pass::new(w, h),
            before,
            tools: &tools,
            textures: &mut self.groups,
            used: &mut groups,
            mask: Mask::None,
            masks: 0,
            blend: Blend::Normal,
            in_group: into_picture,
        };
        commands.execute(&mut r);
        r.pass
    }
}

struct Recorder<'a> {
    pass: Pass,
    before: &'a mut Vec<u32>,
    tools: &'a Tools,
    textures: &'a mut Vec<Texture>,
    used: &'a mut usize,
    mask: Mask,
    masks: u32,
    blend: Blend,
    in_group: bool,
}
impl Recorder<'_> {
    fn emit(&mut self, mut d: Draw) {
        d.blend = self.blend;
        d.mask = self.mask;
        d.stencil = if self.mask == Mask::Draw { self.masks - 1 } else { self.masks };
        if self.blend == Blend::Invert {
            // The blend takes the target's opposite by the source's alpha, so the source is white.
            d.multiply = [0.0, 0.0, 0.0, d.multiply[3]];
            d.add = [1.0, 1.0, 1.0, d.add[3]];
            if d.shader == Shader::Plain {
                d.shader = Shader::Bitmap;
            }
        }
        self.pass.draw(&d);
    }
    /// Draws commands into a texture of the target's size, and gives its index in `textures`.
    fn group(&mut self, build: impl FnOnce(&mut Recorder)) -> Option<usize> {
        let (w, h) = (self.pass.w as u32, self.pass.h as u32);
        let mut at = *self.used;
        while at < self.textures.len() && (self.textures[at].w, self.textures[at].h) != (w, h) {
            at += 1;
        }
        if at >= MAX_GROUPS {
            return None;
        }
        if at == self.textures.len() {
            let texture = Texture::new(w, h);
            if texture.id == 0 {
                return None;
            }
            self.textures.push(texture);
        }
        let mine = *self.used;
        self.textures.swap(at, mine);
        *self.used += 1;
        let mut inner = Recorder {
            pass: Pass::new(self.pass.w, self.pass.h),
            before: self.before,
            tools: self.tools,
            textures: self.textures,
            used: self.used,
            mask: Mask::None,
            masks: 0,
            blend: Blend::Normal,
            in_group: true,
        };
        build(&mut inner);
        let pass = inner.pass;
        pass.finish(self.textures[mine].id, Some([0.0; 4]), self.before);
        Some(mine)
    }
    fn draw_group(&mut self, index: usize) {
        let tools = self.tools;
        let shape = Affine::rect(0.0, 0.0, self.pass.w, self.pass.h);
        let id = self.textures[index].id;
        self.emit(Draw { shader: Shader::Plain, texture: id, ..tools.square.fill(shape, [1.0; 4]) });
    }
}
/// Whether a layer has modes that only mean something within it.
fn cuts_layer(commands: &CommandList) -> bool {
    commands.commands.iter().any(|c| match c {
        Command::Blend(_, RenderBlendMode::Builtin(BlendMode::Alpha | BlendMode::Erase)) => true,
        Command::Blend(inner, RenderBlendMode::Builtin(BlendMode::Layer)) => cuts_layer(inner),
        _ => false,
    })
}

impl CommandHandler for Recorder<'_> {
    fn render_bitmap(&mut self, bitmap: BitmapHandle, transform: Transform, smoothing: bool, snapping: PixelSnapping, region: PixelRegion) {
        let Some(texture) = picture(&bitmap).map(Picture::texture) else { return };
        let (w, h) = (texture.w as f32, texture.h as f32);
        let mut matrix = transform.matrix;
        snapping.apply(&mut matrix);
        matrix *= Matrix::scale(region.width() as f32, region.height() as f32);
        let multiply = transform.color_transform.mult_rgba_normalized();
        let add = transform.color_transform.add_rgba_normalized();
        let plain = multiply == [1.0; 4] && add == [0.0; 4];
        let tools = self.tools;
        self.emit(Draw {
            shader: if plain { Shader::Plain } else { Shader::Bitmap },
            texture: texture.id,
            sampler: if smoothing { SMOOTH } else { 0 },
            uv: Affine {
                a: region.width() as f32 / w,
                b: 0.0,
                c: 0.0,
                d: region.height() as f32 / h,
                tx: region.x_min as f32 / w,
                ty: region.y_min as f32 / h,
            },
            add,
            ..tools.square.fill(affine(&matrix), multiply)
        });
    }
    fn render_stage3d(&mut self, _bitmap: BitmapHandle, _transform: Transform) {}
    fn render_shape(&mut self, shape: ShapeHandle, transform: Transform) {
        let Some(shape) = (&*shape.0 as &dyn Any).downcast_ref::<Shape>() else { return };
        let matrix = affine(&transform.matrix);
        let multiply = transform.color_transform.mult_rgba_normalized();
        let add = transform.color_transform.add_rgba_normalized();
        // Strokes aren't part of a mask.
        let masking = matches!(self.mask, Mask::Draw | Mask::Clear);
        for part in &shape.parts {
            let mut d = Draw {
                shader: Shader::Color,
                blend: Blend::Normal,
                mask: Mask::None,
                stencil: 0,
                mesh: &shape.mesh,
                first: part.first,
                count: if masking { part.mask_count } else { part.count },
                texture: 0,
                sampler: 0,
                shape: matrix,
                uv: Affine::IDENTITY,
                multiply,
                add,
                gradient: [0.0; 4],
            };
            match &part.fill {
                Fill::Color => {}
                _ if masking => {}
                Fill::Gradient { row, uv, kind } => {
                    d.shader = Shader::Gradient;
                    d.texture = row.texture;
                    d.sampler = SMOOTH;
                    d.uv = *uv;
                    d.gradient = [kind[0], kind[1], kind[2], (row.row as f32 + 0.5) / ROWS as f32];
                }
                Fill::Bitmap { handle, uv, sampler } => {
                    let Some(texture) = handle.as_ref().and_then(picture).map(Picture::texture) else { continue };
                    d.shader = if multiply == [1.0; 4] && add == [0.0; 4] { Shader::Plain } else { Shader::Bitmap };
                    d.texture = texture.id;
                    d.sampler = *sampler;
                    d.uv = *uv;
                }
            }
            self.emit(d);
        }
    }
    fn render_alpha_mask(&mut self, maskee: CommandList, mask: CommandList) {
        let Some(mask) = self.group(|r| mask.execute(r)) else {
            return maskee.execute(self);
        };
        let whole = self.group(|r| {
            maskee.execute(r);
            r.blend = Blend::Alpha;
            r.mask = Mask::None;
            r.draw_group(mask);
        });
        if let Some(whole) = whole {
            self.draw_group(whole);
        }
    }
    fn draw_rect(&mut self, color: Color, matrix: Matrix) {
        let tools = self.tools;
        self.emit(tools.square.fill(affine(&matrix), float_color(color)));
    }
    fn draw_line(&mut self, color: Color, matrix: Matrix) {
        let m = affine(&matrix);
        self.line(color, (m.tx, m.ty), (m.tx + m.a, m.ty + m.b));
    }
    fn draw_line_rect(&mut self, color: Color, matrix: Matrix) {
        let m = affine(&matrix);
        let at = |x: f32, y: f32| (m.tx + m.a * x + m.c * y, m.ty + m.b * x + m.d * y);
        let corners = [at(0.0, 0.0), at(1.0, 0.0), at(1.0, 1.0), at(0.0, 1.0)];
        for i in 0..4 {
            self.line(color, corners[i], corners[(i + 1) % 4]);
        }
    }
    fn push_mask(&mut self) {
        self.masks += 1;
        self.mask = Mask::Draw;
    }
    fn activate_mask(&mut self) {
        self.mask = Mask::Inside;
    }
    fn deactivate_mask(&mut self) {
        self.mask = Mask::Clear;
    }
    fn pop_mask(&mut self) {
        self.masks = self.masks.saturating_sub(1);
        self.mask = if self.masks == 0 { Mask::None } else { Mask::Inside };
    }
    fn blend(&mut self, commands: CommandList, mode: RenderBlendMode) {
        let RenderBlendMode::Builtin(mode) = mode else {
            return commands.execute(self);
        };
        let blend = match mode {
            BlendMode::Layer if cuts_layer(&commands) => {
                if let Some(index) = self.group(|r| commands.execute(r)) {
                    self.draw_group(index);
                }
                return;
            }
            BlendMode::Add => Blend::Add,
            BlendMode::Subtract => Blend::Subtract,
            BlendMode::Multiply | BlendMode::Darken => Blend::Multiply,
            BlendMode::Screen => Blend::Screen,
            BlendMode::Lighten => Blend::Lighten,
            BlendMode::Invert => Blend::Invert,
            BlendMode::Alpha | BlendMode::Erase if !self.in_group => return,
            BlendMode::Alpha => Blend::Alpha,
            BlendMode::Erase => Blend::Erase,
            // Overlay, hard light and difference read the target, which fixed blending can't.
            _ => Blend::Normal,
        };
        let outer = std::mem::replace(&mut self.blend, blend);
        commands.execute(self);
        self.blend = outer;
    }
}
impl Recorder<'_> {
    fn line(&mut self, color: Color, from: (f32, f32), to: (f32, f32)) {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let length = dx.hypot(dy).max(0.001);
        let (nx, ny) = (-dy / length, dx / length);
        let shape = Affine { a: dx, b: dy, c: nx, d: ny, tx: from.0 - nx * 0.5 + 0.5, ty: from.1 - ny * 0.5 + 0.5 };
        let tools = self.tools;
        self.emit(tools.square.fill(shape, float_color(color)));
    }
}
fn float_color(c: Color) -> [f32; 4] {
    [c.r, c.g, c.b, c.a].map(|v| f32::from(v) / 255.0)
}

/// Commands that only place upright pictures, as stamps, and the rectangle they're kept within if they're in one.
/// Solid shapes only, in a layer or not, which come to the same over a picture: for `stamp::fill`.
fn solids<'a>(commands: &'a [Command], into: &mut Vec<stamp::Painted<'a>>) -> bool {
    for c in commands {
        match c {
            Command::RenderShape { shape, transform } => {
                let Some(solid) = (&*shape.0 as &dyn Any).downcast_ref::<Shape>().and_then(|s| s.solid.as_ref()) else { return false };
                into.push(stamp::Painted {
                    solid,
                    shape: affine(&transform.matrix),
                    multiply: transform.color_transform.mult_rgba_normalized(),
                    add: transform.color_transform.add_rgba_normalized(),
                });
            }
            Command::Blend(inner, RenderBlendMode::Builtin(BlendMode::Layer | BlendMode::Normal)) => {
                if !solids(&inner.commands, into) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    !into.is_empty()
}

fn stamps(mut commands: &[Command]) -> Option<(Vec<Stamp<'_>>, Option<PixelRegion>)> {
    let mut clip = None;
    if let [Command::PushMask, Command::DrawRect { matrix, .. }, Command::ActivateMask, inner @ .., Command::DeactivateMask, Command::DrawRect { .. }, Command::PopMask] = commands {
        let m = affine(matrix);
        let edges = [m.tx, m.ty, m.tx + m.a, m.ty + m.d].map(|v| (v - 0.5).ceil().max(0.0) as u32);
        if m.b != 0.0 || m.c != 0.0 || m.a < 0.0 || m.d < 0.0 {
            return None;
        }
        clip = Some(PixelRegion { x_min: edges[0], y_min: edges[1], x_max: edges[2], y_max: edges[3] });
        commands = inner;
    }
    let mut stamps = Vec::new();
    for c in commands {
        match c {
            Command::RenderBitmap { bitmap, transform, smoothing, pixel_snapping, region } => {
                let picture = picture(bitmap)?;
                let (w, h) = picture.size();
                let (w, h) = (w as f32, h as f32);
                let mut matrix = transform.matrix;
                pixel_snapping.apply(&mut matrix);
                stamps.push(Stamp {
                    picture,
                    from: (0.0, 0.0),
                    to: (region.width() as f32, region.height() as f32),
                    shape: affine(&matrix),
                    uv: Affine { a: 1.0 / w, b: 0.0, c: 0.0, d: 1.0 / h, tx: region.x_min as f32 / w, ty: region.y_min as f32 / h },
                    smooth: *smoothing,
                    repeat: false,
                    multiply: transform.color_transform.mult_rgba_normalized(),
                    add: transform.color_transform.add_rgba_normalized(),
                });
            }
            Command::RenderShape { shape, transform } => {
                let shape = (&*shape.0 as &dyn Any).downcast_ref::<Shape>()?;
                for part in &shape.parts {
                    let Fill::Bitmap { handle: Some(handle), uv, sampler } = &part.fill else { return None };
                    let [from, to] = part.rectangle?;
                    stamps.push(Stamp {
                        picture: picture(handle)?,
                        from,
                        to,
                        shape: affine(&transform.matrix),
                        uv: *uv,
                        smooth: sampler & SMOOTH != 0,
                        repeat: sampler & REPEAT != 0,
                        multiply: transform.color_transform.mult_rgba_normalized(),
                        add: transform.color_transform.add_rgba_normalized(),
                    });
                }
            }
            _ => return None,
        }
    }
    Some((stamps, clip))
}

impl RenderBackend for XenonRenderer {
    fn viewport_dimensions(&self) -> ViewportDimensions {
        self.size
    }
    fn set_viewport_dimensions(&mut self, dimensions: ViewportDimensions) {
        self.size = dimensions;
    }
    fn register_shape(&mut self, shape: DistilledShape, bitmap_source: &dyn BitmapSource) -> ShapeHandle {
        self.make_shape(shape, bitmap_source, 1.0, false)
    }
    /// Only Ruffle's graphics register this way, which make a shape again when it was let go of (`shape_kept`).
    fn register_shape_with_scale(&mut self, shape: DistilledShape, bitmap_source: &dyn BitmapSource, scale: f32) -> ShapeHandle {
        self.make_shape(shape, bitmap_source, scale, true)
    }
    fn shape_kept(&mut self, shape: &ShapeHandle) -> bool {
        let Some(s) = (&*shape.0 as &dyn Any).downcast_ref::<Shape>() else { return true };
        s.used.set(self.frames);
        s.mesh.id() != 0 || s.parts.is_empty()
    }
    fn render_offscreen(&mut self, handle: BitmapHandle, commands: CommandList, _quality: StageQuality, bounds: PixelRegion) -> Option<Box<dyn SyncHandle>> {
        let target = picture(&handle)?;
        // Nothing to draw: only a way to read the pixels back later, for Ruffle to drop the CPU's copy.
        if commands.commands.is_empty() {
            return Some(Box::new(Read { handle, region: bounds }));
        }
        if let Some((stamps, clip)) = stamps(&commands.commands) {
            let before = self.check_stamps.then(|| target.texture().read(0, 0, target.size().0, target.size().1));
            if stamp::draw(target, &stamps, clip) {
                if let Some(before) = before {
                    drop(stamps);
                    self.check(target, &before, commands);
                }
                return Some(Box::new(Read { handle, region: bounds }));
            }
        }
        let mut painted = Vec::new();
        if solids(&commands.commands, &mut painted) {
            let before = self.check_stamps.then(|| target.texture().read(0, 0, target.size().0, target.size().1));
            if stamp::fill(target, &painted) {
                drop(painted);
                if let Some(before) = before {
                    self.check(target, &before, commands);
                }
                return Some(Box::new(Read { handle, region: bounds }));
            }
        }
        drop(painted);
        let (id, w, h) = Some(target.target()).map(|t| (t.id, t.w as f32, t.h as f32))?;
        let mut words = Vec::new();
        // Bloons TD 5 makes the map of where towers may go by erasing its land from a filled picture.
        let pass = self.record(commands, w, h, &mut words, true);
        pass.finish(id, None, &mut words);
        host::run(&words);
        Some(Box::new(Read { handle, region: bounds }))
    }
    fn submit_frame(&mut self, clear: Color, commands: CommandList, cache_entries: Vec<BitmapCacheEntry>) {
        self.frames += 1;
        let mut before = Vec::new();
        for entry in cache_entries {
            let Some((id, w, h)) = picture(&entry.handle).map(Picture::target).map(|t| (t.id, t.w as f32, t.h as f32)) else { continue };
            let pass = self.record(entry.commands, w, h, &mut before, false);
            let c = float_color(entry.clear);
            pass.finish(id, Some([c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]]), &mut before);
        }
        let pass = self.record(commands, self.size.width as f32, self.size.height as f32, &mut before, false);
        let c = float_color(clear);
        *self.frame.borrow_mut() = Frame { before, draws: pass.words, clear: [c[0], c[1], c[2], 1.0] };
    }
    fn create_empty_texture(&mut self, width: NonZeroU32, height: NonZeroU32) -> Result<BitmapHandle, Error> {
        let (w, h) = (width.get(), height.get());
        stamp::make_room();
        let texture = Texture::new(w, h);
        // Without room on the GPU it waits packed, for when there is.
        Ok(if texture.id == 0 { Picture::waiting(w, h, &[0]) } else { Picture::uniform(texture, 0) }.handle())
    }
    fn register_bitmap(&mut self, bitmap: Bitmap<'_>) -> Result<BitmapHandle, Error> {
        let bitmap = bitmap.to_rgba();
        stamp::make_room();
        let texture = Texture::with_pixels(bitmap.width(), bitmap.height(), bitmap.data());
        // A new BitmapData is all one colour, which its copy on the CPU can start from.
        let mut pixels = bitmap.data().chunks_exact(4);
        let first = pixels.next().map(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]]));
        let uniform = first.filter(|&c| pixels.all(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]]) == c));
        Ok(match uniform {
            _ if texture.id == 0 && bitmap.width() * bitmap.height() > 0 => {
                Picture::waiting(bitmap.width(), bitmap.height(), bytemuck::cast_slice(bitmap.data()))
            }
            Some(c) => Picture::uniform(texture, c),
            None => Picture::new(texture),
        }
        .handle())
    }
    fn update_texture(&mut self, handle: &BitmapHandle, bitmap: Bitmap<'_>, region: PixelRegion) -> Result<(), Error> {
        if let Some(p) = picture(handle) {
            p.write(region, bitmap.to_rgba().data());
        }
        Ok(())
    }
    fn create_context3d(&mut self, _profile: Context3DProfile) -> Result<Box<dyn Context3D>, Error> {
        Err(Error::Unimplemented("Stage3D".into()))
    }
    fn debug_info(&self) -> Cow<'static, str> {
        "Renderer: vulkan4xenon".into()
    }
    fn name(&self) -> &'static str {
        "xenon"
    }
    fn set_quality(&mut self, quality: StageQuality) {
        apply_quality(self.quality.get().unwrap_or(quality));
    }
    fn compile_pixelbender_shader(&mut self, _shader: PixelBenderShader) -> Result<PixelBenderShaderHandle, Error> {
        Err(Error::Unimplemented("Pixel Bender".into()))
    }
    fn run_pixelbender_shader(
        &mut self,
        _handle: PixelBenderShaderHandle,
        _arguments: &[PixelBenderShaderArgument],
        _target: &PixelBenderTarget,
    ) -> Result<PixelBenderOutput, Error> {
        Err(Error::Unimplemented("Pixel Bender".into()))
    }
    fn resolve_sync_handle(&mut self, handle: Box<dyn SyncHandle>, with_rgba: RgbaBufRead) -> Result<(), Error> {
        let handle: Box<dyn Any> = handle;
        let Ok(read) = handle.downcast::<Read>() else {
            return Err(Error::Unimplemented("Another renderer's handle".into()));
        };
        if let Some(p) = picture(&read.handle) {
            p.read(read.region, with_rgba);
        }
        Ok(())
    }
}
