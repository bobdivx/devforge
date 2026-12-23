//! Bac à sable Python (`run_python`) : Monty en processus, sans accès hôte.
//!
//! Aucune fonction externe, aucun montage disque. `open`, `os.getenv`, le réseau
//! et les sous-processus échouent dans l'interpréteur. L'exécution CPU part dans
//! `spawn_blocking` pour ne pas bloquer les workers Tokio.

use std::borrow::Cow;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant};

use monty::MontyRun;
use monty_types::{
    CompileOptions, MontyException, MontyObject, ObjectRef, OsPolicy, PrintWriter,
    PrintWriterCallback, ResourceLimits, ResourceTracker, SleepMode,
};
use serde_json::{json, Map, Value};

/// Temps CPU / mur maximal d'un extrait.
pub const MAX_FEED_DURATION: Duration = Duration::from_secs(2);
/// Filet Tokio autour de `spawn_blocking` (un peu plus large que la limite Monty).
pub const OUTER_TIMEOUT: Duration = Duration::from_secs(3);
/// Budget mémoire demandé au limiteur Monty.
pub const MAX_MEMORY_BYTES: usize = 16 * 1024 * 1024;
/// Profondeur d'appels Python.
pub const MAX_RECURSION_DEPTH: usize = 64;
/// Intervalle de GC (allocations suivies).
pub const GC_INTERVAL: usize = 10_000;
/// Plafond de `print(...)`.
pub const MAX_STDOUT_BYTES: usize = 16 * 1024;
/// Taille maximale du code source.
pub const MAX_CODE_BYTES: usize = 32 * 1024;
/// Taille maximale du JSON `inputs`.
pub const MAX_INPUTS_BYTES: usize = 16 * 1024;
/// Plafond du `repr` / JSON de résultat renvoyé au modèle.
pub const MAX_RESULT_BYTES: usize = 16 * 1024;

const NOTE_STDOUT_TRUNCATED: &str = "sortie tronquée à 16 Kio";
const NOTE_RESULT_TRUNCATED: &str = "résultat tronqué à 16 Kio";

const PY_KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
    "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
    "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return",
    "try", "while", "with", "yield",
];

/// Collecteur `print` qui coupe à [`MAX_STDOUT_BYTES`] sans faire échouer le script.
struct CappedStdout {
    buf: String,
    truncated: bool,
}

impl CappedStdout {
    fn new() -> Self {
        Self {
            buf: String::new(),
            truncated: false,
        }
    }

    fn push_str(&mut self, text: &str) {
        if self.truncated {
            return;
        }
        let remaining = MAX_STDOUT_BYTES.saturating_sub(self.buf.len());
        if remaining == 0 {
            self.truncated = true;
            return;
        }
        if text.len() <= remaining {
            self.buf.push_str(text);
            return;
        }
        let mut end = remaining;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        self.buf.push_str(&text[..end]);
        self.truncated = true;
    }
}

impl PrintWriterCallback for CappedStdout {
    fn stdout_write(&mut self, output: Cow<'_, str>) -> Result<(), MontyException> {
        self.push_str(&output);
        Ok(())
    }

    fn stdout_push(&mut self, end: char) -> Result<(), MontyException> {
        let mut tmp = [0u8; 4];
        self.push_str(end.encode_utf8(&mut tmp));
        Ok(())
    }
}

fn sandbox_limits() -> ResourceLimits {
    ResourceLimits {
        max_feed_duration: Some(MAX_FEED_DURATION),
        max_turn_duration: Some(MAX_FEED_DURATION),
        max_memory: Some(MAX_MEMORY_BYTES),
        gc_interval: Some(GC_INTERVAL),
        max_recursion_depth: MAX_RECURSION_DEPTH,
        max_suspensions: 8,
        max_total_sleep: Some(Duration::ZERO),
    }
}

fn sandbox_os_policy() -> OsPolicy {
    OsPolicy {
        sleep: SleepMode::Zero,
        ..OsPolicy::default()
    }
}

fn is_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    !PY_KEYWORDS.contains(&name)
}

fn json_to_monty(value: &Value) -> Result<MontyObject, String> {
    Ok(match value {
        Value::Null => MontyObject::none(),
        Value::Bool(b) => MontyObject::bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                MontyObject::int(i)
            } else if let Some(f) = n.as_f64() {
                MontyObject::float(f)
            } else {
                return Err("Nombre JSON non pris en charge.".into());
            }
        }
        Value::String(s) => MontyObject::string(s.clone()),
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(json_to_monty(item)?);
            }
            MontyObject::list(out)
        }
        Value::Object(map) => {
            let mut pairs = Vec::with_capacity(map.len());
            for (k, v) in map {
                pairs.push((MontyObject::string(k.clone()), json_to_monty(v)?));
            }
            MontyObject::dict(pairs)
        }
    })
}

fn monty_to_json(value: ObjectRef<'_>, depth: usize) -> Value {
    if depth > 32 {
        return json!(clip_text(&value.py_repr(), MAX_RESULT_BYTES).0);
    }
    match value.type_name() {
        "NoneType" => Value::Null,
        "bool" => json!(value.as_bool().unwrap_or(false)),
        "int" => {
            if let Some(i) = value.as_int() {
                json!(i)
            } else {
                json!(value.py_repr())
            }
        }
        "float" => match value.as_float() {
            Some(f) if f.is_finite() => json!(f),
            _ => json!(value.py_repr()),
        },
        "str" => json!(value.as_str().unwrap_or("")),
        "list" | "tuple" => {
            let items = value.items().unwrap_or_default();
            Value::Array(items.into_iter().map(|it| monty_to_json(it, depth + 1)).collect())
        }
        "dict" => {
            let mut map = Map::new();
            for (k, v) in value.pairs().unwrap_or_default() {
                let key = k
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| k.py_repr());
                map.insert(key, monty_to_json(v, depth + 1));
            }
            Value::Object(map)
        }
        _ => json!(value.py_repr()),
    }
}

fn clip_text(text: &str, max: usize) -> (String, bool) {
    if text.len() <= max {
        return (text.to_string(), false);
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_string(), true)
}

fn format_exception(err: &MontyException) -> String {
    let rendered = err.to_string();
    if rendered.trim().is_empty() {
        err.summary()
    } else {
        rendered
    }
}

fn parse_inputs(args: &Value) -> Result<(Vec<String>, Vec<MontyObject>), String> {
    let Some(raw) = args.get("inputs") else {
        return Ok((Vec::new(), Vec::new()));
    };
    if raw.is_null() {
        return Ok((Vec::new(), Vec::new()));
    }
    let encoded = raw.to_string();
    if encoded.len() > MAX_INPUTS_BYTES {
        return Err(format!(
            "Les variables d'entrée dépassent {MAX_INPUTS_BYTES} octets."
        ));
    }
    let Some(map) = raw.as_object() else {
        return Err("`inputs` doit être un objet JSON (noms → valeurs).".into());
    };
    let mut names = Vec::with_capacity(map.len());
    let mut values = Vec::with_capacity(map.len());
    for (name, value) in map {
        if !is_ident(name) {
            return Err(format!(
                "Nom de variable invalide : « {name} ». Utilise un identifiant Python."
            ));
        }
        names.push(name.clone());
        values.push(json_to_monty(value)?);
    }
    Ok((names, values))
}

fn fail(error: impl Into<String>, duration_ms: f64, stdout: &str, truncated: bool) -> Value {
    json!({
        "ok": false,
        "error": error.into(),
        "stdout": stdout,
        "stdout_truncated": truncated,
        "stdout_note": if truncated { Some(NOTE_STDOUT_TRUNCATED) } else { None },
        "duration_ms": duration_ms,
    })
}

/// Exécute un extrait Python dans le bac à sable (appel bloquant).
pub fn execute_python(code: &str, args: &Value) -> Value {
    let started = Instant::now();
    let elapsed_ms = |started: Instant| started.elapsed().as_secs_f64() * 1000.0;

    if code.trim().is_empty() {
        return fail("Indique le code Python à exécuter.", elapsed_ms(started), "", false);
    }
    if code.len() > MAX_CODE_BYTES {
        return fail(
            format!("Le code dépasse {MAX_CODE_BYTES} octets."),
            elapsed_ms(started),
            "",
            false,
        );
    }

    let (input_names, input_values) = match parse_inputs(args) {
        Ok(v) => v,
        Err(e) => return fail(e, elapsed_ms(started), "", false),
    };

    let outcome = catch_unwind(AssertUnwindSafe(|| {
        run_sandbox(code, input_names, input_values)
    }));

    let duration_ms = elapsed_ms(started);
    match outcome {
        Ok(SandboxOutcome::Ok {
            stdout,
            stdout_truncated,
            result,
            result_repr,
            result_truncated,
        }) => json!({
            "ok": true,
            "stdout": stdout,
            "stdout_truncated": stdout_truncated,
            "stdout_note": if stdout_truncated { Some(NOTE_STDOUT_TRUNCATED) } else { None },
            "result": result,
            "result_repr": result_repr,
            "result_truncated": result_truncated,
            "result_note": if result_truncated { Some(NOTE_RESULT_TRUNCATED) } else { None },
            "duration_ms": duration_ms,
        }),
        Ok(SandboxOutcome::Err {
            error,
            stdout,
            stdout_truncated,
        }) => fail(error, duration_ms, &stdout, stdout_truncated),
        Err(_) => fail(
            "L'exécution Python a été interrompue.",
            duration_ms,
            "",
            false,
        ),
    }
}

enum SandboxOutcome {
    Ok {
        stdout: String,
        stdout_truncated: bool,
        result: Value,
        result_repr: String,
        result_truncated: bool,
    },
    Err {
        error: String,
        stdout: String,
        stdout_truncated: bool,
    },
}

fn run_sandbox(code: &str, input_names: Vec<String>, input_values: Vec<MontyObject>) -> SandboxOutcome {
    let mut stdout = CappedStdout::new();
    let compiled = MontyRun::new(
        code.to_owned(),
        "run_python.py",
        input_names,
        CompileOptions::default(),
    );
    let mut runner = match compiled {
        Ok(runner) => runner.with_os_policy(sandbox_os_policy()),
        Err(err) => {
            return SandboxOutcome::Err {
                error: format_exception(&err),
                stdout: String::new(),
                stdout_truncated: false,
            };
        }
    };

    let tracker = ResourceTracker::new(sandbox_limits());
    let print = PrintWriter::Callback(&mut stdout);
    match runner.run(input_values, tracker, print) {
        Ok(value) => {
            let repr = value.py_repr();
            let (result_repr, repr_truncated) = clip_text(&repr, MAX_RESULT_BYTES);
            let mut result = monty_to_json(value.as_ref(), 0);
            let encoded = result.to_string();
            let result_truncated = repr_truncated || encoded.len() > MAX_RESULT_BYTES;
            if encoded.len() > MAX_RESULT_BYTES {
                result = json!(clip_text(&encoded, MAX_RESULT_BYTES).0);
            }
            SandboxOutcome::Ok {
                stdout: stdout.buf,
                stdout_truncated: stdout.truncated,
                result,
                result_repr,
                result_truncated,
            }
        }
        Err(err) => SandboxOutcome::Err {
            error: format_exception(&err),
            stdout: stdout.buf,
            stdout_truncated: stdout.truncated,
        },
    }
}

/// Point d'entrée asynchrone : CPU dans `spawn_blocking`, filet de timeout.
pub async fn run_python_tool(args: &Value) -> Value {
    let code = args
        .get("code")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let args = args.clone();
    let started = Instant::now();
    let handle = tokio::task::spawn_blocking(move || execute_python(&code, &args));
    match tokio::time::timeout(OUTER_TIMEOUT, handle).await {
        Ok(Ok(value)) => value,
        Ok(Err(_)) => fail(
            "L'exécution Python a été interrompue.",
            started.elapsed().as_secs_f64() * 1000.0,
            "",
            false,
        ),
        Err(_) => fail(
            "Délai d'exécution Python dépassé (3 s).",
            started.elapsed().as_secs_f64() * 1000.0,
            "",
            false,
        ),
    }
}

/// Exécute `run_python`. `None` si le nom n'est pas cet outil.
pub async fn dispatch_python(name: &str, args: &Value) -> Option<Value> {
    if name == "run_python" {
        Some(run_python_tool(args).await)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_tools::{builtin_definitions, BuiltinTool};
    use crate::policy::requires_approval;

    fn run(code: &str) -> Value {
        execute_python(code, &json!({}))
    }

    fn run_with(code: &str, inputs: Value) -> Value {
        execute_python(code, &json!({ "inputs": inputs }))
    }

    #[test]
    fn arithmetic_structures_comprehensions_and_return_value() {
        let out = run("1 + 2 * 3");
        assert_eq!(out["ok"], true, "{out}");
        assert_eq!(out["result"], 7);

        let out = run("sorted({n: n * n for n in range(4)}.items())");
        assert_eq!(out["ok"], true, "{out}");
        assert_eq!(out["result"], json!([[0, 0], [1, 1], [2, 4], [3, 9]]));

        let out = run("[x * 2 for x in [1, 2, 3] if x > 1]");
        assert_eq!(out["ok"], true, "{out}");
        assert_eq!(out["result"], json!([4, 6]));

        let out = run("sum(i * i for i in range(5))");
        assert_eq!(out["ok"], true, "{out}");
        assert_eq!(out["result"], 30);
        assert!(out["duration_ms"].as_f64().unwrap() >= 0.0);
    }

    #[test]
    fn print_stdout_is_captured_and_truncated() {
        let out = run("print('bonjour')\nprint(2 + 2)\n40 + 2");
        assert_eq!(out["ok"], true, "{out}");
        assert_eq!(out["stdout"], "bonjour\n4\n");
        assert_eq!(out["result"], 42);
        assert_eq!(out["stdout_truncated"], false);

        let huge = "print('x' * 20000)";
        let out = run(huge);
        assert_eq!(out["ok"], true, "{out}");
        let stdout = out["stdout"].as_str().unwrap();
        assert!(stdout.len() <= MAX_STDOUT_BYTES, "len={}", stdout.len());
        assert_eq!(out["stdout_truncated"], true);
        assert_eq!(out["stdout_note"], NOTE_STDOUT_TRUNCATED);
    }

    #[test]
    fn optional_inputs_are_bound_as_variables() {
        let out = run_with("prix * qty", json!({"prix": 12, "qty": 3}));
        assert_eq!(out["ok"], true, "{out}");
        assert_eq!(out["result"], 36);

        let out = run_with(
            "import json\njson.loads(payload)['ville']",
            json!({"payload": "{\"ville\": \"Lyon\"}"}),
        );
        assert_eq!(out["ok"], true, "{out}");
        assert_eq!(out["result"], "Lyon");

        let bad = execute_python("x", &json!({"inputs": ["nope"]}));
        assert_eq!(bad["ok"], false);
        assert!(bad["error"].as_str().unwrap().contains("objet JSON"));
    }

    #[test]
    fn syntax_and_runtime_errors_are_clean() {
        let syntax = run("def oops(\n");
        assert_eq!(syntax["ok"], false, "{syntax}");
        let err = syntax["error"].as_str().unwrap_or("");
        assert!(
            err.to_lowercase().contains("syntax") || err.contains("SyntaxError"),
            "{err}"
        );

        let runtime = run("1 / 0");
        assert_eq!(runtime["ok"], false, "{runtime}");
        let err = runtime["error"].as_str().unwrap_or("");
        assert!(
            err.contains("ZeroDivisionError") || err.contains("division"),
            "{err}"
        );

        let missing = run("undefined_name");
        assert_eq!(missing["ok"], false, "{missing}");
        assert!(
            missing["error"]
                .as_str()
                .unwrap_or("")
                .contains("NameError"),
            "{}",
            missing["error"]
        );
    }

    #[test]
    fn sandbox_blocks_host_filesystem_env_network_and_process() {
        for code in [
            "open('/etc/passwd').read()",
            "import os\nos.getenv('PATH')",
            "import os\nos.listdir('/')",
            "import os\nos.environ",
            "__import__('socket')",
            "import socket",
            "import subprocess",
            "import urllib.request",
        ] {
            let out = run(code);
            assert_eq!(out["ok"], false, "code={code} out={out}");
            let err = out["error"].as_str().unwrap_or("").to_lowercase();
            assert!(
                !err.is_empty(),
                "erreur vide pour {code}: {out}"
            );
            // Aucun contenu hôte ne doit fuiter.
            let blob = out.to_string();
            assert!(!blob.contains("root:"), "{blob}");
            assert!(!blob.to_lowercase().contains("/usr/bin"), "{blob}");
        }
    }

    #[test]
    fn resource_limits_stop_loops_memory_and_recursion() {
        let started = Instant::now();
        let spin = run("while True:\n    pass");
        assert_eq!(spin["ok"], false, "{spin}");
        let err = spin["error"].as_str().unwrap_or("").to_lowercase();
        assert!(
            err.contains("time limit") || err.contains("timeout") || err.contains("délai"),
            "{err}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "boucle trop longue: {:?}",
            started.elapsed()
        );

        let huge = run("x = 'a' * (32 * 1024 * 1024)\nlen(x)");
        assert_eq!(huge["ok"], false, "{huge}");
        let err = huge["error"].as_str().unwrap_or("").to_lowercase();
        assert!(
            err.contains("memory") || err.contains("mémoire"),
            "{err}"
        );

        let rec = run("def f(n):\n    return f(n + 1)\nf(0)");
        assert_eq!(rec["ok"], false, "{rec}");
        let err = rec["error"].as_str().unwrap_or("").to_lowercase();
        assert!(
            err.contains("recursion") || err.contains("récursion"),
            "{err}"
        );
    }

    #[test]
    fn tool_is_registered_and_does_not_require_approval() {
        let names: Vec<_> = builtin_definitions().into_iter().map(|d| d.name).collect();
        assert!(names.iter().any(|n| n == "run_python"));
        assert_eq!(BuiltinTool::RunPython.name(), "run_python");
        assert_eq!(BuiltinTool::parse("run_python"), Some(BuiltinTool::RunPython));
        assert!(!requires_approval("run_python", &json!({"code": "1+1"}), &[]));
        let def = builtin_definitions()
            .into_iter()
            .find(|d| d.name == "run_python")
            .unwrap();
        assert!(def.description.contains("Python"));
        assert!(def.parameters["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "code"));
    }

    #[tokio::test]
    async fn dispatch_python_runs_through_the_tool_executor() {
        assert!(dispatch_python("memory_search", &json!({})).await.is_none());
        let out = dispatch_python("run_python", &json!({"code": "21 * 2"}))
            .await
            .unwrap();
        assert_eq!(out["ok"], true, "{out}");
        assert_eq!(out["result"], 42);

        let empty = dispatch_python("run_python", &json!({"code": "  "}))
            .await
            .unwrap();
        assert_eq!(empty["ok"], false);
    }
}
