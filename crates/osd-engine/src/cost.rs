//! What the API use costs: the tokens each answer reports, priced by model.
//!
//! The prices are the list prices of OpenAI and Anthropic in US dollars, taken from the model
//! pages of their API documentation in [`PRICES_CHECKED`]. They are an estimate, not the bill:
//! discounts, taxes and later price changes are not known here.

use crate::protocol::{TranscriptionUsage, Usage as ReplyUsage};
use crate::provider::name_at_service;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// When the prices below were last checked, shown with the total so it is not mistaken for
/// the bill.
pub const PRICES_CHECKED: &str = "2026-12";

/// The model that writes down what the person says.
pub const TRANSCRIPTION_MODEL: &str = "gpt-4o-mini-transcribe";

/// A longer prompt, in tokens, costs five times as much with Claude Haiku 5.5.
const LONG_HAIKU_PROMPT: u64 = 100_000;

/// How many times the price of reading it costs to have something kept in the cache for minutes.
const KEEPING: f64 = 1.25;

/// Tokens used by one request, as the service reported them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Usage {
    /// One reply of the realtime model.
    Reply(ReplyUsage),
    /// The transcription of one piece of the person's speech, by [`TRANSCRIPTION_MODEL`].
    Transcription(TranscriptionUsage),
    /// One answer of a text model through the Responses API, pictures included in `input`.
    Text(TextUsage),
}

/// The tokens one Responses answer used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextUsage {
    /// Tokens read.
    pub input: u64,
    /// Of `input`, the tokens read from the cache.
    pub cached_input: u64,
    /// Of `input`, the tokens written to the cache.
    pub kept_input: u64,
    /// Tokens written, reasoning included.
    pub output: u64,
}

/// Prices in US dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ReplyPrices {
    text_in: f64,
    cached_text_in: f64,
    kept_for_minutes_in: f64,
    kept_for_an_hour_in: f64,
    audio_in: f64,
    cached_audio_in: f64,
    image_in: f64,
    cached_image_in: f64,
    text_out: f64,
    audio_out: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct TextPrices {
    input: f64,
    cached_input: f64,
    output: f64,
}

/// The prices of a reply to a prompt of `input` tokens.
fn reply_prices(model: &str, input: u64) -> Option<ReplyPrices> {
    if let Some(prices) = reading_prices(model, input) {
        return Some(prices);
    }
    is_model(model, "gpt-realtime-2.1").then_some(ReplyPrices {
        text_in: 4.0,
        cached_text_in: 0.4,
        kept_for_minutes_in: 4.0,
        kept_for_an_hour_in: 4.0,
        audio_in: 32.0,
        cached_audio_in: 0.4,
        image_in: 5.0,
        cached_image_in: 0.5,
        text_out: 24.0,
        audio_out: 64.0,
    })
}

/// Those of a model that neither hears nor speaks. It counts pictures as text.
fn reading_prices(model: &str, input: u64) -> Option<ReplyPrices> {
    let (read, read_from_cache, written) = if is_model(model, "claude-haiku-5-5") {
        if input > LONG_HAIKU_PROMPT { (0.5, 0.05, 2.5) } else { (0.1, 0.01, 0.5) }
    } else if is_model(model, "claude-sonnet-5-6") {
        (2.0, 0.1, 10.0)
    } else if is_model(model, "claude-opus-5-6") {
        (4.0, 0.2, 20.0)
    } else {
        let prices = text_prices(model)?;
        (prices.input, prices.cached_input, prices.output)
    };
    Some(ReplyPrices {
        text_in: read,
        cached_text_in: read_from_cache,
        kept_for_minutes_in: read * KEEPING,
        kept_for_an_hour_in: read * 2.0,
        audio_in: 0.0,
        cached_audio_in: 0.0,
        image_in: read,
        cached_image_in: read_from_cache,
        text_out: written,
        audio_out: 0.0,
    })
}

fn text_prices(model: &str) -> Option<TextPrices> {
    let (input, cached_input, output) = if is_model(model, "gpt-6-luna") {
        (0.1, 0.01, 0.5)
    } else if is_model(model, "gpt-6.1-terra") {
        (1.0, 0.05, 5.0)
    } else if is_model(model, "gpt-6.2-sol") {
        (2.0, 0.1, 10.0)
    } else {
        return None;
    };
    Some(TextPrices { input, cached_input, output })
}

/// True when `model` is `family` or one of its dated snapshots, such as `family-2026-11-02`.
/// A longer name such as `family-mini` is another model with other prices.
fn is_model(model: &str, family: &str) -> bool {
    model.strip_prefix(family).is_some_and(|rest| {
        rest.is_empty()
            || rest.strip_prefix('-').is_some_and(|date| date.starts_with(|c: char| c.is_ascii_digit()))
    })
}

/// What `usage` cost in US dollars when `model` answered, or `None` when the model's prices are
/// not known. `model` is ignored for a transcription, which has its own model.
pub fn price(model: &str, usage: &Usage) -> Option<f64> {
    let model = name_at_service(model);
    let per_million = |tokens: u64, price: f64| tokens as f64 * price / 1_000_000.0;
    match *usage {
        Usage::Reply(reply) => {
            let prices = reply_prices(model, reply.input)?;
            let d = reply.details;
            // Without details the reply cannot be split by kind, so it is not priced.
            if d == crate::protocol::UsageDetails::default() && reply.input + reply.output > 0 {
                return None;
            }
            let special = d.cached_text_in + d.kept_for_minutes_in + d.kept_for_an_hour_in;
            Some(
                per_million(d.text_in.saturating_sub(special), prices.text_in)
                    + per_million(d.cached_text_in, prices.cached_text_in)
                    + per_million(d.kept_for_minutes_in, prices.kept_for_minutes_in)
                    + per_million(d.kept_for_an_hour_in, prices.kept_for_an_hour_in)
                    + per_million(d.audio_in.saturating_sub(d.cached_audio_in), prices.audio_in)
                    + per_million(d.cached_audio_in, prices.cached_audio_in)
                    + per_million(d.image_in.saturating_sub(d.cached_image_in), prices.image_in)
                    + per_million(d.cached_image_in, prices.cached_image_in)
                    + per_million(d.text_out, prices.text_out)
                    + per_million(d.audio_out, prices.audio_out),
            )
        }
        Usage::Transcription(TranscriptionUsage { audio_in, text_in, text_out }) => {
            Some(per_million(audio_in, 3.0) + per_million(text_in, 1.25) + per_million(text_out, 5.0))
        }
        Usage::Text(TextUsage { input, cached_input, kept_input, output }) => {
            let prices = text_prices(model)?;
            Some(
                per_million(input.saturating_sub(cached_input + kept_input), prices.input)
                    + per_million(cached_input, prices.cached_input)
                    + per_million(kept_input, prices.input * KEEPING)
                    + per_million(output, prices.output),
            )
        }
    }
}

/// The usage in a Responses API answer, or `None` when it has none.
pub fn from_response(body: &Value) -> Option<TextUsage> {
    let usage = body.get("usage")?;
    let count = |pointer: &str| usage.pointer(pointer).and_then(Value::as_u64).unwrap_or(0);
    Some(TextUsage {
        input: count("/input_tokens"),
        cached_input: count("/input_tokens_details/cached_tokens"),
        kept_input: count("/input_tokens_details/cache_write_tokens"),
        output: count("/output_tokens"),
    })
}

/// The cost added up since the app started. Shared between threads.
#[derive(Debug, Default)]
pub struct Meter {
    /// Billionths of a dollar, so that the many small amounts add up without rounding.
    nanodollars: AtomicU64,
    /// Some use could not be priced, so the total is too low.
    is_partial: AtomicBool,
}

impl Meter {
    /// Adds the cost of `usage` by `model`.
    pub fn add(&self, model: &str, usage: &Usage) {
        match price(model, usage) {
            Some(dollars) => {
                // Rounded to the nearest billionth; a negative or broken amount adds nothing.
                let nanodollars = (dollars * 1e9).round();
                if nanodollars.is_finite() && nanodollars > 0.0 {
                    self.nanodollars.fetch_add(nanodollars as u64, Ordering::Relaxed);
                }
            }
            None => self.is_partial.store(true, Ordering::Relaxed),
        }
    }

    /// The total in US dollars.
    pub fn dollars(&self) -> f64 {
        self.nanodollars.load(Ordering::Relaxed) as f64 / 1e9
    }

    /// True when some use had no known price and is missing from the total.
    pub fn is_partial(&self) -> bool {
        self.is_partial.load(Ordering::Relaxed)
    }

    /// The total for the menu, such as `$0.042`: three decimals under a dollar, two above, and
    /// a `+` when some use is missing from it.
    pub fn summary(&self) -> String {
        let dollars = self.dollars();
        let amount = if dollars < 1.0 { format!("${dollars:.3}") } else { format!("${dollars:.2}") };
        if self.is_partial() { format!("{amount}+") } else { amount }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{ServerEvent, UsageDetails, parse_server_event};

    fn reply_usage(text: &str) -> ReplyUsage {
        match parse_server_event(text) {
            Some(ServerEvent::ResponseDone { usage: Some(usage), .. }) => usage,
            other => panic!("no usage in {other:?}"),
        }
    }

    #[test]
    fn a_realtime_reply_is_priced_by_kind_and_cache() {
        let usage = reply_usage(
            r#"{"type":"response.done","response":{"status":"completed","usage":{
                "input_tokens":1300000,"output_tokens":60000,
                "input_token_details":{"text_tokens":1000000,"audio_tokens":100000,"image_tokens":200000,
                    "cached_tokens_details":{"text_tokens":500000,"audio_tokens":0,"image_tokens":100000}},
                "output_token_details":{"text_tokens":10000,"audio_tokens":50000}}}}"#,
        );
        // 0.5M text at $4, 0.5M cached text at $0.4, 0.1M audio at $32, 0.1M image at $5,
        // 0.1M cached image at $0.5, 10k text out at $24, 50k audio out at $64.
        let expected = 2.0 + 0.2 + 3.2 + 0.5 + 0.05 + 0.24 + 3.2;
        let cost = price("gpt-realtime-2.1", &Usage::Reply(usage)).expect("priced");
        assert!((cost - expected).abs() < 1e-9, "{cost}");
    }

    #[test]
    fn a_claude_reply_is_priced_by_what_was_kept_and_by_the_length_of_the_prompt() {
        let cost = |details: UsageDetails| {
            let reply = ReplyUsage { input: details.text_in, output: details.text_out, details };
            price("claude-haiku-5-5", &Usage::Reply(reply)).expect("priced")
        };
        // 3k new at $0.10, 40k read back at $0.01, 5k kept for minutes at $0.125 and 2k for an
        // hour at $0.20, 1k out at $0.50.
        let short = cost(UsageDetails {
            text_in: 50_000,
            cached_text_in: 40_000,
            kept_for_minutes_in: 5_000,
            kept_for_an_hour_in: 2_000,
            text_out: 1_000,
            ..UsageDetails::default()
        });
        let expected = (0.3 + 0.4 + 0.625 + 0.4 + 0.5) / 1_000.0;
        assert!((short - expected).abs() < 1e-9, "{short}");
        let prompt = |tokens| UsageDetails { text_in: tokens, ..UsageDetails::default() };
        assert!((cost(prompt(100_000)) - 0.01).abs() < 1e-9);
        assert!((cost(prompt(200_000)) - 0.1).abs() < 1e-9, "long prompts cost five times as much");
    }

    #[test]
    fn a_gpt_reply_is_priced_the_same_by_either_name() {
        let details = UsageDetails {
            text_in: 12_000,
            cached_text_in: 4_000,
            kept_for_minutes_in: 7_000,
            text_out: 1_000,
            ..UsageDetails::default()
        };
        let reply = Usage::Reply(ReplyUsage { input: 12_000, output: 1_000, details });
        // 1k new, 4k read back and 7k kept, 1k out: at $1, $0.05, $1.25 and $5, or twice that.
        let terra = (1.0 + 0.2 + 8.75 + 5.0) / 1_000.0;
        for (model, expected) in
            [("openai/gpt-6.1-terra", terra), ("gpt-6.1-terra", terra), ("openai/gpt-6.2-sol", terra * 2.0)]
        {
            let cost = price(model, &reply).expect("priced");
            assert!((cost - expected).abs() < 1e-9, "{model}: {cost}");
        }
        assert_eq!(price("openai/gpt-6.3-astra", &reply), None);
    }

    #[test]
    fn a_reply_without_details_is_not_priced() {
        let usage = ReplyUsage { input: 100, output: 10, details: UsageDetails::default() };
        assert_eq!(price("gpt-realtime-2.1", &Usage::Reply(usage)), None);
        assert_eq!(price("gpt-realtime-2.1", &Usage::Reply(ReplyUsage::default())), Some(0.0));
    }

    #[test]
    fn a_transcription_in_tokens_is_priced_and_one_in_seconds_is_not_read() {
        let event = r#"{"type":"conversation.item.input_audio_transcription.completed","item_id":"i","transcript":"hi",
            "usage":{"type":"tokens","input_tokens":1000000,"output_tokens":200000,
                "input_token_details":{"audio_tokens":1000000,"text_tokens":0}}}"#;
        let Some(ServerEvent::InputTranscript { usage: Some(usage), .. }) = parse_server_event(event) else {
            panic!("no usage read");
        };
        let cost = price("anything", &Usage::Transcription(usage)).expect("priced");
        assert!((cost - 4.0).abs() < 1e-9, "{cost}");
        let seconds = r#"{"type":"conversation.item.input_audio_transcription.completed","item_id":"i","transcript":"hi",
            "usage":{"type":"duration","seconds":3}}"#;
        assert!(matches!(
            parse_server_event(seconds),
            Some(ServerEvent::InputTranscript { usage: None, .. })
        ));
    }

    #[test]
    fn a_responses_answer_is_priced() {
        let body = serde_json::json!({ "usage": { "input_tokens": 3_000_000, "input_tokens_details": { "cached_tokens": 1_000_000, "cache_write_tokens": 1_000_000 }, "output_tokens": 1_000_000 } });
        let cost = price("gpt-6-luna", &Usage::Text(from_response(&body).expect("usage"))).expect("priced");
        assert!((cost - (0.1 + 0.01 + 0.125 + 0.5)).abs() < 1e-9, "{cost}");
        assert_eq!(from_response(&serde_json::json!({})), None);
    }

    #[test]
    fn snapshots_share_prices_but_other_models_do_not() {
        assert!(is_model("gpt-realtime-2.1", "gpt-realtime-2.1"));
        assert!(is_model("gpt-realtime-2.1-2026-11-02", "gpt-realtime-2.1"));
        assert!(!is_model("gpt-realtime-2.1-mini", "gpt-realtime-2.1"));
        assert!(!is_model("gpt-realtime-2", "gpt-realtime-2.1"));
    }

    #[test]
    fn the_meter_adds_up_and_marks_unpriced_use() {
        let meter = Meter::default();
        assert_eq!(meter.summary(), "$0.000");
        let text = Usage::Text(TextUsage { input: 1_000_000, ..TextUsage::default() });
        meter.add("gpt-6-luna", &text);
        meter.add("gpt-6-luna", &text);
        assert_eq!(meter.summary(), "$0.200");
        meter.add("some-other-model", &text);
        assert!(meter.is_partial());
        assert_eq!(meter.summary(), "$0.200+");
        meter.add("gpt-6-luna", &Usage::Text(TextUsage { output: 3_000_000, ..TextUsage::default() }));
        assert_eq!(meter.dollars(), 1.7);
        assert!(meter.summary().starts_with("$1.70"));
    }
}
