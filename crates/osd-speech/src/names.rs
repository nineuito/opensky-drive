//! Finds names of apps, folders and people in recognised words by how they sound. The recogniser
//! writes a name in another language down by ear, often in Cyrillic letters, so that comparing
//! letters finds nothing.

mod reading;

use reading::{Reading, is_abbreviation, likeness, readings, spoken};
use std::collections::HashMap;

/// Something with a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// The name as it is written, such as `aurora-landing`.
    pub name: String,
    /// What has it, such as `the folder ~/work/aurora-landing`.
    pub what: String,
}

/// Names that were possibly said.
#[derive(Debug, Clone, PartialEq)]
pub struct Match<'a> {
    /// The words they were heard in.
    pub said: &'a str,
    /// What was possibly meant, the likeliest first.
    pub meant: Vec<&'a Named>,
}

/// The names to listen for.
#[derive(Debug, Default)]
pub struct Names {
    named: Vec<Named>,
    /// The ways each name can be said: word by word, or in one go.
    ways: Vec<Vec<Way>>,
    words: Vec<Word>,
}

/// The words of a name, as places among those of all the names.
type Way = Vec<usize>;

/// A word that some of the names have.
#[derive(Debug)]
struct Word {
    readings: Vec<Reading>,
    /// How much it tells about which name is meant, from 0 to 1: less for a short word, and the
    /// less the more names have it.
    weight: f32,
    /// Whether it is long enough to stand for the name it begins.
    is_long: bool,
    /// How many words it may be heard as.
    most_heard: usize,
    /// Whether it is a whole name said in one go.
    is_joined: bool,
}

/// How much of a name has to be heard, by the weight of its words.
const ENOUGH: f32 = 0.5;
/// Names that are at least this likely against the likeliest one are told too.
const AS_LIKELY: f32 = 0.9;
/// The most names told for the same words.
const MOST_MEANT: usize = 3;
/// The most words of a name.
const MOST_WORDS: usize = 6;
/// The letters of a word that is certain to tell something.
const LONG: usize = 4;

/// A stretch of what was said that fits a name.
#[derive(Debug, Clone, Copy)]
struct Fit {
    /// The first word said, and the one after the last.
    start: usize,
    end: usize,
    likelihood: f32,
    named: usize,
}

impl Names {
    /// Gets ready to listen for these names.
    pub fn new(named: Vec<Named>) -> Self {
        let mut vocabulary = Vocabulary::default();
        let ways = named
            .iter()
            .map(|named| {
                let mut parts = words_of_name(&named.name);
                parts.truncate(MOST_WORDS);
                let mut ways = vec![vocabulary.places(&parts, false)];
                if parts.len() > 1 {
                    ways.push(vocabulary.places(&[parts.concat()], true));
                }
                ways
            })
            .collect();
        let words = vocabulary.words(named.len());
        Self { named, ways, words }
    }

    /// The names that were possibly said in `text`, in the order they were said.
    pub fn heard_in<'a>(&'a self, text: &'a str) -> Vec<Match<'a>> {
        let said = words_said(text);
        let heard = Heard::new(&said, &self.words);
        let mut fits: Vec<Fit> = (0..self.named.len()).filter_map(|named| self.fit(named, &heard)).collect();
        fits.sort_by(|a, b| b.likelihood.total_cmp(&a.likelihood).then(a.named.cmp(&b.named)));
        let mut matches: Vec<(Fit, Vec<&Named>)> = Vec::new();
        for fit in fits {
            let meeting =
                matches.iter_mut().find(|(other, _)| fit.start < other.end && other.start < fit.end);
            match meeting {
                None => matches.push((fit, vec![&self.named[fit.named]])),
                Some((best, meant)) => {
                    if fit.likelihood >= best.likelihood * AS_LIKELY && meant.len() < MOST_MEANT {
                        meant.push(&self.named[fit.named]);
                    }
                }
            }
        }
        matches.sort_by_key(|(fit, _)| fit.start);
        matches
            .into_iter()
            .map(|(fit, meant)| Match { said: &text[said[fit.start].start..said[fit.end - 1].end], meant })
            .collect()
    }

    /// Where a name is heard best, if it is heard at all.
    fn fit(&self, named: usize, heard: &Heard<'_>) -> Option<Fit> {
        let of_way = |way: &Way| {
            let weights = way.iter().map(|place| self.words[*place].weight);
            let (total, most) = (weights.clone().sum::<f32>(), weights.fold(0.0, f32::max));
            let is_first_enough = way.first().is_some_and(|first| self.words[*first].is_long);
            (0..heard.said.len())
                .filter_map(|start| {
                    let chain = heard.chain(start, way, &self.words);
                    let part = chain.weight / total;
                    let is_enough = part >= ENOUGH && chain.heaviest >= most;
                    let is_heard = chain.weight > 0.0 && (is_enough || is_first_enough && chain.has_first);
                    // Of two names with the same words heard, the one with fewer words left out.
                    let likelihood = chain.evidence * (1.0 + part) / 2.0;
                    is_heard.then_some(Fit { start, end: chain.end, likelihood, named })
                })
                .max_by(|a, b| a.likelihood.total_cmp(&b.likelihood).then(b.start.cmp(&a.start)))
        };
        self.ways[named].iter().filter_map(of_way).max_by(|a, b| a.likelihood.total_cmp(&b.likelihood))
    }
}

/// The words of all the names, each once.
#[derive(Default)]
struct Vocabulary {
    places: HashMap<String, usize>,
    /// Each word as it was first written, how many names have it, and whether it is a whole name
    /// said in one go.
    words: Vec<(String, usize, bool)>,
}

impl Vocabulary {
    /// The places of a name's words, which are added when they are new.
    fn places(&mut self, parts: &[String], is_joined: bool) -> Way {
        let mut way = Way::new();
        for part in parts {
            let place = *self.places.entry(part.to_lowercase()).or_insert_with(|| {
                self.words.push((part.clone(), 0, is_joined));
                self.words.len() - 1
            });
            if !way.contains(&place) {
                self.words[place].1 += 1;
                way.push(place);
            }
        }
        way
    }

    fn words(self, names: usize) -> Vec<Word> {
        let most = (names as f32 + 1.0).ln();
        self.words
            .into_iter()
            .map(|(word, uses, is_joined)| {
                let letters = word.chars().count();
                let rarity = (names as f32 / uses as f32 + 1.0).ln() / most;
                Word {
                    readings: readings(&word),
                    weight: rarity * (letters as f32 / LONG as f32).min(1.0),
                    is_long: letters >= LONG,
                    most_heard: if is_abbreviation(&word) { letters.max(PIECES) } else { PIECES },
                    is_joined,
                }
            })
            .collect()
    }
}

/// How many pieces a word may be heard in: "skydrive" as "sky drive".
const PIECES: usize = 3;
/// How much alike a word and what was heard have to be when either is made of several.
const CERTAIN: f32 = 0.85;

/// Words of a name that were heard one right after the other.
#[derive(Debug, Clone, Copy)]
struct Chain {
    end: usize,
    /// The weight of the words heard.
    weight: f32,
    /// The same, less the less clearly each was heard.
    evidence: f32,
    /// The weight of the one that tells most.
    heaviest: f32,
    /// Whether the first word of the name is among them.
    has_first: bool,
}

/// How much each word of the names is like each stretch of what was said.
struct Heard<'a> {
    said: &'a [Said],
    /// By the place of the word, then by the start of the stretch and by its length less one.
    likeness: Vec<Vec<Vec<f32>>>,
}

impl<'a> Heard<'a> {
    fn new(said: &'a [Said], words: &[Word]) -> Self {
        let most = words.iter().map(|word| word.most_heard).max().unwrap_or(1);
        let stretches: Vec<Vec<Vec<Reading>>> = (0..said.len())
            .map(|start| {
                (1..=most.min(said.len() - start))
                    .map(|length| spoken(said[start..start + length].iter().map(|word| word.text.as_str())))
                    .collect()
            })
            .collect();
        let of_word = |word: &Word| {
            let of_start = |lengths: &Vec<Vec<Reading>>| {
                let of_length = |(index, heard): (usize, &Vec<Reading>)| {
                    let likeness = best(&word.readings, heard);
                    let is_certain = likeness >= CERTAIN || !word.is_joined && index == 0;
                    if is_certain { likeness } else { 0.0 }
                };
                lengths.iter().take(word.most_heard).enumerate().map(of_length).collect()
            };
            stretches.iter().map(of_start).collect()
        };
        Self { said, likeness: words.iter().map(of_word).collect() }
    }

    /// The words of a name, in their order, that are heard from `start` on. Some may be left out.
    fn chain(&self, start: usize, way: &[usize], words: &[Word]) -> Chain {
        let mut best = Chain { end: start, weight: 0.0, evidence: 0.0, heaviest: 0.0, has_first: false };
        for (index, place) in way.iter().enumerate() {
            let Some(lengths) = self.likeness[*place].get(start) else { break };
            let weight = words[*place].weight;
            for (length, likeness) in lengths.iter().enumerate().filter(|(_, likeness)| **likeness > 0.0) {
                let rest = self.chain(start + length + 1, &way[index + 1..], words);
                let evidence = weight * likeness + rest.evidence;
                if evidence > best.evidence {
                    best = Chain {
                        end: rest.end,
                        weight: weight + rest.weight,
                        evidence,
                        heaviest: rest.heaviest.max(weight),
                        has_first: index == 0,
                    };
                }
            }
        }
        best
    }
}

/// How much alike the closest two of the readings are; zero when they are too different.
fn best(word: &[Reading], heard: &[Reading]) -> f32 {
    word.iter().flat_map(|word| heard.iter().map(|heard| likeness(word, heard))).fold(0.0, f32::max)
}

/// A word that was said, and where it is in the text.
#[derive(Debug)]
struct Said {
    text: String,
    start: usize,
    end: usize,
}

fn words_said(text: &str) -> Vec<Said> {
    let mut words: Vec<Said> = Vec::new();
    for (start, letter) in text.char_indices() {
        let end = start + letter.len_utf8();
        let is_inside = letter.is_alphanumeric() || matches!(letter, '\'' | '’');
        match words.last_mut() {
            _ if !is_inside => {}
            Some(word) if word.end == start => {
                word.text.push(letter);
                word.end = end;
            }
            _ => words.push(Said { text: letter.to_string(), start, end }),
        }
    }
    words
}

/// The words a name is made of: `my-app_2` is "my", "app" and "2".
fn words_of_name(name: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let mut before: Option<char> = None;
    for letter in name.chars() {
        let is_new = before.is_none_or(|before| before.is_numeric() != letter.is_numeric());
        before = letter.is_alphanumeric().then_some(letter);
        match words.last_mut() {
            _ if before.is_none() => {}
            Some(word) if !is_new => word.push(letter),
            _ => words.push(letter.to_string()),
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::{Named, Names, words_of_name};

    fn names(names: &[&str]) -> Names {
        Names::new(
            names.iter().map(|name| Named { name: (*name).to_owned(), what: format!("<{name}>") }).collect(),
        )
    }

    /// Everything that is heard in `text`: the words said, and the names meant.
    fn heard<'a>(names: &'a Names, text: &'a str) -> Vec<(&'a str, Vec<&'a str>)> {
        names
            .heard_in(text)
            .into_iter()
            .map(|found| (found.said, found.meant.iter().map(|named| named.name.as_str()).collect()))
            .collect()
    }

    const ON_A_MAC: [&str; 24] = [
        "work",
        "my_project",
        "sops-platform-project",
        "aurora-landing",
        "opensky-drive",
        "telegram-bot",
        "Safari",
        "Telegram",
        "Google Chrome",
        "Visual Studio Code",
        "Microsoft Word",
        "Microsoft Excel",
        "Claude",
        "ChatGPT",
        "Figma",
        "Notion",
        "Terminal",
        "Calendar",
        "Music",
        "Photos",
        "System Settings",
        "TextEdit",
        "Docker",
        "WhatsApp",
    ];

    #[test]
    fn a_name_written_down_by_ear_is_found() {
        let names = names(&ON_A_MAC);
        for (text, said, meant) in [
            ("Открой ворк", "ворк", "work"),
            ("Відкрий, будь ласка, сафарі.", "сафарі", "Safari"),
            ("Зайди в телеграм", "телеграм", "Telegram"),
            ("открой гугл хром и найди погоду", "гугл хром", "Google Chrome"),
            ("Открой хром", "хром", "Google Chrome"),
            ("запусти визуал студио код", "визуал студио код", "Visual Studio Code"),
            ("Открой эксель.", "эксель", "Microsoft Excel"),
            ("відкрий ворд", "ворд", "Microsoft Word"),
            ("Перейди в Клод", "Клод", "Claude"),
            ("открой фигму", "фигму", "Figma"),
            ("открой ноушн", "ноушн", "Notion"),
            ("открой докер", "докер", "Docker"),
            ("открой аврора лендинг", "аврора лендинг", "aurora-landing"),
            ("открой опен скай драйв", "опен скай драйв", "opensky-drive"),
            ("Открой май проджект", "май проджект", "my_project"),
            ("Open work", "work", "work"),
            ("открой вотсап", "вотсап", "WhatsApp"),
            ("открой текст эдит", "текст эдит", "TextEdit"),
            ("открой систем сеттингс", "систем сеттингс", "System Settings"),
        ] {
            assert_eq!(heard(&names, text), [(said, vec![meant])], "{text}");
        }
    }

    #[test]
    fn an_abbreviation_is_found_however_it_is_read() {
        let names = names(&ON_A_MAC);
        for text in
            ["Открой СОПС проджект", "открой сопс платформ проджект", "открой сопс", "Open the SOPS project"]
        {
            let found = heard(&names, text);
            assert_eq!(found.len(), 1, "{text}: {found:?}");
            assert_eq!(found[0].1, ["sops-platform-project"], "{text}");
        }
    }

    #[test]
    fn capital_letters_read_as_cyrillic_ones_are_found() {
        // Written HBC, which looks like Cyrillic letters that are read "NVS".
        let names = names(&["hbc-reports", "work", "my_project", "reports-archive"]);
        assert_eq!(heard(&names, "открой нвс репортс"), [("нвс репортс", vec!["hbc-reports"])]);
        assert_eq!(heard(&names, "открой НВС"), [("НВС", vec!["hbc-reports"])]);
        assert_eq!(heard(&names, "открой эйч би си"), [("эйч би си", vec!["hbc-reports"])], "spelt");
        assert_eq!(heard(&names, "відкрий ха бе це репортс"), [("ха бе це репортс", vec!["hbc-reports"])]);
    }

    #[test]
    fn ordinary_words_are_not_taken_for_names() {
        let names = names(&ON_A_MAC);
        for text in [
            "Сделай окно побольше и поставь его справа.",
            "Скільки зараз часу?",
            "Напиши ему, что я буду завтра в шесть.",
            "Закрой эту вкладку и вернись назад",
            "Прокрути вниз до конца страницы",
            "Какая погода завтра в Киеве?",
            "Що ти бачиш на екрані?",
            "Turn the volume down a little.",
            "Это мой новый телефон, а не твой",
            "Вот тут, вверх по этому пути, а потом там",
            "Выдели весь текст и скопируй",
            "Мені треба ще раз подумати про це",
            "",
        ] {
            assert_eq!(heard(&names, text), [], "{text}");
        }
    }

    #[test]
    fn a_number_in_a_name_has_to_be_said() {
        let names = names(&["project1", "aurora-project"]);
        assert_eq!(heard(&names, "аврора проджект"), [("аврора проджект", vec!["aurora-project"])]);
        assert_eq!(heard(&names, "project 1"), [("project 1", vec!["project1"])]);
    }

    #[test]
    fn names_that_fit_equally_well_are_all_told() {
        let names = names(&["aurora-landing", "aurora-api", "work"]);
        let found = heard(&names, "открой аврора");
        assert_eq!(found, [("аврора", vec!["aurora-api", "aurora-landing"])], "the shorter name first");
    }

    #[test]
    fn several_names_are_told_in_the_order_they_were_said() {
        let names = names(&ON_A_MAC);
        let found = heard(&names, "открой сафари, а потом телеграм");
        assert_eq!(found, [("сафари", vec!["Safari"]), ("телеграм", vec!["Telegram"])]);
    }

    #[test]
    fn a_name_falls_apart_into_its_words() {
        assert_eq!(words_of_name("my-app_2site"), ["my", "app", "2", "site"]);
        assert_eq!(words_of_name("SOPS Platform"), ["SOPS", "Platform"]);
        assert_eq!(words_of_name("  "), Vec::<String>::new());
    }
}
