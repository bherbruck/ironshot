use super::Viseme;

/// Map English spelling to deduplicated mouth shapes. Punctuation and
/// case are ignored. Use timed visemes for pronunciations the spelling
/// heuristic misses or for dialogue in other languages.
pub fn word_visemes(word: &str) -> Vec<Viseme> {
    use Viseme::*;
    let mut letters: Vec<u8> = word
        .bytes()
        .filter(u8::is_ascii_alphabetic)
        .map(|b| b.to_ascii_lowercase())
        .collect();
    let mut result = Vec::new();
    let vowel = |c: &u8| b"aeiou".contains(c);
    let n = letters.len();
    let silent_e = n > 2
        && letters[n - 1] == b'e'
        && !vowel(&letters[n - 2])
        && !b"ly".contains(&letters[n - 2])
        && letters[..n - 1].iter().any(vowel);
    if silent_e {
        letters.pop();
    }
    let short_oo = letters.starts_with(b"blood") || letters.starts_with(b"flood");
    let would = [b"would".as_slice(), b"could", b"should"]
        .iter()
        .any(|w| letters.starts_with(w));
    let silent_l = would
        || [
            b"talk".as_slice(),
            b"walk",
            b"chalk",
            b"calm",
            b"palm",
            b"half",
            b"calf",
        ]
        .iter()
        .any(|w| letters.starts_with(w));
    let n = letters.len();
    let mut i = 0;
    while i < n {
        let pair = match letters.get(i..i + 2) {
            Some(b"th") => Some(Th),
            Some(b"sh" | b"ch") => Some(Ch),
            Some(b"ph") => Some(Fv),
            Some(b"wh" | b"qu") => Some(Ooh),
            Some(b"ng" | b"ck") => Some(Dd),
            Some(b"ee" | b"ea") => Some(Ee),
            Some(b"oo") => Some(if short_oo { Ah } else { Ooh }),
            Some(b"ue") if i + 2 == n => Some(Ooh),
            Some(b"ou") if would || (i > 0 && letters[i - 1] == b'y') => Some(Ooh),
            Some(b"oa" | b"ow" | b"ou") => Some(Oh),
            Some(b"ai" | b"ay") => Some(Eh),
            _ => None,
        };
        let shape = pair.unwrap_or_else(|| match letters[i] {
            b'm' | b'b' | b'p' => Mm,
            b'f' | b'v' => Fv,
            b'w' | b'u' => Ooh,
            b'j' => Ch,
            b'a' if silent_e && i + 2 == n => Eh,
            b'a' => Ah,
            b'e' if n <= 2 && i + 1 == n => Ee,
            b'e' => Eh,
            b'i' if n == 1
                || (silent_e && i + 2 == n)
                || (i == 0 && n == 2 && word.contains('\'')) =>
            {
                Ah
            }
            b'y' if i + 1 == n && !letters[..i].iter().any(vowel) => Ah,
            b'i' | b'y' => Ee,
            b'o' if matches!(
                letters.as_slice(),
                b"to" | b"do" | b"who" | b"two" | b"mov" | b"prov"
            ) || letters.starts_with(b"moving")
                || (i == 1 && letters.starts_with(b"toda")) =>
            {
                Ooh
            }
            b'o' => Oh,
            b'h' if letters.get(i + 1).is_some_and(vowel) => Rest,
            b'l' if silent_l => Rest,
            _ => Dd,
        });
        if shape != Rest && result.last() != Some(&shape) {
            result.push(shape);
        }
        i += if pair.is_some() { 2 } else { 1 };
    }
    result
}
