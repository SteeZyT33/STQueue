use std::{env, fs, path::PathBuf, process::Command};

// A queued stack of three tracks running into a Q. Rasterize the same mark
// at each shell size instead of downscaling a large icon into a blurry tab.
fn pixel(x: f64, y: f64) -> [u8; 4] {
    let rx = (x - 32.).abs() - 18.;
    let ry = (y - 32.).abs() - 18.;
    let edge = rx.max(0.).hypot(ry.max(0.));
    if edge > 14. {
        return [0; 4];
    }
    let d = (x - 35.).hypot(y - 30.);
    let rails = [(12., 9.), (26., 5.), (40., 8.)]
        .iter()
        .any(|(top, start)| {
            y >= *top && y < top + 8. && x >= start + (top + 8. - y) * 0.4 && x < 33.
        });
    let q = (10.5..=19.).contains(&d) && (x >= 29. || rails);
    let tail = x + y >= 74. && x + y < 107. && (x - y - 5.).abs() < 5.8;
    if q || tail || (rails && x < 30. && d >= 10.5) {
        return [
            (191. - y * 1.2) as u8,
            (255. - y * 0.6) as u8,
            (115. - y * 1.35) as u8,
            255,
        ];
    }
    if rx.max(ry) > 13. || edge > 13. {
        return [47, 74, 52, 255];
    }
    [24, (36. - y * 0.26) as u8, 10, 255]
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
                let p = if a == 0 { [10, 26, 24] } else { [r, g, b] };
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
