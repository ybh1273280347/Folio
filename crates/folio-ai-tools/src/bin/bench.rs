//! Standalone Release benchmark and JSONL RPC responder for `folio-ai-tools`.
//!
//! Modes:
//!   --direct              Reads benchmark spec JSON from stdin, runs Rust engine directly, prints JSON.
//!   --rpc-server <root>   Services `workspace_tool_request` / `workspace_tool_cancel` over stdio JSONL
//!                         for the given trusted project root, matching `src/ai/rpc.rs` behavior.

use folio_ai_tools::{NativeToolEngine, error_rpc_result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Instant,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DirectSpec {
    corpus_dir: String,
    rounds: usize,
    only: Vec<String>,
    search: HashMap<String, Value>,
    #[serde(default)]
    outline: HashMap<String, Value>,
}

fn median(mut values: Vec<f64>) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid]
    } else {
        (values[mid - 1] + values[mid]) / 2.0
    }
}

fn round_ms(ms: f64) -> f64 {
    (ms * 1000.0).round() / 1000.0
}

fn canonical_project_key(root: &Path) -> String {
    root.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

fn run_direct() -> Result<(), Box<dyn std::error::Error>> {
    let mut stdin_str = String::new();
    io::stdin().read_to_string(&mut stdin_str)?;
    let spec: DirectSpec = serde_json::from_str(&stdin_str)?;
    let corpus_dir = dunce::canonicalize(&spec.corpus_dir)?;
    let engine = NativeToolEngine::new();
    let cancel = AtomicBool::new(false);
    let mut out = serde_json::Map::new();

    if spec.only.iter().any(|s| s == "search") {
        let mut search_out = serde_json::Map::new();

        // 1. Cold glob6Mtime
        engine.index.clear_project(&corpus_dir);
        let glob_input = &spec.search["glob6Mtime"];
        let t_cold = Instant::now();
        let cold_res = folio_ai_tools::search::execute_batch_search(&engine, &corpus_dir, glob_input, &cancel)
            .expect("cold glob");
        let cold_ms = round_ms(t_cold.elapsed().as_secs_f64() * 1000.0);
        if cold_res.is_error {
            return Err(format!("rust cold glob failed: {}", cold_res.text).into());
        }
        search_out.insert("glob6MtimeColdMs".into(), json!(cold_ms));
        search_out.insert("glob6MtimeColdBytes".into(), json!(cold_res.text.len()));

        // 2. Warm glob6Mtime (index ready)
        let mut warm_samples = Vec::new();
        for _ in 0..spec.rounds {
            let t = Instant::now();
            let res = folio_ai_tools::search::execute_batch_search(&engine, &corpus_dir, glob_input, &cancel)
                .expect("warm glob");
            warm_samples.push(round_ms(t.elapsed().as_secs_f64() * 1000.0));
            if res.is_error {
                return Err(format!("rust warm glob failed: {}", res.text).into());
            }
        }
        let warm_med = round_ms(median(warm_samples.clone()));
        search_out.insert("glob6MtimeWarmMs".into(), json!(warm_samples));
        search_out.insert("glob6MtimeWarmMedianMs".into(), json!(warm_med));

        // 3. Incomplete index fallback
        engine.index.set_building_for_test(&corpus_dir);
        let t_inc = Instant::now();
        let inc_res = folio_ai_tools::search::execute_batch_search(&engine, &corpus_dir, glob_input, &cancel)
            .expect("incomplete index glob");
        let inc_ms = round_ms(t_inc.elapsed().as_secs_f64() * 1000.0);
        search_out.insert("incompleteIndexFallbackMs".into(), json!(inc_ms));
        search_out.insert(
            "incompleteIndexExactMatch".into(),
            json!(!inc_res.is_error && inc_res.text == cold_res.text),
        );

        // Re-warm index for external mutation test
        engine.index.clear_project(&corpus_dir);
        let _ = folio_ai_tools::search::execute_batch_search(&engine, &corpus_dir, glob_input, &cancel);

        // 4. External create / delete freshness
        let ext_new = corpus_dir.join("folder-0000").join("external-created-0.md");
        let ext_del = corpus_dir.join("folder-0000").join("file-00.md");
        let ext_del_orig = fs::read(&ext_del)?;
        fs::write(&ext_new, "# External\nunique_external_needle_xyz\n")?;
        fs::remove_file(&ext_del)?;

        let ext_query = json!({
            "queries": [
                { "type": "text", "pattern": "unique_external_needle_xyz", "outputMode": "files_with_matches" },
                { "type": "glob", "pattern": "folder-0000/*.md", "sortBy": "mtime" }
            ]
        });
        let t_ext = Instant::now();
        let ext_res = folio_ai_tools::search::execute_batch_search(&engine, &corpus_dir, &ext_query, &cancel)
            .expect("external mutation");
        let ext_ms = round_ms(t_ext.elapsed().as_secs_f64() * 1000.0);
        let ext_ok = !ext_res.is_error
            && ext_res.text.contains("external-created-0.md")
            && !ext_res.text.contains("folder-0000/file-00.md");

        // Restore corpus
        let _ = fs::remove_file(&ext_new);
        fs::write(&ext_del, ext_del_orig)?;

        search_out.insert("externalMutationMs".into(), json!(ext_ms));
        search_out.insert("externalMutationVerified".into(), json!(ext_ok));

        // 5. Text / regex / fuzzy queries
        for name in ["text1", "text6", "text20", "fuzzyCjk"] {
            let input = &spec.search[name];
            let mut samples = Vec::new();
            let mut output_bytes = 0usize;
            let mut line_count = 0usize;
            for _ in 0..spec.rounds {
                let t = Instant::now();
                let res = folio_ai_tools::search::execute_batch_search(&engine, &corpus_dir, input, &cancel)
                    .expect("query");
                samples.push(round_ms(t.elapsed().as_secs_f64() * 1000.0));
                if res.is_error {
                    return Err(format!("rust {name} failed: {}", res.text).into());
                }
                output_bytes = res.text.len();
                line_count = res.text.lines().count();
            }
            let med = round_ms(median(samples.clone()));
            search_out.insert(
                name.into(),
                json!({
                    "samplesMs": samples,
                    "medianMs": med,
                    "outputBytes": output_bytes,
                    "lineCount": line_count,
                    "isError": false,
                }),
            );
        }

        // 6. Cancellation latency
        engine.index.clear_project(&corpus_dir);
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let trigger = Arc::clone(&cancel_flag);
        let t_cancel = Instant::now();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(2));
            trigger.store(true, Ordering::Release);
        });
        let cancel_res = folio_ai_tools::search::execute_batch_search(
            &engine,
            &corpus_dir,
            &spec.search["text20"],
            &cancel_flag,
        );
        let cancel_ms = round_ms(t_cancel.elapsed().as_secs_f64() * 1000.0);
        let _ = handle.join();
        search_out.insert("cancelElapsedMs".into(), json!(cancel_ms));
        search_out.insert(
            "cancelObserved".into(),
            json!(matches!(
                cancel_res,
                Err(folio_ai_tools::search::SearchExecError::Cancelled)
            )),
        );

        out.insert("search".into(), Value::Object(search_out));
    }

    if spec.only.iter().any(|s| s == "outline") {
        let mut outline_out = serde_json::Map::new();
        for (name, is_slice) in [("outline20", false), ("largeSlices", true)] {
            if let Some(input) = spec.outline.get(name) {
                let mut samples = Vec::new();
                let mut output_bytes = 0usize;
                for _ in 0..spec.rounds {
                    let t = Instant::now();
                    let res = if is_slice {
                        folio_ai_tools::outline::execute_read_slices(&corpus_dir, input, &cancel)
                    } else {
                        folio_ai_tools::outline::execute_quick_outline(&corpus_dir, input, &cancel)
                    }
                    .expect("outline");
                    samples.push(round_ms(t.elapsed().as_secs_f64() * 1000.0));
                    if res.is_error {
                        return Err(format!("rust {name} failed: {}", res.text).into());
                    }
                    output_bytes = res.text.len();
                }
                let med = round_ms(median(samples.clone()));
                outline_out.insert(
                    name.into(),
                    json!({
                        "samplesMs": samples,
                        "medianMs": med,
                        "outputBytes": output_bytes,
                    }),
                );
            }
        }
        out.insert("outline".into(), Value::Object(outline_out));
    }

    if spec.only.iter().any(|s| s == "edit") {
        let mut edit_out = serde_json::Map::new();
        for count in [1usize, 10, 25, 50] {
            let mut samples = Vec::new();
            let mut current_token = "old_token".to_owned();
            for r in 0..spec.rounds {
                let next_token = format!("new_token_rust_{count}_r{r}");
                let edits: Vec<Value> = (0..count)
                    .map(|i| {
                        json!({
                            "path": format!("edit-bench/edit-{i:02}.md"),
                            "hunks": [{ "target": format!("{current_token}_{i}"), "replacement": format!("{next_token}_{i}") }]
                        })
                    })
                    .collect();
                let t = Instant::now();
                let res = folio_ai_tools::edit::execute_apply_edits(
                    &engine,
                    &corpus_dir,
                    &json!({ "edits": edits }),
                    &cancel,
                )
                .expect("edit");
                samples.push(round_ms(t.elapsed().as_secs_f64() * 1000.0));
                if res.is_error
                    || res.details.as_ref().and_then(|d| d["files"].as_array()).map(|a| a.len())
                        != Some(count)
                {
                    return Err(format!("rust edit-{count} failed: {}", res.text).into());
                }
                current_token = next_token;
            }
            // Restore back to old_token
            let restore: Vec<Value> = (0..count)
                .map(|i| {
                    json!({
                        "path": format!("edit-bench/edit-{i:02}.md"),
                        "hunks": [{ "target": format!("{current_token}_{i}"), "replacement": format!("old_token_{i}") }]
                    })
                })
                .collect();
            let restore_res = folio_ai_tools::edit::execute_apply_edits(
                &engine,
                &corpus_dir,
                &json!({ "edits": restore }),
                &cancel,
            )
            .expect("restore");
            if restore_res.is_error {
                return Err(format!("rust restore-{count} failed: {}", restore_res.text).into());
            }
            let med = round_ms(median(samples.clone()));
            edit_out.insert(
                format!("files_{count}"),
                json!({
                    "samplesMs": samples,
                    "medianMs": med,
                }),
            );
        }
        out.insert("edit".into(), Value::Object(edit_out));
    }

    println!("{}", serde_json::to_string(&Value::Object(out))?);
    Ok(())
}

fn run_rpc_server(root_arg: &str) -> Result<(), Box<dyn std::error::Error>> {
    let canonical_root = dunce::canonicalize(root_arg)?;
    let trusted_key = canonical_project_key(&canonical_root);
    let mut roots: HashMap<String, PathBuf> = HashMap::new();
    roots.insert(trusted_key, canonical_root);

    let engine = Arc::new(NativeToolEngine::new());
    let cancels: Arc<Mutex<HashMap<(String, String, String), Arc<AtomicBool>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let stdout_lock = Arc::new(Mutex::new(io::stdout()));
    let seq = Arc::new(AtomicU64::new(1));

    let stdin = io::stdin();
    for line in BufReader::new(stdin.lock()).lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let msg_type = value["type"].as_str().unwrap_or("");
        let channel = value["channel"].as_str().unwrap_or("").to_owned();
        if !matches!(channel.as_str(), "native_local" | "native_web") {
            continue;
        }
        let id = value["id"].as_str().unwrap_or("").to_owned();
        let project_key = value["projectKey"].as_str().unwrap_or("").to_owned();
        let session_id = value["sessionId"].as_str().unwrap_or("").to_owned();
        let key = (project_key.clone(), session_id.clone(), id.clone());

        if msg_type == "workspace_tool_cancel" {
            if let Some(flag) = cancels.lock().expect("cancels lock").get(&key) {
                flag.store(true, Ordering::Release);
            }
            continue;
        }
        if msg_type != "workspace_tool_request" {
            continue;
        }

        let Some(root) = roots.get(&project_key).cloned() else {
            let reply = json!({
                "type": "workspace_tool_response",
                "requestId": format!("native-{}", seq.fetch_add(1, Ordering::Relaxed)),
                "routeId": "__native_host__",
                "cwd": root_arg,
                "projectKey": project_key,
                "sessionId": session_id,
                "channel": channel,
                "id": id,
                "result": error_rpc_result("project_not_registered", "Project root is not registered in Rust host.", false),
            });
            let mut out = stdout_lock.lock().expect("stdout lock");
            let _ = writeln!(out, "{reply}");
            let _ = out.flush();
            continue;
        };

        let operation = value["operation"].as_str().unwrap_or("").to_owned();
        let params = value.get("params").cloned().unwrap_or(Value::Null);
        let cancel_flag = Arc::new(AtomicBool::new(false));
        cancels
            .lock()
            .expect("cancels lock")
            .insert(key.clone(), Arc::clone(&cancel_flag));

        let engine_c = Arc::clone(&engine);
        let cancels_c = Arc::clone(&cancels);
        let stdout_c = Arc::clone(&stdout_lock);
        let seq_c = Arc::clone(&seq);

        std::thread::spawn(move || {
            let result = if channel == "native_web" {
                engine_c.dispatch_web(&operation, params, &cancel_flag)
            } else {
                engine_c.dispatch_local(&root, &operation, params, &cancel_flag)
            };
            cancels_c.lock().expect("cancels lock").remove(&key);
            if cancel_flag.load(Ordering::Acquire) {
                return;
            }
            let reply = json!({
                "type": "workspace_tool_response",
                "requestId": format!("native-{}", seq_c.fetch_add(1, Ordering::Relaxed)),
                "routeId": "__native_host__",
                "cwd": root,
                "projectKey": project_key,
                "sessionId": session_id,
                "channel": channel,
                "id": id,
                "result": result,
            });
            let mut out = stdout_c.lock().expect("stdout lock");
            let _ = writeln!(out, "{reply}");
            let _ = out.flush();
        });
    }

    // Cancel any in-flight tasks on stdin EOF.
    for flag in cancels.lock().expect("cancels lock").values() {
        flag.store(true, Ordering::Release);
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--direct") {
        run_direct()
    } else if args.get(1).map(String::as_str) == Some("--rpc-server") {
        let root = args
            .get(2)
            .ok_or("missing project root after --rpc-server")?;
        run_rpc_server(root)
    } else if args.get(1).map(String::as_str) == Some("--fetch") {
        let url = args.get(2).ok_or("missing url")?;
        let output_dir = args.get(3).ok_or("missing output dir")?;
        let mode = args.get(4).map(String::as_str).unwrap_or("http");
        let engine = NativeToolEngine::with_web_settings(folio_ai_tools::web::WebSettings {
            artifacts_root: Some(PathBuf::from(output_dir)),
            ..Default::default()
        });
        let res = engine.dispatch_web(
            "web_fetch",
            json!({ "url": url, "mode": mode, "outputDir": output_dir }),
            &AtomicBool::new(false),
        );
        println!("{}", serde_json::to_string(&res)?);
        Ok(())
    } else {
        eprintln!("Usage: folio-ai-tools-bench --direct | --rpc-server <project-root> | --fetch <url> <out> [mode]");
        std::process::exit(2);
    }
}
