use crate::hya::{Atlas, Clip, IDLE, WAVE};
use anyhow::{Result, ensure};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Character {
    pub id: String,
    pub display_name: String,
    pub tone: String,
    #[cfg_attr(not(test), allow(dead_code))]
    atlas: String,
    #[cfg_attr(not(test), allow(dead_code))]
    actions: [String; 2],
    pub personality: Personality,
}
#[derive(Deserialize)]
pub struct Personality {
    #[serde(default)]
    pub result_gesture: ResultGesture,
    pub motion: f32,
    pub proactive_seconds: u64,
    pub greet_on_launch: bool,
    pub repeat_wave_for_frequent_taps: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResultGesture {
    Bright,
    #[default]
    Calm,
}

pub struct Pack {
    pub character: Character,
    pub atlas: Atlas,
    pub idle: Clip,
    pub wave: Clip,
    pub extra: Option<(String, Clip)>,
}
pub fn valid_profile(id: &str) -> bool {
    matches!(id, "whale" | "maple")
        || id
            .strip_prefix("pet-")
            .is_some_and(|v| v.len() == 32 && v.bytes().all(|x| x.is_ascii_hexdigit()))
}
pub fn profile(id: &str, name: &str) -> Result<Character> {
    ensure!(valid_profile(id));
    if matches!(id, "whale" | "maple") {
        return Pack::character(id);
    }
    Ok(Character {
        id: id.to_owned(),
        display_name: name.to_owned(),
        tone: "沉着可靠，简明温暖，重视协作。".into(),
        atlas: String::new(),
        actions: Default::default(),
        personality: Personality {
            result_gesture: Default::default(),
            motion: 0.85,
            proactive_seconds: 1200,
            greet_on_launch: true,
            repeat_wave_for_frequent_taps: false,
        },
    })
}
impl Pack {
    pub fn reserve(character: Character) -> Result<Self> {
        Ok(Self {
            character,
            atlas: Atlas::decode(include_bytes!("../assets/reserve.png"))?,
            idle: Clip::parse(IDLE)?,
            wave: Clip::parse(WAVE)?,
            extra: None,
        })
    }
    pub fn character(id: &str) -> Result<Character> {
        let data = match id {
            "whale" => include_str!("../assets/pet.json"),
            "maple" => include_str!("../assets/maple.json"),
            _ => anyhow::bail!("未知角色"),
        };
        let character: Character = serde_json::from_str(data)?;
        ensure!(character.id == id);
        Ok(character)
    }
    #[cfg(not(test))]
    pub fn load(id: &str) -> Result<Self> {
        Self::reserve(Self::character(id)?)
    }
    #[cfg(test)]
    pub fn load(id: &str) -> Result<Self> {
        let character = Self::character(id)?;
        let (atlas, idle, wave) = match id {
            "whale" => {
                ensure!(
                    character.atlas == "atlas.png" && character.actions == ["idle.hya", "wave.hya"]
                );
                (Atlas::load()?, Clip::parse(IDLE)?, Clip::parse(WAVE)?)
            }

            "maple" => {
                ensure!(
                    character.atlas == "maple.png"
                        && character.actions == ["maple-idle.hya", "maple-wave.hya"]
                );
                (
                    Atlas::decode(include_bytes!("../assets/maple.png"))?,
                    Clip::bound(
                        include_bytes!("../assets/maple-idle.hya"),
                        id,
                        &character.atlas,
                    )?,
                    Clip::bound(
                        include_bytes!("../assets/maple-wave.hya"),
                        id,
                        &character.atlas,
                    )?,
                )
            }
            _ => unreachable!(),
        };
        ensure!(idle.is_loop() && !wave.is_loop(), "动作缺失或类型错误");
        for clip in [&idle, &wave] {
            for frame in 0..=60 {
                let pose = clip.sample(clip.duration * frame as f32 / 60.);
                ensure!(
                    atlas.hit(pose, 0.5, 0.5) && !atlas.hit(pose, 0.01, 0.01),
                    "图集命中验证失败"
                );
            }
        }
        Ok(Self {
            character,
            atlas,
            idle,
            wave,
            extra: None,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_cast_and_bound_actions() -> Result<()> {
        let a = Pack::load("whale")?;
        let b = Pack::load("maple")?;
        assert_ne!(
            a.character.personality.greet_on_launch,
            b.character.personality.greet_on_launch
        );
        assert_ne!(
            a.character.personality.repeat_wave_for_frequent_taps,
            b.character.personality.repeat_wave_for_frequent_taps
        );
        assert_ne!(a.character.tone, b.character.tone);
        assert!(Pack::load("other").is_err());
        assert!(Clip::bound(IDLE, "maple", "maple.png").is_err());
        assert!(Clip::bound(&[], "maple", "maple.png").is_err());
        Ok(())
    }
}
