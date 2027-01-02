//! The window's picture, as two layers macOS itself puts together.
//!
//! ```text
//!   winit's view
//!     video layer  <- surfaces mpv's picture was drawn into, set by a thread of its own
//!     UI layer     <- Metal, premultiplied alpha, filled by the UI thread
//! ```
//!
//! The same as on Windows (`gfx.rs`) and for the same reasons: a video frame never leaves the
//! graphics chip, and a slow UI frame cannot drop one. How mpv's picture gets there is in
//! `video_mac.rs`.

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;

use egui::epaint::{ClippedPrimitive, ImageData, ImageDelta, Primitive, Vertex};
use egui::{TextureFilter, TextureId, TexturesDelta};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::ClassType;
use objc2_core_foundation::CGSize;
use objc2_core_graphics::{kCGColorSpaceSRGB, CGColor, CGColorSpace};
use objc2_foundation::NSString;
use objc2_metal::*;
use objc2_quartz_core::{kCAGravityResizeAspectFill, CALayer, CAMetalDrawable, CAMetalLayer, CATransaction};
use winit::monitor::MonitorHandle;
use winit::platform::macos::MonitorHandleExtMacOS;
use winit::window::Window;

use crate::mpv::Mpv;
use crate::video_mac::Video;

type Result<T> = std::result::Result<T, String>;

/// How mpv hands over its picture, and decodes it.
pub const MPV_OPTIONS: &[(&str, &str)] = &[("vo", "libmpv"), ("input-media-keys", "no")];
pub const HWDEC: &str = "videotoolbox,auto-safe";

const SHADER: &str = r#"
#include <metal_stdlib>
using namespace metal;
struct In  { packed_float2 pos; packed_float2 uv; uchar4 color; };
struct Out { float4 pos [[position]]; float2 uv; float4 color; };
vertex Out vs(uint i [[vertex_id]], const device In* all [[buffer(0)]], constant float2& screen [[buffer(1)]]) {
    In v = all[i];
    Out o;
    float2 p = float2(v.pos);
    o.pos = float4(2.0 * p.x / screen.x - 1.0, 1.0 - 2.0 * p.y / screen.y, 0.0, 1.0);
    o.uv = float2(v.uv);
    o.color = float4(v.color) / 255.0;
    return o;
}
// egui blends in gamma space with premultiplied alpha, which is also what the compositor expects.
fragment float4 ps(Out i [[stage_in]], texture2d<float> tex [[texture(0)]], sampler smp [[sampler(0)]]) {
    return i.color * tex.sample(smp, i.uv);
}
"#;

struct Tex {
    texture: Retained<ProtocolObject<dyn MTLTexture>>,
    linear: bool,
}

pub struct Gfx {
    // First, so that it is the first to go: its thread draws into the layer.
    player: Option<Video>,
    root: Retained<CALayer>,
    video: Retained<CALayer>,
    ui: Retained<CAMetalLayer>,
    ui_shown: bool,
    size: (u32, u32),

    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    pipeline: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    linear: Retained<ProtocolObject<dyn MTLSamplerState>>,
    nearest: Retained<ProtocolObject<dyn MTLSamplerState>>,
    textures: HashMap<TextureId, Tex>,
    /// What the graphics chip was last given to do.
    last: Option<Retained<ProtocolObject<dyn MTLCommandBuffer>>>,
}

/// Changes layers at once. By itself macOS would glide from one state to the next.
pub fn at_once(change: impl FnOnce()) {
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    change();
    CATransaction::commit();
}

impl Gfx {
    pub fn open(window: &Window) -> Result<Gfx> {
        let view = crate::os::view(window).ok_or("This is not a macOS window.")?;
        view.setWantsLayer(true);
        let root = view.layer().ok_or("The window has no layer.")?;
        let device = MTLCreateSystemDefaultDevice().ok_or("Metal could not start: there is no graphics chip for it.")?;
        let queue = device.newCommandQueue().ok_or("Metal could not start")?;

        let library = device.newLibraryWithSource_options_error(&NSString::from_str(SHADER), None).map_err(|e| format!("shader: {e}"))?;
        let function = |n: &str| library.newFunctionWithName(&NSString::from_str(n)).ok_or("a shader is missing");
        let wanted = MTLRenderPipelineDescriptor::new();
        wanted.setVertexFunction(Some(&*function("vs")?));
        wanted.setFragmentFunction(Some(&*function("ps")?));
        let target = unsafe { wanted.colorAttachments().objectAtIndexedSubscript(0) };
        target.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
        target.setBlendingEnabled(true);
        target.setSourceRGBBlendFactor(MTLBlendFactor::One);
        target.setSourceAlphaBlendFactor(MTLBlendFactor::One);
        target.setDestinationRGBBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
        target.setDestinationAlphaBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
        let pipeline = device.newRenderPipelineStateWithDescriptor_error(&wanted).map_err(|e| format!("Metal: {e}"))?;
        let sampler = |f: MTLSamplerMinMagFilter| {
            let d = MTLSamplerDescriptor::new();
            d.setMinFilter(f);
            d.setMagFilter(f);
            device.newSamplerStateWithDescriptor(&d).ok_or("Metal could not start")
        };
        let (linear, nearest) = (sampler(MTLSamplerMinMagFilter::Linear)?, sampler(MTLSamplerMinMagFilter::Nearest)?);

        let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
        let (video, ui) = (CALayer::new(), CAMetalLayer::new());
        ui.setDevice(Some(&device));
        ui.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
        ui.setOpaque(false);
        ui.setColorspace(space.as_deref());
        at_once(|| {
            root.setBackgroundColor(Some(&CGColor::new_srgb(0.0, 0.0, 0.0, 1.0)));
            // Until mpv has drawn in a new size, its last picture fills the window, and keeps its shape.
            video.setContentsGravity(unsafe { kCAGravityResizeAspectFill });
            root.addSublayer(&video);
            root.addSublayer(ui.as_super());
        });
        let mut g = Gfx {
            player: None,
            root,
            video,
            ui,
            ui_shown: true,
            size: (0, 0),
            device,
            queue,
            pipeline,
            linear,
            nearest,
            textures: HashMap::new(),
            last: None,
        };
        let s = window.inner_size();
        g.resize(s.width.max(1), s.height.max(1))?;
        Ok(g)
    }

    /// What mpv has to know before it starts: nothing, it is told with every picture.
    pub fn first_options(&self) -> Vec<(&'static str, String)> {
        vec![]
    }

    /// Lets mpv draw. It has to know where to before the first video is opened.
    pub fn connect(&mut self, mpv: &Mpv) -> Result<()> {
        // The one before goes first: mpv draws for one at a time.
        self.player = None;
        self.player = Some(Video::start(mpv, &self.video, self.size)?);
        Ok(())
    }

    /// Its thread is told with the rest, in [`Gfx::resize`].
    pub fn tell_size(&self, _: &Mpv) {}

    pub fn on_screen(&mut self, monitor: &MonitorHandle) {
        if let Some(v) = &self.player {
            v.on_screen(monitor.native_id());
        }
    }

    /// The window went out of sight, or came back.
    pub fn hidden(&mut self, hidden: bool) {
        if let Some(v) = &self.player {
            v.hidden(hidden);
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        if width == 0 || height == 0 || (width, height) == self.size {
            return Ok(());
        }
        self.size = (width, height);
        let all = self.root.bounds();
        at_once(|| {
            self.video.setFrame(all);
            self.ui.setFrame(all);
            self.ui.setContentsScale(width as f64 / all.size.width.max(1.0));
            self.ui.setDrawableSize(CGSize { width: width as f64, height: height as f64 });
        });
        if let Some(v) = &self.player {
            v.resize(self.size);
        }
        Ok(())
    }

    /// Only ever called with 0 here: mpv has no surface of its own to hand over, and is to let go.
    pub unsafe fn set_video(&mut self, _: i64) -> Result<()> {
        self.player = None;
        at_once(|| unsafe { self.video.setContents(None) });
        Ok(())
    }

    /// macOS fits the layer by itself.
    pub fn fit_video(&mut self) -> Result<()> {
        Ok(())
    }

    /// Whether the UI layer is shown at all.
    pub fn show_ui(&mut self, shown: bool) -> Result<()> {
        if shown != self.ui_shown {
            self.ui_shown = shown;
            at_once(|| self.ui.setHidden(!shown));
        }
        Ok(())
    }

    pub fn paint(&mut self, clear: egui::Color32, pixels_per_point: f32, primitives: &[ClippedPrimitive], delta: &TexturesDelta) -> Result<()> {
        self.set_textures(delta)?;
        self.draw(clear, pixels_per_point, primitives)?;
        for id in &delta.free {
            self.textures.remove(id);
        }
        Ok(())
    }

    /// Takes in what [`Gfx::paint`] would have, for a frame nobody will see.
    pub fn keep_textures(&mut self, delta: &TexturesDelta) -> Result<()> {
        self.set_textures(delta)?;
        for id in &delta.free {
            self.textures.remove(id);
        }
        Ok(())
    }

    fn set_textures(&mut self, delta: &TexturesDelta) -> Result<()> {
        for (id, images) in &delta.set {
            for image in images {
                self.set_texture(*id, image)?;
            }
        }
        Ok(())
    }

    fn set_texture(&mut self, id: TextureId, delta: &ImageDelta) -> Result<()> {
        let ImageData::Color(image) = &delta.image;
        let [w, h] = image.resolution();
        if w == 0 || h == 0 {
            return Ok(());
        }
        let data = NonNull::new(image.pixels().as_ptr() as *mut c_void).expect("pixels");
        let size = MTLSize { width: w, height: h, depth: 1 };
        if let (Some([x, y]), Some(t)) = (delta.pos, self.textures.get(&id)) {
            // The frame before may still be drawn with it.
            if let Some(last) = self.last.take() {
                last.waitUntilCompleted();
            }
            unsafe { t.texture.replaceRegion_mipmapLevel_withBytes_bytesPerRow(MTLRegion { origin: MTLOrigin { x, y, z: 0 }, size }, 0, data, w * 4) };
            return Ok(());
        }
        let wanted = unsafe { MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(MTLPixelFormat::RGBA8Unorm, w, h, false) };
        wanted.setUsage(MTLTextureUsage::ShaderRead);
        let texture = self.device.newTextureWithDescriptor(&wanted).ok_or("there is no room for a picture")?;
        unsafe { texture.replaceRegion_mipmapLevel_withBytes_bytesPerRow(MTLRegion { origin: MTLOrigin { x: 0, y: 0, z: 0 }, size }, 0, data, w * 4) };
        self.textures.insert(id, Tex { texture, linear: delta.options.magnification == TextureFilter::Linear });
        Ok(())
    }

    /// The triangles of a frame, one after another, in memory the graphics chip reads.
    fn buffer<T>(&self, parts: impl Iterator<Item = *const [T]>, count: usize) -> Result<Retained<ProtocolObject<dyn MTLBuffer>>> {
        let b = self.device.newBufferWithLength_options((count * size_of::<T>()).max(16), MTLResourceOptions::StorageModeShared).ok_or("there is no room for a frame")?;
        let mut to = b.contents().as_ptr() as *mut T;
        for p in parts {
            unsafe {
                std::ptr::copy_nonoverlapping(p as *const T, to, p.len());
                to = to.add(p.len());
            }
        }
        Ok(b)
    }

    fn draw(&mut self, clear: egui::Color32, ppp: f32, primitives: &[ClippedPrimitive]) -> Result<()> {
        // None while the window is hidden: there is nobody to draw for.
        let Some(drawable) = self.ui.nextDrawable() else { return Ok(()) };
        let meshes = || primitives.iter().filter_map(|p| if let Primitive::Mesh(m) = &p.primitive { Some((p.clip_rect, m)) } else { None });
        let vertices = self.buffer::<Vertex>(meshes().map(|(_, m)| &raw const m.vertices[..]), meshes().map(|(_, m)| m.vertices.len()).sum())?;
        let indices = self.buffer::<u32>(meshes().map(|(_, m)| &raw const m.indices[..]), meshes().map(|(_, m)| m.indices.len()).sum())?;

        let pass = MTLRenderPassDescriptor::new();
        let target = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
        target.setTexture(Some(&drawable.texture()));
        target.setLoadAction(MTLLoadAction::Clear);
        target.setStoreAction(MTLStoreAction::Store);
        let [red, green, blue, alpha] = clear.to_array().map(|v| v as f64 / 255.0);
        target.setClearColor(MTLClearColor { red, green, blue, alpha });
        let work = self.queue.commandBuffer().ok_or("Metal takes no more work")?;
        let pen = work.renderCommandEncoderWithDescriptor(&pass).ok_or("Metal takes no more work")?;
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let screen = [w / ppp, h / ppp];
        pen.setRenderPipelineState(&self.pipeline);
        unsafe {
            pen.setVertexBuffer_offset_atIndex(Some(&vertices), 0, 0);
            pen.setVertexBytes_length_atIndex(NonNull::from(&screen).cast(), size_of_val(&screen), 1);
        }
        let (mut base_v, mut base_i) = (0, 0);
        for (r, mesh) in meshes() {
            let edge = |v: f32, most: f32| (v * ppp).round().clamp(0.0, most) as usize;
            let (left, top, right, bottom) = (edge(r.min.x, w), edge(r.min.y, h), edge(r.max.x, w), edge(r.max.y, h));
            if let Some(t) = self.textures.get(&mesh.texture_id).filter(|_| right > left && bottom > top && !mesh.indices.is_empty()) {
                pen.setScissorRect(MTLScissorRect { x: left, y: top, width: right - left, height: bottom - top });
                unsafe {
                    pen.setFragmentTexture_atIndex(Some(&t.texture), 0);
                    pen.setFragmentSamplerState_atIndex(Some(if t.linear { &self.linear } else { &self.nearest }), 0);
                    pen.drawIndexedPrimitives_indexCount_indexType_indexBuffer_indexBufferOffset_instanceCount_baseVertex_baseInstance(
                        MTLPrimitiveType::Triangle,
                        mesh.indices.len(),
                        MTLIndexType::UInt32,
                        &indices,
                        base_i * 4,
                        1,
                        base_v,
                        0,
                    );
                }
            }
            base_v += mesh.vertices.len() as isize;
            base_i += mesh.indices.len();
        }
        pen.endEncoding();
        work.presentDrawable(ProtocolObject::from_ref(&*drawable));
        work.commit();
        self.last = Some(work);
        Ok(())
    }
}

impl Drop for Gfx {
    fn drop(&mut self) {
        self.player = None;
        // The view stays when the graphics start over.
        at_once(|| {
            self.video.removeFromSuperlayer();
            self.ui.removeFromSuperlayer();
        });
    }
}
