//! Offline side-by-side APNG sampled from the same clips and packed pages as the desktop.
use super::*;
use std::{fs, io::BufWriter};

#[test]
#[ignore = "writes evidence/motion/gestures.png"]
fn export_gestures() -> Result<()> {
    const N: usize = 176;
    const W: usize = 3 * N;
    const H: usize = 2 * N;
    fs::create_dir_all("evidence/motion")?;
    let file = fs::File::create("evidence/motion/gestures.png")?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), W as u32, H as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_animated(72, 0)?;
    encoder.set_frame_delay(1, 24)?;
    let mut writer = encoder.write_header()?;
    let mut roles = [("whale", Library::new()?), ("maple", Library::new()?)];
    let mut pixels = vec![0; W * H * 3];
    for frame in 0..72 {
        let t = frame as f32 / 24.;
        for (row, (role, lib)) in roles.iter_mut().enumerate() {
            for (col, (action, p)) in [
                lib.controller(t),
                (Action::Win, lib.duel_pose(Action::Win, t, 1.)),
                (Action::Praise, lib.duel_pose(Action::Praise, t, 1.)),
            ]
            .into_iter()
            .enumerate()
            {
                let a = lib.page(role, action.page())?;
                let [x0, y0, w, h] = p.placement;
                for y in 0..N {
                    for x in 0..N {
                        let dest = ((y + N * row) * W + x + N * col) * 3;
                        let mut sum = [0u32; 3];
                        for i in 0..3 {
                            for j in 0..3 {
                                let u = (((x * 3 + i) as f32 + 0.5) / (N * 3) as f32 - x0) / w;
                                let v = (((y * 3 + j) as f32 + 0.5) / (N * 3) as f32 - y0) / h;
                                let c = if (0.0..1.).contains(&u) && (0.0..1.).contains(&v) {
                                    let sx = ((p.uv[0] + u * p.uv[2]) * a.w as f32) as usize;
                                    let sy = ((p.uv[1] + v * p.uv[3]) * a.h as f32) as usize;
                                    let offset = (sy * a.w as usize + sx) * 4;
                                    &a.rgba[offset..offset + 4]
                                } else {
                                    &[0; 4]
                                };
                                for k in 0..3 {
                                    sum[k] += c[k] as u32
                                        + ((255 - c[3]) as u32 * [233, 243, 251][k] + 127) / 255;
                                }
                            }
                        }
                        for k in 0..3 {
                            pixels[dest + k] = ((sum[k] + 4) / 9) as u8;
                        }
                    }
                }
            }
        }
        writer.write_image_data(&pixels)?;
    }
    writer.finish()?;
    Ok(())
}

#[test]
#[ignore = "builds original avatar pages under avatars/"]
fn export_avatar_pages() -> Result<()> {
    let mut lib = Library::new()?;
    for role in ["whale", "maple"] {
        let dir = std::path::Path::new("avatars").join(format!("haiyue.{role}"));
        fs::create_dir_all(&dir)?;
        for i in 0..8 {
            let page = lib.page(role, i)?;
            let mut bytes = page.rgba.clone();
            // The two single-row reactions share one source sheet. The other
            // actor never belongs in an independently distributed package.
            if i >= 6 {
                bytes[1536 * 512 * 4..].fill(0);
            }
            for pixel in bytes.as_chunks_mut::<4>().0 {
                let a = pixel[3] as u32;
                if let Some(alpha) = std::num::NonZeroU32::new(a) {
                    for channel in &mut pixel[..3] {
                        *channel = ((*channel as u32 * 255 + a / 2) / alpha) as u8;
                    }
                }
            }
            let mut file = Vec::new();
            let mut enc = png::Encoder::new(&mut file, 1536, 1024);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header()?.write_image_data(&bytes)?;
            let check = Atlas::decode(&file)?;
            let end = if i >= 6 { 1536 * 512 * 4 } else { bytes.len() };
            assert!(check.rgba[..end] == page.rgba[..end]);
            fs::write(dir.join(format!("p{i}.png")), file)?;
        }
    }
    Ok(())
}
