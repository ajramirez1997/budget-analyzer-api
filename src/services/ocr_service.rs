use std::env;

use regex::Regex;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use time::Date;
use uuid::Uuid;

use crate::{
    errors::AppError,
    repositories::{category_repository, receipt_repository},
    services::{app_settings_service, receipt_service::sniff_mime_type, storage_service},
};

/// Individual line item extracted from a receipt.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedItem {
    pub name: String,
    pub quantity: Decimal,
    pub unit_price: Decimal,
    pub line_total: Decimal,
}

/// Serializes the extracted date as a `YYYY-MM-DD` string — the `time` crate's
/// default JSON form is a `[year, day-of-year]` array, which the UI cannot read.
fn serialize_date<S: serde::Serializer>(
    date: &Option<Date>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match date {
        Some(date) => {
            // The well-known ISO format needs no `format_description::parse`.
            let formatted = date
                .format(&time::format_description::well_known::Iso8601::DATE)
                .unwrap_or_else(|_| "0000-01-01".to_owned());
            serializer.serialize_str(&formatted)
        }
        None => serializer.serialize_none(),
    }
}

/// Structured data extracted from a receipt.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedReceipt {
    pub merchant: Option<String>,
    #[serde(serialize_with = "serialize_date")]
    pub date: Option<Date>,
    #[serde(rename = "total")]
    pub total_amount: Option<Decimal>,
    pub currency: Option<String>,
    pub items: Vec<ExtractedItem>,
    pub payment_method: Option<String>,
    pub category_suggestion: Option<String>,
    /// Per-field confidence (0-1) reported by the AI, e.g.
    /// `{"merchant": 0.95, "total": 0.7}` — surfaced as "check this" hints.
    pub confidence: Option<serde_json::Value>,
}

impl ExtractedReceipt {
    /// Creates an empty extracted receipt.
    pub fn new() -> Self {
        Self {
            merchant: None,
            date: None,
            total_amount: None,
            currency: None,
            items: Vec::new(),
            payment_method: None,
            category_suggestion: None,
            confidence: None,
        }
    }
}

impl Default for ExtractedReceipt {
    fn default() -> Self {
        Self::new()
    }
}

/// Uploader-provided context passed to the AI extraction: their own expense
/// description and notes (authoritative — the AI may use them for the
/// category suggestion and item naming but never replaces them) and the
/// user's real category names to pick from.
#[derive(Debug, Clone, Default)]
pub struct ExtractionContext {
    pub description: Option<String>,
    pub notes: Option<String>,
    pub category_names: Vec<String>,
}

/// Trait for OCR providers. Implementations can be swapped based on configuration.
#[async_trait::async_trait]
pub trait OcrProvider: Send + Sync {
    /// Extract raw text from the receipt file bytes.
    async fn extract_text(&self, file_data: &[u8]) -> Result<String, AppError>;

    /// Extract structured receipt data from raw OCR text.
    async fn extract_structured(&self, text: &str) -> Result<ExtractedReceipt, AppError>;

    /// Reads the receipt file bytes directly with a vision model, returning
    /// `(raw transcription, structured data)` from a single call. Providers
    /// without image support return `Ok(None)` and the pipeline falls back to
    /// text-based OCR.
    async fn extract_structured_from_image(
        &self,
        _file_data: &[u8],
        _context: &ExtractionContext,
    ) -> Result<Option<(String, ExtractedReceipt)>, AppError> {
        Ok(None)
    }
}

/// Google Cloud Vision OCR provider (feature-gated).
#[cfg(feature = "cloud_vision")]
pub struct CloudVisionOcrProvider {
    client: reqwest::Client,
    api_key: String,
}

#[cfg(feature = "cloud_vision")]
impl CloudVisionOcrProvider {
    pub fn new(api_key: String) -> Self {
        Self {
            client: reqwest::Client::new(),
            api_key,
        }
    }
}

#[cfg(feature = "cloud_vision")]
#[async_trait::async_trait]
impl OcrProvider for CloudVisionOcrProvider {
    async fn extract_text(&self, file_data: &[u8]) -> Result<String, AppError> {
        use base64::{Engine as _, engine::general_purpose::STANDARD};

        let base64_image = STANDARD.encode(file_data);

        let request = serde_json::json!({
            "requests": [{
                "image": { "content": base64_image },
                "features": [{ "type": "DOCUMENT_TEXT_DETECTION" }]
            }]
        });

        let response = self
            .client
            .post(format!(
                "https://vision.googleapis.com/v1/images:annotate?key={}",
                self.api_key
            ))
            .json(&request)
            .send()
            .await
            .map_err(|_| AppError::Internal)?;

        let json: serde_json::Value = response.json().await.map_err(|_| AppError::Internal)?;

        // Extract text from Cloud Vision response
        if let Some(responses) = json.get("responses").and_then(|r| r.as_array())
            && let Some(first) = responses.first()
            && let Some(text_annotations) = first.get("textAnnotations").and_then(|t| t.as_array())
            && let Some(full_text) = text_annotations.first().and_then(|t| t.get("description"))
        {
            return Ok(full_text.as_str().unwrap_or("").to_string());
        }

        Ok(String::new())
    }

    async fn extract_structured(&self, text: &str) -> Result<ExtractedReceipt, AppError> {
        // Use regex parsing as fallback
        parse_receipt_text(text)
    }
}

/// Mock OCR provider for testing - returns predefined responses.
#[derive(Clone, Default)]
pub struct MockOcrProvider {
    pub mock_text: Option<String>,
    pub mock_structured: Option<ExtractedReceipt>,
}

#[async_trait::async_trait]
impl OcrProvider for MockOcrProvider {
    async fn extract_text(&self, _file_data: &[u8]) -> Result<String, AppError> {
        if let Some(text) = &self.mock_text {
            Ok(text.clone())
        } else {
            Ok(default_mock_text())
        }
    }

    async fn extract_structured(&self, _text: &str) -> Result<ExtractedReceipt, AppError> {
        if let Some(structured) = &self.mock_structured {
            Ok(structured.clone())
        } else {
            Ok(default_mock_structured())
        }
    }
}

/// Default mock text for testing.
fn default_mock_text() -> String {
    "Sample Receipt\nTest Merchant\n123 Main St\nDate: 2024-01-15\n\nItem 1          1 x $10.00 = $10.00\nItem 2          2 x $5.50  = $11.00\n\nTotal: $21.00\nPayment: Visa".to_string()
}

/// Default mock structured data for testing.
fn default_mock_structured() -> ExtractedReceipt {
    ExtractedReceipt {
        merchant: Some("Test Merchant".to_string()),
        date: Some(Date::from_calendar_date(2024, time::Month::January, 15).unwrap()),
        total_amount: Some(Decimal::new(2100, 2)),
        currency: Some("USD".to_string()),
        items: vec![
            ExtractedItem {
                name: "Item 1".to_string(),
                quantity: Decimal::ONE,
                unit_price: Decimal::new(1000, 2),
                line_total: Decimal::new(1000, 2),
            },
            ExtractedItem {
                name: "Item 2".to_string(),
                quantity: Decimal::new(2, 0),
                unit_price: Decimal::new(550, 2),
                line_total: Decimal::new(1100, 2),
            },
        ],
        payment_method: Some("Visa".to_string()),
        category_suggestion: Some("Shopping".to_string()),
        confidence: Some(serde_json::json!({
            "merchant": 1.0, "total": 1.0, "date": 1.0, "payment_method": 1.0
        })),
    }
}

/// Runs a text-only chat completion through the configured AI provider
/// failover chain, returning the assistant message content. Used by the
/// insights feature; the prompt and response parsing stay with the caller.
pub async fn complete_with_failover(
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, AppError> {
    llm_extraction::complete_with_failover(system_prompt, user_prompt).await
}

/// AI vision OCR provider: a multimodal LLM reads the receipt image directly
/// and returns structured data plus a text transcription in a single call, so
/// no accuracy is lost to an OCR-to-text step.
#[derive(Clone, Default)]
pub struct AiVisionOcrProvider;

impl AiVisionOcrProvider {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl OcrProvider for AiVisionOcrProvider {
    async fn extract_text(&self, file_data: &[u8]) -> Result<String, AppError> {
        // The transcription comes with the vision extraction.
        match self
            .extract_structured_from_image(file_data, &ExtractionContext::default())
            .await?
        {
            Some((text, _)) => Ok(text),
            None => Ok(String::new()),
        }
    }

    async fn extract_structured(&self, text: &str) -> Result<ExtractedReceipt, AppError> {
        parse_receipt_text(text)
    }

    async fn extract_structured_from_image(
        &self,
        file_data: &[u8],
        context: &ExtractionContext,
    ) -> Result<Option<(String, ExtractedReceipt)>, AppError> {
        llm_extraction::extract_receipt_from_image(file_data, context)
            .await
            .map(Some)
    }
}

// ---------------------------------------------------------------------------
// AI/LLM extraction (always compiled): vision-from-image plus text-based
// structured extraction, both against an OpenAI-compatible chat API.
// ---------------------------------------------------------------------------

mod llm_extraction {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    /// Strict JSON schema the LLM must conform to. Using `response_format:
    /// { type: "json_object" } plus this schema in the system prompt gives
    /// us structured, validated output without free-text parsing.
    const EXTRACTION_SCHEMA: &str = r#"{
        "type": "object",
        "properties": {
            "merchant": {"type": "string"},
            "date": {"type": "string"},
            "total": {"type": "string"},
            "currency": {"type": "string"},
            "payment_method": {"type": "string"},
            "category_suggestion": {"type": "string"},
            "confidence": {
                "type": "object",
                "properties": {
                    "merchant": {"type": "number"},
                    "date": {"type": "number"},
                    "total": {"type": "number"},
                    "payment_method": {"type": "number"}
                }
            },
            "items": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "name": {"type": "string"},
                        "quantity": {"type": "string"},
                        "unit_price": {"type": "string"},
                        "line_total": {"type": "string"}
                    },
                    "required": ["name"]
                }
            }
        },
        "additionalProperties": false
    }"#;

    const SYSTEM_PROMPT: &str = "You extract structured expense data from receipt text.\n\
        Return ONLY valid JSON matching the schema below. Do not include any\n\
        explanation, markdown, or text outside the JSON object.\n\
        \nSchema: __SCHEMA__\n\
        \nRules:\n- merchant: the store/business name (string or null)\n- date: receipt date in YYYY-MM-DD format (string or null)\n- total: final amount paid (decimal string or null)\n- currency: ISO 4217 currency code (string or null)\n- payment_method: e.g. Cash, GCash, Visa (string or null)\n- category_suggestion: when the user message lists allowed categories, return EXACTLY one of those names verbatim; otherwise a short generic category like \"Food & Groceries\" or \"Transport\" (string or null)\n- items: array of line items, each with name, quantity, unit_price, line_total; when the receipt prints no item rows and the user message describes the expense, synthesize ONE item named from that description with quantity \"1\" and the total as unit_price/line_total\n- All monetary values as decimal strings (e.g. \"15.50\")\n- confidence: your certainty per extracted field, 0.0-1.0 (merchant, date, total, payment_method)\n- If a field cannot be determined, use null";

    /// Response from the LLM endpoint.
    #[derive(serde::Deserialize)]
    struct LlmResponse {
        choices: Vec<LlmChoice>,
    }

    #[derive(serde::Deserialize)]
    struct LlmChoice {
        message: LlmMessageResponse,
    }

    #[derive(serde::Deserialize)]
    struct LlmMessageResponse {
        content: String,
    }

    /// Calls the configured AI providers in failover order to extract
    /// structured receipt data from OCR text.
    #[allow(deprecated)]
    pub async fn extract_structured_with_ai(
        text: &str,
        context: &ExtractionContext,
    ) -> Result<ExtractedReceipt, AppError> {
        let chain = ai_chain()?;
        let client = reqwest::Client::new();

        let system_prompt = SYSTEM_PROMPT.replace("__SCHEMA__", EXTRACTION_SCHEMA);
        let user_content = format!(
            "Extract structured data from this receipt text:\n\n{}\n\n{}",
            text,
            context_block(context)
        );

        let request = serde_json::json!({
            "model": "", // filled per provider below
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": user_content },
            ],
            "temperature": 0.1,
        });

        let mut failures: Vec<String> = Vec::new();
        for provider in &chain {
            let mut provider_request = request.clone();
            provider_request["model"] = serde_json::Value::String(provider.model.clone());

            match post_chat(&client, provider, &provider_request).await {
                Ok(content) => {
                    // The text path has no separate transcript: the OCR text
                    // itself is the transcript.
                    return parse_extraction_json(&content).map(|(_, receipt)| receipt);
                }
                Err(e) => {
                    tracing::warn!("AI provider {} failed: {}", provider.label, e);
                    failures.push(format!("{}: {}", provider.label, e));
                }
            }
        }

        Err(all_providers_failed_error(&failures))
    }

    /// Default endpoint/model when the corresponding env vars are unset.
    pub(super) const DEFAULT_PRIMARY_URL: &str = "https://api.openai.com/v1/chat/completions";
    const DEFAULT_PRIMARY_MODEL: &str = "gpt-4o-mini";
    pub(super) const DEFAULT_FAILOVER_URL: &str = "https://openrouter.ai/api/v1/chat/completions";
    const DEFAULT_FAILOVER_MODEL: &str = "google/gemini-2.5-flash";

    /// One configured AI provider in the extraction failover chain.
    #[derive(Debug, Clone)]
    pub(super) struct AiProvider {
        /// Human-readable label for error messages (the model name).
        pub(super) label: String,
        pub(super) url: String,
        pub(super) api_key: String,
        pub(super) model: String,
    }

    /// Builds the provider failover chain: the primary (AI_API_KEY) first, then
    /// the optional failover (AI_FAILOVER_API_KEY). An empty chain means no AI
    /// is configured.
    pub(super) fn ai_provider_chain(
        primary_key: Option<&str>,
        primary_url: Option<&str>,
        primary_model: Option<&str>,
        failover_key: Option<&str>,
        failover_url: Option<&str>,
        failover_model: Option<&str>,
    ) -> Vec<AiProvider> {
        let mut chain = Vec::new();
        if let Some(api_key) = primary_key.map(str::trim).filter(|k| !k.is_empty()) {
            let model = primary_model
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .unwrap_or(DEFAULT_PRIMARY_MODEL);
            chain.push(AiProvider {
                label: model.to_string(),
                url: primary_url
                    .map(str::trim)
                    .filter(|u| !u.is_empty())
                    .unwrap_or(DEFAULT_PRIMARY_URL)
                    .to_string(),
                api_key: api_key.to_string(),
                model: model.to_string(),
            });
        }
        if let Some(api_key) = failover_key.map(str::trim).filter(|k| !k.is_empty()) {
            let model = failover_model
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .unwrap_or(DEFAULT_FAILOVER_MODEL);
            chain.push(AiProvider {
                label: model.to_string(),
                url: failover_url
                    .map(str::trim)
                    .filter(|u| !u.is_empty())
                    .unwrap_or(DEFAULT_FAILOVER_URL)
                    .to_string(),
                api_key: api_key.to_string(),
                model: model.to_string(),
            });
        }
        chain
    }

    /// Reads the AI env configuration and builds the failover chain.
    fn ai_chain() -> Result<Vec<AiProvider>, AppError> {
        let chain = ai_provider_chain(
            std::env::var("AI_API_KEY").ok().as_deref(),
            std::env::var("AI_PROVIDER_URL").ok().as_deref(),
            std::env::var("AI_MODEL").ok().as_deref(),
            std::env::var("AI_FAILOVER_API_KEY").ok().as_deref(),
            std::env::var("AI_FAILOVER_URL").ok().as_deref(),
            std::env::var("AI_FAILOVER_MODEL").ok().as_deref(),
        );
        if chain.is_empty() {
            return Err(ai_error(
                "No AI provider configured. Set AI_API_KEY (primary) or AI_FAILOVER_API_KEY (failover).",
            ));
        }
        Ok(chain)
    }

    /// POSTs one chat completion and returns the assistant message content.
    async fn post_chat(
        client: &reqwest::Client,
        provider: &AiProvider,
        request: &serde_json::Value,
    ) -> Result<String, AppError> {
        let response = client
            .post(&provider.url)
            .bearer_auth(&provider.api_key)
            .json(request)
            .timeout(std::time::Duration::from_secs(60))
            .send()
            .await
            .map_err(|e| ai_error(format!("LLM request failed: {}", e)))?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(ai_error(format!("LLM API returned {}: {}", status, body)));
        }

        let llm_resp: LlmResponse = response
            .json()
            .await
            .map_err(|e| ai_error(format!("Failed to parse LLM response: {}", e)))?;

        llm_resp
            .choices
            .first()
            .map(|c| c.message.content.clone())
            .ok_or_else(|| ai_error("LLM returned no choices"))
    }

    /// Builds the error for a fully exhausted failover chain, listing every
    /// provider's reason.
    pub(super) fn all_providers_failed_error(failures: &[String]) -> AppError {
        ai_error(format!("All AI providers failed — {}", failures.join("; ")))
    }

    /// Runs a text-only chat completion through the provider failover chain.
    pub(super) async fn complete_with_failover(
        system_prompt: &str,
        user_prompt: &str,
    ) -> Result<String, AppError> {
        let chain = ai_chain()?;
        let client = reqwest::Client::new();

        let mut failures: Vec<String> = Vec::new();
        for provider in &chain {
            let request = serde_json::json!({
                "model": provider.model,
                "messages": [
                    { "role": "system", "content": system_prompt },
                    { "role": "user", "content": user_prompt },
                ],
                "temperature": 0.4,
            });

            match post_chat(&client, provider, &request).await {
                Ok(content) => return Ok(content),
                Err(e) => {
                    tracing::warn!("AI provider {} failed: {}", provider.label, e);
                    failures.push(format!("{}: {}", provider.label, e));
                }
            }
        }

        Err(all_providers_failed_error(&failures))
    }

    /// Pulls the first JSON object out of a model response, tolerating
    /// markdown fences or stray prose around it.
    fn extract_json_object(content: &str) -> Result<&str, AppError> {
        let start = content
            .find('{')
            .ok_or_else(|| ai_error("no JSON object found"))?;
        let end = content
            .rfind('}')
            .ok_or_else(|| ai_error("no JSON object found"))?;
        if end < start {
            return Err(ai_error("malformed JSON object"));
        }
        Ok(&content[start..=end])
    }

    /// Maps a parsed extraction JSON object onto `ExtractedReceipt`.
    #[allow(deprecated)]
    fn extracted_from_json_value(parsed: &serde_json::Value) -> ExtractedReceipt {
        let merchant = parsed
            .get("merchant")
            .and_then(|v| v.as_str())
            .map(|s| s.to_owned());
        let date = parsed
            .get("date")
            .and_then(|v| v.as_str())
            .and_then(parse_iso_date);
        let total = parsed
            .get("total")
            .and_then(|v| v.as_str())
            .and_then(super::parse_amount_token);
        let currency = parsed
            .get("currency")
            .and_then(|v| v.as_str())
            .map(|s| s.to_owned());
        let payment_method = parsed
            .get("payment_method")
            .and_then(|v| v.as_str())
            .map(|s| s.to_owned());
        let category_suggestion = parsed
            .get("category_suggestion")
            .and_then(|v| v.as_str())
            .map(|s| s.to_owned());
        let confidence = parsed.get("confidence").cloned();

        let mut items = Vec::new();
        if let Some(items_arr) = parsed.get("items").and_then(|v| v.as_array()) {
            for item_val in items_arr {
                let name = item_val
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned();
                let quantity = item_val
                    .get("quantity")
                    .and_then(|v| v.as_str())
                    .and_then(super::parse_amount_token)
                    .unwrap_or(Decimal::ONE);
                let unit_price = item_val
                    .get("unit_price")
                    .and_then(|v| v.as_str())
                    .and_then(super::parse_amount_token)
                    .unwrap_or(Decimal::ZERO);
                let line_total = item_val
                    .get("line_total")
                    .and_then(|v| v.as_str())
                    .and_then(super::parse_amount_token)
                    .unwrap_or(quantity * unit_price);
                items.push(ExtractedItem {
                    name,
                    quantity,
                    unit_price,
                    line_total,
                });
            }
        }

        ExtractedReceipt {
            merchant,
            date,
            total_amount: total,
            currency,
            items,
            payment_method,
            category_suggestion,
            confidence,
        }
    }

    /// Accepts `YYYY-MM-DD`, RFC 3339 timestamps, and common printed formats
    /// like "December 1, 2026" or "01/12/2026".
    #[allow(deprecated)]
    fn parse_iso_date(value: &str) -> Option<Date> {
        Date::parse(value, &time::format_description::well_known::Rfc3339)
            .ok()
            .or_else(|| super::parse_date_flexible(value))
    }

    /// Parses an extraction response into the transcription plus the
    /// structured receipt.
    #[allow(deprecated)]
    pub(super) fn parse_extraction_json(
        content: &str,
    ) -> Result<(String, ExtractedReceipt), AppError> {
        let json_text = extract_json_object(content)?;
        let parsed: serde_json::Value = serde_json::from_str(json_text)
            .map_err(|e| ai_error(format!("LLM returned invalid JSON: {}", e)))?;

        let raw_text = parsed
            .get("raw_text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned();
        Ok((raw_text, extracted_from_json_value(&parsed)))
    }

    /// Builds the uploader-context block appended to the user message when
    /// any of it is present.
    fn context_block(context: &ExtractionContext) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(description) = context.description.as_deref().filter(|v| !v.is_empty()) {
            parts.push(format!(
                "The uploader described this expense as: \"{description}\""
            ));
        }
        if let Some(notes) = context.notes.as_deref().filter(|v| !v.is_empty()) {
            parts.push(format!("Uploader notes: \"{notes}\""));
        }
        if !context.category_names.is_empty() {
            let names = context
                .category_names
                .iter()
                .map(|name| format!("\"{name}\""))
                .collect::<Vec<_>>()
                .join(", ");
            parts.push(format!("Allowed categories: [{names}]"));
        }
        if parts.is_empty() {
            return String::new();
        }
        format!(
            "User-provided context (authoritative — never invent or replace it):\n{}",
            parts.join("\n")
        )
    }

    /// Sends the receipt image to the configured AI providers in failover
    /// order and returns `(transcription, structured data)` from the first
    /// successful call.
    pub(super) async fn extract_receipt_from_image(
        file_data: &[u8],
        context: &ExtractionContext,
    ) -> Result<(String, ExtractedReceipt), AppError> {
        let chain = ai_chain()?;
        let client = reqwest::Client::new();

        let mime = super::sniff_mime_type(file_data).ok_or_else(|| {
            ai_error("Receipt file content is not a recognizable JPEG, PNG, WebP, or PDF")
        })?;
        let base64_image = STANDARD.encode(file_data);

        let mut failures: Vec<String> = Vec::new();
        for provider in &chain {
            // OpenAI-compatible multimodal shape: images go as `image_url`
            // data URIs on every provider; PDFs use the `file` part
            // (OpenRouter/OpenAI parse the PDF server-side).
            let request = serde_json::json!({
                "model": provider.model,
                "messages": [
                    {
                        "role": "system",
                        "content": VISION_SYSTEM_PROMPT,
                    },
                    {
                        "role": "user",
                        "content": [
                            { "type": "text", "text": format!("Extract the expense data from this receipt.\n\n{}", context_block(context)) },
                            file_content_part(mime, &base64_image),
                        ],
                    },
                ],
                "temperature": 0.1,
            });

            match post_chat(&client, provider, &request).await {
                Ok(content) => return parse_extraction_json(&content),
                Err(e) => {
                    tracing::warn!("AI provider {} failed: {}", provider.label, e);
                    failures.push(format!("{}: {}", provider.label, e));
                }
            }
        }

        Err(all_providers_failed_error(&failures))
    }

    /// Builds the multimodal content part for the receipt file: images use the
    /// universal `image_url` part; PDFs use the `file` part, which OpenRouter
    /// and OpenAI parse server-side.
    fn file_content_part(mime: &str, base64_data: &str) -> serde_json::Value {
        let data_uri = format!("data:{};base64,{}", mime, base64_data);
        if mime == "application/pdf" {
            serde_json::json!({
                "type": "file",
                "file": {
                    "filename": "receipt.pdf",
                    "file_data": data_uri,
                },
            })
        } else {
            serde_json::json!({
                "type": "image_url",
                "image_url": { "url": data_uri },
            })
        }
    }

    fn ai_error(message: impl Into<String>) -> AppError {
        AppError::Validation(std::collections::BTreeMap::from([(
            "ai".to_owned(),
            vec![message.into()],
        )]))
    }

    const VISION_SYSTEM_PROMPT: &str = r#"You are a receipt data extraction engine. You receive a photo or scan of a payment receipt and must reply with ONLY a JSON object - no markdown, no explanations.

JSON schema:
{"merchant": string|null, "date": string|null, "total": string|null, "currency": string|null, "payment_method": string|null, "category_suggestion": string|null, "confidence": {"merchant": number, "date": number, "total": number, "payment_method": number}, "items": [{"name": string, "quantity": string, "unit_price": string, "line_total": string}], "raw_text": string}

Field rules:
- merchant: the store or business name; null if unreadable.
- date: the transaction date as YYYY-MM-DD; null if unreadable.
- total: the FINAL amount the customer paid as a plain decimal string like "1250.00". This is the grand total / amount due - NEVER the subtotal, the cash tendered, or the change. Read thousand separators correctly: "1,250.00" is 1250.00. null if unreadable.
- currency: ISO 4217 code from the receipt: the peso sign or "PHP" -> "PHP", "$" -> "USD", "EUR sign" -> "EUR", "£" -> "GBP", "¥" -> "JPY"; prefer a currency code printed on the receipt; null if unknown.
- payment_method: the payment method actually used, e.g. "Cash", "GCash", "Maya", "Visa", "Bank Transfer"; null if not shown.
- category_suggestion: the single best expense category for this receipt. When the user message lists allowed categories, pick EXACTLY one of those names verbatim (use the uploader's description and notes to choose); otherwise suggest a short generic category like "Food & Groceries" or "Transport"; null if truly unclear.
- items: the printed purchase rows. quantity, unit_price and line_total are decimal strings ("0.5", "89.75"); use "1" for quantity when none is printed; use "" for numbers you cannot read rather than guessing. If the receipt prints NO item rows and the user message describes the expense, synthesize exactly ONE item named from that description (shortened if very long) with quantity "1" and unit_price/line_total equal to the total. Otherwise [].
- raw_text: transcribe every printed line of the receipt, one output line per printed line, keeping numbers exactly as printed (e.g. "1,250.00").
- confidence: your certainty per extracted field on a 0.0-1.0 scale (merchant, date, total, payment_method). Print quality, unusual layouts, or partially legible digits lower the score.

Never invent values beyond the synthesized-item rule above. Use null for any field you cannot determine."#;
}

/// Try AI/LLM extraction first, fall back to regex parsing.
///
/// When `AI_API_KEY` is configured, the LLM is used for structured extraction
/// with JSON-constrained output. Otherwise, or if the LLM call fails, the
/// regex-based parser is used.
async fn extract_structured_with_fallback(
    text: &str,
    context: &ExtractionContext,
) -> Result<ExtractedReceipt, AppError> {
    match llm_extraction::extract_structured_with_ai(text, context).await {
        Ok(data) => return Ok(data),
        Err(e) => {
            tracing::warn!("AI extraction failed, falling back to regex: {}", e);
        }
    }

    // Fall back to regex-based extraction
    parse_receipt_text(text)
}

/// Configuration for OCR provider selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcrProviderType {
    AiVision,
    #[cfg(feature = "cloud_vision")]
    CloudVision,
    Mock,
}

impl std::str::FromStr for OcrProviderType {
    type Err = AppError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "ai_vision" | "vision" => Ok(OcrProviderType::AiVision),
            #[cfg(feature = "cloud_vision")]
            "cloud_vision" => Ok(OcrProviderType::CloudVision),
            "mock" => Ok(OcrProviderType::Mock),
            _ => Err(AppError::Internal),
        }
    }
}

/// Builds the OCR provider based on configuration.
pub fn build_ocr_provider(
    provider_type: OcrProviderType,
) -> Result<Box<dyn OcrProvider>, AppError> {
    match provider_type {
        OcrProviderType::AiVision => Ok(Box::new(AiVisionOcrProvider::new())),
        #[cfg(feature = "cloud_vision")]
        OcrProviderType::CloudVision => {
            let api_key =
                std::env::var("GOOGLE_CLOUD_VISION_API_KEY").map_err(|_| AppError::Internal)?;
            let provider = CloudVisionOcrProvider::new(api_key);
            Ok(Box::new(provider))
        }
        OcrProviderType::Mock => Ok(Box::new(MockOcrProvider::default())),
    }
}

/// Creates the OCR provider from the OCR_PROVIDER environment variable.
///
/// When `OCR_PROVIDER` is unset, vision AI is used automatically if
/// `AI_API_KEY` is configured; otherwise the mock provider keeps the app
/// running without any external configuration.
pub fn create_ocr_provider() -> Result<Box<dyn OcrProvider>, AppError> {
    let provider_name = env::var("OCR_PROVIDER").unwrap_or_else(|_| {
        if env::var("AI_API_KEY").is_ok() {
            "ai_vision".to_string()
        } else {
            "mock".to_string()
        }
    });
    let provider_type = provider_name.parse::<OcrProviderType>()?;
    build_ocr_provider(provider_type)
}

/// Default maximum number of OCR processing attempts before a receipt is
/// permanently marked as failed. Admin-editable via the `max_ocr_attempts`
/// app setting.
const DEFAULT_MAX_OCR_ATTEMPTS: i32 = 3;

/// Processes a receipt through the OCR pipeline.
///
/// Steps:
/// 1. Load receipt record, check attempt limit, update status to "processing"
/// 2. Run OCR to extract raw text
/// 3. Parse structured data from text (AI/regex fallback)
/// 4. Save extracted data as JSON, ocr_raw_text
/// 5. Update status to "extracted"
/// 6. If any step fails, increment attempts; if under max, leave as "failed"
///    for user retry; if at max, mark terminal failed.
pub async fn process_receipt(
    pool: &PgPool,
    receipt_id: Uuid,
    user_id: Uuid,
) -> Result<(), AppError> {
    // Load the receipt record
    let receipt = receipt_repository::find_owned(pool, user_id, receipt_id)
        .await?
        .ok_or(AppError::NotFound)?;

    // The attempt cap is admin-editable via the app settings.
    let max_attempts = app_settings_service::get_i64(pool, "max_ocr_attempts")
        .await
        .map(|value| value as i32)
        .unwrap_or(DEFAULT_MAX_OCR_ATTEMPTS);

    // Check if already processed (only allow pending or failed to be reprocessed)
    if receipt.status != "pending" && receipt.status != "failed" {
        return Err(AppError::Validation(std::collections::BTreeMap::from([(
            "receipt".to_string(),
            vec!["Receipt has already been processed".to_string()],
        )])));
    }

    // Terminal failed state: no more retries allowed
    if receipt.status == "failed" && receipt.ocr_attempts >= max_attempts {
        return Err(AppError::Validation(std::collections::BTreeMap::from([(
            "receipt".to_string(),
            vec![format!(
                "OCR processing has failed {} times. No more retries allowed.",
                max_attempts
            )],
        )])));
    }

    // Increment attempt counter
    receipt_repository::increment_ocr_attempts(pool, receipt_id, user_id).await?;

    // Update status to "processing"
    receipt_repository::update_status(pool, receipt_id, user_id, "processing").await?;

    // Get the OCR provider
    let provider = match create_ocr_provider() {
        Ok(provider) => provider,
        Err(e) => {
            // Never leave the receipt stuck in "processing" when the provider
            // cannot be built (e.g. a misconfigured OCR_PROVIDER value).
            let err_msg = format!("OCR provider unavailable: {}", e);
            receipt_repository::mark_failed(pool, receipt_id, user_id, &err_msg).await?;
            return Err(e);
        }
    };

    // Load the receipt file bytes through the configured storage provider.
    let storage = match storage_service::storage_provider() {
        Ok(storage) => storage,
        Err(e) => {
            let err_msg = format!("Storage unavailable: {}", e);
            receipt_repository::mark_failed(pool, receipt_id, user_id, &err_msg).await?;
            return Err(e);
        }
    };
    let file_data = match storage.get(&receipt.storage_key).await {
        Ok(data) => data,
        Err(AppError::NotFound) => {
            let err_msg = "Receipt file is missing from storage".to_owned();
            receipt_repository::mark_failed(pool, receipt_id, user_id, &err_msg).await?;
            return Err(AppError::NotFound);
        }
        Err(e) => {
            let err_msg = format!("Failed to read the receipt file from storage: {}", e);
            receipt_repository::mark_failed(pool, receipt_id, user_id, &err_msg).await?;
            return Err(e);
        }
    };

    // The uploader's own description/notes steer the category suggestion and
    // item naming; the user's active categories are the allowed answer set.
    let category_names = category_repository::list_active_for_user(pool, user_id)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|category| category.name)
        .collect();
    let context = ExtractionContext {
        description: receipt
            .user_description
            .clone()
            .filter(|value| !value.trim().is_empty()),
        notes: receipt
            .user_notes
            .clone()
            .filter(|value| !value.trim().is_empty()),
        category_names,
    };

    // Vision-capable providers read the image directly in a single AI call —
    // no accuracy is lost to an OCR-to-text step. Other providers run text
    // OCR first and parse/extract from the transcript.
    let (ocr_text, extracted) = match provider
        .extract_structured_from_image(&file_data, &context)
        .await
    {
        Ok(Some((text, structured))) => (text, structured),
        Ok(None) => {
            // Step 1: Extract raw text via OCR
            let ocr_text = match provider.extract_text(&file_data).await {
                Ok(text) => text,
                Err(e) => {
                    let err_msg = format!("OCR extraction failed: {}", e);
                    receipt_repository::mark_failed(pool, receipt_id, user_id, &err_msg).await?;
                    return Err(e);
                }
            };

            // Step 2: Extract structured data from OCR text
            // Tries AI/LLM text extraction first (when AI_API_KEY configured),
            // then falls back to regex-based parsing.
            let extracted = match extract_structured_with_fallback(&ocr_text, &context).await {
                Ok(data) => data,
                Err(e) => {
                    let err_msg = format!("Structured extraction failed: {}", e);
                    receipt_repository::mark_failed(pool, receipt_id, user_id, &err_msg).await?;
                    return Err(e);
                }
            };
            (ocr_text, extracted)
        }
        Err(e) => {
            let err_msg = format!("AI vision extraction failed: {}", e);
            receipt_repository::mark_failed(pool, receipt_id, user_id, &err_msg).await?;
            return Err(e);
        }
    };

    // Step 3: Save extracted data as JSON
    let extracted_json = serde_json::to_value(&extracted).map_err(|_e| AppError::Internal)?;

    // Update receipt with OCR results
    receipt_repository::update_with_ocr(pool, receipt_id, user_id, &ocr_text, &extracted_json)
        .await?;

    // Step 4: Create receipt items in database
    for item in &extracted.items {
        receipt_repository::create_item(
            pool,
            receipt_id,
            &item.name,
            item.quantity,
            item.unit_price,
        )
        .await?;
    }

    Ok(())
}

/// Parses receipt text using regex patterns (fallback when no AI).
/// This is a basic implementation that can be enhanced with ML/AI later.
fn parse_receipt_text(text: &str) -> Result<ExtractedReceipt, AppError> {
    let mut receipt = ExtractedReceipt {
        merchant: None,
        date: None,
        total_amount: None,
        currency: None,
        items: Vec::new(),
        payment_method: None,
        category_suggestion: None,
        confidence: None,
    };

    // Try to extract merchant (first non-empty line, or known patterns)
    receipt.merchant = extract_merchant(text);

    // Try to extract date
    receipt.date = extract_date(text);

    // Try to extract total amount and currency
    if let Some((amount, currency)) = extract_total(text) {
        receipt.total_amount = Some(amount);
        receipt.currency = Some(currency);
    }

    // Try to extract line items
    receipt.items = extract_items(text);

    // Try to extract payment method
    receipt.payment_method = extract_payment_method(text);

    // Suggest category based on merchant
    receipt.category_suggestion = suggest_category(&receipt);

    Ok(receipt)
}

fn extract_merchant(text: &str) -> Option<String> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();

    // First non-empty line is often the merchant
    if let Some(first) = lines.first() {
        // Filter out common non-merchant first lines
        let lower = first.to_lowercase();
        if !lower.contains("receipt")
            && !lower.contains("invoice")
            && !lower.contains("date")
            && !lower.contains("time")
            && !lower.starts_with("#")
            && first.len() > 2
            && first.len() < 100
        {
            return Some(first.to_string());
        }
    }

    None
}

fn extract_date(text: &str) -> Option<Date> {
    // Common date patterns
    let patterns = [
        r#"(\d{4}[-/]\d{2}[-/]\d{2})"#, // YYYY-MM-DD or YYYY/MM/DD
        r#"(\d{2}[-/]\d{2}[-/]\d{4})"#, // MM/DD/YYYY or DD/MM/YYYY
        r#"(\d{2}[-/]\d{2}[-/]\d{2})"#, // MM/DD/YY or DD/MM/YY
        r#"(\d{1,2}\s+(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)[a-z]*\s+\d{4})"#, // DD Mon YYYY
    ];

    for pattern in &patterns {
        let re = Regex::new(pattern).ok()?;
        if let Some(cap) = re.captures(text)
            && let Some(date_str) = cap.get(1)
            && let Some(date) = parse_date_flexible(date_str.as_str())
        {
            return Some(date);
        }
    }
    None
}

#[allow(deprecated)]
fn parse_date_flexible(s: &str) -> Option<Date> {
    let formats = [
        "[year]-[month]-[day]",
        "[year]/[month]/[day]",
        "[month]/[day]/[year]",
        "[day]/[month]/[year]",
        "[month]/[day]/[year]",
        "[day]/[month]/[year]",
        "[day] [month repr:short] [year]",
        "[day] [month repr:long] [year]",
        "[month repr:short] [day] [year]",
        "[month repr:long] [day] [year]",
        "[month repr:short] [day], [year]",
        "[month repr:long] [day], [year]",
    ];

    for fmt_str in &formats {
        if let Ok(fmt) = time::format_description::parse(fmt_str)
            && let Ok(date) = Date::parse(s, &fmt)
        {
            return Some(date);
        }
    }
    None
}

/// Amount tokens: thousands-separated ("1,250.00", "1.250,00"), plain
/// decimals ("21.00", "0.5"), or bare integers ("1250").
const AMOUNT_PATTERN: &str = r"\d{1,3}(?:[.,]\d{3})*(?:[.,]\d{1,2})?|\d+[.,]\d{1,2}|\d+";

/// Detects the receipt currency from symbols and printed ISO codes.
/// PHP is the default: the app is Philippine-first and peso receipts often
/// print no ISO code.
fn detect_currency(text: &str) -> &'static str {
    let lower = text.to_lowercase();
    if text.contains('₱') || lower.contains("php") {
        "PHP"
    } else if text.contains('€') || lower.contains("eur") {
        "EUR"
    } else if text.contains('£') || lower.contains("gbp") {
        "GBP"
    } else if text.contains('¥') {
        "JPY"
    } else if text.contains('$') || lower.contains("usd") {
        "USD"
    } else {
        "PHP"
    }
}

/// Lines naming a non-total amount must never feed the total extraction.
fn is_non_total_amount_line(lower: &str) -> bool {
    lower.contains("subtotal")
        || lower.contains("sub total")
        || lower.contains("sub-total")
        || lower.contains("cash")
        || lower.contains("change")
        || lower.contains("tendered")
        || lower.contains("payment")
        || lower.contains("points")
        || lower.contains("saved")
        || lower.contains("discount")
        || lower.contains("items")
        || lower.contains("qty")
        || lower.contains("quantity")
}

/// Words that mark the final amount on a receipt line.
fn is_total_cue(lower: &str) -> bool {
    lower.contains("total")
        || lower.contains("amount due")
        || lower.contains("amount payable")
        || lower.contains("balance due")
}

/// Finds the amount-like tokens in a line with their byte offsets.
fn find_amount_tokens(line: &str) -> Vec<(usize, usize, &str)> {
    let Ok(re) = Regex::new(AMOUNT_PATTERN) else {
        return Vec::new();
    };
    re.find_iter(line)
        .map(|m| (m.start(), m.end(), m.as_str()))
        .collect()
}

/// The last amount token in a line — totals are right-aligned, so the
/// rightmost number wins.
fn last_amount_in_line(line: &str) -> Option<Decimal> {
    find_amount_tokens(line)
        .into_iter()
        .next_back()
        .and_then(|(_, _, token)| parse_amount_token(token))
}

/// Parses an amount token, treating the rightmost separator as the decimal
/// mark and every other one as a thousands separator: "1,250.00" → 1250.00,
/// "1.250,00" → 1250.00, "1,250" → 1250, "21,00" → 21.00, "0.5" → 0.5.
fn parse_amount_token(token: &str) -> Option<Decimal> {
    use std::str::FromStr;

    let trimmed = token.trim();
    if trimmed.is_empty() {
        return None;
    }

    let last_comma = trimmed.rfind(',');
    let last_dot = trimmed.rfind('.');
    let (thousands, decimal) = match (last_comma, last_dot) {
        (Some(c), Some(d)) => {
            // The rightmost separator is the decimal mark.
            if c > d {
                (Some('.'), Some(','))
            } else {
                (Some(','), Some('.'))
            }
        }
        (Some(_), None) => {
            // Comma only: a trailing two-digit group is a decimal fraction,
            // anything else is a thousands separator.
            let digits_after = trimmed.len() - trimmed.rfind(',').unwrap() - 1;
            if digits_after == 2 {
                (None, Some(','))
            } else {
                (Some(','), None)
            }
        }
        (None, Some(dot)) => {
            // Dot only: a trailing three-digit group on a longer number is a
            // thousands separator ("1.250"), otherwise a decimal ("21.00").
            let digits_after = trimmed.len() - dot - 1;
            if digits_after == 3 && trimmed.len() > 4 {
                (Some('.'), None)
            } else {
                (None, Some('.'))
            }
        }
        (None, None) => (None, None),
    };

    let mut cleaned = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if Some(ch) == thousands {
            continue;
        }
        if Some(ch) == decimal {
            cleaned.push('.');
        } else if ch.is_ascii_digit() {
            cleaned.push(ch);
        } else {
            return None;
        }
    }

    Decimal::from_str(&cleaned).ok()
}

fn extract_total(text: &str) -> Option<(Decimal, String)> {
    let currency = detect_currency(text);
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();

    // Totals live near the bottom of the receipt, so scan bottom-up.
    for (index, line) in lines.iter().enumerate().rev() {
        let lower = line.to_lowercase();
        if is_non_total_amount_line(&lower) || !is_total_cue(&lower) {
            continue;
        }

        // The amount is usually on the cue line itself (right-aligned); some
        // receipts print the amount on the line below the label.
        if let Some(amount) = last_amount_in_line(line) {
            return Some((amount, currency.to_string()));
        }
        if let Some(below) = lines.get(index + 1)
            && let Some(amount) = last_amount_in_line(below)
        {
            return Some((amount, currency.to_string()));
        }
    }
    None
}

fn extract_items(text: &str) -> Vec<ExtractedItem> {
    let mut items = Vec::new();

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let lower = line.to_lowercase();
        // Skip header/footer/summary lines; they are not purchase rows.
        if lower.contains("total")
            || lower.contains("amount")
            || lower.contains("subtotal")
            || lower.contains("sub total")
            || lower.contains("sub-total")
            || lower.contains("cash")
            || lower.contains("change")
            || lower.contains("tendered")
            || lower.contains("vat")
            || lower.contains("tax")
            || lower.contains("discount")
            || lower.contains("balance")
            || lower.contains("receipt")
            || lower.contains("invoice")
        {
            continue;
        }

        let tokens = find_amount_tokens(line);
        // A purchase row ends in at least two amounts (unit price, line total)
        // or three (quantity, unit price, line total).
        let (quantity, unit_price, line_total, first_trailing_start) = match tokens.len() {
            3 => {
                let qty = parse_amount_token(tokens[0].2).unwrap_or(Decimal::ONE);
                let unit = parse_amount_token(tokens[1].2).unwrap_or(Decimal::ZERO);
                let total = parse_amount_token(tokens[2].2).unwrap_or(unit * qty);
                (qty, unit, total, tokens[0].0)
            }
            2 => {
                let unit = parse_amount_token(tokens[0].2).unwrap_or(Decimal::ZERO);
                let total = parse_amount_token(tokens[1].2).unwrap_or(unit);
                (Decimal::ONE, unit, total, tokens[0].0)
            }
            _ => continue,
        };

        // The name is everything before the first trailing amount token,
        // cleaned of column separators. Some receipts print the quantity
        // first ("1 Coke 25.00 25.00"), so fall back to the text between the
        // first two tokens.
        let raw_name = &line[..first_trailing_start];
        let mut name = clean_item_name(raw_name);
        if name.is_empty() && tokens.len() >= 3 {
            let between = &line[tokens[0].1..tokens[1].0];
            name = clean_item_name(between);
        }
        // A name must carry at least one letter — pure-number lines are noise.
        if name.is_empty() || !name.chars().any(char::is_alphabetic) {
            continue;
        }

        items.push(ExtractedItem {
            name: name.to_string(),
            quantity,
            unit_price,
            line_total,
        });
    }

    items
}

/// Strips layout noise around an extracted item name.
fn clean_item_name(raw: &str) -> &str {
    raw.trim_matches(|c: char| {
        c.is_whitespace()
            || c == 'x'
            || c == 'X'
            || c == '*'
            || c == '='
            || c == '×'
            || c == '·'
            || "₱$€£¥".contains(c)
    })
}

fn extract_payment_method(text: &str) -> Option<String> {
    let patterns = [
        r#"(?i)\b(visa|mastercard|amex|american express|discover)\b"#,
        r#"(?i)\b(credit|debit)\s*(?:card)?\b"#,
        r#"(?i)\b(cash|check|cheque)\b"#,
        r#"(?i)\b(apple pay|google pay|samsung pay)\b"#,
    ];

    for pattern in &patterns {
        let re = Regex::new(pattern).ok()?;
        if let Some(cap) = re.find(text) {
            return Some(cap.as_str().to_string());
        }
    }
    None
}

fn suggest_category(receipt: &ExtractedReceipt) -> Option<String> {
    let merchant = receipt.merchant.as_deref().unwrap_or("").to_lowercase();

    // Simple keyword-based categorization (with word boundaries for common false positives)
    if merchant.contains("grocery")
        || merchant.contains("supermarket")
        || merchant.contains("market")
    {
        return Some("Groceries".to_string());
    }
    if merchant.contains("restaurant")
        || merchant.contains("cafe")
        || merchant.contains("coffee")
        || merchant.contains("bistro")
    {
        return Some("Dining".to_string());
    }
    if merchant.contains("gas")
        || merchant.contains("fuel")
        || merchant.contains("station")
        || merchant.contains("shell")
        || merchant.contains("bp ")
        || merchant.contains("exxon")
    {
        return Some("Transport".to_string());
    }
    if merchant.contains("pharmacy")
        || merchant.contains("drug")
        || merchant.contains("health")
        || merchant.contains("cvs")
        || merchant.contains("walgreens")
    {
        return Some("Healthcare".to_string());
    }
    // Use word boundaries for "shop" and "store" to avoid false positives like "Unknown Store"
    if merchant.contains("amazon")
        || regex::Regex::new(r"\bshop\b").unwrap().is_match(&merchant)
        || regex::Regex::new(r"\bstore\b").unwrap().is_match(&merchant)
        || merchant.contains("target")
        || merchant.contains("walmart")
    {
        return Some("Shopping".to_string());
    }
    if merchant.contains("uber") || merchant.contains("lyft") || merchant.contains("taxi") {
        return Some("Transport".to_string());
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn test_extracted_receipt_new() {
        let receipt = ExtractedReceipt::new();
        assert!(receipt.merchant.is_none());
        assert!(receipt.items.is_empty());
    }

    #[test]
    fn test_parse_decimal_flexible() {
        // Test through extract_total
        let text = "Total: $25.50";
        let result = extract_total(text);
        assert_eq!(result, Some((dec!(25.50), "USD".to_string())));

        let text = "Total: €25,50";
        let result = extract_total(text);
        assert_eq!(result, Some((dec!(25.50), "EUR".to_string())));
    }

    #[test]
    fn test_parse_amount_token() {
        // Thousands separators never destroy the amount.
        assert_eq!(parse_amount_token("1,250.00"), Some(dec!(1250.00)));
        assert_eq!(parse_amount_token("1.250,00"), Some(dec!(1250.00)));
        assert_eq!(parse_amount_token("1,250"), Some(dec!(1250)));
        assert_eq!(parse_amount_token("1.250"), Some(dec!(1250)));
        assert_eq!(parse_amount_token("12,345,678.90"), Some(dec!(12345678.90)));
        // Plain decimals.
        assert_eq!(parse_amount_token("21.00"), Some(dec!(21.00)));
        assert_eq!(parse_amount_token("21,00"), Some(dec!(21.00)));
        assert_eq!(parse_amount_token("0.5"), Some(dec!(0.5)));
        assert_eq!(parse_amount_token("1250"), Some(dec!(1250)));
        // Non-numeric input is rejected.
        assert_eq!(parse_amount_token(""), None);
        assert_eq!(parse_amount_token("abc"), None);
    }

    #[test]
    fn test_extract_total_peso_thousands() {
        // The old parser turned "1,250.00" into 1.25 and defaulted to USD.
        let text = "MERCHANDISE\nGRAND TOTAL ₱1,250.00\nCASH 1,500.00\nCHANGE 250.00";
        let result = extract_total(text);
        assert_eq!(result, Some((dec!(1250.00), "PHP".to_string())));
    }

    #[test]
    fn test_extract_total_prefers_grand_total_over_subtotal() {
        let text = "Subtotal: 100.00\nVAT 12.00\nTOTAL: 112.00";
        let result = extract_total(text);
        assert_eq!(result, Some((dec!(112.00), "PHP".to_string())));
    }

    #[test]
    fn test_extract_total_ignores_cash_and_change() {
        let text = "TOTAL 112.00\nCASH 200.00\nCHANGE 88.00";
        let result = extract_total(text);
        assert_eq!(result, Some((dec!(112.00), "PHP".to_string())));
    }

    #[test]
    fn test_extract_total_amount_on_line_below_label() {
        let text = "SUBTOTAL   100.00\nTOTAL\n1,250.00";
        let result = extract_total(text);
        assert_eq!(result, Some((dec!(1250.00), "PHP".to_string())));
    }

    #[test]
    fn test_extract_total_amount_due() {
        let text = "AMOUNT DUE ₱89.75";
        let result = extract_total(text);
        assert_eq!(result, Some((dec!(89.75), "PHP".to_string())));
    }

    #[test]
    fn test_extract_items_skips_summary_lines() {
        let text = "Rice 1 x 50.00 = 50.00\nEggs 2 x 15.50 = 31.00\nTOTAL 81.00\nCASH 100.00";
        let items = extract_items(text);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "Rice");
        assert_eq!(items[0].quantity, dec!(1));
        assert_eq!(items[0].unit_price, dec!(50.00));
        assert_eq!(items[0].line_total, dec!(50.00));
        assert_eq!(items[1].name, "Eggs");
        assert_eq!(items[1].quantity, dec!(2));
        assert_eq!(items[1].unit_price, dec!(15.50));
        assert_eq!(items[1].line_total, dec!(31.00));
    }

    #[test]
    fn test_extract_items_leading_quantity_layout() {
        // Some receipts print the quantity first, before the name.
        let text = "1 Coke 25.00 25.00\n2 Bread 18.00 36.00";
        let items = extract_items(text);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "Coke");
        assert_eq!(items[0].quantity, dec!(1));
        assert_eq!(items[0].unit_price, dec!(25.00));
        assert_eq!(items[0].line_total, dec!(25.00));
        assert_eq!(items[1].name, "Bread");
        assert_eq!(items[1].quantity, dec!(2));
        assert_eq!(items[1].unit_price, dec!(18.00));
        assert_eq!(items[1].line_total, dec!(36.00));
    }

    #[test]
    fn test_parse_extraction_json_vision_shape() {
        let content = r#"Here is the extraction:
        {"merchant": "Mini Mart", "date": "2026-12-01", "total": "1,250.00",
         "currency": "PHP", "payment_method": "Cash",
         "items": [{"name": "Rice", "quantity": "1", "unit_price": "50.00", "line_total": "50.00"}],
         "raw_text": "MINI MART\nGRAND TOTAL 1,250.00"}"#;

        let (raw_text, receipt) = llm_extraction::parse_extraction_json(content).unwrap();
        assert!(raw_text.contains("MINI MART"));
        assert_eq!(receipt.merchant.as_deref(), Some("Mini Mart"));
        assert_eq!(receipt.total_amount, Some(dec!(1250.00)));
        assert_eq!(receipt.currency.as_deref(), Some("PHP"));
        assert_eq!(receipt.items.len(), 1);
        assert_eq!(receipt.items[0].name, "Rice");
    }

    #[test]
    fn extracted_receipt_serializes_date_as_iso_string() {
        let receipt = ExtractedReceipt {
            date: Some(Date::from_calendar_date(2026, time::Month::December, 10).unwrap()),
            ..Default::default()
        };
        let value = serde_json::to_value(&receipt).expect("serialize extracted receipt");
        assert_eq!(value["date"], serde_json::json!("2026-12-10"));
    }

    #[test]
    fn test_ai_provider_chain_primary_only() {
        let chain = llm_extraction::ai_provider_chain(
            Some(" key1 "),
            Some("https://example.com/v1"),
            Some("test-model"),
            None,
            None,
            None,
        );
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0].api_key, "key1");
        assert_eq!(chain[0].url, "https://example.com/v1");
        assert_eq!(chain[0].model, "test-model");
        assert_eq!(chain[0].label, "test-model");
    }

    #[test]
    fn test_ai_provider_chain_with_failover() {
        let chain = llm_extraction::ai_provider_chain(
            Some("k1"),
            None,
            None,
            Some("k2"),
            None,
            Some("google/gemini-2.5-flash"),
        );
        assert_eq!(chain.len(), 2);
        // Primary falls back to its defaults when URL/model are unset.
        assert_eq!(chain[0].model, "gpt-4o-mini");
        assert_eq!(chain[0].url, llm_extraction::DEFAULT_PRIMARY_URL);
        // Failover defaults to OpenRouter.
        assert_eq!(chain[1].model, "google/gemini-2.5-flash");
        assert_eq!(chain[1].url, llm_extraction::DEFAULT_FAILOVER_URL);
    }

    #[test]
    fn test_ai_provider_chain_empty_when_no_keys() {
        let chain = llm_extraction::ai_provider_chain(None, None, None, None, None, None);
        assert!(chain.is_empty());
        // Blank keys count as unset.
        let chain = llm_extraction::ai_provider_chain(Some("  "), None, None, Some(""), None, None);
        assert!(chain.is_empty());
    }

    #[test]
    fn test_all_providers_failed_error_lists_each_reason() {
        let error = llm_extraction::all_providers_failed_error(&[
            "gemini-3.8-flash: LLM API returned 429 Too Many Requests".to_string(),
            "google/gemini-2.5-flash: LLM request failed: timeout".to_string(),
        ]);
        let AppError::Validation(errors) = error else {
            panic!("expected validation error");
        };
        let message = errors["ai"].join(" ");
        assert!(message.contains("All AI providers failed"));
        assert!(message.contains("gemini-3.8-flash: LLM API returned 429"));
        assert!(message.contains("google/gemini-2.5-flash: LLM request failed: timeout"));
    }

    #[test]
    fn test_extract_date() {
        let date = extract_date("Date: 2024-01-15").unwrap();
        assert_eq!(date.year(), 2024);
        assert_eq!(date.month() as u8, 1);
        assert_eq!(date.day(), 15);

        let date = extract_date("01/15/2024").unwrap();
        assert_eq!(date.year(), 2024);
        assert_eq!(date.month() as u8, 1);
        assert_eq!(date.day(), 15);
    }

    #[test]
    fn test_suggest_category() {
        let mut receipt = ExtractedReceipt::new();
        receipt.merchant = Some("Supermarket Grocery".to_string());
        assert_eq!(suggest_category(&receipt), Some("Groceries".to_string()));

        receipt.merchant = Some("Coffee Shop".to_string());
        assert_eq!(suggest_category(&receipt), Some("Dining".to_string()));

        receipt.merchant = Some("Gas Station".to_string());
        assert_eq!(suggest_category(&receipt), Some("Transport".to_string()));

        receipt.merchant = Some("Unknown Store".to_string());
        assert_eq!(suggest_category(&receipt), Some("Shopping".to_string()));

        receipt.merchant = Some("Unknown".to_string());
        assert_eq!(suggest_category(&receipt), None);
    }

    #[tokio::test]
    async fn test_mock_provider() {
        let provider = MockOcrProvider::default();
        let text = provider.extract_text(b"fake-image-bytes").await.unwrap();
        assert!(text.contains("Test Merchant"));

        let structured = provider.extract_structured("any text").await.unwrap();
        assert_eq!(structured.merchant, Some("Test Merchant".to_string()));
    }
}
