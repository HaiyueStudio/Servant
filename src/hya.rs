use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::io::Cursor;

pub const IDLE: &[u8] = include_bytes!("../assets/idle.hya");
pub const WAVE: &[u8] = include_bytes!("../assets/wave.hya");
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Zeroable, bytemuck::Pod, PartialEq)]
pub struct Pose {
    pub uv: [f32; 4],
    pub placement: [f32; 4],
}

#[derive(Clone)]
struct Track<const N: usize> {
    times: Vec<f32>,
    values: Vec<[f32; N]>,
}
impl<const N: usize> Track<N> {
    fn decode(pool: &[u8], t: &Value, v: &Value, duration: f32) -> Result<Self> {
        let read = |range: &Value| -> Result<Vec<f32>> {
            let [start, count]: [u32; 2] = serde_json::from_value(range.clone())?;
            ensure!(count > 0 && count <= 16384, "bad track length");
            let start = start as usize * 4;
            let b = pool
                .get(start..start + count as usize * 4)
                .context("invalid track bounds")?;
            Ok(b.as_chunks::<4>()
                .0
                .iter()
                .map(|x| f32::from_le_bytes(*x))
                .collect())
        };
        let times = read(t)?;
        let data = read(v)?;
        ensure!(
            times[0] == 0.
                && times.windows(2).all(|p| p[0] < p[1])
                && times.last().unwrap() <= &duration
                && times.len() * N == data.len()
                && data.iter().all(|x| x.is_finite()),
            "invalid keyframes"
        );
        Ok(Self {
            times,
            values: data.as_chunks::<N>().0.to_vec(),
        })
    }
    fn index(&self, t: f32) -> usize {
        self.times
            .partition_point(|key| *key <= t)
            .saturating_sub(1)
    }
}

#[derive(Clone)]
pub struct Clip {
    pub duration: f32,
    looping: bool,
    uv: Track<4>,
    pos: Track<2>,
}
impl Clip {
    pub(crate) fn set_rate(&mut self, rate: f32) {
        debug_assert!((0.6..=1.5).contains(&rate));
        self.duration /= rate;
        for t in self.uv.times.iter_mut().chain(&mut self.pos.times) {
            *t /= rate
        }
    }
    pub fn is_loop(&self) -> bool {
        self.looping
    }
    // HYA1 v3, deliberately restricted to the binary layout emitted by tools/author.mjs.
    pub fn parse(b: &[u8]) -> Result<Self> {
        Self::bound(b, "whale", "atlas.png")
    }
    pub fn bound(b: &[u8], role: &str, atlas: &str) -> Result<Self> {
        ensure!((48..=1024 * 1024).contains(&b.len()), "HYA size");
        let h: [usize; 12] = std::array::from_fn(|i| {
            u32::from_le_bytes(b[4 * i..4 * i + 4].try_into().unwrap()) as usize
        });
        ensure!(
            h[0] == 0x31415948
                && h[1] == 3
                && h[2] == 48
                && h[4] == (48 + h[3]).next_multiple_of(4)
                && h[4] + h[5] * 4 == b.len()
                && h[6..] == [b.len(), 0, b.len(), 0, 0, 0]
                && b[48 + h[3]..h[4]].iter().all(|x| *x == 0),
            "invalid HYA1 v3 envelope"
        );
        let root: Value = serde_json::from_slice(&b[48..48 + h[3]])?;
        let m = &root[0];
        let uv = &m[8][0][7][0][6];
        let p = &m[9][0];
        let duration = m[3].as_f64().context("duration")? as f32;
        let looping = m[5] == 0;
        ensure!(
            duration > 0. && duration <= 60. && (looping || m[5] == 1) && m[6][4].is_string(),
            "unsupported playback"
        );
        // Check all non-animated fields. Unknown features must never render as a different clip.
        let expected = json!([
            [
                4,
                512,
                512,
                m[3],
                24,
                m[5],
                [role, atlas, "image/png", "body", m[6][4]],
                [[0, 0, 1, 1536, 1024, 2, -1, 0]],
                [[
                    3,
                    -1,
                    -1,
                    -1,
                    -1,
                    [[256, 256], null, 0, 0, -1],
                    0,
                    [[7, 0, [512, 512], 0, 0, 0, [uv[0], uv[1], 4, 0, 0]]],
                    0,
                    0
                ]],
                [[0, 0, 1, p[3], p[4], 0, 0]],
                [],
                [],
                0
            ],
            []
        ]);
        ensure!(root == expected, "unsupported sprite profile");
        let pool = &b[h[4]..];
        let uv = Track::<4>::decode(pool, &uv[0], &uv[1], duration)?;
        let pos = Track::<2>::decode(pool, &p[3], &p[4], duration)?;
        ensure!(
            uv.values.iter().all(|&[x, y, w, h]| x >= 0.
                && y >= 0.
                && w > 0.
                && h > 0.
                && x + w <= 1.
                && y + h <= 1.),
            "invalid atlas region"
        );
        ensure!(
            pos.values
                .iter()
                .flatten()
                .all(|v| (0.0..=512.).contains(v)),
            "position outside canvas"
        );
        Ok(Self {
            duration,
            looping,
            uv,
            pos,
        })
    }
    pub fn check_seam(&self, idle: &Self) -> Result<()> {
        let rest = idle.sample(0.);
        ensure!(
            self.sample(0.) == rest
                && self.sample(self.duration - 0.00001).uv == rest.uv
                && self.pos.values.last() == idle.pos.values.first(),
            "动作须从待机姿态起止"
        );
        ensure!(
            self.uv.values.iter().all(|uv| {
                let u = uv[0] * 3.;
                let v = uv[1] * 2.;
                (u - u.round()).abs() < 0.0001 && (v - v.round()).abs() < 0.0001
            }),
            "分帧偏离网格"
        );
        Ok(())
    }
    pub fn validate_avatar(&self) -> Result<()> {
        ensure!(
            self.duration >= 0.1
                && self
                    .pos
                    .values
                    .iter()
                    .all(|p| p[0] == 256. && (192.0..=320.0).contains(&p[1]))
        );
        ensure!(self.uv.values.iter().all(|&[x, y, w, h]| {
            (w - 1. / 3.).abs() < 0.001
                && (h - 0.5).abs() < 0.001
                && [500., 512.]
                    .iter()
                    .any(|stride| (x * 1536. - (x * 3.).round() * stride).abs() < 0.01)
                && (y * 2. - (y * 2.).round()).abs() < 0.001
        }));
        Ok(())
    }
    pub fn validate_visible(&self, atlas: &Atlas) -> Result<()> {
        let mut seen = [false; 6];
        for &uv in &self.uv.values {
            let cell = (uv[0] * 3.).round() as usize + 3 * (uv[1] * 2.).round() as usize;
            if !seen[cell] {
                let pose = Pose {
                    uv,
                    placement: [0., 0., 1., 1.],
                };
                ensure!(
                    (4..28).any(|x| (4..28).any(|y| atlas.hit(
                        pose,
                        x as f32 / 32.,
                        y as f32 / 32.
                    ))),
                    "空白动作"
                );
                seen[cell] = true;
            }
        }
        Ok(())
    }
    pub fn validate_external(&self, atlas: &Atlas) -> Result<()> {
        ensure!(
            self.duration >= 0.1
                && self
                    .pos
                    .values
                    .iter()
                    .all(|p| p[0] == 256. && (208.0..=304.).contains(&p[1])),
            "动作位移过大"
        );
        // Check every discrete frame across the full vertical range of this profile.
        for &uv in &self.uv.values {
            ensure!(
                (uv[2] - 1. / 3.).abs() < 0.001 && (uv[3] - 0.5).abs() < 0.001,
                "图集帧无效"
            );
            for dy in -48..=48 {
                let pose = Pose {
                    uv,
                    placement: [0., dy as f32 / 512., 1., 1.],
                };
                ensure!(
                    atlas.hit(pose, 0.5, 0.5) && !atlas.hit(pose, 0.01, 0.01),
                    "图集命中测试失败"
                );
            }
        }
        Ok(())
    }
    pub fn sample(&self, t: f32) -> Pose {
        let t = if self.looping {
            t.rem_euclid(self.duration)
        } else {
            t.clamp(0., self.duration)
        };
        let i = self.pos.index(t);
        let mut xy = self.pos.values[i];
        if let Some(next) = self.pos.values.get(i + 1) {
            let k = (t - self.pos.times[i]) / (self.pos.times[i + 1] - self.pos.times[i]);
            for j in 0..2 {
                xy[j] += (next[j] - xy[j]) * k;
            }
        }
        Pose {
            uv: self.uv.values[self.uv.index(t)],
            placement: [xy[0] / 512. - 0.5, xy[1] / 512. - 0.5, 1., 1.],
        }
    }
}

pub struct Atlas {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}
impl Atlas {
    #[cfg(test)]
    pub fn load() -> Result<Self> {
        Self::decode(include_bytes!("../assets/atlas.png"))
    }
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        Self::sized(bytes, 1536, 1024)
    }
    pub(crate) fn sized(bytes: &[u8], w: u32, h: u32) -> Result<Self> {
        let mut reader = png::Decoder::new(Cursor::new(bytes)).read_info()?;
        ensure!(
            (reader.info().width, reader.info().height) == (w, h),
            "bad atlas size"
        );
        let mut rgba = vec![0; (w * h * 4) as usize];
        let info = reader.next_frame(&mut rgba)?;
        ensure!(
            info.color_type == png::ColorType::Rgba && info.bit_depth == png::BitDepth::Eight,
            "expected RGBA8"
        );
        for p in rgba.as_chunks_mut::<4>().0 {
            let a = p[3] as u16;
            for c in &mut p[..3] {
                *c = ((*c as u16 * a + 127) / 255) as u8;
            }
        }
        Ok(Self {
            w: info.width,
            h: info.height,
            rgba,
        })
    }
    pub fn hit(&self, pose: Pose, x: f32, y: f32) -> bool {
        let [ox, oy, sx, sy] = pose.placement;
        let (u, v) = ((x - ox) / sx, (y - oy) / sy);
        if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
            return false;
        }
        let [a, b, w, h] = pose.uv;
        let ix = ((a + u * w) * self.w as f32) as usize;
        let iy = ((b + v * h) * self.h as f32) as usize;
        ix < self.w as usize
            && iy < self.h as usize
            && self.rgba[(iy * self.w as usize + ix) * 4 + 3] > 20
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timing() -> Result<()> {
        let idle = Clip::parse(IDLE)?;
        let wave = Clip::parse(WAVE)?;
        assert_eq!(idle.sample(0.), idle.sample(4.8));
        assert_eq!(idle.sample(1.58).uv[0], 2. / 3.);
        assert_eq!(wave.sample(0.32).uv[1], 0.5);
        assert_eq!(wave.sample(2.), wave.sample(1.2));
        assert!((idle.sample(0.3).placement[1] * 512. - 5.).abs() < 0.001);
        Ok(())
    }
    #[test]
    fn rejects_invalid() {
        for n in 0..IDLE.len() {
            assert!(Clip::parse(&IDLE[..n]).is_err());
        }
        let mut b = IDLE.to_vec();
        b[4] = 2;
        assert!(Clip::parse(&b).is_err());
        let mut b = IDLE.to_vec();
        b[12..16].fill(255);
        assert!(Clip::parse(&b).is_err());
        let mut b = IDLE.to_vec();
        b[IDLE.len() - 4..].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(Clip::parse(&b).is_err());
        let mut b = IDLE.to_vec();
        let start = u32::from_le_bytes(b[16..20].try_into().unwrap()) as usize;
        // First frame x + width would exceed 1.
        b[start + 9 * 4..start + 10 * 4].copy_from_slice(&0.9f32.to_le_bytes());
        assert!(Clip::parse(&b).is_err());
        assert!(
            Track::<4>::decode(&[0; 4], &json!([0, 1]), &json!([4294967295u32, 4]), 1.).is_err()
        );
    }
    #[test]
    fn hit_mask() -> Result<()> {
        let a = Atlas::load()?;
        for t in [0., 1.53, 1.6] {
            let p = Clip::parse(IDLE)?.sample(t);
            assert!(a.hit(p, 0.5, 0.5));
            assert!(!a.hit(p, 0.04, 0.04));
        }
        Ok(())
    }
}
