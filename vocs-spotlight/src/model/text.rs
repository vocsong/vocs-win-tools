//! How well what was typed fits a name.

/// Lower case, without accents, one character for one character.
pub fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let c = c.to_lowercase().next().unwrap_or(c);
    match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'ì'..='ï' | 'ī' | 'į' => 'i',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ś' | 'š' | 'ş' => 's',
        'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        _ => c,
    }
}

pub fn folded(text: &str) -> String {
    text.chars().map(fold).collect()
}

/// What was typed, taken apart once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Needle {
    /// Folded, without spaces around it.
    pub whole: Vec<char>,
    pub words: Vec<Vec<char>>,
}

impl Needle {
    pub fn new(text: &str) -> Self {
        let whole = folded(text.trim());
        let words = whole.split_whitespace().map(|w| w.chars().collect()).collect();
        Self { whole: whole.chars().collect(), words }
    }

    pub fn is_empty(&self) -> bool {
        self.whole.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fit {
    /// Up to 1000, for the very same text.
    pub score: i32,
    /// Which characters of the name were typed, in order.
    pub marks: Vec<u32>,
}

/// A name, taken apart. For the few thousand names that are matched generously.
pub struct Name {
    chars: Vec<char>,
    /// Positions where a word starts, also inside `camelCase` and before a number.
    starts: Vec<usize>,
}

impl Name {
    pub fn new(text: &str) -> Self {
        let raw: Vec<char> = text.chars().collect();
        let starts = (0..raw.len())
            .filter(|&i| {
                let c = raw[i];
                let Some(before) = i.checked_sub(1).map(|i| raw[i]) else {
                    return c.is_alphanumeric();
                };
                c.is_alphanumeric()
                    && (!before.is_alphanumeric()
                        || (c.is_uppercase() && before.is_lowercase())
                        || (c.is_numeric() && before.is_alphabetic()))
            })
            .collect();
        Self { chars: raw.into_iter().map(fold).collect(), starts }
    }

    pub fn fit(&self, needle: &Needle) -> Option<Fit> {
        if needle.is_empty() {
            return None;
        }
        let whole = self.fit_word(&needle.whole);
        if needle.words.len() < 2 {
            return whole;
        }
        // In any order, and each word on its own.
        let mut marks = Vec::new();
        let mut sum = 0;
        for word in &needle.words {
            let Some(fit) = self.fit_word(word) else { return whole };
            sum += fit.score;
            marks.extend(fit.marks);
        }
        marks.sort_unstable();
        marks.dedup();
        let apart = Fit { score: sum / needle.words.len() as i32 - 40, marks };
        match whole {
            Some(whole) if whole.score >= apart.score => Some(whole),
            _ => Some(apart),
        }
    }

    fn fit_word(&self, word: &[char]) -> Option<Fit> {
        let run = |at: usize| (at as u32..(at + word.len()) as u32).collect::<Vec<_>>();
        // The more of the name was typed, the better.
        let rest = |most: i32| {
            let share = word.len() as f32 / self.chars.len().max(1) as f32;
            (most as f32 * share.min(1.0)) as i32
        };
        if self.chars == word {
            return Some(Fit { score: 1000, marks: run(0) });
        }
        if self.chars.starts_with(word) {
            return Some(Fit { score: 860 + rest(90), marks: run(0) });
        }
        let begins = |&&at: &&usize| self.chars[at..].starts_with(word);
        if let Some(&at) = self.starts.iter().find(begins) {
            return Some(Fit { score: 760 + rest(90), marks: run(at) });
        }
        if let Some(marks) = self.initials(word) {
            return Some(Fit { score: 740 + rest(60), marks });
        }
        if word.len() >= 2
            && let Some(at) = self.chars.windows(word.len()).position(|w| w == word)
        {
            return Some(Fit { score: 540 + rest(90), marks: run(at) });
        }
        self.typo(word).or_else(|| self.scattered(word))
    }

    /// `vsc` for Visual Studio Code, and `viscode` too: each piece begins a word.
    fn initials(&self, word: &[char]) -> Option<Vec<u32>> {
        fn go(name: &Name, word: &[char], from: usize, marks: &mut Vec<u32>) -> bool {
            if word.is_empty() {
                return true;
            }
            for &start in name.starts.iter().filter(|&&s| s >= from) {
                let same = name.chars[start..].iter().zip(word).take_while(|(a, b)| a == b).count();
                // Longest piece first. It nearly always is the right one.
                for take in (1..=same).rev() {
                    marks.extend(start as u32..(start + take) as u32);
                    if go(name, &word[take..], start + take, marks) {
                        return true;
                    }
                    marks.truncate(marks.len() - take);
                }
            }
            false
        }
        if word.len() < 2 || word.len() > 12 || self.starts.len() > 12 {
            return None;
        }
        let mut marks = Vec::new();
        go(self, word, 0, &mut marks).then_some(marks)
    }

    /// One wrong, missing, extra or swapped letter at the start of a word: `chorme`, `notpad`.
    fn typo(&self, word: &[char]) -> Option<Fit> {
        if word.len() < 4 {
            return None;
        }
        self.starts.iter().find_map(|&start| {
            // The first letter is hardly ever the wrong one.
            if self.chars[start] != word[0] {
                return None;
            }
            let name = &self.chars[start..];
            let same = name.iter().zip(word).take_while(|(a, b)| a == b).count();
            let begins = |skip_name: usize, skip_word: usize| {
                let (Some(name), Some(word)) =
                    (name.get(same + skip_name..), word.get(same + skip_word..))
                else {
                    return None;
                };
                name.starts_with(word).then_some(same + skip_name + word.len())
            };
            let swapped = || {
                let (n, w) = (name.get(same..same + 2)?, word.get(same..same + 2)?);
                (n[0] == w[1] && n[1] == w[0]).then(|| begins(2, 2)).flatten()
            };
            let end = swapped().or_else(|| begins(1, 1)).or_else(|| begins(1, 0));
            let end = end.or_else(|| begins(0, 1))?;
            let marks = (start as u32..(start + end) as u32).collect();
            Some(Fit { score: 480, marks })
        })
    }

    /// The letters in order with gaps between them, starting where a word starts.
    fn scattered(&self, word: &[char]) -> Option<Fit> {
        if word.len() < 3 {
            return None;
        }
        self.starts.iter().filter(|&&s| self.chars[s] == word[0]).find_map(|&start| {
            let mut marks = vec![start as u32];
            let mut at = start + 1;
            for &c in &word[1..] {
                let found = at + self.chars[at..].iter().position(|&n| n == c)?;
                marks.push(found as u32);
                at = found + 1;
            }
            let spread = at - start;
            // Letters picked from all over the place mean nothing.
            (spread <= word.len() * 2 + 1)
                .then(|| Fit { score: 420 - 12 * (spread - word.len()) as i32, marks })
        })
    }
}

/// A one-off match.
pub fn fit(needle: &Needle, name: &str) -> Option<Fit> {
    Name::new(name).fit(needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(typed: &str, name: &str) -> i32 {
        fit(&Needle::new(typed), name).map_or(0, |f| f.score)
    }

    fn marked(typed: &str, name: &str) -> String {
        let chars: Vec<char> = name.chars().collect();
        let marks = fit(&Needle::new(typed), name).unwrap().marks;
        marks.iter().map(|&i| chars[i as usize]).collect()
    }

    #[test]
    fn better_fits_score_higher() {
        let order = [
            score("code", "Code"),
            score("code", "Code Writer"),
            score("code", "Visual Studio Code"),
            score("code", "Barcodes"),
            score("code", "Colder"),
        ];
        assert!(order.is_sorted_by(|a, b| a > b), "{order:?}");
        assert_eq!(score("code", "Paint"), 0);
        assert_eq!(score("", "Paint"), 0);
        assert!(score("vis", "Vision") > score("vis", "Visual Studio Installer"));
    }

    #[test]
    fn first_letters_find_a_name() {
        assert_eq!(marked("vsc", "Visual Studio Code"), "VSC");
        assert_eq!(marked("viscode", "Visual Studio Code"), "VisCode");
        assert_eq!(marked("ps", "PowerShell"), "PS");
        assert_eq!(marked("w11", "Windows 11"), "W11");
        assert!(score("vsc", "Visual Studio Code") > score("vsc", "TVSchedule"));
    }

    #[test]
    fn words_come_in_any_order() {
        assert_eq!(marked("code visual", "Visual Studio Code"), "VisualCode");
        assert_eq!(score("code paint", "Visual Studio Code"), 0);
        assert!(
            score("studio code", "Visual Studio Code") > score("code studio", "Visual Studio Code")
        );
    }

    #[test]
    fn one_slip_is_forgiven() {
        for typed in ["chorme", "chrme", "chrrome", "chrime", "chrom"] {
            assert!(score(typed, "Google Chrome") > 0, "{typed}");
        }
        assert!(score("chorme", "Google Chrome") < score("chrome", "Google Chrome"));
        assert_eq!(score("chxxme", "Google Chrome"), 0);
        assert_eq!(score("xhrome", "Google Chrome"), 0);
    }

    #[test]
    fn case_and_accents_do_not_matter() {
        assert_eq!(score("RESUME", "résumé"), 1000);
        assert_eq!(score("übung", "Ubung"), 1000);
        assert_eq!(marked("é", "Café Éclair"), "É");
    }

    #[test]
    fn letters_from_all_over_do_not_count() {
        assert_eq!(score("cat", "Computer Management Snapshot"), 0);
        assert!(score("ntpd", "Notepad") > 0);
    }
}
