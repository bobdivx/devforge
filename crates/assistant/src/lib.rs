//! Assistant personnel auto-hébergé : boucle de conversation, accords, mémoire et routines.
//!
//! La persistance et les appels réseau (MCP, LLM du compte) vivent dans le serveur.
//! Ce crate garde la logique testable sans base.

mod engine;
mod memory_tools;
mod notify;
mod policy;
mod python;
mod routine;
mod scope;

pub use engine::{
    friendly_llm_error, inject_memory, system_prompt, system_prompt_at, system_prompt_for,
    Engine, LoopOutcome, PendingCall, ToolHost, ToolTrace,
};
pub use memory_tools::{
    builtin_definitions, dispatch_memory, dispatch_memory_scoped, host_definitions, is_host_tool,
    BuiltinTool,
};
pub use scope::{
    app_bot_definitions, definitions_for, is_scoped_tool, platform_definitions, registry_tool_names,
    BotScope,
};
pub use python::{
    dispatch_python, execute_python, run_python_tool, GC_INTERVAL, MAX_CODE_BYTES, MAX_FEED_DURATION,
    MAX_INPUTS_BYTES, MAX_MEMORY_BYTES, MAX_RECURSION_DEPTH, MAX_RESULT_BYTES, MAX_STDOUT_BYTES,
    OUTER_TIMEOUT,
};
pub use notify::{alert_reason, quiet_routine_reply, AlertKind};
pub use policy::{approval_message, policy_key, requires_approval, ToolPolicy};
pub use routine::{
    due, new_webhook_token, token_hash, validate_routine, RoutineDraft, MIN_INTERVAL_MINUTES,
};
