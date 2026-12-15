//! companion-models — the provider-neutral model layer of OpenCode Companion.
//!
//! Everything inference-shaped lives behind [`ModelProvider`]: OpenAI-
//! compatible endpoints (Ollama, llama.cpp, LM Studio, vLLM, OpenCode,
//! OpenRouter, DeepSeek, Google and custom gateways), the native Anthropic
//! Messages API, and scripted providers for tests/benchmarks.
//!
//! Cross-cutting concerns:
//! - [`NetworkPolicy`] is a hard gate evaluated before any byte is sent;
//!   `LocalOnly` refuses every non-loopback URL.
//! - API keys are resolved from config or the environment at construction
//!   time and are never logged (provider `Debug` output redacts them).
//! - Streaming providers deliver a uniform [`StreamEvent`] sequence ending
//!   in exactly one `Done` event; cancellation ends the stream promptly
//!   with `Done { finish_reason: Cancelled }`.
//! - [`ModelRegistry`] merges the vetted built-in catalog
//!   (`models/registry/builtin.json`) with user entries and discovered
//!   models; [`ModelRouter`] then picks a model per execution profile and
//!   task requirements without ever returning a remote model where the
//!   profile forbids it.

pub mod anthropic;
pub mod error;
pub mod net;
pub mod openai;
pub mod provider;
pub mod registry;
pub mod router;
pub mod scripted;
pub mod sse;
pub mod types;

pub use anthropic::AnthropicProvider;
pub use error::ProviderError;
pub use openai::OpenAiCompatibleProvider;
pub use provider::ModelProvider;
pub use registry::{load_builtin_catalog, BuiltinCatalog, ModelRegistry, ProviderPreset};
pub use router::{build_providers, ModelRouter, RoutingDecision, RoutingError, TaskRequirements};
pub use scripted::{FailingProvider, ScriptedProvider};
pub use types::{
    is_local_host, url_host, url_is_local, CapabilityReport, ChatRequest, ChatStream, ChatTurn,
    NetworkPolicy, StreamEvent, ToolSpec,
};

// Frequently needed protocol contracts, re-exported for convenience so
// consumers of this crate do not need a second dependency edge just to name
// a model reference or a finish reason.
pub use companion_protocol::{
    ExecutionProfile, FinishReason, ModelCapabilities, ModelInfo, ModelRef, ProviderConfig,
    ProviderKind, TokenUsage, ToolCall,
};
