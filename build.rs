use std::{env, fs, path::PathBuf, process::Command};

// Keep these coordinates in sync with assets/stqueue.svg. The two open
// rails and the inset cyan playhead stay distinct down to a 16 px tab.
// ICO DIB pixels are BGRA. The phone renderer converts them to RGB.
fn pixel(x: f64, y: f64) -> [u8; 4] {
    let dx = ((x - 32.).abs() - 18.).max(0.);
    let dy = ((y - 32.).abs() - 18.).max(0.);
    let edge = dx.hypot(dy);
    if edge > 14. {
        return [0; 4];
    }
    let radius = (x - 34.).hypot(y - 30.);
    let bowl = x >= 34. && (11.0..=20.0).contains(&radius);
    let rail = x < 34.
        && (((10.0..19.0).contains(&y) && x >= 12. + (19. - y) * 0.5)
            || ((41.0..50.0).contains(&y) && x >= 9. + (50. - y) * 0.5));
    let tail = (x - y - 3.).abs() <= 6.5 && x + y >= 74. && x <= 56. && y <= 53.;
    if bowl || rail || tail {
        return [
            (195. - y * 1.15) as u8,
            (255. - y * 0.51) as u8,
            (133. - y * 1.9) as u8,
            255,
        ];
    }
    if (25.5..34.5).contains(&y) && x >= 5. + (34.5 - y) * 0.5 && x <= 33. - (30. - y).abs() * 1.3 {
        return [255, 211, 79, 255];
    }
    if edge > 13. {
        return [61, 74, 26, 255];
    }
    [26, (33. - y * 0.18) as u8, 5, 255]
}
fn icon() -> Vec<u8> {
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 128, 256];
    let mut out = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut data = vec![];
    for size in sizes {
        let offset = (6 + sizes.len() * 16 + data.len()) as u32;
        let mask = size.div_ceil(32) * 4 * size;
        let bytes = 4 * size * size;
        out.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        out.extend((40 + bytes + mask).to_le_bytes());
        out.extend(offset.to_le_bytes());
        for word in [40, size, size * 2, 0x200001, 0, bytes, 0, 0, 0, 0] {
            data.extend(word.to_le_bytes())
        }
        let mut alpha = vec![0u8; mask as usize];
        for row in 0..size {
            for x in 0..size {
                let y = size - 1 - row;
                let mut sums = [0u32; 4];
                for i in 0..16 {
                    let coord =
                        |n: u32, s: u32| (n as f64 + (s as f64 + 0.5) / 4.) * 64. / size as f64;
                    let p = pixel(coord(x, i % 4), coord(y, i / 4));
                    for k in 0..4 {
                        sums[k] += p[k] as u32
                    }
                }
                let count = (sums[3] / 255).max(1);
                data.extend([
                    (sums[0] / count) as u8,
                    (sums[1] / count) as u8,
                    (sums[2] / count) as u8,
                    (sums[3] / 16) as u8,
                ]);
                if sums[3] == 0 {
                    alpha[(row * (mask / size) + x / 8) as usize] |= 128 >> (x % 8);
                }
            }
        }
        data.extend(alpha);
    }
    out.extend(data);
    out
}
fn touch_icon(dir: &std::path::Path, size: u32) {
    let mut rgb = Vec::with_capacity((size * size * 3) as usize);
    for y in 0..size {
        for x in 0..size {
            let mut sums = [0u32; 3];
            for i in 0..16 {
                let coord = |n: u32, s: u32| (n as f64 + (s as f64 + 0.5) / 4.) * 64. / size as f64;
                let [b, g, r, a] = pixel(coord(x, i % 4), coord(y, i / 4));
                let p = if a == 0 { [5, 25, 26] } else { [r, g, b] };
                for k in 0..3 {
                    sums[k] += u32::from(p[k])
                }
            }
            rgb.extend(sums.map(|s| (s / 16) as u8));
        }
    }
    let file = fs::File::create(dir.join(format!("stq-{size}.png"))).unwrap();
    let mut encoder = png::Encoder::new(file, size, size);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&rgb)
        .unwrap();
}
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=RC");
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(dir.join("stqueue.ico"), icon()).unwrap();
    for size in [180, 192, 512] {
        touch_icon(&dir, size);
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let sdk = PathBuf::from(
        env::var_os("ProgramFiles(x86)").unwrap_or_else(|| "C:/Program Files (x86)".into()),
    )
    .join("Windows Kits/10/bin");
    let rc = env::var_os("RC")
        .map(PathBuf::from)
        .or_else(|| {
            fs::read_dir(sdk)
                .ok()?
                .flatten()
                .map(|p| p.path().join("x64/rc.exe"))
                .filter(|p| p.is_file())
                .max()
        })
        .unwrap_or_else(|| "rc.exe".into());
    fs::write(dir.join("app.rc"), "101 ICON \"stqueue.ico\"\r\n").unwrap();
    let result = Command::new(rc)
        .current_dir(&dir)
        .args(["/nologo", "/foapp.res", "app.rc"])
        .status()
        .expect("Windows SDK resource compiler");
    assert!(result.success(), "Windows icon compilation failed");
    println!(
        "cargo:rustc-link-arg-bins={}",
        dir.join("app.res").display()
    );
}
