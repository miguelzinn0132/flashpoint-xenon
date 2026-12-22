//! Text as textures: each string is drawn once by the CPU and kept while it's on screen.

use crate::gfx::{Affine, Pass, Square};
use crate::host::Texture;
use ab_glyph::{Font, FontArc, FontRef, FontVec, Glyph, GlyphId, PxScale, ScaleFont, point};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Align {
    Left,
    Center,
    Right,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Style {
    /// The em's height in pixels.
    pub size: u32,
    pub bold: bool,
    pub align: Align,
    /// Lines past this end in an ellipsis.
    pub lines: u32,
}
pub const fn style(size: u32) -> Style {
    Style { size, bold: false, align: Align::Left, lines: 1 }
}
impl Style {
    pub const fn bold(mut self) -> Self {
        self.bold = true;
        self
    }
    pub const fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }
    pub const fn lines(mut self, lines: u32) -> Self {
        self.lines = lines;
        self
    }
    pub fn line_height(&self) -> f32 {
        (self.size as f32 * 1.24).round()
    }
}

struct Drawn {
    texture: Texture,
    width: f32,
    height: f32,
    used: u32,
}
pub struct Text {
    regular: FontArc,
    bold: FontArc,
    /// fonts/fallback.ttf, for letters Carlito lacks, such as Japanese.
    fallback: Option<FontArc>,
    drawn: HashMap<(String, Style, u32), Drawn>,
    frame: u32,
}
type Line = (Vec<(char, f32)>, f32);

impl Text {
    pub fn new() -> Self {
        let font = |data: &'static [u8]| FontArc::from(FontRef::try_from_slice(data).expect("a font of the build's own"));
        Self {
            regular: font(include_bytes!("../../assets/Carlito-Regular.ttf")),
            bold: font(include_bytes!("../../assets/Carlito-Bold.ttf")),
            fallback: std::fs::read("/fonts/fallback.ttf").ok().and_then(|d| FontVec::try_from_vec(d).ok()).map(FontArc::from),
            drawn: HashMap::new(),
            frame: 0,
        }
    }
    pub fn end_frame(&mut self) {
        self.frame += 1;
        let now = self.frame;
        self.drawn.retain(|_, d| now - d.used < 90);
    }
    fn glyph(&self, c: char, s: Style) -> (&FontArc, GlyphId, PxScale) {
        let main = if s.bold { &self.bold } else { &self.regular };
        let mut font = main;
        if main.glyph_id(c).0 == 0
            && let Some(f) = &self.fallback
            && f.glyph_id(c).0 != 0
        {
            font = f;
        }
        let em = font.units_per_em().unwrap_or(1000.0);
        (font, font.glyph_id(c), PxScale::from(s.size as f32 * font.height_unscaled() / em))
    }
    fn advance(&self, c: char, s: Style) -> f32 {
        let (font, id, scale) = self.glyph(c, s);
        font.as_scaled(scale).h_advance(id)
    }
    /// How far text reaches on a line of its own, spaces at its end and all.
    pub fn reach(&self, text: &str, s: Style) -> f32 {
        text.chars().map(|c| self.advance(c, s)).sum()
    }
    fn wrap(&self, text: &str, s: Style, width: f32) -> Vec<Line> {
        let mut lines: Vec<Line> = Vec::new();
        for paragraph in text.split('\n') {
            let mut line: Line = (Vec::new(), 0.0);
            for word in paragraph.split_inclusive(' ') {
                let letters: Vec<(char, f32)> = word.chars().filter(|c| !c.is_control()).map(|c| (c, self.advance(c, s))).collect();
                let whole: f32 = letters.iter().filter(|l| l.0 != ' ').map(|l| l.1).sum();
                if !line.0.is_empty() && line.1 + whole > width {
                    lines.push(std::mem::take(&mut line));
                }
                for l in letters {
                    if line.1 + l.1 > width && l.0 != ' ' && !line.0.is_empty() {
                        lines.push(std::mem::take(&mut line));
                    }
                    line.1 += l.1;
                    line.0.push(l);
                }
                if lines.len() > s.lines as usize {
                    break;
                }
            }
            lines.push(line);
        }
        if lines.len() > s.lines as usize {
            lines.truncate(s.lines as usize);
            if let Some(last) = lines.last_mut() {
                let dots = self.advance('…', s);
                while last.1 + dots > width || last.0.last().is_some_and(|l| l.0 == ' ') {
                    let Some(l) = last.0.pop() else { break };
                    last.1 -= l.1;
                }
                last.0.push(('…', dots));
                last.1 += dots;
            }
        }
        for line in &mut lines {
            while line.0.last().is_some_and(|l| l.0 == ' ') {
                line.1 -= line.0.pop().map_or(0.0, |l| l.1);
            }
        }
        lines
    }
    fn make(&self, text: &str, s: Style, width: f32) -> Drawn {
        let lines = self.wrap(text, s, width);
        let widest = lines.iter().map(|l| l.1).fold(0.0, f32::max);
        // Aligned text is drawn in a box as wide as it was given.
        let room = if s.align == Align::Left { widest } else { width };
        let (w, h) = ((room.ceil() as u32 + 2).clamp(1, 2048), ((lines.len() as f32 * s.line_height()) as u32 + 4).clamp(1, 2048));
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        for (n, line) in lines.iter().enumerate() {
            let mut x = match s.align {
                Align::Left => 0.0,
                Align::Center => ((room - line.1) / 2.0).round(),
                Align::Right => room - line.1,
            };
            let base = (n as f32 * s.line_height() + s.size as f32 * 0.95).round();
            for &(c, advance) in &line.0 {
                let (font, id, scale) = self.glyph(c, s);
                let glyph = Glyph { id, scale, position: point(x, base) };
                x += advance;
                let Some(outline) = font.outline_glyph(glyph) else { continue };
                let min = outline.px_bounds().min;
                outline.draw(|gx, gy, cover| {
                    let (px, py) = (min.x as i32 + gx as i32, min.y as i32 + gy as i32);
                    if px >= 0 && py >= 0 && (px as u32) < w && (py as u32) < h {
                        let at = ((py as u32 * w + px as u32) * 4) as usize;
                        let v = ((cover.min(1.0) * 255.0) as u8).max(pixels[at]);
                        pixels[at..at + 4].fill(v);
                    }
                });
            }
        }
        Drawn { texture: Texture::with_pixels(w, h, &pixels), width: widest, height: lines.len() as f32 * s.line_height(), used: 0 }
    }
    /// The text's width and height, wrapped to `width`.
    pub fn measure(&mut self, text: &str, s: Style, width: f32) -> (f32, f32) {
        let key = (text.to_string(), s, width as u32);
        if !self.drawn.contains_key(&key) {
            let d = self.make(text, s, width);
            self.drawn.insert(key.clone(), d);
        }
        let d = self.drawn.get_mut(&key).expect("just put there");
        d.used = self.frame;
        (d.width, d.height)
    }
    #[expect(clippy::too_many_arguments)]
    pub fn draw(&mut self, pass: &mut Pass, square: &Square, text: &str, s: Style, x: f32, y: f32, width: f32, color: [f32; 4]) -> (f32, f32) {
        if text.is_empty() {
            return (0.0, 0.0);
        }
        let size = self.measure(text, s, width);
        let d = &self.drawn[&(text.to_string(), s, width as u32)];
        let shape = Affine::rect(x.round(), y.round(), d.texture.w as f32, d.texture.h as f32);
        pass.draw(&square.image(shape, &d.texture, color));
        size
    }
}
