//! Render a validated history image without probing stdin or writing temporary files.
use std::{
    cell::RefCell,
    env,
    io::{self, Write},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use crossterm::{cursor, queue, terminal};
use fast_image_resize::{images::Image, PixelType, ResizeAlg, ResizeOptions, Resizer};
use uclip_core::AppError;
use uclip_runtime::clipboard_native::png;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Protocol {
    Kitty,
    Iterm2,
    Sixel,
    Ansi,
    Plain,
}

impl Protocol {
    fn detect(var: impl Fn(&str) -> String) -> Self {
        match var("UCLIP_IMAGE_PROTOCOL").to_ascii_lowercase().as_str() {
            "kitty" => return Self::Kitty,
            "iterm2" => return Self::Iterm2,
            "sixel" => return Self::Sixel,
            "ansi" => return Self::Ansi,
            "plain" => return Self::Plain,
            _ => {}
        }

        let term = var("TERM");
        if term == "dumb" {
            return Self::Plain;
        }
        // A multiplexer can inherit the outer terminal's variables but swallow
        // graphics commands. Never assume passthrough or query the user's input.
        if term.starts_with("screen")
            || term.starts_with("tmux")
            || ["TMUX", "STY", "ZELLIJ"]
                .iter()
                .any(|key| !var(key).is_empty())
        {
            return Self::Ansi;
        }
        match var("TERM_PROGRAM").to_ascii_lowercase().as_str() {
            "kitty" | "ghostty" => Self::Kitty,
            "iterm.app" | "wezterm" => Self::Iterm2,
            "vscode" => Self::Ansi, // Inline images are opt-in.
            _ if matches!(term.as_str(), "xterm-kitty" | "xterm-ghostty")
                || !var("KITTY_WINDOW_ID").is_empty() =>
            {
                Self::Kitty
            }
            _ if !var("ITERM_SESSION_ID").is_empty() || !var("WEZTERM_PANE").is_empty() => {
                Self::Iterm2
            }
            _ if matches!(term.as_str(), "foot" | "foot-extra" | "xterm-sixel")
                || !var("WT_SESSION").is_empty() =>
            {
                Self::Sixel
            }
            _ => Self::Ansi,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Viewport {
    cols: u16,
    rows: u16,
    cell_width: u16,
    cell_height: u16,
}

impl Viewport {
    fn new(cols: u16, rows: u16) -> Self {
        let (cell_width, cell_height) = terminal::window_size()
            .ok()
            .and_then(|s| {
                Some((
                    s.width.checked_div(s.columns)?,
                    s.height.checked_div(s.rows)?,
                ))
            })
            .filter(|&(w, h)| (1..=256).contains(&w) && (1..=512).contains(&h))
            .unwrap_or((8, 16));
        Self {
            cols,
            rows,
            cell_width,
            cell_height,
        }
    }
}

pub(crate) struct ImagePreview {
    source: Image<'static>,
    protocol: Protocol,
    // Key repeats, help and pending Vi commands redraw the same preview.
    cache: RefCell<Option<(Viewport, Frame)>>,
}

struct Frame {
    cols: u16,
    rows: u16,
    body: Body,
}

enum Body {
    Graphics(Vec<u8>),
    Text(Vec<String>),
}

impl ImagePreview {
    pub(crate) fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, AppError> {
        let pixels = u64::from(width) * u64::from(height);
        if pixels == 0 || pixels > uclip_core::MAX_IMAGE_PIXELS || pixels * 4 != rgba.len() as u64 {
            return Err(crate::invalid());
        }
        let source = Image::from_vec_u8(width, height, rgba, PixelType::U8x4)
            .map_err(|_| crate::invalid())?;
        let protocol = Protocol::detect(|key| env::var(key).unwrap_or_default());
        // A standalone get may emit colors before any crossterm command
        // has enabled virtual terminal processing on the Windows console.
        #[cfg(windows)]
        let protocol = if crossterm::ansi_support::supports_ansi() {
            protocol
        } else {
            Protocol::Plain
        };
        Ok(Self {
            source,
            protocol,
            cache: RefCell::new(None),
        })
    }

    /// Draw in the picker's alternate screen. Only the detail view owns a cache.
    pub(crate) fn draw(
        &self,
        out: &mut impl Write,
        top: u16,
        cols: u16,
        rows: u16,
    ) -> io::Result<()> {
        if cols == 0 || rows == 0 {
            return Ok(());
        }
        let area = Viewport::new(cols, rows);
        let mut cache = self.cache.borrow_mut();
        let (_, frame) = match cache.as_ref() {
            Some(cached) if cached.0 == area => cached,
            _ => cache.insert((area, self.frame(area)?)),
        };
        let x = (cols - frame.cols) / 2;
        let y = top + (rows - frame.rows) / 2;
        match &frame.body {
            Body::Graphics(bytes) => {
                queue!(out, cursor::MoveTo(x, y))?;
                out.write_all(bytes)
            }
            Body::Text(lines) => {
                for (i, line) in lines.iter().enumerate() {
                    queue!(out, cursor::MoveTo(x, y + i as u16))?;
                    out.write_all(line.as_bytes())?;
                }
                Ok(())
            }
        }
    }

    /// Leave the shell prompt on a fresh line, even when starting at the
    /// bottom of the screen and the terminal does not advance past images.
    pub(crate) fn print(&self, out: &mut impl Write) -> io::Result<()> {
        let (cols, rows) = terminal::size()
            .ok()
            .filter(|&(w, h)| w > 0 && h > 0)
            .unwrap_or((80, 24));
        let frame = self.frame(Viewport::new(cols, rows.saturating_sub(1).max(1)))?;
        match frame.body {
            Body::Graphics(bytes) => {
                for _ in 0..frame.rows {
                    writeln!(out)?;
                }
                queue!(
                    out,
                    cursor::MoveUp(frame.rows),
                    cursor::MoveToColumn(0),
                    cursor::SavePosition
                )?;
                out.write_all(&bytes)?;
                queue!(out, cursor::RestorePosition, cursor::MoveDown(frame.rows))?;
            }
            Body::Text(lines) => {
                for line in lines {
                    writeln!(out, "{line}")?;
                }
            }
        }
        out.flush()
    }

    fn frame(&self, area: Viewport) -> io::Result<Frame> {
        let (cw, ch) = (f64::from(area.cell_width), f64::from(area.cell_height));
        let (w, h) = (
            f64::from(self.source.width()),
            f64::from(self.source.height()),
        );
        // Bound allocations even if a PTY reports implausible dimensions.
        let max_cols = f64::from(area.cols.min(1024));
        let max_rows = f64::from(area.rows.min(512));
        let scale = (max_cols * cw / w).min(max_rows * ch / h);
        if self.protocol == Protocol::Sixel {
            // Sixel positions physical pixels. Bound the cost of palette
            // quantization and reserve whole cells for the raster.
            let mut image = self.scaled(scale.min(1920.0 / w).min(1200.0 / h))?;
            dither_sixel_alpha(&mut image);
            let (width, height) = (image.width(), image.height());
            let sixel = icy_sixel::SixelImage::try_from_rgba(
                image.into_vec(),
                width as usize,
                height as usize,
            )
            .and_then(|image| image.encode())
            .map_err(io::Error::other)?;
            return Ok(Frame {
                cols: width.div_ceil(u32::from(area.cell_width)) as u16,
                rows: height.div_ceil(u32::from(area.cell_height)) as u16,
                body: Body::Graphics(sixel.into_bytes()),
            });
        }
        let cols = ((w * scale / cw).round() as u16).clamp(1, area.cols);
        let rows = ((h * scale / ch).round() as u16).clamp(1, area.rows);
        let body = match self.protocol {
            Protocol::Ansi | Protocol::Plain => {
                let color = self.protocol == Protocol::Ansi;
                let width = u32::from(cols);
                let height = u32::from(rows) * if color { 2 } else { 1 };
                let image = self.resize(width, height)?;
                Body::Text(text_rows(&image, color))
            }
            protocol => {
                // Let the terminal enlarge small images. Only downsample if
                // there are more pixels than the terminal can display.
                let image = self.scaled(scale.min(1.0))?;
                let png = png(image.width(), image.height(), image.into_vec())
                    .map_err(|_| io::Error::other("PNG encoding failed"))?;
                Body::Graphics(inline_png(protocol, cols, rows, &png)?)
            }
        };
        Ok(Frame { cols, rows, body })
    }

    fn scaled(&self, factor: f64) -> io::Result<Image<'static>> {
        let scale = |n| ((f64::from(n) * factor).round() as u32).max(1);
        self.resize(scale(self.source.width()), scale(self.source.height()))
    }

    fn resize(&self, width: u32, height: u32) -> io::Result<Image<'static>> {
        let mut output = Image::new(width, height, PixelType::U8x4);
        // Default Lanczos3 handles premultiplied alpha. Very thin strips
        // can be millions of pixels long even within the history pixel cap.
        // Avoid an unbounded convolution kernel on that axis.
        let options = (self.source.width().max(self.source.height()) > 65_535)
            .then(|| ResizeOptions::new().resize_alg(ResizeAlg::Nearest));
        Resizer::new()
            .resize(&self.source, &mut output, options.as_ref())
            .map_err(io::Error::other)?;
        Ok(output)
    }
}

// Sixel has only one bit of transparency. Spread partial coverage over
// neighboring pixels so translucent regions survive on any background.
fn dither_sixel_alpha(image: &mut Image<'_>) {
    const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    let stride = image.width() as usize * 4;
    for (y, row) in image.buffer_mut().chunks_exact_mut(stride).enumerate() {
        for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
            let threshold = BAYER[y % 4][x % 4] * 16 + 8;
            pixel[3] = if pixel[3] >= threshold { 255 } else { 0 };
        }
    }
}

fn inline_png(protocol: Protocol, cols: u16, rows: u16, png: &[u8]) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if protocol == Protocol::Kitty {
        // 3072 bytes encode to the protocol's 4096-byte limit. Suppress
        // terminal replies so they cannot become keystrokes in the picker.
        write!(bytes, "\x1b_Ga=T,f=100,q=2,C=1,c={cols},r={rows},")?;
        let mut chunks = png.chunks(3072).peekable();
        while let Some(chunk) = chunks.next() {
            let more = u8::from(chunks.peek().is_some());
            write!(bytes, "m={more};{}\x1b\\", STANDARD.encode(chunk))?;
            if more != 0 {
                bytes.extend_from_slice(b"\x1b_G");
            }
        }
    } else {
        write!(
            bytes,
            "\x1b]1337;File=inline=1;width={cols};height={rows};preserveAspectRatio=1:{}\x07",
            STANDARD.encode(png)
        )?;
    }
    Ok(bytes)
}

fn text_rows(image: &Image<'_>, color: bool) -> Vec<String> {
    use std::fmt::Write;
    let stride = image.width() as usize * 4;
    let pixels = image.buffer();
    let mut lines = Vec::new();
    for (row, pair) in pixels
        .chunks(if color { stride * 2 } else { stride })
        .enumerate()
    {
        let mut line = String::new();
        for (x, pixel) in pair[..stride].chunks_exact(4).enumerate() {
            // A neutral checkerboard keeps transparent content visible on
            // both light and dark terminals. Do not show hidden RGB values.
            let background = if (x / 2 + row) % 2 == 0 { 192 } else { 144 };
            let rgb = |pixel: &[u8]| {
                let alpha = u32::from(pixel[3]);
                [0, 1, 2]
                    .map(|i| (u32::from(pixel[i]) * alpha + background * (255 - alpha) + 127) / 255)
            };
            let [r, g, b] = rgb(pixel);
            if color {
                let [br, bg, bb] = rgb(&pair[stride + 4 * x..]);
                write!(line, "\x1b[38;2;{r};{g};{b};48;2;{br};{bg};{bb}m▀").unwrap();
            } else {
                let level = (r * 299 + g * 587 + b * 114) * 9 / 255000;
                line.push(b" .:-=+*#%@"[level as usize] as char);
            }
        }
        if color {
            line.push_str("\x1b[0m");
        }
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests;
