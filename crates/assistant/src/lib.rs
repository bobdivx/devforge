//! Assistant personnel auto-hébergé : boucle de conversation, accords, mémoire et routines.
//!
//! La persistance et les appels réseau (MCP, LLM du compte) vivent dans le serveur.
//! Ce crate garde la logique testable sans base.

mod engine;
mod memory_tools;
mod notify;
mod policy;
mod routine;

pub use engine::{
    friendly_llm_error, inject_memory, system_prompt, system_prompt_at, Engine, LoopOutcome,
    PendingCall, ToolHost, ToolTrace,
};
pub use memory_tools::{builtin_definitions, dispatch_memory, dispatch_memory_scoped, BuiltinTool};
pub use notify::{alert_reason, quiet_routine_reply, AlertKind};
pub use policy::{approval_message, policy_key, requires_approval, ToolPolicy};
pub use routine::{
    due, new_webhook_token, token_hash, validate_routine, RoutineDraft, MIN_INTERVAL_MINUTES,
};
