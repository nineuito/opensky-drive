//! What the person is told without asking the model.

use super::service::Failure;
use osd_speech::language::Language;

/// Said as the app closes.
pub fn goodbye(language: Language) -> &'static str {
    match language {
        Language::Ukrainian => "До зв'язку.",
        Language::Russian => "До связи.",
        Language::English => "Talk to you later.",
    }
}

/// Lets the person hear the voice.
pub fn sample(language: Language) -> &'static str {
    match language {
        Language::Ukrainian => "Привіт! Ось так я говорю.",
        Language::Russian => "Привет! Вот так я говорю.",
        Language::English => "Hi! This is how I sound.",
    }
}

/// The model declined to answer.
pub fn declined(language: Language) -> &'static str {
    match language {
        Language::Ukrainian => "Вибач, з цим я не допоможу.",
        Language::Russian => "Извини, с этим я не помогу.",
        Language::English => "Sorry, I can't help with that.",
    }
}

/// The request failed, and trying again did not help.
pub fn failed(failure: &Failure, language: Language) -> &'static str {
    match (failure, language) {
        (Failure::NoConnection(_), Language::Ukrainian) => "Немає зв'язку з моделлю. Перевір інтернет.",
        (Failure::NoConnection(_), Language::Russian) => "Нет связи с моделью. Проверь интернет.",
        (Failure::NoConnection(_), Language::English) => "I can't reach the model. Check the internet.",
        (Failure::InvalidKey, Language::Ukrainian) => "Ключ доступу до моделі не підходить.",
        (Failure::InvalidKey, Language::Russian) => "Ключ доступа к модели не подходит.",
        (Failure::InvalidKey, Language::English) => "The key to the model was refused.",
        (Failure::OutOfCredit, Language::Ukrainian) => "На рахунку моделі закінчились кошти.",
        (Failure::OutOfCredit, Language::Russian) => "На счету модели закончились средства.",
        (Failure::OutOfCredit, Language::English) => "The model's account is out of credit.",
        (Failure::SignedOut, Language::Ukrainian) => "Вхід у ЧатДжіПіТі закінчився. Увійди ще раз.",
        (Failure::SignedOut, Language::Russian) => "Вход в ЧатДжиПиТи закончился. Войди ещё раз.",
        (Failure::SignedOut, Language::English) => "The sign-in to ChatGPT has ended. Please sign in again.",
        (Failure::PlanUsedUp, Language::Ukrainian) => "Ліміт підписки ЧатДжіПіТі поки вичерпано.",
        (Failure::PlanUsedUp, Language::Russian) => "Лимит подписки ЧатДжиПиТи пока исчерпан.",
        (Failure::PlanUsedUp, Language::English) => "Your ChatGPT plan is used up for now.",
        (Failure::PlanRefused(_), Language::Ukrainian) => "Підписка ЧатДжіПіТі тут не діє.",
        (Failure::PlanRefused(_), Language::Russian) => "Подписка ЧатДжиПиТи здесь не действует.",
        (Failure::PlanRefused(_), Language::English) => "Your ChatGPT plan can't be used here.",
        (_, Language::Ukrainian) => "Не вийшло відповісти. Спробуй ще раз.",
        (_, Language::Russian) => "Не получилось ответить. Попробуй ещё раз.",
        (_, Language::English) => "I couldn't answer. Please try again.",
    }
}
