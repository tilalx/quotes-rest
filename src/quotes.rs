//! The embedded quotes: loading, searching and rendering.

use std::collections::BTreeMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::LazyLock;

pub struct Quote {
    /// The quote as a JSON object.
    pub json: String,
    pub author: &'static str,
    pub slug: &'static str,
    pub tags: Vec<&'static str>,
    pub length: usize,
    pub added: &'static str,
    /// Folded content and author, to compare against folded search terms.
    text: String,
    author_key: String,
}

pub static QUOTES: LazyLock<Vec<Quote>> = LazyLock::new(|| {
    include_str!("../data/quotes.tsv")
        .lines()
        .skip(1)
        .map(parse_quote)
        .collect()
});

#[derive(Default)]
pub struct Filter {
    /// Words that must all occur in the content.
    pub words: Vec<String>,
    /// Any of these: part of the author's name, or the exact slug.
    pub authors: Vec<String>,
    /// Every group must match, a group matches with any of its tags.
    pub tags: Vec<Vec<String>>,
    pub min_length: usize,
    pub max_length: Option<usize>,
}

impl Filter {
    fn matches(&self, quote: &Quote) -> bool {
        quote.length >= self.min_length
            && self.max_length.is_none_or(|max| quote.length <= max)
            && self.words.iter().all(|word| quote.text.contains(word))
            && (self.authors.is_empty()
                || self
                    .authors
                    .iter()
                    .any(|a| quote.author_key.contains(a) || quote.slug == *a))
            && self
                .tags
                .iter()
                .all(|group| quote.tags.iter().any(|tag| group.contains(&fold(tag))))
    }

    pub fn apply(&self) -> Vec<&'static Quote> {
        QUOTES.iter().filter(|quote| self.matches(quote)).collect()
    }
}

/// Lowercase without accents, so that `Bronte` finds `Brontë`.
pub fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à'..='å' | 'ấ' | 'ạ' => 'a',
            'ç' => 'c',
            'è'..='ë' => 'e',
            'ì'..='ï' => 'i',
            'ñ' => 'n',
            'ò'..='ö' | 'ø' => 'o',
            'ù'..='ü' => 'u',
            '‘' | '’' => '\'',
            _ => c,
        })
        .collect()
}

/// Parses one line of the TSV file, see its header for the columns.
fn parse_quote(line: &'static str) -> Quote {
    let fields: Vec<&str> = line.split('\t').collect();
    let [id, content, author, slug, tags, added, modified] = fields[..] else {
        panic!("malformed quote: {line}");
    };
    let length = content.chars().count();
    Quote {
        json: format!(
            r#"{{"authorSlug":"{}","datemodified":"{modified}","author":"{}","length":{length},"id":"{}","dateadded":"{added}","content":"\"{}\"","tags":"[{}]"}}"#,
            escape(slug),
            escape(author),
            escape(id),
            escape(content),
            escape(tags),
        ),
        author,
        slug,
        tags: list(tags).collect(),
        length,
        added,
        text: fold(content),
        author_key: fold(author),
    }
}

/// The non-empty items of a comma-separated list.
pub fn list(text: &str) -> impl Iterator<Item = &str> {
    text.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
}

pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\0'..' ' | '\u{80}'..'\u{a0}' | '\u{2000}'..'\u{2100}' => {
                out += &format!("\\u{:04x}", c as u32);
            }
            _ => out.push(c),
        }
    }
    out
}

pub fn json_array(quotes: &[&Quote]) -> String {
    // One allocation: all quotes together are over 2 MB.
    let mut out = String::with_capacity(quotes.iter().map(|q| q.json.len() + 1).sum::<usize>() + 2);
    out.push('[');
    for (i, quote) in quotes.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out += &quote.json;
    }
    out.push(']');
    out
}

/// Picks up to `count` distinct quotes in random order.
pub fn pick(mut from: Vec<&Quote>, count: i32) -> Vec<&Quote> {
    let count = usize::try_from(count).unwrap_or(0).min(from.len());
    let random = RandomState::new();
    for i in 0..count {
        let rest = (from.len() - i) as u64;
        from.swap(i, i + (random.hash_one(i) % rest) as usize);
    }
    from.truncate(count);
    from
}

/// Every author with their number of quotes, as a JSON array ordered by slug.
pub fn authors_json() -> String {
    let mut authors = BTreeMap::new();
    for quote in QUOTES.iter() {
        authors.entry(quote.slug).or_insert((quote.author, 0)).1 += 1;
    }
    let items = authors.iter().map(|(slug, (name, count))| {
        format!(
            r#"{{"slug":"{}","name":"{}","count":{count}}}"#,
            escape(slug),
            escape(name)
        )
    });
    format!("[{}]", items.collect::<Vec<_>>().join(","))
}

/// Every tag with its number of quotes, as a JSON array ordered by name.
pub fn tags_json() -> String {
    let mut tags = BTreeMap::new();
    for tag in QUOTES.iter().flat_map(|quote| &quote.tags) {
        *tags.entry(tag).or_insert(0) += 1;
    }
    let items = tags
        .iter()
        .map(|(name, count)| format!(r#"{{"name":"{}","count":{count}}}"#, escape(name)));
    format!("[{}]", items.collect::<Vec<_>>().join(","))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn data_is_sound() {
        assert_eq!(
            QUOTES[0].json,
            r#"{"authorSlug":"thomas-edison","datemodified":"2023-04-15","author":"Thomas Edison","length":67,"id":"rDZezIKy6KJ7","dateadded":"2021-03-08","content":"\"If we did the things we are capable of, we would astound ourselves.\"","tags":"[Famous Quotes]"}"#
        );
        assert_eq!(QUOTES.len(), 8940);
        let ids: HashSet<&str> = QUOTES
            .iter()
            .map(|quote| {
                quote
                    .json
                    .split_once(r#""id":""#)
                    .unwrap()
                    .1
                    .split('"')
                    .next()
                    .unwrap()
            })
            .collect();
        assert_eq!(ids.len(), QUOTES.len());
        assert_eq!(escape("é \"a\\b\" — \n"), r#"é \"a\\b\" \u2014 \u000a"#);
    }

    #[test]
    fn filters_combine() {
        let words = |text: &str| text.split(' ').map(fold).collect();
        let found = Filter {
            words: words("DON'T"),
            authors: vec!["einstein".into(), "mark-twain".into()],
            max_length: Some(120),
            ..Filter::default()
        }
        .apply();
        assert!(found.len() > 1);
        assert!(found.iter().all(|q| {
            q.text.contains("don't")
                && q.length <= 120
                && ["albert-einstein", "mark-twain"].contains(&q.slug)
        }));

        // Either wisdom or love, and also life.
        let tags = vec![vec!["wisdom".into(), "love".into()], vec!["life".into()]];
        let found = Filter {
            tags,
            ..Filter::default()
        }
        .apply();
        assert!(!found.is_empty());
        let has = |q: &Quote, tag: &str| q.tags.contains(&tag);
        assert!(
            found
                .iter()
                .all(|q| has(q, "Life") && (has(q, "Wisdom") || has(q, "Love")))
        );

        assert_eq!(fold("Brontë’s"), "bronte's");
        assert_eq!(fold("Thích Nhất Hạnh"), "thich nhat hanh");
        assert_eq!(Filter::default().apply().len(), QUOTES.len());
    }

    #[test]
    fn picks_are_distinct() {
        let all = || Filter::default().apply();
        assert!(pick(all(), 0).is_empty() && pick(all(), -1).is_empty());
        let picked = pick(all(), i32::MAX);
        assert_eq!(
            picked.iter().map(|q| &q.json).collect::<HashSet<_>>().len(),
            QUOTES.len()
        );
        assert_ne!(json_array(&pick(all(), 5)), json_array(&pick(all(), 5)));
    }
}
