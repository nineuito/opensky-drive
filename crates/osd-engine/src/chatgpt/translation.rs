//! The engine keeps a conversation in the form Claude takes it in. This turns it into the form
//! of OpenAI's Responses API, and what that writes back again.

use crate::local::Failure;
use crate::protocol::ToolSpec;
use anthropic::types::beta::messages::{
    BetaContentBlockParam, BetaImageBlockParamSource, BetaMessageContentParam, BetaMessageParam,
    BetaMessageStreamEvent, BetaToolResultBlockParam, BetaToolResultBlockParamContent,
    BetaToolResultBlockParamContentItem,
};
use serde_json::{Value, json};

/// The instructions and the tools as the first items of a conversation. There the service keeps
/// them for the requests that go on from it, which it does not with the fields meant for them.
pub fn preamble(instructions: &str, tools: &[ToolSpec]) -> Vec<Value> {
    let tools: Vec<_> = tools
        .iter()
        .map(|ToolSpec { name, description, parameters }| {
            json!({ "type": "function", "name": name, "description": description, "parameters": parameters,
                "strict": false })
        })
        .collect();
    vec![
        message("developer", vec![json!({ "type": "input_text", "text": instructions })]),
        json!({ "type": "additional_tools", "role": "developer", "tools": tools }),
    ]
}

/// The messages of a conversation as items.
pub fn items(messages: &[BetaMessageParam]) -> Vec<Value> {
    messages.iter().flat_map(message_items).collect()
}

fn message_items(told: &BetaMessageParam) -> Vec<Value> {
    let content = told.content();
    let blocks = match content.as_deref() {
        Some(BetaMessageContentParam::Blocks(blocks)) => blocks.as_slice(),
        Some(BetaMessageContentParam::Text(text)) => return vec![said(told, text, true)],
        _ => return Vec::new(),
    };
    let calls = |block: &BetaContentBlockParam| matches!(block, BetaContentBlockParam::ToolUse(_));
    let is_final = !blocks.iter().any(calls);
    let (mut items, mut parts) = (Vec::new(), Vec::new());
    for block in blocks {
        match block {
            BetaContentBlockParam::Text(text) if matches!(told, BetaMessageParam::Assistant(_)) => {
                items.push(said(told, &text.text, is_final));
            }
            BetaContentBlockParam::Text(text) => parts.push(text_part(&text.text)),
            BetaContentBlockParam::Image(image) => parts.extend(picture(&image.source)),
            BetaContentBlockParam::ToolResult(result) => items.push(report(result)),
            BetaContentBlockParam::ToolUse(call) => items.push(json!({
                "type": "function_call", "call_id": call.id, "name": call.name,
                "arguments": call.input.to_string(),
            })),
            // The model's thoughts belong to the service that wrote them.
            _ => {}
        }
    }
    if !parts.is_empty() {
        items.push(message("user", parts));
    }
    items
}

/// A text by the person or the app, or one the model wrote: `is_final` when it is an answer and
/// not a remark before a call.
fn said(told: &BetaMessageParam, text: &str, is_final: bool) -> Value {
    if !matches!(told, BetaMessageParam::Assistant(_)) {
        return message("user", vec![text_part(text)]);
    }
    let mut item = message("assistant", vec![json!({ "type": "output_text", "text": text })]);
    item["phase"] = json!(if is_final { "final_answer" } else { "commentary" });
    item
}

/// The outcome of a call.
fn report(result: &BetaToolResultBlockParam) -> Value {
    let parts = match &result.content {
        Some(BetaToolResultBlockParamContent::Blocks(items)) => items
            .iter()
            .filter_map(|item| match item {
                BetaToolResultBlockParamContentItem::Text(text) => Some(text_part(&text.text)),
                BetaToolResultBlockParamContentItem::Image(image) => picture(&image.source),
                _ => None,
            })
            .collect(),
        Some(BetaToolResultBlockParamContent::Text(text)) => vec![text_part(text)],
        _ => Vec::new(),
    };
    json!({ "type": "function_call_output", "call_id": result.tool_use_id, "output": parts })
}

fn message(role: &str, content: Vec<Value>) -> Value {
    json!({ "type": "message", "role": role, "content": content })
}

pub fn text_part(text: &str) -> Value {
    json!({ "type": "input_text", "text": text })
}

/// A picture in the size it was taken in, so that positions in it are exact.
pub fn picture_part(jpeg_in_base64: &str) -> Value {
    let address = format!("data:image/jpeg;base64,{jpeg_in_base64}");
    json!({ "type": "input_image", "image_url": address, "detail": "original" })
}

fn picture(source: &BetaImageBlockParamSource) -> Option<Value> {
    match source {
        BetaImageBlockParamSource::Base64(source) => Some(picture_part(&source.data)),
        _ => None,
    }
}

/// Which part of a response is being written: its item and, in that, its text.
type Part = (u64, Option<u64>);

/// Turns the events of one response into those of a reply.
#[derive(Debug, Default)]
pub struct Translator {
    /// The part under way.
    open: Option<Part>,
    /// How many parts were begun.
    begun: u64,
    has_call: bool,
    is_declined: bool,
}

impl Translator {
    /// What `event` means for the reply.
    ///
    /// # Errors
    /// Returns why the response failed, or an error for an event that cannot be what it says.
    pub fn read(&mut self, event: &Value) -> Result<Vec<BetaMessageStreamEvent>, Failure> {
        let mut told = Vec::new();
        let item = event["output_index"].as_u64().unwrap_or_default();
        match event["type"].as_str().unwrap_or_default() {
            "response.created" => told.push(begun(&event["response"])),
            "response.output_item.added" if event["item"]["type"] == "function_call" => {
                self.has_call = true;
                let (id, name) = (&event["item"]["call_id"], &event["item"]["name"]);
                let block = json!({ "type": "tool_use", "id": id, "name": name, "input": {},
                    "caller": { "type": "direct" } });
                self.begin((item, None), block, &mut told);
            }
            "response.function_call_arguments.delta" => {
                told.push(self.more(json!({ "type": "input_json_delta", "partial_json": event["delta"] })));
            }
            "response.output_text.delta" => {
                let part = (item, event["content_index"].as_u64());
                if self.open != Some(part) {
                    self.begin(part, json!({ "type": "text", "text": "", "citations": null }), &mut told);
                }
                told.push(self.more(json!({ "type": "text_delta", "text": event["delta"] })));
            }
            "response.refusal.delta" => self.is_declined = true,
            "response.output_item.done" => self.end(&mut told),
            "response.completed" | "response.incomplete" => {
                self.end(&mut told);
                told.extend(self.finished(&event["response"]));
            }
            "response.failed" => return Err(failure(&event["response"]["error"])),
            "error" => return Err(failure(&event["error"])),
            _ => {}
        }
        told.into_iter()
            .map(|event| {
                serde_json::from_value(event).map_err(|_| {
                    Failure::Passing("the service sent something that cannot be read".to_owned())
                })
            })
            .collect()
    }

    fn begin(&mut self, part: Part, block: Value, told: &mut Vec<Value>) {
        self.end(told);
        self.open = Some(part);
        self.begun += 1;
        told.push(json!({ "type": "content_block_start", "index": self.place(), "content_block": block }));
    }

    fn more(&self, delta: Value) -> Value {
        json!({ "type": "content_block_delta", "index": self.place(), "delta": delta })
    }

    fn end(&mut self, told: &mut Vec<Value>) {
        if self.open.take().is_some() {
            told.push(json!({ "type": "content_block_stop", "index": self.place() }));
        }
    }

    /// The number of the part begun last.
    fn place(&self) -> u64 {
        self.begun.saturating_sub(1)
    }

    /// The end of the reply, with why it ended and the tokens it took.
    fn finished(&self, response: &Value) -> [Value; 2] {
        let reason = match response["incomplete_details"]["reason"].as_str() {
            _ if self.is_declined => "refusal",
            Some("content_filter") => "refusal",
            Some(_) => "max_tokens",
            None if self.has_call => "tool_use",
            None => "end_turn",
        };
        let count = |path: &str| response["usage"].pointer(path).and_then(Value::as_u64).unwrap_or_default();
        let from_cache = count("/input_tokens_details/cached_tokens");
        let into_cache = count("/input_tokens_details/cache_write_tokens");
        let usage = json!({
            "input_tokens": count("/input_tokens").saturating_sub(from_cache + into_cache),
            "cache_read_input_tokens": from_cache,
            "cache_creation_input_tokens": into_cache,
            "output_tokens": count("/output_tokens"),
        });
        [
            json!({ "type": "message_delta", "context_management": null, "usage": usage,
                "delta": { "stop_reason": reason, "stop_sequence": null, "container": null,
                    "stop_details": null } }),
            json!({ "type": "message_stop" }),
        ]
    }
}

fn begun(response: &Value) -> Value {
    json!({ "type": "message_start", "message": {
        "id": response["id"], "type": "message", "role": "assistant", "model": response["model"], "content": [],
        "stop_reason": null, "stop_sequence": null, "stop_details": null, "container": null,
        "context_management": null, "diagnostics": null, "usage": { "input_tokens": 0, "output_tokens": 0 },
    } })
}

/// What an error of the service means.
pub fn failure(error: &Value) -> Failure {
    let code = error["code"].as_str().unwrap_or_default();
    let reason: String = error["message"].as_str().unwrap_or(code).chars().take(300).collect();
    match code {
        // The connection has reached its age, and what it remembered goes with it.
        "previous_response_not_found" | "websocket_connection_limit_reached" => Failure::ThreadLost,
        "invalid_api_key" => Failure::InvalidKey,
        "credit_balance_exhausted"
        | "billing_not_active"
        | "organization_spend_limit_exceeded"
        | "project_spend_limit_exceeded"
        | "api_key_spend_limit_exceeded"
        | "organization_usage_limit_exceeded" => Failure::OutOfCredit,
        "model_not_found" => Failure::Other(reason),
        "subscription_sharing_usage_limit_exceeded" => Failure::PlanUsedUp,
        "subscription_sharing_user_not_eligible"
        | "subscription_sharing_route_not_supported"
        | "chatpass_v2_scope_not_authorized"
        | "chatpass_v2_invalid_authorization_context" => Failure::PlanRefused(reason),
        _ if error["type"] == "insufficient_quota" => Failure::OutOfCredit,
        _ if error["type"] == "invalid_request_error" => Failure::Other(reason),
        _ => Failure::Passing(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::{Translator, items, preamble};
    use crate::local::Failure;
    use crate::protocol::ToolSpec;
    use anthropic::streaming::BetaMessageAccumulator;
    use anthropic::types::beta::messages::{BetaMessage, BetaMessageParam};
    use serde_json::{Value, json};

    fn told(messages: Value) -> Value {
        let messages: Vec<BetaMessageParam> = serde_json::from_value(messages).expect("messages");
        Value::Array(items(&messages))
    }

    fn picture(data: &str) -> Value {
        json!({ "type": "image", "source": { "type": "base64", "media_type": "image/jpeg", "data": data } })
    }

    #[test]
    fn what_the_person_says_goes_with_the_picture_in_its_own_size() {
        let words =
            json!([{ "role": "user", "content": [picture("/9g="), { "type": "text", "text": "Привіт" }] }]);
        let part = json!({ "type": "input_image", "image_url": "data:image/jpeg;base64,/9g=", "detail": "original" });
        assert_eq!(
            told(words),
            json!([{ "type": "message", "role": "user",
                "content": [part, { "type": "input_text", "text": "Привіт" }] }])
        );
    }

    #[test]
    fn a_call_and_its_report_keep_their_order_and_their_id() {
        let conversation = json!([
            { "role": "assistant", "content": [
                { "type": "thinking", "thinking": "hm", "signature": "s" },
                { "type": "text", "text": "Зараз." },
                { "type": "tool_use", "id": "call_1", "name": "act", "input": { "commands": "click 1 2" } },
            ] },
            { "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "call_1",
                  "content": [{ "type": "text", "text": "Done." }, picture("/9g=")] },
                { "type": "text", "text": "А тепер?" },
            ] },
            { "role": "assistant", "content": "Готово." },
        ]);
        let told = told(conversation);
        let kinds: Vec<_> = told.as_array().into_iter().flatten().map(|item| item["type"].clone()).collect();
        assert_eq!(kinds, ["message", "function_call", "function_call_output", "message", "message"]);
        assert_eq!(told[0]["phase"], "commentary");
        assert_eq!(told[1]["call_id"], "call_1");
        assert_eq!(told[1]["arguments"], "{\"commands\":\"click 1 2\"}");
        assert!(told[1].get("id").is_none(), "an id would call for thoughts that are gone");
        assert_eq!(told[2]["call_id"], "call_1");
        assert_eq!(told[2]["output"][0], json!({ "type": "input_text", "text": "Done." }));
        assert_eq!(told[2]["output"][1]["type"], "input_image");
        assert_eq!(told[3]["content"][0]["text"], "А тепер?");
        assert_eq!(
            (&told[4]["phase"], &told[4]["content"][0]["type"]),
            (&json!("final_answer"), &json!("output_text"))
        );
        assert!(!told.to_string().contains("hm"));
    }

    #[test]
    fn a_conversation_begins_with_the_instructions_and_the_tools() {
        let tool = ToolSpec {
            name: "act".to_owned(),
            description: "Acts.".to_owned(),
            parameters: json!({ "type": "object" }),
        };
        let first = Value::Array(preamble("Help.", &[tool]));
        assert_eq!(first[0]["role"], "developer");
        assert_eq!(first[0]["content"][0]["text"], "Help.");
        assert_eq!((&first[1]["type"], &first[1]["role"]), (&json!("additional_tools"), &json!("developer")));
        assert_eq!(first[1]["tools"][0]["name"], "act");
        assert_eq!(first[1]["tools"][0]["parameters"], json!({ "type": "object" }));
    }

    /// The reply these events make up.
    fn reply(events: &[Value]) -> Result<BetaMessage, Failure> {
        let (mut translator, mut reply) = (Translator::default(), BetaMessageAccumulator::default());
        for event in events {
            for event in translator.read(event)? {
                reply.push(&event);
            }
        }
        reply.finish().map_err(|error| Failure::Other(error.to_string()))
    }

    fn created() -> Value {
        json!({ "type": "response.created", "response": { "id": "resp_1", "model": "gpt-6-luna" } })
    }

    fn completed() -> Value {
        json!({ "type": "response.completed", "response": { "id": "resp_1", "usage": {
            "input_tokens": 100, "input_tokens_details": { "cached_tokens": 60, "cache_write_tokens": 30 },
            "output_tokens": 7 } } })
    }

    #[test]
    fn a_response_with_thoughts_words_and_two_calls_becomes_one_reply() {
        let call = |index: u64, id: &str| {
            json!({ "type": "response.output_item.added", "output_index": index,
                "item": { "type": "function_call", "call_id": id, "name": "act", "arguments": "" } })
        };
        let arguments = |index: u64, delta: &str| json!({ "type": "response.function_call_arguments.delta", "output_index": index, "delta": delta });
        let done =
            |index: u64| json!({ "type": "response.output_item.done", "output_index": index, "item": {} });
        let words = |delta: &str| json!({ "type": "response.output_text.delta", "output_index": 1, "content_index": 0, "delta": delta });
        let reply = reply(&[
            created(),
            json!({ "type": "response.in_progress", "response": {} }),
            json!({ "type": "response.output_item.added", "output_index": 0, "item": { "type": "reasoning" } }),
            done(0),
            json!({ "type": "response.output_item.added", "output_index": 1, "item": { "type": "message" } }),
            words("Зараз "),
            words("зроблю."),
            done(1),
            call(2, "call_1"),
            arguments(2, "{\"commands\":"),
            arguments(2, "\"click 1 2\"}"),
            json!({ "type": "response.function_call_arguments.done", "output_index": 2, "arguments": "{}" }),
            done(2),
            call(3, "call_2"),
            arguments(3, "{}"),
            done(3),
            completed(),
        ]);
        let reply = serde_json::to_value(reply.expect("a reply")).expect("json");
        assert_eq!(reply["id"], "resp_1");
        assert_eq!(reply["stop_reason"], "tool_use");
        assert_eq!(reply["content"][0]["text"], "Зараз зроблю.");
        assert_eq!(reply["content"][1]["id"], "call_1");
        assert_eq!(reply["content"][1]["input"], json!({ "commands": "click 1 2" }));
        assert_eq!(reply["content"][2]["id"], "call_2");
        assert_eq!(reply["content"].as_array().map(Vec::len), Some(3));
        assert_eq!(reply["usage"]["input_tokens"], 10);
        assert_eq!(reply["usage"]["cache_read_input_tokens"], 60);
        assert_eq!(reply["usage"]["cache_creation_input_tokens"], 30);
        assert_eq!(reply["usage"]["output_tokens"], 7);
    }

    #[test]
    fn a_response_ends_as_it_did() {
        let reason = |events: &[Value]| {
            let all: Vec<_> = std::iter::once(created()).chain(events.iter().cloned()).collect();
            reply(&all).ok()?.stop_reason.map(|reason| reason.as_str().to_owned())
        };
        let incomplete = |reason: &str| json!({ "type": "response.incomplete", "response": { "incomplete_details": { "reason": reason } } });
        assert_eq!(reason(&[completed()]).as_deref(), Some("end_turn"));
        assert_eq!(reason(&[incomplete("max_output_tokens")]).as_deref(), Some("max_tokens"));
        assert_eq!(reason(&[incomplete("content_filter")]).as_deref(), Some("refusal"));
        let refusal = json!({ "type": "response.refusal.delta", "output_index": 0, "delta": "No." });
        assert_eq!(reason(&[refusal, completed()]).as_deref(), Some("refusal"));
    }

    #[test]
    fn the_codes_of_a_failure_are_told_apart() {
        let failed = |code: &str, kind: &str| {
            let error = json!({ "type": kind, "code": code, "message": "why" });
            let told = reply(&[json!({ "type": "response.failed", "response": { "error": error } })]);
            let direct = reply(&[json!({ "type": "error", "error": error })]);
            assert_eq!(told.as_ref().err(), direct.as_ref().err());
            told.err()
        };
        assert_eq!(failed("previous_response_not_found", "invalid_request_error"), Some(Failure::ThreadLost));
        assert_eq!(failed("subscription_sharing_usage_limit_exceeded", ""), Some(Failure::PlanUsedUp));
        let refused = Some(Failure::PlanRefused("why".to_owned()));
        assert_eq!(failed("subscription_sharing_user_not_eligible", ""), refused);
        assert_eq!(failed("invalid_value", "invalid_request_error"), Some(Failure::Other("why".to_owned())));
        assert_eq!(failed("model_not_found", ""), Some(Failure::Other("why".to_owned())));
        assert_eq!(failed("server_error", "server_error"), Some(Failure::Passing("why".to_owned())));
        assert_eq!(failed("rate_limit_exceeded", ""), Some(Failure::Passing("why".to_owned())));
        assert_eq!(failed("invalid_api_key", "invalid_request_error"), Some(Failure::InvalidKey));
        assert_eq!(failed("project_spend_limit_exceeded", ""), Some(Failure::OutOfCredit));
        assert_eq!(failed("something_new", "insufficient_quota"), Some(Failure::OutOfCredit));
        let used_up = failed("subscription_sharing_usage_limit_exceeded", "insufficient_quota");
        assert_eq!(used_up, Some(Failure::PlanUsedUp));
    }
}
