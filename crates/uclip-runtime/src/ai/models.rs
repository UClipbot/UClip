use super::{normalize_model, AiError, AiProvider};
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, path::Path};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelOptions {
    pub model: String,
    pub reasoning_effort: Option<String>,
}

fn supports(provider: AiProvider, level: &str) -> bool {
    use AiProvider::*;
    match level {
        "low" | "medium" | "high" => true,
        "xhigh" => provider != Ollama,
        "max" => matches!(provider, Codex | ClaudeCode | Workbuddy | Openai),
        "ultra" | "persistent" => provider == Codex,
        "minimal" => matches!(provider, Codex | Openai | Workbuddy),
        "none" => matches!(provider, Codex | Openai | Ollama),
        "enabled" | "disabled" => provider == Workbuddy,
        "on" => provider == Ollama,
        _ => false,
    }
}

impl ModelOptions {
    pub(super) fn validated(
        provider: AiProvider,
        model: &str,
        effort: Option<&str>,
        required: bool,
    ) -> Result<Self, AiError> {
        if effort.is_some_and(|level| !supports(provider, level)) {
            return Err(AiError::Config);
        }
        Ok(Self {
            model: normalize_model(provider, model, required)?,
            reasoning_effort: effort.map(str::to_owned),
        })
    }
}

#[derive(Serialize)]
pub struct ModelChoice {
    pub model: String,
    pub efforts: Vec<String>,
}

/// Read only public picker metadata. Opening a selector never runs a CLI or
/// contacts a provider. Missing or outdated caches leave custom IDs available.
pub fn codex_models() -> Vec<ModelChoice> {
    std::env::var_os("CODEX_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| dirs::home_dir().map(|path| path.join(".codex")))
        .filter(|path| path.is_absolute())
        .and_then(|home| read_models(&home.join("models_cache.json")))
        .unwrap_or_default()
}

fn read_models(path: &Path) -> Option<Vec<ModelChoice>> {
    const LIMIT: u64 = 4 * 1024 * 1024;
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > LIMIT {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let data: serde_json::Value = serde_json::from_reader(file.take(LIMIT)).ok()?;
    let mut choices = Vec::new();
    for entry in data["models"].as_array()? {
        if entry["visibility"] != "list" {
            continue;
        }
        let Some(id) = entry["slug"].as_str() else {
            continue;
        };
        let Ok(model) = normalize_model(AiProvider::Codex, id, true) else {
            continue;
        };
        if model.is_empty() {
            continue;
        }
        let efforts = entry["supported_reasoning_levels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|level| level["effort"].as_str())
            .filter(|level| supports(AiProvider::Codex, level))
            .map(str::to_owned)
            .collect();
        choices.push(ModelChoice { model, efforts });
        if choices.len() == 128 {
            break;
        }
    }
    Some(choices)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_exposes_only_visible_model_ids_and_known_efforts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("models_cache.json");
        fs::write(
            &path,
            r#"{"models":[
            {"slug":"--invalid","visibility":"list"},
            {"slug":"hidden","visibility":"hide"},
            {"slug":"visible","visibility":"list","instructions":"ignored",
             "supported_reasoning_levels":[{"effort":"low"},{"effort":"bad"},{"effort":"high"}]}
        ]}"#,
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(read_models(&path).unwrap()).unwrap(),
            serde_json::json!([
                {"model":"visible","efforts":["low","high"]}
            ])
        );
        fs::write(&path, "invalid").unwrap();
        assert!(read_models(&path).is_none());
    }
}
