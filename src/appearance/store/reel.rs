//! Read-only gallery. Keep the normal decoder and provider rules as the single
//! source of truth. The viewer receives one small atlas and timed HYA poses.
use super::*;
use crate::{daily::SEMANTICS, hya::Atlas};
use base64::{Engine, engine::general_purpose::STANDARD};

pub(super) fn source(dir: &Path, link: &Path, parent: &Path, key: &str) -> Result<Value> {
    let bundle = Bundle::read_at(dir)?;
    let binding: Binding = serde_json::from_slice(&read(link, 4096)?)?;
    let provider = Provider::parse(&read(parent, 8192)?)?;
    build(&bundle, binding, provider, key)
}
pub(super) fn installed(path: &Path, asset: &str, key: &str) -> Result<Value> {
    let mut db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = db.transaction()?;
    ensure!(enabled_asset(&tx, asset)?, "素材包已停用");
    let child = binding(&tx, asset, 0)?.context("没有可预览的依赖")?;
    ensure!(enabled(&tx, &child.provider)?, "形象插件已停用");
    let parent = provider(&tx, &child.provider, 0)?;
    let bundle = cast::get(&tx, asset, 0)?;
    tx.commit()?;
    build(&bundle, child, parent, key)
}

fn build(bundle: &Bundle, child: Binding, parent: Provider, key: &str) -> Result<Value> {
    let (pack, mut lib) = bundle.decode(roles::profile(
        "pet-00000000000000000000000000000000",
        "预览",
    )?)?;
    let provider = combined(parent, child, bundle, &mut lib)?;
    let (clip, atlas) = match key {
        "idle" => (&pack.idle, &pack.atlas),
        "wave" => (&pack.wave, &pack.atlas),
        _ => {
            let &(action, _) = SEMANTICS
                .iter()
                .find(|(_, name)| *name == key)
                .context("未知动作")?;
            (
                lib.clip(action),
                lib.sheets.get(lib.sheet(action)).unwrap_or(&pack.atlas),
            )
        }
    };
    let n = (clip.duration * 30.).ceil().clamp(2., 360.) as usize;
    let frames = (0..n)
        .map(|i| {
            let pose = clip.sample(clip.duration * i as f32 / n as f32);
            json!({"uv":pose.uv,"place":pose.placement})
        })
        .collect::<Vec<_>>();
    let fallback = SEMANTICS
        .iter()
        .filter_map(|(_, name)| (!lib.declared.contains(name)).then_some(*name))
        .collect::<Vec<_>>();
    Ok(
        json!({"v":1,"id":bundle.id,"version":bundle.version,"name":bundle.name,
        "provider":provider,"action":key,"fallback":fallback,
        "duration":clip.duration,"looping":clip.is_loop(),"frames":frames,"png":thumbnail(atlas)?}),
    )
}

// Box-filter in premultiplied space. Convert to straight alpha only after averaging.
fn thumbnail(atlas: &Atlas) -> Result<String> {
    ensure!((atlas.w, atlas.h) == (1536, 1024));
    let mut raw = Vec::with_capacity(768 * 512 * 4);
    let stride = atlas.w as usize * 4;
    for pair in atlas.rgba.chunks_exact(2 * stride) {
        for x in (0..stride).step_by(8) {
            let sum = |c: usize| {
                [x, x + 4, x + stride, x + stride + 4]
                    .iter()
                    .map(|&i| pair[i + c] as u32)
                    .sum::<u32>()
            };
            let alpha = sum(3);
            for c in 0..3 {
                raw.push(((sum(c) * 255 + alpha / 2) / alpha.max(1)) as u8);
            }
            raw.push(((alpha + 2) / 4) as u8);
        }
    }
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, 768, 512);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder.write_header()?.write_image_data(&raw)?;
    Ok(STANDARD.encode(png))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thumbnail_preserves_translucency_and_filters_in_premultiplied_space() -> Result<()> {
        let mut atlas = Atlas {
            w: 1536,
            h: 1024,
            rgba: vec![0; 1536 * 1024 * 4],
        };
        atlas.rgba[..8].copy_from_slice(&[40, 20, 10, 80, 80, 40, 20, 160]);
        let bytes = STANDARD.decode(thumbnail(&atlas)?)?;
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info()?;
        let mut out = vec![0; 768 * 512 * 4];
        reader.next_frame(&mut out)?;
        assert_eq!(out[..8], [128, 64, 32, 60, 0, 0, 0, 0]);
        Ok(())
    }
}
