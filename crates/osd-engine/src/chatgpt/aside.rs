//! Questions to a GPT model apart from the conversation.

use super::account::AccountError;
use super::entry::Entry;
use super::translation::{picture_part, text_part};
use crate::cost::{TextUsage, Usage};
use crate::local::Question;
use crate::locate::{LocateClient, LocateError, output_text};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

/// Asks one model questions that have nothing to do with each other. Copies share their
/// connections.
#[derive(Debug, Clone)]
pub struct Asides {
    entry: Entry,
    client: LocateClient,
    model: String,
    effort: String,
}

impl Asides {
    /// Gets ready to ask `model`. Nothing is sent yet.
    pub(crate) fn new(entry: Entry, model: &str, effort: &str) -> Self {
        Self { entry, client: LocateClient::new(), model: model.to_owned(), effort: effort.to_owned() }
    }

    /// The model that is asked.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// True when each question costs money, and not a part of the person's ChatGPT plan.
    pub fn is_paid_by_use(&self) -> bool {
        self.entry.is_paid_by_use()
    }

    /// Asks `question` and waits for the answer. Each piece of it goes to `on_text` as it
    /// comes, and the tokens it took to `on_usage`.
    ///
    /// # Errors
    /// Returns an error when the service cannot be reached, refuses, or stops before the answer
    /// is complete.
    pub fn ask(
        &self,
        question: &Question,
        on_text: &mut dyn FnMut(&str),
        on_usage: &dyn Fn(&Usage),
    ) -> Result<String, LocateError> {
        let token = self.entry.token().map_err(|error| match error {
            AccountError::Unreachable(reason) => LocateError::Network(reason),
            AccountError::SignedOut | AccountError::Refused(_) => {
                LocateError::Refused(401, error.to_string())
            }
        })?;
        let on_usage = |usage: &TextUsage| on_usage(&Usage::Text(*usage));
        let answer = self.client.respond_streaming(&token, self.request(question), on_text, &on_usage);
        if matches!(answer, Err(LocateError::Refused(401, _))) {
            self.entry.distrust(&token);
        }
        answer.map(|answer| output_text(&answer))
    }

    fn request(&self, question: &Question) -> Value {
        // A picture is understood better when it comes before the question about it.
        let picture = question.jpeg.as_ref().map(|jpeg| picture_part(&STANDARD.encode(jpeg)));
        let content: Vec<_> = picture.into_iter().chain([text_part(&question.text)]).collect();
        let mut request = json!({
            "model": self.model,
            "store": false,
            "reasoning": { "effort": self.effort },
            "input": [{ "type": "message", "role": "user", "content": content }],
        });
        if !question.instructions.is_empty() {
            request["instructions"] = json!(question.instructions);
        }
        if let Some(schema) = &question.schema {
            request["text"] = json!({ "format": { "type": "json_schema", "name": "answer", "schema": schema, "strict": true } });
        }
        request
    }
}

#[cfg(test)]
mod tests {
    use super::{Asides, Entry};
    use crate::chatgpt::Account;
    use crate::local::Question;
    use crate::locate::LocateError;
    use serde_json::json;

    fn asides() -> Asides {
        Asides::new(Entry::Plan(Account::new(None, |_| Ok(()))), "gpt-6-luna", "low")
    }

    #[test]
    fn a_question_goes_with_its_instructions_its_picture_and_the_form_of_its_answer() {
        let question = Question {
            instructions: "Plan a lesson.".to_owned(),
            text: "TCP".to_owned(),
            jpeg: Some(vec![0xff, 0xd8]),
            schema: Some(json!({ "type": "object" })),
        };
        let request = asides().request(&question);
        assert_eq!(request["instructions"], "Plan a lesson.");
        let content = &request["input"][0]["content"];
        assert_eq!(content[0]["image_url"], "data:image/jpeg;base64,/9g=");
        assert_eq!(content[1], json!({ "type": "input_text", "text": "TCP" }));
        assert_eq!(request["text"]["format"]["schema"], json!({ "type": "object" }));
        assert_eq!(request["store"], false);
        let plain = asides().request(&Question::default());
        assert!(plain.get("instructions").is_none() && plain.get("text").is_none());
    }

    #[test]
    fn nobody_is_asked_while_the_person_is_not_signed_in() {
        let answer = asides().ask(&Question::default(), &mut |_| {}, &|_| {});
        assert!(
            matches!(&answer, Err(error @ LocateError::Refused(401, _)) if error.is_permanent()),
            "{answer:?}"
        );
    }
}
