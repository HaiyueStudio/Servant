//! Data-only appearance providers. Neither a provider nor a child can redirect the memory scope.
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
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    asset: String,
    version: String,
    provider: String,
    api: u16,
    rates: BTreeMap<String, f32>,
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
            && binding.api == 1
            && id(&binding.provider)
            && valid_rates(&binding.rates)
    );
    let file = base.join(format!("provider-{}.json", binding.provider));
    let mut provider: Provider = serde_json::from_slice(&read(&file, 8192)?)?;
    ensure!(
        provider.id == binding.provider
            && provider.api == 1
            && provider.profile == "hya1-v3-sprite-512"
            && provider.version.split('.').count() == 3
            && provider
                .version
                .split('.')
                .all(|n| n.parse::<u16>().is_ok_and(|x| x.to_string() == n))
            && valid_rates(&provider.rates)
    );
    provider.rates.extend(binding.rates);
    Ok(provider)
}
pub fn apply(root: &Path, asset: &str, version: &str, lib: &mut Library) -> Option<String> {
    let p = resolve(root, asset, version).ok()?;
    for (kind, key) in SEMANTICS {
        if let Some(rate) = p.rates.get(key)
            && let Some((_, clip)) = lib.clips.iter_mut().find(|(k, _)| *k == kind)
        {
            clip.set_rate(*rate);
        }
    }
    Some(format!("{} {}", p.id, p.version))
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
