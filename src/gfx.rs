//! The window's picture, as two layers Windows itself puts together.
//!
//! ```text
//!   window (no redirection bitmap)
//!     root visual
//!       video visual  <- mpv's own swap chain, filled by mpv's render thread
//!       ui visual     <- our swap chain, premultiplied alpha, filled by the UI thread
//! ```
//!
//! A video frame goes decoder -> mpv's swap chain -> screen without ever leaving the GPU and
//! without this process's UI thread taking part. A slow UI frame cannot drop a video frame, and a
//! bigger screen costs only the scaling pass mpv runs on the GPU. When nothing of the UI shows, its
//! layer is taken out of the tree, so Windows can hand the video straight to the display.

use std::collections::HashMap;
use std::ffi::c_void;

use egui::epaint::{ClippedPrimitive, ImageData, ImageDelta, Primitive, Vertex};
use egui::{TextureFilter, TextureId, TextureOptions, TexturesDelta};
use windows::core::{Interface, Result, IUnknown, PCSTR};
use windows::Win32::Foundation::{HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows_numerics::Matrix3x2;
use winit::monitor::MonitorHandle;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::mpv::Mpv;

/// How mpv hands over its picture, a swap chain of its own, and decodes it.
pub const MPV_OPTIONS: &[(&str, &str)] = &[("vo", "gpu-next"), ("gpu-api", "d3d11"), ("gpu-context", "d3d11"), ("d3d11-output-mode", "composition"), ("force-window", "yes")];
pub const HWDEC: &str = "d3d11va,auto-safe";

const SHADER: &str = r#"
cbuffer Screen : register(b0) { float2 screen; float2 pad; };
struct VsIn  { float2 pos : POSITION; float2 uv : TEXCOORD0; float4 color : COLOR0; };
struct VsOut { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; float4 color : COLOR0; };
VsOut vs(VsIn i) {
    VsOut o;
    o.pos = float4(2.0 * i.pos.x / screen.x - 1.0, 1.0 - 2.0 * i.pos.y / screen.y, 0.0, 1.0);
    o.uv = i.uv; o.color = i.color;
    return o;
}
Texture2D tex : register(t0);
SamplerState smp : register(s0);
// egui blends in gamma space with premultiplied alpha, which is also what the compositor expects.
float4 ps(VsOut i) : SV_TARGET {
    float4 c = i.color * tex.Sample(smp, i.uv);
    // A trace of noise, under one step of colour, keeps dark gradients from showing as bands.
    float n = frac(52.9829189 * frac(dot(i.pos.xy, float2(0.06711056, 0.00583715)))) - 0.5;
    return float4(saturate(c.rgb + n * c.a / 255.0), c.a);
}
"#;

struct Tex {
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    linear: bool,
}

pub struct Gfx {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    dcomp: IDCompositionDevice,
    // Held so the tree stays attached to the window.
    _target: IDCompositionTarget,
    root: IDCompositionVisual,
    video: IDCompositionVisual,
    ui: IDCompositionVisual,
    swap: IDXGISwapChain1,
    rtv: Option<ID3D11RenderTargetView>,
    size: (u32, u32),
    video_swap: Option<IDXGISwapChain1>,
    video_scale: (f32, f32),
    ui_shown: bool,

    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    blend: ID3D11BlendState,
    raster: ID3D11RasterizerState,
    linear: ID3D11SamplerState,
    nearest: ID3D11SamplerState,
    constants: ID3D11Buffer,
    vertices: (ID3D11Buffer, usize),
    indices: (ID3D11Buffer, usize),
    textures: HashMap<TextureId, Tex>,
}

fn compile(entry: &[u8], target: &[u8]) -> Result<ID3DBlob> {
    let mut code = None;
    let mut errors = None;
    unsafe {
        let r = D3DCompile(
            SHADER.as_ptr() as *const c_void,
            SHADER.len(),
            PCSTR::null(),
            None,
            None,
            PCSTR(entry.as_ptr()),
            PCSTR(target.as_ptr()),
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        );
        if let Err(e) = r {
            if let Some(b) = errors {
                let text = std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize());
                log::error!("shader: {}", String::from_utf8_lossy(text));
            }
            return Err(e);
        }
    }
    Ok(code.expect("a compiled shader"))
}

fn blob(b: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()) }
}

fn dynamic_buffer(device: &ID3D11Device, bytes: usize, bind: D3D11_BIND_FLAG) -> Result<ID3D11Buffer> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: bytes as u32,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: bind.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..Default::default()
    };
    let mut out = None;
    unsafe { device.CreateBuffer(&desc, None, Some(&mut out))? };
    Ok(out.expect("a buffer"))
}

fn create_device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut last = None;
    for kind in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let (mut device, mut ctx) = (None, None);
        let r = unsafe {
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut ctx),
            )
        };
        match r {
            Ok(()) => return Ok((device.expect("a device"), ctx.expect("a context"))),
            Err(e) => last = Some(e),
        }
    }
    Err(last.expect("an error"))
}

impl Gfx {
    pub fn open(window: &Window) -> std::result::Result<Gfx, String> {
        let RawWindowHandle::Win32(h) = window.window_handle().map_err(|e| e.to_string())?.as_raw() else {
            return Err("This is not a Windows window.".into());
        };
        let s = window.inner_size();
        Gfx::new(h.hwnd.get(), s.width, s.height).map_err(|e| format!("Direct3D could not start: {e}"))
    }

    /// What mpv has to know before it starts: it opens its picture at once, and without a size that
    /// fails. Mostly it tries again with the first video, but not always.
    pub fn first_options(&self) -> Vec<(&'static str, String)> {
        vec![("d3d11-composition-size", self.size_text())]
    }

    /// mpv draws by itself.
    pub fn connect(&mut self, _: &Mpv) -> std::result::Result<(), String> {
        Ok(())
    }

    fn size_text(&self) -> String {
        format!("{}x{}", self.size.0, self.size.1)
    }

    pub fn tell_size(&self, mpv: &Mpv) {
        mpv.set("d3d11-composition-size", &self.size_text());
    }

    pub fn on_screen(&mut self, _: &MonitorHandle) {}

    /// Windows does not say so, and leaves out what nobody sees by itself.
    pub fn hidden(&mut self, _: bool) {}

    fn new(hwnd: isize, width: u32, height: u32) -> Result<Gfx> {
        let (width, height) = (width.max(1), height.max(1));
        unsafe {
            let (device, ctx) = create_device()?;
            let dxgi: IDXGIDevice1 = device.cast()?;
            dxgi.SetMaximumFrameLatency(1)?;
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;

            let swap = factory.CreateSwapChainForComposition(
                &device,
                &DXGI_SWAP_CHAIN_DESC1 {
                    Width: width,
                    Height: height,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    Scaling: DXGI_SCALING_STRETCH,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                    AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                    ..Default::default()
                },
                None,
            )?;

            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let target = dcomp.CreateTargetForHwnd(HWND(hwnd as *mut c_void), true)?;
            let root = dcomp.CreateVisual()?;
            let video = dcomp.CreateVisual()?;
            let ui = dcomp.CreateVisual()?;
            ui.SetContent(&swap)?;
            video.SetBitmapInterpolationMode(DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR)?;
            root.AddVisual(&video, false, None::<&IDCompositionVisual>)?;
            root.AddVisual(&ui, true, &video)?;
            target.SetRoot(&root)?;
            dcomp.Commit()?;

            let vs_code = compile(b"vs\0", b"vs_4_0\0")?;
            let ps_code = compile(b"ps\0", b"ps_4_0\0")?;
            let (mut vs, mut ps, mut layout) = (None, None, None);
            device.CreateVertexShader(blob(&vs_code), None, Some(&mut vs))?;
            device.CreatePixelShader(blob(&ps_code), None, Some(&mut ps))?;
            let element = |name: &'static [u8], format, offset| D3D11_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(name.as_ptr()),
                Format: format,
                AlignedByteOffset: offset,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                ..Default::default()
            };
            device.CreateInputLayout(
                &[
                    element(b"POSITION\0", DXGI_FORMAT_R32G32_FLOAT, 0),
                    element(b"TEXCOORD\0", DXGI_FORMAT_R32G32_FLOAT, 8),
                    element(b"COLOR\0", DXGI_FORMAT_R8G8B8A8_UNORM, 16),
                ],
                blob(&vs_code),
                Some(&mut layout),
            )?;

            let mut blend_desc = D3D11_BLEND_DESC::default();
            blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut blend = None;
            device.CreateBlendState(&blend_desc, Some(&mut blend))?;
            let mut raster = None;
            device.CreateRasterizerState(
                &D3D11_RASTERIZER_DESC {
                    FillMode: D3D11_FILL_SOLID,
                    CullMode: D3D11_CULL_NONE,
                    ScissorEnable: true.into(),
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                Some(&mut raster),
            )?;
            let sampler = |filter| -> Result<ID3D11SamplerState> {
                let mut s = None;
                device.CreateSamplerState(
                    &D3D11_SAMPLER_DESC {
                        Filter: filter,
                        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                        MaxLOD: f32::MAX,
                        ..Default::default()
                    },
                    Some(&mut s),
                )?;
                Ok(s.expect("a sampler"))
            };
            let linear = sampler(D3D11_FILTER_MIN_MAG_MIP_LINEAR)?;
            let nearest = sampler(D3D11_FILTER_MIN_MAG_MIP_POINT)?;

            Ok(Gfx {
                constants: dynamic_buffer(&device, 16, D3D11_BIND_CONSTANT_BUFFER)?,
                vertices: (dynamic_buffer(&device, 64 * 1024, D3D11_BIND_VERTEX_BUFFER)?, 64 * 1024),
                indices: (dynamic_buffer(&device, 64 * 1024, D3D11_BIND_INDEX_BUFFER)?, 64 * 1024),
                device,
                ctx,
                dcomp,
                _target: target,
                root,
                video,
                ui,
                swap,
                rtv: None,
                size: (width, height),
                video_swap: None,
                video_scale: (0.0, 0.0),
                ui_shown: true,
                vs: vs.expect("a shader"),
                ps: ps.expect("a shader"),
                layout: layout.expect("a layout"),
                blend: blend.expect("a blend state"),
                raster: raster.expect("a rasterizer"),
                linear,
                nearest,
                textures: HashMap::new(),
            })
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        if width == 0 || height == 0 || (width, height) == self.size {
            return Ok(());
        }
        self.rtv = None;
        unsafe {
            self.ctx.ClearState();
            self.swap.ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        }
        self.size = (width, height);
        self.fit_video()
    }

    /// Puts mpv's swap chain under the UI, or takes it away. `raw` is mpv's `display-swapchain`.
    ///
    /// # Safety
    /// `raw` is 0 or an `IDXGISwapChain` that is alive now; a reference of our own is taken here.
    pub unsafe fn set_video(&mut self, raw: i64) -> Result<()> {
        let ptr = raw as usize as *mut c_void;
        unsafe {
            let Some(chain) = IUnknown::from_raw_borrowed(&ptr) else {
                self.video_swap = None;
                self.video.SetContent(None::<&IUnknown>)?;
                return self.dcomp.Commit();
            };
            let chain: IDXGISwapChain1 = chain.cast()?;
            self.video.SetContent(&chain)?;
            self.video_swap = Some(chain);
        }
        self.video_scale = (0.0, 0.0);
        self.fit_video()
    }

    /// The size mpv's swap chain has now.
    pub fn video_size(&self) -> Option<(u32, u32)> {
        let d = unsafe { self.video_swap.as_ref()?.GetDesc1().ok()? };
        Some((d.Width, d.Height))
    }

    /// Stretches the video layer to the window for the few frames mpv needs to take a new size, so
    /// a resize or a jump to fullscreen never shows a gap or a picture of the wrong size.
    pub fn fit_video(&mut self) -> Result<()> {
        let Some((w, h)) = self.video_size() else { return Ok(()) };
        let scale = (self.size.0 as f32 / w.max(1) as f32, self.size.1 as f32 / h.max(1) as f32);
        if scale == self.video_scale {
            return Ok(());
        }
        self.video_scale = scale;
        unsafe {
            self.video.SetTransform2(&Matrix3x2 { m11: scale.0, m12: 0.0, m21: 0.0, m22: scale.1, m31: 0.0, m32: 0.0 })?;
            self.dcomp.Commit()
        }
    }

    /// Whether the UI layer is in the tree at all.
    pub fn show_ui(&mut self, shown: bool) -> Result<()> {
        if shown == self.ui_shown {
            return Ok(());
        }
        unsafe {
            if shown {
                self.root.AddVisual(&self.ui, true, &self.video)?;
            } else {
                self.root.RemoveVisual(&self.ui)?;
            }
            self.ui_shown = shown;
            self.dcomp.Commit()
        }
    }

    pub fn paint(
        &mut self,
        clear: egui::Color32,
        pixels_per_point: f32,
        primitives: &[ClippedPrimitive],
        delta: &TexturesDelta,
    ) -> Result<()> {
        for (id, images) in &delta.set {
            for image in images {
                self.set_texture(*id, image)?;
            }
        }
        self.draw(clear, pixels_per_point, primitives)?;
        for id in &delta.free {
            self.textures.remove(id);
        }
        unsafe { self.swap.Present(1, DXGI_PRESENT(0)).ok() }
    }

    /// Takes in what [`Gfx::paint`] would have, for a frame nobody will see.
    pub fn keep_textures(&mut self, delta: &TexturesDelta) -> Result<()> {
        for (id, images) in &delta.set {
            for image in images {
                self.set_texture(*id, image)?;
            }
        }
        for id in &delta.free {
            self.textures.remove(id);
        }
        Ok(())
    }

    fn set_texture(&mut self, id: TextureId, delta: &ImageDelta) -> Result<()> {
        let ImageData::Color(image) = &delta.image;
        let [w, h] = image.resolution();
        if w == 0 || h == 0 {
            return Ok(());
        }
        let data = image.pixels().as_ptr() as *const c_void;
        let pitch = (w * 4) as u32;
        unsafe {
            if let (Some([x, y]), Some(t)) = (delta.pos, self.textures.get(&id)) {
                let b = D3D11_BOX {
                    left: x as u32,
                    top: y as u32,
                    front: 0,
                    right: (x + w) as u32,
                    bottom: (y + h) as u32,
                    back: 1,
                };
                self.ctx.UpdateSubresource(&t.texture, 0, Some(&b), data, pitch, 0);
                return Ok(());
            }
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w as u32,
                Height: h as u32,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let init = D3D11_SUBRESOURCE_DATA { pSysMem: data, SysMemPitch: pitch, SysMemSlicePitch: 0 };
            let (mut texture, mut view) = (None, None);
            self.device.CreateTexture2D(&desc, Some(&init), Some(&mut texture))?;
            let texture = texture.expect("a texture");
            self.device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
            let TextureOptions { magnification, .. } = delta.options;
            self.textures.insert(
                id,
                Tex { texture, view: view.expect("a view"), linear: magnification == TextureFilter::Linear },
            );
        }
        Ok(())
    }

    fn upload(&mut self, primitives: &[ClippedPrimitive]) -> Result<()> {
        let (mut v, mut i) = (0, 0);
        for p in primitives {
            if let Primitive::Mesh(m) = &p.primitive {
                v += m.vertices.len() * size_of::<Vertex>();
                i += m.indices.len() * 4;
            }
        }
        if v > self.vertices.1 {
            let n = v.next_power_of_two();
            self.vertices = (dynamic_buffer(&self.device, n, D3D11_BIND_VERTEX_BUFFER)?, n);
        }
        if i > self.indices.1 {
            let n = i.next_power_of_two();
            self.indices = (dynamic_buffer(&self.device, n, D3D11_BIND_INDEX_BUFFER)?, n);
        }
        unsafe {
            let map = |b: &ID3D11Buffer| -> Result<*mut u8> {
                let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                self.ctx.Map(b, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut m))?;
                Ok(m.pData as *mut u8)
            };
            let mut vp = map(&self.vertices.0)?;
            let mut ip = match map(&self.indices.0) {
                Ok(p) => p,
                Err(e) => {
                    self.ctx.Unmap(&self.vertices.0, 0);
                    return Err(e);
                }
            };
            for p in primitives {
                if let Primitive::Mesh(m) = &p.primitive {
                    let n = m.vertices.len() * size_of::<Vertex>();
                    std::ptr::copy_nonoverlapping(m.vertices.as_ptr() as *const u8, vp, n);
                    vp = vp.add(n);
                    let n = m.indices.len() * 4;
                    std::ptr::copy_nonoverlapping(m.indices.as_ptr() as *const u8, ip, n);
                    ip = ip.add(n);
                }
            }
            self.ctx.Unmap(&self.vertices.0, 0);
            self.ctx.Unmap(&self.indices.0, 0);
        }
        Ok(())
    }

    fn draw(&mut self, clear: egui::Color32, ppp: f32, primitives: &[ClippedPrimitive]) -> Result<()> {
        self.upload(primitives)?;
        unsafe {
            if self.rtv.is_none() {
                let back: ID3D11Texture2D = self.swap.GetBuffer(0)?;
                let mut rtv = None;
                self.device.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
                self.rtv = rtv;
            }
            let rtv = self.rtv.clone();
            let (w, h) = (self.size.0 as f32, self.size.1 as f32);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(&self.constants, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut m))?;
            *(m.pData as *mut [f32; 4]) = [w / ppp, h / ppp, 0.0, 0.0];
            self.ctx.Unmap(&self.constants, 0);

            let c = clear.to_array().map(|v| v as f32 / 255.0);
            self.ctx.ClearRenderTargetView(rtv.as_ref().expect("a target"), &c);
            self.ctx.OMSetRenderTargets(Some(&[rtv]), None);
            self.ctx.OMSetBlendState(&self.blend, None, u32::MAX);
            self.ctx.RSSetState(&self.raster);
            self.ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: w,
                Height: h,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            self.ctx.IASetInputLayout(&self.layout);
            self.ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            let stride = size_of::<Vertex>() as u32;
            let offset = 0u32;
            self.ctx.IASetVertexBuffers(0, 1, Some(&Some(self.vertices.0.clone())), Some(&stride), Some(&offset));
            self.ctx.IASetIndexBuffer(&self.indices.0, DXGI_FORMAT_R32_UINT, 0);
            self.ctx.VSSetShader(&self.vs, None);
            self.ctx.PSSetShader(&self.ps, None);
            self.ctx.VSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));

            let (mut base_v, mut base_i) = (0i32, 0u32);
            for p in primitives {
                let Primitive::Mesh(mesh) = &p.primitive else { continue };
                let r = p.clip_rect;
                let rect = RECT {
                    left: (r.min.x * ppp).round().clamp(0.0, w) as i32,
                    top: (r.min.y * ppp).round().clamp(0.0, h) as i32,
                    right: (r.max.x * ppp).round().clamp(0.0, w) as i32,
                    bottom: (r.max.y * ppp).round().clamp(0.0, h) as i32,
                };
                if rect.right > rect.left && rect.bottom > rect.top {
                    if let Some(t) = self.textures.get(&mesh.texture_id) {
                        self.ctx.RSSetScissorRects(Some(&[rect]));
                        self.ctx.PSSetShaderResources(0, Some(&[Some(t.view.clone())]));
                        let s = if t.linear { &self.linear } else { &self.nearest };
                        self.ctx.PSSetSamplers(0, Some(&[Some(s.clone())]));
                        self.ctx.DrawIndexed(mesh.indices.len() as u32, base_i, base_v);
                    }
                }
                base_v += mesh.vertices.len() as i32;
                base_i += mesh.indices.len() as u32;
            }
        }
        Ok(())
    }
}
