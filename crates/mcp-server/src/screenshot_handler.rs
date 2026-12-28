//! MCP handler for `page_screenshot` (viewport, element-cropped, full-page, and annotated).

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use browser_core::BrowserHandle;
use browser_domain::{BrowserError, DocumentRevision, ElementId, ScreenshotLimits, TabId};
use browser_engine::{ScreenshotAnnotation, ScreenshotFormat, ScreenshotOptions};
use rmcp::model::{CallToolResult, ContentBlock, JsonObject};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::handlers::{parse_args, require_handle};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageScreenshotArgs {
    tab_id: String,
    format: Option<String>,
    element_id: Option<String>,
    expected_revision: Option<DocumentRevision>,
    #[serde(default)]
    full_page: bool,
    #[serde(default)]
    annotate: bool,
}

pub(crate) async fn handle_page_screenshot(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageScreenshotArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let format = match args.format.as_deref().unwrap_or("png") {
        "png" => ScreenshotFormat::Png,
        "jpeg" => ScreenshotFormat::Jpeg,
        other => {
            return Err(BrowserError::InvalidArgument {
                message: format!("invalid screenshot format: {other}"),
            });
        }
    };
    let element_id = args
        .element_id
        .as_deref()
        .map(ElementId::parse)
        .transpose()?;
    if element_id.is_some() && args.full_page {
        return Err(BrowserError::InvalidArgument {
            message: "element_id and full_page are mutually exclusive".to_owned(),
        });
    }
    if element_id.is_some() && args.expected_revision.is_none() {
        return Err(BrowserError::InvalidArgument {
            message: "expected_revision is required when element_id is provided".to_owned(),
        });
    }
    let handle = require_handle(handle)?;
    let data = handle
        .capture_screenshot(
            tab_id,
            element_id,
            args.expected_revision,
            ScreenshotOptions {
                format,
                limits: ScreenshotLimits::default(),
                full_page: args.full_page,
                annotate: args.annotate,
                ..Default::default()
            },
        )
        .await?;
    let mime_type = match data.format {
        ScreenshotFormat::Png => "image/png",
        ScreenshotFormat::Jpeg => "image/jpeg",
    };
    let encoded = BASE64_STANDARD.encode(&data.bytes);
    let mut blocks = vec![ContentBlock::image(encoded, mime_type)];
    if args.annotate || data.truncated || !data.warnings.is_empty() {
        let meta = build_metadata_json(
            args.annotate,
            data.width,
            data.height,
            data.document_revision,
            &data.annotations,
            data.truncated,
            &data.warnings,
        );
        blocks.push(ContentBlock::text(meta.to_string()));
    }
    Ok(CallToolResult::success(blocks))
}

fn build_metadata_json(
    annotate: bool,
    width: u32,
    height: u32,
    document_revision: Option<DocumentRevision>,
    annotations: &[ScreenshotAnnotation],
    truncated: bool,
    warnings: &[String],
) -> Value {
    let mut meta = serde_json::Map::new();
    meta.insert("width".to_owned(), json!(width));
    meta.insert("height".to_owned(), json!(height));
    if annotate {
        if let Some(rev) = document_revision {
            meta.insert("document_revision".to_owned(), json!(rev.value()));
        }
        let entries: Vec<Value> = annotations.iter().map(annotation_to_json).collect();
        meta.insert("annotations".to_owned(), Value::Array(entries));
    }
    if truncated || !warnings.is_empty() {
        meta.insert("truncated".to_owned(), json!(truncated));
        meta.insert("warnings".to_owned(), json!(warnings));
    }
    Value::Object(meta)
}

fn annotation_to_json(a: &ScreenshotAnnotation) -> Value {
    let mut entry = json!({
        "element_id": a.element_id,
        "role": a.role,
        "bounding_box": {
            "x": a.x,
            "y": a.y,
            "width": a.width,
            "height": a.height,
        },
        "badge": {
            "x": a.badge_x,
            "y": a.badge_y,
            "width": a.badge_width,
            "height": a.badge_height,
        },
    });
    if let Some(name) = &a.name {
        if let Some(obj) = entry.as_object_mut() {
            obj.insert("name".to_owned(), json!(name));
        }
    }
    entry
}
