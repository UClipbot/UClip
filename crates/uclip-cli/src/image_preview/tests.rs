use super::*;
use uclip_core::ClipPayload;
use uclip_runtime::clipboard_native::decode_image;

fn area(cols: u16, rows: u16) -> Viewport {
    Viewport {
        cols,
        rows,
        cell_width: 8,
        cell_height: 16,
    }
}

fn preview(width: u32, height: u32, rgba: Vec<u8>, protocol: Protocol) -> ImagePreview {
    let mut image = ImagePreview::new(width, height, rgba).unwrap();
    image.graphics = Graphics::fixed(protocol);
    image
}

fn graphics(frame: Frame) -> Vec<u8> {
    let Body::Graphics(bytes) = frame.body else {
        panic!("missing graphic")
    };
    bytes
}

#[test]
fn environment_fallbacks_and_explicit_overrides() {
    let detect = |env: &[(&str, &str)]| {
        Graphics::detect(
            |key| {
                env.iter()
                    .find(|(k, _)| *k == key)
                    .map_or("", |(_, v)| v)
                    .into()
            },
            |_| probe::Replies::default(),
        )
        .protocol
    };
    assert_eq!(detect(&[]), Protocol::Ansi);
    assert_eq!(detect(&[("TERM", "dumb")]), Protocol::Plain);
    assert_eq!(detect(&[("TERM", "xterm-kitty")]), Protocol::Kitty);
    assert_eq!(detect(&[("TERM_PROGRAM", "ghostty")]), Protocol::Kitty);
    assert_eq!(detect(&[("TERM_PROGRAM", "iTerm.app")]), Protocol::Iterm2);
    assert_eq!(detect(&[("TERM_PROGRAM", "WezTerm")]), Protocol::Iterm2);
    assert_eq!(detect(&[("TERM", "foot")]), Protocol::Sixel);
    assert_eq!(detect(&[("WT_SESSION", "1")]), Protocol::Sixel);
    for mux in [("TMUX", "1"), ("TERM", "screen-256color"), ("ZELLIJ", "1")] {
        assert_eq!(detect(&[mux, ("KITTY_WINDOW_ID", "1")]), Protocol::Ansi);
    }
    assert_eq!(
        detect(&[("TERM_PROGRAM", "vscode"), ("WT_SESSION", "1")]),
        Protocol::Ansi
    );
    assert_eq!(
        detect(&[
            ("TERM_PROGRAM", "vscode"),
            ("UCLIP_IMAGE_PROTOCOL", "iterm2")
        ]),
        Protocol::Iterm2
    );
}

#[test]
fn inline_protocols_retain_exact_rgba_and_kitty_chunks_are_bounded() {
    let rgba: Vec<u8> = (0..64 * 64 * 4)
        .map(|i: u32| (i.wrapping_mul(0x9e3779b9) >> (i % 23)) as u8)
        .collect();
    for protocol in [Protocol::Kitty, Protocol::Iterm2] {
        let image = preview(64, 64, rgba.clone(), protocol);
        let frame = image.frame(area(80, 24)).unwrap();
        assert_eq!((frame.cols, frame.rows), (48, 24));
        let data = String::from_utf8(graphics(frame)).unwrap();
        let png = if protocol == Protocol::Kitty {
            assert!(data.starts_with("\x1b_Ga=T,f=100,q=2,C=1,c=48,r=24,"));
            let chunks: Vec<_> = data
                .strip_suffix("\x1b\\")
                .unwrap()
                .split("\x1b\\")
                .collect();
            assert!(chunks.len() > 1);
            let mut bytes = Vec::new();
            for (i, chunk) in chunks.iter().enumerate() {
                let (controls, encoded) = chunk.split_once(';').unwrap();
                assert!(controls.starts_with("\x1b_G"));
                let last = i + 1 == chunks.len();
                assert!(controls.ends_with(if last { "m=0" } else { "m=1" }));
                assert!(encoded.len() <= 4096 && (last || encoded.len() == 4096));
                bytes.extend(STANDARD.decode(encoded).unwrap());
            }
            bytes
        } else {
            assert!(data
                .starts_with("\x1b]1337;File=inline=1;width=48;height=24;preserveAspectRatio=1:"));
            STANDARD
                .decode(
                    data.strip_suffix('\x07')
                        .unwrap()
                        .split_once(':')
                        .unwrap()
                        .1,
                )
                .unwrap()
        };
        assert_eq!(
            decode_image(&png, None).unwrap(),
            ClipPayload::Image {
                width: 64,
                height: 64,
                rgba: rgba.clone()
            }
        );
    }
}

#[test]
fn sixel_scales_to_actual_pixels_and_keeps_primary_colors() {
    let mut rgba = [255, 0, 0, 255].repeat(8 * 4);
    rgba.extend([0, 0, 255, 255].repeat(8 * 4));
    let image = preview(8, 8, rgba, Protocol::Sixel);
    let frame = image.frame(area(2, 1)).unwrap();
    let bytes = graphics(frame);
    assert!(bytes.starts_with(b"\x1bP") && bytes.ends_with(b"\x1b\\"));
    let result = icy_sixel::SixelImage::decode(&bytes).unwrap();
    assert_eq!(result.width, 16);
    assert!(result.height >= 16 && result.height < 22); // final band may be padded
    assert_eq!(&result.pixels[..4], &[255, 0, 0, 255]);
    assert_eq!(&result.pixels[15 * 16 * 4..][..4], &[0, 0, 255, 255]);
}

#[test]
fn sixel_preserves_partial_opacity_instead_of_dropping_faint_images() {
    for (alpha, expected) in [(0, 0), (64, 64), (128, 128), (192, 192), (255, 256)] {
        let image = preview(16, 16, [255, 0, 0, alpha].repeat(256), Protocol::Sixel);
        let data = graphics(image.frame(area(2, 1)).unwrap());
        let decoded = icy_sixel::SixelImage::decode(&data).unwrap();
        let visible = decoded
            .pixels
            .chunks_exact(4)
            .filter(|px| px[3] != 0)
            .count();
        assert_eq!(visible, expected, "alpha = {alpha}");
    }
}

#[test]
fn half_blocks_use_both_pixel_rows_and_alpha_while_plain_has_no_escapes() {
    let image = preview(
        2,
        2,
        vec![255, 0, 0, 255, 77, 88, 99, 0, 0, 0, 255, 255, 0, 0, 0, 128],
        Protocol::Ansi,
    );
    let Body::Text(lines) = image.frame(area(2, 1)).unwrap().body else {
        panic!()
    };
    assert_eq!(
        lines,
        ["\x1b[38;2;255;0;0;48;2;0;0;255m▀\x1b[38;2;192;192;192;48;2;96;96;96m▀\x1b[0m"]
    );
    let image = preview(
        2,
        1,
        vec![0, 0, 0, 255, 255, 255, 255, 255],
        Protocol::Plain,
    );
    let Body::Text(lines) = image.frame(area(2, 1)).unwrap().body else {
        panic!()
    };
    assert_eq!(lines, [" @"]);
}

#[test]
fn fitting_handles_nonstandard_cells_extreme_aspect_ratios_and_tiny_windows() {
    let image = preview(10, 10, vec![255; 400], Protocol::Ansi);
    let frame = image
        .frame(Viewport {
            cell_height: 24,
            ..area(60, 10)
        })
        .unwrap();
    assert_eq!((frame.cols, frame.rows), (30, 10));
    let mut out = Vec::new();
    image.draw(&mut out, 0, 0, 10, 0).unwrap();
    assert!(out.is_empty());
    for (w, h, size) in [(1, 65536, (1, 24)), (65536, 1, (80, 1))] {
        let image = preview(w, h, vec![255; 65536 * 4], Protocol::Ansi);
        let frame = image.frame(area(80, 24)).unwrap();
        assert_eq!((frame.cols, frame.rows), size);
    }
    assert!(ImagePreview::new(0, 1, Vec::new()).is_err());
    assert!(ImagePreview::new(1, 1, vec![0; 3]).is_err());
    assert!(ImagePreview::new(u32::MAX, u32::MAX, Vec::new()).is_err());
}

#[test]
fn probes_win_over_environment_but_cannot_override_user_choices() {
    for (name, value) in [
        ("TERM", "dumb"),
        ("UCLIP_IMAGE_PROTOCOL", "ANSI"),
        ("UCLIP_IMAGE_PROTOCOL", "kitty"),
        ("UCLIP_IMAGE_PROTOCOL", "iterm2"),
        ("UCLIP_IMAGE_PROTOCOL", "sixel"),
        ("UCLIP_IMAGE_PROTOCOL", "plain"),
    ] {
        Graphics::detect(
            |k| {
                if k == name {
                    value.into()
                } else {
                    String::new()
                }
            },
            |_| panic!("unexpected probe"),
        );
    }
    let graphics = Graphics::detect(
        |k| {
            if k == "TERM_PROGRAM" {
                "vscode".into()
            } else {
                String::new()
            }
        },
        |mux| {
            assert!(!mux);
            probe::Replies {
                protocol: Some(Protocol::Sixel),
                cell: Some((10, 24)),
                colors: Some(16),
            }
        },
    );
    assert_eq!(graphics.protocol, Protocol::Sixel);
    assert_eq!(graphics.colors, 16);
    let area = Viewport::new(100, 10, graphics.cell);
    assert_eq!((area.cell_width, area.cell_height), (10, 24));
}
