//! What the DJ says, in Romanian or English: what that was, what comes next,
//! and now and then something about it out of what was played before.

use rand::seq::SliceRandom;
use rand::Rng;

use crate::models::Track;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Ro,
    En,
}

impl Lang {
    pub fn of(app: &str) -> Self {
        if app.starts_with("ro") { Lang::Ro } else { Lang::En }
    }
    pub fn tag(self) -> &'static str {
        match self {
            Lang::Ro => "ro",
            Lang::En => "en",
        }
    }
}

/// What is known about the next song.
#[derive(Clone, Debug, Default)]
pub struct About {
    /// Plays in the last 30 days.
    pub month: u32,
    /// Days since it was last heard; None: never.
    pub last: Option<u32>,
    /// Something was listened to before at all (so "never" means something).
    pub known: bool,
    /// Same artist as the song before.
    pub again: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct When {
    pub hour: u32,
    pub minute: u32,
    pub month: u32,
    pub day: u32,
    /// 0 = Monday.
    pub weekday: u32,
}

/// Name of a song or an artist the way one would say it.
pub fn speakable(s: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '(' | '[' | '{' | '【' => depth += 1,
            ')' | ']' | '}' | '】' => depth = (depth - 1).max(0),
            _ if depth > 0 => {}
            '|' | '•' => break,
            '*' | '~' | '^' | '"' | '“' | '”' => {}
            c => out.push(c),
        }
    }
    let low = out.to_lowercase();
    for cut in [" - remaster", " - live", " - radio edit", " - single", " - official", " feat.", " feat ", " ft.", " ft ", " official video", " official audio", " - from ", " - 19", " - 20"] {
        if let Some(i) = low.find(cut).filter(|i| *i > 0 && out.is_char_boundary(*i)) {
            if i < out.len() {
                out.truncate(i);
            }
        }
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let out = out.trim_matches([' ', '-', ',', '.']).to_string();
    // SHOUTED names would be spelled out letter by letter.
    let shouted = out == out.to_uppercase() && out.split(' ').any(|w| w.chars().filter(|c| c.is_alphabetic()).count() > 3);
    let words: Vec<String> = out
        .split(' ')
        .map(|w| {
            let shout = w.chars().count() > if shouted { 1 } else { 3 } && w.chars().any(char::is_alphabetic) && w == w.to_uppercase();
            if shout {
                let mut c = w.chars();
                c.next().map(|f| f.to_string() + &c.as_str().to_lowercase()).unwrap_or_default()
            } else {
                w.to_string()
            }
        })
        .collect();
    if out.is_empty() { s.trim().to_string() } else { words.join(" ") }
}

fn artist(t: &Track, l: Lang) -> String {
    let and = if l == Lang::Ro { "și" } else { "and" };
    let clean = |a: &String| speakable(a).trim_end_matches(" - Topic").replace(" & ", &format!(" {and} "));
    match t.artists.as_slice() {
        [] => String::new(),
        [a] => clean(a),
        [a, b, ..] => format!("{} {and} {}", clean(a), clean(b)),
    }
}

const RO: [&str; 20] = ["zero", "unu", "doi", "trei", "patru", "cinci", "șase", "șapte", "opt", "nouă", "zece", "unsprezece", "doisprezece", "treisprezece", "paisprezece", "cincisprezece", "șaisprezece", "șaptesprezece", "optsprezece", "nouăsprezece"];
const EN: [&str; 20] = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen"];

/// 0..=99 in words; `she`: two and twelve have a form of their own.
fn number(n: u32, l: Lang, she: bool) -> String {
    let n = n.min(99);
    match l {
        Lang::Ro => {
            let small = |n: u32| match (n, she) {
                (1, true) => "una",
                (2, true) => "două",
                (12, true) => "douăsprezece",
                _ => RO[n as usize],
            };
            if n < 20 {
                return small(n).into();
            }
            let tens = ["", "", "douăzeci", "treizeci", "patruzeci", "cincizeci", "șaizeci", "șaptezeci", "optzeci", "nouăzeci"][(n / 10) as usize];
            if n % 10 == 0 { tens.into() } else { format!("{tens} și {}", small(n % 10)) }
        }
        Lang::En => {
            if n < 20 {
                return EN[n as usize].into();
            }
            let tens = ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"][(n / 10) as usize];
            if n % 10 == 0 { tens.into() } else { format!("{tens}-{}", EN[(n % 10) as usize]) }
        }
    }
}

/// "de" goes between a number and what is counted from twenty on.
fn times_ro(n: u32) -> String {
    format!("{}{} ori", number(n, Lang::Ro, true), if n % 100 >= 20 { " de" } else { "" })
}

/// The time to the nearest five minutes.
fn clock(w: When, l: Lang) -> String {
    let m = (w.hour * 60 + w.minute + 2) / 5 * 5 % 1440;
    let (h, m) = (m / 60, m % 60);
    let h12 = |h: u32| if h.is_multiple_of(12) { 12 } else { h % 12 };
    match l {
        Lang::Ro => {
            let of = |h: u32| if h.is_multiple_of(24) { "miezul nopții".to_string() } else { number(h12(h), l, true) };
            match m {
                0 => format!("E {}", of(h)),
                15 => format!("E {} și un sfert", number(h12(h), l, true)),
                30 => format!("E {} și jumătate", number(h12(h), l, true)),
                45 => format!("E {} fără un sfert", number(h12(h + 1), l, true)),
                _ => format!("E {} și {}", number(h12(h), l, true), number(m, l, false)),
            }
        }
        Lang::En => match m {
            0 if h.is_multiple_of(24) => "It's midnight".into(),
            0 => format!("It's {} o'clock", number(h12(h), l, false)),
            15 => format!("It's a quarter past {}", number(h12(h), l, false)),
            30 => format!("It's half past {}", number(h12(h), l, false)),
            45 => format!("It's a quarter to {}", number(h12(h + 1), l, false)),
            5 => format!("It's {} oh five", number(h12(h), l, false)),
            _ => format!("It's {} {}", number(h12(h), l, false), number(m, l, false)),
        },
    }
}

fn hello(w: When, l: Lang) -> &'static str {
    let ro = l == Lang::Ro;
    match (w.month, w.day, w.hour) {
        (12, 24, 5..) => return if ro { "Bună și ajun liniștit!" } else { "Hey, and a merry Christmas Eve!" },
        (12, 25 | 26, _) => return if ro { "Crăciun fericit!" } else { "Merry Christmas!" },
        (12, 31, 5..) => return if ro { "Bună, e ultima zi din an!" } else { "Hey, it's the last day of the year!" },
        (1, 1, _) => return if ro { "La mulți ani!" } else { "Happy New Year!" },
        _ => {}
    }
    match w.hour {
        5..=10 => if ro { "Bună dimineața!" } else { "Good morning!" },
        11..=17 => if ro { "Bună ziua!" } else { "Good afternoon!" },
        18..=22 => if ro { "Bună seara!" } else { "Good evening!" },
        _ => if ro { "Încă ești treaz? Bine, atunci mai punem muzică." } else { "Still up? All right, let's keep the music going." },
    }
}

/// Remembers what was said, so the same words don't come twice in a row.
#[derive(Default)]
pub struct Talker {
    said: Vec<String>,
    greeted: bool,
    /// Talks since the time was told.
    since_time: u32,
}

impl Talker {
    fn pick(&mut self, from: &[&str], rng: &mut impl Rng) -> String {
        let fresh: Vec<&&str> = from.iter().filter(|p| !self.said.iter().any(|s| s == **p)).collect();
        // All of them said not long ago: the one that was longest ago.
        let oldest = || from.iter().copied().min_by_key(|p| self.said.iter().rposition(|s| s == p));
        let p = fresh.choose(rng).map(|p| **p).or_else(oldest).unwrap_or("").to_string();
        self.said.push(p.clone());
        let n = self.said.len();
        if n > 14 {
            self.said.drain(..n - 14);
        }
        p
    }

    pub fn line(&mut self, before: &Track, next: &Track, later: Option<&Track>, about: &About, w: When, l: Lang, rng: &mut impl Rng) -> String {
        let ro = l == Lang::Ro;
        let mut out: Vec<String> = vec![];
        if !self.greeted {
            self.greeted = true;
            out.push(hello(w, l).into());
        }
        let (a, a_by) = (speakable(&before.title), artist(before, l));
        let (b, b_by) = (speakable(&next.title), artist(next, l));

        let was: &[&str] = match (ro, a_by.is_empty()) {
            (true, false) => &["Asta a fost {a}, de la {x}.", "{x}, cu {a}.", "Ai ascultat {a}, de la {x}.", "A fost {x}, cu {a}."],
            (true, true) => &["Asta a fost {a}.", "Ai ascultat {a}."],
            (false, false) => &["That was {a}, by {x}.", "{x} there, with {a}.", "You've been listening to {a}, by {x}."],
            (false, true) => &["That was {a}.", "You've been listening to {a}."],
        };
        // Sometimes straight to the next one.
        if rng.gen_bool(0.8) || out.is_empty() && about.again {
            let p = self.pick(was, rng);
            out.push(p.replace("{a}", &a).replace("{x}", &a_by));
        }

        self.since_time += 1;
        let mut extra = String::new();
        if self.since_time >= 3 && rng.gen_bool(0.6) {
            self.since_time = 0;
            extra = clock(w, l) + ".";
        } else if about.known {
            extra = match (about.month, about.last) {
                (_, None) => self.pick(if ro { &["Pe următoarea încă nu ai ascultat-o aici.", "Acum ceva nou pentru tine."] } else { &["You've never played the next one here before.", "Here's one that's new to you."] }, rng),
                (n, _) if n >= 5 => {
                    let p = self.pick(if ro { &["Pe asta ai pus-o de {n} luna asta, și tot nu te-ai plictisit.", "Urmează una pe care ai ascultat-o de {n} în ultima lună."] } else { &["You've played this one {n} times this month, and you're still not tired of it.", "Next is one you've had on {n} times this month."] }, rng);
                    p.replace("{n}", &if ro { times_ro(n) } else { number(n, l, false) })
                }
                (_, Some(d)) if d >= 60 => {
                    let m = d / 30;
                    let p = self.pick(if ro { &["Pe asta nu ai mai auzit-o de {n} luni.", "Îți mai aduci aminte de asta? Au trecut {n} luni."] } else { &["You haven't heard this one in {n} months.", "Remember this one? It's been {n} months."] }, rng);
                    p.replace("{n}", &number(m, l, true))
                }
                _ => String::new(),
            };
        }
        // Short: the next song starts to sing sooner or later.
        let len = |out: &[String]| out.iter().map(|s| s.chars().count()).sum::<usize>();
        if !extra.is_empty() && len(&out) < 80 {
            out.push(extra);
        }

        let now: &[&str] = match (ro, b_by.is_empty(), about.again) {
            (true, _, true) => &["Rămânem la {y}. Urmează {b}.", "Mai punem una de la {y}: {b}."],
            (false, _, true) => &["Staying with {y}. Here's {b}.", "One more from {y}: {b}."],
            (true, false, _) => &["Urmează {y}, cu {b}.", "Și acum, {b}, de la {y}.", "Mai departe, {y}, cu {b}.", "Vine {b}, de la {y}."],
            (true, true, _) => &["Urmează {b}.", "Și acum, {b}."],
            (false, false, _) => &["Next up, {b}, by {y}.", "And now, {y}, with {b}.", "Here's {y}, with {b}.", "Coming up, {b}, by {y}."],
            (false, true, _) => &["Next up, {b}.", "And now, {b}."],
        };
        let p = self.pick(now, rng);
        out.push(p.replace("{b}", &b).replace("{y}", &b_by));

        if let Some(t) = later.filter(|t| t.artists.first() != next.artists.first() && !t.artists.is_empty()) {
            if len(&out) < 85 && rng.gen_bool(0.35) {
                let p = self.pick(if ro { &["Iar după, {z}.", "Și rămâi pe aproape, vine și {z}."] } else { &["And after that, {z}.", "Stick around, {z} is on the way."] }, rng);
                out.push(p.replace("{z}", &artist(t, l)));
            }
        }
        out.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use rand::SeedableRng;

    use super::*;

    fn song(t: &str, a: &[&str]) -> Track {
        Track { id: t.into(), title: t.into(), artists: a.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn names_as_one_says_them() {
        assert_eq!(speakable("SUBEME LA RADIO (Official Video) ft. Descemer"), "Subeme La Radio");
        assert_eq!(speakable("Perfect fără tine [Live] | Vama"), "Perfect fără tine");
        assert_eq!(speakable("Creep - Remastered 2009"), "Creep");
        assert_eq!(speakable("(I Can't Get No)"), "(I Can't Get No)");
        assert_eq!(speakable("ABBA"), "Abba");
    }

    #[test]
    fn numbers_and_time() {
        assert_eq!(times_ro(5), "cinci ori");
        assert_eq!(times_ro(12), "douăsprezece ori");
        assert_eq!(times_ro(22), "douăzeci și două de ori");
        assert_eq!(number(47, Lang::En, false), "forty-seven");
        let at = |hour, minute| When { hour, minute, month: 5, day: 5, weekday: 1 };
        assert_eq!(clock(at(21, 14), Lang::Ro), "E nouă și un sfert");
        assert_eq!(clock(at(14, 44), Lang::Ro), "E trei fără un sfert");
        assert_eq!(clock(at(23, 59), Lang::Ro), "E miezul nopții");
        assert_eq!(clock(at(12, 31), Lang::Ro), "E douăsprezece și jumătate");
        assert_eq!(clock(at(8, 22), Lang::En), "It's eight twenty");
        assert_eq!(clock(at(0, 1), Lang::En), "It's midnight");
    }

    #[test]
    fn says_both_songs_and_does_not_repeat() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(7);
        let w = When { hour: 20, minute: 10, month: 12, day: 24, weekday: 3 };
        for l in [Lang::Ro, Lang::En] {
            let mut t = Talker::default();
            let mut last = String::new();
            for i in 0..60 {
                let about = About { month: i % 9, last: (i % 4 > 0).then_some(i * 3), known: i > 3, again: i % 7 == 6 };
                let (a, b) = (song("Prima", &["Ana"]), song("A doua", if i % 7 == 6 { &["Ana"] } else { &["Bob", "Cor"] }));
                let s = t.line(&a, &b, Some(&song("X", &["Dan"])), &about, w, l, &mut rng);
                assert!(s.contains("A doua") && !s.contains('{') && s.chars().count() < 200, "{s}");
                assert_ne!(s, last);
                assert_eq!(i == 0, s.contains("ajun") || s.contains("Christmas"), "{s}");
                if i < 12 {
                    eprintln!("{s}");
                }
                last = s;
            }
        }
    }
}
