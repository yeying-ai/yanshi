//! Pure-Rust interactive layered SVG + HTML DAG Canvas replacing `@xyflow/react`.
//!
//! Features:
//! - Deterministic left-to-right topological column layout with vertical centering.
//! - Free-drag node cards with live-updating cubic-Bezier SVG edges, edge labels,
//!   arrowheads, and click-to-select + disconnect.
//! - Smooth canvas pan (background drag + two-finger trackpad / wheel scroll),
//!   cursor-anchored zoom (pinch / Ctrl+wheel / +/- / Reset), and interactive
//!   bottom-right MiniMap with live viewport frame.
//! - Editable mode: click-to-connect source→target ports, 27-item categorized node
//!   palette with auto-chain option, and node deletion.

use std::collections::{HashMap, HashSet};

use dioxus::html::geometry::WheelDelta;
use dioxus::html::input_data::MouseButton;
use dioxus::prelude::*;
use dioxus_shadcn::{Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Checkbox};

use crate::studio_api::{NodeRuntimeTelemetry, StudioNodeRunStatus, format_usd_badge};
use crate::studio_yaml::{
  InspectedEdge, InspectedEdgeKind, InspectedNode, NODE_PALETTE_CATEGORIES, node_palette,
};

const COL_WIDTH: f64 = 344.0;
const ROW_HEIGHT: f64 = 164.0;
const NODE_W: f64 = 248.0;
const NODE_H: f64 = 112.0;
const WORLD_PAD: f64 = 64.0;
const ZOOM_MIN: f64 = 0.30;
const ZOOM_MAX: f64 = 2.00;
const INIT_PAN_X: f64 = 24.0;
const INIT_PAN_Y: f64 = 76.0;
const DRAG_THRESHOLD_PX: f64 = 4.0;

#[derive(Clone, Debug, PartialEq)]
struct NodeDragState {
  node_id: String,
  start_client_x: f64,
  start_client_y: f64,
  start_offset_x: f64,
  start_offset_y: f64,
  moved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct CanvasDragState {
  start_client_x: f64,
  start_client_y: f64,
  start_pan_x: f64,
  start_pan_y: f64,
  moved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct CanvasViewportRect {
  left: f64,
  top: f64,
  width: f64,
  height: f64,
}

impl Default for CanvasViewportRect {
  fn default() -> Self {
    Self {
      left: 0.0,
      top: 0.0,
      width: 760.0,
      height: 560.0,
    }
  }
}

fn wheel_delta_px(delta: WheelDelta) -> (f64, f64) {
  match delta {
    WheelDelta::Pixels(v) => (v.x, v.y),
    WheelDelta::Lines(v) => (v.x * 24.0, v.y * 24.0),
    WheelDelta::Pages(v) => (v.x * 240.0, v.y * 240.0),
  }
}

fn apply_zoom_around(
  old_zoom: f64,
  new_zoom: f64,
  pan_x: f64,
  pan_y: f64,
  anchor_x: f64,
  anchor_y: f64,
) -> (f64, f64) {
  let ratio = new_zoom / old_zoom.max(0.01);
  (
    anchor_x - (anchor_x - pan_x) * ratio,
    anchor_y - (anchor_y - pan_y) * ratio,
  )
}

fn center_viewport_on_node(
  node_x: f64,
  node_y: f64,
  zoom: f64,
  viewport_w: f64,
  viewport_h: f64,
) -> (f64, f64) {
  (
    viewport_w / 2.0 - (node_x + NODE_W / 2.0) * zoom,
    viewport_h / 2.0 - (node_y + NODE_H / 2.0) * zoom,
  )
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct WorldBounds {
  x: f64,
  y: f64,
  width: f64,
  height: f64,
}

fn apply_node_offsets(
  base_positions: &HashMap<String, (f64, f64)>,
  offsets: &HashMap<String, (f64, f64)>,
) -> (HashMap<String, (f64, f64)>, WorldBounds) {
  let mut resolved = HashMap::with_capacity(base_positions.len());
  let mut min_x = f64::INFINITY;
  let mut min_y = f64::INFINITY;
  let mut max_x = f64::NEG_INFINITY;
  let mut max_y = f64::NEG_INFINITY;

  for (id, &(bx, by)) in base_positions {
    let (ox, oy) = offsets.get(id).copied().unwrap_or((0.0, 0.0));
    let x = bx + ox;
    let y = by + oy;
    resolved.insert(id.clone(), (x, y));
    min_x = min_x.min(x);
    min_y = min_y.min(y);
    max_x = max_x.max(x + NODE_W);
    max_y = max_y.max(y + NODE_H);
  }

  if !min_x.is_finite() {
    return (
      resolved,
      WorldBounds {
        x: 0.0,
        y: 0.0,
        width: WORLD_PAD * 2.0 + NODE_W,
        height: WORLD_PAD * 2.0 + NODE_H,
      },
    );
  }
  let vb_x = (min_x - WORLD_PAD).min(0.0);
  let vb_y = (min_y - WORLD_PAD).min(0.0);
  let vb_w = ((max_x + WORLD_PAD) - vb_x).max(WORLD_PAD * 2.0 + NODE_W);
  let vb_h = ((max_y + WORLD_PAD) - vb_y).max(WORLD_PAD * 2.0 + NODE_H);
  (
    resolved,
    WorldBounds {
      x: vb_x,
      y: vb_y,
      width: vb_w,
      height: vb_h,
    },
  )
}

struct NodePaletteStyle {
  label_suffix: &'static str,
  accent: &'static str,
  tint: &'static str,
}

fn node_type_style(node_type: &str) -> NodePaletteStyle {
  let n = node_type.to_ascii_lowercase();
  if n == "llm" || n.contains("agent") {
    return NodePaletteStyle {
      label_suffix: "",
      accent: "#6d4aff",
      tint: "#f3effe",
    };
  }
  if n == "render_slides" || n == "render_study" {
    return NodePaletteStyle {
      label_suffix: "",
      accent: "#0b7a8f",
      tint: "#e8f7fa",
    };
  }
  if n == "tts" || n == "render_audio" || n == "asr" {
    return NodePaletteStyle {
      label_suffix: "",
      accent: "#0d8a6a",
      tint: "#e7f8f2",
    };
  }
  if n == "map" || n == "while" {
    return NodePaletteStyle {
      label_suffix: " 并发子流",
      accent: "#0f766e",
      tint: "#ecfdf5",
    };
  }
  if n == "render_video" || n == "text_to_video" {
    return NodePaletteStyle {
      label_suffix: "",
      accent: "#c84b24",
      tint: "#fff1ec",
    };
  }
  if matches!(
    n.as_str(),
    "illustration" | "text_to_image" | "image_gen" | "image_edit"
  ) {
    return NodePaletteStyle {
      label_suffix: "",
      accent: "#be185d",
      tint: "#fdf2f8",
    };
  }
  if matches!(
    n.as_str(),
    "render_document"
      | "render_markdown"
      | "render_mindmap"
      | "render_table"
      | "render_svg"
      | "figure"
      | "markmap"
  ) {
    return NodePaletteStyle {
      label_suffix: "",
      accent: "#3b5bdb",
      tint: "#edf2ff",
    };
  }
  if matches!(
    n.as_str(),
    "web_search" | "repo_snapshot" | "pdf_extract" | "video_ingest" | "arxiv"
  ) {
    return NodePaletteStyle {
      label_suffix: "",
      accent: "#b45309",
      tint: "#fef3c7",
    };
  }
  NodePaletteStyle {
    label_suffix: "",
    accent: "#475569",
    tint: "#f1f5f9",
  }
}

fn status_ring_class(status: StudioNodeRunStatus, is_selected: bool) -> &'static str {
  if is_selected {
    return "border-primary ring-2 ring-primary/35 shadow-md";
  }
  match status {
    StudioNodeRunStatus::Running => "border-blue-500 ring-2 ring-blue-500/25 shadow-sm",
    StudioNodeRunStatus::PausedBefore | StudioNodeRunStatus::PausedAfter => {
      "border-amber-500 ring-2 ring-amber-500/30 shadow-sm"
    }
    StudioNodeRunStatus::Succeeded => "border-emerald-500/80",
    StudioNodeRunStatus::Failed => "border-destructive ring-2 ring-destructive/25",
    StudioNodeRunStatus::Skipped => "border-muted-foreground/40 opacity-80",
    StudioNodeRunStatus::Idle => "border-border hover:border-foreground/30",
  }
}

fn status_badge_class(status: StudioNodeRunStatus) -> &'static str {
  match status {
    StudioNodeRunStatus::Running => "text-blue-600 dark:text-blue-400 font-semibold",
    StudioNodeRunStatus::PausedBefore | StudioNodeRunStatus::PausedAfter => {
      "text-amber-600 dark:text-amber-400 font-semibold"
    }
    StudioNodeRunStatus::Succeeded => "text-emerald-600 dark:text-emerald-400 font-medium",
    StudioNodeRunStatus::Failed => "text-destructive font-semibold",
    StudioNodeRunStatus::Skipped => "text-muted-foreground",
    StudioNodeRunStatus::Idle => "text-muted-foreground",
  }
}

fn minimap_node_fill(status: StudioNodeRunStatus) -> &'static str {
  match status {
    StudioNodeRunStatus::PausedBefore | StudioNodeRunStatus::PausedAfter => "#f59e0b",
    StudioNodeRunStatus::Running => "#2563eb",
    StudioNodeRunStatus::Succeeded => "#10b981",
    StudioNodeRunStatus::Failed => "#ef4444",
    StudioNodeRunStatus::Skipped => "#94a3b8",
    StudioNodeRunStatus::Idle => "#94a3b8",
  }
}

/// Computes deterministic `(x, y)` coordinates per node plus total world `(w, h)`.
pub fn compute_dag_layout(
  nodes: &[InspectedNode],
  levels: &[Vec<String>],
) -> (HashMap<String, (f64, f64)>, f64, f64) {
  let max_rows = levels.iter().map(Vec::len).max().unwrap_or(1).max(1);
  let max_span_h = (max_rows.saturating_sub(1)) as f64 * ROW_HEIGHT;
  let mut positions: HashMap<String, (f64, f64)> = HashMap::new();

  for (col_idx, col_ids) in levels.iter().enumerate() {
    let col_span_h = (col_ids.len().saturating_sub(1)) as f64 * ROW_HEIGHT;
    let offset_y = (max_span_h - col_span_h) / 2.0 + WORLD_PAD;
    for (row_idx, id) in col_ids.iter().enumerate() {
      positions.insert(
        id.clone(),
        (
          col_idx as f64 * COL_WIDTH + WORLD_PAD,
          offset_y + row_idx as f64 * ROW_HEIGHT,
        ),
      );
    }
  }

  for (fallback_idx, node) in nodes.iter().enumerate() {
    positions.entry(node.id.clone()).or_insert_with(|| {
      (
        (fallback_idx % 4) as f64 * COL_WIDTH + WORLD_PAD,
        (fallback_idx / 4) as f64 * ROW_HEIGHT + WORLD_PAD,
      )
    });
  }

  let mut max_x = WORLD_PAD * 2.0 + NODE_W;
  let mut max_y = WORLD_PAD * 2.0 + NODE_H;
  for &(x, y) in positions.values() {
    max_x = max_x.max(x + NODE_W + WORLD_PAD * 1.5);
    max_y = max_y.max(y + NODE_H + WORLD_PAD * 1.5);
  }
  (positions, max_x, max_y)
}

#[component]
pub fn WorkflowGraphCanvas(
  nodes: Vec<InspectedNode>,
  edges: Vec<InspectedEdge>,
  levels: Vec<Vec<String>>,
  execution_order: Vec<String>,
  telemetry_by_node: HashMap<String, NodeRuntimeTelemetry>,
  breakpoints: Vec<String>,
  selected_node_id: Option<String>,
  #[props(default)] editable: bool,
  on_select_node: EventHandler<String>,
  #[props(default)] on_toggle_breakpoint: Option<EventHandler<String>>,
  #[props(default)] on_add_node: Option<EventHandler<(String, Option<String>)>>,
  #[props(default)] on_connect_nodes: Option<EventHandler<(String, String)>>,
  #[props(default)] on_disconnect_edge: Option<EventHandler<(String, String)>>,
  #[props(default)] on_delete_node: Option<EventHandler<String>>,
) -> Element {
  let mut palette_open = use_signal(|| false);
  let mut help_open = use_signal(|| false);
  let mut palette_category = use_signal(|| NODE_PALETTE_CATEGORIES[0].to_string());
  let mut chain_after_selected = use_signal(|| true);
  let mut selected_edge = use_signal(|| None::<(String, String)>);
  let mut connecting_from = use_signal(|| None::<String>);

  // Viewport transform: pan (px) + zoom scale (auto-scaled so 3-4 column DAGs fit cleanly).
  let init_zoom = if levels.len() >= 4 {
    0.65_f64
  } else if levels.len() >= 3 {
    0.72_f64
  } else {
    0.90_f64
  };
  let mut zoom = use_signal(move || init_zoom);
  let mut pan_x = use_signal(|| INIT_PAN_X);
  let mut pan_y = use_signal(|| INIT_PAN_Y);
  let mut canvas_drag = use_signal(|| None::<CanvasDragState>);
  let mut node_drag = use_signal(|| None::<NodeDragState>);
  let mut node_offsets = use_signal(HashMap::<String, (f64, f64)>::new);
  let mut suppress_next_click = use_signal(|| false);
  let mut canvas_el = use_signal(|| None::<std::rc::Rc<MountedData>>);
  let mut viewport_rect = use_signal(CanvasViewportRect::default);

  if nodes.is_empty() {
    return rsx! {
      div {
        class: "h-full flex flex-col items-center justify-center gap-3 p-6 text-center text-sm text-muted-foreground",
        "data-testid": "workflow-graph-canvas-empty",
        p { "当前 YAML 尚未解析出节点，请在左侧选择预设模板、修复语法错误，或直接添加首个节点。" }
        if editable {
          if let Some(add_cb) = on_add_node {
            div { class: "flex items-center gap-2",
              Button {
                variant: ButtonVariant::Primary,
                size: ButtonSize::Sm,
                onclick: move |_| add_cb.call(("llm".to_string(), None)),
                "+ 添加 LLM 节点起步"
              }
              Button {
                variant: ButtonVariant::Secondary,
                size: ButtonSize::Sm,
                onclick: move |_| add_cb.call(("template".to_string(), None)),
                "+ 添加 Template 节点起步"
              }
            }
          }
        }
      }
    };
  }

  let bp_set: HashSet<&str> = breakpoints.iter().map(String::as_str).collect();
  let order_map: HashMap<&str, usize> = execution_order
    .iter()
    .enumerate()
    .map(|(i, id)| (id.as_str(), i))
    .collect();

  let (base_positions, world_w, world_h) = compute_dag_layout(&nodes, &levels);
  let cur_offsets = node_offsets();
  let (positions, bounds) = apply_node_offsets(&base_positions, &cur_offsets);
  let (vb_x, vb_y, vb_w, vb_h) = (bounds.x, bounds.y, bounds.width, bounds.height);
  let has_custom_offsets = base_positions.keys().any(|id| {
    cur_offsets
      .get(id)
      .is_some_and(|&(ox, oy)| ox.abs() > 0.5 || oy.abs() > 0.5)
  });
  let palette_items: Vec<_> = node_palette()
    .into_iter()
    .filter(|item| item.category == palette_category())
    .collect();

  let cur_zoom = zoom();
  let cur_pan_x = pan_x();
  let cur_pan_y = pan_y();
  let zoom_pct = (cur_zoom * 100.0).round() as i32;
  let cur_selected_edge = selected_edge();
  let cur_connecting = connecting_from();
  let active_drag_node_id = node_drag().map(|d| d.node_id);
  let is_grabbing = canvas_drag().is_some() || active_drag_node_id.is_some();
  let canvas_cursor = if is_grabbing {
    "cursor-grabbing"
  } else {
    "cursor-grab"
  };
  let grid_step = (20.0 * cur_zoom).clamp(10.0, 40.0);
  let canvas_bg_style = format!(
    "background-image: radial-gradient(circle, rgba(148,163,184,0.38) 1.1px, transparent 1.1px); \
     background-size: {grid_step:.1}px {grid_step:.1}px; \
     background-position: {cur_pan_x:.1}px {cur_pan_y:.1}px;"
  );

  let refresh_viewport_rect = move || {
    if let Some(el) = canvas_el.peek().clone() {
      spawn(async move {
        if let Ok(rect) = el.get_client_rect().await
          && rect.size.width > 10.0
          && rect.size.height > 10.0
        {
          viewport_rect.set(CanvasViewportRect {
            left: rect.origin.x,
            top: rect.origin.y,
            width: rect.size.width,
            height: rect.size.height,
          });
        }
      });
    }
  };

  let cur_vp = viewport_rect();
  let mm_vp_x = -cur_pan_x / cur_zoom.max(0.01);
  let mm_vp_y = -cur_pan_y / cur_zoom.max(0.01);
  let mm_vp_w = cur_vp.width / cur_zoom.max(0.01);
  let mm_vp_h = cur_vp.height / cur_zoom.max(0.01);

  rsx! {
    div {
      class: "relative h-full w-full overflow-clip bg-muted/20 select-none {canvas_cursor}",
      style: "{canvas_bg_style}",
      "data-testid": "workflow-graph-canvas",
      onmounted: move |ev: MountedEvent| {
        let el = ev.data();
        canvas_el.set(Some(el.clone()));
        spawn(async move {
          if let Ok(rect) = el.get_client_rect().await
            && rect.size.width > 10.0
            && rect.size.height > 10.0
          {
            viewport_rect.set(CanvasViewportRect {
              left: rect.origin.x,
              top: rect.origin.y,
              width: rect.size.width,
              height: rect.size.height,
            });
          }
        });
      },
      onmouseenter: move |_| refresh_viewport_rect(),
      onmousedown: move |ev: MouseEvent| {
        if !ev
          .trigger_button()
          .is_none_or(|b| matches!(b, MouseButton::Primary | MouseButton::Auxiliary))
        {
          return;
        }
        // Start panning when dragging on canvas background
        let coords = ev.client_coordinates();
        canvas_drag.set(Some(CanvasDragState {
          start_client_x: coords.x,
          start_client_y: coords.y,
          start_pan_x: pan_x(),
          start_pan_y: pan_y(),
          moved: false,
        }));
      },
      onmousemove: move |ev: MouseEvent| {
        let coords = ev.client_coordinates();
        let cur_node_drag = node_drag.peek().clone();
        if let Some(mut drag) = cur_node_drag {
          let dx_screen = coords.x - drag.start_client_x;
          let dy_screen = coords.y - drag.start_client_y;
          if !drag.moved && dx_screen.hypot(dy_screen) >= DRAG_THRESHOLD_PX {
            drag.moved = true;
          }
          if drag.moved {
            let z = zoom().max(0.1);
            node_offsets.write().insert(
              drag.node_id.clone(),
              (drag.start_offset_x + dx_screen / z, drag.start_offset_y + dy_screen / z),
            );
            node_drag.set(Some(drag));
          }
          return;
        }
        let cur_canvas_drag = *canvas_drag.peek();
        if let Some(mut drag) = cur_canvas_drag {
          let dx = coords.x - drag.start_client_x;
          let dy = coords.y - drag.start_client_y;
          if !drag.moved && dx.hypot(dy) >= DRAG_THRESHOLD_PX {
            drag.moved = true;
          }
          pan_x.set(drag.start_pan_x + dx);
          pan_y.set(drag.start_pan_y + dy);
          canvas_drag.set(Some(drag));
        }
      },
      onmouseup: move |_| {
        if let Some(drag) = node_drag.take()
          && drag.moved
        {
          suppress_next_click.set(true);
        }
        if let Some(drag) = canvas_drag.take()
          && drag.moved
        {
          suppress_next_click.set(true);
        }
      },
      onmouseleave: move |_| {
        node_drag.set(None);
        canvas_drag.set(None);
      },
      onwheel: move |ev: WheelEvent| {
        ev.prevent_default();
        let (dx, dy) = wheel_delta_px(ev.delta());
        let mods = ev.modifiers();
        if mods.ctrl() || mods.meta() {
          let old_z = zoom();
          let factor = (-dy * 0.004).exp().clamp(0.82, 1.22);
          let new_z = (old_z * factor).clamp(ZOOM_MIN, ZOOM_MAX);
          let vp = viewport_rect();
          let coords = ev.client_coordinates();
          let anchor_x = if vp.width > 10.0 {
            (coords.x - vp.left).clamp(0.0, vp.width)
          } else {
            vp.width / 2.0
          };
          let anchor_y = if vp.height > 10.0 {
            (coords.y - vp.top).clamp(0.0, vp.height)
          } else {
            vp.height / 2.0
          };
          let (nx, ny) = apply_zoom_around(old_z, new_z, pan_x(), pan_y(), anchor_x, anchor_y);
          zoom.set(new_z);
          pan_x.set(nx);
          pan_y.set(ny);
        } else {
          pan_x.set(pan_x() - dx);
          pan_y.set(pan_y() - dy);
        }
      },
      onclick: move |_| {
        if suppress_next_click() {
          suppress_next_click.set(false);
          return;
        }
        selected_edge.set(None);
        if connecting_from.peek().is_some() {
          connecting_from.set(None);
        }
      },

      // Contextual connection mode banner (only shown while actively connecting two ports)
      if let Some(src) = cur_connecting.clone() {
        div {
          class: "absolute top-2.5 left-1/2 -translate-x-1/2 z-20 flex items-center gap-2 rounded-full border border-primary/40 bg-card/95 backdrop-blur px-3 py-1 text-xs text-foreground shadow-sm cursor-default",
          onmousedown: move |ev| ev.stop_propagation(),
          onwheel: move |ev| ev.stop_propagation(),
          onclick: move |ev| ev.stop_propagation(),
          Badge { variant: BadgeVariant::Default, class: "text-[11px]".to_string(),
            "正在从 #{src} 连线：请点击目标节点左端口（点空白取消）"
          }
        }
      }

      // Top-right visual DAG builder controls (editable mode)
      if editable {
        div {
          class: "absolute top-2.5 right-2.5 z-20 flex flex-col items-end gap-2 cursor-default",
          onmousedown: move |ev| ev.stop_propagation(),
          onwheel: move |ev| ev.stop_propagation(),
          onclick: move |ev| ev.stop_propagation(),
          div { class: "flex items-center gap-1 rounded-lg border border-border bg-card/95 backdrop-blur p-1 shadow-xs",
            if let (Some((from_id, to_id)), Some(disc_cb)) = (cur_selected_edge.clone(), on_disconnect_edge) {
              {
                let f_clk = from_id.clone();
                let t_clk = to_id.clone();
                rsx! {
                  Button {
                    variant: ButtonVariant::Destructive,
                    size: ButtonSize::Sm,
                    class: "h-7 px-2 text-xs gap-1".to_string(),
                    "data-testid": "canvas-disconnect-edge-btn",
                    onclick: move |_| {
                      disc_cb.call((f_clk.clone(), t_clk.clone()));
                      selected_edge.set(None);
                    },
                    "断开 {from_id} → {to_id}"
                  }
                }
              }
            }
            if let (Some(sel_id), Some(del_cb)) = (selected_node_id.clone(), on_delete_node) {
              if nodes.len() > 1 {
                {
                  let sel_clk = sel_id.clone();
                  rsx! {
                    Button {
                      variant: ButtonVariant::Ghost,
                      size: ButtonSize::Sm,
                      class: "h-7 px-2 text-xs gap-1 text-destructive hover:text-destructive".to_string(),
                      "data-testid": "canvas-delete-node-btn",
                      onclick: move |_| del_cb.call(sel_clk.clone()),
                      svg {
                        width: "12",
                        height: "12",
                        view_box: "0 0 24 24",
                        fill: "none",
                        stroke: "currentColor",
                        stroke_width: "1.75",
                        stroke_linecap: "round",
                        stroke_linejoin: "round",
                        path { d: "M3 6h18M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2" }
                      }
                      "删除 #{sel_id}"
                    }
                  }
                }
              }
            }
            if on_add_node.is_some() {
              Button {
                variant: ButtonVariant::Primary,
                size: ButtonSize::Sm,
                class: "h-7 px-2.5 text-xs gap-1".to_string(),
                "data-testid": "canvas-open-palette-btn",
                onclick: move |_| palette_open.set(!palette_open()),
                if palette_open() { "收起组件库" } else { "+ 添加节点" }
              }
            }
          }

          if palette_open() {
            if let Some(add_cb) = on_add_node {
              div {
                class: "w-80 max-h-[420px] overflow-y-auto rounded-lg border border-border bg-card p-3 shadow-lg space-y-2.5",
                role: "region",
                "aria-label": "可视化添加工作流节点",
                div { class: "flex flex-wrap gap-1",
                  for cat in NODE_PALETTE_CATEGORIES {
                    {
                      let active = palette_category() == *cat;
                      let cat_s = (*cat).to_string();
                      rsx! {
                        Button {
                          key: "{cat}",
                          variant: if active { ButtonVariant::Secondary } else { ButtonVariant::Ghost },
                          size: ButtonSize::Sm,
                          class: "h-6 px-2 text-[11px]".to_string(),
                          onclick: move |_| palette_category.set(cat_s.clone()),
                          "{cat}"
                        }
                      }
                    }
                  }
                }
                if let Some(sel_id) = selected_node_id.clone() {
                  div { class: "flex items-center gap-2 text-xs text-muted-foreground",
                    Checkbox {
                      checked: chain_after_selected(),
                      on_checked_change: move |v| chain_after_selected.set(v),
                    }
                    span { "自动连接在当前选中节点 #{sel_id} 之后" }
                  }
                }
                div { class: "grid grid-cols-1 gap-1.5",
                  for item in palette_items {
                    {
                      let nt = item.node_type.to_string();
                      let sel_opt = selected_node_id.clone();
                      rsx! {
                        button {
                          key: "{item.node_type}",
                          r#type: "button",
                          "data-testid": "palette-add-{item.node_type}",
                          class: "w-full text-left rounded-md border border-border bg-background hover:bg-accent/60 px-2.5 py-2 transition-colors",
                          onclick: move |_| {
                            let after = if chain_after_selected() { sel_opt.clone() } else { None };
                            add_cb.call((nt.clone(), after));
                            palette_open.set(false);
                          },
                          div { class: "text-xs font-semibold text-foreground", "{item.label}" }
                          div { class: "text-[11px] text-muted-foreground leading-snug mt-0.5", "{item.description}" }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }

      // Transformed DAG World (SVG Edges + HTML Node Cards share exact coordinates)
      div {
        class: "absolute top-0 left-0 origin-top-left",
        style: "width: {world_w}px; height: {world_h}px; transform: translate({pan_x()}px, {pan_y()}px) scale({zoom()});",

        // SVG Edge Layer
        svg {
          class: "absolute inset-0 overflow-visible",
          width: "{world_w}",
          height: "{world_h}",
          defs {
            marker { id: "arrow-idle", marker_width: "8", marker_height: "8", ref_x: "7", ref_y: "4", orient: "auto",
              path { d: "M 0 0 L 8 4 L 0 8 z", fill: "#94a3b8" }
            }
            marker { id: "arrow-ok", marker_width: "8", marker_height: "8", ref_x: "7", ref_y: "4", orient: "auto",
              path { d: "M 0 0 L 8 4 L 0 8 z", fill: "#0d8a6a" }
            }
            marker { id: "arrow-live", marker_width: "8", marker_height: "8", ref_x: "7", ref_y: "4", orient: "auto",
              path { d: "M 0 0 L 8 4 L 0 8 z", fill: "#2563eb" }
            }
            marker { id: "arrow-cond", marker_width: "8", marker_height: "8", ref_x: "7", ref_y: "4", orient: "auto",
              path { d: "M 0 0 L 8 4 L 0 8 z", fill: "#d97706" }
            }
            marker { id: "arrow-selected", marker_width: "8", marker_height: "8", ref_x: "7", ref_y: "4", orient: "auto",
              path { d: "M 0 0 L 8 4 L 0 8 z", fill: "#dc2626" }
            }
          }

          for (idx, edge) in edges.iter().enumerate() {
            {
              let Some(&(sx, sy)) = positions.get(&edge.from) else {
                return rsx! {};
              };
              let Some(&(tx, ty)) = positions.get(&edge.to) else {
                return rsx! {};
              };
              let x1 = sx + NODE_W;
              let y1 = sy + NODE_H / 2.0;
              let x2 = tx;
              let y2 = ty + NODE_H / 2.0;
              let span_cols = ((tx - sx) / COL_WIDTH).round();
              let dx = ((x2 - x1).abs() * 0.42).max(48.0);
              // Route multi-column skip edges cleanly above/below intermediate nodes
              // so neither the curve nor its click hit-target hides behind a card.
              let arch_offset = if span_cols > 1.2 {
                if y1 <= y2 { -112.0 } else { 112.0 }
              } else {
                0.0
              };
              let c1x = x1 + dx;
              let c1y = y1 + arch_offset;
              let c2x = x2 - dx;
              let c2y = y2 + arch_offset;
              let d_attr = format!(
                "M {x1:.1} {y1:.1} C {c1x:.1} {c1y:.1}, {c2x:.1} {c2y:.1}, {x2:.1} {y2:.1}"
              );
              // Exact cubic Bezier midpoint at t = 0.5: 0.125*P0 + 0.375*P1 + 0.375*P2 + 0.125*P3
              let mid_x = 0.125 * x1 + 0.375 * c1x + 0.375 * c2x + 0.125 * x2;
              let mid_y = 0.125 * y1 + 0.375 * c1y + 0.375 * c2y + 0.125 * y2;

              let src_status = telemetry_by_node
                .get(&edge.from)
                .map(|t| t.status)
                .unwrap_or(StudioNodeRunStatus::Idle);
              let tgt_status = telemetry_by_node
                .get(&edge.to)
                .map(|t| t.status)
                .unwrap_or(StudioNodeRunStatus::Idle);
              let is_cond = edge.kind == InspectedEdgeKind::Condition;
              let is_edge_sel = cur_selected_edge
                .as_ref()
                .is_some_and(|(f, t)| f == &edge.from && t == &edge.to);
              let is_live = matches!(
                tgt_status,
                StudioNodeRunStatus::Running | StudioNodeRunStatus::PausedBefore
              ) || src_status == StudioNodeRunStatus::PausedAfter;

              let (stroke, marker_ref) = if is_edge_sel {
                ("#dc2626", "url(#arrow-selected)")
              } else if is_cond {
                ("#d97706", "url(#arrow-cond)")
              } else if src_status == StudioNodeRunStatus::Succeeded {
                ("#0d8a6a", "url(#arrow-ok)")
              } else if is_live {
                ("#2563eb", "url(#arrow-live)")
              } else {
                ("#94a3b8", "url(#arrow-idle)")
              };
              let stroke_w = if is_edge_sel {
                "2.8"
              } else if is_live || src_status == StudioNodeRunStatus::Succeeded {
                "2.2"
              } else {
                "1.7"
              };
              let dash = if is_cond { "6 4" } else { "" };
              let e_from = edge.from.clone();
              let e_to = edge.to.clone();
              let edge_label = edge.label.clone().unwrap_or_default();
              let short_label = if edge_label.chars().count() > 26 {
                format!("{}…", edge_label.chars().take(25).collect::<String>())
              } else {
                edge_label
              };

              rsx! {
                g {
                  key: "edge-{edge.from}-{edge.to}-{idx}",
                  class: if editable { "cursor-pointer" } else { "" },
                  "data-testid": "dag-edge-{edge.from}-{edge.to}",
                  onclick: move |ev| {
                    ev.stop_propagation();
                    if editable {
                      selected_edge.set(Some((e_from.clone(), e_to.clone())));
                    }
                  },
                  path {
                    d: "{d_attr}",
                    fill: "none",
                    stroke: "transparent",
                    stroke_width: "14",
                  }
                  path {
                    d: "{d_attr}",
                    fill: "none",
                    stroke: "{stroke}",
                    stroke_width: "{stroke_w}",
                    stroke_dasharray: "{dash}",
                    marker_end: "{marker_ref}",
                  }
                  if !short_label.is_empty() {
                    {
                      let pill_w = (short_label.chars().count() as f64 * 6.2 + 14.0).clamp(48.0, 114.0);
                      rsx! {
                        rect {
                          "data-testid": "dag-edge-pill-{edge.from}-{edge.to}",
                          x: "{mid_x - pill_w / 2.0:.1}",
                          y: "{mid_y - 16.0:.1}",
                          width: "{pill_w:.1}",
                          height: "18",
                          rx: "4",
                          fill: if is_cond { "#fef3c7" } else { "#f8fafc" },
                          stroke: "{stroke}",
                          stroke_width: "0.8",
                          opacity: "0.94",
                        }
                        text {
                          class: "pointer-events-none",
                          x: "{mid_x:.1}",
                          y: "{mid_y - 4.0:.1}",
                          text_anchor: "middle",
                          font_size: "10",
                          font_weight: "600",
                          fill: if is_cond { "#92400e" } else { "#334155" },
                          "{short_label}"
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }

        // HTML Node Cards Layer
        for (fallback_idx, node) in nodes.iter().enumerate() {
          {
            let &(nx, ny) = positions.get(&node.id).unwrap_or(&(WORLD_PAD, WORLD_PAD));
            let telemetry = telemetry_by_node.get(&node.id).cloned().unwrap_or_default();
            let has_bp = bp_set.contains(node.id.as_str());
            let is_sel = selected_node_id.as_deref() == Some(node.id.as_str());
            let step_idx = order_map.get(node.id.as_str()).copied().unwrap_or(fallback_idx);
            let style = node_type_style(&node.node_type);
            let ring = status_ring_class(telemetry.status, is_sel);
            let nid_click = node.id.clone();
            let nid_drag = node.id.clone();
            let nid_bp = node.id.clone();
            let nid_in = node.id.clone();
            let nid_out = node.id.clone();
            let is_connect_source = cur_connecting.as_deref() == Some(node.id.as_str());
            let is_connect_target = cur_connecting
              .as_deref()
              .is_some_and(|src| src != node.id.as_str());
            let is_node_dragging = active_drag_node_id.as_deref() == Some(node.id.as_str());
            let drag_cls = if is_node_dragging {
              "cursor-grabbing shadow-xl ring-2 ring-primary/50 z-30"
            } else {
              "cursor-grab active:cursor-grabbing"
            };

            rsx! {
              div {
                key: "node-{node.id}",
                class: "absolute rounded-lg border bg-card p-2.5 transition-shadow flex flex-col justify-between {drag_cls} {ring}",
                style: "left: {nx}px; top: {ny}px; width: {NODE_W}px; min-height: {NODE_H}px;",
                "data-testid": "dag-node-{node.id}",
                "data-status": "{telemetry.status.label()}",
                onmousedown: move |ev: MouseEvent| {
                  ev.stop_propagation();
                  if !ev
                    .trigger_button()
                    .is_none_or(|b| b == MouseButton::Primary)
                  {
                    return;
                  }
                  let coords = ev.client_coordinates();
                  let (ox, oy) = node_offsets
                    .peek()
                    .get(&nid_drag)
                    .copied()
                    .unwrap_or((0.0, 0.0));
                  node_drag.set(Some(NodeDragState {
                    node_id: nid_drag.clone(),
                    start_client_x: coords.x,
                    start_client_y: coords.y,
                    start_offset_x: ox,
                    start_offset_y: oy,
                    moved: false,
                  }));
                },
                onclick: move |ev| {
                  ev.stop_propagation();
                  if suppress_next_click() {
                    suppress_next_click.set(false);
                    return;
                  }
                  let pending_src = connecting_from.peek().clone();
                  if editable
                    && let Some(src) = pending_src
                    && src != nid_click
                    && let Some(conn_cb) = on_connect_nodes
                  {
                    conn_cb.call((src, nid_click.clone()));
                    connecting_from.set(None);
                    return;
                  }
                  selected_edge.set(None);
                  on_select_node.call(nid_click.clone());
                },

                // Left input port
                button {
                  r#type: "button",
                  "data-testid": "port-in-{node.id}",
                  title: if is_connect_target { "点击完成连线到此节点" } else { "上游输入端口" },
                  class: if is_connect_target {
                    "absolute -left-2 top-1/2 -translate-y-1/2 w-4 h-4 rounded-full border-2 border-primary bg-primary/20 hover:scale-125 transition-transform cursor-pointer"
                  } else {
                    "absolute -left-1.5 top-1/2 -translate-y-1/2 w-3 h-3 rounded-full border-2 border-border bg-card cursor-pointer"
                  },
                  onmousedown: move |ev| ev.stop_propagation(),
                  onclick: move |ev| {
                    ev.stop_propagation();
                    let pending_src = connecting_from.peek().clone();
                    if editable
                      && let Some(src) = pending_src
                      && src != nid_in
                      && let Some(conn_cb) = on_connect_nodes
                    {
                      conn_cb.call((src, nid_in.clone()));
                      connecting_from.set(None);
                    }
                  },
                }

                // Header row: #step, type pill, breakpoint toggle
                div { class: "flex items-center justify-between gap-1.5",
                  div { class: "flex items-center gap-1.5 min-w-0",
                    span { class: "text-[10px] font-mono text-muted-foreground", "#{step_idx + 1}" }
                    span {
                      class: "rounded px-1.5 py-0.5 text-[10px] font-semibold truncate",
                      style: "color: {style.accent}; background-color: {style.tint};",
                      "{node.node_type}{style.label_suffix}"
                    }
                  }
                  if let Some(toggle) = on_toggle_breakpoint {
                    button {
                      r#type: "button",
                      "data-testid": "bp-toggle-{node.id}",
                      "aria-pressed": has_bp.to_string(),
                      title: if has_bp { "已设执行前断点（点击移除）" } else { "点击设置执行前断点" },
                      class: if has_bp {
                        "w-4 h-4 rounded-full border border-rose-600 bg-rose-500 flex items-center justify-center shrink-0 cursor-pointer"
                      } else {
                        "w-4 h-4 rounded-full border border-border bg-muted/60 hover:border-rose-400 flex items-center justify-center shrink-0 cursor-pointer"
                      },
                      onmousedown: move |ev| ev.stop_propagation(),
                      onclick: move |ev| {
                        ev.stop_propagation();
                        toggle.call(nid_bp.clone());
                      },
                      span {
                        class: if has_bp { "w-1.5 h-1.5 rounded-full bg-white" } else { "w-1.5 h-1.5 rounded-full bg-muted-foreground/40" }
                      }
                    }
                  }
                }

                // Node ID & chips
                div { class: "my-1.5 space-y-1",
                  div { class: "text-xs font-bold text-foreground truncate", title: "{node.id}", "{node.id}" }
                  if !node.sub_nodes.is_empty() {
                    div { class: "text-[10px] rounded bg-teal-500/10 text-teal-700 dark:text-teal-300 px-1.5 py-0.5 truncate",
                      "内嵌 {node.sub_nodes.len()} 个子节点"
                    }
                  }
                  if let Some(cond) = &node.run_if {
                    div {
                      class: "text-[10px] rounded bg-amber-500/10 text-amber-700 dark:text-amber-300 px-1.5 py-0.5 truncate",
                      title: "{cond}",
                      "run_if 条件守卫"
                    }
                  }
                }

                // Footer: status + cost / duration / IO pills
                div { class: "flex items-center justify-between gap-1 pt-1 border-t border-border/60 text-[10px]",
                  span { class: status_badge_class(telemetry.status), "{telemetry.status.label()}" }
                  div { class: "flex items-center gap-1 text-muted-foreground",
                    if let Some(cost) = telemetry.cost_usd {
                      if cost > 0.0 {
                        span { class: "rounded bg-emerald-500/15 text-emerald-700 dark:text-emerald-300 px-1 font-mono font-semibold",
                          "{format_usd_badge(cost)}"
                        }
                      }
                    }
                    if let Some(ms) = telemetry.duration_ms {
                      span { class: "font-mono", "{ms}ms" }
                    }
                    if telemetry.has_input || telemetry.has_output {
                      span { class: "rounded bg-primary/15 text-primary px-1 font-semibold", "I/O" }
                    }
                  }
                }

                // Right output port (click to start connecting in editable mode)
                button {
                  r#type: "button",
                  "data-testid": "port-out-{node.id}",
                  title: if editable { "点击从本节点发起连线到下游节点" } else { "下游输出端口" },
                  class: if is_connect_source {
                    "absolute -right-2 top-1/2 -translate-y-1/2 w-4 h-4 rounded-full border-2 border-primary bg-primary scale-125 transition-transform cursor-pointer"
                  } else if editable {
                    "absolute -right-1.5 top-1/2 -translate-y-1/2 w-3.5 h-3.5 rounded-full border-2 border-primary/70 bg-card hover:bg-primary hover:scale-125 transition-transform cursor-pointer"
                  } else {
                    "absolute -right-1.5 top-1/2 -translate-y-1/2 w-3 h-3 rounded-full border-2 border-border bg-card cursor-pointer"
                  },
                  onmousedown: move |ev| ev.stop_propagation(),
                  onclick: move |ev| {
                    ev.stop_propagation();
                    if editable && on_connect_nodes.is_some() {
                      if connecting_from.peek().as_deref() == Some(nid_out.as_str()) {
                        connecting_from.set(None);
                      } else {
                        connecting_from.set(Some(nid_out.clone()));
                      }
                    }
                  },
                }
              }
            }
          }
        }
      }

      // Bottom-left Zoom, Fit & Collapsible Legend/Help Popover
      div {
        class: "absolute bottom-2.5 left-2.5 z-20 flex flex-col items-start gap-1.5 cursor-default",
        onmousedown: move |ev| ev.stop_propagation(),
        onwheel: move |ev| ev.stop_propagation(),
        onclick: move |ev| ev.stop_propagation(),
        if help_open() {
          div {
            class: "w-64 rounded-lg border border-border bg-card/95 backdrop-blur p-3 shadow-lg space-y-2 text-[11px] text-muted-foreground",
            "data-testid": "canvas-help-popover",
            div { class: "flex items-center justify-between text-xs font-medium text-foreground",
              span { "画布图例与快捷操作" }
              button {
                r#type: "button",
                class: "text-muted-foreground hover:text-foreground cursor-pointer",
                onclick: move |_| help_open.set(false),
                "✕"
              }
            }
            div { class: "space-y-1.5 pt-1 border-t border-border/60",
              div { class: "flex items-center gap-2",
                span { class: "inline-block w-4 h-0.5 bg-slate-400 shrink-0" }
                span { "实线：数据映射 / 依赖边" }
              }
              div { class: "flex items-center gap-2",
                span { class: "inline-block w-4 border-t-2 border-dashed border-amber-500 shrink-0" }
                span { "虚线：run_if 条件守卫边" }
              }
              div { class: "flex items-center gap-2",
                span { class: "inline-block w-2.5 h-2.5 rounded-full bg-rose-500 shrink-0 ml-0.5" }
                span { "红点：点击节点右上圆点设执行前断点" }
              }
            }
            div { class: "space-y-1 pt-1.5 border-t border-border/60 leading-relaxed",
              p { "• 拖拽空白处平移，拖拽卡片调整位置" }
              p { "• 触控板双指平移，捏合或 ⌘+滚轮 缩放" }
              if editable {
                p { "• 点节点右端口再点下游左端口即可连线" }
              }
            }
          }
        }
        div { class: "flex items-center gap-1 rounded-lg border border-border bg-card/95 backdrop-blur p-1 shadow-xs",
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Sm,
            class: "h-6 w-6 p-0 text-xs".to_string(),
            "data-testid": "canvas-zoom-out",
            onclick: move |_| {
              let old_z = zoom();
              let new_z = (old_z - 0.12).clamp(ZOOM_MIN, ZOOM_MAX);
              let vp = viewport_rect();
              let (nx, ny) =
                apply_zoom_around(old_z, new_z, pan_x(), pan_y(), vp.width / 2.0, vp.height / 2.0);
              zoom.set(new_z);
              pan_x.set(nx);
              pan_y.set(ny);
            },
            "−"
          }
          span { class: "text-[11px] font-mono w-10 text-center text-muted-foreground", "{zoom_pct}%" }
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Sm,
            class: "h-6 w-6 p-0 text-xs".to_string(),
            "data-testid": "canvas-zoom-in",
            onclick: move |_| {
              let old_z = zoom();
              let new_z = (old_z + 0.12).clamp(ZOOM_MIN, ZOOM_MAX);
              let vp = viewport_rect();
              let (nx, ny) =
                apply_zoom_around(old_z, new_z, pan_x(), pan_y(), vp.width / 2.0, vp.height / 2.0);
              zoom.set(new_z);
              pan_x.set(nx);
              pan_y.set(ny);
            },
            "+"
          }
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Sm,
            class: "h-6 px-2 text-[11px]".to_string(),
            "data-testid": "canvas-fit-view",
            onclick: move |_| {
              zoom.set(init_zoom);
              pan_x.set(INIT_PAN_X);
              pan_y.set(INIT_PAN_Y);
              node_offsets.write().clear();
            },
            if has_custom_offsets { "复位布局" } else { "复位" }
          }
          div { class: "h-4 w-px bg-border/80 mx-0.5" }
          Button {
            variant: if help_open() { ButtonVariant::Secondary } else { ButtonVariant::Ghost },
            size: ButtonSize::Sm,
            class: "h-6 w-6 p-0 text-muted-foreground hover:text-foreground".to_string(),
            "data-testid": "canvas-help-btn",
            title: "画布图例与操作说明".to_string(),
            "aria-label": "画布图例与操作说明".to_string(),
            onclick: move |_| help_open.set(!help_open()),
            "?"
          }
        }
      }

      // Bottom-right Compact SVG MiniMap with live viewport frame & click-to-center
      div {
        class: "absolute bottom-2.5 right-2.5 z-20 rounded-md border border-border bg-card/90 backdrop-blur p-1.5 shadow-xs cursor-default",
        onmousedown: move |ev| ev.stop_propagation(),
        onwheel: move |ev| ev.stop_propagation(),
        onclick: move |ev| ev.stop_propagation(),
        svg {
          width: "152",
          height: "80",
          view_box: "{vb_x:.1} {vb_y:.1} {vb_w:.1} {vb_h:.1}",
          for node in &nodes {
            {
              let &(nx, ny) = positions.get(&node.id).unwrap_or(&(0.0, 0.0));
              let st = telemetry_by_node
                .get(&node.id)
                .map(|t| t.status)
                .unwrap_or(StudioNodeRunStatus::Idle);
              let fill = minimap_node_fill(st);
              let nid_jump = node.id.clone();
              rsx! {
                rect {
                  key: "mm-{node.id}",
                  x: "{nx}",
                  y: "{ny}",
                  width: "{NODE_W}",
                  height: "{NODE_H}",
                  rx: "16",
                  fill: "{fill}",
                  opacity: if selected_node_id.as_deref() == Some(node.id.as_str()) { "1" } else { "0.68" },
                  class: "cursor-pointer",
                  onclick: move |_| {
                    let vp = viewport_rect();
                    let (target_x, target_y) =
                      center_viewport_on_node(nx, ny, zoom(), vp.width, vp.height);
                    pan_x.set(target_x);
                    pan_y.set(target_y);
                    on_select_node.call(nid_jump.clone());
                  },
                }
              }
            }
          }
          // Live viewport indicator frame
          rect {
            class: "pointer-events-none",
            x: "{mm_vp_x:.1}",
            y: "{mm_vp_y:.1}",
            width: "{mm_vp_w:.1}",
            height: "{mm_vp_h:.1}",
            rx: "20",
            fill: "rgba(37, 99, 235, 0.10)",
            stroke: "#2563eb",
            stroke_width: "{(vb_w / 110.0).clamp(6.0, 28.0):.1}",
          }
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::studio_yaml::{INSTANT_STEP_DEBUG_YAML, inspect_yaml_locally};

  #[test]
  fn dag_layout_positions_all_levels_without_overlap() {
    let insp = inspect_yaml_locally(INSTANT_STEP_DEBUG_YAML);
    let (pos, w, h) = compute_dag_layout(&insp.nodes, &insp.levels);
    assert_eq!(pos.len(), 4);
    assert!(w > NODE_W * 2.0);
    assert!(h > NODE_H);
    let x0 = pos["normalize_brief"].0;
    let x1 = pos["core_outline"].0;
    let x2 = pos["assemble_handout"].0;
    assert!(x0 < x1 && x1 < x2);
  }

  #[test]
  fn apply_node_offsets_updates_positions_and_minimap_bounds() {
    let insp = inspect_yaml_locally(INSTANT_STEP_DEBUG_YAML);
    let (base, _, _) = compute_dag_layout(&insp.nodes, &insp.levels);
    let orig = base["normalize_brief"];
    let mut offsets = HashMap::new();
    offsets.insert("normalize_brief".to_string(), (-140.0, 95.0));

    let (resolved, bounds) = apply_node_offsets(&base, &offsets);
    let moved = resolved["normalize_brief"];
    assert!((moved.0 - (orig.0 - 140.0)).abs() < 1e-6);
    assert!((moved.1 - (orig.1 + 95.0)).abs() < 1e-6);
    assert!(bounds.x <= moved.0 - WORLD_PAD + 1e-6);
    assert!(bounds.y <= 0.0);
    assert!(bounds.width > NODE_W * 2.0);
    assert!(bounds.height > NODE_H);
  }

  #[test]
  fn apply_zoom_around_preserves_anchor_world_point() {
    let old_z = 0.65;
    let new_z = 1.05;
    let pan_x = 24.0;
    let pan_y = 76.0;
    let anchor_x = 320.0;
    let anchor_y = 240.0;

    let world_before_x = (anchor_x - pan_x) / old_z;
    let world_before_y = (anchor_y - pan_y) / old_z;
    let (new_pan_x, new_pan_y) = apply_zoom_around(old_z, new_z, pan_x, pan_y, anchor_x, anchor_y);
    let world_after_x = (anchor_x - new_pan_x) / new_z;
    let world_after_y = (anchor_y - new_pan_y) / new_z;

    assert!((world_before_x - world_after_x).abs() < 1e-6);
    assert!((world_before_y - world_after_y).abs() < 1e-6);
  }

  #[test]
  fn center_viewport_on_node_places_node_center_in_viewport_middle() {
    let zoom = 0.75;
    let (px, py) = center_viewport_on_node(1000.0, 200.0, zoom, 800.0, 600.0);
    let screen_center_x = px + (1000.0 + NODE_W / 2.0) * zoom;
    let screen_center_y = py + (200.0 + NODE_H / 2.0) * zoom;
    assert!((screen_center_x - 400.0).abs() < 1e-6);
    assert!((screen_center_y - 300.0).abs() < 1e-6);
  }
}
