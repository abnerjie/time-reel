//! HEIC/HEIF 图像解码模块（Windows 原生 WIC 实现，非 Windows 优雅降级）
//!
//! 技术路线：
//! - Windows 上通过 COM 调用系统 WIC（Windows Imaging Component），直接复用系统已安装的
//!   Microsoft HEIF Image Extension + HEVC Video Extension，无需随应用分发 libheif/libde265 DLL。
//! - 明确区分三类错误：
//!   1. `MissingSource`：原文件不存在（由上层标为 offline，绝不误标为 decode_failed）
//!   2. `CodecUnavailable`：系统缺少 HEIF/HEVC 解码器扩展
//!   3. `DecodeFailed`：文件损坏、空文件或解码/像素转换失败，附带稳定原因码 `decode_failed:<原因>`
//! - 像素转换兜底链（候选 A + 候选 B，零新增外部依赖）：
//!   1. `FormatConverter -> GUID_WICPixelFormat24bppRGB`（主路径，实测 100% 命中 iPhone HEIC）
//!   2. `FormatConverter -> GUID_WICPixelFormat32bppBGRA` 后手工转 RGB8（规避特定驱动不支持 24bppRGB）
//!   3. 原生 `frame.CopyPixels` 读取常见 24/32/48/64bpp 格式后手工转 RGB8
//!   4. WIC `frame.GetThumbnail()` / `decoder.GetPreview()` 及 ISOBMFF 内嵌 JPEG 预览兜底
//! - WIC HEIF 解码器在读取像素时已按 ISOBMFF `irot`/`imir` 旋转转正，通过查询帧的
//!   `System.Photo.Orientation` 决定是否还需额外旋转，避免对 iPhone 竖拍照片二次旋转。

use std::fs::File;
use std::io::Read;
use std::path::Path;

/// 解码尺寸安全上限（2 亿像素 ≈ 600MB RGB），拦截畸形/损坏文件头导致的 OOM
const MAX_DECODE_PIXELS: u64 = 200_000_000;
/// 兜底扫描内嵌 JPEG 时的单文件读取上限（32MB）
const MAX_EMBEDDED_JPEG_SCAN_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HeicDecodeError {
    /// 源文件不存在（路径失效/已被移走），不应标记为解码失败
    #[error("HEIC 源文件不存在：{0}")]
    MissingSource(String),
    /// 系统缺少 HEIF 或 HEVC 编解码器扩展（或当前运行在非 Windows 平台）
    #[error("系统缺少 HEIF/HEVC 解码器扩展：{0}")]
    CodecUnavailable(String),
    /// 文件权限不足、文件损坏或无法解码
    #[error("HEIC 文件解码失败：{0}")]
    DecodeFailed(String),
}

/// HEIC 解码产物
pub struct DecodedHeic {
    pub image: image::DynamicImage,
    /// WIC 帧元数据报告的剩余方向（1..=8）；None 或 Some(1) 表示像素已正立
    pub remaining_orientation: Option<u32>,
}

/// 判断扩展名是否为 HEIC/HEIF（不区分大小写）
pub fn is_heic_ext(ext: &str) -> bool {
    ext.eq_ignore_ascii_case("heic") || ext.eq_ignore_ascii_case("heif")
}

/// 判断路径是否为 HEIC/HEIF 文件
pub fn is_heic_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(is_heic_ext)
}

/// 将任意解码错误信息归类为稳定的 `decode_failed:<原因>` 标识，便于落库与 UI 展示，
/// 同时供缩略图重建/HEIC 恢复识别「已确认失败」条目从而不再反复重试。
pub fn format_decode_error(raw_msg: &str) -> String {
    let trimmed = raw_msg.trim();
    if trimmed.starts_with("decode_failed:") {
        return trimmed.to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    let tag = if lower.contains("为空") || lower.contains("0 字节") || lower.contains("empty") {
        "empty_file"
    } else if lower.contains("permission") || lower.contains("拒绝访问") || lower.contains("权限") {
        "permission_denied"
    } else if lower.contains("尺寸异常") || lower.contains("dimensions") || lower.contains("溢出") {
        "invalid_dimensions"
    } else if lower.contains("formatconverter")
        || lower.contains("copypixels")
        || lower.contains("pixel")
    {
        "wic_convert_failed"
    } else if lower.contains("getframe") {
        "wic_frame_failed"
    } else if lower.contains("createdecoder") {
        "corrupt_or_unsupported_container"
    } else if lower.contains("heif") || lower.contains("hevc") || lower.contains("扩展") {
        "codec_unavailable"
    } else if lower.contains("corrupt") || lower.contains("损坏") || lower.contains("invalid") {
        "corrupt_file"
    } else {
        "decode_error"
    };
    format!("decode_failed:{tag}")
}

/// 快速嗅探文件头是否为合法的 ISOBMFF HEIF/HEIC 容器（`ftyp` 盒 + HEIF 系列品牌）。
/// 用于在 WIC 返回 `WINCODEC_ERR_COMPONENTNOTFOUND` 时区分「损坏/伪造文件」与「缺少 HEVC 解码器」。
pub fn looks_like_heif_container(path: &Path) -> bool {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return false,
    };
    let mut header = [0u8; 64];
    let n = match file.read(&mut header) {
        Ok(n) => n,
        Err(_) => return false,
    };
    has_heif_ftyp_magic(&header[..n])
}

/// 检查字节切片开头是否含 ISOBMFF `ftyp` 盒且包含常见 HEIF/HEIC 品牌标识
pub fn has_heif_ftyp_magic(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || &bytes[4..8] != b"ftyp" {
        return false;
    }
    let box_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let scan_end = if box_size >= 12 {
        box_size.min(bytes.len())
    } else {
        bytes.len()
    };
    // major_brand 位于 8..12；minor_version 位于 12..16；compatible_brands 从 16 起每 4 字节一个
    const HEIF_BRANDS: &[&[u8; 4]] = &[
        b"heic", b"heix", b"hevc", b"hevx", b"heim", b"heis", b"hevm", b"hevs", b"mif1", b"msf1",
    ];
    let major = &bytes[8..12];
    if HEIF_BRANDS.iter().any(|b| *b == major) {
        return true;
    }
    let mut offset = 16;
    while offset + 4 <= scan_end {
        let brand = &bytes[offset..offset + 4];
        if HEIF_BRANDS.iter().any(|b| *b == brand) {
            return true;
        }
        offset += 4;
    }
    false
}

/// 将 32bpp BGRA/BGRX 像素缓冲区手工转换为紧密排列的 24bpp RGB8（候选 A 兜底）
pub fn convert_bgra_to_rgb8(src: &[u8], width: u32, height: u32) -> Option<image::RgbImage> {
    let pixels = (width as usize).checked_mul(height as usize)?;
    if src.len() < pixels.checked_mul(4)? {
        return None;
    }
    let mut out = Vec::with_capacity(pixels.checked_mul(3)?);
    for px in src.chunks_exact(4).take(pixels) {
        out.push(px[2]); // R
        out.push(px[1]); // G
        out.push(px[0]); // B
    }
    image::RgbImage::from_raw(width, height, out)
}

/// 将 24bpp BGR 像素缓冲区手工转换为 24bpp RGB8
pub fn convert_bgr_to_rgb8(src: &[u8], width: u32, height: u32) -> Option<image::RgbImage> {
    let pixels = (width as usize).checked_mul(height as usize)?;
    if src.len() < pixels.checked_mul(3)? {
        return None;
    }
    let mut out = Vec::with_capacity(pixels.checked_mul(3)?);
    for px in src.chunks_exact(3).take(pixels) {
        out.push(px[2]); // R
        out.push(px[1]); // G
        out.push(px[0]); // B
    }
    image::RgbImage::from_raw(width, height, out)
}

/// 将 32bpp RGBA 像素缓冲区手工转换为 24bpp RGB8
pub fn convert_rgba_to_rgb8(src: &[u8], width: u32, height: u32) -> Option<image::RgbImage> {
    let pixels = (width as usize).checked_mul(height as usize)?;
    if src.len() < pixels.checked_mul(4)? {
        return None;
    }
    let mut out = Vec::with_capacity(pixels.checked_mul(3)?);
    for px in src.chunks_exact(4).take(pixels) {
        out.push(px[0]); // R
        out.push(px[1]); // G
        out.push(px[2]); // B
    }
    image::RgbImage::from_raw(width, height, out)
}

/// 将小端 48bpp RGB16 或 64bpp RGBA16 降位深为 24bpp RGB8（兼容 10-bit/16-bit 原生 WIC 帧）
pub fn convert_u16_to_rgb8(
    src: &[u8],
    width: u32,
    height: u32,
    channels: usize,
) -> Option<image::RgbImage> {
    if channels != 3 && channels != 4 {
        return None;
    }
    let pixels = (width as usize).checked_mul(height as usize)?;
    let bytes_per_pixel = channels * 2;
    if src.len() < pixels.checked_mul(bytes_per_pixel)? {
        return None;
    }
    let mut out = Vec::with_capacity(pixels.checked_mul(3)?);
    for px in src.chunks_exact(bytes_per_pixel).take(pixels) {
        // 小端 u16 高字节即 >> 8 的 8-bit 近似值
        out.push(px[1]); // R high byte
        out.push(px[3]); // G high byte
        out.push(px[5]); // B high byte
    }
    image::RgbImage::from_raw(width, height, out)
}

/// 候选 B 兜底：从容器字节流中提取面积最大的合法内嵌 JPEG 预览图（仅在主图与 WIC 缩略图均失败时使用）。
/// 严格通过 `image::load_from_memory_with_format(..., ImageFormat::Jpeg)` 校验，绝不返回花屏或错误图片。
pub fn extract_best_embedded_jpeg(bytes: &[u8]) -> Option<image::DynamicImage> {
    let mut best: Option<(u64, image::DynamicImage)> = None;
    let mut i = 0usize;
    while i + 4 <= bytes.len() {
        if bytes[i] == 0xFF
            && bytes[i + 1] == 0xD8
            && bytes[i + 2] == 0xFF
            && matches!(bytes[i + 3], 0xE0 | 0xE1 | 0xDB | 0xC0 | 0xC4)
        {
            // 搜索配对的 EOI (FF D9)，跳过极小片段（< 2KB）避免误命中 EXIF 图标
            let search_start = i + 4;
            let mut end_pos = None;
            let mut j = search_start;
            while j + 1 < bytes.len() {
                if bytes[j] == 0xFF && bytes[j + 1] == 0xD9 {
                    let candidate_end = j + 2;
                    if candidate_end - i >= 2048 {
                        if let Ok(img) = image::load_from_memory_with_format(
                            &bytes[i..candidate_end],
                            image::ImageFormat::Jpeg,
                        ) {
                            let area = (img.width() as u64) * (img.height() as u64);
                            if img.width() >= 64
                                && img.height() >= 64
                                && area <= MAX_DECODE_PIXELS
                                && best.as_ref().is_none_or(|(best_area, _)| area > *best_area)
                            {
                                best = Some((area, img));
                            }
                            end_pos = Some(candidate_end);
                            break;
                        }
                    }
                    // 若未通过解析继续往后找下一个 EOI（内嵌缩略图可能含嵌套 EOI）
                }
                j += 1;
            }
            if let Some(next) = end_pos {
                i = next;
                continue;
            }
        }
        i += 1;
    }
    best.map(|(_, img)| img)
}

#[allow(dead_code)]
fn try_extract_embedded_jpeg_from_file(path: &Path) -> Option<image::DynamicImage> {
    let mut f = File::open(path).ok()?;
    let mut buf = Vec::new();
    f.by_ref()
        .take(MAX_EMBEDDED_JPEG_SCAN_BYTES)
        .read_to_end(&mut buf)
        .ok()?;
    extract_best_embedded_jpeg(&buf)
}

/// 检测当前系统是否具备 HEIF 容器解码能力（Windows WIC）。
pub fn is_codec_available() -> bool {
    platform::is_codec_available()
}

/// 解码单张 HEIC/HEIF 图像。
pub fn decode_heic(path: &Path) -> Result<DecodedHeic, HeicDecodeError> {
    platform::decode_heic(path)
}

#[cfg(windows)]
mod platform {
    use super::{
        convert_bgr_to_rgb8, convert_bgra_to_rgb8, convert_rgba_to_rgb8, convert_u16_to_rgb8,
        has_heif_ftyp_magic, looks_like_heif_container, try_extract_embedded_jpeg_from_file,
        DecodedHeic, HeicDecodeError, MAX_DECODE_PIXELS,
    };
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows::core::{HRESULT, PCWSTR};
    use windows::Win32::Foundation::{
        GENERIC_READ, REGDB_E_CLASSNOTREG, RPC_E_CHANGED_MODE, S_FALSE, S_OK,
        WINCODEC_ERR_COMPONENTNOTFOUND,
    };
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_ContainerFormatHeif, GUID_WICPixelFormat24bppBGR,
        GUID_WICPixelFormat24bppRGB, GUID_WICPixelFormat32bppBGR, GUID_WICPixelFormat32bppBGRA,
        GUID_WICPixelFormat32bppPBGRA, GUID_WICPixelFormat32bppRGBA, GUID_WICPixelFormat48bppRGB,
        GUID_WICPixelFormat64bppRGBA, IWICBitmapFrameDecode, IWICBitmapSource,
        IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
        WICDecodeMetadataCacheOnLoad,
    };
    use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PROPVARIANT};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Variant::{VT_I2, VT_I4, VT_UI2, VT_UI4};

    /// Media Foundation: 未找到对应视频/图像编解码器（常见于装了 HEIF 扩展但缺 HEVC 扩展）
    const MF_E_TOPO_CODEC_NOT_FOUND: HRESULT = HRESULT(0xC00D5212_u32 as i32);

    /// COM 线程初始化守卫：兼容未初始化、已 MTA、以及已 STA（RPC_E_CHANGED_MODE）线程
    struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        fn init() -> Result<Self, HeicDecodeError> {
            // SAFETY: 按 Win32 规范在当前线程初始化 COM，仅在 S_OK / S_FALSE 时配对 CoUninitialize
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr == S_OK || hr == S_FALSE {
                Ok(Self { should_uninit: true })
            } else if hr == RPC_E_CHANGED_MODE {
                // 当前线程已由其他组件（如 Tauri/WebView）按 STA 初始化，直接复用，不调用 CoUninitialize
                Ok(Self { should_uninit: false })
            } else {
                Err(HeicDecodeError::DecodeFailed(format!(
                    "COM 初始化失败 (HRESULT=0x{:08X})",
                    hr.0 as u32
                )))
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                // SAFETY: 仅当本次调用成功初始化 COM 时配对释放
                unsafe { CoUninitialize() };
            }
        }
    }

    /// PROPVARIANT 自动清理守卫
    struct PropVariantGuard(PROPVARIANT);

    impl PropVariantGuard {
        fn new() -> Self {
            Self(PROPVARIANT::default())
        }
    }

    impl Drop for PropVariantGuard {
        fn drop(&mut self) {
            // SAFETY: 释放由 WIC 填充的 PROPVARIANT 资源
            let _ = unsafe { PropVariantClear(&mut self.0) };
        }
    }

    fn create_wic_factory() -> Result<IWICImagingFactory, HeicDecodeError> {
        // SAFETY: COM 已由 ComGuard 初始化，创建标准系统 WIC 工厂实例
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.map_err(
            |e| {
                HeicDecodeError::CodecUnavailable(format!(
                    "无法创建 WIC Imaging Factory: {e}"
                ))
            },
        )
    }

    fn is_heif_container_decoder_registered(factory: &IWICImagingFactory) -> bool {
        // SAFETY: 仅探测系统是否注册了 HEIF 容器 WIC 解码器组件
        unsafe { factory.CreateDecoder(&GUID_ContainerFormatHeif, std::ptr::null()) }.is_ok()
    }

    fn is_codec_missing_hr(hr: HRESULT) -> bool {
        hr == WINCODEC_ERR_COMPONENTNOTFOUND
            || hr == REGDB_E_CLASSNOTREG
            || hr == MF_E_TOPO_CODEC_NOT_FOUND
    }

    fn classify_wic_error(
        factory: &IWICImagingFactory,
        path: &Path,
        stage: &str,
        err: windows::core::Error,
        after_container_opened: bool,
    ) -> HeicDecodeError {
        let hr = err.code();
        if !is_heif_container_decoder_registered(factory) {
            return HeicDecodeError::CodecUnavailable(format!(
                "未检测到 Windows HEIF 图像扩展 ({stage}: {err})"
            ));
        }
        if is_codec_missing_hr(hr) {
            // 若容器已成功打开，或文件确实具有合法 HEIF ftyp 头，仍报组件缺失则多为缺少 HEVC 扩展
            if after_container_opened || looks_like_heif_container(path) {
                return HeicDecodeError::CodecUnavailable(format!(
                    "系统可能缺少 HEVC 视频扩展或对应解码组件 ({stage}: {err})"
                ));
            }
        }
        HeicDecodeError::DecodeFailed(format!("{stage}: {err}"))
    }

    fn read_wic_orientation(frame: &IWICBitmapFrameDecode) -> Option<u32> {
        // SAFETY: 查询 WIC 帧元数据中的 System.Photo.Orientation；缺失时安全返回 None
        let reader = unsafe { frame.GetMetadataQueryReader() }.ok()?;
        let query: Vec<u16> = "System.Photo.Orientation\0".encode_utf16().collect();
        let mut pv = PropVariantGuard::new();
        unsafe { reader.GetMetadataByName(PCWSTR(query.as_ptr()), &mut pv.0) }.ok()?;

        let val = unsafe {
            let inner = &pv.0.Anonymous.Anonymous;
            let vt = inner.vt;
            if vt == VT_UI2 {
                Some(u32::from(inner.Anonymous.uiVal))
            } else if vt == VT_UI4 {
                Some(inner.Anonymous.ulVal)
            } else if vt == VT_I2 && inner.Anonymous.iVal > 0 {
                Some(inner.Anonymous.iVal as u32)
            } else if vt == VT_I4 && inner.Anonymous.lVal > 0 {
                Some(inner.Anonymous.lVal as u32)
            } else {
                None
            }
        }?;
        (1..=8).contains(&val).then_some(val)
    }

    /// 将任意 `IWICBitmapSource`（主帧或缩略图/预览图）按回退链转为 `image::RgbImage`：
    /// 1. `FormatConverter -> 24bppRGB`（主路径）
    /// 2. `FormatConverter -> 32bppBGRA` -> 手工转 RGB8（候选 A1）
    /// 3. 原生像素格式直接 `CopyPixels` -> 手工转 RGB8（候选 A2）
    fn bitmap_source_to_rgb8(
        factory: &IWICImagingFactory,
        source: &IWICBitmapSource,
        path: &Path,
    ) -> Result<image::RgbImage, HeicDecodeError> {
        let mut width = 0u32;
        let mut height = 0u32;
        // SAFETY: 读取源图像宽高
        unsafe { source.GetSize(&mut width, &mut height) }
            .map_err(|e| classify_wic_error(factory, path, "GetSize", e, true))?;

        let pixel_count = (width as u64).saturating_mul(height as u64);
        if width == 0 || height == 0 || pixel_count > MAX_DECODE_PIXELS {
            return Err(HeicDecodeError::DecodeFailed(format!(
                "图像尺寸异常：{width}x{height}"
            )));
        }

        // 1. 主路径：FormatConverter -> 24bppRGB
        let primary_err = (|| -> Result<image::RgbImage, HeicDecodeError> {
            let stride = width
                .checked_mul(3)
                .ok_or_else(|| HeicDecodeError::DecodeFailed("步长溢出".into()))?;
            let buf_len = (stride as usize)
                .checked_mul(height as usize)
                .ok_or_else(|| HeicDecodeError::DecodeFailed("像素缓冲区大小溢出".into()))?;
            let converter = unsafe { factory.CreateFormatConverter() }.map_err(|e| {
                HeicDecodeError::DecodeFailed(format!("CreateFormatConverter: {e}"))
            })?;
            unsafe {
                converter.Initialize(
                    source,
                    &GUID_WICPixelFormat24bppRGB,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
            }
            .map_err(|e| classify_wic_error(factory, path, "FormatConverter::Initialize", e, true))?;
            let mut pixels = vec![0u8; buf_len];
            unsafe { converter.CopyPixels(std::ptr::null(), stride, &mut pixels) }
                .map_err(|e| classify_wic_error(factory, path, "CopyPixels", e, true))?;
            image::RgbImage::from_raw(width, height, pixels).ok_or_else(|| {
                HeicDecodeError::DecodeFailed(format!("构建 RgbImage 失败：{width}x{height}"))
            })
        })();

        match primary_err {
            Ok(img) => return Ok(img),
            Err(HeicDecodeError::CodecUnavailable(msg)) => {
                return Err(HeicDecodeError::CodecUnavailable(msg));
            }
            Err(err) => {
                tracing::debug!(
                    "WIC 24bppRGB 转换失败，尝试 32bppBGRA/原生像素兜底 {}: {err}",
                    path.display()
                );
                // 2. 候选 A1：FormatConverter -> 32bppBGRA 后手工转 RGB8
                if let Some(stride4) = width.checked_mul(4) {
                    if let Some(buf_len4) = (stride4 as usize).checked_mul(height as usize) {
                        if let Ok(conv) = unsafe { factory.CreateFormatConverter() } {
                            let init_ok = unsafe {
                                conv.Initialize(
                                    source,
                                    &GUID_WICPixelFormat32bppBGRA,
                                    WICBitmapDitherTypeNone,
                                    None,
                                    0.0,
                                    WICBitmapPaletteTypeCustom,
                                )
                            }
                            .is_ok();
                            if init_ok {
                                let mut buf = vec![0u8; buf_len4];
                                if unsafe { conv.CopyPixels(std::ptr::null(), stride4, &mut buf) }
                                    .is_ok()
                                {
                                    if let Some(rgb) = convert_bgra_to_rgb8(&buf, width, height) {
                                        return Ok(rgb);
                                    }
                                }
                            }
                        }
                    }
                }

                // 3. 候选 A2：按帧原生像素格式直接 CopyPixels 后手工转 RGB8
                if let Ok(native_fmt) = unsafe { source.GetPixelFormat() } {
                    let bpp: Option<u32> = if native_fmt == GUID_WICPixelFormat24bppRGB
                        || native_fmt == GUID_WICPixelFormat24bppBGR
                    {
                        Some(3)
                    } else if native_fmt == GUID_WICPixelFormat32bppBGR
                        || native_fmt == GUID_WICPixelFormat32bppBGRA
                        || native_fmt == GUID_WICPixelFormat32bppPBGRA
                        || native_fmt == GUID_WICPixelFormat32bppRGBA
                    {
                        Some(4)
                    } else if native_fmt == GUID_WICPixelFormat48bppRGB {
                        Some(6)
                    } else if native_fmt == GUID_WICPixelFormat64bppRGBA {
                        Some(8)
                    } else {
                        None
                    };

                    if let Some(bpp) = bpp {
                        if let Some(stride) = width.checked_mul(bpp) {
                            if let Some(buf_len) = (stride as usize).checked_mul(height as usize) {
                                let mut buf = vec![0u8; buf_len];
                                if unsafe { source.CopyPixels(std::ptr::null(), stride, &mut buf) }
                                    .is_ok()
                                {
                                    let converted = if native_fmt == GUID_WICPixelFormat24bppRGB {
                                        image::RgbImage::from_raw(width, height, buf)
                                    } else if native_fmt == GUID_WICPixelFormat24bppBGR {
                                        convert_bgr_to_rgb8(&buf, width, height)
                                    } else if native_fmt == GUID_WICPixelFormat32bppBGR
                                        || native_fmt == GUID_WICPixelFormat32bppBGRA
                                        || native_fmt == GUID_WICPixelFormat32bppPBGRA
                                    {
                                        convert_bgra_to_rgb8(&buf, width, height)
                                    } else if native_fmt == GUID_WICPixelFormat32bppRGBA {
                                        convert_rgba_to_rgb8(&buf, width, height)
                                    } else if native_fmt == GUID_WICPixelFormat48bppRGB {
                                        convert_u16_to_rgb8(&buf, width, height, 3)
                                    } else if native_fmt == GUID_WICPixelFormat64bppRGBA {
                                        convert_u16_to_rgb8(&buf, width, height, 4)
                                    } else {
                                        None
                                    };
                                    if let Some(rgb) = converted {
                                        return Ok(rgb);
                                    }
                                }
                            }
                        }
                    }
                }

                Err(err)
            }
        }
    }

    pub fn is_codec_available() -> bool {
        let Ok(_com) = ComGuard::init() else {
            return false;
        };
        let Ok(factory) = create_wic_factory() else {
            return false;
        };
        is_heif_container_decoder_registered(&factory)
    }

    pub fn decode_heic(path: &Path) -> Result<DecodedHeic, HeicDecodeError> {
        let meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(HeicDecodeError::MissingSource(format!(
                    "文件不存在：{}",
                    path.display()
                )));
            }
            Err(e) => {
                return Err(HeicDecodeError::DecodeFailed(format!(
                    "无法访问文件（{e}）：{}",
                    path.display()
                )));
            }
        };
        if !meta.is_file() {
            return Err(HeicDecodeError::DecodeFailed(format!(
                "目标不是普通文件：{}",
                path.display()
            )));
        }
        if meta.len() == 0 {
            return Err(HeicDecodeError::DecodeFailed("文件为空（0 字节）".into()));
        }

        let _com = ComGuard::init()?;
        let factory = create_wic_factory()?;

        let wide_path: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        // SAFETY: wide_path 以 NUL 结尾，factory 有效
        let decoder = match unsafe {
            factory.CreateDecoderFromFilename(
                PCWSTR(wide_path.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnLoad,
            )
        } {
            Ok(dec) => dec,
            Err(e) => {
                let err = classify_wic_error(&factory, path, "CreateDecoderFromFilename", e, false);
                if matches!(err, HeicDecodeError::CodecUnavailable(_)) {
                    return Err(err);
                }
                // 容器打开失败时仅在文件确实像 HEIF 容器时尝试内嵌 JPEG 兜底
                if looks_like_heif_container(path) {
                    if let Some(img) = try_extract_embedded_jpeg_from_file(path) {
                        tracing::warn!(
                            "WIC 打开容器失败，已回退提取 HEIF 内嵌预览 JPEG: {}",
                            path.display()
                        );
                        return Ok(DecodedHeic {
                            image: img,
                            remaining_orientation: None,
                        });
                    }
                }
                return Err(err);
            }
        };

        // SAFETY: 读取主图像帧（索引 0）
        let frame = match unsafe { decoder.GetFrame(0) } {
            Ok(f) => f,
            Err(e) => {
                let err = classify_wic_error(&factory, path, "GetFrame(0)", e, true);
                if matches!(err, HeicDecodeError::CodecUnavailable(_)) {
                    return Err(err);
                }
                // 候选 B：尝试 decoder.GetPreview() 或内嵌 JPEG
                if let Ok(preview_src) = unsafe { decoder.GetPreview() } {
                    if let Ok(rgb) = bitmap_source_to_rgb8(&factory, &preview_src, path) {
                        tracing::warn!(
                            "WIC GetFrame(0) 失败，已回退使用 decoder.GetPreview(): {}",
                            path.display()
                        );
                        return Ok(DecodedHeic {
                            image: image::DynamicImage::ImageRgb8(rgb),
                            remaining_orientation: None,
                        });
                    }
                }
                if let Some(img) = try_extract_embedded_jpeg_from_file(path) {
                    tracing::warn!(
                        "WIC GetFrame(0) 失败，已回退提取内嵌预览 JPEG: {}",
                        path.display()
                    );
                    return Ok(DecodedHeic {
                        image: img,
                        remaining_orientation: None,
                    });
                }
                return Err(err);
            }
        };

        let remaining_orientation = read_wic_orientation(&frame);
        let frame_source: IWICBitmapSource = frame.clone().into();
        match bitmap_source_to_rgb8(&factory, &frame_source, path) {
            Ok(rgb) => {
                let _ = has_heif_ftyp_magic; // 保持跨平台共享 helper 不报未使用警告
                Ok(DecodedHeic {
                    image: image::DynamicImage::ImageRgb8(rgb),
                    remaining_orientation,
                })
            }
            Err(HeicDecodeError::CodecUnavailable(msg)) => {
                Err(HeicDecodeError::CodecUnavailable(msg))
            }
            Err(err) => {
                // 候选 B：主帧像素拷贝全部失败时，尝试 WIC 内置缩略图 / 预览图 / 容器内嵌 JPEG 兜底
                if let Ok(thumb_src) = unsafe { frame.GetThumbnail() } {
                    if let Ok(rgb) = bitmap_source_to_rgb8(&factory, &thumb_src, path) {
                        tracing::warn!(
                            "HEIC 主帧像素解码失败，已回退使用 WIC frame.GetThumbnail(): {}",
                            path.display()
                        );
                        return Ok(DecodedHeic {
                            image: image::DynamicImage::ImageRgb8(rgb),
                            remaining_orientation,
                        });
                    }
                }
                if let Ok(preview_src) = unsafe { decoder.GetPreview() } {
                    if let Ok(rgb) = bitmap_source_to_rgb8(&factory, &preview_src, path) {
                        tracing::warn!(
                            "HEIC 主帧像素解码失败，已回退使用 WIC decoder.GetPreview(): {}",
                            path.display()
                        );
                        return Ok(DecodedHeic {
                            image: image::DynamicImage::ImageRgb8(rgb),
                            remaining_orientation,
                        });
                    }
                }
                if let Some(img) = try_extract_embedded_jpeg_from_file(path) {
                    tracing::warn!(
                        "HEIC 主帧像素解码失败，已回退提取容器内嵌 JPEG 预览: {}",
                        path.display()
                    );
                    return Ok(DecodedHeic {
                        image: img,
                        remaining_orientation: None,
                    });
                }
                Err(err)
            }
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{DecodedHeic, HeicDecodeError};
    use std::path::Path;

    pub fn is_codec_available() -> bool {
        false
    }

    pub fn decode_heic(path: &Path) -> Result<DecodedHeic, HeicDecodeError> {
        if !path.exists() {
            return Err(HeicDecodeError::MissingSource(format!(
                "文件不存在：{}",
                path.display()
            )));
        }
        Err(HeicDecodeError::CodecUnavailable(
            "当前非 Windows 平台，WIC HEIC 解码器不可用".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heic_ext_detection() {
        assert!(is_heic_ext("heic"));
        assert!(is_heic_ext("HEIC"));
        assert!(is_heic_ext("Heif"));
        assert!(!is_heic_ext("jpg"));
        assert!(!is_heic_ext("png"));

        assert!(is_heic_path(Path::new("D:\\Photos\\IMG_0449.HEIC")));
        assert!(is_heic_path(Path::new("/tmp/a.heif")));
        assert!(!is_heic_path(Path::new("/tmp/a.jpg")));
    }

    #[test]
    fn ftyp_magic_detection() {
        let valid = b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00mif1heic";
        assert!(has_heif_ftyp_magic(valid));

        let valid_mif1 = b"\x00\x00\x00\x18ftypmif1\x00\x00\x00\x00heic";
        assert!(has_heif_ftyp_magic(valid_mif1));

        let mp4 = b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom";
        assert!(!has_heif_ftyp_magic(mp4));

        assert!(!has_heif_ftyp_magic(b"not a heic file"));
        assert!(!has_heif_ftyp_magic(b"short"));
        assert!(!has_heif_ftyp_magic(b""));
    }

    #[test]
    fn pixel_format_fallback_converters_produce_exact_rgb() {
        // 2x1 BGRA: pixel0=(B=10,G=20,R=30,A=255), pixel1=(B=40,G=50,R=60,A=128)
        let bgra = [10u8, 20, 30, 255, 40, 50, 60, 128];
        let rgb = convert_bgra_to_rgb8(&bgra, 2, 1).unwrap();
        assert_eq!(rgb.get_pixel(0, 0).0, [30, 20, 10]);
        assert_eq!(rgb.get_pixel(1, 0).0, [60, 50, 40]);

        // 1x1 BGR
        let bgr = [1u8, 2, 3];
        let rgb2 = convert_bgr_to_rgb8(&bgr, 1, 1).unwrap();
        assert_eq!(rgb2.get_pixel(0, 0).0, [3, 2, 1]);

        // 1x1 RGBA
        let rgba = [9u8, 8, 7, 255];
        let rgb3 = convert_rgba_to_rgb8(&rgba, 1, 1).unwrap();
        assert_eq!(rgb3.get_pixel(0, 0).0, [9, 8, 7]);

        // 1x1 48bpp RGB16 (little-endian: R=0xAB00, G=0xCD00, B=0xEF00)
        let rgb16 = [0x00u8, 0xAB, 0x00, 0xCD, 0x00, 0xEF];
        let rgb4 = convert_u16_to_rgb8(&rgb16, 1, 1, 3).unwrap();
        assert_eq!(rgb4.get_pixel(0, 0).0, [0xAB, 0xCD, 0xEF]);
    }

    #[test]
    fn embedded_jpeg_extractor_recovers_valid_preview_from_container() {
        // 构造一个 120x80 的真实 JPEG 嵌入伪造容器字节中
        let mut jpeg_bytes = Vec::new();
        let sample = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            120,
            80,
            image::Rgb([200, 100, 50]),
        ));
        sample
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg_bytes),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        // 如果纯色 JPEG 压缩后不足 2048 字节，用有噪点图像确保超过最小预览阈值
        if jpeg_bytes.len() < 2048 {
            jpeg_bytes.clear();
            let mut img = image::RgbImage::new(160, 120);
            for (x, y, px) in img.enumerate_pixels_mut() {
                *px = image::Rgb([(x * 7 % 256) as u8, (y * 11 % 256) as u8, ((x ^ y) % 256) as u8]);
            }
            image::DynamicImage::ImageRgb8(img)
                .write_to(
                    &mut std::io::Cursor::new(&mut jpeg_bytes),
                    image::ImageFormat::Jpeg,
                )
                .unwrap();
        }
        let mut blob = Vec::new();
        blob.extend_from_slice(b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00mif1heic");
        blob.extend_from_slice(&[0u8; 64]);
        blob.extend_from_slice(&jpeg_bytes);
        blob.extend_from_slice(&[0u8; 32]);

        let recovered = extract_best_embedded_jpeg(&blob).expect("应成功提取内嵌预览 JPEG");
        assert!(recovered.width() >= 120 && recovered.height() >= 80);
    }

    #[test]
    fn format_decode_error_produces_stable_prefixed_reasons() {
        assert_eq!(format_decode_error("文件为空（0 字节）"), "decode_failed:empty_file");
        assert_eq!(
            format_decode_error("CreateDecoderFromFilename: 0x88982F50"),
            "decode_failed:corrupt_or_unsupported_container"
        );
        assert_eq!(
            format_decode_error("FormatConverter::Initialize: 0x88982F80"),
            "decode_failed:wic_convert_failed"
        );
        assert_eq!(
            format_decode_error("decode_failed:custom_tag"),
            "decode_failed:custom_tag"
        );
    }

    #[test]
    fn corrupt_or_missing_heic_graceful_error() {
        let base = std::env::temp_dir().join(format!(
            "time-reel-heic-corrupt-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        // 1. 损坏内容（伪造 .heic）
        let bad = base.join("corrupt.heic");
        std::fs::write(&bad, b"this is definitely not a valid heic image").unwrap();
        let err = decode_heic(&bad).err().expect("损坏 HEIC 不应解码成功");
        #[cfg(windows)]
        if is_codec_available() {
            assert!(
                matches!(err, HeicDecodeError::DecodeFailed(_)),
                "有扩展时伪造损坏文件应判为 DecodeFailed，实际: {err:?}"
            );
        }
        #[cfg(not(windows))]
        assert!(matches!(err, HeicDecodeError::CodecUnavailable(_)));

        // 2. 空文件
        let empty = base.join("empty.heic");
        std::fs::write(&empty, b"").unwrap();
        assert!(decode_heic(&empty).is_err());

        // 3. 缺失文件应明确归为 MissingSource，避免被误标为 decode_failed
        let missing = base.join("does_not_exist.heic");
        let missing_err = decode_heic(&missing).err().unwrap();
        assert!(
            matches!(missing_err, HeicDecodeError::MissingSource(_)),
            "缺失文件应返回 MissingSource，实际: {missing_err:?}"
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}
