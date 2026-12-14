//! Facets computed from font data: writing systems, languages and the
//! appearance class. Computed once per face at scan time.

/// A writing system and the code points that show a font supports it.
pub struct Script {
    pub name: &'static str,
    /// Inclusive ranges to count in.
    pub ranges: &'static [(u32, u32)],
    /// Code points of those ranges a font must have.
    pub need: u32,
}

/// Index in this table = bit in a face's `scripts` mask.
pub const SCRIPTS: &[Script] = &[
    Script { name: "Latin", ranges: &[(0x41, 0x5A), (0x61, 0x7A)], need: 52 },
    Script { name: "Latin Extended", ranges: &[(0x100, 0x17F)], need: 100 },
    Script { name: "Vietnamese", ranges: &[(0x1EA0, 0x1EF9)], need: 80 },
    Script { name: "Cyrillic", ranges: &[(0x410, 0x44F)], need: 64 },
    Script { name: "Greek", ranges: &[(0x391, 0x3A1), (0x3A3, 0x3A9), (0x3B1, 0x3C9)], need: 48 },
    Script { name: "Arabic", ranges: &[(0x621, 0x64A)], need: 36 },
    Script { name: "Hebrew", ranges: &[(0x5D0, 0x5EA)], need: 27 },
    Script { name: "Armenian", ranges: &[(0x531, 0x556), (0x561, 0x586)], need: 70 },
    Script { name: "Georgian", ranges: &[(0x10D0, 0x10F0)], need: 33 },
    Script { name: "Devanagari", ranges: &[(0x905, 0x939)], need: 44 },
    Script { name: "Bengali", ranges: &[(0x985, 0x9B9)], need: 35 },
    Script { name: "Gurmukhi", ranges: &[(0xA05, 0xA39)], need: 35 },
    Script { name: "Gujarati", ranges: &[(0xA85, 0xAB9)], need: 38 },
    Script { name: "Tamil", ranges: &[(0xB85, 0xBB9)], need: 28 },
    Script { name: "Telugu", ranges: &[(0xC05, 0xC39)], need: 40 },
    Script { name: "Kannada", ranges: &[(0xC85, 0xCB9)], need: 40 },
    Script { name: "Malayalam", ranges: &[(0xD05, 0xD39)], need: 40 },
    Script { name: "Sinhala", ranges: &[(0xD85, 0xDC6)], need: 40 },
    Script { name: "Thai", ranges: &[(0xE01, 0xE2E)], need: 44 },
    Script { name: "Lao", ranges: &[(0xE81, 0xEAE)], need: 25 },
    Script { name: "Khmer", ranges: &[(0x1780, 0x17B3)], need: 45 },
    Script { name: "Myanmar", ranges: &[(0x1000, 0x1021)], need: 30 },
    Script { name: "Tibetan", ranges: &[(0xF40, 0xF6C)], need: 35 },
    Script { name: "Ethiopic", ranges: &[(0x1200, 0x1248)], need: 60 },
    Script { name: "Japanese", ranges: &[(0x3041, 0x3093), (0x30A1, 0x30F6)], need: 160 },
    Script { name: "Korean", ranges: &[(0xAC00, 0xD7A3)], need: 2000 },
    Script { name: "Chinese", ranges: &[(0x4E00, 0x9FFF)], need: 3000 },
    Script { name: "Emoji", ranges: &[(0x1F600, 0x1F64F)], need: 60 },
    Script { name: "Math", ranges: &[(0x2200, 0x22FF)], need: 120 },
    Script { name: "Symbols", ranges: &[(0x2190, 0x21FF), (0x25A0, 0x25FF), (0x2600, 0x26FF)], need: 200 },
];

pub struct Language {
    pub name: &'static str,
    /// Bit of the script it needs (index into [`SCRIPTS`]).
    pub script: u8,
    /// Letters beyond the basic script that the language needs.
    pub letters: &'static str,
    pub sample: &'static str,
}

/// Index in this table = bit in a face's `langs` mask.
pub const LANGUAGES: &[Language] = &[
    Language { name: "English", script: 0, letters: "", sample: "The quick brown fox jumps over the lazy dog" },
    Language { name: "German", script: 0, letters: "äöüÄÖÜß", sample: "Zwölf Boxkämpfer jagen Viktor quer über den großen Sylter Deich" },
    Language { name: "French", script: 0, letters: "àâçéèêëîïôùûüœÀÉÈÊÇ", sample: "Portez ce vieux whisky au juge blond qui fume" },
    Language { name: "Spanish", script: 0, letters: "áéíñóúü¿¡ÁÉÍÑÓÚ", sample: "El veloz murciélago hindú comía feliz cardillo y kiwi" },
    Language { name: "Portuguese", script: 0, letters: "ãõáéíóúâêôçàÃÕÇ", sample: "Luís argüia à Júlia que brações, fé, chá, óxido, pôr, zângão eram palavras" },
    Language { name: "Italian", script: 0, letters: "àèéìòùÀÈ", sample: "Quel vituperabile xenofobo zelante assaggia il whisky ed esclama: alleluja!" },
    Language { name: "Dutch", script: 0, letters: "éëïóöü", sample: "Pa's wijze lynx bezag vroom het fikse aquaduct" },
    Language { name: "Swedish", script: 0, letters: "åäöÅÄÖ", sample: "Flygande bäckasiner söka hwila på mjuka tuvor" },
    Language { name: "Danish", script: 0, letters: "æøåÆØÅ", sample: "Quizdeltagerne spiste jordbær med fløde, mens cirkusklovnen Walther spillede på xylofon" },
    Language { name: "Norwegian", script: 0, letters: "æøåÆØÅ", sample: "Vår sære Zulu fra badeøya spilte jo whist og quickstep i min taxi" },
    Language { name: "Finnish", script: 0, letters: "äöÄÖ", sample: "Törkylempijävongahdus" },
    Language { name: "Icelandic", script: 0, letters: "áðéíóúýþæöÐÞ", sample: "Kæmi ný öxi hér, ykist þjófum nú bæði víl og ádrepa" },
    Language { name: "Polish", script: 0, letters: "ąćęłńóśźżĄĆĘŁŃŚŹŻ", sample: "Pchnąć w tę łódź jeża lub ośm skrzyń fig" },
    Language { name: "Czech", script: 0, letters: "áčďéěíňóřšťúůýžČŘŠŽ", sample: "Příliš žluťoučký kůň úpěl ďábelské ódy" },
    Language { name: "Slovak", script: 0, letters: "áäčďéíĺľňóôŕšťúýž", sample: "Kŕdeľ šťastných ďatľov učí pri ústí Váhu mĺkveho koňa obhrýzať kôru" },
    Language { name: "Hungarian", script: 0, letters: "áéíóöőúüűÁÉŐŰ", sample: "Árvíztűrő tükörfúrógép" },
    Language { name: "Romanian", script: 0, letters: "ăâîșțĂÂÎȘȚ", sample: "Muzicologă în bej vând whisky și tequila, preț fix" },
    Language { name: "Turkish", script: 0, letters: "çğıİöşüÇĞÖŞÜ", sample: "Pijamalı hasta yağız şoföre çabucak güvendi" },
    Language { name: "Croatian", script: 0, letters: "čćđšžČĆĐŠŽ", sample: "Gojazni đačić s biciklom drži hmelj i finu vatu u džepu nošnje" },
    Language { name: "Lithuanian", script: 0, letters: "ąčęėįšųūžĄČĘĖĮŠŲŪŽ", sample: "Įlinkdama fechtuotojo špaga sublykčiojusi pragręžė apvalų arbūzą" },
    Language { name: "Latvian", script: 0, letters: "āčēģīķļņšūžĀČĒĢĪĶĻŅŠŪŽ", sample: "Glāžšķūņa rūķīši dzērumā čiepj Baha koncertflīģeļu vākus" },
    Language { name: "Estonian", script: 0, letters: "äöõüšžÄÖÕÜ", sample: "Põdur Zagrebi tšellomängija-följetonist Ciqo külmetas kehvas garaažis" },
    Language { name: "Vietnamese", script: 2, letters: "ăâđêôơưĂÂĐÊÔƠƯạảấầẩẫậ", sample: "Do bạch kim rất quý nên sẽ dùng để lắp vô xương" },
    Language { name: "Russian", script: 3, letters: "ёЁ", sample: "Съешь же ещё этих мягких французских булок да выпей чаю" },
    Language { name: "Ukrainian", script: 3, letters: "ґєіїҐЄІЇ", sample: "Чуєш їх, доцю, га? Кумедна ж ти, прощайся без ґольфів!" },
    Language { name: "Bulgarian", script: 3, letters: "", sample: "Ах чудна българска земьо, полюшвай цъфтящи жита" },
    Language { name: "Serbian", script: 3, letters: "ђјљњћџЂЈЉЊЋЏ", sample: "Фијуче ветар у шибљу, леди пасаже и куће иза њих" },
    Language { name: "Greek", script: 4, letters: "άέήίόύώΆΈΉΊΌΎΏ", sample: "Ξεσκεπάζω την ψυχοφθόρα βδελυγμία" },
    Language { name: "Arabic", script: 5, letters: "", sample: "نص حكيم له سر قاطع وذو شأن عظيم مكتوب على ثوب أخضر" },
    Language { name: "Hebrew", script: 6, letters: "", sample: "דג סקרן שט בים מאוכזב ולפתע מצא חברה" },
    Language { name: "Hindi", script: 9, letters: "", sample: "ऋषियों को सताने वाले दुष्ट राक्षसों के राजा रावण का सर्वनाश" },
    Language { name: "Thai", script: 18, letters: "", sample: "เป็นมนุษย์สุดประเสริฐเลิศคุณค่า" },
    Language { name: "Japanese", script: 24, letters: "", sample: "いろはにほへと ちりぬるを わかよたれそ" },
    Language { name: "Korean", script: 25, letters: "", sample: "키스의 고유조건은 입술끼리 만나야 하고" },
    Language { name: "Chinese", script: 26, letters: "的一是不了人我在有他这为之大来以个中上们", sample: "天地玄黄 宇宙洪荒 日月盈昃 辰宿列张" },
];

fn has(coverage: &[(u32, u32)], cp: u32) -> bool {
    let i = coverage.partition_point(|(_, last)| *last < cp);
    coverage.get(i).is_some_and(|(first, _)| *first <= cp)
}

/// Code points of `first..=last` present in the sorted coverage ranges.
fn count_in(coverage: &[(u32, u32)], first: u32, last: u32) -> u32 {
    let start = coverage.partition_point(|(_, b)| *b < first);
    let mut n = 0;
    for (a, b) in &coverage[start..] {
        if *a > last {
            break;
        }
        n += (*b).min(last) - (*a).max(first) + 1;
    }
    n
}

/// Bit mask over [`SCRIPTS`].
pub fn scripts(coverage: &[(u32, u32)]) -> u64 {
    let mut mask = 0u64;
    for (i, s) in SCRIPTS.iter().enumerate() {
        let n: u32 = s.ranges.iter().map(|(a, b)| count_in(coverage, *a, *b)).sum();
        if n >= s.need {
            mask |= 1 << i;
        }
    }
    mask
}

/// Bit mask over [`LANGUAGES`].
pub fn languages(coverage: &[(u32, u32)], scripts: u64) -> u64 {
    let mut mask = 0u64;
    for (i, l) in LANGUAGES.iter().enumerate() {
        if scripts & (1 << l.script) != 0 && l.letters.chars().all(|c| has(coverage, c as u32)) {
            mask |= 1 << i;
        }
    }
    mask
}

pub const CLASS_UNKNOWN: u8 = 0;
pub const CLASS_SERIF: u8 = 1;
pub const CLASS_SANS: u8 = 2;
pub const CLASS_SLAB: u8 = 3;
pub const CLASS_MONO: u8 = 4;
pub const CLASS_SCRIPT: u8 = 5;
pub const CLASS_HANDWRITING: u8 = 6;
pub const CLASS_DISPLAY: u8 = 7;
pub const CLASS_SYMBOL: u8 = 8;

pub const CLASS_NAMES: [&str; 9] = [
    "Unclassified",
    "Serif",
    "Sans serif",
    "Slab serif",
    "Monospaced",
    "Script",
    "Handwriting",
    "Display",
    "Symbol",
];

/// Guesses the appearance class from PANOSE, the OS/2 family class and,
/// last, the name. A heuristic: the user can correct it per family.
pub fn classify(
    panose: &[u8; 10],
    family_class: i16,
    monospace: bool,
    scripts: u64,
    family: &str,
    symbol_cmap: bool,
) -> u8 {
    let name = family.to_lowercase();
    let word = |w: &str| name.split(|c: char| !c.is_alphanumeric()).any(|p| p == w);
    if symbol_cmap || panose[0] == 5 || (family_class >> 8) == 12 {
        return CLASS_SYMBOL;
    }
    // No basic Latin and no other script: icons, dingbats, emoji.
    if scripts & !((1 << 27) | (1 << 28) | (1 << 29)) == 0 {
        return CLASS_SYMBOL;
    }
    if word("handwriting") || word("hand") || word("marker") || word("brush") {
        return CLASS_HANDWRITING;
    }
    if panose[0] == 3 || (family_class >> 8) == 10 || word("script") {
        return CLASS_SCRIPT;
    }
    if monospace {
        return CLASS_MONO;
    }
    if panose[0] == 4 || (family_class >> 8) == 9 {
        return CLASS_DISPLAY;
    }
    if panose[0] == 2 {
        match panose[1] {
            4..=6 => return CLASS_SLAB,
            2 | 3 | 7..=10 | 14 => return CLASS_SERIF,
            11..=13 | 15 => return CLASS_SANS,
            _ => {}
        }
    }
    match family_class >> 8 {
        4 | 5 => return CLASS_SLAB,
        1..=3 | 7 => return CLASS_SERIF,
        8 => return CLASS_SANS,
        _ => {}
    }
    if word("slab") {
        CLASS_SLAB
    } else if word("sans") || word("grotesk") || word("grotesque") || word("gothic") {
        CLASS_SANS
    } else if word("serif") || word("antiqua") || word("roman") {
        CLASS_SERIF
    } else if word("mono") || word("code") {
        CLASS_MONO
    } else {
        CLASS_UNKNOWN
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latin_and_languages() {
        let cov = vec![(0x20, 0x7E), (0xA0, 0xFF)];
        let s = scripts(&cov);
        assert_eq!(s & 1, 1);
        assert_eq!(s & (1 << 3), 0, "no Cyrillic");
        let l = languages(&cov, s);
        let bit = |name: &str| 1u64 << LANGUAGES.iter().position(|x| x.name == name).unwrap();
        assert_ne!(l & bit("English"), 0);
        assert_ne!(l & bit("German"), 0);
        assert_eq!(l & bit("Polish"), 0);
        assert_eq!(l & bit("Russian"), 0);
    }

    #[test]
    fn tables_fit_a_mask() {
        assert!(SCRIPTS.len() <= 64 && LANGUAGES.len() <= 64);
        assert!(LANGUAGES.iter().all(|l| (l.script as usize) < SCRIPTS.len()));
    }

    #[test]
    fn classes() {
        let mut p = [0u8; 10];
        p[0] = 2;
        p[1] = 11;
        assert_eq!(classify(&p, 0, false, 1, "Arial", false), CLASS_SANS);
        p[1] = 2;
        assert_eq!(classify(&p, 0, false, 1, "Times", false), CLASS_SERIF);
        assert_eq!(classify(&[0; 10], 0, true, 1, "Whatever", false), CLASS_MONO);
        assert_eq!(classify(&[0; 10], 0, false, 1, "Open Sans", false), CLASS_SANS);
        assert_eq!(classify(&[0; 10], 0, false, 0, "Icons", false), CLASS_SYMBOL);
    }
}
