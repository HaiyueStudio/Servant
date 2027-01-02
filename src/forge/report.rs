//! The host owns file handles. A guest receives three numbers, never paths,
//! image contents or user-supplied filenames.
use super::engine::{LABELS, Plugin, Row};
use crate::wardrobe::regular;
use anyhow::{Result, ensure};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Cursor, Read, Seek, SeekFrom, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf, Prefix},
};

fn date(s: &str) -> u32 {
    let bytes = s.as_bytes();
    for i in 0..bytes.len() {
        if i != 0 && bytes[i - 1].is_ascii_digit() {
            continue;
        }
        let x = &bytes[i..];
        let mut digits = [0u8; 8];
        let n = if x.len() >= 10 && matches!(x[4], b'-' | b'_' | b'.') && x[7] == x[4] {
            digits[..4].copy_from_slice(&x[..4]);
            digits[4..6].copy_from_slice(&x[5..7]);
            digits[6..].copy_from_slice(&x[8..10]);
            10
        } else if x.len() >= 8 {
            digits.copy_from_slice(&x[..8]);
            8
        } else {
            break;
        };
        if !digits.iter().all(u8::is_ascii_digit) || x.get(n).is_some_and(u8::is_ascii_digit) {
            continue;
        }
        let d = digits
            .into_iter()
            .fold(0u32, |a, b| a * 10 + (b - b'0') as u32);
        let y = d / 10000;
        let limit = match d / 100 % 100 {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if y.is_multiple_of(400) || (y.is_multiple_of(4) && !y.is_multiple_of(100)) => 29,
            2 => 28,
            _ => 0,
        };
        if y >= 1000 && (1..=limit).contains(&(d % 100)) {
            return d;
        }
    }
    0
}
fn be(n: &[u8]) -> u32 {
    u32::from_be_bytes(n.try_into().unwrap())
}
// Check structure, lengths and header integrity. Seek past pixel payloads.
fn metadata(mut file: impl Read + Seek, name: &str) -> Result<Row> {
    let size = file.seek(SeekFrom::End(0))?;
    ensure!((57..=128 << 20).contains(&size));
    file.rewind()?;
    let mut h = [0; 33];
    file.read_exact(&mut h)?;
    ensure!(
        &h[..16] == b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR" && crc32fast::hash(&h[12..29]) == be(&h[29..])
    );
    let (w, height) = (be(&h[16..20]), be(&h[20..24]));
    ensure!(
        (1..=16384).contains(&w)
            && (1..=16384).contains(&height)
            && h[26] == 0
            && h[27] == 0
            && h[28] <= 1
    );
    ensure!(matches!(
        (h[25], h[24]),
        (0, 1 | 2 | 4 | 8 | 16) | (3, 1 | 2 | 4 | 8) | (2 | 4 | 6, 8 | 16)
    ));
    let mut idat = false;
    let mut started = false;
    let mut ended = false;
    let mut palette = false;
    let mut pos = 33;
    for _ in 0..1024 {
        let mut chunk = [0; 8];
        file.read_exact(&mut chunk)?;
        let len = be(&chunk[..4]) as u64;
        pos += len + 12;
        ensure!(pos <= size);
        match &chunk[4..] {
            b"PLTE" => {
                ensure!(
                    !started
                        && !palette
                        && !matches!(h[25], 0 | 4)
                        && (3..=768).contains(&len)
                        && len.is_multiple_of(3)
                );
                ensure!(h[25] != 3 || len / 3 <= 1 << h[24]);
                palette = true;
            }
            b"IDAT" => {
                ensure!(!ended && (h[25] != 3 || palette));
                started = true;
                idat |= len > 0;
            }
            b"IEND" => {
                ensure!(len == 0 && idat && pos == size);
                let mut crc = [0; 4];
                file.read_exact(&mut crc)?;
                ensure!(be(&crc) == crc32fast::hash(b"IEND"));
                return Ok([date(name), w, height]);
            }
            b"IHDR" => anyhow::bail!("重复 PNG 头"),
            kind => {
                ensure!(
                    kind.iter().all(u8::is_ascii_alphabetic)
                        && kind[0].is_ascii_lowercase()
                        && kind[2].is_ascii_uppercase()
                );
                ended |= started;
            }
        }
        file.seek(SeekFrom::Start(pos))?;
    }
    anyhow::bail!("PNG 块过多")
}
fn checked_path(p: &Path) -> Result<()> {
    ensure!(
        p.is_absolute()
            && matches!(p.components().next(),Some(Component::Prefix(prefix)) if matches!(prefix.kind(),Prefix::Disk(_))),
        "只接受本机盘符路径"
    );
    use windows_sys::Win32::{
        Storage::FileSystem::GetDriveTypeW,
        System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE},
    };
    let drive = p.ancestors().last().unwrap().as_os_str().to_string_lossy();
    ensure!(
        matches!(
            unsafe { GetDriveTypeW(crate::panel::wide(&drive).as_ptr()) },
            DRIVE_FIXED | DRIVE_REMOVABLE
        ),
        "只支持本地磁盘"
    );
    for part in p.components().skip(1) {
        match part {
            Component::Normal(n) => ensure!(!n.to_string_lossy().contains(':'), "不接受数据流"),
            Component::RootDir => {}
            _ => anyhow::bail!("无效路径"),
        }
    }
    for dir in p.ancestors().skip(1) {
        regular(dir, true)?;
    }
    Ok(())
}
fn inspect(p: &Path, name: &str) -> Result<Row> {
    checked_path(p)?;
    ensure!(p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")));
    regular(p, false)?;
    let file = File::options()
        .read(true)
        .custom_flags(0x00200000)
        .open(p)?;
    ensure!(file.metadata()?.file_attributes() & 0x400 == 0);
    metadata(file, name)
}
fn group(key: u64, goal: u8) -> String {
    let (hi, lo) = ((key >> 32) as u32, key as u32);
    let (d, size) = if goal < 2 { (hi, lo) } else { (lo, hi) };
    let time = if d == i32::MAX as u32 {
        "日期未知".to_string()
    } else if goal % 2 == 1 {
        format!("{:04}-{:02}", d / 100, d % 100)
    } else {
        format!("{:04}-{:02}-{:02}", d / 10000, d / 100 % 100, d % 100)
    };
    let pixels = format!("{} × {}", size >> 16, size & 65535);
    if goal < 2 {
        format!("{time}   /   {pixels}")
    } else {
        format!("{pixels}   /   {time}")
    }
}
fn render(
    plugin: &mut Plugin,
    items: impl IntoIterator<Item = (String, Option<Row>)>,
) -> Result<String> {
    let mut groups = BTreeMap::<u64, Vec<String>>::new();
    let mut bad = Vec::new();
    let mut seen = 0;
    for (i, (name, row)) in items.into_iter().enumerate() {
        ensure!(i < 128, "每次最多 128 张");
        let safe = name.replace(
            |c: char| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'),
            "�",
        );
        let text = format!("  [{:03}]  {safe}", i + 1);
        if let Some(data) = row {
            groups.entry(plugin.key(data)?).or_default().push(text);
            seen += 1;
        } else {
            bad.push(text);
        }
    }
    let mut out = format!(
        "截图归档清单  ·  {}\r\n{} 张已识别  /  {} 组  /  {} 张未识别\r\n",
        LABELS[plugin.goal as usize],
        seen,
        groups.len(),
        bad.len()
    );
    for (key, files) in groups {
        out.push_str(&format!(
            "\r\n{}\r\n{}\r\n",
            group(key, plugin.goal),
            files.join("\r\n")
        ));
    }
    if !bad.is_empty() {
        out.push_str(&format!(
            "\r\n未识别 · 损坏、无法读取或超出范围\r\n{}\r\n",
            bad.join("\r\n")
        ))
    }
    Ok(out)
}
pub fn files(plugin: &mut Plugin, paths: &[PathBuf], approved: bool) -> Result<String> {
    ensure!(
        approved && (1..=128).contains(&paths.len()),
        "未授权或文件数超限"
    );
    render(
        plugin,
        paths.iter().map(|p| {
            let name = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let row = inspect(p, &name).ok();
            (name, row)
        }),
    )
}
pub fn export(path: &Path, text: &str) -> Result<()> {
    checked_path(path)?;
    ensure!(
        path.extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("txt")),
        "只允许新建 TXT 文件"
    );
    let mut file = File::options().create_new(true).write(true).open(path)?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

pub(super) fn synthetic(w: u32, h: u32) -> Result<Vec<u8>> {
    let mut image = Vec::new();
    let mut encoder = png::Encoder::new(&mut image, w, h);
    encoder.set_color(png::ColorType::Grayscale);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&vec![0; (w * h) as usize])?;
    writer.finish()?;
    Ok(image)
}
pub fn sample(plugin: &mut Plugin) -> Result<String> {
    let mut items = Vec::new();
    for (name, w, h) in [
        ("2026-12-26.png", 800, 600),
        ("2026-12-26.png", 1440, 900),
        ("2025_02_18.png", 800, 600),
        ("无日期.png", 800, 600),
    ] {
        let data = metadata(Cursor::new(synthetic(w, h)?), name)?;
        items.push((name.to_owned(), Some(data)));
    }
    items.push((
        "损坏.png".into(),
        metadata(Cursor::new(b"broken"), "损坏.png").ok(),
    ));
    let text = render(plugin, items)?;
    ensure!(
        text.contains("4 张已识别")
            && text.contains("日期未知")
            && text.contains("[005]  损坏.png")
            && text.matches("2026-12-26.png").count() == 2
    );
    Ok(text)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn date_and_structure() -> Result<()> {
        assert_eq!(date("截屏_2024-02-29 09.png"), 20240229);
        assert_eq!(date("a_20250229.png"), 0);
        assert_eq!(date("20241231.png"), 20241231);
        let mut png = synthetic(5, 8)?;
        assert_eq!(metadata(Cursor::new(&png), "none")?, [0, 5, 8]);
        let mut indexed = png.clone();
        indexed[25] = 3;
        let crc = crc32fast::hash(&indexed[12..29]).to_be_bytes();
        indexed[29..33].copy_from_slice(&crc);
        assert!(metadata(Cursor::new(&indexed), "none").is_err());
        for kind in [b"PLTE", b"ABCD"] {
            let mut invalid = png.clone();
            let mut new = vec![0, 0, 0, 3];
            new.extend_from_slice(kind);
            new.extend_from_slice(&[0, 0, 0]);
            new.extend_from_slice(&crc32fast::hash(&new[4..]).to_be_bytes());
            invalid.splice(33..33, new);
            assert!(metadata(Cursor::new(&invalid), "none").is_err());
        }
        png[18] ^= 1;
        assert!(metadata(Cursor::new(&png), "none").is_err());
        assert!(checked_path(Path::new(r"D:\x\..\a")).is_err());
        assert!(checked_path(Path::new(r"\\server\share\a")).is_err());
        Ok(())
    }
}
