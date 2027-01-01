//! Data-only appearance providers. Neither a provider nor a child can redirect the memory scope.
pub mod store;
use crate::{
    daily::{Library, SEMANTICS},
    wardrobe::{read, regular},
};
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Provider {
    id: String,
    version: String,
    api: u16,
    profile: String,
    rates: BTreeMap<String, f32>,
    #[serde(default)]
    required: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    asset: String,
    version: String,
    provider: String,
    api: u16,
    rates: BTreeMap<String, f32>,
    #[serde(default)]
    digest: Option<String>,
    #[serde(default)]
    provider_major: Option<u16>,
}
fn id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}
fn valid_rates(v: &BTreeMap<String, f32>) -> bool {
    v.iter()
        .all(|(key, value)| SEMANTICS.iter().any(|(_, k)| k == key) && (0.6..=1.5).contains(value))
}
fn version(value: &str) -> Result<[u16; 3]> {
    let parts = value
        .split('.')
        .map(|part| -> Result<u16> {
            let n = part.parse::<u16>()?;
            ensure!(n.to_string() == part, "形象版本无效");
            Ok(n)
        })
        .collect::<Result<Vec<_>>>()?;
    ensure!(parts.len() == 3, "形象版本无效");
    Ok([parts[0], parts[1], parts[2]])
}
impl Provider {
    fn parse(data: &[u8]) -> Result<Self> {
        ensure!(data.len() <= 8192);
        let provider: Self = serde_json::from_slice(data)?;
        ensure!(
            id(&provider.id)
                && provider.api == 1
                && provider.profile == "hya1-v3-sprite-512"
                && valid_rates(&provider.rates),
            "形象插件声明无效"
        );
        version(&provider.version)?;
        let mut seen = std::collections::BTreeSet::new();
        for key in &provider.required {
            ensure!(
                SEMANTICS.iter().any(|(_, name)| *name == key) && seen.insert(key),
                "形象插件要求的动作无效"
            );
        }
        Ok(provider)
    }
    fn apply(&self, lib: &mut Library) -> Result<String> {
        for key in &self.required {
            ensure!(
                lib.declared.contains(&key.as_str()),
                "形象缺少必要动作 {key}"
            );
        }
        for (kind, key) in SEMANTICS {
            if let Some(rate) = self.rates.get(key)
                && let Some((_, clip)) = lib.clips.iter_mut().find(|(k, _)| *k == kind)
            {
                clip.set_rate(*rate);
            }
        }
        Ok(format!("{} {}", self.id, self.version))
    }
}
fn resolve(root: &Path, asset: &str, version: &str) -> Result<Provider> {
    ensure!(id(asset));
    regular(root, true)?;
    let base = root.join(".appearance");
    regular(&base, true)?;
    let binding: Binding =
        serde_json::from_slice(&read(&base.join(format!("pack-{asset}.json")), 4096)?)?;
    ensure!(
        binding.asset == asset
            && binding.version == version
            && binding.digest.is_none()
            && binding.provider_major.is_none()
            && binding.api == 1
            && id(&binding.provider)
            && valid_rates(&binding.rates)
    );
    let file = base.join(format!("provider-{}.json", binding.provider));
    let mut provider = Provider::parse(&read(&file, 8192)?)?;
    ensure!(provider.id == binding.provider);
    provider.rates.extend(binding.rates);
    Ok(provider)
}
pub fn apply(root: &Path, asset: &str, version: &str, lib: &mut Library) -> Option<String> {
    resolve(root, asset, version).ok()?.apply(lib).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        daily::Action,
        hya::{Clip, IDLE},
    };
    use std::fs;
    #[test]
    fn provider_rejects_unknown_or_duplicated_requirements() {
        let spec = serde_json::json!({"id":"demo.hya","api":1,"version":"1.0.0","profile":"hya1-v3-sprite-512","rates":{}});
        for (key, invalid) in [
            ("required", serde_json::json!(["run", "run"])),
            ("required", serde_json::json!(["other"])),
            ("version", serde_json::json!("01.0.0")),
            ("rates", serde_json::json!({"run":2.0})),
            ("scope", serde_json::json!("whale")),
        ] {
            let mut v = spec.clone();
            v[key] = invalid;
            assert!(Provider::parse(v.to_string().as_bytes()).is_err());
        }
    }
    #[test]
    fn fallback_clip_does_not_satisfy_required_action() -> Result<()> {
        let mut lib = Library::default();
        lib.clips.push((Action::Think, Clip::parse(IDLE)?));
        let p=Provider::parse(br#"{"id":"test.hya","version":"1.0.0","api":1,"profile":"hya1-v3-sprite-512","rates":{},"required":["think"]}"#)?;
        assert!(p.apply(&mut lib).is_err());
        lib.declared.push("think");
        assert!(p.apply(&mut lib).is_ok());
        Ok(())
    }
    #[test]
    fn validates_before_applying_and_never_rebinds() -> Result<()> {
        let root = std::env::temp_dir().join(crate::bridge::token()?);
        let dir = root.join(".appearance");
        fs::create_dir_all(&dir)?;
        let child = dir.join("pack-demo.blue.json");
        let parent = dir.join("provider-demo.studio.json");
        let binding = r#"{"asset":"demo.blue","version":"1.0.0","provider":"demo.studio","api":1,"rates":{"run":0.8}}"#;
        let provider = r#"{"id":"demo.studio","version":"1.0.0","api":1,"profile":"hya1-v3-sprite-512","rates":{"run":0.9,"think":1.2}}"#;
        fs::write(&child, binding)?;
        fs::write(&parent, provider)?;
        let original = Clip::parse(IDLE)?;
        let mut lib = Library::default();
        lib.clips.push((Action::Run, original.clone()));
        assert!(apply(&root, "demo.blue", "1.0.1", &mut lib).is_none());
        fs::write(&child, binding.replace("0.8", "-1"))?;
        assert!(apply(&root, "demo.blue", "1.0.0", &mut lib).is_none());
        assert_eq!(lib.clip(Action::Run).duration, original.duration);
        fs::write(&child, binding)?;
        assert!(apply(&root, "demo.blue", "1.0.0", &mut lib).is_some());
        let run = lib.clip(Action::Run);
        assert_eq!(run.duration, original.duration / 0.8);
        for i in 0..24 {
            let t = i as f32 * 0.051;
            assert_eq!(run.sample(t / 0.8), original.sample(t));
        }
        fs::remove_file(&parent)?;
        assert!(resolve(&root, "demo.blue", "1.0.0").is_err());
        fs::remove_file(child)?;
        fs::remove_dir(dir)?;
        fs::remove_dir(root)?;
        Ok(())
    }
}
