use std::fmt::Write as _;
use std::path::{Path, PathBuf};

// 前端产物在编译时 gzip 压缩后嵌入，发布版体积少一半多。目录不存在时建一个空的，
// 这样不装 Node 也能编译后端；此时页面会提示先构建前端。
fn main() {
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/dist");
    if !dist.exists() {
        std::fs::create_dir_all(&dist).expect("无法创建 web/dist");
    }
    println!("cargo:rerun-if-changed={}", dist.display());

    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let gz_dir = out.join("web");
    let _ = std::fs::remove_dir_all(&gz_dir);
    std::fs::create_dir_all(&gz_dir).expect("无法创建压缩目录");

    let mut files = Vec::new();
    collect(&dist, &dist, &mut files);
    files.sort();

    let mut table = String::from("static FILES: &[(&str, &[u8])] = &[\n");
    for (index, (rel, path)) in files.iter().enumerate() {
        let data = std::fs::read(path).expect("无法读取前端产物");
        let gz_path = gz_dir.join(format!("{index}.gz"));
        std::fs::write(&gz_path, gzip(&data)).expect("无法写入压缩产物");
        writeln!(
            table,
            "    ({rel:?}, include_bytes!({:?})),",
            gz_path.display().to_string()
        )
        .unwrap();
    }
    table.push_str("];\n");
    std::fs::write(out.join("frontend.rs"), table).expect("无法写入前端清单");
}

fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(root, &path, files);
        } else if let Ok(rel) = path.strip_prefix(root) {
            let rel = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            files.push((rel, path));
        }
    }
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 2, 0xff];
    out.extend(miniz_oxide::deflate::compress_to_vec(data, 10));
    out.extend(crc32(data).to_le_bytes());
    out.extend((data.len() as u32).to_le_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}
