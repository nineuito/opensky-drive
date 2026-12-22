//! What the model has been told and what it has answered.
//!
//! The service keeps a copy of the conversation for a while (a message thread), so that each
//! request carries only what is new. This is the original: when the copy is lost, or does not
//! hold what really happened because the person interrupted a reply, the whole goes out again.

use crate::{DisplayPicture, MAIN_DISPLAY};
use anthropic::types::beta::messages::{
    BetaBase64ImageSourceMediaType, BetaContentBlock, BetaContentBlockParam, BetaImageBlockParam,
    BetaImageBlockParamSource, BetaMessage, BetaMessageContentParam, BetaMessageParam,
    BetaMessageThreadParam, BetaStopReason, BetaTextBlockParam, BetaToolResultBlockParam,
    BetaToolResultBlockParamContent, BetaToolResultBlockParamContentItem,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use std::collections::HashSet;

/// Pictures sent again when the whole conversation is, besides the last one of each display:
/// older ones show screens long gone, and would take longer to upload than the reply takes to
/// write.
const PICTURES_RESENT: usize = 3;
/// What comes before the picture of the only display.
const SCREEN: &str = "<app_note>The screen as it is now:</app_note>";
/// What comes before the enlarged picture of a report.
const ENLARGED: &str = "Enlarged:";
/// Copies lost in a row after which the service is not trusted to keep one.
const MOST_LOSSES: u32 = 3;
/// What stands where an older picture was.
const PICTURE_GONE: &str = "(an earlier picture of the screen)";
/// What stands where the older part of a long conversation was.
const OLDER_LEFT_OUT: &str = "The conversation before this point is left out.";
/// What the model answers when nothing is asked of it.
const NOTHING_TO_SAY: &str = "...";

/// Something the model is told in words.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    /// The person said or typed it.
    Words { item_id: Option<String>, text: String },
    /// The app reports it. With `about`, it explains the words with that id.
    Note { about: Option<String>, text: String },
}

/// How a call went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallReport {
    /// The call.
    pub call_id: String,
    /// What happened, in words.
    pub report: String,
    /// The screen after it, when there is only one display.
    pub picture: Option<Vec<u8>>,
    /// An enlarged part of it.
    pub zoom: Option<Vec<u8>>,
}

impl CallReport {
    /// A report without a picture.
    pub fn in_words(call_id: String, report: &str) -> Self {
        Self { call_id, report: report.to_owned(), picture: None, zoom: None }
    }
}

/// What happened since the last request.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct News {
    reports: Vec<CallReport>,
    /// What there is to know along with it, such as the time.
    now: Option<String>,
    /// The latest picture of the display the person works on, unless a report has a later one.
    screen: Option<DisplayPicture>,
    /// The latest pictures of the other displays.
    others: Vec<DisplayPicture>,
    items: Vec<Item>,
}

impl News {
    /// Adds a picture of the display the person works on.
    fn see(&mut self, picture: DisplayPicture) {
        let number = picture.number;
        if let Some(before) = self.screen.replace(picture) {
            put(&mut self.others, before);
        }
        self.others.retain(|known| known.number != number);
    }

    /// Adds a picture of another display.
    fn see_other(&mut self, picture: DisplayPicture) {
        match &mut self.screen {
            Some(screen) if screen.number == picture.number => *screen = picture,
            _ => put(&mut self.others, picture),
        }
    }
}

/// A request that is not answered yet.
#[derive(Debug)]
struct Asked {
    news: News,
    /// How many messages there were before it.
    before: usize,
}

/// Adds a picture of a display to `pictures` in place of an earlier one of it.
fn put(pictures: &mut Vec<DisplayPicture>, picture: DisplayPicture) {
    pictures.retain(|known| known.number != picture.number);
    pictures.push(picture);
    pictures.sort_by_key(|known| known.number);
}

/// The service's copy of the conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Thread {
    /// The id of the last answer in it.
    last_answer: String,
    /// How many of the messages it holds.
    held: usize,
}

/// What to send for the next answer.
#[derive(Debug, Clone)]
pub struct Request {
    /// The messages the service does not have yet.
    pub messages: Vec<BetaMessageParam>,
    /// Whether they go on from its copy or start a new one. `None` when it keeps no copies.
    pub thread: Option<BetaMessageThreadParam>,
    /// They are the whole conversation, so the instructions and the tools go with them.
    pub is_whole: bool,
}

/// The conversation so far.
#[derive(Debug, Default)]
pub struct Conversation {
    messages: Vec<BetaMessageParam>,
    news: News,
    asked: Option<Asked>,
    thread: Option<Thread>,
    /// The last picture sent of each display. It is sent only when the display changes, so the
    /// last one may be far back.
    seen: Vec<DisplayPicture>,
    /// The display the person worked on at the last request.
    in_use: Option<u32>,
    /// How many times in a row the service had lost its copy.
    losses: u32,
    /// The service keeps no copy, so everything goes out each time.
    is_unkept: bool,
}

impl Conversation {
    /// Adds words of the person's that were heard, under an id they can be taken back by.
    pub fn hear(&mut self, item_id: String, text: String) {
        if !text.is_empty() {
            self.news.items.push(Item::Words { item_id: Some(item_id), text });
        }
    }

    /// Adds words the person typed or that need no id.
    pub fn read(&mut self, text: String) {
        self.news.items.push(Item::Words { item_id: None, text });
    }

    /// Takes back words that were heard but not meant for the assistant, and what the app
    /// reported about them, if they were not sent.
    pub fn forget(&mut self, item_id: &str) {
        self.news.items.retain(|item| {
            let (Item::Words { item_id: id, .. } | Item::Note { about: id, .. }) = item;
            id.as_deref() != Some(item_id)
        });
    }

    /// Adds something the app reports.
    pub fn note(&mut self, text: String) {
        self.news.items.push(Item::Note { about: None, text });
    }

    /// Adds something the app reports about the words with this id.
    pub fn note_about(&mut self, item_id: String, text: String) {
        self.news.items.push(Item::Note { about: Some(item_id), text });
    }

    /// Adds what became of the last answer, ahead of anything said since.
    pub fn note_on_answer(&mut self, text: String) {
        self.news.items.insert(0, Item::Note { about: None, text });
    }

    /// Adds a picture of the display the person works on. Only the latest of each display is
    /// sent.
    pub fn see(&mut self, picture: DisplayPicture) {
        self.news.see(picture);
    }

    /// Adds a picture of another display. Only the latest of each is sent.
    pub fn see_other(&mut self, picture: DisplayPicture) {
        self.news.see_other(picture);
    }

    /// Notes what there is to know at the next request. Only the latest is sent.
    pub fn know(&mut self, text: String) {
        self.news.now = Some(text);
    }

    /// Adds how a call went, with the pictures taken after it.
    pub fn report(&mut self, report: CallReport) {
        if report.picture.is_some() {
            self.news.screen = None;
        }
        self.news.reports.push(report);
    }

    /// True when there is a picture of the display the person works on that the model has not
    /// seen.
    pub fn has_new_picture(&self) -> bool {
        self.news.screen.is_some()
    }

    /// True when something happened that the model has not answered. A picture alone asks for
    /// nothing.
    pub fn has_news(&self) -> bool {
        !self.news.reports.is_empty() || !self.news.items.is_empty()
    }

    /// The request for an answer to everything so far.
    pub fn request(&mut self) -> Request {
        let news = std::mem::take(&mut self.news);
        let reported = news.reports.iter().filter_map(|report| report.picture.clone()).map(Into::into);
        for picture in reported.chain(news.others.iter().cloned()).chain(news.screen.clone()) {
            put(&mut self.seen, picture);
        }
        let has_reported = news.reports.iter().any(|report| report.picture.is_some());
        let latest = news.screen.as_ref().map(|screen| screen.number);
        self.in_use = latest.or(has_reported.then_some(MAIN_DISPLAY)).or(self.in_use);
        let before = self.messages.len();
        self.messages.extend(messages(&news));
        self.asked = Some(Asked { news, before });
        match &self.thread {
            Some(thread) => Request {
                messages: self.messages[thread.held..].to_vec(),
                thread: Some(BetaMessageThreadParam::continue_from(&thread.last_answer)),
                is_whole: false,
            },
            None => self.whole(),
        }
    }

    /// The display in whose picture the positions of an answer to the last request are, unless
    /// they name another.
    pub fn display_in_use(&self) -> u32 {
        self.in_use.unwrap_or(MAIN_DISPLAY)
    }

    /// Takes back the last request, whose answer is no longer wanted: what it told is news
    /// again. The service goes on from its copy as if it had never been asked, unless the
    /// answer `was_complete`.
    pub fn take_back(&mut self, was_complete: bool) {
        let Some(asked) = self.asked.take() else { return };
        self.messages.truncate(asked.before);
        let since = std::mem::replace(&mut self.news, asked.news);
        self.news.reports.extend(since.reports);
        self.news.items.extend(since.items);
        self.news.now = since.now.or(self.news.now.take());
        for picture in since.others {
            self.news.see_other(picture);
        }
        if let Some(screen) = since.screen {
            self.news.see(screen);
        }
        if was_complete {
            self.thread = None;
        }
    }

    /// The request that sends the whole conversation again, after the service lost its copy.
    pub fn whole(&mut self) -> Request {
        self.thread = None;
        self.shorten();
        Request {
            messages: self.messages.clone(),
            thread: (!self.is_unkept).then(BetaMessageThreadParam::create),
            is_whole: true,
        }
    }

    /// The service has no copy to go on from. When it `never` keeps one, or keeps losing it,
    /// everything is sent each time from now on.
    pub fn copy_lost(&mut self, never: bool) {
        self.thread = None;
        self.losses += 1;
        self.is_unkept |= never || self.losses >= MOST_LOSSES;
    }

    /// Adds the model's complete answer, which the service's copy now ends with.
    pub fn answered(&mut self, answer: BetaMessage) {
        self.asked = None;
        let last_answer = answer.id.clone();
        // The service does not keep an answer whose last call was cut short.
        let is_kept = !self.is_unkept
            && !(answer.stop_reason == Some(BetaStopReason::MaxTokens)
                && matches!(answer.content.last(), Some(BetaContentBlock::ToolUse(_))));
        if self.thread.take().is_some() {
            self.losses = 0;
        }
        self.messages.extend(assistant_message(answer.content));
        self.thread = is_kept.then_some(Thread { last_answer, held: self.messages.len() });
    }

    /// Adds what was written of an answer before it was cut off: its text, and the calls in
    /// `handed_over`, which the app carries out all the same.
    pub fn cut_off(&mut self, content: Vec<BetaContentBlock>, handed_over: &HashSet<String>) {
        self.asked = None;
        let kept = content.into_iter().filter(|block| match block {
            BetaContentBlock::Text(_) => true,
            BetaContentBlock::ToolUse(call) => handed_over.contains(&call.id),
            _ => false,
        });
        self.messages.extend(assistant_message(kept.collect()));
        self.thread = None;
    }

    /// Takes back everything since the last answer that asked for nothing, after the service
    /// refused to answer it.
    pub fn refused(&mut self) {
        self.asked = None;
        self.thread = None;
        while let Some(last) = self.messages.last() {
            if matches!(last, BetaMessageParam::Assistant(_)) && !has_call(last) {
                break;
            }
            self.messages.pop();
        }
    }

    /// Leaves out the older half, so that a long task stays quick to go on with.
    pub fn leave_out_older(&mut self) {
        let half = self.messages.len() / 2;
        // What is left starts with an answer, so that no report is without its call.
        let Some(first) = (half..self.messages.len())
            .find(|&index| matches!(self.messages[index], BetaMessageParam::Assistant(_)))
        else {
            return;
        };
        let mut still_there = Kept::default();
        drop_older_pictures(&mut self.messages[first..], &mut still_there);
        let mut blocks = vec![text_block(&note(OLDER_LEFT_OUT))];
        let is_in_use = |picture: &&DisplayPicture| picture.number == self.display_in_use();
        let missing = self.seen.iter().filter(|picture| !still_there.displays.contains(&picture.number));
        let (in_use, others): (Vec<_>, Vec<_>) = missing.partition(is_in_use);
        blocks.extend(others.into_iter().flat_map(|picture| labelled(picture, false)));
        blocks.extend(in_use.into_iter().flat_map(|picture| labelled(picture, true)));
        self.messages.splice(..first, [BetaMessageParam::user(blocks)]);
        self.thread = None;
    }

    /// Makes the conversation fit to be sent again: without older pictures, and without the
    /// model's private thoughts, which belong to a copy that no longer exists.
    fn shorten(&mut self) {
        drop_older_pictures(&mut self.messages, &mut Kept::default());
        for message in &mut self.messages {
            if let BetaMessageParam::Assistant(assistant) = message
                && let BetaMessageContentParam::Blocks(blocks) = &mut assistant.content
            {
                blocks.retain(|block| {
                    !matches!(
                        block,
                        BetaContentBlockParam::Thinking(_) | BetaContentBlockParam::RedactedThinking(_)
                    )
                });
            }
        }
        self.messages.retain(|message| {
            !matches!(message.content().as_deref(), Some(BetaMessageContentParam::Blocks(blocks)) if blocks.is_empty())
        });
    }
}

/// The pictures that stay in a conversation, counting from its end.
#[derive(Default)]
struct Kept {
    count: usize,
    /// The displays of which one stays.
    displays: HashSet<u32>,
}

impl Kept {
    /// Whether the picture before those counted so far stays: one of the last few does, and the
    /// last one of each display.
    fn keeps(&mut self, display: Option<u32>) -> bool {
        let is_last_of_display = display.is_some_and(|number| self.displays.insert(number));
        let is_kept = is_last_of_display || self.count < PICTURES_RESENT;
        self.count += usize::from(is_kept);
        is_kept
    }
}

/// Puts words where the pictures of the person's messages were, but for those `kept` keeps.
fn drop_older_pictures(messages: &mut [BetaMessageParam], kept: &mut Kept) {
    for message in messages.iter_mut().rev() {
        if let BetaMessageParam::User(user) = message
            && let BetaMessageContentParam::Blocks(blocks) = &mut user.content
        {
            drop_older_blocks(blocks, kept);
        }
    }
}

fn drop_older_blocks(blocks: &mut [BetaContentBlockParam], kept: &mut Kept) {
    for index in (0..blocks.len()).rev() {
        let label = match index.checked_sub(1).map(|before| &blocks[before]) {
            Some(BetaContentBlockParam::Text(label)) => label.text.clone(),
            _ => String::new(),
        };
        match &mut blocks[index] {
            BetaContentBlockParam::Image(_) if !kept.keeps(display_of(&label)) => {
                blocks[index] = text_block(PICTURE_GONE);
            }
            BetaContentBlockParam::ToolResult(result) => {
                if let Some(BetaToolResultBlockParamContent::Blocks(items)) = &mut result.content {
                    drop_older_items(items, kept);
                }
            }
            _ => {}
        }
    }
}

/// The same for the pictures of a report, which are of the only display or enlarged.
fn drop_older_items(items: &mut [BetaToolResultBlockParamContentItem], kept: &mut Kept) {
    for index in (0..items.len()).rev() {
        let is_enlarged = index.checked_sub(1).is_some_and(
            |before| matches!(&items[before], BetaToolResultBlockParamContentItem::Text(label) if label.text == ENLARGED),
        );
        let display = (!is_enlarged).then_some(MAIN_DISPLAY);
        if matches!(items[index], BetaToolResultBlockParamContentItem::Image(_)) && !kept.keeps(display) {
            items[index] = BetaToolResultBlockParamContentItem::text(PICTURE_GONE);
        }
    }
}

/// A picture after a text that says which display it shows.
fn labelled(picture: &DisplayPicture, is_in_use: bool) -> [BetaContentBlockParam; 2] {
    let label = picture.label(is_in_use).map_or_else(|| SCREEN.to_owned(), |label| note(&label));
    [text_block(&label), image_block(&picture.jpeg)]
}

/// The number of the display whose picture comes after `label`.
fn display_of(label: &str) -> Option<u32> {
    if label == SCREEN {
        return Some(MAIN_DISPLAY);
    }
    label.strip_prefix("<app_note>Display ")?.split(' ').next()?.parse().ok()
}

/// The news as messages. Pictures of other displays get a turn of their own before the rest,
/// unless there is a report, which has to come first: right beside the person's words they
/// make the model ponder which display is meant.
fn messages(news: &News) -> Vec<BetaMessageParam> {
    let has_turn_for_others = news.reports.is_empty() && !news.others.is_empty();
    let beside_words = if has_turn_for_others { &[][..] } else { &news.others };
    let Some(message) = user_message(news, beside_words) else { return Vec::new() };
    if !has_turn_for_others {
        return vec![message];
    }
    let others: Vec<_> = news.others.iter().flat_map(|picture| labelled(picture, false)).collect();
    vec![BetaMessageParam::user(others), BetaMessageParam::assistant(NOTHING_TO_SAY), message]
}

/// The news with pictures of `others` as one message: the reports first, as the service asks,
/// then the displays with the one the person works on last, and the person's words.
fn user_message(news: &News, others: &[DisplayPicture]) -> Option<BetaMessageParam> {
    let mut blocks: Vec<BetaContentBlockParam> = Vec::new();
    for CallReport { call_id, report, picture, zoom } in &news.reports {
        let image = |jpeg: &Vec<u8>| BetaToolResultBlockParamContentItem::image(source(jpeg));
        let mut items = vec![BetaToolResultBlockParamContentItem::text(not_empty(report))];
        items.extend(picture.as_ref().map(image));
        if let Some(zoom) = zoom {
            items.extend([BetaToolResultBlockParamContentItem::text(ENLARGED), image(zoom)]);
        }
        let result = BetaToolResultBlockParam::new(call_id);
        blocks.push(BetaContentBlockParam::ToolResult(
            items.into_iter().fold(result, BetaToolResultBlockParam::add_block),
        ));
    }
    blocks.extend(news.now.as_ref().map(|now| text_block(&note(now))));
    blocks.extend(others.iter().flat_map(|picture| labelled(picture, false)));
    blocks.extend(news.screen.iter().flat_map(|picture| labelled(picture, true)));
    blocks.extend(news.items.iter().filter_map(|item| match item {
        Item::Words { text, .. } => (!text.trim().is_empty()).then(|| text_block(text)),
        Item::Note { text, .. } => Some(text_block(&note(text))),
    }));
    (!blocks.is_empty()).then(|| BetaMessageParam::user(blocks))
}

/// The model's own words and calls as a message, unless nothing is left of them.
fn assistant_message(content: Vec<BetaContentBlock>) -> Option<BetaMessageParam> {
    let blocks: Vec<BetaContentBlockParam> = content
        .into_iter()
        .filter(|block| !matches!(block, BetaContentBlock::Text(text) if text.text.trim().is_empty()))
        .map(Into::into)
        .collect();
    (!blocks.is_empty()).then(|| BetaMessageParam::assistant(blocks))
}

fn has_call(message: &BetaMessageParam) -> bool {
    match message.content().as_deref() {
        Some(BetaMessageContentParam::Blocks(blocks)) => {
            blocks.iter().any(|block| matches!(block, BetaContentBlockParam::ToolUse(_)))
        }
        _ => false,
    }
}

/// Marks a text as the app's, so that it is not taken for the person's words.
fn note(text: &str) -> String {
    format!("<app_note>{text}</app_note>")
}

fn text_block(text: &str) -> BetaContentBlockParam {
    BetaContentBlockParam::Text(BetaTextBlockParam::new(text))
}

fn image_block(jpeg: &[u8]) -> BetaContentBlockParam {
    BetaContentBlockParam::Image(BetaImageBlockParam::new(source(jpeg)))
}

/// The service takes no empty text.
fn not_empty(text: &str) -> &str {
    if text.trim().is_empty() { "Done." } else { text }
}

fn source(jpeg: &[u8]) -> BetaImageBlockParamSource {
    BetaImageBlockParamSource::base64(STANDARD.encode(jpeg), BetaBase64ImageSourceMediaType::Jpeg)
}

#[cfg(test)]
mod tests {
    use super::{CallReport, Conversation, DisplayPicture, PICTURE_GONE, Request};
    use anthropic::types::beta::messages::{BetaMessage, BetaStopReason};
    use serde_json::{Value, json};
    use std::collections::HashSet;

    fn answer(id: &str, content: &Value) -> BetaMessage {
        serde_json::from_value(json!({
            "id": id, "type": "message", "role": "assistant", "model": "claude-haiku-5-5",
            "content": content, "stop_reason": "end_turn", "stop_sequence": null,
            "container": null, "context_management": null, "stop_details": null, "diagnostics": null,
            "usage": { "input_tokens": 1, "output_tokens": 1 },
        }))
        .expect("an answer")
    }

    fn words(id: &str, text: &str) -> BetaMessage {
        answer(id, &json!([{ "type": "text", "text": text, "citations": null }]))
    }

    fn call(id: &str, call_id: &str) -> BetaMessage {
        answer(
            id,
            &json!([
                { "type": "thinking", "thinking": "", "signature": "s" },
                { "type": "tool_use", "id": call_id, "name": "act", "input": { "commands": "click" }, "caller": { "type": "direct" } },
            ]),
        )
    }

    fn report(call_id: &str, report: &str) -> CallReport {
        CallReport::in_words(call_id.to_owned(), report)
    }

    fn sent(request: &Request) -> Value {
        serde_json::to_value(&request.messages).expect("messages")
    }

    fn thread(request: &Request) -> Value {
        serde_json::to_value(&request.thread).expect("a thread")
    }

    #[test]
    fn a_request_carries_only_what_is_new() {
        let mut conversation = Conversation::default();
        conversation.see(vec![1].into());
        conversation.see(vec![2].into());
        conversation.hear("speech-1".to_owned(), "Відкрий хром".to_owned());
        let first = conversation.request();
        assert!(first.is_whole);
        assert_eq!(thread(&first), json!({ "type": "create" }));
        let blocks = &sent(&first)[0]["content"];
        assert_eq!(blocks[1]["source"]["data"], "Ag==", "only the latest screen");
        assert_eq!(blocks[2]["text"], "Відкрий хром", "the words come last");

        conversation.answered(words("msg_1", "Відкриваю."));
        conversation.hear("speech-2".to_owned(), "А тепер пошту".to_owned());
        let second = conversation.request();
        assert!(!second.is_whole);
        assert_eq!(thread(&second), json!({ "type": "continue", "previous_message_id": "msg_1" }));
        assert_eq!(
            sent(&second),
            json!([{ "role": "user", "content": [{ "type": "text", "text": "А тепер пошту" }] }])
        );
    }

    #[test]
    fn a_request_that_is_taken_back_leaves_no_trace_and_its_words_go_with_the_next() {
        let mut conversation = Conversation::default();
        conversation.read("Привіт".to_owned());
        conversation.request();
        conversation.answered(words("msg_1", "Привіт!"));
        conversation.see(vec![1].into());
        conversation.hear("speech-1".to_owned(), "Відкрий".to_owned());
        conversation.request();
        conversation.take_back(false);
        conversation.forget("speech-1");
        conversation.hear("speech-1".to_owned(), "Відкрий пошту".to_owned());
        let request = conversation.request();
        assert_eq!(thread(&request), json!({ "type": "continue", "previous_message_id": "msg_1" }));
        let blocks = &sent(&request)[0]["content"];
        assert_eq!(blocks[1]["source"]["data"], "AQ==", "the screen goes again");
        assert_eq!(blocks[2]["text"], "Відкрий пошту");
        assert_eq!(blocks.as_array().map(Vec::len), Some(3));

        conversation.take_back(true);
        let request = conversation.request();
        assert!(request.is_whole, "the service's copy has an answer that was not wanted");
        assert_eq!(sent(&request).as_array().map(Vec::len), Some(3));
    }

    #[test]
    fn a_report_comes_before_words_spoken_meanwhile_and_replaces_the_screen() {
        let mut conversation = Conversation::default();
        conversation.read("Клікни".to_owned());
        conversation.request();
        conversation.answered(call("msg_1", "call_1"));
        conversation.see(vec![1].into());
        conversation.hear("speech-1".to_owned(), "Стоп, не туди".to_owned());
        conversation.report(CallReport { picture: Some(vec![2]), ..report("call_1", "") });
        let blocks = &sent(&conversation.request())[0]["content"];
        assert_eq!(blocks[0]["type"], "tool_result");
        assert_eq!(blocks[0]["tool_use_id"], "call_1");
        assert_eq!(blocks[0]["content"][0]["text"], "Done.", "the service takes no empty text");
        assert_eq!(blocks[0]["content"][1]["source"]["data"], "Ag==");
        assert_eq!(blocks[1]["text"], "Стоп, не туди");
        assert_eq!(blocks.as_array().map(Vec::len), Some(2), "the older screen is left out");
    }

    #[test]
    fn words_not_meant_for_the_assistant_are_taken_back() {
        let mut conversation = Conversation::default();
        conversation.hear("speech-1".to_owned(), "ага".to_owned());
        assert!(conversation.has_news());
        conversation.forget("speech-1");
        assert!(!conversation.has_news());
    }

    #[test]
    fn a_picture_alone_asks_for_nothing() {
        let mut conversation = Conversation::default();
        conversation.see(vec![1].into());
        assert!(!conversation.has_news());
    }

    #[test]
    fn an_interrupted_answer_is_kept_as_far_as_it_was_said() {
        let mut conversation = Conversation::default();
        conversation.read("Розкажи".to_owned());
        conversation.request();
        let cut = answer(
            "msg_1",
            &json!([
                { "type": "thinking", "thinking": "", "signature": "s" },
                { "type": "text", "text": "Почну з", "citations": null },
                { "type": "tool_use", "id": "call_1", "name": "act", "input": {}, "caller": { "type": "direct" } },
            ]),
        );
        conversation.read("Ні, коротко".to_owned());
        conversation.cut_off(cut.content, &HashSet::new());
        conversation.note_on_answer("Перебили.".to_owned());
        let request = conversation.request();
        assert!(request.is_whole, "the service does not have the cut answer");
        let messages = sent(&request);
        assert_eq!(messages[1]["content"].as_array().map(Vec::len), Some(1));
        assert_eq!(messages[1]["content"][0]["text"], "Почну з");
        assert_eq!(messages[2]["content"][0]["text"], "<app_note>Перебили.</app_note>");
        assert_eq!(messages[2]["content"][1]["text"], "Ні, коротко");
    }

    #[test]
    fn a_call_handed_over_before_the_interruption_still_gets_its_report() {
        let mut conversation = Conversation::default();
        conversation.read("Клікни".to_owned());
        conversation.request();
        conversation.cut_off(call("msg_1", "call_1").content, &HashSet::from(["call_1".to_owned()]));
        conversation.report(report("call_1", "interrupted"));
        let messages = sent(&conversation.request());
        assert_eq!(messages[1]["content"][0]["id"], "call_1");
        assert_eq!(messages[2]["content"][0]["tool_use_id"], "call_1");
    }

    #[test]
    fn an_answer_cut_off_before_its_first_word_leaves_no_trace() {
        let mut conversation = Conversation::default();
        conversation.read("Відкрий".to_owned());
        conversation.request();
        conversation.cut_off(Vec::new(), &HashSet::new());
        conversation.read("хром".to_owned());
        let messages = sent(&conversation.request());
        assert_eq!(messages.as_array().map(Vec::len), Some(2));
        assert_eq!(messages[1]["content"], json!([{ "type": "text", "text": "хром" }]));
    }

    #[test]
    fn sending_everything_again_leaves_out_old_pictures_and_thoughts() {
        let mut conversation = Conversation::default();
        conversation.read("Клікай".to_owned());
        for number in 1..=5 {
            conversation.request();
            conversation.answered(call(&format!("msg_{number}"), &format!("call_{number}")));
            let call = format!("call_{number}");
            conversation.report(CallReport { picture: Some(vec![number]), ..report(&call, "ok") });
        }
        conversation.request();
        let request = conversation.whole();
        assert_eq!(thread(&request), json!({ "type": "create" }));
        let text = sent(&request).to_string();
        assert_eq!(text.matches("\"image\"").count(), 3);
        assert_eq!(text.matches(PICTURE_GONE).count(), 2);
        assert!(text.contains("\"BQ==\"") && !text.contains("\"AQ==\""), "the latest stay");
        assert!(!text.contains("thinking"));
        assert_eq!(text.matches("tool_use_id").count(), 5, "every call keeps its report");
    }

    fn other(number: u32, jpeg: u8) -> DisplayPicture {
        DisplayPicture { number, about: "the iPad".to_owned(), jpeg: vec![jpeg] }
    }

    /// What comes before the picture of a display the person does not work on.
    fn label(number: u32, about: &str) -> String {
        format!(
            "<app_note>Display {number} as it is now, {about}. Positions in it come after a line `on display {number}`:</app_note>"
        )
    }

    /// What comes before the picture of the one they work on.
    fn label_in_use(number: u32, about: &str) -> String {
        format!(
            "<app_note>Display {number} as it is now, {about}. Positions are in this picture unless you name another display:</app_note>"
        )
    }

    /// The texts and pictures of a message in their order.
    fn shown(message: &Value) -> Vec<&Value> {
        let blocks = message["content"].as_array().expect("blocks");
        blocks.iter().map(|block| block.get("text").unwrap_or(&block["source"]["data"])).collect()
    }

    #[test]
    fn a_request_shows_other_displays_in_a_turn_before_the_time_the_screen_and_the_words() {
        let mut conversation = Conversation::default();
        conversation.know("It is 9:14.".to_owned());
        conversation.see_other(other(3, 30));
        conversation.see_other(other(2, 20));
        conversation.see(vec![1].into());
        conversation.know("It is 9:15.".to_owned());
        conversation.see_other(other(2, 21));
        assert!(!conversation.has_news(), "none of it asks for anything");
        conversation.read("Що там на айпаді?".to_owned());
        let messages = sent(&conversation.request());
        assert_eq!(messages.as_array().map(Vec::len), Some(3));
        let labels = [2, 3].map(|number| label(number, "the iPad"));
        assert_eq!(shown(&messages[0]), [labels[0].as_str(), "FQ==", labels[1].as_str(), "Hg=="]);
        assert_eq!(messages[1], json!({ "role": "assistant", "content": "..." }));
        assert_eq!(
            shown(&messages[2]),
            [
                "<app_note>It is 9:15.</app_note>",
                "<app_note>The screen as it is now:</app_note>",
                "AQ==",
                "Що там на айпаді?",
            ]
        );
    }

    #[test]
    fn other_displays_come_after_a_report_which_has_to_be_first() {
        let mut conversation = Conversation::default();
        conversation.read("Клікни на айпаді".to_owned());
        conversation.request();
        conversation.answered(call("msg_1", "call_1"));
        conversation.see_other(other(2, 20));
        conversation.report(report("call_1", "ok"));
        let messages = sent(&conversation.request());
        assert_eq!(messages.as_array().map(Vec::len), Some(1));
        let blocks = &messages[0]["content"];
        assert_eq!(blocks[0]["type"], "tool_result");
        assert_eq!(blocks[1]["text"], label(2, "the iPad"));
        assert_eq!(blocks[2]["source"]["data"], "FA==");
    }

    #[test]
    fn the_display_the_person_works_on_comes_last_whichever_it_is() {
        let mut conversation = Conversation::default();
        let main =
            |jpeg| DisplayPicture { number: 1, about: "the main display".to_owned(), jpeg: vec![jpeg] };
        conversation.see_other(other(2, 20));
        conversation.see(main(10));
        conversation.see(other(2, 21));
        conversation.see_other(main(11));
        conversation.read("Закрий це".to_owned());
        let messages = sent(&conversation.request());
        assert_eq!(shown(&messages[0]), [label(1, "the main display").as_str(), "Cw=="]);
        assert_eq!(shown(&messages[2]), [label_in_use(2, "the iPad").as_str(), "FQ==", "Закрий це"]);
        conversation.answered(call("msg_1", "call_1"));
        conversation.see(other(2, 22));
        conversation.report(CallReport { zoom: Some(vec![99]), ..report("call_1", "ok") });
        let blocks = sent(&conversation.request())[0]["content"].clone();
        assert_eq!(blocks[0]["content"][1]["text"], "Enlarged:");
        assert_eq!(blocks[0]["content"][2]["source"]["data"], "Yw==");
        assert_eq!(blocks[2]["source"]["data"], "Fg==", "an enlarged part does not stand for the display");
    }

    #[test]
    fn positions_are_on_the_display_whose_picture_was_sent_last_as_the_one_in_use() {
        let mut conversation = Conversation::default();
        assert_eq!(conversation.display_in_use(), 1);
        conversation.see(other(2, 20));
        assert_eq!(conversation.display_in_use(), 1, "the model has not seen it yet");
        conversation.read("Клікни".to_owned());
        conversation.request();
        assert_eq!(conversation.display_in_use(), 2);
        conversation.answered(call("msg_1", "call_1"));
        conversation.see_other(other(3, 30));
        conversation.report(report("call_1", "ok"));
        conversation.request();
        assert_eq!(conversation.display_in_use(), 2);
        conversation.answered(call("msg_2", "call_2"));
        conversation.report(CallReport { picture: Some(vec![1]), ..report("call_2", "ok") });
        conversation.request();
        assert_eq!(conversation.display_in_use(), 1, "only the Mac is left");
    }

    #[test]
    fn a_request_taken_back_keeps_what_it_told_unless_there_is_something_newer() {
        let mut conversation = Conversation::default();
        conversation.know("It is 9:14.".to_owned());
        conversation.see_other(other(2, 20));
        conversation.see_other(other(3, 30));
        conversation.read("Відкрий".to_owned());
        conversation.request();
        conversation.see_other(other(3, 31));
        conversation.take_back(false);
        let messages = sent(&conversation.request());
        assert_eq!(messages.as_array().map(Vec::len), Some(3), "nothing is left of the first request");
        let text = messages.to_string();
        assert!(text.contains("It is 9:14.") && text.contains("FA==") && text.contains("Hw=="), "{text}");
        assert!(!text.contains("Hg=="), "{text}");
    }

    #[test]
    fn the_last_picture_of_another_display_stays_however_far_back_it_is() {
        let mut conversation = Conversation::default();
        for (number, jpeg) in [(2, 20), (3, 30), (2, 21)] {
            conversation.see_other(other(number, jpeg));
            conversation.read("Дивись".to_owned());
            conversation.request();
            conversation.answered(words("msg", "Бачу."));
        }
        for number in 1..=5 {
            conversation.see(vec![number].into());
            conversation.read("Далі".to_owned());
            conversation.request();
            conversation.answered(call("msg", &format!("call_{number}")));
            let zoom = (number < 5).then(|| vec![100 + number]);
            conversation.report(CallReport { zoom, ..report(&format!("call_{number}"), "ok") });
        }
        let kept = |request: &Request| {
            let text = sent(request).to_string();
            let is_there = |data: &str| text.contains(&format!("\"{data}\""));
            [is_there("FA=="), is_there("FQ=="), is_there("Hg=="), is_there("AQ=="), is_there("BQ==")]
        };
        assert_eq!(kept(&conversation.whole()), [false, true, true, false, true]);
        conversation.leave_out_older();
        let request = conversation.whole();
        assert!(sent(&request).to_string().contains("is left out"));
        assert_eq!(kept(&request), [false, true, true, false, true]);
    }

    #[test]
    fn a_refused_turn_is_taken_back_whole() {
        let mut conversation = Conversation::default();
        conversation.read("Привіт".to_owned());
        conversation.request();
        conversation.answered(words("msg_1", "Привіт!"));
        conversation.read("Клікни".to_owned());
        conversation.request();
        conversation.answered(call("msg_2", "call_1"));
        conversation.report(report("call_1", "ok"));
        conversation.request();
        conversation.refused();
        conversation.read("Інше".to_owned());
        let request = conversation.request();
        assert!(request.is_whole);
        let messages = sent(&request);
        assert_eq!(messages.as_array().map(Vec::len), Some(3));
        assert_eq!(messages[2]["content"][0]["text"], "Інше");
    }

    #[test]
    fn leaving_out_the_older_half_keeps_every_report_with_its_call() {
        let mut conversation = Conversation::default();
        conversation.read("Клікай".to_owned());
        for number in 1..=6 {
            conversation.request();
            conversation.answered(call(&format!("msg_{number}"), &format!("call_{number}")));
            conversation.report(report(&format!("call_{number}"), "ok"));
        }
        conversation.leave_out_older();
        let request = conversation.request();
        assert!(request.is_whole);
        let messages = sent(&request);
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(messages[1]["role"], "assistant");
        let text = messages.to_string();
        assert!(!text.contains("\"call_3\"") && text.contains("\"call_4\""));
        assert_eq!(text.matches("\"tool_use\"").count(), text.matches("\"tool_result\"").count());
    }

    #[test]
    fn a_service_that_keeps_no_copy_gets_everything_each_time() {
        let mut conversation = Conversation::default();
        conversation.copy_lost(true);
        conversation.read("Перше".to_owned());
        conversation.request();
        conversation.answered(words("msg_1", "Готово."));
        conversation.read("Друге".to_owned());
        let request = conversation.request();
        assert!(request.is_whole && request.thread.is_none());
        assert_eq!(sent(&request).as_array().map(Vec::len), Some(3));
    }

    #[test]
    fn a_service_that_keeps_losing_its_copy_is_not_asked_for_one() {
        let mut conversation = Conversation::default();
        for number in 0..3 {
            assert!(conversation.whole().thread.is_some());
            conversation.answered(words(&format!("msg_{number}"), "Готово."));
            conversation.copy_lost(false);
        }
        assert!(conversation.whole().thread.is_none());
    }

    #[test]
    fn a_copy_that_was_gone_on_with_makes_up_for_a_lost_one() {
        let mut conversation = Conversation::default();
        for number in 0..5 {
            conversation.copy_lost(false);
            conversation.whole();
            conversation.answered(words(&format!("msg_{number}"), "Готово."));
            conversation.read("Далі".to_owned());
            assert!(!conversation.request().is_whole);
            conversation.answered(words(&format!("msg_{number}b"), "Готово."));
        }
    }

    #[test]
    fn an_answer_that_ran_out_of_room_inside_a_call_is_sent_again() {
        let mut conversation = Conversation::default();
        conversation.read("Друкуй".to_owned());
        conversation.request();
        let mut cut = call("msg_1", "call_1");
        cut.stop_reason = Some(BetaStopReason::MaxTokens);
        conversation.answered(cut);
        conversation.report(report("call_1", "cut short"));
        assert!(conversation.request().is_whole);
    }
}
