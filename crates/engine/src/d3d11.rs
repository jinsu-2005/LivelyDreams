use std::collections::HashMap;
use studio_core::{FitMode, GraphicsBackend, VideoResolutionCap};
use windows::core::{s, Interface, PCSTR};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{
    D3D11_SRV_DIMENSION_TEXTURE2D, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
    D3D_FEATURE_LEVEL_11_0, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
    ID3D11PixelShader, ID3D11RenderTargetView, ID3D11SamplerState, ID3D11ShaderResourceView,
    ID3D11Texture2D, ID3D11VertexShader, ID3D11VideoContext, ID3D11VideoDevice,
    ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
    ID3D11VideoProcessorOutputView, D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET,
    D3D11_BIND_SHADER_RESOURCE, D3D11_BUFFER_DESC, D3D11_COMPARISON_NEVER, D3D11_CPU_ACCESS_WRITE,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_WRITE_DISCARD,
    D3D11_SAMPLER_DESC, D3D11_SDK_VERSION, D3D11_SHADER_RESOURCE_VIEW_DESC,
    D3D11_SHADER_RESOURCE_VIEW_DESC_0, D3D11_TEX2D_SRV, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV,
    D3D11_TEXTURE2D_DESC, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DEFAULT, D3D11_USAGE_DYNAMIC,
    D3D11_VIDEO_COLOR, D3D11_VIDEO_COLOR_0, D3D11_VIDEO_COLOR_RGBA,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VIEWPORT,
    D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12,
    DXGI_FORMAT_P010, DXGI_FORMAT_R16G16_UNORM, DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_R8G8_UNORM,
    DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIDevice1, IDXGIDevice3, IDXGIFactory2, IDXGISwapChain1, DXGI_PRESENT,
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

#[derive(Clone, Copy)]
pub struct ColorGradeParams {
    pub saturation: f32,
    pub hue_rad: f32,
    pub brightness: f32,
    pub contrast: f32,
    pub gamma: f32,
    pub dim: f32,
}

impl ColorGradeParams {
    pub fn is_neutral(self) -> bool {
        (self.saturation - 1.0).abs() < 0.005
            && self.hue_rad.abs() < 0.005
            && (self.brightness - 1.0).abs() < 0.005
            && (self.contrast - 1.0).abs() < 0.005
            && (self.gamma - 1.0).abs() < 0.005
            && self.dim.abs() < 0.005
    }
}

impl Default for ColorGradeParams {
    fn default() -> Self {
        Self {
            saturation: 1.0,
            hue_rad: 0.0,
            brightness: 1.0,
            contrast: 1.0,
            gamma: 1.0,
            dim: 0.0,
        }
    }
}

/// 16-byte aligned HLSL constant buffer (48 bytes = 3 float4s) shared by procedural shaders & NV12 video.
#[repr(C)]
#[derive(Clone, Copy)]
struct ShaderParams {
    time: f32,
    dim: f32,
    mode: f32,
    aspect: f32,
    saturation: f32,
    hue_rad: f32,
    brightness: f32,
    contrast: f32,
    gamma: f32,
    src_aspect: f32,
    fit_mode: f32, // 0=Fill, 1=Fit, 2=Stretch, 3=Center
    uv_scale_y: f32, // active_height / padded_height for NV12 alignment crop
}

const FULLSCREEN_VS: &str = r#"
struct VSOut {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};
VSOut main(uint id : SV_VertexID) {
    VSOut o;
    float2 p = float2((id << 1) & 2, id & 2);
    o.pos = float4(p * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    o.uv = p;
    return o;
}
"#;

const ATMOSPHERIC_PS: &str = r#"
cbuffer Params : register(b0) {
    float u_time;
    float u_dim;
    float u_mode;
    float u_aspect;
    float u_saturation;
    float u_hue;
    float u_brightness;
    float u_contrast;
    float u_gamma;
    float u_src_aspect;
    float u_fit_mode;
    float u_uv_scale_y;
};

struct PSIn {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};

float hash21(float2 p) {
    p = frac(p * float2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return frac(p.x * p.y);
}

float noise(float2 p) {
    float2 i = floor(p);
    float2 f = frac(p);
    f = f * f * (3.0 - 2.0 * f);
    float a = hash21(i);
    float b = hash21(i + float2(1.0, 0.0));
    float c = hash21(i + float2(0.0, 1.0));
    float d = hash21(i + float2(1.0, 1.0));
    return lerp(lerp(a, b, f.x), lerp(c, d, f.x), f.y);
}

float fbm(float2 p) {
    float v = 0.0;
    float a = 0.5;
    for (int i = 0; i < 4; i++) {
        v += a * noise(p);
        p *= 2.02;
        a *= 0.5;
    }
    return v;
}

float3 rotateHue(float3 col, float angle) {
    const float3 k = float3(0.57735, 0.57735, 0.57735);
    float cosA = cos(angle);
    return col * cosA + cross(k, col) * sin(angle) + k * dot(k, col) * (1.0 - cosA);
}

float4 main(PSIn i) : SV_TARGET {
    float2 uv = i.uv;
    float2 p = (uv - 0.5) * float2(u_aspect, 1.0);
    float t = u_time;
    float3 col = float3(0.043, 0.051, 0.063);

    if (u_mode < 0.5) {
        float sky = smoothstep(0.95, 0.0, uv.y);
        col = lerp(float3(0.032, 0.048, 0.072), float3(0.095, 0.165, 0.255), sky * 0.85);
        float horizon = exp(-pow((uv.y - 0.52) * 4.5, 2.0));
        col += float3(0.14, 0.46, 0.70) * horizon * 0.62;
        float mist = fbm(float2(uv.x * 3.2 + t * 0.035, uv.y * 4.5 - t * 0.01));
        float mistBand = exp(-pow((uv.y - 0.54) * 3.4, 2.0));
        col += float3(0.22, 0.62, 0.86) * mist * mistBand * 0.38;
        float ridge = 0.51 - 0.085 * sin(uv.x * 4.2 + 0.6) - 0.038 * fbm(float2(uv.x * 6.0, 1.0));
        float ridgeMask = smoothstep(ridge - 0.004, ridge + 0.004, uv.y) * (1.0 - smoothstep(0.558, 0.572, uv.y));
        col = lerp(col, float3(0.022, 0.034, 0.052), ridgeMask * 0.62);
        float water = smoothstep(0.556, 0.572, uv.y);
        float ripple = sin(uv.y * 85.0 - t * 0.7 + uv.x * 6.0) * 0.012;
        float3 waterCol = col * 0.55 + float3(0.024, 0.048, 0.078) + ripple;
        col = lerp(col, waterCol, water);
    } else if (u_mode < 1.5) {
        float n = fbm(p * 2.1 + float2(t * 0.025, t * 0.015));
        float rings = abs(frac(n * 10.0) - 0.5);
        float lineMask = 1.0 - smoothstep(0.015, 0.055, rings);
        col = lerp(float3(0.036, 0.048, 0.068), float3(0.14, 0.60, 0.52), lineMask * 0.65);
        col += float3(0.08, 0.36, 0.54) * saturate(1.0 - length(p)) * 0.16;
    } else if (u_mode < 2.5) {
        col = float3(0.04, 0.05, 0.075);
        for (int k = 0; k < 4; k++) {
            float fk = (float)k;
            float y = 0.5 + 0.16 * sin(uv.x * (3.2 + fk * 0.6) + t * (0.28 + fk * 0.07) + fk * 1.4);
            float band = exp(-abs(uv.y - y) * (22.0 - fk * 2.2));
            col += float3(0.16, 0.48, 0.78) * band * (0.26 + fk * 0.05);
        }
    } else if (u_mode < 3.5) {
        float2 g = abs(frac(p * 8.0 + float2(0.0, t * 0.06)) - 0.5);
        float grid = 1.0 - smoothstep(0.015, 0.035, min(g.x, g.y));
        float pulse = exp(-pow((uv.y - frac(t * 0.08)) * 7.0, 2.0));
        col = float3(0.042, 0.048, 0.064) + float3(0.22, 0.74, 0.97) * grid * (0.11 + 0.28 * pulse);
    } else if (u_mode < 4.5) {
        float d = length(p);
        float r = 0.22 + 0.005 * sin(t * 1.4);
        float corona = exp(-abs(d - r) * 18.0) * 0.85 + exp(-abs(d - r) * 5.0) * 0.24;
        float rays = 0.78 + 0.22 * noise(float2(atan2(p.y, p.x) * 4.0 + t * 0.15, d * 6.0));
        col = float3(0.03, 0.04, 0.055) + float3(0.65, 0.86, 1.0) * corona * rays;
        if (d < r * 0.95) col *= smoothstep(r * 0.95, r * 0.88, d) * 0.05;
    } else {
        float stars = smoothstep(0.992, 0.999, hash21(floor(uv * 220.0))) * 0.45;
        float wave1 = fbm(float2(uv.x * 2.6 + t * 0.04, uv.y * 1.4 - t * 0.02));
        float curtain = exp(-pow((uv.y - 0.36 - 0.12 * sin(uv.x * 4.0 + t * 0.2)) * 4.2, 2.0));
        col = float3(0.032, 0.045, 0.068) + stars;
        col += lerp(float3(0.12, 0.78, 0.62), float3(0.22, 0.62, 0.95), uv.x) * wave1 * curtain * 0.72;
    }

    col = rotateHue(col, u_hue);
    float luma = dot(col, float3(0.299, 0.587, 0.114));
    col = lerp(float3(luma, luma, luma), col, u_saturation);
    col = (col - 0.5) * u_contrast + 0.5;
    col *= u_brightness;
    col = pow(max(col, 0.0001), 1.0 / max(u_gamma, 0.2));
    col *= (1.0 - clamp(u_dim, 0.0, 0.75));
    return float4(saturate(col), 1.0);
}
"#;

/// Zero-copy Hardware NV12 (Y + UV) BT.709 Pixel Shader:
/// Samples DXVA-decoded NV12 surfaces directly (1.5 bytes/px instead of 4 bytes/px BGRA!)
/// with live Uniform Fill/Fit/Stretch/Center + Hue/Saturation/Brightness/Contrast/Gamma/Dim.
const NV12_VIDEO_PS: &str = r#"
Texture2D<float> yTex : register(t0);
Texture2D<float2> uvTex : register(t1);
SamplerState linearSamp : register(s0);

cbuffer Params : register(b0) {
    float u_time;
    float u_dim;
    float u_mode;
    float u_aspect;
    float u_saturation;
    float u_hue;
    float u_brightness;
    float u_contrast;
    float u_gamma;
    float u_src_aspect;
    float u_fit_mode;
    float u_uv_scale_y;
};

struct PSIn {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};

float3 rotateHue(float3 col, float angle) {
    const float3 k = float3(0.57735, 0.57735, 0.57735);
    float cosA = cos(angle);
    return col * cosA + cross(k, col) * sin(angle) + k * dot(k, col) * (1.0 - cosA);
}

float4 main(PSIn i) : SV_TARGET {
    float2 uv = i.uv;
    float dstA = max(u_aspect, 0.01);
    float srcA = max(u_src_aspect, 0.01);

    if (u_fit_mode < 0.5) {
        if (srcA > dstA) {
            float scale = dstA / srcA;
            uv.x = (uv.x - 0.5) * scale + 0.5;
        } else {
            float scale = srcA / dstA;
            uv.y = (uv.y - 0.5) * scale + 0.5;
        }
    } else if (u_fit_mode < 1.5 || u_fit_mode > 2.5) {
        if (srcA > dstA) {
            float scale = srcA / dstA;
            uv.y = (uv.y - 0.5) * scale + 0.5;
        } else {
            float scale = dstA / srcA;
            uv.x = (uv.x - 0.5) * scale + 0.5;
        }
        if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
            return float4(0.025, 0.032, 0.045, 1.0);
        }
    }

    // Account for macroblock vertical padding (e.g., 1080 -> 1088)
    float2 sampleUv = float2(uv.x * u_mode, uv.y * u_uv_scale_y);

    float y = yTex.Sample(linearSamp, sampleUv);
    float2 cbcr = uvTex.Sample(linearSamp, sampleUv);

    // BT.709 Studio Range YCbCr -> RGB
    float Y = max(0.0, (y - 0.0627451) * 1.1643835);
    float Cb = cbcr.x - 0.5;
    float Cr = cbcr.y - 0.5;
    float3 col;
    col.r = Y + 1.792741 * Cr;
    col.g = Y - 0.213249 * Cb - 0.532909 * Cr;
    col.b = Y + 2.112402 * Cb;
    col = saturate(col);

    // Live Color Grading Pipeline
    col = rotateHue(col, u_hue);
    float luma = dot(col, float3(0.299, 0.587, 0.114));
    col = lerp(float3(luma, luma, luma), col, u_saturation);
    col = (col - 0.5) * u_contrast + 0.5;
    col *= u_brightness;
    col = pow(max(col, 0.0001), 1.0 / max(u_gamma, 0.2));
    col *= (1.0 - clamp(u_dim, 0.0, 0.75));
    return float4(saturate(col), 1.0);
}
"#;

/// Ultra-lightweight D3D11 + DirectComposition + Zero-Copy NV12 wallpaper renderer.
pub struct D3dWallpaperRenderer {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    swapchain: IDXGISwapChain1,
    backbuffer: ID3D11Texture2D,
    _dcomp_device: IDCompositionDevice,
    _dcomp_target: IDCompositionTarget,
    _dcomp_visual: IDCompositionVisual,
    rtv: ID3D11RenderTargetView,
    vs: ID3D11VertexShader,
    ps_shader: ID3D11PixelShader,
    ps_nv12: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    cbuffer: ID3D11Buffer,
    nv12_tex: Option<ID3D11Texture2D>,
    nv12_y_srv: Option<ID3D11ShaderResourceView>,
    nv12_uv_srv: Option<ID3D11ShaderResourceView>,
    nv12_size: (u32, u32),
    nv12_format: DXGI_FORMAT,
    nv12_rt_bound: bool,
    cpu_y_tex: Option<ID3D11Texture2D>,
    cpu_uv_tex: Option<ID3D11Texture2D>,
    cpu_y_srv: Option<ID3D11ShaderResourceView>,
    cpu_uv_srv: Option<ID3D11ShaderResourceView>,
    cpu_size: (u32, u32),
    using_cpu_planes: bool,
    vp_enum: Option<ID3D11VideoProcessorEnumerator>,
    vp: Option<ID3D11VideoProcessor>,
    vp_out_view: Option<ID3D11VideoProcessorOutputView>,
    vp_in_views: HashMap<(usize, u32), ID3D11VideoProcessorInputView>,
    vp_in_size: (u32, u32),
    vp_out_size: (u32, u32),
    vp_in_format: DXGI_FORMAT,
    vp_failed: bool,
    // Zero-3D-Shader Direct Swapchain VideoProcessor fast path (bypasses 3D engine completely!)
    vp_direct_enum: Option<ID3D11VideoProcessorEnumerator>,
    vp_direct: Option<ID3D11VideoProcessor>,
    vp_direct_out_view: Option<ID3D11VideoProcessorOutputView>,
    vp_direct_in_views: HashMap<(usize, u32), ID3D11VideoProcessorInputView>,
    vp_direct_in_size: (u32, u32),
    vp_direct_in_format: DXGI_FORMAT,
    vp_direct_failed: bool,
    width: u32,
    height: u32,
    pub backend_label: String,
}

impl D3dWallpaperRenderer {
    pub fn new(hwnd: HWND, width: u32, height: u32, backend: GraphicsBackend) -> Result<Self, String> {
        let width = width.max(64);
        let height = height.max(64);

        let driver_order = match backend {
            GraphicsBackend::WarpSoftware => vec![(D3D_DRIVER_TYPE_WARP, "WARP + DirectComp")],
            GraphicsBackend::D3d11Hardware => vec![(D3D_DRIVER_TYPE_HARDWARE, "DXVA + DirectComp")],
            GraphicsBackend::D3d11Auto => vec![
                (D3D_DRIVER_TYPE_HARDWARE, "DXVA + DirectComp"),
                (D3D_DRIVER_TYPE_WARP, "WARP + DirectComp"),
            ],
        };

        let mut created = None;
        for (driver, label) in driver_order {
            let mut device = None;
            let mut context = None;
            let levels = [D3D_FEATURE_LEVEL_11_0];
            let flags = if driver == D3D_DRIVER_TYPE_HARDWARE {
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT
            } else {
                D3D11_CREATE_DEVICE_BGRA_SUPPORT
            };
            let hr = unsafe {
                D3D11CreateDevice(
                    None,
                    driver,
                    None,
                    flags,
                    Some(&levels),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            };
            if hr.is_ok() {
                created = Some((device.unwrap(), context.unwrap(), label.to_string()));
                break;
            }
        }

        let (device, context, backend_label) =
            created.ok_or_else(|| "Failed to initialize D3D11 device".to_string())?;

        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        }

        let dxgi_device: IDXGIDevice = device
            .cast()
            .map_err(|e| format!("Cast IDXGIDevice failed: {e}"))?;
        if let Ok(dxgi1) = device.cast::<IDXGIDevice1>() {
            unsafe {
                let _ = dxgi1.SetMaximumFrameLatency(1);
            }
        }
        let adapter = unsafe { dxgi_device.GetAdapter() }
            .map_err(|e| format!("GetAdapter failed: {e}"))?;
        let factory2: IDXGIFactory2 = unsafe { adapter.GetParent() }
            .map_err(|e| format!("GetParent IDXGIFactory2 failed: {e}"))?;

        let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: 0,
        };

        let swapchain: IDXGISwapChain1 = unsafe {
            factory2.CreateSwapChainForComposition(&dxgi_device, &sc_desc, None)
        }
        .map_err(|e| format!("CreateSwapChainForComposition failed: {e}"))?;

        let (dcomp_device, dcomp_target, dcomp_visual) = unsafe {
            let dcomp_device: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)
                .map_err(|e| format!("DCompositionCreateDevice failed: {e}"))?;
            let dcomp_target: IDCompositionTarget = dcomp_device
                .CreateTargetForHwnd(hwnd, true)
                .map_err(|e| format!("CreateTargetForHwnd failed: {e}"))?;
            let dcomp_visual: IDCompositionVisual = dcomp_device
                .CreateVisual()
                .map_err(|e| format!("CreateVisual failed: {e}"))?;
            dcomp_visual
                .SetContent(&swapchain)
                .map_err(|e| format!("Visual::SetContent failed: {e}"))?;
            dcomp_target
                .SetRoot(&dcomp_visual)
                .map_err(|e| format!("Target::SetRoot failed: {e}"))?;
            dcomp_device
                .Commit()
                .map_err(|e| format!("DComposition::Commit failed: {e}"))?;
            (dcomp_device, dcomp_target, dcomp_visual)
        };

        let backbuffer: ID3D11Texture2D = unsafe { swapchain.GetBuffer(0) }
            .map_err(|e| format!("GetBuffer failed: {e}"))?;
        let mut rtv = None;
        unsafe { device.CreateRenderTargetView(&backbuffer, None, Some(&mut rtv)) }
            .map_err(|e| format!("CreateRenderTargetView failed: {e}"))?;
        let rtv = rtv.unwrap();

        let vs_blob = compile_hlsl(FULLSCREEN_VS, s!("main"), s!("vs_4_0"))?;
        let ps_blob = compile_hlsl(ATMOSPHERIC_PS, s!("main"), s!("ps_4_0"))?;
        let ps_nv12_blob = compile_hlsl(NV12_VIDEO_PS, s!("main"), s!("ps_4_0"))?;

        let mut vs = None;
        let mut ps_shader = None;
        let mut ps_nv12 = None;
        unsafe {
            device
                .CreateVertexShader(
                    std::slice::from_raw_parts(
                        vs_blob.GetBufferPointer() as *const u8,
                        vs_blob.GetBufferSize(),
                    ),
                    None,
                    Some(&mut vs),
                )
                .map_err(|e| format!("CreateVertexShader failed: {e}"))?;
            device
                .CreatePixelShader(
                    std::slice::from_raw_parts(
                        ps_blob.GetBufferPointer() as *const u8,
                        ps_blob.GetBufferSize(),
                    ),
                    None,
                    Some(&mut ps_shader),
                )
                .map_err(|e| format!("CreatePixelShader failed: {e}"))?;
            device
                .CreatePixelShader(
                    std::slice::from_raw_parts(
                        ps_nv12_blob.GetBufferPointer() as *const u8,
                        ps_nv12_blob.GetBufferSize(),
                    ),
                    None,
                    Some(&mut ps_nv12),
                )
                .map_err(|e| format!("CreatePixelShader (NV12) failed: {e}"))?;
        }

        let samp_desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        let mut sampler = None;
        unsafe { device.CreateSamplerState(&samp_desc, Some(&mut sampler)) }
            .map_err(|e| format!("CreateSamplerState failed: {e}"))?;

        let cb_desc = D3D11_BUFFER_DESC {
            ByteWidth: std::mem::size_of::<ShaderParams>() as u32,
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            ..Default::default()
        };
        let mut cbuffer = None;
        unsafe { device.CreateBuffer(&cb_desc, None, Some(&mut cbuffer)) }
            .map_err(|e| format!("CreateBuffer failed: {e}"))?;

        Ok(Self {
            device,
            context,
            swapchain,
            backbuffer,
            _dcomp_device: dcomp_device,
            _dcomp_target: dcomp_target,
            _dcomp_visual: dcomp_visual,
            rtv,
            vs: vs.unwrap(),
            ps_shader: ps_shader.unwrap(),
            ps_nv12: ps_nv12.unwrap(),
            sampler: sampler.unwrap(),
            cbuffer: cbuffer.unwrap(),
            nv12_tex: None,
            nv12_y_srv: None,
            nv12_uv_srv: None,
            nv12_size: (0, 0),
            nv12_format: DXGI_FORMAT_UNKNOWN,
            nv12_rt_bound: false,
            cpu_y_tex: None,
            cpu_uv_tex: None,
            cpu_y_srv: None,
            cpu_uv_srv: None,
            cpu_size: (0, 0),
            using_cpu_planes: false,
            vp_enum: None,
            vp: None,
            vp_out_view: None,
            vp_in_views: HashMap::new(),
            vp_in_size: (0, 0),
            vp_out_size: (0, 0),
            vp_in_format: DXGI_FORMAT_UNKNOWN,
            vp_failed: false,
            vp_direct_enum: None,
            vp_direct: None,
            vp_direct_out_view: None,
            vp_direct_in_views: HashMap::new(),
            vp_direct_in_size: (0, 0),
            vp_direct_in_format: DXGI_FORMAT_UNKNOWN,
            vp_direct_failed: false,
            width,
            height,
            backend_label,
        })
    }

    pub fn device(&self) -> &ID3D11Device {
        &self.device
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Asks the DXGI graphics driver to trim all cached VRAM & system commit pages immediately.
    pub fn trim_gpu(&self) {
        if let Ok(dxgi3) = self.device.cast::<IDXGIDevice3>() {
            unsafe {
                dxgi3.Trim();
            }
        }
    }

    pub fn clear_video_texture(&mut self) {
        self.vp_in_views.clear();
        self.vp_out_view = None;
        self.vp = None;
        self.vp_enum = None;
        self.vp_in_size = (0, 0);
        self.vp_out_size = (0, 0);
        self.vp_in_format = DXGI_FORMAT_UNKNOWN;
        self.vp_direct_in_views.clear();
        self.vp_direct_out_view = None;
        self.vp_direct = None;
        self.vp_direct_enum = None;
        self.vp_direct_in_size = (0, 0);
        self.vp_direct_in_format = DXGI_FORMAT_UNKNOWN;
        self.nv12_y_srv = None;
        self.nv12_uv_srv = None;
        self.nv12_tex = None;
        self.nv12_size = (0, 0);
        self.nv12_format = DXGI_FORMAT_UNKNOWN;
        self.nv12_rt_bound = false;
        self.cpu_y_srv = None;
        self.cpu_uv_srv = None;
        self.cpu_y_tex = None;
        self.cpu_uv_tex = None;
        self.cpu_size = (0, 0);
        self.using_cpu_planes = false;
    }

    /// Ensures ONE single reusable GPU NV12 or P010 texture with Y (`R8`/`R16`) and UV (`R8G8`/`R16G16`) SRVs.
    fn ensure_nv12_surface(
        &mut self,
        tex_w: u32,
        tex_h: u32,
        format: DXGI_FORMAT,
        render_target: bool,
    ) -> bool {
        let tw = (tex_w.max(2) + 1) & !1;
        let th = (tex_h.max(2) + 1) & !1;
        self.using_cpu_planes = false;
        if self.nv12_tex.is_some()
            && self.nv12_size == (tw, th)
            && self.nv12_format == format
            && self.nv12_rt_bound == render_target
        {
            return true;
        }

        self.clear_video_texture();
        let bind_flags = if render_target {
            (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32
        } else {
            D3D11_BIND_SHADER_RESOURCE.0 as u32
        };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: tw,
            Height: th,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind_flags,
            ..Default::default()
        };

        let (y_fmt, uv_fmt) = if format == DXGI_FORMAT_P010 {
            (DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_R16G16_UNORM)
        } else {
            (DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM)
        };

        unsafe {
            let mut tex = None;
            if self.device.CreateTexture2D(&desc, None, Some(&mut tex)).is_err() {
                return false;
            }
            let Some(tex) = tex else { return false };

            let y_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: y_fmt,
                ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_SRV {
                        MostDetailedMip: 0,
                        MipLevels: 1,
                    },
                },
            };
            let uv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: uv_fmt,
                ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_SRV {
                        MostDetailedMip: 0,
                        MipLevels: 1,
                    },
                },
            };

            let mut y_srv = None;
            let mut uv_srv = None;
            if self
                .device
                .CreateShaderResourceView(&tex, Some(&y_desc), Some(&mut y_srv))
                .is_err()
                || self
                    .device
                    .CreateShaderResourceView(&tex, Some(&uv_desc), Some(&mut uv_srv))
                    .is_err()
            {
                return false;
            }

            self.nv12_tex = Some(tex);
            self.nv12_y_srv = y_srv;
            self.nv12_uv_srv = uv_srv;
            self.nv12_size = (tw, th);
            self.nv12_format = format;
            self.nv12_rt_bound = render_target;
            true
        }
    }

    fn compute_capped_size(&self, src_w: u32, src_h: u32, cap: VideoResolutionCap) -> (u32, u32) {
        let (max_w, max_h) = match cap {
            VideoResolutionCap::OriginalNative => return (src_w, src_h),
            VideoResolutionCap::MatchDisplay1080p => (self.width.min(1920), self.height.min(1080)),
            VideoResolutionCap::Eco720p => (1280, 720),
        };
        if src_w <= max_w && src_h <= max_h {
            return (src_w, src_h);
        }
        let scale = (max_w as f32 / src_w.max(1) as f32)
            .min(max_h as f32 / src_h.max(1) as f32)
            .clamp(0.1, 1.0);
        let dw = (((src_w as f32 * scale).round() as u32).max(64) + 1) & !1;
        let dh = (((src_h as f32 * scale).round() as u32).max(64) + 1) & !1;
        (dw, dh)
    }

    /// Uses D3D11 Video Processor fixed-function hardware scaler to downscale 4K NV12 -> 1080p/720p
    /// on the video engine, cutting 3D shader pixel bandwidth and iGPU utilization dramatically.
    fn try_video_processor_downscale(
        &mut self,
        src_tex: &ID3D11Texture2D,
        subresource_idx: u32,
        src_format: DXGI_FORMAT,
        src_w: u32,
        src_h: u32,
        active_w: u32,
        active_h: u32,
        dst_w: u32,
        dst_h: u32,
    ) -> bool {
        if self.vp_failed {
            return false;
        }
        let Ok(vdev) = self.device.cast::<ID3D11VideoDevice>() else {
            self.vp_failed = true;
            return false;
        };
        let Ok(vctx) = self.context.cast::<ID3D11VideoContext>() else {
            self.vp_failed = true;
            return false;
        };

        if !self.ensure_nv12_surface(dst_w, dst_h, DXGI_FORMAT_NV12, true) {
            self.vp_failed = true;
            return false;
        }
        let Some(dst_tex) = self.nv12_tex.clone() else {
            return false;
        };

        unsafe {
            if self.vp.is_none()
                || self.vp_out_view.is_none()
                || self.vp_in_size != (src_w, src_h)
                || self.vp_out_size != (dst_w, dst_h)
                || self.vp_in_format != src_format
            {
                self.vp_in_views.clear();
                self.vp_out_view = None;
                self.vp = None;
                self.vp_enum = None;

                let cdesc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputFrameRate: DXGI_RATIONAL {
                        Numerator: 30,
                        Denominator: 1,
                    },
                    InputWidth: src_w,
                    InputHeight: src_h,
                    OutputFrameRate: DXGI_RATIONAL {
                        Numerator: 30,
                        Denominator: 1,
                    },
                    OutputWidth: dst_w,
                    OutputHeight: dst_h,
                    Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
                };
                let Ok(vpe) = vdev.CreateVideoProcessorEnumerator(&cdesc) else {
                    self.vp_failed = true;
                    return false;
                };
                let Ok(vp) = vdev.CreateVideoProcessor(&vpe, 0) else {
                    self.vp_failed = true;
                    return false;
                };
                let out_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                    },
                };
                let mut out_view: Option<ID3D11VideoProcessorOutputView> = None;
                if vdev
                    .CreateVideoProcessorOutputView(&dst_tex, &vpe, &out_desc, Some(&mut out_view))
                    .is_err()
                    || out_view.is_none()
                {
                    self.vp_failed = true;
                    return false;
                }
                self.vp_enum = Some(vpe);
                self.vp = Some(vp);
                self.vp_out_view = out_view;
                self.vp_in_size = (src_w, src_h);
                self.vp_out_size = (dst_w, dst_h);
                self.vp_in_format = src_format;
            }

            let (Some(vpe), Some(vp), Some(out_view)) = (&self.vp_enum, &self.vp, &self.vp_out_view)
            else {
                return false;
            };

            let cache_key = (src_tex.as_raw() as usize, subresource_idx);
            let in_view = if let Some(cached) = self.vp_in_views.get(&cache_key) {
                cached.clone()
            } else {
                if self.vp_in_views.len() >= 24 {
                    self.vp_in_views.clear();
                }
                let in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    FourCC: 0,
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPIV {
                            MipSlice: 0,
                            ArraySlice: subresource_idx,
                        },
                    },
                };
                let mut created_view: Option<ID3D11VideoProcessorInputView> = None;
                if vdev
                    .CreateVideoProcessorInputView(src_tex, vpe, &in_desc, Some(&mut created_view))
                    .is_err()
                {
                    self.vp_failed = true;
                    return false;
                }
                let Some(v) = created_view else {
                    self.vp_failed = true;
                    return false;
                };
                self.vp_in_views.insert(cache_key, v.clone());
                v
            };

            let src_rect = RECT {
                left: 0,
                top: 0,
                right: active_w.min(src_w) as i32,
                bottom: active_h.min(src_h) as i32,
            };
            let dst_rect = RECT {
                left: 0,
                top: 0,
                right: dst_w as i32,
                bottom: dst_h as i32,
            };
            vctx.VideoProcessorSetStreamSourceRect(vp, 0, true, Some(&src_rect));
            vctx.VideoProcessorSetStreamDestRect(vp, 0, true, Some(&dst_rect));
            vctx.VideoProcessorSetOutputTargetRect(vp, true, Some(&dst_rect));

            let stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                OutputIndex: 0,
                InputFrameOrField: 0,
                PastFrames: 0,
                FutureFrames: 0,
                ppPastSurfaces: std::ptr::null_mut(),
                pInputSurface: std::mem::ManuallyDrop::new(Some(in_view)),
                ppFutureSurfaces: std::ptr::null_mut(),
                ppPastSurfacesRight: std::ptr::null_mut(),
                pInputSurfaceRight: std::mem::ManuallyDrop::new(None),
                ppFutureSurfacesRight: std::ptr::null_mut(),
            };
            let mut streams = [stream];
            let hr = vctx.VideoProcessorBlt(vp, out_view, 0, &streams);
            // Explicitly release ManuallyDrop COM references!
            std::mem::ManuallyDrop::drop(&mut streams[0].pInputSurface);
            std::mem::ManuallyDrop::drop(&mut streams[0].pInputSurfaceRight);

            if hr.is_err() {
                self.vp_failed = true;
                return false;
            }
            true
        }
    }

    /// Zero-3D-Shader Direct Hardware VideoProcessorBlt straight from DXVA NV12/P010 to the
    /// BGRA swapchain backbuffer. Completely bypasses the 3D shader engine and intermediate NV12
    /// copies when no color grading is active (cuts video 3D GPU load to near 0%!).
    pub fn try_present_dxva_direct(
        &mut self,
        src_tex: &ID3D11Texture2D,
        subresource_idx: u32,
        active_w: u32,
        active_h: u32,
        fit: FitMode,
    ) -> bool {
        if self.vp_direct_failed {
            return false;
        }
        let mut sdesc = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            src_tex.GetDesc(&mut sdesc);
        }
        let is_supported =
            sdesc.Format == DXGI_FORMAT_NV12 || sdesc.Format == DXGI_FORMAT_P010;
        if !is_supported || sdesc.Width < 2 || sdesc.Height < 2 {
            return false;
        }
        let Ok(vdev) = self.device.cast::<ID3D11VideoDevice>() else {
            self.vp_direct_failed = true;
            return false;
        };
        let Ok(vctx) = self.context.cast::<ID3D11VideoContext>() else {
            self.vp_direct_failed = true;
            return false;
        };

        let src_w = sdesc.Width;
        let src_h = sdesc.Height;
        let aw = active_w.min(src_w).max(2);
        let ah = active_h.min(src_h).max(2);

        unsafe {
            if self.vp_direct.is_none()
                || self.vp_direct_out_view.is_none()
                || self.vp_direct_in_size != (src_w, src_h)
                || self.vp_direct_in_format != sdesc.Format
            {
                self.vp_direct_in_views.clear();
                self.vp_direct_out_view = None;
                self.vp_direct = None;
                self.vp_direct_enum = None;

                let cdesc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputFrameRate: DXGI_RATIONAL {
                        Numerator: 30,
                        Denominator: 1,
                    },
                    InputWidth: src_w,
                    InputHeight: src_h,
                    OutputFrameRate: DXGI_RATIONAL {
                        Numerator: 30,
                        Denominator: 1,
                    },
                    OutputWidth: self.width,
                    OutputHeight: self.height,
                    Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
                };
                let Ok(vpe) = vdev.CreateVideoProcessorEnumerator(&cdesc) else {
                    self.vp_direct_failed = true;
                    return false;
                };
                let Ok(vp) = vdev.CreateVideoProcessor(&vpe, 0) else {
                    self.vp_direct_failed = true;
                    return false;
                };
                let out_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                    },
                };
                let mut out_view: Option<ID3D11VideoProcessorOutputView> = None;
                if vdev
                    .CreateVideoProcessorOutputView(
                        &self.backbuffer,
                        &vpe,
                        &out_desc,
                        Some(&mut out_view),
                    )
                    .is_err()
                    || out_view.is_none()
                {
                    self.vp_direct_failed = true;
                    return false;
                }
                let bg = D3D11_VIDEO_COLOR {
                    Anonymous: D3D11_VIDEO_COLOR_0 {
                        RGBA: D3D11_VIDEO_COLOR_RGBA {
                            R: 0.025,
                            G: 0.032,
                            B: 0.045,
                            A: 1.0,
                        },
                    },
                };
                vctx.VideoProcessorSetOutputBackgroundColor(&vp, false, &bg);
                self.vp_direct_enum = Some(vpe);
                self.vp_direct = Some(vp);
                self.vp_direct_out_view = out_view;
                self.vp_direct_in_size = (src_w, src_h);
                self.vp_direct_in_format = sdesc.Format;
            }

            let (Some(vpe), Some(vp), Some(out_view)) = (
                &self.vp_direct_enum,
                &self.vp_direct,
                &self.vp_direct_out_view,
            ) else {
                return false;
            };

            let cache_key = (src_tex.as_raw() as usize, subresource_idx);
            let in_view = if let Some(cached) = self.vp_direct_in_views.get(&cache_key) {
                cached.clone()
            } else {
                if self.vp_direct_in_views.len() >= 24 {
                    self.vp_direct_in_views.clear();
                }
                let in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    FourCC: 0,
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPIV {
                            MipSlice: 0,
                            ArraySlice: subresource_idx,
                        },
                    },
                };
                let mut created_view: Option<ID3D11VideoProcessorInputView> = None;
                if vdev
                    .CreateVideoProcessorInputView(src_tex, vpe, &in_desc, Some(&mut created_view))
                    .is_err()
                {
                    self.vp_direct_failed = true;
                    return false;
                }
                let Some(v) = created_view else {
                    self.vp_direct_failed = true;
                    return false;
                };
                self.vp_direct_in_views.insert(cache_key, v.clone());
                v
            };

            let (src_rect, dst_rect) = compute_fit_rects(aw, ah, self.width, self.height, fit);
            let target_rect = RECT {
                left: 0,
                top: 0,
                right: self.width as i32,
                bottom: self.height as i32,
            };
            vctx.VideoProcessorSetStreamSourceRect(vp, 0, true, Some(&src_rect));
            vctx.VideoProcessorSetStreamDestRect(vp, 0, true, Some(&dst_rect));
            vctx.VideoProcessorSetOutputTargetRect(vp, true, Some(&target_rect));

            let stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                OutputIndex: 0,
                InputFrameOrField: 0,
                PastFrames: 0,
                FutureFrames: 0,
                ppPastSurfaces: std::ptr::null_mut(),
                pInputSurface: std::mem::ManuallyDrop::new(Some(in_view)),
                ppFutureSurfaces: std::ptr::null_mut(),
                ppPastSurfacesRight: std::ptr::null_mut(),
                pInputSurfaceRight: std::mem::ManuallyDrop::new(None),
                ppFutureSurfacesRight: std::ptr::null_mut(),
            };
            let mut streams = [stream];
            let hr = vctx.VideoProcessorBlt(vp, out_view, 0, &streams);
            std::mem::ManuallyDrop::drop(&mut streams[0].pInputSurface);
            std::mem::ManuallyDrop::drop(&mut streams[0].pInputSurfaceRight);

            if hr.is_err() {
                self.vp_direct_failed = true;
                return false;
            }
            let _ = self.swapchain.Present(0, DXGI_PRESENT(0));
            true
        }
    }

    /// Zero-CPU GPU-to-GPU upload of a decoded DXVA NV12 or 10-bit P010 subresource slice.
    /// Automatically uses D3D11 fixed-function hardware downscaling/conversion when 4K or P010.
    /// Returns `Some((effective_active_w, effective_active_h))` on success.
    pub fn upload_dxva_nv12(
        &mut self,
        src_tex: &ID3D11Texture2D,
        subresource_idx: u32,
        active_w: u32,
        active_h: u32,
        cap: VideoResolutionCap,
    ) -> Option<(u32, u32)> {
        let mut sdesc = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            src_tex.GetDesc(&mut sdesc);
        }
        let is_supported =
            sdesc.Format == DXGI_FORMAT_NV12 || sdesc.Format == DXGI_FORMAT_P010;
        if !is_supported || sdesc.Width < 2 || sdesc.Height < 2 {
            return None;
        }

        let eff_in_w = active_w.min(sdesc.Width).max(2);
        let eff_in_h = active_h.min(sdesc.Height).max(2);
        let (dst_w, dst_h) = self.compute_capped_size(eff_in_w, eff_in_h, cap);

        if (dst_w < eff_in_w || dst_h < eff_in_h || sdesc.Format == DXGI_FORMAT_P010)
            && self.try_video_processor_downscale(
                src_tex,
                subresource_idx,
                sdesc.Format,
                sdesc.Width,
                sdesc.Height,
                eff_in_w,
                eff_in_h,
                dst_w,
                dst_h,
            )
        {
            return Some((dst_w, dst_h));
        }

        if !self.ensure_nv12_surface(sdesc.Width, sdesc.Height, sdesc.Format, false) {
            return None;
        }
        if let Some(dst) = &self.nv12_tex {
            unsafe {
                self.context
                    .CopySubresourceRegion(dst, 0, 0, 0, 0, src_tex, subresource_idx, None);
            }
            return Some((eff_in_w, eff_in_h));
        }
        None
    }

    fn ensure_cpu_yuv_planes(&mut self, dst_w: u32, dst_h: u32) -> bool {
        let tw = (dst_w.max(2) + 1) & !1;
        let th = (dst_h.max(2) + 1) & !1;
        if self.cpu_y_tex.is_some() && self.cpu_uv_tex.is_some() && self.cpu_size == (tw, th) {
            return true;
        }
        self.cpu_y_srv = None;
        self.cpu_uv_srv = None;
        self.cpu_y_tex = None;
        self.cpu_uv_tex = None;

        let make_plane = |w: u32, h: u32, fmt: DXGI_FORMAT| -> Option<(ID3D11Texture2D, ID3D11ShaderResourceView)> {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: fmt,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            unsafe {
                let mut tex = None;
                self.device.CreateTexture2D(&desc, None, Some(&mut tex)).ok()?;
                let tex = tex?;
                let mut srv = None;
                self.device.CreateShaderResourceView(&tex, None, Some(&mut srv)).ok()?;
                Some((tex, srv?))
            }
        };

        let Some((y_tex, y_srv)) = make_plane(tw, th, DXGI_FORMAT_R8_UNORM) else {
            return false;
        };
        let Some((uv_tex, uv_srv)) = make_plane(tw / 2, th / 2, DXGI_FORMAT_R8G8_UNORM) else {
            return false;
        };
        self.cpu_y_tex = Some(y_tex);
        self.cpu_y_srv = Some(y_srv);
        self.cpu_uv_tex = Some(uv_tex);
        self.cpu_uv_srv = Some(uv_srv);
        self.cpu_size = (tw, th);
        true
    }

    /// Clean, unscrambled software YUV fallback using standard `D3D11_USAGE_DYNAMIC` `R8_UNORM` + `R8G8_UNORM`
    /// planes (`WRITE_DISCARD`), accurately handling macroblock vertical padding and capping 4K -> 1080p/720p!
    pub fn upload_cpu_yuv(
        &mut self,
        data: &[u8],
        active_w: u32,
        active_h: u32,
        stride_bytes: u32,
        is_p010: bool,
        cap: VideoResolutionCap,
    ) -> Option<(u32, u32)> {
        let aw = active_w.max(2) as usize;
        let ah = active_h.max(2) as usize;
        let stride = stride_bytes.max(2) as usize;
        let total_rows = data.len() / stride;
        let y_plane_rows = ((total_rows * 2) / 3).max(ah);
        let uv_offset = y_plane_rows * stride;
        if uv_offset + (ah / 2).saturating_sub(1) * stride >= data.len() {
            return None;
        }

        let (dst_w, dst_h) = self.compute_capped_size(active_w, active_h, cap);
        let dw = ((dst_w.max(2) + 1) & !1) as usize;
        let dh = ((dst_h.max(2) + 1) & !1) as usize;
        if !self.ensure_cpu_yuv_planes(dw as u32, dh as u32) {
            return None;
        }
        let (Some(y_tex), Some(uv_tex)) = (self.cpu_y_tex.clone(), self.cpu_uv_tex.clone()) else {
            return None;
        };

        unsafe {
            let mut mapped_y = D3D11_MAPPED_SUBRESOURCE::default();
            if self
                .context
                .Map(&y_tex, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped_y))
                .is_err()
            {
                return None;
            }
            let y_pitch = mapped_y.RowPitch as usize;
            let y_dst = std::slice::from_raw_parts_mut(mapped_y.pData as *mut u8, y_pitch * dh);
            for dy in 0..dh {
                let sy = (dy * ah) / dh;
                let src_row = sy * stride;
                let dst_row = dy * y_pitch;
                if !is_p010 && dw == aw && src_row + dw <= data.len() {
                    y_dst[dst_row..dst_row + dw].copy_from_slice(&data[src_row..src_row + dw]);
                } else if is_p010 {
                    for dx in 0..dw {
                        let sx = (dx * aw) / dw;
                        let off = src_row + sx * 2 + 1; // little-endian P010 high byte = top 8 bits of 10-bit Y
                        if off < data.len() {
                            y_dst[dst_row + dx] = data[off];
                        }
                    }
                } else {
                    for dx in 0..dw {
                        let sx = (dx * aw) / dw;
                        let off = src_row + sx;
                        if off < data.len() {
                            y_dst[dst_row + dx] = data[off];
                        }
                    }
                }
            }
            self.context.Unmap(&y_tex, 0);

            let mut mapped_uv = D3D11_MAPPED_SUBRESOURCE::default();
            if self
                .context
                .Map(&uv_tex, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped_uv))
                .is_err()
            {
                return None;
            }
            let uv_w = dw / 2;
            let uv_h = dh / 2;
            let src_uv_w = (aw / 2).max(1);
            let src_uv_h = (ah / 2).max(1);
            let uv_pitch = mapped_uv.RowPitch as usize;
            let uv_dst =
                std::slice::from_raw_parts_mut(mapped_uv.pData as *mut u8, uv_pitch * uv_h);
            for dy in 0..uv_h {
                let sy = (dy * src_uv_h) / uv_h;
                let src_row = uv_offset + sy * stride;
                let dst_row = dy * uv_pitch;
                if !is_p010 && uv_w == src_uv_w && src_row + uv_w * 2 <= data.len() {
                    uv_dst[dst_row..dst_row + uv_w * 2]
                        .copy_from_slice(&data[src_row..src_row + uv_w * 2]);
                } else if is_p010 {
                    for dx in 0..uv_w {
                        let sx = (dx * src_uv_w) / uv_w;
                        let off = src_row + sx * 4;
                        if off + 3 < data.len() {
                            uv_dst[dst_row + dx * 2] = data[off + 1];
                            uv_dst[dst_row + dx * 2 + 1] = data[off + 3];
                        }
                    }
                } else {
                    for dx in 0..uv_w {
                        let sx = (dx * src_uv_w) / uv_w;
                        let off = src_row + sx * 2;
                        if off + 1 < data.len() {
                            uv_dst[dst_row + dx * 2] = data[off];
                            uv_dst[dst_row + dx * 2 + 1] = data[off + 1];
                        }
                    }
                }
            }
            self.context.Unmap(&uv_tex, 0);
        }

        self.using_cpu_planes = true;
        Some((dw as u32, dh as u32))
    }

    pub fn render_nv12_frame(
        &self,
        active_w: u32,
        active_h: u32,
        fit: FitMode,
        grade: ColorGradeParams,
    ) {
        let (y_srv, uv_srv, tw, th, uv_x, uv_y) = if self.using_cpu_planes {
            let (Some(y), Some(uv)) = (&self.cpu_y_srv, &self.cpu_uv_srv) else {
                return;
            };
            (y, uv, self.cpu_size.0, self.cpu_size.1, 1.0_f32, 1.0_f32)
        } else {
            let (Some(y), Some(uv)) = (&self.nv12_y_srv, &self.nv12_uv_srv) else {
                return;
            };
            let (tw, th) = self.nv12_size;
            if tw == 0 || th == 0 {
                return;
            }
            let ux = (active_w.min(tw) as f32 / tw as f32).clamp(0.1, 1.0);
            let uy = (active_h.min(th) as f32 / th as f32).clamp(0.1, 1.0);
            (y, uv, tw, th, ux, uy)
        };
        if tw == 0 || th == 0 {
            return;
        }
        let fit_idx = match fit {
            FitMode::Fill => 0.0,
            FitMode::Fit => 1.0,
            FitMode::Stretch => 2.0,
            FitMode::Center => 3.0,
        };
        let params = ShaderParams {
            time: 0.0,
            dim: grade.dim,
            mode: uv_x,
            aspect: self.width as f32 / self.height.max(1) as f32,
            saturation: grade.saturation,
            hue_rad: grade.hue_rad,
            brightness: grade.brightness,
            contrast: grade.contrast,
            gamma: grade.gamma,
            src_aspect: active_w.max(1) as f32 / active_h.max(1) as f32,
            fit_mode: fit_idx,
            uv_scale_y: uv_y,
        };
        self.draw_fullscreen(&self.ps_nv12, Some((y_srv, uv_srv)), &params);
    }

    pub fn render_frame(&self, time_sec: f32, shader_mode: u32, grade: ColorGradeParams) {
        let params = ShaderParams {
            time: time_sec,
            dim: grade.dim,
            mode: shader_mode as f32,
            aspect: self.width as f32 / self.height.max(1) as f32,
            saturation: grade.saturation,
            hue_rad: grade.hue_rad,
            brightness: grade.brightness,
            contrast: grade.contrast,
            gamma: grade.gamma,
            src_aspect: self.width as f32 / self.height.max(1) as f32,
            fit_mode: 0.0,
            uv_scale_y: 1.0,
        };
        self.draw_fullscreen(&self.ps_shader, None, &params);
    }

    fn draw_fullscreen(
        &self,
        ps: &ID3D11PixelShader,
        nv12_srvs: Option<(&ID3D11ShaderResourceView, &ID3D11ShaderResourceView)>,
        params: &ShaderParams,
    ) {
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            if self
                .context
                .Map(&self.cbuffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
                .is_ok()
            {
                std::ptr::copy_nonoverlapping(
                    params as *const ShaderParams as *const u8,
                    mapped.pData as *mut u8,
                    std::mem::size_of::<ShaderParams>(),
                );
                self.context.Unmap(&self.cbuffer, 0);
            }

            let vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: self.width as f32,
                Height: self.height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };

            self.context
                .OMSetRenderTargets(Some(&[Some(self.rtv.clone())]), None);
            self.context.RSSetViewports(Some(&[vp]));
            self.context
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context.VSSetShader(&self.vs, None);
            self.context.PSSetShader(ps, None);
            self.context
                .PSSetConstantBuffers(0, Some(&[Some(self.cbuffer.clone())]));

            if let Some((y_srv, uv_srv)) = nv12_srvs {
                self.context
                    .PSSetShaderResources(0, Some(&[Some(y_srv.clone()), Some(uv_srv.clone())]));
                self.context
                    .PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            } else {
                self.context.PSSetShaderResources(0, Some(&[None, None]));
            }

            self.context.Draw(3, 0);
            let _ = self.swapchain.Present(0, DXGI_PRESENT(0));

            if nv12_srvs.is_some() {
                self.context.PSSetShaderResources(0, Some(&[None, None]));
            }
        }
    }
}

fn compute_fit_rects(
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    fit: FitMode,
) -> (RECT, RECT) {
    let full_src = RECT {
        left: 0,
        top: 0,
        right: src_w as i32,
        bottom: src_h as i32,
    };
    let full_dst = RECT {
        left: 0,
        top: 0,
        right: dst_w as i32,
        bottom: dst_h as i32,
    };
    let src_a = src_w as f32 / src_h.max(1) as f32;
    let dst_a = dst_w as f32 / dst_h.max(1) as f32;
    match fit {
        FitMode::Stretch => (full_src, full_dst),
        FitMode::Fill => {
            if src_a > dst_a {
                let crop_w = ((src_h as f32 * dst_a).round() as i32).clamp(2, src_w as i32);
                let ox = ((src_w as i32 - crop_w) / 2).max(0);
                (
                    RECT {
                        left: ox,
                        top: 0,
                        right: ox + crop_w,
                        bottom: src_h as i32,
                    },
                    full_dst,
                )
            } else {
                let crop_h = ((src_w as f32 / dst_a).round() as i32).clamp(2, src_h as i32);
                let oy = ((src_h as i32 - crop_h) / 2).max(0);
                (
                    RECT {
                        left: 0,
                        top: oy,
                        right: src_w as i32,
                        bottom: oy + crop_h,
                    },
                    full_dst,
                )
            }
        }
        FitMode::Fit | FitMode::Center => {
            if src_a > dst_a {
                let draw_h = ((dst_w as f32 / src_a).round() as i32).clamp(2, dst_h as i32);
                let oy = ((dst_h as i32 - draw_h) / 2).max(0);
                (
                    full_src,
                    RECT {
                        left: 0,
                        top: oy,
                        right: dst_w as i32,
                        bottom: oy + draw_h,
                    },
                )
            } else {
                let draw_w = ((dst_h as f32 * src_a).round() as i32).clamp(2, dst_w as i32);
                let ox = ((dst_w as i32 - draw_w) / 2).max(0);
                (
                    full_src,
                    RECT {
                        left: ox,
                        top: 0,
                        right: ox + draw_w,
                        bottom: dst_h as i32,
                    },
                )
            }
        }
    }
}

pub fn shader_mode_from_source(source: &str) -> u32 {
    match source {
        "shader:topo_lines" => 1,
        "shader:obsidian_wave" => 2,
        "shader:grid_pulse" => 3,
        "shader:solar_eclipse" => 4,
        "shader:aurora_veil" => 5,
        _ => 0,
    }
}

fn compile_hlsl(
    src: &str,
    entry: PCSTR,
    target: PCSTR,
) -> Result<windows::Win32::Graphics::Direct3D::ID3DBlob, String> {
    let mut blob = None;
    let mut err_blob = None;
    let res = unsafe {
        D3DCompile(
            src.as_ptr() as *const _,
            src.len(),
            None,
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut blob,
            Some(&mut err_blob),
        )
    };
    if res.is_ok() {
        Ok(blob.unwrap())
    } else {
        let msg = err_blob
            .map(|b| unsafe {
                let s = std::slice::from_raw_parts(
                    b.GetBufferPointer() as *const u8,
                    b.GetBufferSize(),
                );
                String::from_utf8_lossy(s).to_string()
            })
            .unwrap_or_else(|| "HLSL compile error".into());
        Err(msg)
    }
}
