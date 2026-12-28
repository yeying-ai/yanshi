//! AK3: `examples/generators/paper_showcase.yml` strict validation + end-to-end
//! self-healing test driving a real stdio MCP server (mock Python JSON-RPC
//! server or real `specdraw mcp`) through `specdraw_schema` -> `specdraw_validate`
//! (failing v1 -> 1 repair iteration -> 0 error / 0 warn) -> `specdraw_render`
//! -> dual-theme SVGs + `.specdraw.yaml` + drop-in `editorial.yaml`.

use std::path::PathBuf;

use yanshi_config::config::v2::FlowDefinitionV2;

fn paper_showcase_yaml() -> String {
  let path =
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../examples/generators/paper_showcase.yml");
  std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn count_schema_properties(schema: &serde_json::Value) -> usize {
  let mut count = 0;
  if let Some(props) = schema.get("properties").and_then(|v| v.as_object()) {
    count += props.len();
    for value in props.values() {
      count += count_schema_properties(value);
    }
  }
  if let Some(items) = schema.get("items") {
    count += count_schema_properties(items);
  }
  count
}

#[test]
fn paper_showcase_yaml_parses_and_respects_gemini_schema_budget() {
  let raw = paper_showcase_yaml();
  let def: FlowDefinitionV2 = serde_yaml::from_str(&raw).expect("paper_showcase.yml parses");
  assert_eq!(def.name, "paper_showcase");

  for node_id in ["analyze_paper", "draft_specdraw"] {
    let node = def
      .nodes
      .iter()
      .find(|n| n.id == node_id)
      .unwrap_or_else(|| panic!("missing node {node_id}"));
    let schema = serde_json::to_value(
      node
        .parameters
        .get("json_schema")
        .unwrap_or_else(|| panic!("{node_id} missing json_schema")),
    )
    .expect("schema as JSON");
    let count = count_schema_properties(&schema);
    assert!(
      count <= 30,
      "{node_id} schema has {count} properties (exceeds safe Gemini structured-output budget of 30)"
    );
  }
}

#[cfg(feature = "mcp")]
mod mcp_tests {
  use std::collections::HashMap;

  use serde_json::json;
  use yanshi_config::config::schema::{
    UnknownParameterMode, WorkflowValidationOptions, validate_flow_definition_with_options,
  };
  use yanshi_config::content::{Deliverable, DeliverableKind};
  use yanshi_config::executor::{
    apply_declared_inputs, build_flow_from_definition, parse_workflow_definition,
  };
  use yanshi_core::{FlowExecutionConfig, FlowExt, value::FlowValue};

  use super::paper_showcase_yaml;

  #[test]
  fn paper_showcase_validates_strictly_and_builds_flow_with_mcp() {
    let raw = paper_showcase_yaml();
    let def = parse_workflow_definition(&raw).expect("paper_showcase.yml parses");
    let report = validate_flow_definition_with_options(
      &def,
      WorkflowValidationOptions {
        unknown_parameters: UnknownParameterMode::Error,
      },
    );
    assert!(
      report.issues.is_empty(),
      "strict issues: {:?}",
      report.issues
    );
    assert!(
      report.warnings.is_empty(),
      "strict warnings: {:?}",
      report.warnings
    );

    let mut defaults = HashMap::new();
    apply_declared_inputs(&def, &mut defaults).expect("defaults");
    assert_eq!(
      defaults["chat_model"],
      FlowValue::Json(json!("gemini-4-hydrogen"))
    );
    assert_eq!(
      defaults["specdraw_command"],
      FlowValue::Json(json!(["specdraw", "mcp"]))
    );
    assert_eq!(defaults["include_podcast"], FlowValue::Json(json!(false)));
    assert_eq!(defaults["bitrate"], FlowValue::Json(json!("96k")));
    assert_eq!(defaults["channels"], FlowValue::Json(json!(1)));

    // Ensure v0.11+ SpecDraw self-heal & flowchart legend guidance stays wired in prompts.
    assert!(
      raw.contains("MISSING_GLYPH") && raw.contains("HIGH_EDGE_CROSSINGS"),
      "paper_showcase.yml must document MISSING_GLYPH and HIGH_EDGE_CROSSINGS self-heal rules"
    );
    assert!(
      raw.contains("diagram.kind == \"flowchart\"") && raw.contains("legend"),
      "paper_showcase.yml must document optional flowchart legend support"
    );

    build_flow_from_definition(&def, Some("mock-model")).expect("flow builds");
  }

  /// Verify that `editorial_yaml_text` and `episode_yaml_text` render valid,
  /// zero-redundancy drop-in YAML (`podcast_slug` + `duration` + reusable
  /// domain `tags` + `/papers/<id>` cross-link) without requiring `ffmpeg` or
  /// mock LLM global env state.
  #[tokio::test]
  async fn paper_showcase_zero_redundancy_editorial_and_episode_yaml_templates() {
    let mut def = parse_workflow_definition(&paper_showcase_yaml()).expect("parses");
    let mut selected = Vec::new();
    for mut node in def.nodes {
      if node.id == "editorial_yaml_text" || node.id == "episode_yaml_text" {
        node.dependencies.clear();
        node.input_mapping.clear();
        node.run_if = None;
        selected.push(node);
      }
    }
    assert_eq!(selected.len(), 2, "expected editorial & episode yaml nodes");
    def.nodes = selected;

    let analysis = json!({
      "paper_id": "2612.34628",
      "paper_slug": "smat-arch",
      "editorial_note_zh": "SMAT 废除中心编排器，用 8 个通用原语实现全员等权自组织。",
      "editorial_note_en": "SMAT removes orchestrators in favor of 8 equal-peer primitives.",
      "diagram_title_zh": "SMAT 架构",
      "diagram_title_en": "SMAT Architecture",
      "diagram_caption_zh": "主链路高亮",
      "diagram_caption_en": "Main path highlighted",
      "audio_title_zh": "SMAT 深度对话：废除编排器的全员等权智能体团队",
      "audio_title_en": "SMAT Audio Deep Dive: Equal-Peer Self-Managing Agent Teams",
      "podcast_tags": ["多智能体", "Agent"]
    });
    let mut inputs: HashMap<String, FlowValue> = [
      ("analysis", analysis),
      ("want_podcast", json!(true)),
      ("audio_duration", json!("04:24")),
      ("publish_date", json!("2026-12-26")),
      ("episode_id", json!(4)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), FlowValue::Json(v)))
    .collect();
    apply_declared_inputs(&def, &mut inputs).expect("defaults");

    let runs = tempfile::TempDir::new().expect("runs");
    let state = build_flow_from_definition(&def, Some("mock-model"))
      .expect("builds")
      .execute_from_inputs_with_config(
        inputs,
        FlowExecutionConfig::serial().with_run_base_dir(runs.path()),
      )
      .await
      .expect("runs");

    let FlowValue::Json(serde_json::Value::String(ed_raw)) =
      &state["editorial_yaml_text"].as_ref().expect("editorial")["output"]
    else {
      panic!("editorial_yaml_text output must be string");
    };
    let ed: serde_yaml::Value = serde_yaml::from_str(ed_raw).expect("valid editorial.yaml");
    assert_eq!(ed["audio"]["podcast_slug"], "paper-2612-34628");
    assert_eq!(ed["audio"]["duration"], "04:24");
    assert_eq!(ed["audio"]["produced_by"], "Yanshi");
    assert!(
      ed["audio"].get("file").is_none(),
      "zero-redundancy contract must use podcast_slug rather than file"
    );

    let FlowValue::Json(serde_json::Value::String(ep_raw)) =
      &state["episode_yaml_text"].as_ref().expect("episode")["output"]
    else {
      panic!("episode_yaml_text output must be string");
    };
    let ep: serde_yaml::Value = serde_yaml::from_str(ep_raw).expect("valid episode.yaml");
    assert_eq!(ep["id"], 4);
    assert_eq!(ep["duration"], "04:24");
    assert_eq!(ep["date"], "2026-12-26");
    assert_eq!(ep["audio_url"], "audio.mp3");
    assert_eq!(ep["category"], "论文精读");
    assert_eq!(ep["tags"][0], "多智能体");
    assert_eq!(ep["tags"][1], "Agent");
    assert_eq!(ep["link_url"], "/papers/2612.34628");
  }

  /// End-to-end offline execution driving a real stdio JSON-RPC 2.0 mock
  /// SpecDraw MCP server + inline PDF document input:
  /// - `analyze_paper` reads a real local `%PDF-1.7` file via `document_source`
  /// - `draft_specdraw` emits a v1 YAML with a deliberate `TEXT_OVERFLOW` error
  /// - `validate_v1` returns `ok: false, error_count: 1`
  /// - `self_heal_specdraw` runs 1 repair iteration -> `ok: true, error_count: 0, warning_count: 0`
  /// - `render_specdraw` returns both Light and Dark SVGs -> `resvg` validates both
  /// - `arch.specdraw.yaml` and `editorial.yaml` land as `text/yaml` artifacts
  #[tokio::test]
  async fn paper_showcase_runs_pdf_input_and_self_healing_specdraw_mcp_loop() {
    let dir = tempfile::tempdir().expect("tempdir");

    // 1. Minimal valid PDF file to exercise LlmNode's `document_source` path end to end.
    let pdf_path = dir.path().join("paper.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n%%EOF\n").expect("write pdf");

    // 2. Tiny stdio JSON-RPC 2.0 MCP stub speaking the exact `specdraw mcp` protocol.
    let stub_script = dir.path().join("fake_specdraw_mcp.py");
    std::fs::write(
      &stub_script,
      r##"import json, sys

LIGHT_SVG = '<svg xmlns="http://www.w3.org/2000/svg" width="1440" height="940"><rect width="1440" height="940" fill="#ffffff"/></svg>'
DARK_SVG = '<svg xmlns="http://www.w3.org/2000/svg" width="1440" height="940"><rect width="1440" height="940" fill="#0f172a"/></svg>'

for raw in sys.stdin:
  raw = raw.strip()
  if not raw:
    continue
  req = json.loads(raw)
  req_id = req.get("id")
  if req_id is None:
    continue
  method = req.get("method")
  params = req.get("params") or {}
  if method == "initialize":
    resp = {
      "jsonrpc": "2.0",
      "id": req_id,
      "result": {
        "protocolVersion": params.get("protocolVersion", "2024-11-05"),
        "capabilities": {"tools": {"listChanged": False}},
        "serverInfo": {"name": "specdraw-stub", "version": "0.5.0"},
      },
    }
  elif method == "tools/call":
    name = params.get("name")
    args = params.get("arguments") or {}
    if name == "specdraw_schema":
      text = json.dumps({"title": "ArchDiagram", "type": "object", "properties": {"kind": {"const": "arch"}}})
      is_err = False
    elif name == "specdraw_validate":
      src = args.get("source", "")
      if "BROKEN_OVERFLOW" in src:
        text = json.dumps({
          "ok": False,
          "error_count": 1,
          "warning_count": 0,
          "diagnostics": [{
            "code": "TEXT_OVERFLOW",
            "severity": "error",
            "target_id": "n1",
            "message": "Node subtitle overflows width",
            "suggestion": "Shorten subtitle or widen span"
          }],
          "metrics": {"nodes": 2, "edges": 1}
        })
        is_err = True
      else:
        text = json.dumps({
          "ok": True,
          "error_count": 0,
          "warning_count": 0,
          "diagnostics": [],
          "metrics": {"nodes": 2, "edges": 1}
        })
        is_err = False
    elif name == "specdraw_render":
      text = json.dumps({
        "ok": True,
        "outputs": [
          {"theme": "editorial-light", "width": 1440, "height": 940, "svg": LIGHT_SVG, "report": {"ok": True, "error_count": 0, "warning_count": 0}},
          {"theme": "editorial-dark", "width": 1440, "height": 940, "svg": DARK_SVG, "report": {"ok": True, "error_count": 0, "warning_count": 0}}
        ]
      })
      is_err = False
    else:
      text = f"unknown tool {name}"
      is_err = True
    resp = {
      "jsonrpc": "2.0",
      "id": req_id,
      "result": {"content": [{"type": "text", "text": text}], "isError": is_err},
    }
  else:
    resp = {"jsonrpc": "2.0", "id": req_id, "result": {}}
  sys.stdout.write(json.dumps(resp) + "\n")
  sys.stdout.flush()
"##,
    )
    .expect("write stub mcp");

    // 3. Mock LLM registry with `accepts: [text, document]` so LlmNode's inline PDF passes validation.
    let registry = dir.path().join("models.yml");
    std::fs::write(
      &registry,
      "models:\n  mock-model:\n    vendor: mock\n    type: chat\n    accepts: [text, document]\n    supports_multimodal: true\n    model_id: mock-model\nproviders:\n  mock:\n    api_key_env: MOCK_API_KEY\n",
    )
    .expect("registry");

    let analysis = json!({
      "paper_id": "2612.34628",
      "paper_slug": "smat-arch",
      "paper_label": "SMAT (arXiv:2612.34628)",
      "paper_title": "Self-Managing Agent Teams",
      "domain_zh": "多智能体与集体智能",
      "stack_tags": "Multi-Agent · Self-Organizing · KV-Cache Safe",
      "editorial_note_zh": "SMAT 废除中心编排器，通过 8 个通用原语与可变共享看板实现全员等权自组织，在 ProgramBench 超越 Union@16 达 8.36 个百分点且成本低 35.1%。",
      "editorial_note_en": "SMAT removes centralized orchestrators in favor of 8 equal-peer primitives and a mutable shared board, beating Union@16 by +8.36 pp at 35.1% lower cost on ProgramBench.",
      "diagram_title_zh": "SMAT 去中心化等权自管理智能体协作架构",
      "diagram_title_en": "SMAT Decentralized Equal-Peer Self-Managing Agent Architecture",
      "diagram_caption_zh": "轻量 Harness 仅执行 8 个原语，全员通过共享看板原地修订并追加私有上下文保住 KV Cache。",
      "diagram_caption_en": "The thin harness runs 8 primitives while peers curate a mutable board and append search hits to preserve KV cache.",
      "audio_title_zh": "SMAT 深度对话：废除编排器的全员等权智能体团队",
      "audio_title_en": "SMAT Audio Deep Dive: Equal-Peer Self-Managing Agent Teams",
      "podcast_tags": ["多智能体", "Agent"],
      "figure_visual_notes": "Figure 1 compares orchestrator-led hub-and-spoke against equal-peer SMAT over a shared board.",
      "arch_topology_brief": "4 layers: Task/Harness -> Equal-Peer Cluster -> 8 Primitives + Shared Board -> Empirical Outcomes.",
      "concrete_analogy": "An equal-peer special-ops engineering squad sharing one mutable whiteboard with append-only personal notebooks.",
      "engineering_tricks": ["Mutable board edits paired with append-only private context keep KV Cache prefix intact."],
      "key_benchmarks": [
        {
          "metric": "ProgramBench Pass Rate & Cost",
          "value": "+8.36 pp vs Union@16, -35.1% cost",
          "baseline_comparison": "vs Union@16",
          "source_locator": "Table 1"
        }
      ],
      "sober_critique": ["Relies on strong frontier models for autonomous team coordination."],
      "closing_question": "For your next long-horizon engineering workflow, would you hand team orchestration directly to peer models?"
    });

    let draft_v1 = json!({
      "specdraw_yaml": "version: \"0.1\"\nmeta:\n  slug: \"smat-arch\"\n  title: \"SMAT\"\ndiagram:\n  kind: \"arch\"\n  # BROKEN_OVERFLOW triggers 1 repair iteration\n",
      "design_rationale": "Initial draft"
    });

    let repaired_v2 = json!({
      "specdraw_yaml": "version: \"0.1\"\nmeta:\n  slug: \"smat-arch\"\n  title: \"`SMAT` 自管理智能体团队架构\"\ndiagram:\n  kind: \"arch\"\n  layers: []\n",
      "changes_summary": "Shortened node n1 subtitle to eliminate TEXT_OVERFLOW"
    });

    // SAFETY: single async test in this binary, set before initializing mock registry.
    unsafe {
      std::env::set_var("YANSHI_MODELS_CONFIG", &registry);
      std::env::set_var(
        "YANSHI_MOCK_RESPONSES",
        json!([
          analysis.to_string(),
          draft_v1.to_string(),
          repaired_v2.to_string()
        ])
        .to_string(),
      );
    }
    yanshi_llm::Yanshi::init_with_config(registry.to_str().expect("utf-8"))
      .await
      .expect("mock registry");

    let def = parse_workflow_definition(&paper_showcase_yaml()).expect("validates");
    let mut inputs: HashMap<String, FlowValue> = [
      ("pdf_source", json!(pdf_path.to_string_lossy())),
      (
        "specdraw_command",
        json!(["python3", stub_script.to_string_lossy()]),
      ),
      ("include_podcast", json!(false)),
      ("chat_model", json!("mock-model")),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), FlowValue::Json(v)))
    .collect();
    apply_declared_inputs(&def, &mut inputs).expect("defaults");

    let runs = tempfile::TempDir::new().expect("runs dir");
    let state = build_flow_from_definition(&def, None)
      .expect("builds")
      .execute_from_inputs_with_config(
        inputs,
        FlowExecutionConfig::concurrent(4).with_run_base_dir(runs.path()),
      )
      .await
      .expect("runs");

    // Podcast branch (including `episode_yaml`) skipped cleanly when include_podcast == false.
    assert!(matches!(
      state["episode"],
      Err(yanshi_core::error::YanshiError::NodeSkipped)
    ));
    assert!(matches!(
      state["episode_yaml"],
      Err(yanshi_core::error::YanshiError::NodeSkipped)
    ));

    // Self-healing ran exactly 1 repair iteration and converged to 0 error / 0 warn.
    let heal = state["self_heal_specdraw"].as_ref().expect("heal ok");
    assert_eq!(heal["validation_ok"], FlowValue::Json(json!(true)));
    assert_eq!(heal["error_count"], FlowValue::Json(json!(0)));
    assert_eq!(heal["warning_count"], FlowValue::Json(json!(0)));
    assert_eq!(
      heal["iterations_used"],
      FlowValue::Json(json!(1)),
      "unexpected heal state: {heal:?}"
    );
    assert_eq!(heal["exhausted"], FlowValue::Json(json!(false)));

    // Verify all 4 drop-in artifacts were written with expected MIME types & content.
    let FlowValue::File {
      path: light_path,
      mime_type: light_mime,
    } = &state["arch_light_svg"].as_ref().expect("light")["arch_light_svg_output"]
    else {
      panic!("arch_light_svg_output must be a File");
    };
    assert_eq!(light_mime.as_deref(), Some("image/svg+xml"));
    assert!(
      std::fs::read_to_string(light_path)
        .expect("light svg")
        .contains("#ffffff")
    );

    let FlowValue::File {
      path: dark_path,
      mime_type: dark_mime,
    } = &state["arch_dark_svg"].as_ref().expect("dark")["arch_dark_svg_output"]
    else {
      panic!("arch_dark_svg_output must be a File");
    };
    assert_eq!(dark_mime.as_deref(), Some("image/svg+xml"));
    assert!(
      std::fs::read_to_string(dark_path)
        .expect("dark svg")
        .contains("#0f172a")
    );

    let FlowValue::File {
      path: spec_path,
      mime_type: spec_mime,
    } = &state["arch_specdraw_yaml"].as_ref().expect("spec")["arch_specdraw_yaml_output"]
    else {
      panic!("arch_specdraw_yaml_output must be a File");
    };
    assert_eq!(spec_mime.as_deref(), Some("text/yaml"));
    assert_eq!(spec_path.extension().and_then(|s| s.to_str()), Some("yaml"));
    let spec_text = std::fs::read_to_string(spec_path).expect("spec yaml");
    assert!(!spec_text.contains("BROKEN_OVERFLOW"));

    let FlowValue::File {
      path: ed_path,
      mime_type: ed_mime,
    } = &state["editorial_yaml"].as_ref().expect("editorial")["editorial_yaml_output"]
    else {
      panic!("editorial_yaml_output must be a File");
    };
    assert_eq!(ed_mime.as_deref(), Some("text/yaml"));
    let ed_raw = std::fs::read_to_string(ed_path).expect("editorial yaml");
    let ed_parsed: serde_yaml::Value =
      serde_yaml::from_str(&ed_raw).expect("editorial.yaml must be valid YAML");
    assert_eq!(ed_parsed["featured"], serde_yaml::Value::Bool(true));
    assert_eq!(ed_parsed["diagrams"][0]["light"], "arch.light.svg");
    assert_eq!(ed_parsed["diagrams"][0]["dark"], "arch.dark.svg");
    assert_eq!(ed_parsed["diagrams"][0]["spec"], "arch.specdraw.yaml");
    assert!(
      ed_parsed.get("audio").is_none(),
      "audio section omitted when include_podcast=false"
    );

    let FlowValue::Json(value) =
      &state["deliverable"].as_ref().expect("deliverable")["deliverable"]
    else {
      panic!("deliverable must be JSON");
    };
    let deliverable = Deliverable::from_value(value.clone()).expect("matches Deliverable contract");
    assert_eq!(deliverable.kind, DeliverableKind::Report);
    assert_eq!(deliverable.files.len(), 4);
    assert_eq!(deliverable.citations.len(), 1);
    assert_eq!(deliverable.content["specdraw_validation"]["ok"], true);
    assert_eq!(
      deliverable.content["specdraw_validation"]["repair_iterations"],
      1
    );
  }
}
