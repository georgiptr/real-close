use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let ico_path = out_dir.join("real-close.ico");
    let manifest_path = out_dir.join("real-close.manifest");
    let rc_path = out_dir.join("real-close.rc");
    let res_path = out_dir.join("real-close.res");

    // Cargo.toml is the single source of the version; the Windows resources
    // and manifest use its numeric four-part form MAJOR.MINOR.PATCH.0.
    let semver = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION not set");
    let numeric: Vec<u16> = semver
        .split(['.', '-', '+'])
        .take(3)
        .map(|p| p.parse().expect("numeric MAJOR.MINOR.PATCH version"))
        .collect();
    let (major, minor, patch) = (numeric[0], numeric[1], numeric[2]);

    let ico_bytes = build_app_icon();
    fs::write(&ico_path, ico_bytes).expect("failed to write icon");

    let manifest = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="{major}.{minor}.{patch}.0" processorArchitecture="*" name="RealClose" type="win32"/>
  <description>RealClose</description>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/PM</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"#
    );
    fs::write(&manifest_path, manifest).expect("failed to write manifest");

    let rc_content = format!(
        r#"#pragma code_page(65001)

1 ICON "{ico}"
1 24 "{manifest}"

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "CompanyName", "Georgi Petrov\0"
            VALUE "FileDescription", "RealClose\0"
            VALUE "FileVersion", "{semver}\0"
            VALUE "InternalName", "real-close\0"
            VALUE "LegalCopyright", "Copyright (c) 2026 Georgi Petrov\0"
            VALUE "OriginalFilename", "real-close.exe\0"
            VALUE "ProductName", "RealClose\0"
            VALUE "ProductVersion", "{semver}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#,
        ico = escape_rc_path(&ico_path),
        manifest = escape_rc_path(&manifest_path),
    );
    fs::write(&rc_path, rc_content).expect("failed to write rc file");

    if let Some(rc_exe) = find_rc_exe() {
        let status = Command::new(&rc_exe)
            .arg("/nologo")
            .arg("/fo")
            .arg(&res_path)
            .arg(&rc_path)
            .status()
            .expect("failed to execute rc.exe");
        assert!(status.success(), "rc.exe failed with status {status}");
        println!("cargo:rustc-link-arg-bin=real-close={}", res_path.display());
    } else {
        println!("cargo:warning=Windows SDK rc.exe not found; skipping native resource embedding");
    }
}

fn escape_rc_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "\\\\")
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(path) = env::var("RC_EXE") {
        let candidate = PathBuf::from(path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = fs::read_dir(kits_bin) {
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        versions.reverse();
        for dir in versions {
            let candidate = dir.join("x64").join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

/// Builds a compact multi-frame ICO: 16, 32, 48px BMP/DIB frames + 256px PNG frame.
fn build_app_icon() -> Vec<u8> {
    let small_sizes = [16u32, 32u32, 48u32];
    let mut frames: Vec<(u32, Vec<u8>)> = Vec::new();
    for size in small_sizes {
        let rgba = render_icon_rgba(size);
        frames.push((size, encode_ico_dib(size, &rgba)));
    }
    let rgba_256 = render_icon_rgba(256);
    frames.push((256, encode_png_rgba(256, 256, &rgba_256)));

    let count = frames.len() as u16;
    let mut ico = Vec::new();
    // ICONDIR
    ico.extend_from_slice(&0u16.to_le_bytes()); // reserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // type = ICO
    ico.extend_from_slice(&count.to_le_bytes());

    let mut offset = 6u32 + 16u32 * (frames.len() as u32);
    for (size, data) in &frames {
        let dim = if *size >= 256 { 0u8 } else { *size as u8 };
        ico.push(dim); // width
        ico.push(dim); // height
        ico.push(0); // color count
        ico.push(0); // reserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // planes
        ico.extend_from_slice(&32u16.to_le_bytes()); // bpp
        ico.extend_from_slice(&(data.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in frames {
        ico.extend_from_slice(&data);
    }
    ico
}

/// Renders a crisp rounded-square crimson badge with a bold white "X".
fn render_icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let pad = s * 0.08;
    let radius = s * 0.22;
    let stroke = (s * 0.11).max(1.4);
    let x_margin = s * 0.28;
    let mut buf = vec![0u8; (size * size * 4) as usize];

    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;

            let in_badge = point_in_rounded_rect(fx, fy, pad, pad, s - pad, s - pad, radius);
            if !in_badge {
                continue;
            }

            let d1 = dist_to_segment(fx, fy, x_margin, x_margin, s - x_margin, s - x_margin);
            let d2 = dist_to_segment(fx, fy, s - x_margin, x_margin, x_margin, s - x_margin);
            let is_x = d1 <= stroke * 0.5 || d2 <= stroke * 0.5;

            let idx = ((y * size + x) * 4) as usize;
            if is_x {
                buf[idx] = 255;
                buf[idx + 1] = 255;
                buf[idx + 2] = 255;
                buf[idx + 3] = 255;
            } else {
                // Deep crimson background
                buf[idx] = 198;
                buf[idx + 1] = 40;
                buf[idx + 2] = 40;
                buf[idx + 3] = 255;
            }
        }
    }
    buf
}

fn point_in_rounded_rect(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> bool {
    if x < x0 || x > x1 || y < y0 || y > y1 {
        return false;
    }
    let cx = x.clamp(x0 + r, x1 - r);
    let cy = y.clamp(y0 + r, y1 - r);
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy <= r * r
}

fn dist_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let vx = bx - ax;
    let vy = by - ay;
    let wx = px - ax;
    let wy = py - ay;
    let len_sq = vx * vx + vy * vy;
    let t = if len_sq > 0.0 {
        ((wx * vx + wy * vy) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = px - (ax + t * vx);
    let dy = py - (ay + t * vy);
    (dx * dx + dy * dy).sqrt()
}

fn encode_ico_dib(size: u32, rgba: &[u8]) -> Vec<u8> {
    let mask_row_bytes = size.div_ceil(32) * 4;
    let mut dib = Vec::new();
    // BITMAPINFOHEADER (40 bytes)
    dib.extend_from_slice(&40u32.to_le_bytes());
    dib.extend_from_slice(&(size as i32).to_le_bytes());
    dib.extend_from_slice(&((size * 2) as i32).to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes()); // planes
    dib.extend_from_slice(&32u16.to_le_bytes()); // bpp
    dib.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    dib.extend_from_slice(&0u32.to_le_bytes()); // image size
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());

    // Bottom-up BGRA pixels
    for y in (0..size).rev() {
        for x in 0..size {
            let idx = ((y * size + x) * 4) as usize;
            dib.push(rgba[idx + 2]);
            dib.push(rgba[idx + 1]);
            dib.push(rgba[idx]);
            dib.push(rgba[idx + 3]);
        }
    }
    // 1bpp AND mask (bottom-up)
    for y in (0..size).rev() {
        let mut row = vec![0u8; mask_row_bytes as usize];
        for x in 0..size {
            let alpha = rgba[((y * size + x) * 4 + 3) as usize];
            if alpha == 0 {
                row[(x / 8) as usize] |= 1u8 << (7 - (x % 8));
            }
        }
        dib.extend_from_slice(&row);
    }
    dib
}

/// Minimal PNG encoder using fixed-Huffman deflate with RLE-like LZ77 matching for flat artwork.
fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity((height * (1 + width * 4)) as usize);
    for y in 0..height {
        raw.push(0); // filter type None
        let start = (y * width * 4) as usize;
        let end = start + (width * 4) as usize;
        raw.extend_from_slice(&rgba[start..end]);
    }

    let compressed = zlib_deflate_fixed(&raw);
    let mut png = Vec::new();
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // RGBA
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &compressed);
    write_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(chunk_type);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if (crc & 1) != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

struct BitWriter {
    bytes: Vec<u8>,
    cur: u8,
    bits: u8,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            cur: 0,
            bits: 0,
        }
    }

    fn write_bits_lsb(&mut self, value: u32, count: u8) {
        for i in 0..count {
            if ((value >> i) & 1) != 0 {
                self.cur |= 1 << self.bits;
            }
            self.bits += 1;
            if self.bits == 8 {
                self.bytes.push(self.cur);
                self.cur = 0;
                self.bits = 0;
            }
        }
    }

    fn write_bits_msb(&mut self, value: u32, count: u8) {
        for i in (0..count).rev() {
            if ((value >> i) & 1) != 0 {
                self.cur |= 1 << self.bits;
            }
            self.bits += 1;
            if self.bits == 8 {
                self.bytes.push(self.cur);
                self.cur = 0;
                self.bits = 0;
            }
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            self.bytes.push(self.cur);
        }
        self.bytes
    }
}

fn write_fixed_litlen(bw: &mut BitWriter, sym: u16) {
    match sym {
        0..=143 => bw.write_bits_msb(0b0011_0000 + sym as u32, 8),
        144..=255 => bw.write_bits_msb(0b1_1001_0000 + (sym - 144) as u32, 9),
        256..=279 => bw.write_bits_msb((sym - 256) as u32, 7),
        280..=287 => bw.write_bits_msb(0b1100_0000 + (sym - 280) as u32, 8),
        _ => unreachable!(),
    }
}

fn encode_length(len: usize) -> (u16, u8, u32) {
    const TABLE: &[(usize, u16, u8)] = &[
        (3, 257, 0),
        (4, 258, 0),
        (5, 259, 0),
        (6, 260, 0),
        (7, 261, 0),
        (8, 262, 0),
        (9, 263, 0),
        (10, 264, 0),
        (11, 265, 1),
        (13, 266, 1),
        (15, 267, 1),
        (17, 268, 1),
        (19, 269, 2),
        (23, 270, 2),
        (27, 271, 2),
        (31, 272, 2),
        (35, 273, 3),
        (43, 274, 3),
        (51, 275, 3),
        (59, 276, 3),
        (67, 277, 4),
        (83, 278, 4),
        (99, 279, 4),
        (115, 280, 4),
        (131, 281, 5),
        (163, 282, 5),
        (195, 283, 5),
        (227, 284, 5),
        (258, 285, 0),
    ];
    for i in (0..TABLE.len()).rev() {
        let (base, sym, extra) = TABLE[i];
        if len >= base {
            return (sym, extra, (len - base) as u32);
        }
    }
    unreachable!()
}

fn encode_distance(dist: usize) -> (u16, u8, u32) {
    const TABLE: &[(usize, u16, u8)] = &[
        (1, 0, 0),
        (2, 1, 0),
        (3, 2, 0),
        (4, 3, 0),
        (5, 4, 1),
        (7, 5, 1),
        (9, 6, 2),
        (13, 7, 2),
        (17, 8, 3),
        (25, 9, 3),
        (33, 10, 4),
        (49, 11, 4),
        (65, 12, 5),
        (97, 13, 5),
        (129, 14, 6),
        (193, 15, 6),
        (257, 16, 7),
        (385, 17, 7),
        (513, 18, 8),
        (769, 19, 8),
        (1025, 20, 9),
        (1537, 21, 9),
        (2049, 22, 10),
        (3073, 23, 10),
    ];
    for i in (0..TABLE.len()).rev() {
        let (base, sym, extra) = TABLE[i];
        if dist >= base {
            return (sym, extra, (dist - base) as u32);
        }
    }
    unreachable!()
}

fn zlib_deflate_fixed(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    // Zlib header: CMF=0x78 (deflate, 32K), FLG=0x01
    out.push(0x78);
    out.push(0x01);

    let mut bw = BitWriter::new();
    // BFINAL=1, BTYPE=01 (fixed Huffman)
    bw.write_bits_lsb(1, 1);
    bw.write_bits_lsb(1, 2);

    // Distance candidates: 4 bytes (same pixel repeated) or 1025 bytes (previous scanline for 256px RGBA)
    let candidates = [4usize, 1025usize];
    let mut i = 0;
    while i < data.len() {
        let mut best_len = 0usize;
        let mut best_dist = 0usize;
        for &dist in &candidates {
            if i >= dist {
                let max_len = (data.len() - i).min(258);
                let mut len = 0;
                while len < max_len && data[i - dist + len] == data[i + len] {
                    len += 1;
                }
                if len >= 3 && len > best_len {
                    best_len = len;
                    best_dist = dist;
                }
            }
        }
        if best_len >= 3 {
            let (lsym, lextra, lval) = encode_length(best_len);
            write_fixed_litlen(&mut bw, lsym);
            if lextra > 0 {
                bw.write_bits_lsb(lval, lextra);
            }
            let (dsym, dextra, dval) = encode_distance(best_dist);
            bw.write_bits_msb(dsym as u32, 5);
            if dextra > 0 {
                bw.write_bits_lsb(dval, dextra);
            }
            i += best_len;
        } else {
            write_fixed_litlen(&mut bw, data[i] as u16);
            i += 1;
        }
    }
    write_fixed_litlen(&mut bw, 256); // end of block
    out.extend_from_slice(&bw.finish());
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}
