use super::{OutputKind, PluginError};
use uclip_core::{ClipPayload, ErrorCode};

use image::{
    imageops::{resize, FilterType},
    GrayImage,
};
use wasmi::{
    errors::{ErrorKind, InstantiationError, MemoryError, TableError},
    CompilationMode, Config, EnforcedLimits, Engine, ExternType, Instance, Module, ResourceLimiter,
    Store, StoreLimits, StoreLimitsBuilder, TrapCode, ValType,
};

const WASM_MAGIC: [u8; 4] = *b"\0asm";
const MAX_WASM_BYTES: usize = 1024 * 1024;
const WASM_PAGE_BYTES: usize = 64 * 1024;
const MAX_MEMORY_BYTES: usize = 64 * 1024 * 1024;
const MAX_MEMORY_PAGES: u64 = (MAX_MEMORY_BYTES / WASM_PAGE_BYTES) as u64;
const MAX_TABLE_ELEMENTS: usize = 16_384;
const MAX_RECURSION_DEPTH: usize = 512;
const MAX_STACK_HEIGHT: usize = 1024 * 1024;
const FUEL_BUDGET: u64 = 1_000_000_000;

const MAX_INPUT_TEXT_BYTES: usize = 64 * 1024;
const MAX_INPUT_IMAGE_EDGE: u32 = 1280;
const MAX_OUTPUT_TEXT_BYTES: usize = 1024 * 1024;
const MAX_OUTPUT_IMAGE_DIM: u32 = 2048;
const MAX_OUTPUT_IMAGE_PIXELS: usize =
    (MAX_OUTPUT_IMAGE_DIM as usize) * (MAX_OUTPUT_IMAGE_DIM as usize);

pub(super) const V2_MAX_IO_BYTES: usize = uclip_core::MAX_TEXT_BYTES;
const BYTES_MODE_AUTO: u8 = 0;
const BYTES_MODE_FILE: u8 = 1;

const ERR_INVALID_INPUT: i64 = -1;
const ERR_LIMIT_EXCEEDED: i64 = -2;
const ERR_QR_NOT_FOUND: i64 = -3;
const ERR_MULTIPLE_QR_CODES: i64 = -4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum V1Profile {
    Standard,
    QrEncoder,
    QrScanner,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum ExecutionOutput {
    Text(String),
    Image {
        payload: ClipPayload,
        bytes: Vec<u8>,
    },
    File {
        bytes: Vec<u8>,
        extension: &'static str,
    },
}

struct PreparedInput {
    bytes: Vec<u8>,
    width: i32,
    height: i32,
}

pub(super) fn validate(wasm: &[u8]) -> Result<(), PluginError> {
    let _ = compile_and_check(wasm)?;
    Ok(())
}

pub(super) fn run(
    wasm: &[u8],
    action: usize,
    input: ClipPayload,
    output: OutputKind,
) -> Result<ClipPayload, PluginError> {
    run_v1(wasm, action, input, output, V1Profile::Standard)
}

pub(super) fn run_v1(
    wasm: &[u8],
    action: usize,
    input: ClipPayload,
    output: OutputKind,
    profile: V1Profile,
) -> Result<ClipPayload, PluginError> {
    // Version 40 takes ~1.32B to encode. Detecting two dense symbols on a
    // 1280² canvas takes ~2.58B before the scanner can report Multiple.
    let budget = match profile {
        V1Profile::Standard => FUEL_BUDGET,
        V1Profile::QrEncoder => 1_600_000_000,
        V1Profile::QrScanner => 3_000_000_000,
    };
    let prepared = prepare_input(input, profile)?;
    execute_wasm(wasm, action, &prepared, budget, |memory, raw| {
        decode_output(memory, raw, output)
    })
}

pub(super) fn run_v2(
    wasm: &[u8],
    action: usize,
    input: ClipPayload,
    output: OutputKind,
) -> Result<ExecutionOutput, PluginError> {
    let prepared = prepare_input_v2(input)?;
    // Highly compressible PNGs can hold millions of pixels in a few KiB.
    // Charge for the validated image dimensions as well as encoded bytes,
    // never exceeding the existing maximum for a 22 MiB item.
    let pixels = prepared.width as u64 * prepared.height as u64;
    let budget = FUEL_BUDGET
        .max(320 * prepared.bytes.len() as u64)
        .max(1600 * pixels)
        .min(320 * V2_MAX_IO_BYTES as u64);
    // An identity copy of a text record is always TXT, including text starting
    // with a file signature. Decoded files still use the content-based type.
    let mut result = execute_wasm(wasm, action, &prepared, budget, |memory, raw| {
        decode_output_v2(memory, raw, output)
    })?;
    if let ExecutionOutput::File { bytes, extension } = &mut result {
        if prepared.width == 0 && *bytes == prepared.bytes {
            *extension = "txt";
        }
    }
    Ok(result)
}

fn execute_wasm<T>(
    wasm: &[u8],
    action: usize,
    prepared: &PreparedInput,
    budget: u64,
    decode: impl FnOnce(&[u8], i64) -> Result<T, PluginError>,
) -> Result<T, PluginError> {
    let action = i32::try_from(action).map_err(|_| PluginError::Invalid)?;
    let input_len = i32::try_from(prepared.bytes.len()).map_err(|_| PluginError::Limit)?;

    let (engine, module) = compile_and_check(wasm)?;

    let limits = StoreLimitsBuilder::new()
        .memory_size(MAX_MEMORY_BYTES)
        .memories(1)
        .tables(1)
        .table_elements(MAX_TABLE_ELEMENTS)
        .instances(1)
        .build();
    let mut store = Store::new(&engine, limits);
    store.limiter(|limits: &mut StoreLimits| limits as &mut dyn ResourceLimiter);
    store.set_fuel(budget).map_err(|_| PluginError::Failed)?;

    let instance = Instance::new(&mut store, &module, &[]).map_err(map_exec_error)?;
    let memory = instance
        .get_memory(&store, "memory")
        .ok_or(PluginError::Invalid)?;
    let alloc = instance
        .get_typed_func::<i32, i32>(&store, "uclip_alloc")
        .map_err(|_| PluginError::Invalid)?;
    let exec = instance
        .get_typed_func::<(i32, i32, i32, i32, i32), i64>(&store, "uclip_run")
        .map_err(|_| PluginError::Invalid)?;

    let input_ptr = alloc.call(&mut store, input_len).map_err(map_exec_error)?;
    if input_ptr <= 0 {
        return Err(PluginError::Failed);
    }
    let input_offset = input_ptr as usize;
    let input_end = input_offset
        .checked_add(prepared.bytes.len())
        .ok_or(PluginError::Failed)?;
    if input_end > memory.data_size(&store) {
        return Err(PluginError::Failed);
    }
    memory
        .write(&mut store, input_offset, &prepared.bytes)
        .map_err(|_| PluginError::Failed)?;

    let raw = exec
        .call(
            &mut store,
            (
                action,
                input_ptr,
                input_len,
                prepared.width,
                prepared.height,
            ),
        )
        .map_err(map_exec_error)?;

    decode(memory.data(&store), raw)
}

fn compile_and_check(wasm: &[u8]) -> Result<(Engine, Module), PluginError> {
    if wasm.is_empty() {
        return Err(PluginError::Invalid);
    }
    if wasm.len() > MAX_WASM_BYTES {
        return Err(PluginError::Limit);
    }
    if wasm.len() < 8 || !wasm.starts_with(&WASM_MAGIC) {
        return Err(PluginError::Invalid);
    }

    let mut config = Config::default();
    config
        // Fuel only covers execution. Limit the work of parsing imported packages too.
        .enforced_limits(EnforcedLimits::strict())
        .consume_fuel(true)
        .compilation_mode(CompilationMode::Eager)
        .ignore_custom_sections(true)
        .wasm_multi_memory(false)
        .wasm_custom_page_sizes(false)
        .set_max_recursion_depth(MAX_RECURSION_DEPTH)
        .set_max_stack_height(MAX_STACK_HEIGHT)
        .set_max_cached_stacks(0);

    let engine = Engine::new(&config);
    let module = Module::new(&engine, wasm).map_err(map_compile_error)?;

    if module.imports().next().is_some() {
        return Err(PluginError::Invalid);
    }

    match module.get_export("memory") {
        Some(ExternType::Memory(mem)) => {
            if mem.is_64() {
                return Err(PluginError::Invalid);
            }
            if mem.minimum() > MAX_MEMORY_PAGES {
                return Err(PluginError::Limit);
            }
        }
        _ => return Err(PluginError::Invalid),
    }

    match module.get_export("uclip_alloc") {
        Some(ExternType::Func(func))
            if func.params() == [ValType::I32] && func.results() == [ValType::I32] => {}
        _ => return Err(PluginError::Invalid),
    }

    match module.get_export("uclip_run") {
        Some(ExternType::Func(func))
            if func.params()
                == [
                    ValType::I32,
                    ValType::I32,
                    ValType::I32,
                    ValType::I32,
                    ValType::I32,
                ]
                && func.results() == [ValType::I64] => {}
        _ => return Err(PluginError::Invalid),
    }

    Ok((engine, module))
}

fn prepare_input(input: ClipPayload, profile: V1Profile) -> Result<PreparedInput, PluginError> {
    match input {
        ClipPayload::Text(text) => prepare_text(text, MAX_INPUT_TEXT_BYTES),
        ClipPayload::Image {
            width,
            height,
            rgba,
        } => {
            validate_dimensions(width, height, &rgba)?;
            prepare_image_input(width, height, &rgba, profile)
        }
        ClipPayload::Files(_) => Err(PluginError::Invalid),
    }
}

fn prepare_text(text: String, limit: usize) -> Result<PreparedInput, PluginError> {
    if text.is_empty() {
        return Err(PluginError::Invalid);
    }
    if text.len() > limit {
        return Err(PluginError::Limit);
    }
    Ok(PreparedInput {
        bytes: text.into_bytes(),
        width: 0,
        height: 0,
    })
}

fn validate_dimensions(width: u32, height: u32, rgba: &[u8]) -> Result<(), PluginError> {
    let pixels = u64::from(width) * u64::from(height);
    if pixels > uclip_core::MAX_IMAGE_PIXELS {
        return Err(PluginError::Limit);
    }
    if pixels == 0 || pixels * 4 != rgba.len() as u64 {
        return Err(PluginError::Invalid);
    }
    Ok(())
}

// A screen-sized image can lose entire QR modules at the v1 input resolution.
// Locate a single grid before resizing and let the Wasm scanner decode it.
// Keep the whole frame when the detection is ambiguous or the grid is too large.
fn qr_region(image: &GrayImage) -> Option<GrayImage> {
    // Match the scanner's per-axis limit before allocating detector row buffers.
    if image.width().max(image.height()) > 16_384 || image.width().min(image.height()) < 21 {
        return None;
    }
    let mut prepared = rqrr::PreparedImage::prepare(image.clone());
    let grids = prepared.detect_grids();
    let [grid] = grids.as_slice() else {
        return None;
    };
    let span = |points: [i32; 4], edge: u32| {
        let min = (*points.iter().min()?).clamp(0, edge as i32) as u32;
        let max = (*points.iter().max()?).clamp(0, edge as i32) as u32;
        // Include the quiet zone and tolerate small corner estimation errors.
        let start = min.saturating_sub(32);
        let len = (max + 32).min(edge) - start;
        (min < max && len <= MAX_INPUT_IMAGE_EDGE).then_some((start, len))
    };
    let (x, w) = span(grid.bounds.map(|p| p.x), image.width())?;
    let (y, h) = span(grid.bounds.map(|p| p.y), image.height())?;
    Some(image::imageops::crop_imm(image, x, y, w, h).to_image())
}

fn prepare_image_input(
    width: u32,
    height: u32,
    rgba: &[u8],
    profile: V1Profile,
) -> Result<PreparedInput, PluginError> {
    let pixel_count =
        usize::try_from(u64::from(width) * u64::from(height)).map_err(|_| PluginError::Limit)?;
    let mut gray = Vec::new();
    gray.try_reserve_exact(pixel_count)
        .map_err(|_| PluginError::Limit)?;

    for px in rgba.chunks_exact(4) {
        let r = u32::from(px[0]);
        let g = u32::from(px[1]);
        let b = u32::from(px[2]);
        let a = u32::from(px[3]);
        // BT.601 luma composited over white: a * L(rgb) + (1 - a) * 255.
        let luma_1000 = 299 * r + 587 * g + 114 * b;
        let composited = (luma_1000 * a + 255_000 * (255 - a) + 127_500) / 255_000;
        gray.push(composited as u8);
    }

    let (out_w, out_h, bytes) = if width > MAX_INPUT_IMAGE_EDGE || height > MAX_INPUT_IMAGE_EDGE {
        let image = GrayImage::from_raw(width, height, gray).ok_or(PluginError::Invalid)?;
        let region = match profile {
            V1Profile::QrScanner => qr_region(&image),
            _ => None,
        };
        let scaled = region.unwrap_or_else(|| {
            let (w, h) = scaled_dimensions(width, height, MAX_INPUT_IMAGE_EDGE);
            resize(&image, w, h, FilterType::Triangle)
        });
        (scaled.width(), scaled.height(), scaled.into_raw())
    } else {
        (width, height, gray)
    };

    let expected = (out_w as usize)
        .checked_mul(out_h as usize)
        .ok_or(PluginError::Limit)?;
    if bytes.len() != expected {
        return Err(PluginError::Invalid);
    }
    let width_i32 = i32::try_from(out_w).map_err(|_| PluginError::Limit)?;
    let height_i32 = i32::try_from(out_h).map_err(|_| PluginError::Limit)?;

    Ok(PreparedInput {
        bytes,
        width: width_i32,
        height: height_i32,
    })
}

fn scaled_dimensions(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    let max_u64 = u64::from(max_edge);
    if width >= height {
        let w = u64::from(width);
        let h = u64::from(height);
        let scaled_h = ((h * max_u64 + w / 2) / w).clamp(1, max_u64) as u32;
        (max_edge, scaled_h)
    } else {
        let w = u64::from(width);
        let h = u64::from(height);
        let scaled_w = ((w * max_u64 + h / 2) / h).clamp(1, max_u64) as u32;
        (scaled_w, max_edge)
    }
}

fn prepare_input_v2(input: ClipPayload) -> Result<PreparedInput, PluginError> {
    match input {
        ClipPayload::Text(text) => prepare_text(text, V2_MAX_IO_BYTES),
        ClipPayload::Image {
            width,
            height,
            rgba,
        } => {
            validate_dimensions(width, height, &rgba)?;
            let bytes = uclip_runtime::clipboard_native::png(width, height, rgba)
                .map_err(|_| PluginError::Failed)?;
            if bytes.len() > V2_MAX_IO_BYTES {
                return Err(PluginError::Limit);
            }
            Ok(PreparedInput {
                bytes,
                width: width as i32,
                height: height as i32,
            })
        }
        ClipPayload::Files(_) => Err(PluginError::Invalid),
    }
}

fn map_protocol_error(raw: i64) -> PluginError {
    match raw {
        ERR_INVALID_INPUT => PluginError::Invalid,
        ERR_LIMIT_EXCEEDED => PluginError::Limit,
        ERR_QR_NOT_FOUND => PluginError::NoCode,
        ERR_MULTIPLE_QR_CODES => PluginError::Multiple,
        _ => PluginError::Failed,
    }
}

fn decode_output(memory: &[u8], raw: i64, output: OutputKind) -> Result<ClipPayload, PluginError> {
    if raw < 0 {
        return Err(map_protocol_error(raw));
    }

    let packed = raw as u64;
    let out_ptr = (packed >> 32) as usize;
    let out_len = (packed & 0xffff_ffff) as usize;

    match output {
        OutputKind::Text => decode_text_output(memory, out_ptr, out_len, MAX_OUTPUT_TEXT_BYTES)
            .map(ClipPayload::Text),
        OutputKind::Image => decode_image_output(memory, out_ptr, out_len),
        OutputKind::Bytes => Err(PluginError::Invalid),
    }
}

fn decode_output_v2(
    memory: &[u8],
    raw: i64,
    output: OutputKind,
) -> Result<ExecutionOutput, PluginError> {
    if raw < 0 {
        return Err(map_protocol_error(raw));
    }

    let packed = raw as u64;
    let out_ptr = (packed >> 32) as usize;
    let out_len = (packed & 0xffff_ffff) as usize;

    match output {
        OutputKind::Text => {
            decode_text_output(memory, out_ptr, out_len, V2_MAX_IO_BYTES).map(ExecutionOutput::Text)
        }
        OutputKind::Bytes => decode_bytes_output(memory, out_ptr, out_len),
        OutputKind::Image => Err(PluginError::Invalid),
    }
}

fn decode_text_output(
    memory: &[u8],
    out_ptr: usize,
    out_len: usize,
    max_bytes: usize,
) -> Result<String, PluginError> {
    if out_len == 0 {
        return Err(PluginError::Failed);
    }
    if out_len > max_bytes.min(uclip_core::MAX_TEXT_BYTES) {
        return Err(PluginError::Limit);
    }
    let out_end = out_ptr.checked_add(out_len).ok_or(PluginError::Failed)?;
    let slice = memory.get(out_ptr..out_end).ok_or(PluginError::Failed)?;
    if slice.contains(&0) {
        return Err(PluginError::Failed);
    }
    let text = std::str::from_utf8(slice).map_err(|_| PluginError::Failed)?;

    let mut owned = String::new();
    owned
        .try_reserve_exact(text.len())
        .map_err(|_| PluginError::Limit)?;
    owned.push_str(text);

    Ok(owned)
}

fn decode_bytes_output(
    memory: &[u8],
    out_ptr: usize,
    out_len: usize,
) -> Result<ExecutionOutput, PluginError> {
    if out_len == 0 {
        return Err(PluginError::Failed);
    }
    if out_len > V2_MAX_IO_BYTES {
        return Err(PluginError::Limit);
    }
    let out_end = out_ptr.checked_add(out_len).ok_or(PluginError::Failed)?;
    let slice = memory.get(out_ptr..out_end).ok_or(PluginError::Failed)?;
    let (&mode, data) = slice.split_first().ok_or(PluginError::Failed)?;
    if data.is_empty() {
        return Err(PluginError::Failed);
    }
    let force_file = match mode {
        BYTES_MODE_AUTO => false,
        BYTES_MODE_FILE => true,
        _ => return Err(PluginError::Invalid),
    };
    // Plain text can start with short signatures such as "BM" or "GIF".
    // A PDF, on the other hand, may consist entirely of printable ASCII.
    let text = readable_text(data);
    let extension = if data.starts_with(b"%PDF-") {
        "pdf"
    } else if let Some(text) = text {
        if !force_file {
            return Ok(ExecutionOutput::Text(text.to_owned()));
        }
        "txt"
    } else {
        use image::ImageFormat::{Bmp, Jpeg, Png, Tiff};
        if !force_file {
            if let Ok(format @ (Png | Jpeg | Bmp | Tiff)) = image::guess_format(data) {
                match uclip_runtime::clipboard_native::decode_image(data, Some(format)) {
                    Ok(payload) => {
                        return Ok(ExecutionOutput::Image {
                            payload,
                            bytes: data.to_vec(),
                        })
                    }
                    Err(err) if err.code == ErrorCode::LimitExceeded => {
                        return Err(PluginError::Limit)
                    }
                    Err(_) => {} // Preserve undecodable data as a file.
                }
            }
        }
        file_extension(data)
    };
    Ok(ExecutionOutput::File {
        bytes: data.to_vec(),
        extension,
    })
}

pub(super) fn readable_text(data: &[u8]) -> Option<&str> {
    std::str::from_utf8(data).ok().filter(|s| {
        !s.chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
    })
}

pub(super) fn file_extension(data: &[u8]) -> &'static str {
    const SIGNATURES: &[(&[u8], &str)] = &[
        (b"\x89PNG\r\n\x1a\n", "png"),
        (b"\xff\xd8\xff", "jpg"),
        (b"BM", "bmp"),
        (b"II*\0", "tif"),
        (b"MM\0*", "tif"),
        (b"GIF87a", "gif"),
        (b"GIF89a", "gif"),
        (b"PK\x03\x04", "zip"),
        (b"PK\x05\x06", "zip"),
        (b"PK\x07\x08", "zip"),
        (b"\x1f\x8b\x08", "gz"),
        (b"7z\xbc\xaf\x27\x1c", "7z"),
        (b"Rar!\x1a\x07", "rar"),
        (b"\x28\xb5\x2f\xfd", "zst"),
        (b"\xfd7zXZ\x00", "xz"),
        (b"BZh", "bz2"),
        (b"SQLite format 3\0", "sqlite"),
        (b"OggS\0", "ogg"),
        (b"fLaC", "flac"),
        (b"ID3", "mp3"),
    ];
    if data.starts_with(b"RIFF") {
        return match data.get(8..12) {
            Some(b"WEBP") => "webp",
            Some(b"WAVE") => "wav",
            _ => "bin",
        };
    }
    if data.get(4..8) == Some(b"ftyp") {
        return "mp4";
    }
    if data.get(257..263) == Some(b"ustar\0") {
        return "tar";
    }
    SIGNATURES
        .iter()
        .find_map(|(signature, ext)| data.starts_with(signature).then_some(*ext))
        .unwrap_or("bin")
}

fn decode_image_output(
    memory: &[u8],
    out_ptr: usize,
    out_len: usize,
) -> Result<ClipPayload, PluginError> {
    if out_len < 8 {
        return Err(PluginError::Failed);
    }
    let max_bytes = 8usize
        .checked_add(MAX_OUTPUT_IMAGE_PIXELS)
        .ok_or(PluginError::Limit)?;
    if out_len > max_bytes {
        return Err(PluginError::Limit);
    }
    let out_end = out_ptr.checked_add(out_len).ok_or(PluginError::Failed)?;
    let slice = memory.get(out_ptr..out_end).ok_or(PluginError::Failed)?;

    let width_bytes: [u8; 4] = slice
        .get(0..4)
        .and_then(|b| b.try_into().ok())
        .ok_or(PluginError::Failed)?;
    let height_bytes: [u8; 4] = slice
        .get(4..8)
        .and_then(|b| b.try_into().ok())
        .ok_or(PluginError::Failed)?;
    let pixels = slice.get(8..).ok_or(PluginError::Failed)?;

    let width = u32::from_le_bytes(width_bytes);
    let height = u32::from_le_bytes(height_bytes);
    if width == 0 || height == 0 {
        return Err(PluginError::Failed);
    }
    if width > MAX_OUTPUT_IMAGE_DIM || height > MAX_OUTPUT_IMAGE_DIM {
        return Err(PluginError::Limit);
    }

    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or(PluginError::Limit)?;
    if pixel_count > MAX_OUTPUT_IMAGE_PIXELS {
        return Err(PluginError::Limit);
    }
    if pixels.len() != pixel_count {
        return Err(PluginError::Failed);
    }

    let rgba_len = pixel_count.checked_mul(4).ok_or(PluginError::Limit)?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(rgba_len)
        .map_err(|_| PluginError::Limit)?;
    for &y in pixels {
        rgba.extend_from_slice(&[y, y, y, 255]);
    }

    let payload = ClipPayload::Image {
        width,
        height,
        rgba,
    };
    payload.validate().map_err(|_| PluginError::Limit)?;
    Ok(payload)
}

fn map_compile_error(err: wasmi::Error) -> PluginError {
    match err.kind() {
        ErrorKind::UserLimits(_) | ErrorKind::ImplementationLimits(_) => PluginError::Limit,
        _ => PluginError::Invalid,
    }
}

fn map_exec_error(err: wasmi::Error) -> PluginError {
    if matches!(
        err.as_trap_code(),
        Some(
            TrapCode::OutOfFuel
                | TrapCode::StackOverflow
                | TrapCode::OutOfSystemMemory
                | TrapCode::GrowthOperationLimited
        )
    ) {
        return PluginError::Limit;
    }
    match err.kind() {
        ErrorKind::Fuel(_)
        | ErrorKind::UserLimits(_)
        | ErrorKind::ImplementationLimits(_)
        | ErrorKind::Memory(
            MemoryError::ResourceLimiterDeniedAllocation
            | MemoryError::OutOfSystemMemory
            | MemoryError::OutOfFuel { .. },
        )
        | ErrorKind::Table(
            TableError::ResourceLimiterDeniedAllocation
            | TableError::OutOfSystemMemory
            | TableError::OutOfFuel { .. },
        )
        | ErrorKind::Instantiation(
            InstantiationError::TooManyInstances
            | InstantiationError::TooManyTables
            | InstantiationError::TooManyMemories
            | InstantiationError::FailedToInstantiateMemory(_)
            | InstantiationError::FailedToInstantiateTable(_),
        ) => PluginError::Limit,
        _ => PluginError::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_u32(out: &mut Vec<u8>, mut val: u32) {
        loop {
            let mut byte = (val & 0x7f) as u8;
            val >>= 7;
            if val != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if val == 0 {
                break;
            }
        }
    }

    fn push_i64(out: &mut Vec<u8>, mut val: i64) {
        loop {
            let byte = (val & 0x7f) as u8;
            val >>= 7;
            let done = (val == 0 && (byte & 0x40) == 0) || (val == -1 && (byte & 0x40) != 0);
            if done {
                out.push(byte);
                break;
            }
            out.push(byte | 0x80);
        }
    }

    fn push_i32(out: &mut Vec<u8>, val: i32) {
        push_i64(out, i64::from(val));
    }

    fn push_str(out: &mut Vec<u8>, text: &str) {
        push_u32(out, text.len() as u32);
        out.extend_from_slice(text.as_bytes());
    }

    fn push_section(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
        out.push(id);
        push_u32(out, payload.len() as u32);
        out.extend_from_slice(payload);
    }

    struct ModuleSpec<'a> {
        import_func: bool,
        export_memory: bool,
        bad_alloc_sig: bool,
        tables: u32,
        min_pages: u32,
        alloc_body: &'a [u8],
        run_body: &'a [u8],
        data: Option<(u32, &'a [u8])>,
    }

    impl<'a> ModuleSpec<'a> {
        fn minimal(run_body: &'a [u8]) -> Self {
            Self {
                import_func: false,
                export_memory: true,
                bad_alloc_sig: false,
                tables: 0,
                min_pages: 1,
                // i32.const 1024; end
                alloc_body: &[0x41, 0x80, 0x08, 0x0b],
                run_body,
                data: None,
            }
        }

        fn build(&self) -> Vec<u8> {
            let mut wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];

            // Type section: type 0 = alloc, type 1 = run.
            let mut types = Vec::new();
            push_u32(&mut types, 2);
            if self.bad_alloc_sig {
                types.extend_from_slice(&[0x60, 0x00, 0x01, 0x7f]);
            } else {
                types.extend_from_slice(&[0x60, 0x01, 0x7f, 0x01, 0x7f]);
            }
            types.extend_from_slice(&[0x60, 0x05, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f, 0x01, 0x7e]);
            push_section(&mut wasm, 1, &types);

            let fn_offset = if self.import_func {
                let mut imports = Vec::new();
                push_u32(&mut imports, 1);
                push_str(&mut imports, "env");
                push_str(&mut imports, "f");
                imports.push(0x00);
                push_u32(&mut imports, 0);
                push_section(&mut wasm, 2, &imports);
                1u32
            } else {
                0u32
            };

            // Function section: alloc (type 0), run (type 1).
            let mut funcs = Vec::new();
            push_u32(&mut funcs, 2);
            push_u32(&mut funcs, 0);
            push_u32(&mut funcs, 1);
            push_section(&mut wasm, 3, &funcs);

            if self.tables > 0 {
                let mut tables = Vec::new();
                push_u32(&mut tables, self.tables);
                for _ in 0..self.tables {
                    tables.extend_from_slice(&[0x70, 0x00, 0x01]);
                }
                push_section(&mut wasm, 4, &tables);
            }

            // Memory section.
            let mut mems = Vec::new();
            push_u32(&mut mems, 1);
            mems.push(0x00);
            push_u32(&mut mems, self.min_pages);
            push_section(&mut wasm, 5, &mems);

            // Export section.
            let mut exports = Vec::new();
            push_u32(&mut exports, if self.export_memory { 3 } else { 2 });
            if self.export_memory {
                push_str(&mut exports, "memory");
                exports.push(0x02);
                push_u32(&mut exports, 0);
            }
            push_str(&mut exports, "uclip_alloc");
            exports.push(0x00);
            push_u32(&mut exports, fn_offset);
            push_str(&mut exports, "uclip_run");
            exports.push(0x00);
            push_u32(&mut exports, fn_offset + 1);
            push_section(&mut wasm, 7, &exports);

            // Code section.
            let mut code = Vec::new();
            push_u32(&mut code, 2);
            for body in [self.alloc_body, self.run_body] {
                let mut func = Vec::new();
                func.push(0x00); // 0 local declarations
                func.extend_from_slice(body);
                push_u32(&mut code, func.len() as u32);
                code.extend_from_slice(&func);
            }
            push_section(&mut wasm, 10, &code);

            if let Some((offset, bytes)) = self.data {
                let mut data = Vec::new();
                push_u32(&mut data, 1);
                data.push(0x00);
                data.push(0x41);
                push_i32(&mut data, offset as i32);
                data.push(0x0b);
                push_u32(&mut data, bytes.len() as u32);
                data.extend_from_slice(bytes);
                push_section(&mut wasm, 11, &data);
            }

            wasm
        }
    }

    fn ret_i64_body(value: i64) -> Vec<u8> {
        let mut body = vec![0x42];
        push_i64(&mut body, value);
        body.push(0x0b);
        body
    }

    fn echo_run_body() -> Vec<u8> {
        // ((ptr as u64) << 32) | (len as u64)
        vec![
            0x20, 0x01, // local.get 1 (ptr)
            0xad, // i64.extend_i32_u
            0x42, 0x20, // i64.const 32
            0x86, // i64.shl
            0x20, 0x02, // local.get 2 (len)
            0xad, // i64.extend_i32_u
            0x84, // i64.or
            0x0b, // end
        ]
    }

    #[test]
    fn validate_checks_magic_size_imports_and_exports() {
        let echo = echo_run_body();
        let valid = ModuleSpec::minimal(&echo).build();
        assert!(validate(&valid).is_ok());

        assert!(matches!(validate(&[]), Err(PluginError::Invalid)));
        assert!(matches!(
            validate(b"not-wasm-bytes"),
            Err(PluginError::Invalid)
        ));

        let oversized = vec![0u8; MAX_WASM_BYTES + 1];
        assert!(matches!(validate(&oversized), Err(PluginError::Limit)));

        let mut imported = ModuleSpec::minimal(&echo);
        imported.import_func = true;
        assert!(matches!(
            validate(&imported.build()),
            Err(PluginError::Invalid)
        ));

        let mut no_mem = ModuleSpec::minimal(&echo);
        no_mem.export_memory = false;
        assert!(matches!(
            validate(&no_mem.build()),
            Err(PluginError::Invalid)
        ));

        let mut bad_sig = ModuleSpec::minimal(&echo);
        bad_sig.bad_alloc_sig = true;
        assert!(matches!(
            validate(&bad_sig.build()),
            Err(PluginError::Invalid)
        ));

        let mut huge_mem = ModuleSpec::minimal(&echo);
        huge_mem.min_pages = (MAX_MEMORY_PAGES as u32) + 1;
        assert!(matches!(
            validate(&huge_mem.build()),
            Err(PluginError::Limit)
        ));
    }

    #[test]
    fn run_echoes_text_and_validates_inputs_and_outputs() {
        let echo = echo_run_body();
        let wasm = ModuleSpec::minimal(&echo).build();

        let result = run(
            &wasm,
            0,
            ClipPayload::Text("hello".into()),
            OutputKind::Text,
        );
        let Ok(payload) = result else {
            panic!("expected valid text output");
        };
        assert_eq!(payload, ClipPayload::Text("hello".into()));

        let files = ClipPayload::Files(vec!["/tmp/a.txt".into()]);
        assert!(matches!(
            run(&wasm, 0, files, OutputKind::Text),
            Err(PluginError::Invalid)
        ));

        let too_large = ClipPayload::Text("a".repeat(MAX_INPUT_TEXT_BYTES + 1));
        assert!(matches!(
            run(&wasm, 0, too_large, OutputKind::Text),
            Err(PluginError::Limit)
        ));

        // NUL byte in text output is rejected.
        let ret_nul = ret_i64_body((2048i64 << 32) | 3);
        let mut nul_spec = ModuleSpec::minimal(&ret_nul);
        nul_spec.data = Some((2048, b"a\0b"));
        assert!(matches!(
            run(
                &nul_spec.build(),
                0,
                ClipPayload::Text("x".into()),
                OutputKind::Text
            ),
            Err(PluginError::Failed)
        ));

        // Empty text output is rejected.
        let ret_empty = ret_i64_body(2048i64 << 32);
        let empty_wasm = ModuleSpec::minimal(&ret_empty).build();
        assert!(matches!(
            run(
                &empty_wasm,
                0,
                ClipPayload::Text("x".into()),
                OutputKind::Text
            ),
            Err(PluginError::Failed)
        ));

        // Out-of-bounds output slice is rejected.
        let ret_oob = ret_i64_body((65_530i64 << 32) | 16);
        let oob_wasm = ModuleSpec::minimal(&ret_oob).build();
        assert!(matches!(
            run(
                &oob_wasm,
                0,
                ClipPayload::Text("x".into()),
                OutputKind::Text
            ),
            Err(PluginError::Failed)
        ));
    }

    #[test]
    fn run_maps_protocol_error_codes() {
        let cases = [
            (-1, PluginError::Invalid),
            (-2, PluginError::Limit),
            (-3, PluginError::NoCode),
            (-4, PluginError::Multiple),
            (-5, PluginError::Failed),
            (-99, PluginError::Failed),
        ];
        for (code, expected) in cases {
            let body = ret_i64_body(code);
            let wasm = ModuleSpec::minimal(&body).build();
            let result = run(&wasm, 0, ClipPayload::Text("x".into()), OutputKind::Text);
            match (result, expected) {
                (Err(PluginError::Invalid), PluginError::Invalid)
                | (Err(PluginError::Limit), PluginError::Limit)
                | (Err(PluginError::NoCode), PluginError::NoCode)
                | (Err(PluginError::Multiple), PluginError::Multiple)
                | (Err(PluginError::Failed), PluginError::Failed) => {}
                _ => panic!("unexpected error mapping for code {code}"),
            }
        }
    }

    #[test]
    fn image_input_grayscale_composite_and_scaling() {
        let rgba = vec![
            0, 0, 0, 0, // transparent black -> white (255)
            0, 0, 0, 255, // opaque black -> 0
            255, 255, 255, 255, // opaque white -> 255
            0, 0, 0, 128, // ~50% black over white -> 127
        ];
        let prepared = prepare_image_input(2, 2, &rgba, V1Profile::Standard);
        let Ok(prepared) = prepared else {
            panic!("expected valid 2x2 image");
        };
        assert_eq!(prepared.width, 2);
        assert_eq!(prepared.height, 2);
        assert_eq!(prepared.bytes, vec![255, 0, 255, 127]);

        assert_eq!(
            scaled_dimensions(2560, 1280, MAX_INPUT_IMAGE_EDGE),
            (1280, 640)
        );
        assert_eq!(
            scaled_dimensions(1000, 2000, MAX_INPUT_IMAGE_EDGE),
            (640, 1280)
        );
        assert_eq!(scaled_dimensions(4000, 1, MAX_INPUT_IMAGE_EDGE), (1280, 1));
    }

    #[test]
    fn qr_region_preserves_dense_modules_at_the_screen_edge_and_skips_multiple_grids() {
        let text = "x".repeat(2900);
        let code = qrcode::QrCode::with_error_correction_level(&text, qrcode::EcLevel::L)
            .unwrap()
            .render::<image::Luma<u8>>()
            .module_dimensions(3, 3)
            .build();
        let mut screen = GrayImage::from_pixel(1920, 1080, image::Luma([255]));
        let x = screen.width() - code.width();
        let y = screen.height() - code.height();
        image::imageops::replace(&mut screen, &code, x.into(), y.into());
        let region = qr_region(&screen).unwrap();
        assert!(region.width().max(region.height()) <= MAX_INPUT_IMAGE_EDGE);
        let mut prepared = rqrr::PreparedImage::prepare(region);
        assert_eq!(prepared.detect_grids()[0].decode().unwrap().1, text);

        image::imageops::replace(&mut screen, &code, 0, 0);
        assert!(qr_region(&screen).is_none());
    }

    #[test]
    fn run_decodes_gray_image_output_and_enforces_bounds() {
        // 2x1 grayscale image: [0, 255]
        let mut data = Vec::new();
        data.extend_from_slice(&2u32.to_le_bytes());
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&[0u8, 255u8]);

        let ret_img = ret_i64_body((2048i64 << 32) | (data.len() as i64));
        let mut spec = ModuleSpec::minimal(&ret_img);
        spec.data = Some((2048, &data));

        let result = run(
            &spec.build(),
            0,
            ClipPayload::Text("qr".into()),
            OutputKind::Image,
        );
        let Ok(payload) = result else {
            panic!("expected valid image output");
        };
        assert_eq!(
            payload,
            ClipPayload::Image {
                width: 2,
                height: 1,
                rgba: vec![0, 0, 0, 255, 255, 255, 255, 255],
            }
        );

        // Oversized image header (> 2048) rejected as Limit.
        let mut bad_dim = Vec::new();
        bad_dim.extend_from_slice(&(MAX_OUTPUT_IMAGE_DIM + 1).to_le_bytes());
        bad_dim.extend_from_slice(&1u32.to_le_bytes());
        let ret_bad = ret_i64_body((2048i64 << 32) | (bad_dim.len() as i64));
        let mut bad_spec = ModuleSpec::minimal(&ret_bad);
        bad_spec.data = Some((2048, &bad_dim));
        assert!(matches!(
            run(
                &bad_spec.build(),
                0,
                ClipPayload::Text("qr".into()),
                OutputKind::Image
            ),
            Err(PluginError::Limit)
        ));
    }

    #[test]
    fn run_enforces_table_limit_and_fuel_limit() {
        let echo = echo_run_body();
        let mut two_tables = ModuleSpec::minimal(&echo);
        two_tables.tables = 2;
        assert!(matches!(
            run(
                &two_tables.build(),
                0,
                ClipPayload::Text("x".into()),
                OutputKind::Text
            ),
            Err(PluginError::Limit)
        ));

        // loop { br 0 } with a small instruction budget to keep CI fast.
        let loop_wasm =
            ModuleSpec::minimal(&[0x03, 0x40, 0x0c, 0x00, 0x0b, 0x42, 0x00, 0x0b]).build();
        assert!(matches!(
            execute_wasm(
                &loop_wasm,
                0,
                &prepare_text("x".into(), 1).unwrap(),
                10_000,
                |_, _| Ok(())
            ),
            Err(PluginError::Limit)
        ));
    }

    #[test]
    fn v2_limits_and_isolation() {
        let echo = echo_run_body();
        let mut spec = ModuleSpec::minimal(&echo);
        spec.min_pages = 4;
        let wasm = spec.build();
        let input = ClipPayload::Text("x".repeat(128 * 1024));
        assert_eq!(
            run(&wasm, 0, input.clone(), OutputKind::Text),
            Err(PluginError::Limit)
        );
        assert_eq!(
            run_v2(&wasm, 0, input.clone(), OutputKind::Text),
            Ok(ExecutionOutput::Text("x".repeat(128 * 1024)))
        );
        let oversized = ClipPayload::Text("x".repeat(V2_MAX_IO_BYTES + 1));
        assert_eq!(
            run_v2(&wasm, 0, oversized, OutputKind::Text),
            Err(PluginError::Limit)
        );
        let files = ClipPayload::Files(vec!["/tmp/a".into()]);
        assert_eq!(
            run_v2(&wasm, 0, files, OutputKind::Text),
            Err(PluginError::Invalid)
        );
        let loop_wasm =
            ModuleSpec::minimal(&[0x03, 0x40, 0x0c, 0x00, 0x0b, 0x42, 0x00, 0x0b]).build();
        assert_eq!(
            execute_wasm(
                &loop_wasm,
                0,
                &prepare_input_v2(ClipPayload::Text("x".into())).unwrap(),
                10_000,
                |memory, raw| decode_output_v2(memory, raw, OutputKind::Text)
            ),
            Err(PluginError::Limit)
        );
    }

    #[test]
    fn v2_bytes_are_bounded_and_never_treated_as_paths() {
        for data in [&[][..], &[0], &[1], &[2, b'a'], &[255, b'a']] {
            assert!(decode_bytes_output(data, 0, data.len()).is_err());
        }
        assert_eq!(
            decode_bytes_output(&[], 0, V2_MAX_IO_BYTES + 1),
            Err(PluginError::Limit)
        );
        assert!(decode_bytes_output(&[0, 1], usize::MAX, 2).is_err());
        let png = uclip_runtime::clipboard_native::png(1, 1, vec![12, 180, 240, 128]).unwrap();
        for (mode, data, extension) in [
            (0, b"%PDF-1.7\n".as_slice(), "pdf"),
            (0, b"PK\x03\x04\x14\0", "zip"),
            (0, b"abc\0def", "bin"),
            (0, b"\x01\x02hello", "bin"),
            (0, b"\xff\xfe", "bin"),
            (1, b"/tmp/example", "txt"),
            (1, png.as_slice(), "png"),
        ] {
            let tagged = [&[mode][..], data].concat();
            assert_eq!(
                decode_bytes_output(&tagged, 0, tagged.len()),
                Ok(ExecutionOutput::File {
                    bytes: data.to_vec(),
                    extension
                })
            );
        }
        let text = "\0BM25 你好\r\n\t🌍";
        assert_eq!(
            decode_bytes_output(text.as_bytes(), 0, text.len()),
            Ok(ExecutionOutput::Text(text[1..].into()))
        );
    }
}
