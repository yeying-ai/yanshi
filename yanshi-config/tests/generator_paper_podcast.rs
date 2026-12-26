//! AK2: `examples/generators/paper_podcast.yml` strict validation + end-to-end
//! mock execution covering the 3-stage outline -> dialogue -> sanitizer
//! pipeline, whole-act multi-speaker TTS dispatch, and `render_audio` mastering.

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::json;
use yanshi_config::config::schema::{
  UnknownParameterMode, WorkflowValidationOptions, validate_flow_definition_with_options,
};
use yanshi_config::content::{Deliverable, DeliverableKind};
use yanshi_config::executor::{
  apply_declared_inputs, build_flow_from_definition, parse_workflow_definition,
};
use yanshi_core::{FlowExecutionConfig, FlowExt, value::FlowValue};

fn paper_podcast_yaml() -> String {
  let path =
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../examples/generators/paper_podcast.yml");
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
fn paper_podcast_template_validates_strictly_and_builds_flow() {
  let raw = paper_podcast_yaml();
  let def = parse_workflow_definition(&raw).expect("paper_podcast.yml parses");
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
    defaults["tts_model"],
    FlowValue::Json(json!("gemini-3.8-flash-tts"))
  );
  assert_eq!(defaults["host_voice"], FlowValue::Json(json!("Aoede")));
  assert_eq!(defaults["guest_voice"], FlowValue::Json(json!("Charon")));
  assert_eq!(defaults["bitrate"], FlowValue::Json(json!("96k")));
  assert_eq!(defaults["channels"], FlowValue::Json(json!(1)));

  let outline = def
    .nodes
    .iter()
    .find(|n| n.id == "outline")
    .expect("outline node");
  let outline_schema = serde_json::to_value(
    outline
      .parameters
      .get("json_schema")
      .expect("outline json_schema"),
  )
  .expect("outline schema as JSON");
  let required = outline_schema["required"]
    .as_array()
    .expect("outline required array");
  assert!(required.iter().any(|v| v == "engineering_tricks"));
  assert!(required.iter().any(|v| v == "closing_question"));
  let prop_count = count_schema_properties(&outline_schema);
  assert!(
    prop_count <= 30,
    "outline schema property count {prop_count} approaches Gemini structured-output limits"
  );

  build_flow_from_definition(&def, Some("mock-model")).expect("flow builds");
}

#[tokio::test]
async fn paper_podcast_act_payloads_emit_real_newlines_for_multispeaker_tts() {
  let mut def = parse_workflow_definition(&paper_podcast_yaml()).expect("parses");
  let mut act_payloads = def
    .nodes
    .into_iter()
    .find(|n| n.id == "act_payloads")
    .expect("act_payloads node exists");
  act_payloads.dependencies.clear();
  act_payloads.input_mapping.clear();
  def.nodes = vec![act_payloads];

  let final_script = json!({
    "episode_title": "SMAT 深度对话",
    "editor_notes": [],
    "acts": [
      {
        "act_number": 1,
        "act_title": "开场",
        "vocal_direction": "两位资深工程师轻松自然的技术对谈",
        "turns": [
          {"speaker": "Host", "text": "如果你最近在写多智能体，\n第一步大概率还是画编排器。"},
          {"speaker": "Guest", "text": "SMAT 直接把中心编排器废了。"},
          {"speaker": "Host", "text": "连主管都没了，怎么保住 KV Cache？"},
          {"speaker": "Guest", "text": "靠八个通用原语和只追加不改写历史的共享看板。"}
        ]
      }
    ]
  });

  let mut inputs: HashMap<String, FlowValue> =
    [("final_script".to_string(), FlowValue::Json(final_script))]
      .into_iter()
      .collect();
  apply_declared_inputs(&def, &mut inputs).expect("defaults");

  let runs = tempfile::TempDir::new().expect("tempdir");
  let state = build_flow_from_definition(&def, Some("mock-model"))
    .expect("builds")
    .execute_from_inputs_with_config(
      inputs,
      FlowExecutionConfig::serial().with_run_base_dir(runs.path()),
    )
    .await
    .expect("runs");

  let FlowValue::Json(items) = &state["act_payloads"].as_ref().expect("act_payloads")["items"]
  else {
    panic!("items must be JSON");
  };
  let items = items.as_array().expect("items array");
  assert_eq!(items.len(), 1);
  let script = items[0]["script"].as_str().expect("script string");
  assert!(
    !script.contains(r"\n"),
    "act script must contain real 0x0A newlines, not literal \\n: {script:?}"
  );
  let lines: Vec<&str> = script.lines().collect();
  assert_eq!(
    lines.len(),
    4,
    "expected 4 speaker-attributed lines: {script:?}"
  );
  assert_eq!(
    lines[0],
    "Host: 如果你最近在写多智能体， 第一步大概率还是画编排器。"
  );
  assert!(lines[1].starts_with("Guest: "));
  assert!(lines[2].starts_with("Host: "));
  assert!(lines[3].starts_with("Guest: "));
  assert_eq!(
    items[0]["speakers"],
    json!([
      {"speaker": "Host", "voice": "Aoede"},
      {"speaker": "Guest", "voice": "Charon"}
    ])
  );
}

#[tokio::test]
#[ignore = "needs ffmpeg"]
async fn paper_podcast_runs_three_stage_script_and_whole_act_multi_speaker_tts() {
  let dir = std::env::temp_dir().join(format!("yanshi-gen-paper-podcast-{}", std::process::id()));
  std::fs::create_dir_all(&dir).expect("dir");
  let registry = dir.join("models.yml");
  std::fs::write(
    &registry,
    "models:\n  mock-model:\n    vendor: mock\n    type: text\n    model_id: mock-model\n  mock-tts:\n    vendor: mock\n    type: tts\n    model_id: mock-tts\nproviders:\n  mock:\n    api_key_env: MOCK_API_KEY\n",
  )
  .expect("registry");

  let outline = json!({
    "episode_title": "SMAT 深度对话：废除中心编排器的全员等权智能体团队",
    "paper_label": "SMAT (arXiv:2612.34628)",
    "counterintuitive_hook": "过去搭多智能体第一步都是画中心编排器，SMAT 直接把主管废了，成本反降三成多。",
    "old_paradigm_pain": "中心编排器反复改写提示词会打断 KV Cache 前缀，造成大量重复预填充开销。",
    "concrete_analogy": "像一支没有项目经理但共享白板的特种工程小队，靠八条极简规则自主认领任务。",
    "key_mechanism_steps": [
      "四个团队结构原语让任意成员可招募、退休、等待或唤醒队友",
      "四个共享看板原语支持原地修订声明，检索结果追加到私有上下文末尾以保住 KV Cache"
    ],
    "engineering_tricks": [
      "看板条目原地编辑但成员上下文严格只追加，让长程任务的 KV Cache 前缀几乎不被失效"
    ],
    "cited_benchmarks": [
      {
        "metric": "ProgramBench 通过率与成本",
        "value": "高于 Union@16 8.36 个百分点，成本低 35.1%",
        "baseline_comparison": "vs Union@16",
        "source_locator": "Table 1"
      }
    ],
    "sober_critique": [
      "高度依赖底层基础模型的长程自主协作能力，小模型容易空转"
    ],
    "closing_question": "如果你现在负责一个长程工程任务，你敢把组织权直接交给模型吗？",
    "act_plan": [
      {
        "act_number": 1,
        "heading": "废除主管的反直觉开局",
        "dramatic_goal": "抛出中心编排器破坏 KV Cache 的隐形痛点",
        "key_points": ["反直觉钩子", "旧范式痛点"]
      },
      {
        "act_number": 2,
        "heading": "八原语与硬核数据验真",
        "dramatic_goal": "用共享白板类比拆解机制并落地基准数据与边界",
        "key_points": ["八个原语", "ProgramBench 指标", "边界反思"]
      }
    ]
  });

  let draft = json!({
    "episode_title": "SMAT 深度对话：废除中心编排器的全员等权智能体团队",
    "acts": [
      {
        "act_number": 1,
        "act_title": "废除主管的反直觉开局",
        "vocal_direction": "开场悬念感强、轻松自然的中文科技播客聊天氛围",
        "turns": [
          {"speaker": "Host", "text": "大家好欢迎收听，SMAT 把中心编排器直接废了，真不会乱套吗？"},
          {"speaker": "Guest", "text": "他们发现编排器每次派活都会打断 **KV Cache** 前缀 [1]。"},
          {"speaker": "Host", "text": "那靠什么协同？"},
          {"speaker": "Guest", "text": "靠八个通用原语和一块可变共享看板。"}
        ]
      },
      {
        "act_number": 2,
        "act_title": "硬核数据与冷静反思",
        "vocal_direction": "节奏稳健清晰、尾声克制有余味",
        "turns": [
          {"speaker": "Host", "text": "实际数据站得住脚吗？"},
          {"speaker": "Guest", "text": "在 ProgramBench 上比 Union@16 高出 +8.36 pp，成本低 35.1%。"},
          {"speaker": "Host", "text": "听起来很强，边界在哪？"},
          {"speaker": "Guest", "text": "它强依赖底座模型的规划稳定性，小模型下容易反复拉人空转。"}
        ]
      }
    ]
  });

  let polished = json!({
    "episode_title": "SMAT 深度对话：废除中心编排器的全员等权智能体团队",
    "editor_notes": [
      "删去开场“大家好欢迎收听”广播套话",
      "清除 Markdown 粗体、引用号 [1]，并将 +8.36 pp / 35.1% 转为自然口语"
    ],
    "acts": [
      {
        "act_number": 1,
        "act_title": "废除主管的反直觉开局",
        "vocal_direction": "开场悬念感强、轻松自然的中文科技播客聊天氛围",
        "turns": [
          {"speaker": "Host", "text": "过去搭多智能体第一步几乎都是画个中心编排器，可 SMAT 直接把主管给废了，这真不会乱成一锅粥吗？"},
          {"speaker": "Guest", "text": "恰恰相反，他们测出来中心编排器才是隐形瓶颈，每次派活改提示词，底层 KV Cache 前缀就被打断了。"},
          {"speaker": "Host", "text": "连主管都没了，那大家靠什么对齐进度？"},
          {"speaker": "Guest", "text": "只靠八个通用原语和一块全员可读写的共享看板。"}
        ]
      },
      {
        "act_number": 2,
        "act_title": "硬核数据与冷静反思",
        "vocal_direction": "节奏稳健清晰、尾声克制有余味",
        "turns": [
          {"speaker": "Host", "text": "理念很极客，实际跑出来的硬指标到底站不站得住脚？"},
          {"speaker": "Guest", "text": "在 ProgramBench 上，这套全员等权的团队比 Union 16 高出八点三六个百分点，总成本还降了百分之三十五点一。"},
          {"speaker": "Host", "text": "省钱又更强，那生产落地最大的隐患是什么？"},
          {"speaker": "Guest", "text": "把组织权交给一线模型，对底座规划稳定性要求极高，换成弱模型很容易盲目扩编空转。"}
        ]
      }
    ]
  });

  // SAFETY: single test in this binary, set before initializing the mock registry.
  unsafe {
    std::env::set_var("YANSHI_MODELS_CONFIG", &registry);
    std::env::set_var(
      "YANSHI_MOCK_RESPONSES",
      json!([outline.to_string(), draft.to_string(), polished.to_string()]).to_string(),
    );
  }
  yanshi_llm::Yanshi::init_with_config(registry.to_str().expect("utf-8"))
    .await
    .expect("mock registry");

  let def = parse_workflow_definition(&paper_podcast_yaml()).expect("validates");
  let mut inputs: HashMap<String, FlowValue> = [
    (
      "text",
      json!("SMAT replaces centralized orchestrators with 8 equal-peer primitives and a mutable shared board, beating Union@16 by +8.36 pp at 35.1% lower cost on ProgramBench."),
    ),
    ("acts", json!(2)),
    ("chat_model", json!("mock-model")),
    ("tts_model", json!("mock-tts")),
  ]
  .into_iter()
  .map(|(k, v)| (k.to_string(), FlowValue::Json(v)))
  .collect();
  apply_declared_inputs(&def, &mut inputs).expect("defaults");

  let runs = tempfile::TempDir::new().expect("tempdir");
  let state = build_flow_from_definition(&def, Some("mock-model"))
    .expect("builds")
    .execute_from_inputs_with_config(
      inputs,
      FlowExecutionConfig::serial().with_run_base_dir(runs.path()),
    )
    .await
    .expect("runs");

  assert!(
    matches!(
      state["fetch_arxiv"],
      Err(yanshi_core::error::YanshiError::NodeSkipped)
    ),
    "empty arxiv_url must skip fetch_arxiv"
  );
  assert!(
    matches!(
      state["extract_pdf"],
      Err(yanshi_core::error::YanshiError::NodeSkipped)
    ),
    "empty source must skip pdf_extract"
  );

  // Verify `act_payloads` emitted real newlines so Gemini 3.8+ TTS splits
  // every turn into alternating `speechMetadata` parts rather than collapsing
  // the entire act onto one speaker.
  let FlowValue::Json(act_items) = &state["act_payloads"].as_ref().expect("act_payloads")["items"]
  else {
    panic!("act_payloads.items must be JSON");
  };
  let act_items = act_items.as_array().expect("items array");
  assert_eq!(act_items.len(), 2);
  for item in act_items {
    let script = item["script"].as_str().expect("script string");
    assert!(
      !script.contains(r"\n"),
      "act script must not contain literal \\n: {script:?}"
    );
    assert_eq!(
      script.lines().count(),
      4,
      "each mock act must split into 4 lines: {script:?}"
    );
  }

  // Two acts -> exactly 2 whole-act multi-speaker TTS calls (not 8 per-line calls).
  let voiced = match &state["voice_acts"].as_ref().expect("map")["results_summary"] {
    FlowValue::Json(summary) => summary.clone(),
    other => panic!("unexpected voice_acts summary: {other:?}"),
  };
  assert_eq!(voiced["ok"], 2, "expected 2 whole-act TTS calls: {voiced}");

  let FlowValue::File { path, mime_type } =
    &state["episode"].as_ref().expect("episode")["episode_output"]
  else {
    panic!("episode_output must be a File");
  };
  assert_eq!(mime_type.as_deref(), Some("audio/mpeg"));
  let bytes = std::fs::read(path).expect("mp3 bytes");
  assert!(
    bytes.starts_with(b"ID3") || bytes.first() == Some(&0xFF),
    "expected valid MP3 stream"
  );

  let FlowValue::Json(value) = &state["deliverable"].as_ref().expect("deliverable")["deliverable"]
  else {
    panic!("deliverable must be JSON");
  };
  let deliverable = Deliverable::from_value(value.clone()).expect("matches Deliverable contract");
  assert_eq!(deliverable.kind, DeliverableKind::AudioOverview);
  assert_eq!(deliverable.files[0].mime_type, "audio/mpeg");
  assert!(
    deliverable.content["duration"]
      .as_str()
      .is_some_and(|d| d.contains(':')),
    "expected MM:SS duration in deliverable content: {}",
    deliverable.content
  );
  assert_eq!(
    deliverable.content["acts"].as_array().map(Vec::len),
    Some(2)
  );
  assert_eq!(
    deliverable.content["script"].as_array().map(Vec::len),
    Some(8)
  );
  assert_eq!(deliverable.citations.len(), 1);
  assert_eq!(deliverable.citations[0].source_id, "text");
}
