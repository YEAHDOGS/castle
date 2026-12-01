//! Theater's list a page at a time: the box picks what a kind of library shows, matches the
//! search, makes the cards (shows from episodes, albums from songs), sorts and groups them,
//! and sends one page. The app used to fetch every item and do this itself, which meant
//! thousands of items on every visit to Photos.
//!
//! The same rules as app/src/lib/theater.js (`canSeeItem`, `matches`, `cardsFor`,
//! `sortCards`), so a page from the box and the app's own list agree. `role` is the app's
//! person (Admin, Member, Child, Guest): Theater's calls are an admin's today, so this is
//! the app's profile filter done on the box, not a lock.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

use chrono::{Datelike, TimeZone};
use serde::{Deserialize, Serialize};

use super::{Item, Library};

/// The most cards one page holds.
pub const MAX_LIMIT: usize = 500;
const DEFAULT_LIMIT: usize = 60;

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct CardsQuery {
    /// movies, shows, music, photos, videos
    pub kind: String,
    pub q: String,
    /// title, added, year
    pub sort: String,
    /// One of `groupings(kind)`; empty for none.
    pub group: String,
    pub role: String,
    pub offset: usize,
    pub limit: usize,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub key: String,
    pub title: String,
    pub subtitle: String,
    pub items: Vec<Item>,
    pub lead: Item,
    pub year: u32,
    pub added: u64,
    /// The heading it sits under; empty when not grouped.
    pub group: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct GroupCount {
    pub name: String,
    pub count: usize,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    /// Cards in all, across every page.
    pub total: usize,
    pub offset: usize,
    pub cards: Vec<Card>,
    /// Every heading in order, with how many cards it has (not only this page's).
    pub groups: Vec<GroupCount>,
    pub sort: String,
    pub group: String,
    /// The groupings this kind offers.
    pub groupings: Vec<&'static str>,
}

fn sees(role: &str) -> &'static [&'static str] {
    match role {
        "Admin" | "" => &["everyone", "family", "adults", "admins"],
        "Member" => &["everyone", "family", "adults"],
        "Child" => &["everyone", "family"],
        _ => &["everyone"],
    }
}

pub fn can_see_library(role: &str, library: &Library) -> bool {
    sees(role).contains(&library.audience.as_str())
}

/// Adults-only items are hidden from children and guests.
pub fn can_see_item(role: &str, item: &Item, libraries: &HashMap<&str, &Library>) -> bool {
    let Some(library) = libraries.get(item.library.as_str()) else { return false };
    can_see_library(role, library) && !(item.adults_only && (role == "Child" || role == "Guest"))
}

/// Every word of the search is in the title, show, artist, album, folder, genre, year or tags.
pub fn matches(item: &Item, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    let year = if item.year > 0 { item.year.to_string() } else { String::new() };
    let hay = [item.title.as_str(), &item.show, &item.artist, &item.album, &item.folder, &item.genre, &year].into_iter().chain(item.tags.iter().map(String::as_str)).collect::<Vec<_>>().join(" ").to_lowercase();
    q.split_whitespace().all(|w| hay.contains(w))
}

/// The groupings each kind offers; the first ("") is none.
pub fn groupings(kind: &str) -> Vec<&'static str> {
    match kind {
        "movies" => vec!["", "year", "genre", "letter"],
        "shows" => vec!["", "genre", "letter"],
        "music" => vec!["", "artist", "genre", "letter"],
        "photos" | "videos" => vec!["", "folder", "year"],
        _ => vec![""],
    }
}

/// Films, photos and videos are a card each; episodes make shows and songs make albums.
pub fn cards_for(kind: &str, items: Vec<Item>) -> Vec<Card> {
    if kind != "shows" && kind != "music" {
        return items
            .into_iter()
            .map(|item| Card {
                key: item.id.clone(),
                title: item.title.clone(),
                subtitle: if kind == "photos" || kind == "videos" { item.folder.clone() } else if item.year > 0 { item.year.to_string() } else { String::new() },
                year: item.year,
                added: item.added,
                lead: item.clone(),
                items: vec![item],
                group: String::new(),
            })
            .collect();
    }
    let mut groups: BTreeMap<String, Vec<Item>> = BTreeMap::new();
    for item in items {
        let key = if kind == "shows" { format!("show:{}", item.show.to_lowercase()) } else { format!("album:{}|{}", item.artist.to_lowercase(), item.album.to_lowercase()) };
        groups.entry(key).or_default().push(item);
    }
    groups
        .into_iter()
        .map(|(key, mut group)| {
            if kind == "shows" {
                group.sort_by(|a, b| a.season.cmp(&b.season).then(a.episode.cmp(&b.episode)));
            } else {
                group.sort_by(|a, b| a.track.cmp(&b.track).then_with(|| a.title.cmp(&b.title)));
            }
            let lead = group[0].clone();
            let mut seasons: Vec<u32> = group.iter().map(|i| i.season).collect();
            seasons.sort_unstable();
            seasons.dedup();
            let n = group.len();
            let (title, subtitle) = if kind == "shows" {
                let s = if seasons.len() > 1 { format!("{} seasons · ", seasons.len()) } else { String::new() };
                (if lead.show.is_empty() { "Unknown show".into() } else { lead.show.clone() }, format!("{s}{n} episode{}", if n == 1 { "" } else { "s" }))
            } else {
                (if lead.album.is_empty() { "Unknown album".into() } else { lead.album.clone() }, if lead.artist.is_empty() { format!("{n} songs") } else { lead.artist.clone() })
            };
            Card {
                key,
                title,
                subtitle,
                year: group.iter().map(|i| i.year).filter(|y| *y > 0).min().unwrap_or(0),
                added: group.iter().map(|i| i.added).max().unwrap_or(0),
                lead,
                items: group,
                group: String::new(),
            }
        })
        .collect()
}

/// Titles in the order a person reads them: case left aside, and numbers by their value
/// ("Part 2" before "Part 10").
pub fn natural(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let mut m = String::new();
                while let Some(c) = x.peek().copied().filter(char::is_ascii_digit) {
                    m.push(c);
                    x.next();
                }
                let mut n = String::new();
                while let Some(d) = y.peek().copied().filter(char::is_ascii_digit) {
                    n.push(d);
                    y.next();
                }
                let (m, n) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let order = m.len().cmp(&n.len()).then_with(|| m.cmp(n));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(c), Some(d)) => {
                if c != d {
                    return c.cmp(&d);
                }
                x.next();
                y.next();
            }
        }
    }
}

fn sort_cards(cards: &mut [Card], by: &str) {
    match by {
        "added" => cards.sort_by(|a, b| b.added.cmp(&a.added).then_with(|| natural(&a.title, &b.title))),
        "year" => cards.sort_by(|a, b| b.year.cmp(&a.year).then_with(|| natural(&a.title, &b.title))),
        _ => cards.sort_by(|a, b| natural(&a.title, &b.title)),
    }
}

/// The year a photo or video was last changed, from its file, when it has no year of its own.
fn year_of(card: &Card) -> u32 {
    if card.year > 0 {
        return card.year;
    }
    if card.lead.modified == 0 || !matches!(card.lead.kind.as_str(), "photo" | "video") {
        return 0;
    }
    chrono::Local.timestamp_millis_opt(card.lead.modified as i64).single().map_or(0, |d| d.year().max(0) as u32)
}

const NONE_YET: &str = "~";

/// The heading a card goes under. Headings for "nothing known" start with NONE_YET so they
/// sort last; the name sent drops it.
fn heading(card: &Card, by: &str) -> String {
    let or = |value: &str, none: &str| if value.trim().is_empty() { format!("{NONE_YET}{none}") } else { value.trim().to_string() };
    match by {
        "year" => match year_of(card) {
            0 => format!("{NONE_YET}No year"),
            y => y.to_string(),
        },
        "genre" => or(card.items.iter().map(|i| i.genre.as_str()).find(|g| !g.trim().is_empty()).unwrap_or(""), "No genre"),
        "artist" => or(&card.lead.artist, "Unknown artist"),
        "folder" => or(&card.lead.folder, "No folder"),
        "letter" => match card.title.chars().find(|c| c.is_alphanumeric()) {
            Some(c) if c.is_ascii_digit() => "#".into(),
            Some(c) => c.to_uppercase().collect(),
            None => "#".into(),
        },
        _ => String::new(),
    }
}

/// One page of a kind's cards for a person, sorted and grouped.
pub fn page(items: Vec<Item>, libraries: &[Library], q: &CardsQuery) -> Page {
    let by_id: HashMap<&str, &Library> = libraries.iter().map(|l| (l.id.as_str(), l)).collect();
    let mine: Vec<Item> = items.into_iter().filter(|i| by_id.get(i.library.as_str()).is_some_and(|l| l.kind == q.kind) && can_see_item(&q.role, i, &by_id) && matches(i, &q.q)).collect();
    let mut cards = cards_for(&q.kind, mine);
    let sort = if ["title", "added", "year"].contains(&q.sort.as_str()) { q.sort.clone() } else { "title".into() };
    sort_cards(&mut cards, &sort);
    let offered = groupings(&q.kind);
    let group = if offered.contains(&q.group.as_str()) { q.group.clone() } else { String::new() };
    let mut groups = Vec::new();
    if !group.is_empty() {
        for c in &mut cards {
            c.group = heading(c, &group);
        }
        // Years newest first; every other heading A to Z; the "nothing known" ones last.
        let order = |a: &str, b: &str| {
            let (na, nb) = (a.starts_with(NONE_YET), b.starts_with(NONE_YET));
            na.cmp(&nb).then_with(|| if group == "year" && !na && !nb { b.cmp(a) } else { natural(a, b) })
        };
        // A stable sort keeps the chosen order inside each heading.
        cards.sort_by(|a, b| order(&a.group, &b.group));
        for c in &mut cards {
            if let Some(name) = c.group.strip_prefix(NONE_YET) {
                c.group = name.to_string();
            }
            match groups.last_mut() {
                Some(GroupCount { name, count }) if *name == c.group => *count += 1,
                _ => groups.push(GroupCount { name: c.group.clone(), count: 1 }),
            }
        }
    }
    let total = cards.len();
    let limit = if q.limit == 0 { DEFAULT_LIMIT } else { q.limit.min(MAX_LIMIT) };
    let offset = q.offset.min(total);
    let cards = cards.into_iter().skip(offset).take(limit).collect();
    Page { total, offset, cards, groups, sort, group, groupings: offered }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lib(id: &str, kind: &str, audience: &str) -> Library {
        Library { id: id.into(), name: id.into(), kind: kind.into(), path: String::new(), audience: audience.into(), added: 0, scanned: 0, count: 0 }
    }

    fn film(id: &str, title: &str, year: u32, added: u64) -> Item {
        Item { id: id.into(), library: "films".into(), kind: "movie".into(), title: title.into(), year, added, ..Item::default() }
    }

    fn q(kind: &str) -> CardsQuery {
        CardsQuery { kind: kind.into(), ..CardsQuery::default() }
    }

    #[test]
    fn titles_sort_as_people_read_them() {
        let mut list = vec!["part 10", "Part 2", "alpha", "Part 1"];
        list.sort_by(|a, b| natural(a, b));
        assert_eq!(list, vec!["alpha", "Part 1", "Part 2", "part 10"]);
    }

    #[test]
    fn a_page_is_one_kind_sorted_and_cut_where_asked() {
        let libraries = vec![lib("films", "movies", "everyone"), lib("pics", "photos", "everyone")];
        let mut items: Vec<Item> = (1..=130).map(|n| film(&format!("f{n}"), &format!("Film {n}"), 0, n as u64)).collect();
        items.push(Item { id: "p1".into(), library: "pics".into(), kind: "photo".into(), title: "Beach".into(), ..Item::default() });
        let first = page(items.clone(), &libraries, &q("movies"));
        assert_eq!((first.total, first.offset, first.cards.len()), (130, 0, 60));
        assert_eq!((first.cards[0].title.as_str(), first.cards[1].title.as_str()), ("Film 1", "Film 2"));
        let last = page(items.clone(), &libraries, &CardsQuery { offset: 120, limit: 60, ..q("movies") });
        assert_eq!((last.cards.len(), last.cards[9].title.as_str()), (10, "Film 130"));
        // Past the end is an empty page, and a huge limit is held to the most a page holds.
        assert!(page(items.clone(), &libraries, &CardsQuery { offset: 999, ..q("movies") }).cards.is_empty());
        assert_eq!(page(items.clone(), &libraries, &CardsQuery { limit: 10_000, ..q("movies") }).cards.len(), 130);
        let newest = page(items.clone(), &libraries, &CardsQuery { sort: "added".into(), ..q("movies") });
        assert_eq!(newest.cards[0].title, "Film 130");
        // A search narrows before the page is cut.
        let found = page(items, &libraries, &CardsQuery { q: "film 12".into(), ..q("movies") });
        assert_eq!(found.cards.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), vec!["Film 12", "Film 112", "Film 120", "Film 121", "Film 122", "Film 123", "Film 124", "Film 125", "Film 126", "Film 127", "Film 128", "Film 129"]);
    }

    #[test]
    fn people_see_only_their_libraries_and_children_no_adults_only_items() {
        let libraries = vec![lib("films", "movies", "everyone"), lib("late", "movies", "adults")];
        let mut grown = film("a", "Grown up film", 2000, 1);
        grown.adults_only = true;
        let items = vec![grown, film("b", "Cartoon", 2001, 2), Item { library: "late".into(), ..film("c", "Late film", 2002, 3) }];
        let titles = |role: &str| page(items.clone(), &libraries, &CardsQuery { role: role.into(), ..q("movies") }).cards.into_iter().map(|c| c.title).collect::<Vec<_>>();
        assert_eq!(titles("Admin"), vec!["Cartoon", "Grown up film", "Late film"]);
        assert_eq!(titles("Member"), vec!["Cartoon", "Grown up film", "Late film"]);
        assert_eq!(titles("Child"), vec!["Cartoon"]);
        assert_eq!(titles("Guest"), vec!["Cartoon"]);
    }

    #[test]
    fn episodes_make_shows_and_groups_count_every_page() {
        let libraries = vec![lib("tv", "shows", "everyone")];
        let ep = |id: &str, show: &str, season: u32, episode: u32, genre: &str| Item { id: id.into(), library: "tv".into(), kind: "episode".into(), title: id.into(), show: show.into(), season, episode, genre: genre.into(), ..Item::default() };
        let items = vec![ep("e3", "Zoo Life", 2, 1, "Nature"), ep("e1", "Zoo Life", 1, 1, "Nature"), ep("e2", "Zoo Life", 1, 2, ""), ep("x1", "Ants", 1, 1, "Nature"), ep("y1", "Baking", 1, 1, "")];
        let p = page(items.clone(), &libraries, &CardsQuery { group: "genre".into(), limit: 1, ..q("shows") });
        assert_eq!(p.total, 3);
        assert_eq!(p.groups, vec![GroupCount { name: "Nature".into(), count: 2 }, GroupCount { name: "No genre".into(), count: 1 }]);
        assert_eq!((p.cards[0].title.as_str(), p.cards[0].group.as_str()), ("Ants", "Nature"));
        let zoo = page(items.clone(), &libraries, &CardsQuery { offset: 1, limit: 1, group: "genre".into(), ..q("shows") }).cards.remove(0);
        assert_eq!((zoo.title.as_str(), zoo.subtitle.as_str()), ("Zoo Life", "2 seasons · 3 episodes"));
        assert_eq!(zoo.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["e1", "e2", "e3"]);
        // A grouping the kind does not offer is no grouping.
        let plain = page(items, &libraries, &CardsQuery { group: "folder".into(), ..q("shows") });
        assert!(plain.group.is_empty() && plain.groups.is_empty());
        assert_eq!(plain.groupings, vec!["", "genre", "letter"]);
    }

    #[test]
    fn years_group_newest_first_with_no_year_last() {
        let libraries = vec![lib("films", "movies", "everyone")];
        let items = vec![film("a", "Old", 1980, 1), film("b", "New", 2020, 2), film("c", "Undated", 0, 3), film("d", "Also new", 2020, 4)];
        let p = page(items, &libraries, &CardsQuery { group: "year".into(), ..q("movies") });
        let names: Vec<&str> = p.groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, vec!["2020", "1980", "No year"]);
        assert_eq!(p.cards.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), vec!["Also new", "New", "Old", "Undated"]);
    }
}
