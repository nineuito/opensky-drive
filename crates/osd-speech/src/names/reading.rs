//! How words sound, whatever letters they are written in, and how much two of them are alike.

/// The sounds of a word. A letter stands for each: vowels for themselves, `j` for the sound in
/// "job", `c` for the one in "chat" and `w` for the one in "ship".
pub type Reading = Vec<char>;

/// How a group of letters sounds in an English word. The longest are tried first.
const GROUPS: [(&str, &str); 36] = [
    ("tion", "wn"),
    ("sion", "jn"),
    ("tech", "tek"),
    ("sch", "sk"),
    ("chr", "kr"),
    ("tch", "c"),
    ("dge", "j"),
    ("igh", "ai"),
    ("sh", "w"),
    ("ch", "c"),
    ("ph", "f"),
    ("th", "t"),
    ("ck", "k"),
    ("qu", "kv"),
    ("wh", "v"),
    ("wr", "r"),
    ("kn", "n"),
    ("oo", "u"),
    ("ee", "i"),
    ("ea", "i"),
    ("ou", "au"),
    ("ow", "ou"),
    ("ay", "ei"),
    ("ai", "ei"),
    ("ey", "i"),
    ("au", "o"),
    ("aw", "o"),
    ("oa", "o"),
    ("ew", "u"),
    ("ie", "i"),
    ("ce", "se"),
    ("ci", "si"),
    ("cy", "si"),
    ("ge", "je"),
    ("gi", "gi"),
    ("x", "ks"),
];

/// Capital letters that look like Cyrillic ones, and how those sound. Who sees an abbreviation
/// made of them may read it as a Cyrillic one.
const LOOK_ALIKES: [(char, char); 12] = [
    ('a', 'a'),
    ('b', 'v'),
    ('c', 's'),
    ('e', 'e'),
    ('h', 'n'),
    ('k', 'k'),
    ('m', 'm'),
    ('o', 'o'),
    ('p', 'r'),
    ('t', 't'),
    ('x', 'h'),
    ('y', 'u'),
];

/// The names of the letters in English, and the way they are said when a word is spelt in
/// Ukrainian or Russian.
const LETTER_NAMES: [(char, &str, &str); 26] = [
    ('a', "ei", "a"),
    ('b', "bi", "be"),
    ('c', "si", "tse"),
    ('d', "di", "de"),
    ('e', "i", "e"),
    ('f', "ef", "ef"),
    ('g', "ji", "ge"),
    ('h', "eic", "ha"),
    ('i', "ai", "i"),
    ('j', "jei", "iot"),
    ('k', "kei", "ka"),
    ('l', "el", "el"),
    ('m', "em", "em"),
    ('n', "en", "en"),
    ('o', "ou", "o"),
    ('p', "pi", "pe"),
    ('q', "kiu", "ku"),
    ('r', "ar", "er"),
    ('s', "es", "es"),
    ('t', "ti", "te"),
    ('u', "iu", "u"),
    ('v', "vi", "ve"),
    ('w', "dabliu", "dablve"),
    ('x', "eks", "iks"),
    ('y', "vai", "igrek"),
    ('z', "zi", "zet"),
];

/// The most letters of an abbreviation.
const MOST_SPELT: usize = 6;

/// The ways a word of a name can be read.
pub fn readings(word: &str) -> Vec<Reading> {
    let lower = word.to_lowercase();
    if !lower.chars().all(|letter| letter.is_ascii_alphanumeric()) {
        return vec![cyrillic(&lower)];
    }
    let mut readings = vec![english(&lower), as_written(&lower)];
    if is_abbreviation(word) {
        readings.extend(look_alike(&lower));
        let names: Vec<_> = lower.chars().filter_map(letter_names).collect();
        readings.push(simplified(names.iter().flat_map(|(english, _)| english.chars())));
        readings.push(simplified(names.iter().flat_map(|(_, other)| other.chars())));
    }
    readings.retain(|reading| !reading.is_empty());
    readings.dedup();
    readings
}

/// The ways that words said one after the other sound together.
pub fn spoken<'a>(words: impl Iterator<Item = &'a str>) -> Vec<Reading> {
    let joined: String = words.map(str::to_lowercase).collect();
    if joined.chars().any(is_cyrillic) {
        // A Latin word among them is read as it is written.
        return vec![cyrillic(&joined)];
    }
    let mut readings = vec![english(&joined), as_written(&joined)];
    readings.dedup();
    readings
}

/// Whether a word is read letter by letter: written in capitals, or impossible to pronounce.
pub fn is_abbreviation(word: &str) -> bool {
    let letters: Vec<char> = word.chars().collect();
    if !(2..=MOST_SPELT).contains(&letters.len()) || !letters.iter().all(char::is_ascii_alphabetic) {
        return false;
    }
    let is_consonant = |letter: &&char| !is_vowel_letter(letter.to_ascii_lowercase());
    let last_consonants = letters.iter().rev().take_while(is_consonant).count();
    letters.iter().all(char::is_ascii_uppercase) || last_consonants == letters.len() || last_consonants >= 3
}

fn letter_names(letter: char) -> Option<(&'static str, &'static str)> {
    LETTER_NAMES.iter().find(|(known, _, _)| *known == letter).map(|(_, english, other)| (*english, *other))
}

/// Read as if its capitals were Cyrillic letters, when all of them could be.
fn look_alike(word: &str) -> Option<Reading> {
    let sound = |letter| LOOK_ALIKES.iter().find(|(known, _)| *known == letter).map(|(_, sound)| *sound);
    word.chars().map(sound).collect::<Option<Vec<char>>>().map(|sounds| simplified(sounds.into_iter()))
}

/// Read as an English word.
fn english(word: &str) -> Reading {
    let mut sounds = String::new();
    let mut rest = word;
    while let Some(letter) = rest.chars().next() {
        if rest == "e" && has_silent_end(word) {
            break;
        }
        if let Some((group, sound)) = GROUPS.iter().find(|(group, _)| rest.starts_with(group)) {
            // "ge" and "ce" at the end are the consonant alone.
            let is_last = rest.len() == group.len() && matches!(*group, "ge" | "ce");
            sounds.push_str(if is_last { &sound[..1] } else { sound });
            rest = &rest[group.len()..];
            continue;
        }
        let is_long = is_long_vowel(rest);
        let itself = &rest[..letter.len_utf8()];
        sounds.push_str(match letter {
            'a' if is_long => "ei",
            'i' | 'y' if is_long => "ai",
            'o' if is_long => "ou",
            // A lone "y" after a consonant: "my", "sky".
            'y' if rest.len() == 1 && word.len() <= 3 => "ai",
            'y' => "i",
            'u' if is_closed(rest) => "a",
            'c' | 'q' => "k",
            'w' => "v",
            _ => itself,
        });
        rest = &rest[itself.len()..];
    }
    simplified(sounds.chars())
}

/// Whether a letter of a written word is a vowel.
fn is_vowel_letter(letter: char) -> bool {
    "aeiouy".contains(letter)
}

/// Whether the word ends in a consonant and an "e" that is not heard.
fn has_silent_end(word: &str) -> bool {
    word.len() > 3 && word.chars().rev().nth(1).is_some_and(|letter| !is_vowel_letter(letter))
}

/// Whether `rest` is a vowel made long by a silent "e" after the next consonant.
fn is_long_vowel(rest: &str) -> bool {
    let letters: Vec<char> = rest.chars().collect();
    matches!(letters[..], [_, consonant, 'e'] if !is_vowel_letter(consonant))
}

/// Whether the vowel that `rest` begins with is followed by nothing but consonants.
fn is_closed(rest: &str) -> bool {
    let after = &rest[1..];
    !after.is_empty() && !after.contains(is_vowel_letter)
}

/// Read letter by letter, the way who does not know the word may do it.
fn as_written(word: &str) -> Reading {
    let mut sounds = String::new();
    let mut rest = word;
    while let Some(letter) = rest.chars().next() {
        let (sound, length) = match letter {
            's' if rest.starts_with("sh") => ('w', 2),
            'c' if rest.starts_with("ch") => ('c', 2),
            'c' | 'q' => ('k', 1),
            'w' => ('v', 1),
            'y' => ('i', 1),
            'x' => {
                sounds.push('k');
                ('s', 1)
            }
            letter => (letter, 1),
        };
        sounds.push(sound);
        rest = &rest[length..];
    }
    simplified(sounds.chars())
}

fn is_cyrillic(letter: char) -> bool {
    matches!(letter, 'а'..='я' | 'ё' | 'є' | 'і' | 'ї' | 'ґ')
}

fn cyrillic(word: &str) -> Reading {
    let mut sounds = String::new();
    for (start, letter) in word.char_indices() {
        sounds.push_str(match letter {
            'а' | 'я' => "a",
            'б' => "b",
            'в' => "v",
            'г' | 'ґ' => "g",
            'д' => "d",
            'е' | 'є' | 'э' => "e",
            'ж' => "j",
            'з' => "z",
            'и' | 'і' | 'ї' | 'й' | 'ы' => "i",
            'к' => "k",
            'л' => "l",
            'м' => "m",
            'н' => "n",
            'о' | 'ё' => "o",
            'п' => "p",
            'р' => "r",
            'с' => "s",
            'т' => "t",
            'у' | 'ю' => "u",
            'ф' => "f",
            'х' => "h",
            'ц' => "ts",
            'ч' => "c",
            'ш' | 'щ' => "w",
            letter if letter.is_ascii_alphanumeric() => &word[start..=start],
            _ => "",
        });
    }
    simplified(sounds.replace("dj", "j").chars())
}

/// The sounds without doubled ones.
fn simplified(sounds: impl Iterator<Item = char>) -> Reading {
    let mut reading: Reading = sounds.collect();
    reading.dedup();
    reading
}

/// How much alike two readings are, from 0 to 1. Zero when they are too different to be the same
/// word: a short one leaves less room for doubt.
pub fn likeness(one: &[char], other: &[char]) -> f32 {
    let length = one.len().max(other.len());
    if length == 0 || one.len().min(other.len()) * 2 < length {
        return 0.0;
    }
    let likeness = 1.0 - distance(one, other) / length as f32;
    let least = match length {
        0..=3 => 0.95,
        4 => 0.88,
        _ => 0.85,
    };
    if likeness >= least { likeness } else { 0.0 }
}

/// How far two readings are apart: the number of sounds to change, less for sounds that are
/// close.
fn distance(one: &[char], other: &[char]) -> f32 {
    let mut above: Vec<f32> = std::iter::once(0.0)
        .chain(other.iter().scan(0.0, |sum, sound| {
            *sum += left_out(*sound);
            Some(*sum)
        }))
        .collect();
    for first in one {
        let mut row = vec![above[0] + left_out(*first)];
        for (index, second) in other.iter().enumerate() {
            let changed = above[index] + change(*first, *second);
            let without_first = above[index + 1] + left_out(*first);
            let without_second = row[index] + left_out(*second);
            row.push(changed.min(without_first).min(without_second));
        }
        above = row;
    }
    above.last().copied().unwrap_or_default()
}

fn is_vowel(sound: char) -> bool {
    "aeiou".contains(sound)
}

/// What it costs to leave a sound out. A number is never left out: it tells names apart.
fn left_out(sound: char) -> f32 {
    match sound {
        '0'..='9' => 3.0,
        _ if is_vowel(sound) => 0.45,
        _ => 1.1,
    }
}

/// What it costs to hear one sound for the other.
fn change(one: char, other: char) -> f32 {
    /// Sounds that are easily mistaken for each other.
    const CLOSE: [&str; 11] = ["bp", "dt", "gkh", "zs", "vf", "wcj", "ie", "ao", "ae", "ou", "vu"];
    if one == other {
        return 0.0;
    }
    if CLOSE.iter().any(|group| group.contains(one) && group.contains(other)) {
        return 0.25;
    }
    if is_vowel(one) && is_vowel(other) { 0.45 } else { 1.0 }
}
