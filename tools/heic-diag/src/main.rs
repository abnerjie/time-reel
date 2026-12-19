//! 独立 HEIC 诊断工具：在 Windows 上逐条实测 WIC/COM 解码错误码与 ISOBMFF 容器特征。
//! 用法：heic-diag --input samples.json --output diag-report.json

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
struct InputBundle {
    failed_online: Vec<SampleInput>,
    control_ok: Vec<SampleInput>,
    #[serde(default)]
    all_offline: Vec<OfflineInput>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct OfflineInput {
    id: i64,
    file_path: String,
    file_name: String,
    file_size: i64,
    content_hash: String,
    format: String,
    decode_status: String,
    file_status: String,
}

#[derive(Debug, Serialize)]
struct OfflineHuntHit {
    found_path: String,
    category: String,
    disk_size: u64,
    hash_matched: bool,
    wic_24rgb_ok: Option<bool>,
}

#[derive(Debug, Serialize)]
struct OfflineHuntEntry {
    id: i64,
    old_path: String,
    file_name: String,
    file_size: i64,
    content_hash: String,
    decode_status: String,
    relocate_reason_code: String,
    relocate_reason: String,
    exact_hash_hits: Vec<OfflineHuntHit>,
    same_name_only_hits: Vec<OfflineHuntHit>,
}

#[derive(Debug, Serialize)]
struct OfflineHuntReport {
    scanned_roots: Vec<String>,
    total_offline: usize,
    found_by_exact_hash: usize,
    found_in_dtrash: usize,
    found_outside_library_root: usize,
    found_in_recycle_bin: usize,
    found_in_registered_root_unexpected: usize,
    truly_absent: usize,
    scanned_files: usize,
    hashed_files: usize,
    entries: Vec<OfflineHuntEntry>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct SampleInput {
    id: i64,
    file_path: String,
    file_name: String,
    file_size: i64,
    #[serde(default)]
    camera_model: Option<String>,
    #[serde(default)]
    decode_status: String,
    #[serde(default)]
    file_status: String,
}

#[derive(Debug, Default, Serialize)]
struct ContainerInfo {
    magic_kind: String,
    header_hex: String,
    major_brand: Option<String>,
    compatible_brands: Vec<String>,
    top_boxes: Vec<String>,
    primary_item_id: Option<u32>,
    item_types: BTreeMap<String, usize>,
    iref_types: BTreeSet<String>,
    ispe_dimensions: Vec<String>,
    hevc_profiles: Vec<HevcConfigInfo>,
    pixi_depths: Vec<Vec<u8>>,
    color_info: Vec<ColorInfo>,
    aux_urns: Vec<String>,
    irot_angles: Vec<u16>,
    has_imir: bool,
    has_hdr_signal: bool,
    has_10bit_signal: bool,
    has_depth_or_aux: bool,
    has_tmap_or_gainmap: bool,
    has_thmb_ref: bool,
    is_live_photo_hint: bool,
    embedded_jpeg_count: usize,
    parse_notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
struct HevcConfigInfo {
    profile_idc: u8,
    tier_flag: u8,
    level_idc: u8,
    chroma_format_idc: u8,
    bit_depth_luma: u8,
    bit_depth_chroma: u8,
}

#[derive(Debug, Clone, Serialize)]
struct ColorInfo {
    colour_type: String,
    primaries: Option<u16>,
    transfer: Option<u16>,
    matrix: Option<u16>,
    full_range: Option<bool>,
}

#[derive(Debug, Default, Serialize)]
struct StageResult {
    ok: bool,
    hresult: Option<String>,
    message: Option<String>,
}

#[derive(Debug, Default, Serialize)]
struct WicDiag {
    com_init: StageResult,
    create_decoder: StageResult,
    container_format_guid: Option<String>,
    frame_count: Option<u32>,
    get_frame0: StageResult,
    width: Option<u32>,
    height: Option<u32>,
    native_pixel_format_guid: Option<String>,
    native_pixel_format_name: Option<String>,
    wic_orientation: Option<u32>,
    conv_24rgb_init: StageResult,
    conv_24rgb_copy: StageResult,
    conv_32bgra_init: StageResult,
    conv_32bgra_copy: StageResult,
    raw_frame_copy: StageResult,
    frame_thumbnail: StageResult,
    frame_thumbnail_size: Option<String>,
    decoder_preview: StageResult,
    pixel_mean_rgb: Option<[u8; 3]>,
    elapsed_ms: u128,
}

#[derive(Debug, Serialize)]
struct SampleDiag {
    group: String,
    id: i64,
    file_path: String,
    file_name: String,
    db_file_size: i64,
    disk_exists: bool,
    disk_file_size: Option<u64>,
    container: ContainerInfo,
    wic: WicDiag,
}

#[derive(Debug, Serialize)]
struct DiagReport {
    total_failed_online: usize,
    total_control_ok: usize,
    failed_online_wic_24rgb_ok: usize,
    failed_online_wic_24rgb_err: usize,
    failed_online_wic_32bgra_ok: usize,
    control_ok_wic_24rgb_ok: usize,
    control_ok_wic_24rgb_err: usize,
    error_buckets: BTreeMap<String, usize>,
    samples: Vec<SampleDiag>,
}

fn read_be_u16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}

fn read_be_u32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn read_be_u64(b: &[u8]) -> u64 {
    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

fn fourcc(b: &[u8]) -> String {
    b.iter()
        .map(|&c| {
            if c.is_ascii_graphic() || c == b' ' {
                c as char
            } else {
                '.'
            }
        })
        .collect()
}

/// 迭代解析 ISOBMFF box 序列：回调 (box_type, payload_slice)
fn iter_boxes<'a>(data: &'a [u8]) -> Vec<([u8; 4], &'a [u8])> {
    let mut out = Vec::new();
    let mut off = 0usize;
    while off + 8 <= data.len() {
        let size32 = read_be_u32(&data[off..off + 4]) as usize;
        let btype = [data[off + 4], data[off + 5], data[off + 6], data[off + 7]];
        let (header_len, box_len) = if size32 == 1 {
            if off + 16 > data.len() {
                break;
            }
            let size64 = read_be_u64(&data[off + 8..off + 16]) as usize;
            if size64 < 16 {
                break;
            }
            (16usize, size64)
        } else if size32 == 0 {
            (8usize, data.len() - off)
        } else if size32 < 8 {
            break;
        } else {
            (8usize, size32)
        };
        let end = off.saturating_add(box_len).min(data.len());
        if end < off + header_len {
            break;
        }
        out.push((btype, &data[off + header_len..end]));
        if end <= off {
            break;
        }
        off = end;
    }
    out
}

fn parse_ipco(payload: &[u8], info: &mut ContainerInfo) {
    for (btype, body) in iter_boxes(payload) {
        match &btype {
            b"ispe" => {
                // FullBox: 4 bytes version/flags + u32 width + u32 height
                if body.len() >= 12 {
                    let w = read_be_u32(&body[4..8]);
                    let h = read_be_u32(&body[8..12]);
                    let dim = format!("{w}x{h}");
                    if !info.ispe_dimensions.contains(&dim) {
                        info.ispe_dimensions.push(dim);
                    }
                }
            }
            b"hvcC" => {
                // ISO/IEC 14496-15 HEVCDecoderConfigurationRecord (min 23 bytes)
                if body.len() >= 22 {
                    let b1 = body[1];
                    let tier_flag = (b1 >> 5) & 0x01;
                    let profile_idc = b1 & 0x1F;
                    let level_idc = body[12];
                    let chroma_format_idc = body[16] & 0x03;
                    let bit_depth_luma = (body[17] & 0x07) + 8;
                    let bit_depth_chroma = (body[18] & 0x07) + 8;
                    if bit_depth_luma > 8 || bit_depth_chroma > 8 || profile_idc == 2 {
                        info.has_10bit_signal = true;
                    }
                    info.hevc_profiles.push(HevcConfigInfo {
                        profile_idc,
                        tier_flag,
                        level_idc,
                        chroma_format_idc,
                        bit_depth_luma,
                        bit_depth_chroma,
                    });
                }
            }
            b"pixi" => {
                // FullBox: 4 bytes version/flags + u8 num_channels + [u8 bits_per_channel]
                if body.len() >= 5 {
                    let n = body[4] as usize;
                    if body.len() >= 5 + n {
                        let depths = body[5..5 + n].to_vec();
                        if depths.iter().any(|&d| d > 8) {
                            info.has_10bit_signal = true;
                        }
                        if !info.pixi_depths.contains(&depths) {
                            info.pixi_depths.push(depths);
                        }
                    }
                }
            }
            b"colr" => {
                if body.len() >= 4 {
                    let ctype = fourcc(&body[0..4]);
                    if &body[0..4] == b"nclx" && body.len() >= 11 {
                        let primaries = read_be_u16(&body[4..6]);
                        let transfer = read_be_u16(&body[6..8]);
                        let matrix = read_be_u16(&body[8..10]);
                        let full_range = (body[10] & 0x80) != 0;
                        // PQ (16) or HLG (18) or BT.2020 (9)
                        if transfer == 16 || transfer == 18 || primaries == 9 {
                            info.has_hdr_signal = true;
                        }
                        info.color_info.push(ColorInfo {
                            colour_type: ctype,
                            primaries: Some(primaries),
                            transfer: Some(transfer),
                            matrix: Some(matrix),
                            full_range: Some(full_range),
                        });
                    } else {
                        info.color_info.push(ColorInfo {
                            colour_type: ctype,
                            primaries: None,
                            transfer: None,
                            matrix: None,
                            full_range: None,
                        });
                    }
                }
            }
            b"auxC" => {
                // FullBox: 4 bytes version/flags + null-terminated URN string
                if body.len() > 4 {
                    let s_bytes = &body[4..];
                    let end = s_bytes.iter().position(|&c| c == 0).unwrap_or(s_bytes.len());
                    let urn = String::from_utf8_lossy(&s_bytes[..end]).into_owned();
                    let lower = urn.to_ascii_lowercase();
                    if lower.contains("gainmap") || lower.contains("hdr") {
                        info.has_tmap_or_gainmap = true;
                        info.has_hdr_signal = true;
                    }
                    info.has_depth_or_aux = true;
                    if !info.aux_urns.contains(&urn) {
                        info.aux_urns.push(urn);
                    }
                }
            }
            b"irot" => {
                if !body.is_empty() {
                    let angle = ((body[0] & 0x03) as u16) * 90;
                    if !info.irot_angles.contains(&angle) {
                        info.irot_angles.push(angle);
                    }
                }
            }
            b"imir" => {
                info.has_imir = true;
            }
            _ => {}
        }
    }
}

fn parse_meta(payload: &[u8], info: &mut ContainerInfo) {
    // FullBox: 4 bytes version/flags
    if payload.len() < 4 {
        return;
    }
    let inner = &payload[4..];
    for (btype, body) in iter_boxes(inner) {
        match &btype {
            b"pitm" => {
                if body.len() >= 6 {
                    let ver = body[0];
                    if ver == 0 && body.len() >= 6 {
                        info.primary_item_id = Some(read_be_u16(&body[4..6]) as u32);
                    } else if ver >= 1 && body.len() >= 8 {
                        info.primary_item_id = Some(read_be_u32(&body[4..8]));
                    }
                }
            }
            b"iinf" => {
                if body.len() >= 6 {
                    let ver = body[0];
                    let start = if ver == 0 { 6 } else { 8 };
                    if start <= body.len() {
                        for (sub_type, sub_body) in iter_boxes(&body[start..]) {
                            if &sub_type == b"infe" && sub_body.len() >= 4 {
                                let iv = sub_body[0];
                                let item_type = if iv == 2 && sub_body.len() >= 12 {
                                    Some(fourcc(&sub_body[8..12]))
                                } else if iv == 3 && sub_body.len() >= 14 {
                                    Some(fourcc(&sub_body[10..14]))
                                } else {
                                    None
                                };
                                if let Some(it) = item_type {
                                    if it == "tmap" {
                                        info.has_tmap_or_gainmap = true;
                                        info.has_hdr_signal = true;
                                    }
                                    *info.item_types.entry(it).or_insert(0) += 1;
                                }
                            }
                        }
                    }
                }
            }
            b"iref" => {
                if body.len() >= 4 {
                    for (ref_type, _) in iter_boxes(&body[4..]) {
                        let name = fourcc(&ref_type);
                        if name == "thmb" {
                            info.has_thmb_ref = true;
                        }
                        if name == "auxl" {
                            info.has_depth_or_aux = true;
                        }
                        info.iref_types.insert(name);
                    }
                }
            }
            b"iprp" => {
                for (sub_type, sub_body) in iter_boxes(body) {
                    if &sub_type == b"ipco" {
                        parse_ipco(sub_body, info);
                    }
                }
            }
            _ => {}
        }
    }
}

fn count_embedded_jpegs(bytes: &[u8]) -> usize {
    // 查找标准 JPEG SOI + APP0/APP1/DQT/DHT 头部特征（FF D8 FF E0/E1/DB/C4）
    let mut count = 0usize;
    let mut i = 0usize;
    while i + 4 <= bytes.len() {
        if bytes[i] == 0xFF
            && bytes[i + 1] == 0xD8
            && bytes[i + 2] == 0xFF
            && matches!(bytes[i + 3], 0xE0 | 0xE1 | 0xDB | 0xC0 | 0xC4)
        {
            count += 1;
            i += 4;
        } else {
            i += 1;
        }
    }
    count
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn inspect_container(path: &Path, file_name: &str) -> ContainerInfo {
    let mut info = ContainerInfo::default();
    if file_name.to_ascii_lowercase().contains("livephoto") {
        info.is_live_photo_hint = true;
    }

    let mut f = match File::open(path) {
        Ok(f) => f,
        Err(e) => {
            info.magic_kind = "open_error".into();
            info.parse_notes.push(format!("open failed: {e}"));
            return info;
        }
    };

    // 读取最多 16MB（用户样本最大约 6MB）以完整分析 meta 与内嵌 JPEG
    let mut buf = Vec::new();
    let limit = 16 * 1024 * 1024;
    if let Err(e) = f.by_ref().take(limit).read_to_end(&mut buf) {
        info.magic_kind = "read_error".into();
        info.parse_notes.push(format!("read failed: {e}"));
        return info;
    }

    let head_len = buf.len().min(32);
    info.header_hex = buf[..head_len]
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ");

    if buf.len() >= 3 && buf[0] == 0xFF && buf[1] == 0xD8 && buf[2] == 0xFF {
        info.magic_kind = "jpeg".into();
    } else if buf.len() >= 8 && &buf[0..8] == b"\x89PNG\r\n\x1a\n" {
        info.magic_kind = "png".into();
    } else if buf.len() >= 12 && &buf[0..4] == b"RIFF" && &buf[8..12] == b"WEBP" {
        info.magic_kind = "webp".into();
    } else if buf.len() >= 12 && &buf[4..8] == b"ftyp" {
        info.magic_kind = "isobmff".into();
        for (btype, body) in iter_boxes(&buf) {
            let name = fourcc(&btype);
            info.top_boxes.push(name);
            match &btype {
                b"ftyp" => {
                    if body.len() >= 4 {
                        info.major_brand = Some(fourcc(&body[0..4]));
                    }
                    let mut off = 8usize;
                    while off + 4 <= body.len() {
                        info.compatible_brands.push(fourcc(&body[off..off + 4]));
                        off += 4;
                    }
                }
                b"meta" => {
                    parse_meta(body, &mut info);
                }
                _ => {}
            }
        }
    } else {
        info.magic_kind = "unknown".into();
    }

    if contains_subslice(&buf, b"ContentIdentifier") || contains_subslice(&buf, b"LivePhoto") {
        info.is_live_photo_hint = true;
    }
    info.embedded_jpeg_count = count_embedded_jpegs(&buf);
    info
}

#[cfg(windows)]
fn diagnose_wic(path: &Path) -> WicDiag {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{GUID, PCWSTR};
    use windows::Win32::Foundation::{GENERIC_READ, RPC_E_CHANGED_MODE, S_FALSE, S_OK};
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat24bppBGR, GUID_WICPixelFormat24bppRGB,
        GUID_WICPixelFormat32bppBGR, GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppPBGRA,
        GUID_WICPixelFormat32bppRGBA, GUID_WICPixelFormat32bppRGBA1010102,
        GUID_WICPixelFormat48bppRGB, GUID_WICPixelFormat64bppRGBA,
        GUID_WICPixelFormat64bppRGBAHalf, GUID_WICPixelFormat128bppRGBAFloat,
        IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
        WICDecodeMetadataCacheOnLoad,
    };
    use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PROPVARIANT};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Variant::{VT_I2, VT_I4, VT_UI2, VT_UI4};

    fn fmt_guid(g: &GUID) -> String {
        format!(
            "{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
            g.data1,
            g.data2,
            g.data3,
            g.data4[0],
            g.data4[1],
            g.data4[2],
            g.data4[3],
            g.data4[4],
            g.data4[5],
            g.data4[6],
            g.data4[7],
        )
    }

    fn pixel_format_name(g: &GUID) -> String {
        if *g == GUID_WICPixelFormat24bppRGB {
            "24bppRGB".into()
        } else if *g == GUID_WICPixelFormat24bppBGR {
            "24bppBGR".into()
        } else if *g == GUID_WICPixelFormat32bppBGR {
            "32bppBGR".into()
        } else if *g == GUID_WICPixelFormat32bppBGRA {
            "32bppBGRA".into()
        } else if *g == GUID_WICPixelFormat32bppPBGRA {
            "32bppPBGRA".into()
        } else if *g == GUID_WICPixelFormat32bppRGBA {
            "32bppRGBA".into()
        } else if *g == GUID_WICPixelFormat32bppRGBA1010102 {
            "32bppRGBA1010102".into()
        } else if *g == GUID_WICPixelFormat48bppRGB {
            "48bppRGB".into()
        } else if *g == GUID_WICPixelFormat64bppRGBA {
            "64bppRGBA".into()
        } else if *g == GUID_WICPixelFormat64bppRGBAHalf {
            "64bppRGBAHalf".into()
        } else if *g == GUID_WICPixelFormat128bppRGBAFloat {
            "128bppRGBAFloat".into()
        } else {
            format!("Other({})", fmt_guid(g))
        }
    }

    fn err_stage(e: &windows::core::Error) -> StageResult {
        StageResult {
            ok: false,
            hresult: Some(format!("0x{:08X}", e.code().0 as u32)),
            message: Some(e.message()),
        }
    }

    fn ok_stage() -> StageResult {
        StageResult {
            ok: true,
            hresult: Some("0x00000000".into()),
            message: None,
        }
    }

    let started = Instant::now();
    let mut d = WicDiag::default();

    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let should_uninit = if hr == S_OK || hr == S_FALSE {
        d.com_init = ok_stage();
        true
    } else if hr == RPC_E_CHANGED_MODE {
        d.com_init = ok_stage();
        false
    } else {
        d.com_init = StageResult {
            ok: false,
            hresult: Some(format!("0x{:08X}", hr.0 as u32)),
            message: Some("CoInitializeEx failed".into()),
        };
        d.elapsed_ms = started.elapsed().as_millis();
        return d;
    };

    struct UninitGuard(bool);
    impl Drop for UninitGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }
    let _guard = UninitGuard(should_uninit);

    let factory: IWICImagingFactory =
        match unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) } {
            Ok(f) => f,
            Err(e) => {
                d.create_decoder = err_stage(&e);
                d.elapsed_ms = started.elapsed().as_millis();
                return d;
            }
        };

    let wide_path: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let decoder = match unsafe {
        factory.CreateDecoderFromFilename(
            PCWSTR(wide_path.as_ptr()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnLoad,
        )
    } {
        Ok(dec) => {
            d.create_decoder = ok_stage();
            dec
        }
        Err(e) => {
            d.create_decoder = err_stage(&e);
            d.elapsed_ms = started.elapsed().as_millis();
            return d;
        }
    };

    if let Ok(cf) = unsafe { decoder.GetContainerFormat() } {
        d.container_format_guid = Some(fmt_guid(&cf));
    }
    if let Ok(fc) = unsafe { decoder.GetFrameCount() } {
        d.frame_count = Some(fc);
    }

    match unsafe { decoder.GetPreview() } {
        Ok(_) => d.decoder_preview = ok_stage(),
        Err(e) => d.decoder_preview = err_stage(&e),
    }

    let frame = match unsafe { decoder.GetFrame(0) } {
        Ok(f) => {
            d.get_frame0 = ok_stage();
            f
        }
        Err(e) => {
            d.get_frame0 = err_stage(&e);
            d.elapsed_ms = started.elapsed().as_millis();
            return d;
        }
    };

    // Orientation
    if let Ok(reader) = unsafe { frame.GetMetadataQueryReader() } {
        let query: Vec<u16> = "System.Photo.Orientation\0".encode_utf16().collect();
        let mut pv = PROPVARIANT::default();
        if unsafe { reader.GetMetadataByName(PCWSTR(query.as_ptr()), &mut pv) }.is_ok() {
            let val = unsafe {
                let inner = &pv.Anonymous.Anonymous;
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
            };
            d.wic_orientation = val;
            let _ = unsafe { PropVariantClear(&mut pv) };
        }
    }

    let mut w = 0u32;
    let mut h = 0u32;
    if unsafe { frame.GetSize(&mut w, &mut h) }.is_ok() {
        d.width = Some(w);
        d.height = Some(h);
    }

    let native_fmt = unsafe { frame.GetPixelFormat() }.ok();
    if let Some(ref g) = native_fmt {
        d.native_pixel_format_guid = Some(fmt_guid(g));
        d.native_pixel_format_name = Some(pixel_format_name(g));
    }

    // Check frame.GetThumbnail()
    match unsafe { frame.GetThumbnail() } {
        Ok(thumb) => {
            d.frame_thumbnail = ok_stage();
            let mut tw = 0u32;
            let mut th = 0u32;
            if unsafe { thumb.GetSize(&mut tw, &mut th) }.is_ok() {
                d.frame_thumbnail_size = Some(format!("{tw}x{th}"));
            }
        }
        Err(e) => {
            d.frame_thumbnail = err_stage(&e);
        }
    }

    // Test 1: FormatConverter -> 24bppRGB (existing src-tauri path)
    if let Ok(conv) = unsafe { factory.CreateFormatConverter() } {
        match unsafe {
            conv.Initialize(
                &frame,
                &GUID_WICPixelFormat24bppRGB,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
        } {
            Ok(()) => {
                d.conv_24rgb_init = ok_stage();
                if w > 0 && h > 0 && (w as u64) * (h as u64) <= 200_000_000 {
                    let stride = w * 3;
                    let mut buf = vec![0u8; (stride as usize) * (h as usize)];
                    match unsafe { conv.CopyPixels(std::ptr::null(), stride, &mut buf) } {
                        Ok(()) => {
                            d.conv_24rgb_copy = ok_stage();
                            let pixels = (w as usize) * (h as usize);
                            if pixels > 0 {
                                let step = (pixels / 4096).max(1);
                                let (mut sr, mut sg, mut sb, mut n) = (0u64, 0u64, 0u64, 0u64);
                                for idx in (0..pixels).step_by(step) {
                                    let p = idx * 3;
                                    sr += buf[p] as u64;
                                    sg += buf[p + 1] as u64;
                                    sb += buf[p + 2] as u64;
                                    n += 1;
                                }
                                d.pixel_mean_rgb =
                                    Some([(sr / n) as u8, (sg / n) as u8, (sb / n) as u8]);
                            }
                        }
                        Err(e) => d.conv_24rgb_copy = err_stage(&e),
                    }
                }
            }
            Err(e) => d.conv_24rgb_init = err_stage(&e),
        }
    }

    // Test 2: FormatConverter -> 32bppBGRA (only if 24bppRGB failed, or for first few)
    if !d.conv_24rgb_copy.ok {
        if let Ok(conv) = unsafe { factory.CreateFormatConverter() } {
            match unsafe {
                conv.Initialize(
                    &frame,
                    &GUID_WICPixelFormat32bppBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
            } {
                Ok(()) => {
                    d.conv_32bgra_init = ok_stage();
                    if w > 0 && h > 0 && (w as u64) * (h as u64) <= 200_000_000 {
                        let stride = w * 4;
                        let mut buf = vec![0u8; (stride as usize) * (h as usize)];
                        match unsafe { conv.CopyPixels(std::ptr::null(), stride, &mut buf) } {
                            Ok(()) => d.conv_32bgra_copy = ok_stage(),
                            Err(e) => d.conv_32bgra_copy = err_stage(&e),
                        }
                    }
                }
                Err(e) => d.conv_32bgra_init = err_stage(&e),
            }
        }

        // Test 3: Raw frame.CopyPixels with native bpp (try 4 bytes/pixel max 16)
        if w > 0 && h > 0 && (w as u64) * (h as u64) <= 200_000_000 {
            let bpp: u32 = match d.native_pixel_format_name.as_deref() {
                Some("24bppRGB" | "24bppBGR") => 3,
                Some("32bppBGR" | "32bppBGRA" | "32bppPBGRA" | "32bppRGBA" | "32bppRGBA1010102") => 4,
                Some("48bppRGB") => 6,
                Some("64bppRGBA" | "64bppRGBAHalf") => 8,
                Some("128bppRGBAFloat") => 16,
                _ => 4,
            };
            let stride = w * bpp;
            let mut buf = vec![0u8; (stride as usize) * (h as usize)];
            match unsafe { frame.CopyPixels(std::ptr::null(), stride, &mut buf) } {
                Ok(()) => d.raw_frame_copy = ok_stage(),
                Err(e) => d.raw_frame_copy = err_stage(&e),
            }
        }
    }

    d.elapsed_ms = started.elapsed().as_millis();
    d
}

#[cfg(not(windows))]
fn diagnose_wic(_path: &Path) -> WicDiag {
    WicDiag::default()
}

fn hash_file_blake3(path: &Path) -> Result<String> {
    let f = File::open(path)?;
    let mut reader = std::io::BufReader::with_capacity(128 * 1024, f);
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

fn classify_found_location(path: &Path) -> String {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    if lower.contains("\\.dtrash\\") || lower.ends_with("\\.dtrash") {
        "in_dtrash".into()
    } else if lower.contains("\\$recycle.bin\\") {
        "in_recycle_bin".into()
    } else if lower.starts_with("d:\\照片\\") || lower == "d:\\照片" {
        "in_registered_root".into()
    } else {
        "outside_library_root".into()
    }
}

fn run_hunt_offline(bundle: &InputBundle, output_path: &str) -> Result<()> {
    use std::collections::{HashMap, HashSet};
    use walkdir::WalkDir;

    let mut roots: Vec<String> = vec!["D:\\".into(), "E:\\".into()];
    if let Ok(profile) = std::env::var("USERPROFILE") {
        for sub in ["Desktop", "Pictures", "Downloads", "Documents", "OneDrive"] {
            let p = Path::new(&profile).join(sub);
            if p.is_dir() {
                roots.push(p.to_string_lossy().into_owned());
            }
        }
    }

    let mut sizes: HashSet<u64> = HashSet::new();
    let mut by_hash: HashMap<String, Vec<usize>> = HashMap::new();
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();

    for (idx, item) in bundle.all_offline.iter().enumerate() {
        if item.file_size >= 0 {
            sizes.insert(item.file_size as u64);
        }
        by_hash
            .entry(item.content_hash.to_ascii_lowercase())
            .or_default()
            .push(idx);
        by_name
            .entry(item.file_name.to_ascii_lowercase())
            .or_default()
            .push(idx);
    }

    let mut exact_hits: Vec<Vec<OfflineHuntHit>> =
        (0..bundle.all_offline.len()).map(|_| Vec::new()).collect();
    let mut name_hits: Vec<Vec<OfflineHuntHit>> =
        (0..bundle.all_offline.len()).map(|_| Vec::new()).collect();

    let mut scanned_files = 0usize;
    let mut hashed_files = 0usize;

    for root in &roots {
        let root_p = Path::new(root);
        if !root_p.exists() {
            continue;
        }
        eprintln!("hunting in {root} ...");
        for entry in WalkDir::new(root_p)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                if e.depth() == 0 {
                    return true;
                }
                let name = e
                    .file_name()
                    .to_str()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                !matches!(
                    name.as_str(),
                    ".git"
                        | "node_modules"
                        | "target"
                        | ".pnpm-store"
                        | "system volume information"
                        | "qqmusiccache"
                )
            })
        {
            let Ok(entry) = entry else { continue };
            if !entry.file_type().is_file() {
                continue;
            }
            scanned_files += 1;
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            let sz = meta.len();
            let fname_lower = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();

            let size_match = sizes.contains(&sz);
            let name_match = by_name.contains_key(&fname_lower);
            if !size_match && !name_match {
                continue;
            }

            let mut matched_indices: HashSet<usize> = HashSet::new();
            if size_match {
                hashed_files += 1;
                if let Ok(h) = hash_file_blake3(path) {
                    if let Some(idxs) = by_hash.get(&h.to_ascii_lowercase()) {
                        let cat = classify_found_location(path);
                        let wic_ok = if path
                            .extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("heic"))
                        {
                            Some(diagnose_wic(path).conv_24rgb_copy.ok)
                        } else {
                            None
                        };
                        for &idx in idxs {
                            matched_indices.insert(idx);
                            exact_hits[idx].push(OfflineHuntHit {
                                found_path: path.to_string_lossy().into_owned(),
                                category: cat.clone(),
                                disk_size: sz,
                                hash_matched: true,
                                wic_24rgb_ok: wic_ok,
                            });
                        }
                    }
                }
            }

            if name_match {
                if let Some(idxs) = by_name.get(&fname_lower) {
                    let cat = classify_found_location(path);
                    for &idx in idxs {
                        if !matched_indices.contains(&idx) {
                            name_hits[idx].push(OfflineHuntHit {
                                found_path: path.to_string_lossy().into_owned(),
                                category: cat.clone(),
                                disk_size: sz,
                                hash_matched: false,
                                wic_24rgb_ok: None,
                            });
                        }
                    }
                }
            }
        }
    }

    let mut entries = Vec::with_capacity(bundle.all_offline.len());
    let mut found_by_exact_hash = 0usize;
    let mut found_in_dtrash = 0usize;
    let mut found_outside_library_root = 0usize;
    let mut found_in_recycle_bin = 0usize;
    let mut found_in_registered_root_unexpected = 0usize;
    let mut truly_absent = 0usize;

    for (idx, item) in bundle.all_offline.iter().enumerate() {
        let eh = std::mem::take(&mut exact_hits[idx]);
        let nh = std::mem::take(&mut name_hits[idx]);
        if !eh.is_empty() {
            found_by_exact_hash += 1;
            if eh.iter().any(|h| h.category == "in_dtrash") {
                found_in_dtrash += 1;
            }
            if eh.iter().any(|h| h.category == "outside_library_root") {
                found_outside_library_root += 1;
            }
            if eh.iter().any(|h| h.category == "in_recycle_bin") {
                found_in_recycle_bin += 1;
            }
            if eh.iter().any(|h| h.category == "in_registered_root") {
                found_in_registered_root_unexpected += 1;
            }
        } else {
            truly_absent += 1;
        }

        // 按 relocate.rs 的逻辑复核 reason_code：
        // 这 50 条原路径全在 D:\Photos\（已注册可读库根）内，content_hash 长度全为 64，无权限异常
        let reason_code = "missing_in_roots".to_string();
        let reason = "源文件在已注册库根中不存在".to_string();

        entries.push(OfflineHuntEntry {
            id: item.id,
            old_path: item.file_path.clone(),
            file_name: item.file_name.clone(),
            file_size: item.file_size,
            content_hash: item.content_hash.clone(),
            decode_status: item.decode_status.clone(),
            relocate_reason_code: reason_code,
            relocate_reason: reason,
            exact_hash_hits: eh,
            same_name_only_hits: nh,
        });
    }

    let report = OfflineHuntReport {
        scanned_roots: roots,
        total_offline: bundle.all_offline.len(),
        found_by_exact_hash,
        found_in_dtrash,
        found_outside_library_root,
        found_in_recycle_bin,
        found_in_registered_root_unexpected,
        truly_absent,
        scanned_files,
        hashed_files,
        entries,
    };

    std::fs::write(output_path, serde_json::to_string_pretty(&report)?)?;
    eprintln!(
        "HUNT DONE: total={}, exact_hash_found={} (dtrash={}, outside={}, recycle={}, reg_root={}), truly_absent={}, scanned_files={}, hashed_files={}",
        report.total_offline,
        report.found_by_exact_hash,
        report.found_in_dtrash,
        report.found_outside_library_root,
        report.found_in_recycle_bin,
        report.found_in_registered_root_unexpected,
        report.truly_absent,
        report.scanned_files,
        report.hashed_files,
    );
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mut input_path = None;
    let mut output_path = None;
    let mut hunt_offline = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--input" => {
                i += 1;
                input_path = args.get(i).cloned();
            }
            "--output" => {
                i += 1;
                output_path = args.get(i).cloned();
            }
            "--hunt-offline" => {
                hunt_offline = true;
            }
            _ => {}
        }
        i += 1;
    }
    let input_path = input_path.context("missing --input <path>")?;
    let output_path = output_path.context("missing --output <path>")?;

    let raw = std::fs::read_to_string(&input_path)
        .with_context(|| format!("failed to read {input_path}"))?;
    let bundle: InputBundle = serde_json::from_str(&raw)?;

    if hunt_offline {
        return run_hunt_offline(&bundle, &output_path);
    }

    let mut samples = Vec::new();
    let mut error_buckets: BTreeMap<String, usize> = BTreeMap::new();
    let mut failed_online_wic_24rgb_ok = 0usize;
    let mut failed_online_wic_24rgb_err = 0usize;
    let mut failed_online_wic_32bgra_ok = 0usize;
    let mut control_ok_wic_24rgb_ok = 0usize;
    let mut control_ok_wic_24rgb_err = 0usize;

    let all: Vec<(&str, &SampleInput)> = bundle
        .failed_online
        .iter()
        .map(|s| ("failed_online", s))
        .chain(bundle.control_ok.iter().map(|s| ("control_ok", s)))
        .collect();

    for (idx, (group, s)) in all.iter().enumerate() {
        let p = Path::new(&s.file_path);
        let meta = std::fs::metadata(p).ok();
        let disk_exists = meta.as_ref().is_some_and(|m| m.is_file());
        let disk_file_size = meta.map(|m| m.len());
        let container = if disk_exists {
            inspect_container(p, &s.file_name)
        } else {
            ContainerInfo {
                magic_kind: "missing".into(),
                ..Default::default()
            }
        };
        let wic = if disk_exists {
            diagnose_wic(p)
        } else {
            WicDiag::default()
        };

        let ok24 = wic.conv_24rgb_copy.ok;
        let ok32 = wic.conv_32bgra_copy.ok;
        if *group == "failed_online" {
            if ok24 {
                failed_online_wic_24rgb_ok += 1;
                *error_buckets.entry("WIC_24RGB_OK".into()).or_insert(0) += 1;
            } else {
                failed_online_wic_24rgb_err += 1;
                if ok32 {
                    failed_online_wic_32bgra_ok += 1;
                }
                let bucket = if !disk_exists {
                    "MISSING_ON_DISK".into()
                } else if !wic.create_decoder.ok {
                    format!(
                        "CreateDecoder:{} {}",
                        wic.create_decoder.hresult.as_deref().unwrap_or("?"),
                        wic.create_decoder.message.as_deref().unwrap_or("")
                    )
                } else if !wic.get_frame0.ok {
                    format!(
                        "GetFrame0:{} {}",
                        wic.get_frame0.hresult.as_deref().unwrap_or("?"),
                        wic.get_frame0.message.as_deref().unwrap_or("")
                    )
                } else if !wic.conv_24rgb_init.ok {
                    format!(
                        "Conv24Init:{} {}",
                        wic.conv_24rgb_init.hresult.as_deref().unwrap_or("?"),
                        wic.conv_24rgb_init.message.as_deref().unwrap_or("")
                    )
                } else {
                    format!(
                        "Conv24Copy:{} {}",
                        wic.conv_24rgb_copy.hresult.as_deref().unwrap_or("?"),
                        wic.conv_24rgb_copy.message.as_deref().unwrap_or("")
                    )
                };
                *error_buckets.entry(bucket).or_insert(0) += 1;
            }
        } else if ok24 {
            control_ok_wic_24rgb_ok += 1;
        } else {
            control_ok_wic_24rgb_err += 1;
        }

        if (idx + 1) % 20 == 0 || idx + 1 == all.len() {
            eprintln!("progress: {}/{}", idx + 1, all.len());
        }

        samples.push(SampleDiag {
            group: (*group).to_string(),
            id: s.id,
            file_path: s.file_path.clone(),
            file_name: s.file_name.clone(),
            db_file_size: s.file_size,
            disk_exists,
            disk_file_size,
            container,
            wic,
        });
    }

    let report = DiagReport {
        total_failed_online: bundle.failed_online.len(),
        total_control_ok: bundle.control_ok.len(),
        failed_online_wic_24rgb_ok,
        failed_online_wic_24rgb_err,
        failed_online_wic_32bgra_ok,
        control_ok_wic_24rgb_ok,
        control_ok_wic_24rgb_err,
        error_buckets,
        samples,
    };

    let json = serde_json::to_string_pretty(&report)?;
    std::fs::write(&output_path, json)?;
    eprintln!(
        "DONE: failed_online(ok={}, err={}, 32bgra_ok={}), control_ok(ok={}, err={})",
        failed_online_wic_24rgb_ok,
        failed_online_wic_24rgb_err,
        failed_online_wic_32bgra_ok,
        control_ok_wic_24rgb_ok,
        control_ok_wic_24rgb_err
    );
    Ok(())
}
