//! Writes the host's drawing commands (host/gpu.c), for Ruffle's renderer and the launcher alike.

use crate::host::{Mesh, Texture};

const BEGIN: u32 = 1;
const END: u32 = 2;
const DRAW: u32 = 3;
const SCISSOR: u32 = 4;

pub const WIDTH: f32 = 1280.0;
pub const HEIGHT: f32 = 720.0;

#[derive(Clone, Copy, PartialEq)]
#[repr(u32)]
pub enum Shader {
    Color = 0,
    Plain = 1,
    Bitmap = 2,
    Gradient = 3,
}
#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(u32)]
pub enum Blend {
    Normal = 0,
    Add = 1,
    Subtract = 2,
    Multiply = 3,
    Screen = 4,
    Lighten = 5,
    Erase = 6,
    Alpha = 7,
    Invert = 8,
}
#[derive(Clone, Copy, PartialEq)]
#[repr(u32)]
pub enum Mask {
    None = 0,
    Draw = 1,
    Inside = 2,
    Clear = 3,
}
pub const SMOOTH: u32 = 1;
pub const REPEAT: u32 = 2;

/// x' = a x + c y + tx, y' = b x + d y + ty.
#[derive(Clone, Copy)]
pub struct Affine {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub tx: f32,
    pub ty: f32,
}
impl Affine {
    pub const IDENTITY: Self = Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 };
    pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { a: w, b: 0.0, c: 0.0, d: h, tx: x, ty: y }
    }
}

pub struct Draw<'a> {
    pub shader: Shader,
    pub blend: Blend,
    pub mask: Mask,
    pub stencil: u32,
    pub mesh: &'a Mesh,
    pub first: u32,
    pub count: u32,
    pub texture: u32,
    pub sampler: u32,
    pub shape: Affine,
    pub uv: Affine,
    pub multiply: [f32; 4],
    pub add: [f32; 4],
    pub gradient: [f32; 4],
}

/// One pass's draws, to the screen or a texture.
pub struct Pass {
    pub words: Vec<u32>,
    pub w: f32,
    pub h: f32,
    pub stencil: bool,
}
impl Pass {
    pub fn new(w: f32, h: f32) -> Self {
        Self { words: Vec::new(), w, h, stencil: false }
    }
    pub fn draw(&mut self, d: &Draw) {
        if d.count == 0 || d.mesh.id() == 0 {
            return;
        }
        self.stencil |= d.mask != Mask::None;
        let (sx, sy) = (2.0 / self.w, 2.0 / self.h);
        let state = d.shader as u32 | (d.blend as u32) << 8 | (d.mask as u32) << 16 | d.sampler << 24;
        self.words.extend([DRAW, state, d.mesh.id(), d.first, d.count, d.texture, d.stencil]);
        let s = &d.shape;
        let floats = [
            [s.a * sx, s.b * sy, s.c * sx, s.d * sy],
            [s.tx * sx - 1.0, s.ty * sy - 1.0, d.uv.tx, d.uv.ty],
            [d.uv.a, d.uv.b, d.uv.c, d.uv.d],
            d.multiply,
            d.add,
            d.gradient,
        ];
        self.words.extend(floats.as_flattened().iter().map(|f| f.to_bits()));
    }
    pub fn scissor(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.words.extend([SCISSOR, x.max(0.0) as u32, y.max(0.0) as u32, w.max(0.0) as u32, h.max(0.0) as u32]);
    }
    pub fn no_scissor(&mut self) {
        self.scissor(0.0, 0.0, self.w, self.h);
    }
    /// The pass whole: into a texture, or the screen for 0. With no colour it draws over what's there.
    pub fn finish(self, target: u32, clear: Option<[f32; 4]>, out: &mut Vec<u32>) {
        let flags = clear.is_some() as u32 | (self.stencil as u32) << 1;
        out.extend([BEGIN, target, flags]);
        out.extend(clear.unwrap_or_default().map(f32::to_bits));
        out.extend(self.words);
        out.push(END);
    }
}

/// A square from 0 to 1, white.
pub struct Square(Mesh);
impl Square {
    pub fn new() -> Self {
        let v = |x: f32, y: f32| [x.to_bits(), y.to_bits(), u32::MAX];
        Self(Mesh::new(&[v(0.0, 0.0), v(1.0, 0.0), v(1.0, 1.0), v(0.0, 1.0)], &[0, 1, 2, 0, 2, 3]))
    }
    pub fn fill(&self, shape: Affine, color: [f32; 4]) -> Draw<'_> {
        Draw {
            shader: Shader::Color,
            blend: Blend::Normal,
            mask: Mask::None,
            stencil: 0,
            mesh: &self.0,
            first: 0,
            count: 6,
            texture: 0,
            sampler: 0,
            shape,
            uv: Affine::IDENTITY,
            multiply: color,
            add: [0.0; 4],
            gradient: [0.0; 4],
        }
    }
    pub fn image(&self, shape: Affine, texture: &Texture, color: [f32; 4]) -> Draw<'_> {
        let shader = if color == [1.0; 4] { Shader::Plain } else { Shader::Bitmap };
        Draw { shader, texture: texture.id, sampler: SMOOTH, ..self.fill(shape, color) }
    }
}

thread_local!(static SQUARE: Square = Square::new());
/// Puts all of `part` in `target` at `x`, `y`, as it is: what's there is erased first, as drawing over leaves what's
/// under where `part` isn't opaque.
pub fn replace(target: &Texture, part: &Texture, x: u32, y: u32) {
    let shape = Affine::rect(x as f32, y as f32, part.w as f32, part.h as f32);
    let mut words = Vec::new();
    SQUARE.with(|square| {
        let mut pass = Pass::new(target.w as f32, target.h as f32);
        pass.draw(&Draw { blend: Blend::Erase, ..square.fill(shape, [1.0; 4]) });
        pass.draw(&Draw { sampler: 0, ..square.image(shape, part, [1.0; 4]) });
        pass.finish(target.id, None, &mut words);
    });
    crate::host::run(&words);
}
/// Copies the part of `from` at `x`, `y` that's `to`'s size to all of `to`, as it is.
pub fn crop(from: &Texture, to: &Texture, x: u32, y: u32) {
    let (w, h) = (from.w as f32, from.h as f32);
    let uv = Affine { a: to.w as f32 / w, b: 0.0, c: 0.0, d: to.h as f32 / h, tx: x as f32 / w, ty: y as f32 / h };
    let mut words = Vec::new();
    SQUARE.with(|square| {
        let mut pass = Pass::new(to.w as f32, to.h as f32);
        let shape = Affine::rect(0.0, 0.0, to.w as f32, to.h as f32);
        pass.draw(&Draw { sampler: 0, uv, ..square.image(shape, from, [1.0; 4]) });
        pass.finish(to.id, Some([0.0; 4]), &mut words);
    });
    crate::host::run(&words);
}
