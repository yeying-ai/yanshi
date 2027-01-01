//! Pure-Rust lossless Jinja / Tera (plus embedded JSON) syntax tokenizer
//! and `JinjaCodeEditor` Dioxus component.
//!
//! Designed for strict zero-eval CSP environments (no external JS editor):
//! renders a highlighted `<pre>` underlay paired with a transparent `<textarea>`
//! overlay inside a single shared scroll container so wrapping and caret
//! positioning stay pixel-aligned without JavaScript scroll sync.

use dioxus::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JinjaTokenKind {
  Plain,
  ExprDelimiter,
  TagDelimiter,
  Keyword,
  Variable,
  Property,
  Filter,
  StringLit,
  Number,
  Boolean,
  Operator,
  Comment,
  JsonKey,
  JsonPunct,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JinjaToken {
  pub kind: JinjaTokenKind,
  pub text: String,
}

const JINJA_KEYWORDS: &[&str] = &[
  "if",
  "elif",
  "else",
  "endif",
  "for",
  "endfor",
  "in",
  "set",
  "set_global",
  "macro",
  "endmacro",
  "block",
  "endblock",
  "extends",
  "include",
  "import",
  "as",
  "filter",
  "endfilter",
  "raw",
  "endraw",
  "and",
  "or",
  "not",
  "is",
  "with",
  "without",
  "recursive",
  "break",
  "continue",
];

const JINJA_BOOLEANS: &[&str] = &["true", "false", "none", "null", "True", "False", "None"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LexState {
  Outer,
  InExpr,
  InTag,
  InComment,
}

fn push_token(out: &mut Vec<JinjaToken>, kind: JinjaTokenKind, text: &str) {
  if text.is_empty() {
    return;
  }
  if let Some(last) = out.last_mut()
    && last.kind == kind
  {
    last.text.push_str(text);
    return;
  }
  out.push(JinjaToken {
    kind,
    text: text.to_string(),
  });
}

/// Returns `true` when the template's non-whitespace content begins with a JSON
/// object or array (but not a Jinja `{{`, `{%`, or `{#` opener).
pub fn looks_like_json_template(source: &str) -> bool {
  let trimmed = source.trim_start();
  if trimmed.starts_with('[') {
    return true;
  }
  if trimmed.starts_with('{') {
    return !trimmed.starts_with("{{") && !trimmed.starts_with("{%") && !trimmed.starts_with("{#");
  }
  false
}

/// Returns `true` when the source contains any Jinja / Tera opener.
pub fn contains_jinja_syntax(source: &str) -> bool {
  source.contains("{{") || source.contains("{%") || source.contains("{#")
}

fn match_jinja_opener(s: &str) -> Option<(usize, LexState, JinjaTokenKind)> {
  if s.starts_with("{{-") {
    Some((3, LexState::InExpr, JinjaTokenKind::ExprDelimiter))
  } else if s.starts_with("{{") {
    Some((2, LexState::InExpr, JinjaTokenKind::ExprDelimiter))
  } else if s.starts_with("{%-") {
    Some((3, LexState::InTag, JinjaTokenKind::TagDelimiter))
  } else if s.starts_with("{%") {
    Some((2, LexState::InTag, JinjaTokenKind::TagDelimiter))
  } else if s.starts_with("{#-") {
    Some((3, LexState::InComment, JinjaTokenKind::Comment))
  } else if s.starts_with("{#") {
    Some((2, LexState::InComment, JinjaTokenKind::Comment))
  } else {
    None
  }
}

fn match_jinja_closer(s: &str, state: LexState) -> Option<(usize, JinjaTokenKind)> {
  match state {
    LexState::InExpr => {
      if s.starts_with("-}}") {
        Some((3, JinjaTokenKind::ExprDelimiter))
      } else if s.starts_with("}}") {
        Some((2, JinjaTokenKind::ExprDelimiter))
      } else {
        None
      }
    }
    LexState::InTag => {
      if s.starts_with("-%}") {
        Some((3, JinjaTokenKind::TagDelimiter))
      } else if s.starts_with("%}") {
        Some((2, JinjaTokenKind::TagDelimiter))
      } else {
        None
      }
    }
    LexState::InComment => {
      if s.starts_with("-#}") {
        Some((3, JinjaTokenKind::Comment))
      } else if s.starts_with("#}") {
        Some((2, JinjaTokenKind::Comment))
      } else {
        None
      }
    }
    LexState::Outer => None,
  }
}

fn next_char_len(s: &str) -> usize {
  s.chars().next().map_or(0, char::len_utf8)
}

fn scan_quoted_string_in_jinja(s: &str, quote: u8) -> usize {
  let bytes = s.as_bytes();
  let mut i = 1usize;
  while i < bytes.len() {
    if bytes[i] == b'\\' {
      i += 1;
      if i < bytes.len() {
        i += next_char_len(&s[i..]);
      }
      continue;
    }
    if bytes[i] == quote {
      i += 1;
      break;
    }
    i += next_char_len(&s[i..]);
  }
  i
}

fn scan_number(s: &str) -> usize {
  let bytes = s.as_bytes();
  let mut i = 0usize;
  if i < bytes.len() && bytes[i] == b'-' {
    i += 1;
  }
  let digit_start = i;
  while i < bytes.len() && bytes[i].is_ascii_digit() {
    i += 1;
  }
  if i == digit_start {
    return 0;
  }
  if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
    i += 1;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
      i += 1;
    }
  }
  i
}

fn is_ident_start(b: u8) -> bool {
  b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue(b: u8) -> bool {
  b.is_ascii_alphanumeric() || b == b'_'
}

fn match_plain_json_key(s: &str) -> Option<usize> {
  let bytes = s.as_bytes();
  if bytes.first().copied() != Some(b'"') {
    return None;
  }
  let mut i = 1usize;
  while i < bytes.len() {
    if bytes[i] == b'{' && i + 1 < bytes.len() && matches!(bytes[i + 1], b'{' | b'%' | b'#') {
      return None;
    }
    if bytes[i] == b'\\' {
      i += 1;
      if i < bytes.len() {
        i += next_char_len(&s[i..]);
      }
      continue;
    }
    if bytes[i] == b'"' {
      let end = i + 1;
      let after = s[end..].trim_start_matches([' ', '\t']);
      if after.starts_with(':') {
        return Some(end);
      }
      return None;
    }
    i += next_char_len(&s[i..]);
  }
  None
}

fn scan_jinja_inner(
  line: &str,
  mut pos: usize,
  state: &mut LexState,
  expect_filter: &mut bool,
  after_dot: &mut bool,
  out: &mut Vec<JinjaToken>,
) -> usize {
  let bytes = line.as_bytes();
  while pos < bytes.len() {
    let rest = &line[pos..];
    if let Some((len, kind)) = match_jinja_closer(rest, *state) {
      push_token(out, kind, &line[pos..pos + len]);
      pos += len;
      *state = LexState::Outer;
      *expect_filter = false;
      *after_dot = false;
      return pos;
    }

    let b = bytes[pos];
    if b == b' ' || b == b'\t' {
      let start = pos;
      while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
      }
      push_token(out, JinjaTokenKind::Plain, &line[start..pos]);
      continue;
    }

    if b == b'"' || b == b'\'' {
      let len = scan_quoted_string_in_jinja(rest, b);
      push_token(out, JinjaTokenKind::StringLit, &line[pos..pos + len]);
      pos += len;
      *expect_filter = false;
      *after_dot = false;
      continue;
    }

    if b.is_ascii_digit() {
      let len = scan_number(rest);
      push_token(out, JinjaTokenKind::Number, &line[pos..pos + len]);
      pos += len;
      *expect_filter = false;
      *after_dot = false;
      continue;
    }

    if b == b'|' {
      push_token(out, JinjaTokenKind::Operator, "|");
      pos += 1;
      *expect_filter = true;
      *after_dot = false;
      continue;
    }

    if b == b'.' {
      if rest.starts_with("..") {
        push_token(out, JinjaTokenKind::Operator, "..");
        pos += 2;
        *expect_filter = false;
        *after_dot = false;
      } else {
        push_token(out, JinjaTokenKind::Operator, ".");
        pos += 1;
        *after_dot = true;
        *expect_filter = false;
      }
      continue;
    }

    if rest.starts_with("==")
      || rest.starts_with("!=")
      || rest.starts_with("<=")
      || rest.starts_with(">=")
      || rest.starts_with("//")
      || rest.starts_with("**")
      || rest.starts_with("~=")
    {
      push_token(out, JinjaTokenKind::Operator, &line[pos..pos + 2]);
      pos += 2;
      *expect_filter = false;
      *after_dot = false;
      continue;
    }

    if matches!(
      b,
      b'='
        | b'<'
        | b'>'
        | b'+'
        | b'-'
        | b'*'
        | b'/'
        | b'%'
        | b'~'
        | b','
        | b':'
        | b'('
        | b')'
        | b'['
        | b']'
        | b'{'
        | b'}'
    ) {
      push_token(out, JinjaTokenKind::Operator, &line[pos..pos + 1]);
      pos += 1;
      *expect_filter = false;
      *after_dot = false;
      continue;
    }

    if is_ident_start(b) {
      let start = pos;
      pos += 1;
      while pos < bytes.len() && is_ident_continue(bytes[pos]) {
        pos += 1;
      }
      let word = &line[start..pos];
      let next_is_call = line[pos..].trim_start_matches([' ', '\t']).starts_with('(');
      let kind = if *expect_filter {
        JinjaTokenKind::Filter
      } else if *after_dot {
        if next_is_call {
          JinjaTokenKind::Filter
        } else {
          JinjaTokenKind::Property
        }
      } else if JINJA_BOOLEANS.contains(&word) {
        JinjaTokenKind::Boolean
      } else if JINJA_KEYWORDS.contains(&word) {
        JinjaTokenKind::Keyword
      } else if next_is_call {
        JinjaTokenKind::Filter
      } else {
        JinjaTokenKind::Variable
      };
      push_token(out, kind, word);
      *expect_filter = false;
      *after_dot = false;
      continue;
    }

    let step = next_char_len(rest).max(1);
    push_token(out, JinjaTokenKind::Plain, &line[pos..pos + step]);
    pos += step;
    *expect_filter = false;
    *after_dot = false;
  }
  pos
}

/// Lossless line-by-line Jinja / Tera tokenizer (with automatic JSON awareness
/// for JSON-producing templates).
/// Guarantees `reconstruct_from_tokens(&tokenize_jinja(src)) == src`.
pub fn tokenize_jinja(source: &str) -> Vec<Vec<JinjaToken>> {
  let json_outer = looks_like_json_template(source);
  let mut result = Vec::new();
  let mut state = LexState::Outer;
  let mut expect_filter = false;
  let mut after_dot = false;

  for raw_line in source.split('\n') {
    let (line, has_cr) = match raw_line.strip_suffix('\r') {
      Some(stripped) => (stripped, true),
      None => (raw_line, false),
    };
    let mut tokens = Vec::new();
    let bytes = line.as_bytes();
    let mut pos = 0usize;
    let mut in_outer_json_str = false;

    while pos < bytes.len() {
      let rest = &line[pos..];
      match state {
        LexState::InComment => {
          if let Some((len, kind)) = match_jinja_closer(rest, LexState::InComment) {
            push_token(&mut tokens, kind, &line[pos..pos + len]);
            pos += len;
            state = LexState::Outer;
          } else {
            let start = pos;
            pos += next_char_len(rest).max(1);
            while pos < bytes.len()
              && match_jinja_closer(&line[pos..], LexState::InComment).is_none()
            {
              pos += next_char_len(&line[pos..]).max(1);
            }
            push_token(&mut tokens, JinjaTokenKind::Comment, &line[start..pos]);
          }
        }
        LexState::InExpr | LexState::InTag => {
          pos = scan_jinja_inner(
            line,
            pos,
            &mut state,
            &mut expect_filter,
            &mut after_dot,
            &mut tokens,
          );
        }
        LexState::Outer => {
          if let Some((len, next_state, kind)) = match_jinja_opener(rest) {
            push_token(&mut tokens, kind, &line[pos..pos + len]);
            pos += len;
            state = next_state;
            expect_filter = false;
            after_dot = false;
            continue;
          }

          if !json_outer {
            let start = pos;
            pos += next_char_len(rest).max(1);
            while pos < bytes.len() && match_jinja_opener(&line[pos..]).is_none() {
              pos += next_char_len(&line[pos..]).max(1);
            }
            push_token(&mut tokens, JinjaTokenKind::Plain, &line[start..pos]);
            continue;
          }

          // Outer JSON-aware highlighting (respecting embedded Jinja tags).
          let b = bytes[pos];
          if in_outer_json_str {
            let start = pos;
            while pos < bytes.len() {
              if match_jinja_opener(&line[pos..]).is_some() {
                break;
              }
              if bytes[pos] == b'\\' {
                pos += 1;
                if pos < bytes.len() {
                  pos += next_char_len(&line[pos..]);
                }
                continue;
              }
              if bytes[pos] == b'"' {
                pos += 1;
                in_outer_json_str = false;
                break;
              }
              pos += next_char_len(&line[pos..]).max(1);
            }
            push_token(&mut tokens, JinjaTokenKind::StringLit, &line[start..pos]);
            continue;
          }

          if b == b' ' || b == b'\t' {
            let start = pos;
            while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
              pos += 1;
            }
            push_token(&mut tokens, JinjaTokenKind::Plain, &line[start..pos]);
            continue;
          }

          if b == b'"' {
            if let Some(key_len) = match_plain_json_key(rest) {
              push_token(
                &mut tokens,
                JinjaTokenKind::JsonKey,
                &line[pos..pos + key_len],
              );
              pos += key_len;
            } else {
              push_token(&mut tokens, JinjaTokenKind::StringLit, "\"");
              pos += 1;
              in_outer_json_str = true;
            }
            continue;
          }

          if matches!(b, b'{' | b'}' | b'[' | b']' | b':' | b',') {
            push_token(&mut tokens, JinjaTokenKind::JsonPunct, &line[pos..pos + 1]);
            pos += 1;
            continue;
          }

          if b.is_ascii_digit()
            || (b == b'-' && pos + 1 < bytes.len() && bytes[pos + 1].is_ascii_digit())
          {
            let len = scan_number(rest);
            if len > 0 {
              push_token(&mut tokens, JinjaTokenKind::Number, &line[pos..pos + len]);
              pos += len;
              continue;
            }
          }

          if is_ident_start(b) {
            let start = pos;
            pos += 1;
            while pos < bytes.len() && is_ident_continue(bytes[pos]) {
              pos += 1;
            }
            let word = &line[start..pos];
            let kind = if matches!(word, "true" | "false" | "null") {
              JinjaTokenKind::Boolean
            } else {
              JinjaTokenKind::Plain
            };
            push_token(&mut tokens, kind, word);
            continue;
          }

          let step = next_char_len(rest).max(1);
          push_token(&mut tokens, JinjaTokenKind::Plain, &line[pos..pos + step]);
          pos += step;
        }
      }
    }

    if has_cr {
      push_token(&mut tokens, JinjaTokenKind::Plain, "\r");
    }
    result.push(tokens);
  }

  result
}

#[cfg(test)]
pub fn reconstruct_from_tokens(lines: &[Vec<JinjaToken>]) -> String {
  lines
    .iter()
    .map(|ln| ln.iter().map(|t| t.text.as_str()).collect::<String>())
    .collect::<Vec<_>>()
    .join("\n")
}

fn token_color_class(kind: JinjaTokenKind) -> &'static str {
  match kind {
    JinjaTokenKind::Plain => "",
    JinjaTokenKind::ExprDelimiter => "text-violet-600 dark:text-violet-400 font-semibold",
    JinjaTokenKind::TagDelimiter => "text-fuchsia-600 dark:text-fuchsia-400 font-semibold",
    JinjaTokenKind::Keyword => "text-fuchsia-600 dark:text-fuchsia-400 font-semibold",
    JinjaTokenKind::Variable => "text-sky-700 dark:text-sky-300",
    JinjaTokenKind::Property => "text-cyan-700 dark:text-cyan-300",
    JinjaTokenKind::Filter => "text-emerald-600 dark:text-emerald-400 font-medium",
    JinjaTokenKind::StringLit => "text-amber-700 dark:text-amber-300",
    JinjaTokenKind::Number => "text-orange-600 dark:text-orange-300",
    JinjaTokenKind::Boolean => "text-rose-600 dark:text-rose-400 font-medium",
    JinjaTokenKind::Operator => "text-muted-foreground",
    JinjaTokenKind::Comment => "text-muted-foreground italic",
    JinjaTokenKind::JsonKey => "text-indigo-600 dark:text-indigo-300",
    JinjaTokenKind::JsonPunct => "text-muted-foreground",
  }
}

/// Syntax-highlighted Jinja / Tera (and JSON+Jinja) code editor designed for
/// narrow inspector sidebars with soft-wrap alignment and expandable height.
#[component]
pub fn JinjaCodeEditor(
  value: String,
  on_change: EventHandler<String>,
  #[props(default)] test_id: String,
  #[props(default = "Jinja 模板编辑器".to_string())] aria_label: String,
  #[props(default)] placeholder: String,
  #[props(default = false)] disabled: bool,
  #[props(default = 132)] min_height_px: usize,
  #[props(default = 240)] max_height_px: usize,
  #[props(default)] badge_label: String,
) -> Element {
  let mut expanded = use_signal(|| false);
  let tokenized = tokenize_jinja(&value);
  let line_count = tokenized.len().max(1);
  let is_json = looks_like_json_template(&value);
  let has_jinja = contains_jinja_syntax(&value);
  let syntax_label = if !badge_label.is_empty() {
    badge_label
  } else if is_json && has_jinja {
    "Jinja · JSON".to_string()
  } else if is_json {
    "JSON".to_string()
  } else {
    "Jinja".to_string()
  };

  let scroll_style = if expanded() {
    format!(
      "min-height: {}px; max-height: 480px;",
      min_height_px.max(240)
    )
  } else {
    format!("min-height: {min_height_px}px; max-height: {max_height_px}px;")
  };
  let inner_min_style = format!("min-height: {min_height_px}px;");
  let wrapper_class = if disabled {
    "rounded-md border border-input bg-muted/30 overflow-hidden flex flex-col opacity-85"
  } else {
    "rounded-md border border-input bg-background overflow-hidden flex flex-col focus-within:ring-2 focus-within:ring-ring/35 focus-within:border-ring transition-shadow"
  };

  rsx! {
    div { class: wrapper_class,
      div {
        class: "relative overflow-y-auto overflow-x-hidden",
        style: "{scroll_style}",
        div {
          class: "relative min-w-0",
          style: "{inner_min_style}",
          pre {
            class: "pointer-events-none m-0 p-2.5 font-mono text-xs leading-5 whitespace-pre-wrap break-words text-foreground",
            "aria-hidden": "true",
            for (line_idx, line_tokens) in tokenized.iter().enumerate() {
              span { key: "{line_idx}",
                for (tok_idx, tok) in line_tokens.iter().enumerate() {
                  span { key: "{tok_idx}", class: token_color_class(tok.kind), "{tok.text}" }
                }
                if line_idx + 1 < line_count {
                  "\n"
                } else if line_tokens.is_empty() {
                  " "
                }
              }
            }
          }
          textarea {
            class: "absolute inset-0 w-full h-full border-0 resize-none overflow-hidden bg-transparent p-2.5 font-mono text-xs leading-5 whitespace-pre-wrap break-words text-transparent caret-foreground placeholder:text-muted-foreground/60 outline-none selection:bg-primary/20",
            "data-testid": if test_id.is_empty() { None } else { Some(test_id.as_str()) },
            "aria-label": aria_label,
            placeholder: if placeholder.is_empty() { None } else { Some(placeholder.as_str()) },
            value: "{value}",
            readonly: disabled,
            spellcheck: "false",
            autocomplete: "off",
            oninput: move |ev: FormEvent| {
              if !disabled {
                on_change.call(ev.value());
              }
            },
          }
        }
      }
      div { class: "flex items-center justify-between border-t border-border/60 bg-muted/25 px-2.5 py-1 text-[10px] text-muted-foreground",
        span { "{syntax_label} · {line_count} 行" }
        button {
          r#type: "button",
          class: "inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[10px] text-muted-foreground hover:text-foreground hover:bg-muted/60 transition-colors cursor-pointer",
          onclick: move |_| expanded.set(!expanded()),
          svg {
            width: "11",
            height: "11",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.75",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            if expanded() {
              polyline { points: "4 14 10 14 10 20" }
              polyline { points: "20 10 14 10 14 4" }
              line { x1: "14", y1: "10", x2: "21", y2: "3" }
              line { x1: "3", y1: "21", x2: "10", y2: "14" }
            } else {
              polyline { points: "15 3 21 3 21 9" }
              polyline { points: "9 21 3 21 3 15" }
              line { x1: "21", y1: "3", x2: "14", y2: "10" }
              line { x1: "3", y1: "21", x2: "10", y2: "14" }
            }
          }
          if expanded() { "收起" } else { "放大" }
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn tokenizer_is_lossless_on_json_jinja_template() {
    let sample = "{\n  \"has_url\": {{ url != \"\" }},\n  \"do_search\": {{ enable_web_search }},\n  \"slide_theme\": {{ slide_theme | json_encode() }},\n  \"d2_theme\": \"{% if slide_theme == \"dark\" %}200{% else %}0{% endif %}\"\n}";
    let lines = tokenize_jinja(sample);
    assert_eq!(reconstruct_from_tokens(&lines), sample);
    assert!(looks_like_json_template(sample));

    // Line 1: "has_url" is JsonKey, {{ / }} are ExprDelimiter, url is Variable, "" is StringLit
    assert!(
      lines[1]
        .iter()
        .any(|t| t.kind == JinjaTokenKind::JsonKey && t.text == "\"has_url\"")
    );
    assert!(
      lines[1]
        .iter()
        .any(|t| t.kind == JinjaTokenKind::ExprDelimiter && t.text == "{{")
    );
    assert!(
      lines[1]
        .iter()
        .any(|t| t.kind == JinjaTokenKind::Variable && t.text == "url")
    );
    assert!(
      lines[1]
        .iter()
        .any(|t| t.kind == JinjaTokenKind::StringLit && t.text == "\"\"")
    );

    // Line 3: json_encode after | is Filter
    assert!(
      lines[3]
        .iter()
        .any(|t| t.kind == JinjaTokenKind::Filter && t.text == "json_encode")
    );

    // Line 4: nested {% if slide_theme == "dark" %} inside outer JSON string
    assert!(
      lines[4]
        .iter()
        .any(|t| t.kind == JinjaTokenKind::TagDelimiter && t.text == "{%")
    );
    assert!(
      lines[4]
        .iter()
        .any(|t| t.kind == JinjaTokenKind::Keyword && t.text == "if")
    );
    assert!(
      lines[4]
        .iter()
        .any(|t| t.kind == JinjaTokenKind::StringLit && t.text == "\"dark\"")
    );
    assert!(
      lines[4]
        .iter()
        .any(|t| t.kind == JinjaTokenKind::Keyword && t.text == "endif")
    );
  }

  #[test]
  fn tokenizer_handles_chinese_prose_properties_multiline_and_comments() {
    let sample = "{# 注释：支持多行\n第二行注释 #}\n请针对主题：{{ inputs.topic | default(value=\"架构设计\") }}\n{%- for item in nodes.research.outputs -%}\n- {{ loop.index }}: {{ item.title }}\n{%- endfor -%}\r\n";
    let lines = tokenize_jinja(sample);
    assert_eq!(reconstruct_from_tokens(&lines), sample);
    assert!(!looks_like_json_template(sample));

    // Multi-line comment spans lines 0 and 1
    assert!(lines[0].iter().all(|t| t.kind == JinjaTokenKind::Comment));
    assert!(lines[1].iter().all(|t| t.kind == JinjaTokenKind::Comment));

    // Line 2: inputs is Variable, topic is Property, default is Filter
    assert!(
      lines[2]
        .iter()
        .any(|t| t.kind == JinjaTokenKind::Variable && t.text == "inputs")
    );
    assert!(
      lines[2]
        .iter()
        .any(|t| t.kind == JinjaTokenKind::Property && t.text == "topic")
    );
    assert!(
      lines[2]
        .iter()
        .any(|t| t.kind == JinjaTokenKind::Filter && t.text == "default")
    );
    assert!(
      lines[2]
        .iter()
        .any(|t| t.kind == JinjaTokenKind::StringLit && t.text == "\"架构设计\"")
    );

    // Line 3: whitespace-control {%- and -%} delimiters
    assert!(
      lines[3]
        .iter()
        .any(|t| t.kind == JinjaTokenKind::TagDelimiter && t.text == "{%-")
    );
    assert!(
      lines[3]
        .iter()
        .any(|t| t.kind == JinjaTokenKind::TagDelimiter && t.text == "-%}")
    );
  }

  #[test]
  fn tokenizer_does_not_close_expression_inside_string_and_handles_empty() {
    let tricky = "{{ \"literal }} inside\" ~ nodes.a.outputs }}";
    let lines = tokenize_jinja(tricky);
    assert_eq!(reconstruct_from_tokens(&lines), tricky);
    assert!(
      lines[0]
        .iter()
        .any(|t| t.kind == JinjaTokenKind::StringLit && t.text == "\"literal }} inside\"")
    );
    assert!(
      lines[0]
        .iter()
        .any(|t| t.kind == JinjaTokenKind::Variable && t.text == "nodes")
    );

    let empty = tokenize_jinja("");
    assert_eq!(reconstruct_from_tokens(&empty), "");
    assert_eq!(empty.len(), 1);
  }
}
