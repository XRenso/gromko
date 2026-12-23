//! Draws the `gromko.exe` icon and puts it into the program.

#[path = "src/icon.rs"]
mod icon;

const SIZES: [u32; 7] = [16, 20, 24, 32, 48, 64, 256];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let path = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("gromko.ico");
    std::fs::write(&path, ico()).unwrap();
    winresource::WindowsResource::new()
        .set_icon(path.to_str().unwrap())
        .set("ProductName", "Gromko")
        .set("FileDescription", "Gromko")
        .compile()
        .unwrap();
}

/// An .ico file with uncompressed images.
fn ico() -> Vec<u8> {
    let images = SIZES.map(|size| (size, bitmap(size)));
    let mut file = vec![0, 0, 1, 0, images.len() as u8, 0];
    let mut offset = 6 + 16 * images.len();
    for (size, data) in &images {
        // 256 is written as zero.
        file.extend([*size as u8, *size as u8, 0, 0, 1, 0, 32, 0]);
        file.extend((data.len() as u32).to_le_bytes());
        file.extend((offset as u32).to_le_bytes());
        offset += data.len();
    }
    images.into_iter().for_each(|(_, data)| file.extend(data));
    file
}

fn bitmap(size: u32) -> Vec<u8> {
    let mut data = vec![];
    // The format wants double height: the second half is for the mask.
    for v in [40, size, size * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
        data.extend(v.to_le_bytes());
    }
    let rgba = icon::draw(size, true);
    for row in rgba.chunks_exact(size as usize * 4).rev() {
        for p in row.as_chunks::<4>().0 {
            data.extend([p[2], p[1], p[0], p[3]]);
        }
    }
    // No mask needed, the image already has transparency.
    data.resize(data.len() + (size.div_ceil(32) * 4 * size) as usize, 0);
    data
}
