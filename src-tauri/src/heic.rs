//! HEIC/HEIF 图像解码模块（Windows 原生 WIC 实现，非 Windows 优雅降级）
//!
//! 技术路线：
//! - Windows 上通过 COM 调用系统 WIC（Windows Imaging Component），直接复用系统已安装的
//!   Microsoft HEIF Image Extension + HEVC Video Extension，无需随应用分发 libheif/libde265 DLL。
//! - 明确区分「系统缺少 HEIF/HEVC 解码器扩展」(`CodecUnavailable`) 与「文件损坏或不可解码」
//!   (`DecodeFailed`)，保证在无扩展机器或面对损坏文件时均可优雅降级且不崩溃。
//! - WIC HEIF 解码器在读取像素时已按 ISOBMFF `irot`/`imir` 旋转转正，通过查询帧的
//!   `System.Photo.Orientation` 决定是否还需额外旋转，避免对 iPhone 竖拍照片二次旋转。

use std::fs::File;
use std::io::Read;
use std::path::Path;

/// 解码尺寸安全上限（2 亿像素 ≈ 600MB RGB），拦截畸形/损坏文件头导致的 OOM
const MAX_DECODE_PIXELS: u64 = 200_000_000;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HeicDecodeError {
    /// 系统缺少 HEIF 或 HEVC 编解码器扩展（或当前运行在非 Windows 平台）
    #[error("系统缺少 HEIF/HEVC 解码器扩展：{0}")]
    CodecUnavailable(String),
    /// 文件不存在、权限不足、文件损坏或无法解码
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
    use super::{has_heif_ftyp_magic, looks_like_heif_container, DecodedHeic, HeicDecodeError, MAX_DECODE_PIXELS};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows::core::{HRESULT, PCWSTR};
    use windows::Win32::Foundation::{
        GENERIC_READ, REGDB_E_CLASSNOTREG, RPC_E_CHANGED_MODE, S_FALSE, S_OK,
        WINCODEC_ERR_COMPONENTNOTFOUND,
    };
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_ContainerFormatHeif, GUID_WICPixelFormat24bppRGB,
        IWICBitmapFrameDecode, IWICImagingFactory, WICBitmapDitherTypeNone,
        WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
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
        if !path.is_file() {
            return Err(HeicDecodeError::DecodeFailed(format!(
                "文件不存在或不是普通文件：{}",
                path.display()
            )));
        }
        // 快速校验：确保不是空文件
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.len() == 0 {
                return Err(HeicDecodeError::DecodeFailed("文件为空（0 字节）".into()));
            }
        }

        let _com = ComGuard::init()?;
        let factory = create_wic_factory()?;

        let wide_path: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        // SAFETY: wide_path 以 NUL 结尾，factory 有效
        let decoder = unsafe {
            factory.CreateDecoderFromFilename(
                PCWSTR(wide_path.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnLoad,
            )
        }
        .map_err(|e| classify_wic_error(&factory, path, "CreateDecoderFromFilename", e, false))?;

        // SAFETY: 读取主图像帧（索引 0）
        let frame = unsafe { decoder.GetFrame(0) }
            .map_err(|e| classify_wic_error(&factory, path, "GetFrame(0)", e, true))?;

        let remaining_orientation = read_wic_orientation(&frame);

        let mut width = 0u32;
        let mut height = 0u32;
        // SAFETY: 读取帧宽高
        unsafe { frame.GetSize(&mut width, &mut height) }
            .map_err(|e| classify_wic_error(&factory, path, "GetSize", e, true))?;

        let pixel_count = (width as u64).saturating_mul(height as u64);
        if width == 0 || height == 0 || pixel_count > MAX_DECODE_PIXELS {
            return Err(HeicDecodeError::DecodeFailed(format!(
                "图像尺寸异常：{width}x{height}"
            )));
        }

        let stride = width
            .checked_mul(3)
            .ok_or_else(|| HeicDecodeError::DecodeFailed("步长溢出".into()))?;
        let buf_len = (stride as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| HeicDecodeError::DecodeFailed("像素缓冲区大小溢出".into()))?;

        // SAFETY: 创建格式转换器并将帧统一转为 24bpp RGB（兼容 8-bit/10-bit/HDR/YCbCr 等源格式）
        let converter = unsafe { factory.CreateFormatConverter() }
            .map_err(|e| HeicDecodeError::DecodeFailed(format!("CreateFormatConverter: {e}")))?;
        unsafe {
            converter.Initialize(
                &frame,
                &GUID_WICPixelFormat24bppRGB,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
        }
        .map_err(|e| classify_wic_error(&factory, path, "FormatConverter::Initialize", e, true))?;

        let mut pixels = vec![0u8; buf_len];
        // SAFETY: pixels 大小精确等于 stride * height，拷贝整帧 RGB 数据
        unsafe { converter.CopyPixels(std::ptr::null(), stride, &mut pixels) }
            .map_err(|e| classify_wic_error(&factory, path, "CopyPixels", e, true))?;

        let rgb = image::RgbImage::from_raw(width, height, pixels).ok_or_else(|| {
            HeicDecodeError::DecodeFailed(format!("构建 RgbImage 失败：{width}x{height}"))
        })?;

        let _ = has_heif_ftyp_magic; // 保持跨平台共享 helper 不报未使用警告
        Ok(DecodedHeic {
            image: image::DynamicImage::ImageRgb8(rgb),
            remaining_orientation,
        })
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{DecodedHeic, HeicDecodeError};
    use std::path::Path;

    pub fn is_codec_available() -> bool {
        false
    }

    pub fn decode_heic(_path: &Path) -> Result<DecodedHeic, HeicDecodeError> {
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

        assert!(is_heic_path(Path::new("D:\\照片\\IMG_0449.HEIC")));
        assert!(is_heic_path(Path::new("/tmp/a.heif")));
        assert!(!is_heic_path(Path::new("/tmp/a.jpg")));
    }

    #[test]
    fn ftyp_magic_detection() {
        // 标准 iPhone HEIC ftyp 盒：size=24, "ftyp", major="heic", minor=0, compat=["mif1", "heic"]
        let valid = b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00mif1heic";
        assert!(has_heif_ftyp_magic(valid));

        // major="mif1", compat="heic"
        let valid_mif1 = b"\x00\x00\x00\x18ftypmif1\x00\x00\x00\x00heic";
        assert!(has_heif_ftyp_magic(valid_mif1));

        // MP4 视频头不应误判为 HEIF
        let mp4 = b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom";
        assert!(!has_heif_ftyp_magic(mp4));

        // 损坏/纯文本/过短内容
        assert!(!has_heif_ftyp_magic(b"not a heic file"));
        assert!(!has_heif_ftyp_magic(b"short"));
        assert!(!has_heif_ftyp_magic(b""));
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

        // 3. 缺失文件
        let missing = base.join("does_not_exist.heic");
        assert!(decode_heic(&missing).is_err());

        let _ = std::fs::remove_dir_all(&base);
    }
}
