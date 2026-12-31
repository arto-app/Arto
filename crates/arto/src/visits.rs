//! What has been read, and when.
//!
//! A reader loses nothing by closing a document, so "open" was never a state
//! worth keeping — the only thing that turns out to matter is what was read
//! and how recently. That is this list, and it is the one behind every way
//! the interface offers to go back: the palette's resting state, the list
//! dropped from the breadcrumb, the panel's history face, and the welcome page.
//!
//! Grouping coarsens with age. The last few days are worth separating by day;
//! a year ago, the month is as fine as anyone needs, and a year before that,
//! the year. [`group`] is where that happens, and it is pure so the
//! boundaries can be tested against a fixed clock.

use crate::scroll_anchor::ScrollAnchor;
use crate::sources::true_location;
use crate::utils::data_store::{app_data_file, JsonFile, Shared};
use arto_types::Location;
use chrono::{DateTime, Datelike, Days, Local, NaiveDate, Weekday};
use rust_i18n::t;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

/// How many visits are kept.
///
/// There is no expiry: reading something a year ago is still a fact about
/// where to find it again. Only the count is bounded, and generously — but a
/// visit is one document on one day, so a document read every day costs a row
/// a day, and the ceiling is reached in months of heavy reading rather than
/// years. What falls off is the oldest rows, which are also the ones nothing
/// but the history itself still names.
///
/// It is a count rather than a size because the file is written whole every
/// time a document is opened: at this ceiling it is about a megabyte, which
/// is a write worth not thinking about, and ten times that would not be.
pub const MAX_VISITS: usize = 5_000;

/// One document, when it was last read, and how far into it the reader had
/// got.
///
/// The position is part of what "I have read this" means: a document opened
/// again from the history opens where it was left, rather than at a top the
/// reader has already been past. A history written before positions were kept
/// has none, which reads as the top.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Visit {
    #[serde(rename = "path")]
    pub location: Location,
    pub at: DateTime<Local>,
    #[serde(default)]
    pub anchor: ScrollAnchor,
}

impl Visit {
    pub fn new(location: impl Into<Location>, at: DateTime<Local>) -> Self {
        Self {
            location: location.into(),
            at,
            anchor: ScrollAnchor::TOP,
        }
    }
}

/// A heading in the history list.
///
/// The order of the variants is the order they appear, newest first, and no
/// two of them can hold the same day: [`bucket_for`] tries them in this order
/// and stops at the first that fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Bucket {
    Today,
    Yesterday,
    /// This week, apart from today and yesterday.
    ThisWeek,
    LastWeek,
    /// A month of the current year, older than last week.
    Month(i32, u32),
    /// An earlier year, whole.
    Year(i32),
}

impl Bucket {
    /// The heading this group is drawn under.
    ///
    /// Every window on the history writes the same words for the same group,
    /// so the panel's face, the welcome page and anything else naming a group
    /// share one definition rather than three that can drift.
    pub fn heading(&self) -> String {
        match self {
            Self::Today => t!("app.history.today").into_owned(),
            Self::Yesterday => t!("app.history.yesterday").into_owned(),
            Self::ThisWeek => t!("app.history.this_week").into_owned(),
            Self::LastWeek => t!("app.history.last_week").into_owned(),
            Self::Month(year, month) => format!("{year}-{month:02}"),
            Self::Year(year) => year.to_string(),
        }
    }
}

/// Which heading a day belongs under, relative to `today`.
pub fn bucket_for(day: NaiveDate, today: NaiveDate) -> Bucket {
    // A clock that has gone backwards should not invent a bucket of its own.
    if day >= today {
        return Bucket::Today;
    }
    if today.checked_sub_days(Days::new(1)) == Some(day) {
        return Bucket::Yesterday;
    }

    let this_week = today.week(Weekday::Mon).first_day();
    if day >= this_week {
        return Bucket::ThisWeek;
    }
    if let Some(last_week) = this_week.checked_sub_days(Days::new(7)) {
        if day >= last_week {
            return Bucket::LastWeek;
        }
    }

    if day.year() == today.year() {
        Bucket::Month(day.year(), day.month())
    } else {
        Bucket::Year(day.year())
    }
}

/// Split visits into headed groups, newest first.
///
/// `visits` must already be newest first — [`Visits`] keeps it that way — so
/// the groups come out in order and each is a run of neighbours rather than a
/// separate pass over the list.
pub fn group(visits: &[Visit], now: DateTime<Local>) -> Vec<(Bucket, Vec<&Visit>)> {
    let today = now.date_naive();
    let mut groups: Vec<(Bucket, Vec<&Visit>)> = Vec::new();

    for visit in visits {
        let bucket = bucket_for(visit.at.date_naive(), today);
        match groups.last_mut() {
            Some((last, entries)) if *last == bucket => entries.push(visit),
            _ => groups.push((bucket, vec![visit])),
        }
    }

    groups
}

/// When a document was last read, in the unit a reader places fastest.
///
/// Today the hour is the whole answer. Yesterday is the hour with the day
/// named, since a bare hour reads as today. Up to a week back the distance in
/// days is quicker to place than a date, which first has to be worked out
/// against the calendar; past that the date is what a reader remembers. The
/// same words are used wherever a visit is listed, so a label learnt in one
/// place reads the same in every other.
///
/// Days are calendar days, so a quarter of an hour ago can already be
/// yesterday. A time in the future, left by a clock that went backwards,
/// counts as today, as [`bucket_for`] has it.
pub fn short_when(at: DateTime<Local>, now: DateTime<Local>) -> String {
    short_when_in(at, now, &rust_i18n::locale())
}

fn short_when_in(at: DateTime<Local>, now: DateTime<Local>, locale: &str) -> String {
    let days = (now.date_naive() - at.date_naive()).num_days();
    let time = at.format("%H:%M");
    match days {
        ..=0 => time.to_string(),
        1 => t!("app.history.yesterday_at", locale = locale, time = time).into_owned(),
        2..=6 => t!("app.history.days_ago", locale = locale, count = days).into_owned(),
        _ => at.format("%-m/%-d").to_string(),
    }
}

/// When `location` was last read, if it ever was.
pub fn last_read(location: &Location) -> Option<DateTime<Local>> {
    VISITS
        .read()
        .items
        .iter()
        .find(|visit| visit.location == *location)
        .map(|visit| visit.at)
}

/// When something under `dir` was last read, if anything ever was.
///
/// A folder is not read; the documents in it are. The newest of those is what
/// says when the reader was last there.
pub fn last_read_under(dir: &Location) -> Option<DateTime<Local>> {
    VISITS
        .read()
        .items
        .iter()
        .find(|visit| crate::sources::is_within(&visit.location, dir))
        .map(|visit| visit.at)
}

/// The history read as documents rather than as days: one row each, newest
/// first.
///
/// The list itself keeps a visit per day, because what was read yesterday is
/// a fact about yesterday that reading it again today cannot change. The
/// windows that group by day want exactly that. The ones that are about
/// *documents* — the palette, the trace in the margin — want the other
/// reading: the same document on two days is one answer to "where have I
/// been", not two.
pub fn documents(visits: &[Visit]) -> impl Iterator<Item = &Visit> {
    let mut seen = std::collections::HashSet::new();
    visits
        .iter()
        .filter(move |visit| seen.insert(&visit.location))
}

/// The documents answering a query, best first, and at most `cap` of them.
///
/// The rule is [`crate::fuzzy`]'s, which is every list's: every term has to
/// appear, in any order, and a term's characters need only appear in order —
/// so `gd` finds `guide.md` and `guide arto` finds `~/arto/docs/guide.md`.
/// The whole path is the haystack, not the name alone.
///
/// Ranked rather than merely filtered, because a fuzzy query answers with far
/// more than a literal one did: the answer has to be the first row rather
/// than somewhere among the rows. Documents that score the same keep the
/// order they came in, which is newest first.
///
/// `except` is dropped before the ranking rather than after it, so a caller
/// that leaves out the document it is already showing still gets `cap` rows.
pub fn ranked<'a>(
    visits: &'a [Visit],
    query: &crate::fuzzy::Query,
    cap: usize,
    except: Option<&Location>,
) -> Vec<&'a Visit> {
    let ranked = documents(visits)
        .filter(|visit| Some(&visit.location) != except)
        .filter_map(|visit| Some((query.rank_location(&visit.location)?, visit)));
    crate::fuzzy::best(ranked, cap)
}

/// The visit list, newest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Visits {
    pub items: Vec<Visit>,
}

impl Visits {
    /// Note that `location` was read at `at`.
    ///
    /// One row per document per day. Reading something again today is the
    /// same day's reading still going on, so the row moves to the front and
    /// takes the later time; reading it again tomorrow is a new fact, and the
    /// row it had yesterday stays where it is. The list is grouped by day
    /// wherever it is drawn, and moving yesterday's row into today would say
    /// that yesterday's reading never happened.
    ///
    /// The new row starts where the last one left off: how far into a
    /// document the reader had got is a fact about the document, not about
    /// the day, and opening it tomorrow has to land where opening it an hour
    /// from now would.
    pub fn record(&mut self, location: impl Into<Location>, at: DateTime<Local>) {
        let day = at.date_naive();
        // Two spellings of one document would be two rows in every list that
        // reads this, and the reader would have opened the same file twice.
        let mut visit = Visit::new(true_location(&location.into()), at);
        visit.anchor = self
            .position_of(&visit.location)
            .unwrap_or(ScrollAnchor::TOP);
        self.items
            .retain(|other| other.location != visit.location || other.at.date_naive() != day);
        self.items.insert(0, visit);
        self.items.truncate(MAX_VISITS);
    }

    /// Note how far into a document the reader has got.
    ///
    /// The order is left alone: this is not a visit, it is the same visit
    /// still going on, and moving the row would make scrolling look like
    /// reading something new.
    pub fn keep_position(&mut self, location: &Location, anchor: ScrollAnchor) {
        let location = true_location(location);
        if let Some(visit) = self
            .items
            .iter_mut()
            .find(|visit| visit.location == location)
        {
            visit.anchor = anchor;
        }
    }

    /// Where the reader had got to, if this document has been read before.
    pub fn position(&self, location: &Location) -> Option<ScrollAnchor> {
        self.position_of(&true_location(location))
    }

    fn position_of(&self, location: &Location) -> Option<ScrollAnchor> {
        self.items
            .iter()
            .find(|visit| visit.location == *location)
            .map(|visit| visit.anchor)
    }

    /// Forget one document, for a reader who would rather it were not listed.
    ///
    /// Every day of it, not the row that was pointed at: what is being asked
    /// for is that the document not be in the history, and leaving yesterday's
    /// row behind would answer a question nobody asked.
    pub fn forget(&mut self, location: &Location) {
        let location = true_location(location);
        self.items.retain(|visit| visit.location != location);
    }

    pub fn grouped(&self, now: DateTime<Local>) -> Vec<(Bucket, Vec<&Visit>)> {
        group(&self.items, now)
    }

    /// One row per document per day, however the file spells them.
    ///
    /// A history written before the spellings were folded together holds the
    /// same document twice on the same day — once as it was typed, once as
    /// its own folders name it — and one written before the day was part of
    /// what a row says holds every reading of it. The list is newest first,
    /// so the first of a day's rows is the one worth keeping.
    fn folded(self) -> Self {
        let mut seen = std::collections::HashSet::new();
        Self {
            items: self
                .items
                .into_iter()
                .map(|visit| Visit {
                    location: true_location(&visit.location),
                    ..visit
                })
                .filter(|visit| seen.insert((visit.location.clone(), visit.at.date_naive())))
                .collect(),
        }
    }
}

/// The history, shared by every window and announced whenever it changes,
/// so open windows redraw.
///
/// A file that cannot be read or parsed starts an empty history rather than
/// failing: the history is a convenience, and losing it costs a reader
/// nothing they cannot get back by opening the document again.
pub static VISITS: LazyLock<Shared<Visits>> = LazyLock::new(|| {
    let file = JsonFile::<Visits>::at(app_data_file("visits.json"));
    let visits = file.load_or_default().folded();
    Shared::new(file, visits)
});

/// Note where the reader has got to, in memory alone.
///
/// Called as a document is left rather than as it is scrolled: the window
/// already holds the live position, so the history only needs it at the
/// moment the row stops being the one being read. It goes to disk with the
/// next save — the visit that follows, or the window closing.
pub fn keep_position(location: &Location, anchor: ScrollAnchor) {
    VISITS.update(|visits| (visits.keep_position(location, anchor), false));
}

/// Where the reader had got to in a document they have read before.
pub fn position(location: &Location) -> Option<ScrollAnchor> {
    VISITS.read().position(location)
}

/// Write the history out, positions and all.
pub fn save_visits() {
    VISITS.save();
}

/// Record a visit, persist it, and tell the other windows.
pub fn record_visit(location: impl Into<Location>) {
    VISITS.update(|visits| (visits.record(location, Local::now()), true));
}

/// Drop one document from the history, persist it, and tell the other windows.
pub fn forget_visit(location: &Location) {
    VISITS.update(|visits| (visits.forget(location), true));
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::path::PathBuf;

    fn local(path: &str) -> Location {
        Location::from(PathBuf::from(path))
    }

    fn on(month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(2026, month, day, hour, minute, 0)
            .unwrap()
    }

    #[test]
    fn today_is_the_hour_alone() {
        let now = on(9, 9, 12, 0);
        assert_eq!(short_when_in(on(9, 9, 9, 31), now, "en"), "09:31");
        assert_eq!(short_when_in(on(9, 9, 0, 0), now, "en"), "00:00");
    }

    #[test]
    fn yesterday_is_named_with_its_hour() {
        let now = on(9, 9, 12, 0);
        assert_eq!(
            short_when_in(on(9, 8, 19, 44), now, "en"),
            "Yesterday 19:44"
        );
        // The day turns at midnight, not twenty-four hours back: a quarter of
        // an hour ago can already be yesterday.
        let just_past_midnight = on(9, 9, 0, 10);
        assert_eq!(
            short_when_in(on(9, 8, 23, 55), just_past_midnight, "en"),
            "Yesterday 23:55"
        );
    }

    #[test]
    fn the_rest_of_the_week_is_counted_in_days() {
        let now = on(9, 9, 12, 0);
        assert_eq!(short_when_in(on(9, 7, 19, 44), now, "en"), "2 days ago");
        assert_eq!(short_when_in(on(9, 3, 19, 44), now, "en"), "6 days ago");
        // Calendar days, whatever the hour: late on the day before yesterday is
        // still two days ago at breakfast.
        assert_eq!(
            short_when_in(on(9, 7, 23, 59), on(9, 9, 6, 0), "en"),
            "2 days ago"
        );
    }

    #[test]
    fn a_week_back_and_further_is_the_date() {
        let now = on(9, 9, 12, 0);
        assert_eq!(short_when_in(on(9, 2, 19, 44), now, "en"), "9/2");
        assert_eq!(short_when_in(on(1, 15, 19, 44), now, "en"), "1/15");
    }

    #[test]
    fn a_time_in_the_future_counts_as_today() {
        // A clock that went backwards must not turn the last read into a date.
        let now = on(9, 9, 12, 0);
        assert_eq!(short_when_in(on(9, 9, 15, 0), now, "en"), "15:00");
        assert_eq!(short_when_in(on(9, 10, 9, 0), now, "en"), "09:00");
    }

    #[test]
    fn the_words_follow_the_locale() {
        let now = on(9, 9, 12, 0);
        assert_eq!(short_when_in(on(9, 8, 19, 44), now, "ja"), "昨日 19:44");
        assert_eq!(short_when_in(on(9, 7, 19, 44), now, "ja"), "2日前");
        // The hour and the date carry no words, so they are the same everywhere.
        assert_eq!(short_when_in(on(9, 9, 9, 31), now, "ja"), "09:31");
        assert_eq!(short_when_in(on(9, 2, 19, 44), now, "ja"), "9/2");
    }

    fn at(y: i32, m: u32, d: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, m, d, 12, 0, 0).unwrap()
    }

    /// The same day at a named hour, for what happens inside one day.
    fn at_hour(y: i32, m: u32, d: u32, hour: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, m, d, hour, 0, 0).unwrap()
    }

    #[test]
    fn a_kept_position_comes_back_and_leaves_the_order_alone() {
        let mut visits = Visits::default();
        visits.record(local("/docs/first.md"), at(2026, 9, 8));
        visits.record(local("/docs/second.md"), at(2026, 9, 9));

        let place = ScrollAnchor {
            line: 42,
            fraction: 0.25,
        };
        visits.keep_position(&local("/docs/first.md"), place);

        assert_eq!(visits.position(&local("/docs/first.md")), Some(place));
        // Reading on is not visiting again: the newest is still the newest.
        assert_eq!(visits.items[0].location, local("/docs/second.md"));
    }

    #[test]
    fn a_document_never_read_has_no_position() {
        let mut visits = Visits::default();
        visits.record(local("/docs/first.md"), at(2026, 9, 8));
        assert_eq!(visits.position(&local("/docs/other.md")), None);
        // One that has been read but not scrolled starts at the top.
        assert_eq!(
            visits.position(&local("/docs/first.md")),
            Some(ScrollAnchor::TOP)
        );
    }

    #[test]
    fn a_visit_written_as_a_path_reads_back_as_a_file_and_is_written_the_same_way() {
        let json = r#"{"items":[{"path":"/docs/first.md","at":"2026-09-08T12:00:00+09:00","anchor":{"line":0,"fraction":0.0}}]}"#;
        let visits: Visits = serde_json::from_str(json).expect("loads");

        assert_eq!(visits.items[0].location, local("/docs/first.md"));
        let written = serde_json::to_value(&visits).unwrap();
        assert_eq!(written["items"][0]["path"], "/docs/first.md");
    }

    #[test]
    fn a_history_written_before_positions_existed_reads_as_the_top() {
        let json = r#"{"items":[{"path":"/docs/first.md","at":"2026-09-08T12:00:00+09:00"}]}"#;
        let visits: Visits = serde_json::from_str(json).expect("loads");
        assert_eq!(visits.items[0].anchor, ScrollAnchor::TOP);
    }

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    // 2026-04-16 is a Thursday, so the week runs Monday the 13th to Sunday
    // the 19th, and the week before it starts on Monday the 6th.
    const TODAY: (i32, u32, u32) = (2026, 4, 16);

    fn today() -> NaiveDate {
        day(TODAY.0, TODAY.1, TODAY.2)
    }

    // === bucket_for(): the boundaries, from both sides ===

    #[test]
    fn today_and_yesterday_stand_alone() {
        assert_eq!(bucket_for(day(2026, 4, 16), today()), Bucket::Today);
        assert_eq!(bucket_for(day(2026, 4, 15), today()), Bucket::Yesterday);
    }

    #[test]
    fn this_week_starts_on_monday() {
        assert_eq!(bucket_for(day(2026, 4, 14), today()), Bucket::ThisWeek);
        assert_eq!(bucket_for(day(2026, 4, 13), today()), Bucket::ThisWeek);
        assert_eq!(bucket_for(day(2026, 4, 12), today()), Bucket::LastWeek);
    }

    #[test]
    fn last_week_is_seven_days_and_no_more() {
        assert_eq!(bucket_for(day(2026, 4, 6), today()), Bucket::LastWeek);
        assert_eq!(
            bucket_for(day(2026, 4, 5), today()),
            Bucket::Month(2026, 4),
            "the day before last week falls back to its month"
        );
    }

    #[test]
    fn earlier_in_the_year_groups_by_month() {
        assert_eq!(
            bucket_for(day(2026, 3, 31), today()),
            Bucket::Month(2026, 3)
        );
        assert_eq!(bucket_for(day(2026, 1, 1), today()), Bucket::Month(2026, 1));
    }

    #[test]
    fn earlier_years_group_whole() {
        assert_eq!(bucket_for(day(2025, 12, 31), today()), Bucket::Year(2025));
        assert_eq!(bucket_for(day(2023, 6, 1), today()), Bucket::Year(2023));
    }

    #[test]
    fn a_day_in_the_future_is_treated_as_today() {
        // Clock skew, or a file touched across a timezone change.
        assert_eq!(bucket_for(day(2026, 4, 17), today()), Bucket::Today);
    }

    #[test]
    fn yesterday_wins_over_the_week_it_belongs_to() {
        // On a Monday, yesterday is a Sunday that belongs to last week.
        let monday = day(2026, 4, 13);
        assert_eq!(bucket_for(day(2026, 4, 12), monday), Bucket::Yesterday);
    }

    // === group() ===

    #[test]
    fn group_keeps_the_order_and_runs_neighbours_together() {
        let visits = vec![
            Visit::new(local("/a.md"), at(2026, 4, 16)),
            Visit::new(local("/b.md"), at(2026, 4, 16)),
            Visit::new(local("/c.md"), at(2026, 4, 15)),
            Visit::new(local("/d.md"), at(2026, 3, 2)),
            Visit::new(local("/e.md"), at(2024, 7, 9)),
        ];

        let groups = group(&visits, at(TODAY.0, TODAY.1, TODAY.2));
        let headings: Vec<_> = groups.iter().map(|(bucket, _)| *bucket).collect();

        assert_eq!(
            headings,
            vec![
                Bucket::Today,
                Bucket::Yesterday,
                Bucket::Month(2026, 3),
                Bucket::Year(2024),
            ]
        );
        assert_eq!(groups[0].1.len(), 2);
        assert_eq!(groups[0].1[0].location, local("/a.md"));
    }

    #[test]
    fn group_of_nothing_is_nothing() {
        assert!(group(&[], at(TODAY.0, TODAY.1, TODAY.2)).is_empty());
    }

    // === Visits ===

    #[test]
    fn recording_puts_the_newest_first() {
        let mut visits = Visits::default();
        visits.record(local("/a.md"), at(2026, 4, 14));
        visits.record(local("/b.md"), at(2026, 4, 15));

        assert_eq!(visits.items[0].location, local("/b.md"));
        assert_eq!(visits.items[1].location, local("/a.md"));
    }

    #[test]
    fn reading_something_again_the_same_day_moves_it_rather_than_repeating_it() {
        let mut visits = Visits::default();
        visits.record(local("/a.md"), at_hour(2026, 4, 16, 9));
        visits.record(local("/b.md"), at_hour(2026, 4, 16, 10));
        visits.record(local("/a.md"), at_hour(2026, 4, 16, 11));

        assert_eq!(visits.items.len(), 2);
        assert_eq!(visits.items[0].location, local("/a.md"));
        assert_eq!(visits.items[0].at, at_hour(2026, 4, 16, 11));
    }

    #[test]
    fn reading_something_again_another_day_leaves_the_day_it_was_read() {
        let mut visits = Visits::default();
        visits.record(local("/a.md"), at(2026, 4, 15));
        visits.record(local("/a.md"), at(2026, 4, 16));

        assert_eq!(visits.items.len(), 2);
        assert_eq!(visits.items[0].at, at(2026, 4, 16));
        assert_eq!(visits.items[1].at, at(2026, 4, 15));
    }

    #[test]
    fn a_new_day_carries_the_place_the_reader_had_got_to() {
        let place = ScrollAnchor {
            line: 42,
            fraction: 0.25,
        };
        let mut visits = Visits::default();
        visits.record(local("/a.md"), at(2026, 4, 15));
        visits.keep_position(&local("/a.md"), place);
        visits.record(local("/a.md"), at(2026, 4, 16));

        assert_eq!(visits.position(&local("/a.md")), Some(place));
        // And yesterday still says where the reader was yesterday.
        assert_eq!(visits.items[1].anchor, place);
    }

    #[test]
    fn the_lists_about_documents_see_one_row_each() {
        let mut visits = Visits::default();
        visits.record(local("/a.md"), at(2026, 4, 14));
        visits.record(local("/b.md"), at(2026, 4, 15));
        visits.record(local("/a.md"), at(2026, 4, 16));

        let documents: Vec<&Location> = documents(&visits.items).map(|v| &v.location).collect();
        assert_eq!(documents, vec![&local("/a.md"), &local("/b.md")]);
    }

    #[test]
    fn loading_keeps_one_row_per_document_per_day() {
        // A history written before the day was part of what a row says holds
        // the same document twice in one day.
        let visits = Visits {
            items: vec![
                Visit::new(local("/a.md"), at_hour(2026, 4, 16, 11)),
                Visit::new(local("/a.md"), at_hour(2026, 4, 16, 9)),
                Visit::new(local("/a.md"), at(2026, 4, 15)),
            ],
        }
        .folded();

        assert_eq!(visits.items.len(), 2);
        assert_eq!(visits.items[0].at, at_hour(2026, 4, 16, 11));
        assert_eq!(visits.items[1].at, at(2026, 4, 15));
    }

    #[test]
    fn the_ceiling_drops_the_oldest() {
        let mut visits = Visits::default();
        for i in 0..MAX_VISITS + 10 {
            visits.record(local(&format!("/{i}.md")), at(2026, 4, 16));
        }

        assert_eq!(visits.items.len(), MAX_VISITS);
        assert_eq!(visits.items[0].location, local("/5009.md"));
    }

    #[test]
    fn forgetting_removes_one_entry() {
        let mut visits = Visits::default();
        visits.record(local("/a.md"), at(2026, 4, 14));
        visits.record(local("/b.md"), at(2026, 4, 15));
        visits.forget(&local("/a.md"));

        assert_eq!(visits.items.len(), 1);
        assert_eq!(visits.items[0].location, local("/b.md"));
    }

    // The spelling is repaired against the disk, which only answers on the
    // platforms whose filesystem is case-insensitive.
    #[cfg(target_os = "macos")]
    #[test]
    fn every_question_finds_the_document_however_it_is_spelled() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::create_dir(dir.path().join("Notes")).unwrap();
        std::fs::write(dir.path().join("Notes/a.md"), "").unwrap();
        let typed = Location::from(dir.path().join("notes/a.md"));
        let place = ScrollAnchor {
            line: 42,
            fraction: 0.25,
        };

        let mut visits = Visits::default();
        visits.record(typed.clone(), at(2026, 4, 16));
        assert_eq!(
            visits.items[0].location,
            Location::from(dir.path().join("Notes/a.md"))
        );

        visits.keep_position(&typed, place);
        assert_eq!(visits.position(&typed), Some(place));

        visits.forget(&typed);
        assert!(visits.items.is_empty());
    }

    #[test]
    fn the_list_survives_a_serialisation_roundtrip() {
        let mut visits = Visits::default();
        visits.record(local("/notes/today.md"), at(2026, 4, 16));

        let json = serde_json::to_string_pretty(&visits).unwrap();
        let parsed: Visits = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed, visits);
    }

    #[test]
    fn every_group_names_itself() {
        assert_eq!(Bucket::Today.heading(), "Today");
        assert_eq!(Bucket::Yesterday.heading(), "Yesterday");
        assert_eq!(Bucket::ThisWeek.heading(), "This week");
        assert_eq!(Bucket::LastWeek.heading(), "Last week");
        assert_eq!(Bucket::Month(2026, 3).heading(), "2026-03");
        assert_eq!(Bucket::Year(2024).heading(), "2024");
    }

    // === ranked(): one rule for the palette and every other list ===

    fn found(visits: &[Visit], query: &str) -> Vec<String> {
        ranked(visits, &crate::fuzzy::Query::new(query), usize::MAX, None)
            .iter()
            .map(|visit| crate::utils::paths::short_name(&visit.location))
            .collect()
    }

    #[test]
    fn an_empty_query_keeps_everything() {
        let visits = vec![
            Visit::new(local("/notes/guide.md"), at(2026, 4, 16)),
            Visit::new(local("/notes/spec.md"), at(2026, 4, 15)),
        ];
        assert_eq!(found(&visits, "").len(), 2);
        assert_eq!(found(&visits, "   ").len(), 2);
    }

    #[test]
    fn case_is_smart_and_the_whole_path_is_the_haystack() {
        let visits = vec![Visit::new(
            local("/home/reader/Arto/docs/Guide.md"),
            at(2026, 4, 16),
        )];
        assert_eq!(found(&visits, "guide").len(), 1);
        assert_eq!(found(&visits, "docs/").len(), 1);
        assert_eq!(found(&visits, "ARTO").len(), 0, "a capital means a capital");
        assert_eq!(found(&visits, "arto").len(), 1);
        assert!(found(&visits, "readme").is_empty());
    }

    #[test]
    fn every_term_must_appear_in_any_order() {
        let visits = vec![Visit::new(
            local("/home/reader/arto/docs/guide.md"),
            at(2026, 4, 16),
        )];
        assert_eq!(found(&visits, "guide arto").len(), 1);
        assert_eq!(found(&visits, "arto guide").len(), 1);
        assert_eq!(found(&visits, "gd").len(), 1);
        assert!(found(&visits, "guide missing").is_empty());
    }

    #[test]
    fn an_unnarrowed_list_is_newest_first_whatever_the_paths_are_like() {
        // Nothing was asked, so nothing — length included — may reorder it:
        // the palette opens on this list and the row under the cursor is
        // meant to be the document read before the one on screen.
        let visits = vec![
            Visit::new(local("/notes/a-long-name-indeed.md"), at(2026, 4, 16)),
            Visit::new(local("/n/b.md"), at(2026, 4, 15)),
        ];
        assert_eq!(
            found(&visits, ""),
            vec!["notes/a-long-name-indeed.md", "n/b.md"]
        );
    }

    #[test]
    fn documents_that_score_alike_stay_newest_first() {
        let visits = vec![
            Visit::new(local("/notes/b.md"), at(2026, 4, 16)),
            Visit::new(local("/notes/a.md"), at(2026, 4, 15)),
            Visit::new(local("/other/c.md"), at(2026, 4, 14)),
        ];
        assert_eq!(found(&visits, "notes"), vec!["notes/b.md", "notes/a.md"]);
    }

    #[test]
    fn the_closest_match_comes_first_however_old_it_is() {
        let visits = vec![
            Visit::new(local("/notes/g-u-i-d-e-lines.md"), at(2026, 4, 16)),
            Visit::new(local("/notes/guide.md"), at(2026, 4, 15)),
        ];
        assert_eq!(found(&visits, "guide").first().unwrap(), "notes/guide.md");
    }

    #[test]
    fn a_ranked_list_is_cut_to_what_was_asked_for() {
        let visits = vec![
            Visit::new(local("/notes/a.md"), at(2026, 4, 16)),
            Visit::new(local("/notes/b.md"), at(2026, 4, 15)),
        ];
        assert_eq!(
            ranked(&visits, &crate::fuzzy::Query::new("notes"), 1, None).len(),
            1
        );
    }

    #[test]
    fn what_a_caller_is_already_showing_is_left_out() {
        let visits = vec![
            Visit::new(local("/notes/a.md"), at(2026, 4, 16)),
            Visit::new(local("/notes/b.md"), at(2026, 4, 15)),
        ];
        let found = ranked(
            &visits,
            &crate::fuzzy::Query::new("notes"),
            usize::MAX,
            Some(&local("/notes/a.md")),
        );

        assert_eq!(found, vec![&visits[1]]);
    }
}
