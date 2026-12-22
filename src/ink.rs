//! Liquid ink: the theme behind a space's bars and sidebar.
//!
//! While it is being painted a small fluid simulation runs on the graphics
//! chip (`Studio`). When it dries the result is an ordinary picture, and the
//! simulation is gone: a dry theme costs nothing.

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_core_foundation::{CFData, CFRetained, CGSize};
use objc2_core_graphics::*;
use objc2_foundation::NSString;
use objc2_metal::*;
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::time::Instant;

/// The ink picture's size. Its shape is fixed; windows show the middle of it.
pub const W: usize = 1920;
pub const H: usize = 1200;
const ASPECT: f32 = 1.6;
const FLOW_W: usize = 256;
const FLOW_H: usize = 160;
const UNDOS: usize = 5;

pub const DYES: [u32; 10] = [0xF2ECE2, 0xF2777A, 0xF99157, 0xFFCC66, 0x99CC99, 0x4FC3B8, 0x74A7FF, 0x8D7BEA, 0xD982B5, 0x14162E];
pub const TEXTURES: usize = 4;

/// How ink is kept readable behind text. `[false]` is dark ink with light
/// text, `[true]` the reverse: a veil over the ink (white or black, and how
/// strong), then the strength of the text for names, labels, hints.
pub const VEIL: [(f64, f64); 2] = [(0.0, 0.2), (1.0, 0.2)];
pub const TEXT: [f64; 3] = [1.0, 0.9, 0.76];

/// Text on ink of this average hue (OKLab a and b): a deep or a pale shade of
/// the ink's own color, not grey.
pub fn text(day: bool, hue: [f64; 2]) -> [f64; 3] {
    if day { shade(0.2, 0.05, hue) } else { shade(0.995, 0.012, hue) }
}

/// The selected tab: a light pill on any ink, and the dark text on it.
pub fn pill(hue: [f64; 2]) -> ([f64; 3], [f64; 3]) {
    (shade(0.965, 0.012, hue), shade(0.24, 0.05, hue))
}

/// A color of lightness `l` towards `hue`, at most `most` colorful.
fn shade(l: f64, most: f64, [a, b]: [f64; 2]) -> [f64; 3] {
    let k = (most / a.hypot(b).max(1e-6)).min(0.8);
    let (a, b) = (a * k, b * k);
    let [x, y, z] = [l + 0.3963 * a + 0.2158 * b, l - 0.1056 * a - 0.0639 * b, l - 0.0895 * a - 1.2915 * b].map(|v| v * v * v);
    [4.0767 * x - 3.3077 * y + 0.2310 * z, -1.2684 * x + 2.6098 * y - 0.3413 * z, -0.0042 * x - 0.7034 * y + 1.7076 * z]
        .map(|v| if v <= 0.0031308 { 12.92 * v.max(0.0) } else { (1.055 * v.powf(1.0 / 2.4) - 0.055).min(1.0) })
}

/// The average hue of a picture where the chrome is: its left and its top.
pub fn hue(picture: &CGImage) -> [f64; 2] {
    let mut px = [0u8; 16 * 10 * 4];
    let info = CGBitmapInfo(CGImageAlphaInfo::NoneSkipFirst.0 | CGImageByteOrderInfo::Order32Little.0);
    let ctx = unsafe { objc2_core_graphics::CGBitmapContextCreate(px.as_mut_ptr() as *mut c_void, 16, 10, 8, 64, srgb().as_deref(), info.0) };
    objc2_core_graphics::CGContext::draw_image(ctx.as_deref(), objc2_core_foundation::CGRect::new(objc2_core_foundation::CGPoint::new(0.0, 0.0), objc2_core_foundation::CGSize::new(16.0, 10.0)), Some(picture));
    drop(ctx);
    let (mut a, mut b, mut n) = (0.0, 0.0, 0.0);
    for (_, p) in px.chunks(4).enumerate().filter(|(i, _)| i % 16 < 3 || *i < 16) {
        let c = lab(u32::from(p[2]) << 16 | u32::from(p[1]) << 8 | u32::from(p[0]));
        (a, b, n) = (a + c[1] as f64, b + c[2] as f64, n + 1.0);
    }
    [a / n, b / n]
}

/// Seconds the ink takes to set.
const SETS: f32 = 5.5;

/// 0xRRGGBB to OKLab, where two inks mix cleanly instead of going grey.
pub fn lab(hex: u32) -> [f32; 3] {
    let c = |shift: u32| {
        let v = ((hex >> shift) & 0xFF) as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (c(16), c(8), c(0));
    let l = (0.4122 * r + 0.5363 * g + 0.0515 * b).cbrt();
    let m = (0.2119 * r + 0.6807 * g + 0.1074 * b).cbrt();
    let s = (0.0883 * r + 0.2817 * g + 0.6300 * b).cbrt();
    [0.2105 * l + 0.7936 * m - 0.0041 * s, 1.978 * l - 2.4286 * m + 0.4506 * s, 0.0259 * l + 0.7828 * m - 0.8087 * s]
}

/// Small, quick random numbers (xorshift); looks only.
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed | 1)
    }
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn range(&mut self, a: f32, b: f32) -> f32 {
        a + self.next() * (b - a)
    }
    pub fn below(&mut self, n: usize) -> usize {
        ((self.next() * n as f32) as usize).min(n - 1)
    }
}

/// What the controls are set to.
#[derive(Clone)]
pub struct Settings {
    /// 0 is honey, 1 is water: how far ink runs, and how much it swirls.
    pub flow: f32,
    pub size: f32,
    pub dye: usize,
    /// 0 is nearly black, 1 pale; in the middle the ink is left alone.
    pub light: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { flow: 0.35, size: 0.45, dye: 7, light: 0.5 }
    }
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Uniforms {
    c: [f32; 4],
    ring: [[f32; 4]; 6],
    at: [f32; 2],
    f: [f32; 2],
    r: f32,
    add: f32,
    dt: f32,
    drag: f32,
    drift: f32,
    t: f32,
    k: f32,
    dry: f32,
    day: f32,
    light: f32,
    pad: [f32; 2],
}

impl Default for Uniforms {
    fn default() -> Self {
        let mut u: Uniforms = unsafe { std::mem::zeroed() };
        u.ring = [[0.0, 0.0, 9.0, 0.0]; 6];
        u
    }
}

/// What lies over the ink behind the chrome (a shade and its strength): the
/// veil that calms it for text and, below full `opacity`, plain chrome.
pub fn cover(opacity: f64, day: bool) -> (f64, f64) {
    let ((shade, veil), plain) = (VEIL[day as usize], if day { 0.95 } else { 0.06 });
    // At the least there is still a trace of it.
    let ink = 0.04 + 0.96 * opacity.clamp(0.0, 1.0);
    let strength = 1.0 - ink * (1.0 - veil);
    ((plain * (1.0 - ink) * (1.0 - veil) + shade * veil) / strength, strength)
}

/// How bright ink of brightness `l` looks with the light knob at `light`.
fn lit(l: f32, light: f32) -> f32 {
    let (down, up) = ((1.0 - light * 2.0).clamp(0.0, 1.0), (light * 2.0 - 1.0).clamp(0.0, 1.0));
    let l = l * (1.0 - 0.68 * down);
    l + (0.98 - l) * up * 0.78
}

type Tex = Retained<ProtocolObject<dyn MTLTexture>>;
type Pipe = Retained<ProtocolObject<dyn MTLRenderPipelineState>>;
type Buf = Retained<ProtocolObject<dyn MTLCommandBuffer>>;

/// A picture that is redrawn from itself: read `a`, write `b`, swap.
struct Pair {
    a: Tex,
    b: Tex,
}
impl Pair {
    fn swap(&mut self) {
        std::mem::swap(&mut self.a, &mut self.b);
    }
}

struct Pipes {
    fill: Pipe,
    fill_flow: Pipe,
    copy: Pipe,
    level: Pipe,
    flow: Pipe,
    push: Pipe,
    spin: Pipe,
    eddy: Pipe,
    gap: Pipe,
    press: Pipe,
    even: Pipe,
    well: Pipe,
    wet: Pipe,
    carry: Pipe,
    show: Pipe,
    pack: Pipe,
    unpack: Pipe,
    peek: Pipe,
}

struct Drop {
    at: [f32; 2],
    c: [f32; 3],
    area: f32,
    goal: f32,
    held: bool,
}

/// The finished picture: as seen, and the ink itself so it can be wetted
/// again later. Both `W` x `H`, four bytes a pixel.
pub struct Dry {
    pub seen: Vec<u8>,
    pub ink: Vec<u8>,
}

pub struct Studio {
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    pipes: Pipes,
    pub layer: Retained<CAMetalLayer>,
    ink: Pair,
    vel: Pair,
    prs: Pair,
    tmp: Tex,
    tiny: Tex,
    undo: Vec<Tex>,
    pub set: Settings,
    drops: Vec<Drop>,
    /// Drops still to fall by themselves: seconds left, where, which dye, size.
    due: Vec<(f32, [f32; 2], usize, f32)>,
    rings: Vec<[f32; 4]>,
    rng: Rng,
    clock: f32,
    last: Instant,
    count: u32,
    /// Wetness of the wettest spot, 0 to 1.
    pub wetness: f32,
    day: f32,
    /// The ink is bright enough for dark text.
    pub want_day: bool,
    /// Brightness of the ink behind text, before the light knob.
    bright: Option<f32>,
    looking: Option<Buf>,
    /// Milliseconds between the last frames, and the chip's time for each.
    pub frames: Vec<f32>,
    pub gpu: Vec<f32>,
}

fn texture(device: &ProtocolObject<dyn MTLDevice>, format: MTLPixelFormat, w: usize, h: usize, shared: bool) -> Option<Tex> {
    let d = unsafe { MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(format, w, h, false) };
    d.setUsage(MTLTextureUsage::ShaderRead | MTLTextureUsage::RenderTarget);
    d.setStorageMode(if shared { MTLStorageMode::Shared } else { MTLStorageMode::Private });
    device.newTextureWithDescriptor(&d)
}

fn whole(w: usize, h: usize) -> MTLRegion {
    MTLRegion { origin: MTLOrigin { x: 0, y: 0, z: 0 }, size: MTLSize { width: w, height: h, depth: 1 } }
}

impl Studio {
    /// `kept` is ink saved earlier; otherwise the sheet starts as `back`.
    pub fn new(kept: Option<&[u8]>, back: [f32; 3], day: bool, seed: u64) -> Result<Studio, String> {
        let device = MTLCreateSystemDefaultDevice().ok_or("no graphics device")?;
        let queue = device.newCommandQueue().ok_or("no command queue")?;
        let lib = device.newLibraryWithSource_options_error(&NSString::from_str(include_str!("ink.metal")), None).map_err(|e| e.localizedDescription().to_string())?;
        let full = lib.newFunctionWithName(&NSString::from_str("full")).ok_or("no vertex function")?;
        let pipe = |name: &str, format: MTLPixelFormat| -> Result<Pipe, String> {
            let f = lib.newFunctionWithName(&NSString::from_str(name)).ok_or(format!("no function {name}"))?;
            let d = MTLRenderPipelineDescriptor::new();
            d.setVertexFunction(Some(&full));
            d.setFragmentFunction(Some(&f));
            unsafe { d.colorAttachments().objectAtIndexedSubscript(0) }.setPixelFormat(format);
            device.newRenderPipelineStateWithDescriptor_error(&d).map_err(|e| e.localizedDescription().to_string())
        };
        use MTLPixelFormat as F;
        let pipes = Pipes {
            fill: pipe("fill", F::RGBA16Float)?,
            fill_flow: pipe("fill", F::RG16Float)?,
            copy: pipe("copy", F::RGBA16Float)?,
            level: pipe("level", F::RGBA16Float)?,
            flow: pipe("flow", F::RG16Float)?,
            push: pipe("push", F::RG16Float)?,
            spin: pipe("spin", F::R16Float)?,
            eddy: pipe("eddy", F::RG16Float)?,
            gap: pipe("gap", F::R16Float)?,
            press: pipe("press", F::R16Float)?,
            even: pipe("even", F::RG16Float)?,
            well: pipe("well", F::RGBA16Float)?,
            wet: pipe("wet", F::RGBA16Float)?,
            carry: pipe("carry", F::RGBA16Float)?,
            show: pipe("show", F::BGRA8Unorm)?,
            pack: pipe("pack", F::BGRA8Unorm)?,
            unpack: pipe("unpack", F::RGBA16Float)?,
            peek: pipe("peek", F::BGRA8Unorm)?,
        };
        let make = |f, w, h, shared| texture(&device, f, w, h, shared).ok_or("no texture");
        let pair = |f, w, h| -> Result<Pair, String> { Ok(Pair { a: make(f, w, h, false)?, b: make(f, w, h, false)? }) };
        let layer = CAMetalLayer::new();
        layer.setDevice(Some(&device));
        layer.setPixelFormat(F::BGRA8Unorm);
        layer.setColorspace(srgb().as_deref());
        layer.setDrawableSize(CGSize::new(W as f64, H as f64));
        layer.setOpaque(true);
        let me = Studio {
            ink: pair(F::RGBA16Float, W, H)?,
            vel: pair(F::RG16Float, FLOW_W, FLOW_H)?,
            prs: pair(F::R16Float, FLOW_W, FLOW_H)?,
            tmp: make(F::R16Float, FLOW_W, FLOW_H, false)?,
            tiny: make(F::BGRA8Unorm, 16, 10, true)?,
            device,
            queue,
            pipes,
            layer,
            undo: Vec::new(),
            set: Settings::default(),
            drops: Vec::new(),
            due: Vec::new(),
            rings: Vec::new(),
            rng: Rng::new(seed),
            clock: 0.0,
            last: Instant::now(),
            count: 0,
            wetness: 0.0,
            day: if day { 1.0 } else { 0.0 },
            want_day: day,
            bright: None,
            looking: None,
            frames: Vec::new(),
            gpu: Vec::new(),
        };
        let cmd = me.begin();
        me.still_water(&cmd);
        match kept.filter(|k| k.len() == W * H * 4) {
            Some(bytes) => {
                let from = texture(&me.device, F::BGRA8Unorm, W, H, true).ok_or("no texture")?;
                unsafe { from.replaceRegion_mipmapLevel_withBytes_bytesPerRow(whole(W, H), 0, NonNull::new(bytes.as_ptr() as *mut c_void).unwrap(), W * 4) };
                me.pass(&cmd, &me.pipes.unpack, &me.ink.a, &[&from], Uniforms::default());
            }
            None => me.pass(&cmd, &me.pipes.fill, &me.ink.a, &[], Uniforms { c: [back[0], back[1], back[2], 0.0], ..Default::default() }),
        }
        cmd.commit();
        Ok(me)
    }

    fn begin(&self) -> Buf {
        self.queue.commandBuffer().expect("a command buffer")
    }

    fn pass(&self, cmd: &ProtocolObject<dyn MTLCommandBuffer>, pipe: &Pipe, to: &ProtocolObject<dyn MTLTexture>, from: &[&Tex], u: Uniforms) {
        let d = MTLRenderPassDescriptor::new();
        let c = unsafe { d.colorAttachments().objectAtIndexedSubscript(0) };
        c.setTexture(Some(to));
        c.setLoadAction(MTLLoadAction::DontCare);
        c.setStoreAction(MTLStoreAction::Store);
        let Some(e) = cmd.renderCommandEncoderWithDescriptor(&d) else { return };
        e.setRenderPipelineState(pipe);
        unsafe {
            e.setFragmentBytes_length_atIndex(NonNull::from(&u).cast(), size_of::<Uniforms>(), 0);
            for (i, t) in from.iter().enumerate() {
                e.setFragmentTexture_atIndex(Some(t), i);
            }
            e.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3);
        }
        e.endEncoding();
    }

    fn still_water(&self, cmd: &ProtocolObject<dyn MTLCommandBuffer>) {
        for t in [&self.vel.a, &self.vel.b] {
            self.pass(cmd, &self.pipes.fill_flow, t, &[], Uniforms::default());
        }
        for t in [&self.prs.a, &self.prs.b] {
            self.pass(cmd, &self.pipes.gap, t, &[&self.vel.a], Uniforms::default());
        }
    }

    fn push(&mut self, cmd: &ProtocolObject<dyn MTLCommandBuffer>, at: [f32; 2], f: [f32; 2], r: f32) {
        self.pass(cmd, &self.pipes.push, &self.vel.b, &[&self.vel.a], Uniforms { at, f, r, ..Default::default() });
        self.vel.swap();
    }

    fn step(&mut self, cmd: &ProtocolObject<dyn MTLCommandBuffer>, dt: f32) {
        self.clock += dt;
        // Thick ink stops where it is put; thin ink runs on and curls.
        let flow = self.set.flow;
        let drag = 5.0 * 0.1f32.powf(flow);
        let swirl = 1.8 * flow.powf(1.6);
        let open = 0.7 + 1.0 * flow;
        for d in &mut self.due {
            d.0 -= dt;
        }
        while let Some(i) = self.due.iter().position(|d| d.0 <= 0.0) {
            let (_, at, dye, size) = self.due.swap_remove(i);
            self.land(at, dye, size, false);
        }
        let mut drops = std::mem::take(&mut self.drops);
        for d in &mut drops {
            if d.held {
                d.goal += dt * 0.012 * (1.0 + self.set.size);
            }
            let add = (d.goal - d.area) * (1.0 - (-dt * open).exp());
            if add <= 0.0 {
                continue;
            }
            d.area += add;
            let r = d.area.sqrt();
            self.pass(cmd, &self.pipes.well, &self.ink.b, &[&self.ink.a], Uniforms { at: d.at, c: [d.c[0], d.c[1], d.c[2], 1.0], add, r, ..Default::default() });
            self.ink.swap();
            // The rim breaks into tendrils while the drop is still opening.
            if self.rng.next() < dt * 13.0 {
                let a = self.rng.range(0.0, std::f32::consts::TAU);
                let f = self.rng.range(0.05, 0.2) * swirl * (add * 900.0).min(1.0);
                let (tx, ty) = (a + self.rng.range(-1.0, 1.0), a + self.rng.range(-1.0, 1.0));
                let wide = self.rng.range(0.05, 0.11);
                self.push(cmd, [d.at[0] + a.cos() * r / ASPECT, d.at[1] + a.sin() * r], [tx.cos() * f, ty.sin() * f], wide);
            }
        }
        drops.retain(|d| d.held || d.goal - d.area > d.goal * 0.015);
        self.drops = drops;

        self.pass(cmd, &self.pipes.flow, &self.vel.b, &[&self.vel.a, &self.ink.a], Uniforms { dt, drag, drift: 0.05 * swirl, t: self.clock, ..Default::default() });
        self.vel.swap();
        self.pass(cmd, &self.pipes.spin, &self.tmp, &[&self.vel.a], Uniforms::default());
        self.pass(cmd, &self.pipes.eddy, &self.vel.b, &[&self.vel.a, &self.tmp], Uniforms { k: 0.05 * swirl, ..Default::default() });
        self.vel.swap();
        self.pass(cmd, &self.pipes.gap, &self.tmp, &[&self.vel.a], Uniforms::default());
        for _ in 0..18 {
            self.pass(cmd, &self.pipes.press, &self.prs.b, &[&self.prs.a, &self.tmp], Uniforms::default());
            self.prs.swap();
        }
        self.pass(cmd, &self.pipes.even, &self.vel.b, &[&self.vel.a, &self.prs.a], Uniforms { dt, ..Default::default() });
        self.vel.swap();
        self.pass(cmd, &self.pipes.carry, &self.ink.b, &[&self.ink.a, &self.vel.a], Uniforms { dt, dry: 1.0 / SETS, ..Default::default() });
        self.ink.swap();
    }

    fn looks(&self) -> Uniforms {
        let mut u = Uniforms { day: self.day, light: self.set.light, ..Default::default() };
        for (to, r) in u.ring.iter_mut().zip(&self.rings) {
            *to = *r;
        }
        u
    }

    /// Something is still moving, or about to.
    pub fn alive(&self) -> bool {
        self.wetness > 0.004 || self.busy() || !self.rings.is_empty() || self.looking.is_some() || (self.day - self.want_day as u8 as f32).abs() > 0.001
    }

    pub fn busy(&self) -> bool {
        !self.drops.is_empty() || !self.due.is_empty()
    }

    /// Read the last tiny average, if the chip has finished it.
    fn look(&mut self, wait: bool) {
        let Some(cmd) = &self.looking else { return };
        if wait {
            cmd.waitUntilCompleted();
        } else if cmd.status() != MTLCommandBufferStatus::Completed {
            return;
        }
        self.gpu.push(((cmd.GPUEndTime() - cmd.GPUStartTime()) * 1000.0) as f32);
        if self.gpu.len() > 60 {
            self.gpu.remove(0);
        }
        self.looking = None;
        let mut px = [0u8; 16 * 10 * 4];
        unsafe { self.tiny.getBytes_bytesPerRow_fromRegion_mipmapLevel(NonNull::new(px.as_mut_ptr() as *mut c_void).unwrap(), 64, whole(16, 10), 0) };
        let (mut light, mut n, mut wet) = (0.0, 0.0, 0.0f32);
        // Blue first in memory: brightness is the third byte. What counts is
        // where text sits: the left side and the top row.
        for (i, p) in px.chunks(4).enumerate() {
            wet = wet.max(p[3] as f32 / 255.0);
            if i % 16 < 3 || i < 16 {
                light += p[2] as f32 / 255.0;
                n += 1.0;
            }
        }
        self.wetness = wet;
        self.bright = Some(light / n);
        self.judge();
    }

    fn judge(&mut self) {
        if let Some(b) = self.bright {
            self.want_day = lit(b, self.set.light) > if self.want_day { 0.56 } else { 0.68 };
        }
    }

    pub fn set_light(&mut self, light: f32) {
        self.set.light = light;
        self.judge();
    }

    /// One frame on screen. False once everything is dry and still.
    pub fn tick(&mut self) -> bool {
        let gap = self.last.elapsed().as_secs_f32();
        self.last = Instant::now();
        if gap < 0.1 {
            self.frames.push(gap * 1000.0);
            if self.frames.len() > 240 {
                self.frames.remove(0);
            }
        }
        let dt = gap.clamp(0.001, 0.033);
        self.look(false);
        let cmd = self.begin();
        if self.wetness > 0.0 || self.busy() {
            self.step(&cmd, dt);
        }
        for r in &mut self.rings {
            r[2] += dt;
        }
        self.rings.retain(|r| r[2] < 2.2);
        self.day += (self.want_day as u8 as f32 - self.day).clamp(-dt * 2.5, dt * 2.5);
        self.draw(&cmd);
        self.count += 1;
        let peek = self.looking.is_none() && self.count % 6 == 0;
        if peek {
            self.pass(&cmd, &self.pipes.peek, &self.tiny, &[&self.ink.a], Uniforms::default());
        }
        cmd.commit();
        if peek {
            self.looking = Some(cmd);
        }
        self.alive()
    }

    fn draw(&self, cmd: &ProtocolObject<dyn MTLCommandBuffer>) {
        if let Some(d) = self.layer.nextDrawable() {
            self.pass(cmd, &self.pipes.show, &d.texture(), &[&self.ink.a], self.looks());
            cmd.presentDrawable(ProtocolObject::from_ref(&*d));
        }
    }

    /// Show the ink as it is now, without moving it.
    pub fn redraw(&mut self) {
        let cmd = self.begin();
        self.pass(&cmd, &self.pipes.peek, &self.tiny, &[&self.ink.a], Uniforms::default());
        self.draw(&cmd);
        cmd.commit();
        self.looking = Some(cmd);
        self.last = Instant::now();
    }

    // ---- hands -----------------------------------------------------------

    fn land(&mut self, at: [f32; 2], dye: usize, size: f32, held: bool) {
        let goal = (0.004 + 0.071 * size.powf(1.4)) * self.rng.range(0.85, 1.15);
        self.drops.push(Drop { at, c: lab(DYES[dye]), area: 0.0, goal, held });
        self.rings.push([at[0], at[1], 0.0, 0.7 + 0.6 * size]);
        if self.rings.len() > 6 {
            self.rings.remove(0);
        }
        self.wetness = 1.0;
    }

    /// Let a drop of the chosen ink fall; `held` keeps pouring until `lift`.
    pub fn drop_at(&mut self, at: [f32; 2], held: bool) {
        self.land(at, self.set.dye, self.set.size, held);
    }

    pub fn lift(&mut self) {
        for d in &mut self.drops {
            d.held = false;
        }
    }

    /// Drag the ink from one point to another, wetting it on the way.
    pub fn stir(&mut self, from: [f32; 2], to: [f32; 2]) {
        let (dx, dy) = ((to[0] - from[0]) * ASPECT, to[1] - from[1]);
        let far = dx.hypot(dy).max(1e-4);
        // Thick ink is dragged along harder, or it would hardly follow.
        let gain = (20.0 - 8.0 * self.set.flow).min(1.6 / far);
        let n = (1 + (far / 0.03) as usize).min(6);
        let cmd = self.begin();
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let at = [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t];
            self.pass(&cmd, &self.pipes.wet, &self.ink.b, &[&self.ink.a], Uniforms { at, r: 0.13, ..Default::default() });
            self.ink.swap();
            self.push(&cmd, at, [dx * gain / n as f32, dy * gain / n as f32], 0.055);
        }
        cmd.commit();
        self.wetness = 1.0;
    }

    fn level(&mut self, k: f32) {
        let cmd = self.begin();
        self.pass(&cmd, &self.pipes.level, &self.ink.b, &[&self.ink.a], Uniforms { k, ..Default::default() });
        self.ink.swap();
        cmd.commit();
    }

    /// Dry at once.
    pub fn set_now(&mut self) {
        self.drops.clear();
        self.due.clear();
        self.rings.clear();
        self.level(0.0);
        self.looking = None;
        self.wetness = 0.0;
    }

    /// Remember the ink before a change.
    pub fn keep(&mut self) {
        let to = if self.undo.len() >= UNDOS { Some(self.undo.remove(0)) } else { texture(&self.device, MTLPixelFormat::RGBA16Float, W, H, false) };
        if let Some(to) = to {
            let cmd = self.begin();
            self.pass(&cmd, &self.pipes.copy, &to, &[&self.ink.a], Uniforms::default());
            cmd.commit();
            self.undo.push(to);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn undo(&mut self) {
        if let Some(was) = self.undo.pop() {
            self.ink.a = was;
            self.set_now();
        }
    }

    /// Empty the sheet to one color.
    pub fn clear(&mut self, back: [f32; 3]) {
        let cmd = self.begin();
        self.still_water(&cmd);
        self.pass(&cmd, &self.pipes.fill, &self.ink.a, &[], Uniforms { c: [back[0], back[1], back[2], 0.0], ..Default::default() });
        cmd.commit();
        self.set_now();
    }

    /// Drops of these inks fall one after another across the sheet.
    pub fn pour(&mut self, inks: &[usize]) {
        // One in each part of the sheet, so it fills without looking placed.
        for i in 0..9 {
            let (col, row) = ((i * 4 % 9) % 3, (i * 4 % 9) / 3);
            let at = [(col as f32 + self.rng.range(0.1, 0.9)) / 3.0, (row as f32 + self.rng.range(0.1, 0.9)) / 3.0];
            let size = self.rng.range(0.45, 1.05);
            self.due.push((i as f32 * 0.13, at, inks[i % inks.len()], size));
        }
        self.wetness = 1.0;
    }

    /// Run ahead without showing it (animations are off), then dry.
    pub fn settle(&mut self, frames: usize) {
        for _ in 0..frames.div_ceil(30) {
            let cmd = self.begin();
            for _ in 0..30 {
                self.step(&cmd, 1.0 / 60.0);
            }
            cmd.commit();
        }
        self.set_now();
        self.finish_look();
    }

    /// Settle whether text should be dark, now rather than in a few frames.
    fn finish_look(&mut self) {
        let cmd = self.begin();
        self.pass(&cmd, &self.pipes.peek, &self.tiny, &[&self.ink.a], Uniforms::default());
        cmd.commit();
        self.looking = Some(cmd);
        self.look(true);
        self.day = self.want_day as u8 as f32;
    }

    /// Dry it and take the finished picture, as bright or dark as it was seen.
    pub fn finish(&mut self) -> Option<Dry> {
        self.set_now();
        if self.bright.is_none() {
            // Opened and closed before the first look at it came back.
            self.finish_look();
        }
        self.day = self.want_day as u8 as f32;
        let (seen, ink) = (texture(&self.device, MTLPixelFormat::BGRA8Unorm, W, H, true)?, texture(&self.device, MTLPixelFormat::BGRA8Unorm, W, H, true)?);
        let cmd = self.begin();
        self.pass(&cmd, &self.pipes.show, &seen, &[&self.ink.a], self.looks());
        self.pass(&cmd, &self.pipes.pack, &ink, &[&self.ink.a], Uniforms::default());
        cmd.commit();
        cmd.waitUntilCompleted();
        let read = |t: &Tex| {
            let mut out = vec![0u8; W * H * 4];
            unsafe { t.getBytes_bytesPerRow_fromRegion_mipmapLevel(NonNull::new(out.as_mut_ptr() as *mut c_void).unwrap(), W * 4, whole(W, H), 0) };
            out
        };
        Some(Dry { seen: read(&seen), ink: read(&ink) })
    }
}

fn srgb() -> Option<CFRetained<CGColorSpace>> {
    CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
}

/// Blue-green-red pixels (as the chip writes them) as a picture.
pub fn image(bytes: &[u8], w: usize, h: usize, alpha: bool) -> Option<CFRetained<CGImage>> {
    let data = CFData::from_bytes(bytes);
    let from = CGDataProvider::with_cf_data(Some(&data))?;
    let kind = if alpha { CGImageAlphaInfo::PremultipliedFirst } else { CGImageAlphaInfo::NoneSkipFirst };
    let info = CGBitmapInfo(kind.0 | CGImageByteOrderInfo::Order32Little.0);
    unsafe { CGImage::new(w, h, 8, 32, w * 4, srgb().as_deref(), info, Some(&from), std::ptr::null(), true, CGColorRenderingIntent::RenderingIntentDefault) }
}

pub const TILE: usize = 320;

/// One repeating tile of texture: light and dark specks over the color.
pub fn grain(kind: usize) -> Option<CFRetained<CGImage>> {
    const N: isize = TILE as isize;
    let mut rng = Rng::new(0x9E37_79B9_7F4A_7C15);
    let noise: Vec<f32> = (0..N * N).map(|_| rng.range(-1.0, 1.0)).collect();
    let at = |x: isize, y: isize| noise[(y.rem_euclid(N) * N + x.rem_euclid(N)) as usize];
    let mut px = Vec::with_capacity(TILE * TILE * 4);
    for y in 0..N {
        for x in 0..N {
            let v = match kind {
                1 => (0..9).map(|i| at(x + i % 3 - 1, y + i / 3 - 1)).sum::<f32>() / 2.2,
                2 => (0..9).map(|p| at(x + p, y + (p >> 2)) + at((x >> 2) + p, (y >> 1) + 90) * 0.5).sum::<f32>() / 4.0,
                3 => {
                    let over = ((x >> 2) + (y >> 2)) & 1 == 1;
                    let thread: f32 = (0..7).map(|p| if over { at(x + p, y >> 1) } else { at(x >> 1, y + p) }).sum();
                    thread / 4.0 + if over { 0.28 } else { -0.28 } + if (if over { y } else { x }) % 4 == 0 { -0.5 } else { 0.0 }
                }
                _ => at(x, y),
            };
            let a = (v.abs().min(1.0) * 150.0) as u8;
            let c = if v > 0.0 { a } else { 0 };
            px.extend([c, c, c, a]);
        }
    }
    image(&px, TILE, TILE, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Metal is there on every Mac Dim supports, but not on every build
    /// server: skip quietly when it is missing.
    fn studio() -> Option<Studio> {
        MTLCreateSystemDefaultDevice()?;
        Some(Studio::new(None, lab(0x1A1D3F), false, 7).expect("the shaders compile"))
    }

    #[test]
    fn a_drop_spreads_then_dries_and_stays_put() {
        let Some(mut s) = studio() else { return };
        let blank = s.finish().unwrap();
        s.keep();
        s.drop_at([0.5, 0.5], false);
        let cmd = s.begin();
        for _ in 0..60 {
            s.step(&cmd, 1.0 / 60.0);
        }
        cmd.commit();
        let wet = s.finish().unwrap();
        assert!(wet.ink != blank.ink, "the drop shows");
        // Dry ink does not move, however long the clock runs.
        let cmd = s.begin();
        for _ in 0..30 {
            s.step(&cmd, 1.0 / 60.0);
        }
        cmd.commit();
        assert!(s.finish().unwrap().ink == wet.ink, "dry ink moved");
        s.undo();
        assert!(s.finish().unwrap().ink == blank.ink, "undo brings back the sheet");
    }

    #[test]
    fn kept_ink_comes_back_the_same() {
        let Some(mut s) = studio() else { return };
        s.pour(&[1, 6, 0]);
        s.settle(120);
        let first = s.finish().unwrap();
        let mut again = Studio::new(Some(&first.ink), [0.0; 3], s.want_day, 9).unwrap();
        let second = again.finish().unwrap();
        let worst = first.ink.iter().zip(&second.ink).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 1, "off by {worst}");
    }

    /// Text stays readable on every ink, even one of the wrong brightness for
    /// the sheet it is in (a white streak on a dark sheet).
    #[test]
    fn text_reads_on_every_ink() {
        let Some(mut s) = studio() else { return };
        let light = |c: [f64; 3]| {
            let l = c.map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
            0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2]
        };
        let over = |top: f64, a: f64, c: [f64; 3]| c.map(|v| v + (top - v) * a);
        for (day, name) in [(false, "dark"), (true, "bright")] {
            for (dye, knob) in DYES.into_iter().flat_map(|d| [0.0, 0.5, 0.8, 1.0].map(|k| (d, k))) {
                s.clear(lab(dye));
                s.set.light = knob;
                s.day = day as u8 as f32;
                let seen = texture(&s.device, MTLPixelFormat::BGRA8Unorm, W, H, true).unwrap();
                let cmd = s.begin();
                s.pass(&cmd, &s.pipes.show, &seen, &[&s.ink.a], s.looks());
                cmd.commit();
                cmd.waitUntilCompleted();
                let mut px = [0u8; 4];
                unsafe { seen.getBytes_bytesPerRow_fromRegion_mipmapLevel(NonNull::new(px.as_mut_ptr() as *mut c_void).unwrap(), 4, whole(1, 1), 0) };
                let ink = [px[2], px[1], px[0]].map(|v| v as f64 / 255.0);
                let [_, a, b] = lab(dye).map(|v| v as f64);
                for opacity in [0.0, 0.25, 0.5, 0.75, 1.0] {
                let (shade, strength) = cover(opacity, day);
                let back = over(shade, strength, ink);
                // The ink here may be unlike the rest of the sheet, which the
                // text takes its color from: try its own, none and the opposite.
                for hue in [[a, b], [0.0, 0.0], [-a, -b]] {
                let text = text(day, hue);
                let wash = over(1.0, if day { 0.5 } else { 0.165 }, back);
                let (pill, on_pill) = pill(hue);
                let plain = TEXT.map(|a| (text, a, back));
                let picked = TEXT.map(|a| (on_pill, a, pill));
                for (text, a, back) in plain.into_iter().chain(picked).chain([(text, TEXT[0], wash)]) {
                    let mixed: [f64; 3] = std::array::from_fn(|i| back[i] + (text[i] - back[i]) * a);
                    let (x, y) = (light(mixed), light(back));
                    let contrast = (x.max(y) + 0.05) / (x.min(y) + 0.05);
                    assert!(contrast >= 4.5, "{name} sheet, ink {dye:06X}, light {knob}, opacity {opacity}, text at {a}: {contrast:.2}");
                }
                }
                }
            }
        }
    }

    #[test]
    fn light_counts_even_if_closed_at_once() {
        let Some(mut s) = studio() else { return };
        s.clear(lab(DYES[0]));
        let white = s.finish().unwrap();
        let mut again = Studio::new(Some(&white.ink), [0.0; 3], true, 9).unwrap();
        again.set_light(0.0);
        again.finish().unwrap();
        assert!(!again.want_day);
    }

    #[test]
    fn bright_ink_asks_for_dark_text() {
        let Some(mut s) = studio() else { return };
        s.settle(0);
        assert!(!s.want_day);
        s.clear(lab(DYES[0]));
        s.settle(0);
        assert!(s.want_day);
        s.set_light(0.0);
        assert!(!s.want_day, "turned down, white ink is dark");
        s.set_light(1.0);
        assert!(s.want_day);
        s.clear(lab(DYES[9]));
        s.settle(0);
        assert!(s.want_day, "turned up, midnight is pale");
    }
}
