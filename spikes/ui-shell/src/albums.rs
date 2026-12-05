//! A made-up catalogue for the search popup: about 200 "Artist - Album (year)"
//! strings, half Latin and half Cyrillic. None of it comes from a real library.

const LATIN_ARTISTS: [&str; 10] = [
    "Amber Kettle",
    "Brass Meridian",
    "Cold Harbour Trio",
    "Daphne Unwin",
    "Elm & Ivory",
    "Fjord Machine",
    "Glass Orchard",
    "Hollow Lantern",
    "Indigo Freight",
    "Juniper Static",
];

const LATIN_TITLES: [&str; 10] = [
    "Afterglow Hotel",
    "Borrowed Weather",
    "Cartography for Beginners",
    "Déjà Vu in Blue",
    "Every Quiet Engine",
    "Fever of the North",
    "Garden at Midnight",
    "Half a Lighthouse",
    "Ink and Thunder",
    "Jupiter Is a Rumour",
];

const CYRILLIC_ARTISTS: [&str; 10] = [
    "Апрельский Патруль",
    "Бумажный Маяк",
    "Вечерний Трамвай",
    "Гроза и Ёж",
    "Дальний Свет",
    "Ёлочный Базар",
    "Жёлтая Подлодка Снов",
    "Зимний Причал",
    "Июльский Поезд",
    "Киты над Городом",
];

const CYRILLIC_TITLES: [&str; 10] = [
    "Письма из тумана",
    "Последний снег",
    "Песни пустых дворов",
    "Полночь на крыше",
    "Тёплый асфальт",
    "Утро без новостей",
    "Фонари и мосты",
    "Чай с облаками",
    "Шум прибоя",
    "Эхо старого радио",
];

/// The searchable list of albums.
pub struct Catalogue {
    albums: Vec<String>,
    /// The same strings lowercased once, for case-insensitive matching.
    lowercased: Vec<String>,
}

impl Catalogue {
    /// Builds the catalogue. The order mixes both alphabets so that an empty
    /// query already shows Latin and Cyrillic rows next to each other.
    pub fn new() -> Self {
        let mut albums = Vec::with_capacity(200);
        for index in 0..100 {
            let (artist, title) = (index / 10, index % 10);
            let year = 1968 + (index * 7) % 57;
            albums.push(format!("{} — {} ({})", LATIN_ARTISTS[artist], LATIN_TITLES[title], year));
            albums.push(format!("{} — {} ({})", CYRILLIC_ARTISTS[artist], CYRILLIC_TITLES[title], year + 1));
        }
        let lowercased = albums.iter().map(|album| album.to_lowercase()).collect();
        Self { albums, lowercased }
    }

    pub fn len(&self) -> usize {
        self.albums.len()
    }

    pub fn album(&self, index: usize) -> &str {
        &self.albums[index]
    }

    /// Returns the indices of the albums that contain every
    /// whitespace-separated term of `query`, case-insensitively. An empty
    /// query matches everything.
    ///
    /// This is a plain substring filter, enough to prove the popup; the real
    /// app is expected to use a fuzzy matcher.
    pub fn filter(&self, query: &str) -> Vec<usize> {
        let query = query.to_lowercase();
        let terms: Vec<&str> = query.split_whitespace().collect();
        self.lowercased
            .iter()
            .enumerate()
            .filter(|(_, album)| terms.iter().all(|term| album.contains(term)))
            .map(|(index, _)| index)
            .collect()
    }
}
