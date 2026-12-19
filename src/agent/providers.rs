//! The model providers the settings window offers, how each one turns
//! thinking on and off, and saving the choice into
//! `~/.config/letmedive/config.json`, where [`super::load_config`] reads it.
//! Every provider here speaks OpenAI-style Chat Completions with tools and
//! images.

use std::collections::BTreeMap;

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    /// Empty for Custom, which takes any address.
    pub base_url: &'static str,
    /// Where to get a key; empty when none is needed.
    pub key_url: &'static str,
    /// The model to start with when the person picks this provider.
    pub model: &'static str,
}

pub const PROVIDERS: &[Provider] = &[
    Provider {
        id: "orcarouter",
        name: "OrcaRouter",
        base_url: "https://api.orcarouter.ai/v1",
        key_url: "https://orcarouter.ai",
        model: super::DEFAULT_MODEL,
    },
    Provider {
        id: "openai",
        name: "OpenAI",
        base_url: "https://api.openai.com/v1",
        key_url: "https://platform.openai.com/api-keys",
        model: "",
    },
    Provider {
        id: "openrouter",
        name: "OpenRouter",
        base_url: "https://openrouter.ai/api/v1",
        key_url: "https://openrouter.ai/keys",
        model: "",
    },
    Provider {
        id: "deepseek",
        name: "DeepSeek",
        base_url: "https://api.deepseek.com/v1",
        key_url: "https://platform.deepseek.com/api_keys",
        model: "deepseek-chat",
    },
    Provider {
        id: "gemini",
        name: "Gemini",
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        key_url: "https://aistudio.google.com/apikey",
        model: "",
    },
    Provider {
        id: "opencode-go",
        name: "OpenCode Go",
        base_url: "https://opencode.ai/inference/go/openai/v1",
        key_url: "https://opencode.ai/console",
        model: "deepseek-v4.1-flash",
    },
    Provider {
        id: "ollama",
        name: "Ollama",
        base_url: "http://localhost:11434/v1",
        key_url: "",
        model: "",
    },
    Provider {
        id: "custom",
        name: "Custom",
        base_url: "",
        key_url: "",
        model: "",
    },
];

pub fn provider(id: &str) -> &'static Provider {
    PROVIDERS
        .iter()
        .find(|p| p.id == id)
        .unwrap_or(&PROVIDERS[PROVIDERS.len() - 1])
}

/// How long the model may think before it acts. `Off` sends nothing for
/// providers without a real off switch, so the model uses its default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Thinking {
    #[default]
    Off,
    Low,
    Medium,
    High,
}

/// The request field a provider uses for thinking.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// `{"thinking": {"type": "enabled" | "disabled"}}`: only on or off.
    DeepSeek,
    /// `{"reasoning": {"effort": ...}}`, or `{"enabled": false}` for off.
    OpenRouter,
    /// `{"reasoning_effort": ...}`; off sends nothing, since models without
    /// reasoning reject the field.
    Effort,
}

pub fn style(provider: &str, model: &str) -> Style {
    if provider == "openrouter" {
        Style::OpenRouter
    } else if model.to_lowercase().contains("deepseek") {
        Style::DeepSeek
    } else {
        Style::Effort
    }
}

/// The extra request fields for this provider, model, and thinking level.
pub fn extra_body(provider: &str, model: &str, thinking: Thinking) -> Value {
    let effort = match thinking {
        Thinking::Off => None,
        Thinking::Low => Some("low"),
        Thinking::Medium => Some("medium"),
        Thinking::High => Some("high"),
    };
    match (style(provider, model), effort) {
        (Style::DeepSeek, None) => json!({ "thinking": { "type": "disabled" } }),
        (Style::DeepSeek, Some(_)) => json!({ "thinking": { "type": "enabled" } }),
        (Style::OpenRouter, None) => json!({ "reasoning": { "enabled": false } }),
        (Style::OpenRouter, Some(e)) => json!({ "reasoning": { "effort": e } }),
        (Style::Effort, None) => json!({}),
        (Style::Effort, Some(e)) => json!({ "reasoning_effort": e }),
    }
}

/// What the settings window shows and edits.
#[derive(Clone, Debug)]
pub struct Choice {
    pub provider: String,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub thinking: Thinking,
    /// Keys entered for other providers, so switching back restores them.
    pub api_keys: BTreeMap<String, String>,
    /// The model last chosen for each provider.
    pub models: BTreeMap<String, String>,
    /// The Custom provider's address, kept while another one is in use.
    pub custom_url: String,
}

fn path() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    format!("{home}/.config/letmedive/config.json")
}

fn read_file() -> Value {
    std::fs::read_to_string(path())
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| json!({}))
}

/// The saved choice. Older config files have no `provider` or `thinking`,
/// so those are worked out from the address and the extra request fields.
pub fn load() -> Choice {
    let file = read_file();
    let s = |k: &str| {
        file.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let base_url = s("base_url");
    let provider = match s("provider") {
        p if !p.is_empty() => p,
        _ if base_url.is_empty() => "orcarouter".into(),
        _ => PROVIDERS
            .iter()
            .find(|p| !p.base_url.is_empty() && p.base_url == base_url.trim_end_matches('/'))
            .map_or("custom", |p| p.id)
            .into(),
    };
    let thinking = match file.get("thinking").cloned().map(serde_json::from_value) {
        Some(Ok(t)) => t,
        _ => match file
            .pointer("/extra_body/thinking/type")
            .and_then(Value::as_str)
        {
            Some("enabled") => Thinking::High,
            _ => Thinking::Off,
        },
    };
    let api_keys: BTreeMap<String, String> = file
        .get("api_keys")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let models: BTreeMap<String, String> = file
        .get("models")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let mut api_key = s("api_key");
    if api_key.is_empty() {
        api_key = api_keys.get(&provider).cloned().unwrap_or_default();
    }
    if api_key.is_empty() && provider == "orcarouter" {
        // The first setup step in the README writes the key to its own file.
        let file = path().replace("config.json", "api_key");
        api_key = std::fs::read_to_string(file)
            .unwrap_or_default()
            .trim()
            .to_string();
    }
    let model = match s("model") {
        m if !m.is_empty() => m,
        // Before the settings window, an unset model meant the default.
        _ if file.get("provider").is_none() => super::DEFAULT_MODEL.to_string(),
        _ => self::provider(&provider).model.to_string(),
    };
    let custom_url = match s("custom_base_url") {
        u if !u.is_empty() => u,
        _ if provider == "custom" => base_url.clone(),
        _ => String::new(),
    };
    Choice {
        models,
        custom_url,
        base_url: if base_url.is_empty() {
            self::provider(&provider).base_url.to_string()
        } else {
            base_url
        },
        provider,
        api_key,
        model,
        thinking,
        api_keys,
    }
}

/// Writes the choice into config.json, keeping the file's other keys.
pub fn save(choice: &Choice) -> Result<()> {
    let mut file = read_file();
    let Value::Object(map) = &mut file else {
        anyhow::bail!("{} is not a JSON object", path());
    };
    let mut models = choice.models.clone();
    if !choice.model.trim().is_empty() {
        models.insert(choice.provider.clone(), choice.model.trim().to_string());
    }
    let mut keys = choice.api_keys.clone();
    if choice.api_key.is_empty() {
        keys.remove(&choice.provider);
    } else {
        keys.insert(choice.provider.clone(), choice.api_key.clone());
    }
    for (k, v) in [
        ("provider", json!(choice.provider)),
        ("base_url", json!(choice.base_url.trim())),
        ("api_key", json!(choice.api_key.trim())),
        ("api_keys", json!(keys)),
        ("models", json!(models)),
        ("custom_base_url", json!(choice.custom_url.trim())),
        ("model", json!(choice.model.trim())),
        ("thinking", json!(choice.thinking)),
        (
            "extra_body",
            extra_body(&choice.provider, &choice.model, choice.thinking),
        ),
    ] {
        map.insert(k.into(), v);
    }
    let path = path();
    if let Some(dir) = std::path::Path::new(&path).parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, serde_json::to_string_pretty(&file)? + "\n")
        .with_context(|| format!("writing {path}"))
}

/// The provider's model ids, from its `/models` list, sorted.
pub async fn list_models(base_url: &str, api_key: &str) -> Result<Vec<String>> {
    let url = format!("{}/models", base_url.trim().trim_end_matches('/'));
    let mut req = reqwest::Client::new()
        .get(&url)
        .timeout(std::time::Duration::from_secs(15));
    if !api_key.trim().is_empty() {
        req = req.bearer_auth(api_key.trim());
    }
    let res = req
        .send()
        .await
        .with_context(|| format!("couldn't reach {url}"))?;
    let status = res.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        anyhow::bail!("the provider didn't accept this API key");
    }
    if !status.is_success() {
        anyhow::bail!("{url} answered {status}");
    }
    let body: Value = res.json().await.context("the model list isn't JSON")?;
    let mut ids: Vec<String> = body
        .get("data")
        .or_else(|| body.get("models"))
        .and_then(Value::as_array)
        .context("the answer has no model list")?
        .iter()
        // OpenCode Go also lists embedding and decision models.
        .filter(|m| {
            m.get("type")
                .and_then(Value::as_str)
                .is_none_or(|t| t == "chat")
        })
        .filter_map(|m| {
            m.get("id")
                .or_else(|| m.get("name"))
                .and_then(Value::as_str)
        })
        .map(|id| id.trim_start_matches("models/").to_string())
        .collect();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinking_uses_each_providers_own_field() {
        // DeepSeek models have a real off switch, wherever they are served.
        assert_eq!(
            extra_body(
                "orcarouter",
                "deepseek/deepseek-v4.1-flash-1214",
                Thinking::Off
            ),
            json!({ "thinking": { "type": "disabled" } })
        );
        assert_eq!(
            extra_body("deepseek", "deepseek-chat", Thinking::Low),
            json!({ "thinking": { "type": "enabled" } })
        );
        // OpenRouter's own field wins, even for a DeepSeek model.
        assert_eq!(
            extra_body("openrouter", "deepseek/deepseek-chat", Thinking::Medium),
            json!({ "reasoning": { "effort": "medium" } })
        );
        assert_eq!(
            extra_body("openrouter", "openai/gpt-5", Thinking::Off),
            json!({ "reasoning": { "enabled": false } })
        );
        // Off sends nothing elsewhere: models without reasoning reject the field.
        assert_eq!(extra_body("openai", "gpt-4o", Thinking::Off), json!({}));
        assert_eq!(
            extra_body("orcarouter", "openai/gpt-5", Thinking::High),
            json!({ "reasoning_effort": "high" })
        );
    }
}
