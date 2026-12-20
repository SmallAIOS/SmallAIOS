// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Model-specific chat prompt templates.
//!
//! A template turns a list of role-tagged messages into the exact
//! prompt text a model family was trained on, ending with an open
//! assistant turn. Special tokens are written as text; the tokenizer
//! maps them to their ids because they are `added_tokens`.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::json::Json;

/// Who authored a chat message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatRole {
    /// Instructions that frame the conversation.
    System,
    /// The human turn.
    User,
    /// A previous model reply.
    Assistant,
}

/// One message of a conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    /// Author of the message.
    pub role: ChatRole,
    /// Message text.
    pub content: String,
}

impl ChatMessage {
    /// Convenience constructor.
    pub fn new(role: ChatRole, content: &str) -> Self {
        ChatMessage {
            role,
            content: content.to_string(),
        }
    }
}

/// Built-in template families.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateKind {
    /// Llama 3: `<|begin_of_text|>` / `<|start_header_id|>` / `<|eot_id|>`.
    Llama3,
    /// Gemma: `<start_of_turn>` / `<end_of_turn>`; no system role.
    Gemma,
    /// ChatML: `<|im_start|>` / `<|im_end|>` (Qwen, DeepSeek, many fine-tunes).
    ChatMl,
    /// GPT-2: plain concatenation, no chat markup.
    Gpt2,
    /// IBM Granite: `<|start_of_role|>` / `<|end_of_role|>` /
    /// `<|end_of_text|>`, with the Granite 4.0 default system message
    /// when the conversation does not open with one.
    Granite,
    /// Loaded from a `prompt_template.json` file.
    Custom,
}

/// A chat prompt template: fixed strings placed around each message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptTemplate {
    /// Which family this template belongs to.
    pub kind: TemplateKind,
    /// Text emitted once at the very start (usually the BOS token).
    pub bos: String,
    /// Text before / after a system message.
    pub system: (String, String),
    /// Text before / after a user message.
    pub user: (String, String),
    /// Text before / after an assistant message.
    pub assistant: (String, String),
    /// Text that opens the assistant turn the model will complete.
    pub generation_prompt: String,
    /// Token strings that end the assistant turn.
    pub stop_tokens: Vec<String>,
    /// If set, there is no system role: system text is prepended to the
    /// first user message, separated by a blank line.
    pub system_in_first_user: bool,
    /// System message used when the conversation does not start with
    /// one. Empty means none is added.
    pub default_system: String,
}

/// The system message the Granite 4.0 chat template inserts when the
/// conversation has none.
pub const GRANITE_DEFAULT_SYSTEM: &str =
    "You are a helpful assistant. Please ensure responses are professional, accurate, and safe.";

fn pair(a: &str, b: &str) -> (String, String) {
    (a.to_string(), b.to_string())
}

impl PromptTemplate {
    /// The built-in template for a family. [`TemplateKind::Custom`]
    /// yields an empty template (plain concatenation, no stop tokens).
    pub fn builtin(kind: TemplateKind) -> Self {
        let stops = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        match kind {
            TemplateKind::Llama3 => PromptTemplate {
                kind,
                bos: "<|begin_of_text|>".to_string(),
                system: pair(
                    "<|start_header_id|>system<|end_header_id|>\n\n",
                    "<|eot_id|>",
                ),
                user: pair("<|start_header_id|>user<|end_header_id|>\n\n", "<|eot_id|>"),
                assistant: pair(
                    "<|start_header_id|>assistant<|end_header_id|>\n\n",
                    "<|eot_id|>",
                ),
                generation_prompt: "<|start_header_id|>assistant<|end_header_id|>\n\n".to_string(),
                stop_tokens: stops(&["<|eot_id|>", "<|end_of_text|>"]),
                system_in_first_user: false,
                default_system: String::new(),
            },
            TemplateKind::Gemma => PromptTemplate {
                kind,
                bos: "<bos>".to_string(),
                system: pair("", ""),
                user: pair("<start_of_turn>user\n", "<end_of_turn>\n"),
                assistant: pair("<start_of_turn>model\n", "<end_of_turn>\n"),
                generation_prompt: "<start_of_turn>model\n".to_string(),
                stop_tokens: stops(&["<end_of_turn>", "<eos>"]),
                system_in_first_user: true,
                default_system: String::new(),
            },
            TemplateKind::ChatMl => PromptTemplate {
                kind,
                bos: String::new(),
                system: pair("<|im_start|>system\n", "<|im_end|>\n"),
                user: pair("<|im_start|>user\n", "<|im_end|>\n"),
                assistant: pair("<|im_start|>assistant\n", "<|im_end|>\n"),
                generation_prompt: "<|im_start|>assistant\n".to_string(),
                stop_tokens: stops(&["<|im_end|>", "<|endoftext|>"]),
                system_in_first_user: false,
                default_system: String::new(),
            },
            TemplateKind::Gpt2 => PromptTemplate {
                kind,
                bos: String::new(),
                system: pair("", "\n"),
                user: pair("", "\n"),
                assistant: pair("", "\n"),
                generation_prompt: String::new(),
                stop_tokens: stops(&["<|endoftext|>"]),
                system_in_first_user: false,
                default_system: String::new(),
            },
            TemplateKind::Granite => PromptTemplate {
                kind,
                bos: String::new(),
                system: pair(
                    "<|start_of_role|>system<|end_of_role|>",
                    "<|end_of_text|>\n",
                ),
                user: pair("<|start_of_role|>user<|end_of_role|>", "<|end_of_text|>\n"),
                assistant: pair(
                    "<|start_of_role|>assistant<|end_of_role|>",
                    "<|end_of_text|>\n",
                ),
                generation_prompt: "<|start_of_role|>assistant<|end_of_role|>".to_string(),
                stop_tokens: stops(&["<|end_of_text|>"]),
                system_in_first_user: false,
                default_system: GRANITE_DEFAULT_SYSTEM.to_string(),
            },
            TemplateKind::Custom => PromptTemplate {
                kind,
                bos: String::new(),
                system: pair("", ""),
                user: pair("", ""),
                assistant: pair("", ""),
                generation_prompt: String::new(),
                stop_tokens: Vec::new(),
                system_in_first_user: false,
                default_system: String::new(),
            },
        }
    }

    /// Pick a built-in family from a model name or a `config.json`
    /// architecture string (case-insensitive substring match). Unknown
    /// names fall back to ChatML, the most common fine-tune format.
    pub fn detect(name: &str) -> TemplateKind {
        let lower = name.to_ascii_lowercase();
        let has = |needle: &str| lower.contains(needle);
        if has("granite") {
            TemplateKind::Granite
        } else if has("gemma") {
            TemplateKind::Gemma
        } else if has("llama") {
            TemplateKind::Llama3
        } else if has("gpt2") || has("gpt-2") {
            TemplateKind::Gpt2
        } else {
            // Qwen, DeepSeek and unknown models.
            TemplateKind::ChatMl
        }
    }

    /// The built-in template detected for `name`.
    pub fn for_model(name: &str) -> Self {
        Self::builtin(Self::detect(name))
    }

    /// Load a custom template from the contents of a
    /// `prompt_template.json` file. All keys are optional strings:
    /// `bos`, `system_prefix`, `system_suffix`, `user_prefix`,
    /// `user_suffix`, `assistant_prefix`, `assistant_suffix`,
    /// `generation_prompt`, `default_system`; plus `stop` (array of
    /// strings) and `system_in_first_user` (boolean).
    pub fn from_json(data: &str) -> Result<Self, &'static str> {
        let root = Json::parse(data).map_err(|e| e.message)?;
        if root.as_object().is_none() {
            return Err("prompt template must be a JSON object");
        }
        let text = |key: &str| -> Result<String, &'static str> {
            match root.get(key) {
                None => Ok(String::new()),
                Some(v) => v
                    .as_str()
                    .map(|s| s.to_string())
                    .ok_or("prompt template fields must be strings"),
            }
        };
        let mut stop_tokens = Vec::new();
        if let Some(stop) = root.get("stop") {
            for s in stop.as_array().ok_or("'stop' must be an array")? {
                stop_tokens.push(
                    s.as_str()
                        .ok_or("'stop' entries must be strings")?
                        .to_string(),
                );
            }
        }
        Ok(PromptTemplate {
            kind: TemplateKind::Custom,
            bos: text("bos")?,
            system: (text("system_prefix")?, text("system_suffix")?),
            user: (text("user_prefix")?, text("user_suffix")?),
            assistant: (text("assistant_prefix")?, text("assistant_suffix")?),
            generation_prompt: text("generation_prompt")?,
            stop_tokens,
            system_in_first_user: match root.get("system_in_first_user") {
                None => false,
                Some(v) => v
                    .as_bool()
                    .ok_or("'system_in_first_user' must be a boolean")?,
            },
            default_system: text("default_system")?,
        })
    }

    /// Render a conversation to prompt text, ending with the open
    /// assistant turn.
    pub fn render(&self, messages: &[ChatMessage]) -> String {
        let mut out = self.bos.clone();
        let mut pending_system = String::new();
        let opens_with_system = messages.first().is_some_and(|m| m.role == ChatRole::System);
        if !self.default_system.is_empty() && !opens_with_system {
            if self.system_in_first_user {
                pending_system.push_str(&self.default_system);
            } else {
                out.push_str(&self.system.0);
                out.push_str(&self.default_system);
                out.push_str(&self.system.1);
            }
        }
        for m in messages {
            let (prefix, suffix) = match m.role {
                ChatRole::System => {
                    if self.system_in_first_user {
                        if !pending_system.is_empty() {
                            pending_system.push_str("\n\n");
                        }
                        pending_system.push_str(&m.content);
                        continue;
                    }
                    &self.system
                }
                ChatRole::User => &self.user,
                ChatRole::Assistant => &self.assistant,
            };
            out.push_str(prefix);
            if m.role == ChatRole::User && !pending_system.is_empty() {
                out.push_str(&pending_system);
                out.push_str("\n\n");
                pending_system.clear();
            }
            out.push_str(&m.content);
            out.push_str(suffix);
        }
        if !pending_system.is_empty() {
            // System text with no user turn to carry it.
            out.push_str(&self.user.0);
            out.push_str(&pending_system);
            out.push_str(&self.user.1);
        }
        out.push_str(&self.generation_prompt);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn convo() -> Vec<ChatMessage> {
        vec![
            ChatMessage::new(ChatRole::System, "Be brief."),
            ChatMessage::new(ChatRole::User, "Hi"),
            ChatMessage::new(ChatRole::Assistant, "Hello"),
            ChatMessage::new(ChatRole::User, "Bye"),
        ]
    }

    #[test]
    fn llama3_format() {
        let p = PromptTemplate::builtin(TemplateKind::Llama3).render(&convo());
        assert_eq!(
            p,
            "<|begin_of_text|><|start_header_id|>system<|end_header_id|>\n\nBe brief.<|eot_id|>\
             <|start_header_id|>user<|end_header_id|>\n\nHi<|eot_id|>\
             <|start_header_id|>assistant<|end_header_id|>\n\nHello<|eot_id|>\
             <|start_header_id|>user<|end_header_id|>\n\nBye<|eot_id|>\
             <|start_header_id|>assistant<|end_header_id|>\n\n"
        );
    }

    #[test]
    fn gemma_folds_system_into_first_user_turn() {
        let p = PromptTemplate::builtin(TemplateKind::Gemma).render(&convo());
        assert_eq!(
            p,
            "<bos><start_of_turn>user\nBe brief.\n\nHi<end_of_turn>\n\
             <start_of_turn>model\nHello<end_of_turn>\n\
             <start_of_turn>user\nBye<end_of_turn>\n\
             <start_of_turn>model\n"
        );
    }

    #[test]
    fn gemma_system_only_becomes_a_user_turn() {
        let p = PromptTemplate::builtin(TemplateKind::Gemma)
            .render(&[ChatMessage::new(ChatRole::System, "S")]);
        assert_eq!(
            p,
            "<bos><start_of_turn>user\nS<end_of_turn>\n<start_of_turn>model\n"
        );
    }

    #[test]
    fn chatml_format() {
        let p = PromptTemplate::builtin(TemplateKind::ChatMl).render(&convo()[..2]);
        assert_eq!(
            p,
            "<|im_start|>system\nBe brief.<|im_end|>\n<|im_start|>user\nHi<|im_end|>\n<|im_start|>assistant\n"
        );
    }

    #[test]
    fn gpt2_plain_concatenation() {
        let p = PromptTemplate::builtin(TemplateKind::Gpt2).render(&convo()[..2]);
        assert_eq!(p, "Be brief.\nHi\n");
    }

    #[test]
    fn granite_format_ends_with_open_assistant_turn() {
        let p = PromptTemplate::builtin(TemplateKind::Granite).render(&convo()[..2]);
        assert_eq!(
            p,
            "<|start_of_role|>system<|end_of_role|>Be brief.<|end_of_text|>\n\
             <|start_of_role|>user<|end_of_role|>Hi<|end_of_text|>\n\
             <|start_of_role|>assistant<|end_of_role|>"
        );
        assert!(p.ends_with("<|start_of_role|>assistant<|end_of_role|>"));
    }

    #[test]
    fn granite_adds_its_default_system_message() {
        let t = PromptTemplate::builtin(TemplateKind::Granite);
        assert_eq!(
            t.render(&convo()[1..2]),
            "<|start_of_role|>system<|end_of_role|>You are a helpful assistant. Please ensure \
             responses are professional, accurate, and safe.<|end_of_text|>\n\
             <|start_of_role|>user<|end_of_role|>Hi<|end_of_text|>\n\
             <|start_of_role|>assistant<|end_of_role|>"
        );
        // A system message later in the conversation does not replace it.
        let late = [
            ChatMessage::new(ChatRole::User, "Hi"),
            ChatMessage::new(ChatRole::System, "Be brief."),
        ];
        let p = t.render(&late);
        assert!(p.starts_with("<|start_of_role|>system<|end_of_role|>You are a helpful assistant."));
        assert!(p.contains("<|start_of_role|>system<|end_of_role|>Be brief.<|end_of_text|>\n"));
    }

    /// The built-in Granite template renders the same text as the
    /// pinned checkpoint's own chat template (recorded from the
    /// reference implementation by `tools/llm-fixtures/granite_reference.py`).
    #[test]
    fn granite_matches_the_pinned_checkpoint_template() {
        let recorded = Json::parse(include_str!(
            "../../tests/fixtures/granite-4.0-350m/tokenizer_cases.json"
        ))
        .unwrap();
        let prompts = recorded.get("prompts").unwrap().as_object().unwrap();
        assert_eq!(prompts.len(), 3);
        let template = PromptTemplate::builtin(TemplateKind::Granite);
        for (name, case) in prompts {
            let messages: Vec<ChatMessage> = case
                .get("messages")
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .map(|m| {
                    let role = match m.get("role").unwrap().as_str().unwrap() {
                        "system" => ChatRole::System,
                        "user" => ChatRole::User,
                        "assistant" => ChatRole::Assistant,
                        other => panic!("unexpected role {other}"),
                    };
                    ChatMessage::new(role, m.get("content").unwrap().as_str().unwrap())
                })
                .collect();
            assert_eq!(
                template.render(&messages),
                case.get("prompt").unwrap().as_str().unwrap(),
                "{name}"
            );
        }
    }

    #[test]
    fn default_system_in_custom_templates() {
        let t = PromptTemplate::from_json(
            r#"{"system_prefix":"[S]","system_suffix":"[/S]","user_prefix":"[U]",
                "user_suffix":"[/U]","default_system":"Be kind."}"#,
        )
        .unwrap();
        assert_eq!(t.render(&convo()[1..2]), "[S]Be kind.[/S][U]Hi[/U]");
        assert_eq!(t.render(&convo()[..2]), "[S]Be brief.[/S][U]Hi[/U]");
        let folded = PromptTemplate::from_json(
            r#"{"user_prefix":"[U]","user_suffix":"[/U]","default_system":"Be kind.",
                "system_in_first_user":true}"#,
        )
        .unwrap();
        assert_eq!(folded.render(&convo()[1..2]), "[U]Be kind.\n\nHi[/U]");
        assert!(PromptTemplate::from_json(r#"{"default_system":1}"#).is_err());
    }

    #[test]
    fn detection_by_name() {
        assert_eq!(
            PromptTemplate::detect("GraniteForCausalLM"),
            TemplateKind::Granite
        );
        assert_eq!(
            PromptTemplate::detect("ibm-granite/granite-x"),
            TemplateKind::Granite
        );
        assert_eq!(
            PromptTemplate::detect("Gemma3ForCausalLM"),
            TemplateKind::Gemma
        );
        assert_eq!(
            PromptTemplate::detect("LlamaForCausalLM"),
            TemplateKind::Llama3
        );
        assert_eq!(PromptTemplate::detect("distilgpt2"), TemplateKind::Gpt2);
        assert_eq!(
            PromptTemplate::detect("Qwen2ForCausalLM"),
            TemplateKind::ChatMl
        );
        assert_eq!(
            PromptTemplate::detect("deepseek-coder"),
            TemplateKind::ChatMl
        );
        assert_eq!(PromptTemplate::detect("mystery"), TemplateKind::ChatMl);
    }

    #[test]
    fn custom_template_from_json() {
        let t = PromptTemplate::from_json(
            r#"{"bos":"<s>","user_prefix":"[U]","user_suffix":"[/U]","assistant_prefix":"[A]",
                "assistant_suffix":"[/A]","generation_prompt":"[A]","stop":["[/A]"],
                "system_in_first_user":true}"#,
        )
        .unwrap();
        assert_eq!(t.kind, TemplateKind::Custom);
        assert_eq!(t.stop_tokens, vec!["[/A]".to_string()]);
        assert_eq!(t.render(&convo()[..2]), "<s>[U]Be brief.\n\nHi[/U][A]");
    }

    #[test]
    fn custom_template_rejects_bad_types() {
        assert!(PromptTemplate::from_json("[]").is_err());
        assert!(PromptTemplate::from_json(r#"{"bos":1}"#).is_err());
        assert!(PromptTemplate::from_json(r#"{"stop":"x"}"#).is_err());
        assert!(PromptTemplate::from_json(r#"{"stop":[1]}"#).is_err());
        assert!(PromptTemplate::from_json(r#"{"system_in_first_user":"yes"}"#).is_err());
        assert!(PromptTemplate::from_json("{").is_err());
        // An empty object is a valid (empty) template.
        assert_eq!(
            PromptTemplate::from_json("{}")
                .unwrap()
                .render(&convo()[1..2]),
            "Hi"
        );
    }
}
