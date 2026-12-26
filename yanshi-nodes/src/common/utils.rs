use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use yanshi_core::{error::YanshiError, value::FlowValue};
use yanshi_tools::{SandboxPolicy, ToolError, builtin::HttpTool};

/// Upper bound on remote audio / image payloads fetched by modality nodes (50 MiB).
const MAX_REMOTE_MEDIA_BYTES: usize = 50 * 1024 * 1024;

pub fn flow_value_to_string(value: &FlowValue) -> String {
  match value {
    FlowValue::Json(Value::String(s)) => s.clone(),
    FlowValue::Json(v) => v.to_string().trim_matches('"').to_string(),
    FlowValue::File { path, .. } => path.to_string_lossy().to_string(),
    FlowValue::Url { url, .. } => url.clone(),
  }
}

fn resolve_local_media_path(path: &std::path::Path) -> Result<std::path::PathBuf, YanshiError> {
  yanshi_core::run_context::resolve_confined_path(path)
    .map_err(|message| YanshiError::NodeInputError { message })
}

async fn read_file_as_data_uri(path: &std::path::Path) -> Result<String, YanshiError> {
  let resolved = resolve_local_media_path(path)?;
  let data = tokio::fs::read(&resolved)
    .await
    .map_err(|e| YanshiError::NodeInputError {
      message: format!("Failed to read file at {:?}: {}", path, e),
    })?;
  let mime_type = mime_guess::from_path(&resolved).first_or_octet_stream();
  Ok(format!(
    "data:{};base64,{}",
    mime_type,
    STANDARD.encode(data)
  ))
}

/// Fetch `url` through `HttpTool`'s default `SandboxPolicy` so workflow
/// modality nodes inherit pinned-DNS SSRF blocking (loopback, RFC1918,
/// cloud metadata, IPv4-mapped IPv6) and bounded streaming reads (`F-A4-1`).
async fn fetch_remote_media(url: &str) -> Result<(Vec<u8>, String), YanshiError> {
  let tool =
    HttpTool::new(Arc::new(SandboxPolicy::default())).map_err(|e| YanshiError::NodeInputError {
      message: format!("Failed to initialize HTTP client for '{}': {}", url, e),
    })?;
  let response = tool
    .send_bytes(
      &json!({ "url": url, "method": "GET" }),
      Some(MAX_REMOTE_MEDIA_BYTES),
    )
    .await
    .map_err(|err| match err {
      ToolError::PolicyDenied { .. }
      | ToolError::PolicyDeniedAndStop { .. }
      | ToolError::SandboxViolation { .. }
      | ToolError::InvalidParams { .. } => YanshiError::NodeInputError {
        message: format!("Remote media URL '{}' rejected: {}", url, err),
      },
      ToolError::HttpError { ref message } if message.contains("exceed") => {
        YanshiError::NodeInputError {
          message: format!("Remote media URL '{}' rejected: {}", url, err),
        }
      }
      other => YanshiError::NetworkError {
        message: format!("Failed to download media from '{}': {}", url, other),
      },
    })?;

  let status = response.status.as_u16();
  if !response.status.is_success() {
    let message = format!(
      "Remote media URL '{}' returned HTTP {}",
      url, response.status
    );
    return if status == 429 || status >= 500 {
      Err(YanshiError::NetworkError { message })
    } else {
      Err(YanshiError::NodeInputError { message })
    };
  }

  let header_mime = response
    .content_type
    .as_deref()
    .and_then(|ct| ct.split(';').next())
    .map(str::trim)
    .filter(|ct| !ct.is_empty() && *ct != "application/octet-stream")
    .map(ToOwned::to_owned);
  let guessed_mime = url
    .split(['?', '#'])
    .next()
    .map(|clean| {
      mime_guess::from_path(clean)
        .first_or_octet_stream()
        .to_string()
    })
    .unwrap_or_else(|| "application/octet-stream".to_string());
  let mime = header_mime.unwrap_or(guessed_mime);
  Ok((response.body, mime))
}

pub async fn load_data_uri_from_str(source: &str) -> Result<String, YanshiError> {
  let trimmed = source.trim();
  if trimmed.starts_with("data:") {
    return Ok(trimmed.to_string());
  }
  if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
    let (bytes, mime) = fetch_remote_media(trimmed).await?;
    return Ok(format!("data:{};base64,{}", mime, STANDARD.encode(bytes)));
  }
  read_file_as_data_uri(std::path::Path::new(trimmed)).await
}

pub async fn load_data_uri_from_flow_value(
  value: &FlowValue,
  label: &str,
) -> Result<String, YanshiError> {
  match value {
    FlowValue::Json(Value::String(s)) => load_data_uri_from_str(s).await,
    FlowValue::File { path, .. } => read_file_as_data_uri(path).await,
    FlowValue::Url { url, .. } => load_data_uri_from_str(url).await,
    FlowValue::Json(Value::Object(obj)) => {
      if let Some(path_str) = obj
        .get("path")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
      {
        return read_file_as_data_uri(std::path::Path::new(path_str.trim())).await;
      }
      if let Some(url_str) = obj
        .get("url")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
      {
        return load_data_uri_from_str(url_str.trim()).await;
      }
      Err(YanshiError::NodeInputError {
        message: format!(
          "Unsupported JSON object for source '{}': expected 'path' or 'url' field",
          label
        ),
      })
    }
    _ => Err(YanshiError::NodeInputError {
      message: format!("Unsupported FlowValue type for source '{}'", label),
    }),
  }
}

pub async fn load_data_uri_from_source(
  source: &str,
  inputs: &yanshi_core::async_node::AsyncNodeInputs,
) -> Result<String, YanshiError> {
  if !source.is_empty()
    && let Some(value) = inputs.get(source)
  {
    return load_data_uri_from_flow_value(value, source).await;
  }
  load_data_uri_from_str(source).await
}

pub async fn load_data_uri_from_input_or_value(
  value: &FlowValue,
  key: &str,
  inputs: &yanshi_core::async_node::AsyncNodeInputs,
) -> Result<String, YanshiError> {
  if let FlowValue::Json(Value::String(s)) = value {
    let trimmed = s.trim();
    if !trimmed.is_empty() && trimmed != key && inputs.contains_key(trimmed) {
      return load_data_uri_from_source(trimmed, inputs).await;
    }
  }
  load_data_uri_from_flow_value(value, key).await
}

fn validate_pdf_header(label: &str, bytes: &[u8]) -> Result<(), YanshiError> {
  if bytes.len() > MAX_REMOTE_MEDIA_BYTES {
    return Err(YanshiError::NodeInputError {
      message: format!(
        "PDF source '{}' ({} bytes) exceeds {} MiB limit",
        label,
        bytes.len(),
        MAX_REMOTE_MEDIA_BYTES / (1024 * 1024)
      ),
    });
  }
  let window = &bytes[..bytes.len().min(1024)];
  if window.windows(5).any(|w| w == b"%PDF-") {
    Ok(())
  } else {
    let preview: String = String::from_utf8_lossy(&bytes[..bytes.len().min(96)])
      .chars()
      .take(64)
      .collect();
    Err(YanshiError::NodeInputError {
      message: format!(
        "PDF source '{}' is not a valid PDF (missing '%PDF-' header; starts with {preview:?})",
        label
      ),
    })
  }
}

async fn read_local_pdf_bytes(path: &std::path::Path, label: &str) -> Result<Vec<u8>, YanshiError> {
  let resolved = resolve_local_media_path(path)?;
  let meta = tokio::fs::metadata(&resolved)
    .await
    .map_err(|e| YanshiError::NodeInputError {
      message: format!("Failed to stat PDF '{}' at {:?}: {}", label, path, e),
    })?;
  if meta.len() > MAX_REMOTE_MEDIA_BYTES as u64 {
    return Err(YanshiError::NodeInputError {
      message: format!(
        "PDF '{}' ({} bytes) exceeds {} MiB limit",
        label,
        meta.len(),
        MAX_REMOTE_MEDIA_BYTES / (1024 * 1024)
      ),
    });
  }
  tokio::fs::read(&resolved)
    .await
    .map_err(|e| YanshiError::NodeInputError {
      message: format!("Failed to read PDF '{}' at {:?}: {}", label, path, e),
    })
}

async fn load_pdf_data_uri_from_str(source: &str, label: &str) -> Result<String, YanshiError> {
  let trimmed = source.trim();
  if trimmed.is_empty() {
    return Err(YanshiError::NodeInputError {
      message: format!("PDF source '{}' must not be empty", label),
    });
  }
  let bytes = if trimmed.starts_with("data:") {
    let (_, payload) = trimmed
      .split_once(',')
      .ok_or_else(|| YanshiError::NodeInputError {
        message: format!("PDF source '{}': malformed data URI (missing ',')", label),
      })?;
    let clean: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
    STANDARD
      .decode(clean)
      .map_err(|e| YanshiError::NodeInputError {
        message: format!("PDF source '{}': invalid base64 payload: {}", label, e),
      })?
  } else if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
    let normalized = crate::nodes::pdf_extract::normalize_pdf_url(trimmed);
    let (body, _) = fetch_remote_media(&normalized).await?;
    body
  } else {
    read_local_pdf_bytes(std::path::Path::new(trimmed), label).await?
  };
  validate_pdf_header(label, &bytes)?;
  Ok(format!(
    "data:application/pdf;base64,{}",
    STANDARD.encode(bytes)
  ))
}

/// Load a PDF document from a workflow `FlowValue` (local path, `FlowValue::File`,
/// `http(s)://` URL with arXiv/OpenReview normalization, `data:application/pdf;base64,...`,
/// `{path/url}` object, or indirect input key), enforce SSRF / gateway path confinement,
/// validate the `%PDF-` header and size ceiling, and return a canonical
/// `data:application/pdf;base64,...` URI for multimodal LLM providers.
pub async fn load_pdf_data_uri(
  value: &FlowValue,
  key: &str,
  inputs: &yanshi_core::async_node::AsyncNodeInputs,
) -> Result<String, YanshiError> {
  if let FlowValue::Json(Value::String(s)) = value {
    let trimmed = s.trim();
    if !trimmed.is_empty()
      && trimmed != key
      && let Some(indirect) = inputs.get(trimmed)
    {
      return Box::pin(load_pdf_data_uri(indirect, trimmed, inputs)).await;
    }
  }
  match value {
    FlowValue::Json(Value::String(s)) => load_pdf_data_uri_from_str(s, key).await,
    FlowValue::File { path, .. } => {
      let bytes = read_local_pdf_bytes(path, key).await?;
      validate_pdf_header(key, &bytes)?;
      Ok(format!(
        "data:application/pdf;base64,{}",
        STANDARD.encode(bytes)
      ))
    }
    FlowValue::Url { url, .. } => load_pdf_data_uri_from_str(url, key).await,
    FlowValue::Json(Value::Object(obj)) => {
      if let Some(path_str) = obj
        .get("path")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
      {
        let bytes = read_local_pdf_bytes(std::path::Path::new(path_str.trim()), key).await?;
        validate_pdf_header(key, &bytes)?;
        return Ok(format!(
          "data:application/pdf;base64,{}",
          STANDARD.encode(bytes)
        ));
      }
      if let Some(url_str) = obj
        .get("url")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
      {
        return load_pdf_data_uri_from_str(url_str, key).await;
      }
      Err(YanshiError::NodeInputError {
        message: format!(
          "Unsupported JSON object for PDF source '{}': expected 'path' or 'url' field",
          key
        ),
      })
    }
    _ => Err(YanshiError::NodeInputError {
      message: format!("Unsupported FlowValue type for PDF source '{}'", key),
    }),
  }
}

pub async fn load_bytes_from_source(
  source: &str,
  inputs: &yanshi_core::async_node::AsyncNodeInputs,
) -> Result<Vec<u8>, YanshiError> {
  if let Some(value) = inputs.get(source) {
    return match value {
      FlowValue::Json(Value::String(s)) => {
        let trimmed = s.trim();
        if let Some(data) = trimmed.strip_prefix("data:") {
          let parts: Vec<&str> = data.split(";base64,").collect();
          if parts.len() == 2 {
            return STANDARD
              .decode(parts[1])
              .map_err(|e| YanshiError::NodeInputError {
                message: format!("Invalid base64 data in input '{}': {}", source, e),
              });
          }
        }
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
          return fetch_remote_media(trimmed).await.map(|(bytes, _)| bytes);
        }
        Err(YanshiError::NodeInputError {
          message: format!(
            "Unsupported string format for source '{}'. Expected base64 data URI or http(s) URL.",
            source
          ),
        })
      }
      FlowValue::File { path, .. } => {
        let resolved = resolve_local_media_path(path)?;
        tokio::fs::read(&resolved)
          .await
          .map_err(|e| YanshiError::NodeInputError {
            message: format!("Failed to read file at {:?}: {}", path, e),
          })
      }
      FlowValue::Url { url, .. } => fetch_remote_media(url.trim()).await.map(|(bytes, _)| bytes),
      _ => Err(YanshiError::NodeInputError {
        message: format!("Unsupported FlowValue type for source '{}'", source),
      }),
    };
  }

  let trimmed = source.trim();
  if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
    return fetch_remote_media(trimmed).await.map(|(bytes, _)| bytes);
  }

  let resolved = resolve_local_media_path(std::path::Path::new(trimmed))?;
  tokio::fs::read(&resolved)
    .await
    .map_err(|e| YanshiError::NodeInputError {
      message: format!("Failed to read file at {}: {}", trimmed, e),
    })
}

#[cfg(test)]
mod tests {
  use super::*;
  use yanshi_core::async_node::AsyncNodeInputs;

  #[tokio::test]
  async fn load_bytes_from_source_blocks_loopback_and_metadata_ssrf() {
    let inputs = AsyncNodeInputs::new();
    for blocked in [
      "http://127.0.0.1:9/secret.wav",
      "http://169.254.169.254/latest/meta-data/",
    ] {
      let err = load_bytes_from_source(blocked, &inputs)
        .await
        .expect_err("loopback/metadata URL must be rejected before connecting");
      let msg = err.to_string().to_ascii_lowercase();
      assert!(
        msg.contains("private")
          || msg.contains("loopback")
          || msg.contains("blocked")
          || msg.contains("denied")
          || msg.contains("ssrf"),
        "expected SSRF policy rejection for {blocked}, got: {err}"
      );
    }
  }

  #[tokio::test]
  async fn load_data_uri_from_str_blocks_loopback_ssrf() {
    let err = load_data_uri_from_str("http://127.0.0.1:9/secret.png")
      .await
      .expect_err("loopback image URL must be rejected by SSRF filter");
    let msg = err.to_string().to_ascii_lowercase();
    assert!(
      msg.contains("private")
        || msg.contains("loopback")
        || msg.contains("blocked")
        || msg.contains("denied")
        || msg.contains("ssrf"),
      "expected SSRF policy rejection, got: {err}"
    );
  }

  #[tokio::test]
  async fn gateway_allowed_path_roots_blocks_host_reads_outside_artifact_root() {
    let run_dir = tempfile::tempdir().expect("run dir");
    let host_dir = tempfile::tempdir().expect("host dir");
    let inside_file = run_dir.path().join("inside.png");
    let outside_file = host_dir.path().join("secret.txt");
    tokio::fs::write(&inside_file, b"ok")
      .await
      .expect("write inside");
    tokio::fs::write(&outside_file, b"secret")
      .await
      .expect("write outside");

    yanshi_core::run_context::with_allowed_path_roots(
      Some(Vec::new()),
      yanshi_core::run_context::with_artifact_root(run_dir.path().to_path_buf(), async {
        let ok = load_data_uri_from_str(&inside_file.to_string_lossy())
          .await
          .expect("file inside run artifact root must be readable");
        assert!(ok.starts_with("data:image/png;base64,"));

        let err = load_data_uri_from_str(&outside_file.to_string_lossy())
          .await
          .expect_err("file outside run artifact root must be blocked on gateway");
        assert!(err.to_string().contains("outside this run's artifacts"));

        let json_obj = FlowValue::Json(json!({ "path": outside_file.to_string_lossy() }));
        let err_obj = load_data_uri_from_flow_value(&json_obj, "image_source")
          .await
          .expect_err("JSON {path} outside artifact root must also be blocked");
        assert!(err_obj.to_string().contains("outside this run's artifacts"));
      }),
    )
    .await;
  }

  #[tokio::test]
  async fn load_pdf_data_uri_validates_magic_header_and_blocks_ssrf() {
    let dir = tempfile::tempdir().expect("tempdir");
    let valid_pdf = dir.path().join("paper.pdf");
    let fake_pdf = dir.path().join("not_a_pdf.pdf");
    tokio::fs::write(&valid_pdf, b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n%%EOF\n")
      .await
      .expect("write valid pdf");
    tokio::fs::write(&fake_pdf, b"<html>not a pdf</html>")
      .await
      .expect("write fake pdf");

    let inputs = AsyncNodeInputs::new();
    let uri = load_pdf_data_uri(
      &FlowValue::File {
        path: valid_pdf,
        mime_type: Some("application/pdf".to_string()),
      },
      "document_source",
      &inputs,
    )
    .await
    .expect("valid local PDF loads");
    assert!(uri.starts_with("data:application/pdf;base64,JVBERi0"));

    let bad_magic = load_pdf_data_uri(
      &FlowValue::Json(json!(fake_pdf.to_string_lossy())),
      "document_source",
      &inputs,
    )
    .await
    .expect_err("non-PDF bytes must fail fast");
    assert!(bad_magic.to_string().contains("%PDF-"));

    let bad_uri = load_pdf_data_uri(
      &FlowValue::Json(json!("data:application/pdf;base64,!!!not-b64!!!")),
      "document_source",
      &inputs,
    )
    .await
    .expect_err("invalid base64 data URI must fail fast");
    assert!(bad_uri.to_string().contains("invalid base64"));

    let ssrf = load_pdf_data_uri(
      &FlowValue::Json(json!("http://127.0.0.1:9/paper.pdf")),
      "document_source",
      &inputs,
    )
    .await
    .expect_err("loopback PDF URL must be blocked by SSRF policy");
    let msg = ssrf.to_string().to_ascii_lowercase();
    assert!(
      msg.contains("private")
        || msg.contains("loopback")
        || msg.contains("blocked")
        || msg.contains("denied")
        || msg.contains("ssrf"),
      "expected SSRF policy rejection, got: {ssrf}"
    );
  }
}
