//! Danish genre names. The picker in Nuvio's Discover and the text on a card
//! use slightly different names; both are kept as the TVs show them today.

/// The picker names of a stored genre. TMDB's joined TV genres count for both
/// halves. None: a genre without a Danish name keeps its own.
fn picker(genre: &str) -> Option<&'static [&'static str]> {
    Some(match genre.trim().to_lowercase().as_str() {
        "action" => &["Action"],
        "adventure" | "eventyr" => &["Eventyr"],
        "action & adventure" => &["Action", "Eventyr"],
        "animation" => &["Animation"],
        "comedy" | "komedie" => &["Komedie"],
        "crime" | "krimi" | "kriminalitet" => &["Krimi"],
        "documentary" | "dokumentar" => &["Dokumentar"],
        "drama" => &["Drama"],
        "family" | "familie" => &["Familie"],
        "fantasy" => &["Fantasy"],
        "science fiction" | "science-fiction" | "sci-fi" => &["Science fiction"],
        "sci-fi & fantasy" => &["Science fiction", "Fantasy"],
        "history" | "historie" => &["Historie"],
        "horror" | "gyser" => &["Gyser"],
        "music" | "musik" => &["Musik"],
        "mystery" | "mysterium" => &["Mysterier"],
        "romance" | "romantik" => &["Romantik"],
        "thriller" => &["Thriller"],
        "tv movie" | "tv-film" => &["TV-film"],
        "war" | "krig" => &["Krig"],
        "war & politics" | "krig og politik" => &["Krig og politik"],
        "western" => &["Western"],
        "kids" | "children" | "børn" => &["Børn"],
        "reality" => &["Reality"],
        "talk" => &["Talkshow"],
        "news" => &["Nyheder"],
        "soap" => &["Sæbeopera"],
        _ => return None,
    })
}

/// The picker names of a title, each once.
fn labels(genres: &[String]) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for genre in genres.iter().map(|g| g.trim()).filter(|g| !g.is_empty()) {
        for label in picker(genre).unwrap_or(&[genre]) {
            if !out.contains(label) {
                out.push(label);
            }
        }
    }
    out
}

/// Does the title have the picked genre? English names from an older
/// installation work too.
pub fn has(genres: &[String], picked: &str) -> bool {
    let picked = picked.trim();
    let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    let own = [picked];
    let wanted: &[&str] = picker(picked).unwrap_or(&own);
    labels(genres).iter().any(|label| wanted.iter().any(|w| same(label, w))) || genres.iter().any(|genre| same(genre.trim(), picked))
}

/// A shorter row is scrolled through faster than filtered.
const PICKER_TITLES: usize = 15;

/// The choices of a row's picker: genres with at least two titles, in Danish
/// alphabetical order. Empty when the row needs no picker.
pub fn options<'a>(titles: impl ExactSizeIterator<Item = &'a [String]>) -> Vec<String> {
    if titles.len() < PICKER_TITLES {
        return Vec::new();
    }
    let mut counts = std::collections::HashMap::<&str, usize>::new();
    for genres in titles {
        for label in labels(genres) {
            *counts.entry(label).or_default() += 1;
        }
    }
    let mut out: Vec<String> = counts.into_iter().filter(|(_, n)| *n >= 2).map(|(label, _)| label.to_string()).collect();
    out.sort_by_key(|label| (danish_order(label), label.clone()));
    if out.len() < 2 { Vec::new() } else { out }
}

/// Æ, Ø and Å come after Z: `{`, `|` and `}` follow `z` in ASCII.
pub(super) fn danish_order(text: &str) -> String {
    text.to_lowercase().replace('æ', "{").replace('ø', "|").replace('å', "}")
}

/// The genres as written on a card.
pub fn danish(genres: &[String]) -> Vec<String> {
    genres.iter().map(|g| g.trim()).filter(|g| !g.is_empty()).map(|g| card_name(g).unwrap_or(g).to_string()).collect()
}

fn card_name(genre: &str) -> Option<&'static str> {
    Some(match genre.to_lowercase().as_str() {
        "action" => "Action",
        "action & adventure" => "Action og eventyr",
        "adventure" => "Eventyr",
        "animation" => "Animation",
        "biography" => "Biografi",
        "comedy" => "Komedie",
        "crime" | "kriminalitet" => "Krimi",
        "documentary" => "Dokumentar",
        "drama" => "Drama",
        "family" => "Familie",
        "fantasy" => "Fantasy",
        "film-noir" => "Film noir",
        "game-show" => "Quizshow",
        "history" => "Historie",
        "horror" => "Gyser",
        "kids" => "Børn",
        "music" => "Musik",
        "musical" => "Musical",
        "mystery" => "Mysterium",
        "news" => "Nyheder",
        "reality" | "reality-tv" => "Reality",
        "romance" => "Romantik",
        "sci-fi" | "science fiction" => "Science Fiction",
        "sci-fi & fantasy" => "Sci-Fi og fantasy",
        "short" => "Kortfilm",
        "soap" => "Sæbeopera",
        "sport" => "Sport",
        "talk" | "talk-show" => "Talkshow",
        "thriller" => "Thriller",
        "tv movie" | "tv film" => "TV-Film",
        "war" => "Krig",
        "war & politics" => "Krig og politik",
        "western" => "Western",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(text: &str) -> Vec<String> {
        text.split(',').filter(|g| !g.is_empty()).map(str::to_string).collect()
    }

    #[test]
    fn picked_genre() {
        for (genres, picked, want) in [
            ("Komedie", "Komedie", true),
            ("Komedie", "Comedy", true),
            ("Comedy", "komedie", true),
            ("Sci-Fi & Fantasy", "Science fiction", true),
            ("Action & Adventure", "Eventyr", true),
            ("Drama", "Gyser", false),
            ("Musical", "musical", true),
            ("", "Drama", false),
        ] {
            assert_eq!(has(&list(genres), picked), want, "{genres} / {picked}");
        }
        assert_eq!(labels(&list("TV-Film,TV Movie,Sci-Fi, ")), ["TV-film", "Science fiction"]);
    }

    #[test]
    fn picker_choices() {
        let row = |titles: &[&str], filler: usize| {
            let mut all: Vec<Vec<String>> = titles.iter().map(|t| list(t)).collect();
            all.extend((0..filler).map(|_| Vec::new()));
            options(all.iter().map(Vec::as_slice))
        };
        assert_eq!(row(&["Drama,Sci-Fi & Fantasy", "Drama,Science Fiction"], 13), ["Drama", "Science fiction"]);
        assert!(row(&["Drama,Sci-Fi & Fantasy", "Drama,Science Fiction"], 12).is_empty(), "short row");
        assert!(row(&["Drama", "Drama,Western"], 20).is_empty(), "one choice is no choice");
        let mut words = ["Ørn", "Ål", "Zoo", "Æble", "Bz", "Børn"];
        words.sort_by_key(|w| danish_order(w));
        assert_eq!(words, ["Bz", "Børn", "Zoo", "Æble", "Ørn", "Ål"]);
    }

    #[test]
    fn card_names() {
        assert_eq!(danish(&list("Crime,Drama,Sci-Fi & Fantasy, ,Wrestling")), ["Krimi", "Drama", "Sci-Fi og fantasy", "Wrestling"]);
    }
}
