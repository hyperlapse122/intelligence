#![doc = include_str!("../../../docs/life.md")]
mod ledger;
use crate::{Error, Session, Sources};
use jiff::{Span, Timestamp, tz::TimeZone};
pub(crate) use ledger::Ledger;
pub use ledger::*;

fn instant(seconds: u64) -> Result<Timestamp, Error> {
    Timestamp::from_second(seconds.try_into().map_err(|_| Error::Invalid)?)
        .map_err(|_| Error::Invalid)
}

const MAX_TIME: u64 = 253402300799;
const REPORT_LIMIT: usize = 10_000;

fn occurrence(
    start: u64,
    end: Option<u64>,
    repeat: Repeat,
    zone: &str,
    index: usize,
) -> Option<(u64, Option<u64>)> {
    let (count, step) = repeat.parts();
    if count.is_some_and(|count| index as u64 >= count) {
        return None;
    }
    if index == 0 {
        return Some((start, end));
    }
    let days = i64::try_from(index).ok()?.checked_mul(step)?;
    let tz = TimeZone::get(zone).ok()?;
    let anchor = instant(start).ok()?.to_zoned(tz.clone()).datetime();
    let next = anchor
        .checked_add(Span::new().try_days(days).ok()?)
        .ok()?
        .to_zoned(tz)
        .ok()?
        .timestamp()
        .as_second();
    let next = u64::try_from(next).ok()?;
    if next <= start || next > MAX_TIME {
        return None;
    }
    let finish = match end {
        Some(v) => Some(next.checked_add(v - start).filter(|v| *v <= MAX_TIME)?),
        None => None,
    };
    Some((next, finish))
}

fn validate(start: u64, end: Option<u64>, repeat: Repeat, zone: &str) -> Result<(), Error> {
    if instant(start).is_err()
        || start > MAX_TIME
        || end.is_some_and(|v| v <= start || v > MAX_TIME)
        || repeat.parts().0 == Some(0)
        || TimeZone::get(zone).is_err()
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Origin<'a> {
    Local {
        series: &'a str,
        index: usize,
    },
    Calendar {
        source: &'a str,
        item: &'a str,
    },
    Reminder {
        id: &'a str,
        source: &'a str,
        item: &'a str,
    },
}

#[derive(Debug)]
pub struct AgendaItem<'a> {
    pub origin: Origin<'a>,
    pub title: &'a str,
    pub start: u64,
    pub end: Option<u64>,
}

#[derive(Debug)]
pub struct Report<'a> {
    pub start: u64,
    pub end: u64,
    pub agenda: Vec<AgendaItem<'a>>,
    pub overdue: Vec<AgendaItem<'a>>,
    /// Completion time and task, including tasks due outside this period.
    pub completed: Vec<(u64, AgendaItem<'a>)>,
    pub pending_approvals: usize,
    /// True when the local occurrence limit omitted items.
    pub truncated: bool,
}

impl<'a> Report<'a> {
    fn include(&mut self, item: AgendaItem<'a>, now: u64) {
        if let Some(end) = item.end {
            if item.start < self.end && end > self.start {
                self.agenda.push(item)
            }
        } else if item.start < now {
            self.overdue.push(item)
        } else if item.start < self.end {
            self.agenda.push(item)
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Window {
    Daily,
    Weekly,
    WeeklyAgenda,
}

impl Session<'_> {
    /// Resolve one approved occurrence without materializing its series.
    pub fn life_occurrence<'a>(
        &'a self,
        series: &str,
        index: usize,
    ) -> Result<(AgendaItem<'a>, State), Error> {
        let (id, entry) = self
            .data
            .life
            .entries
            .get_key_value(series)
            .ok_or(Error::Missing)?;
        let (start, end, state) = if let Some(rule) = &entry.rule {
            let (start, end) = occurrence(rule.start, rule.end, rule.repeat, &rule.zone, index)
                .ok_or(Error::Missing)?;
            (
                start,
                end,
                rule.states.get(&index).copied().unwrap_or(State::Open),
            )
        } else {
            let o = entry.occurrences.get(index).ok_or(Error::Missing)?;
            (o.start, o.end, o.state)
        };
        Ok((
            AgendaItem {
                origin: Origin::Local { series: id, index },
                title: &entry.title,
                start,
                end,
            },
            state,
        ))
    }

    pub fn daily_briefing<'a>(
        &'a self,
        sources: &'a Sources,
        now: u64,
        zone: &str,
    ) -> Result<Report<'a>, Error> {
        self.report(sources, now, zone, Window::Daily)
    }
    pub fn weekly_review<'a>(
        &'a self,
        sources: &'a Sources,
        now: u64,
        zone: &str,
    ) -> Result<Report<'a>, Error> {
        self.report(sources, now, zone, Window::Weekly)
    }

    /// Project the native week without the review's historical task backlog.
    /// Include overlapping events and completions recorded during the week.
    pub fn weekly_agenda<'a>(
        &'a self,
        sources: &'a Sources,
        now: u64,
        zone: &str,
    ) -> Result<Report<'a>, Error> {
        self.report(sources, now, zone, Window::WeeklyAgenda)
    }
    fn report<'a>(
        &'a self,
        sources: &'a Sources,
        now: u64,
        zone: &str,
        window: Window,
    ) -> Result<Report<'a>, Error> {
        let tz = TimeZone::get(zone).map_err(|_| Error::Invalid)?;
        let week = window != Window::Daily;
        let agenda_only = window == Window::WeeklyAgenda;
        let mut date = instant(now)?.to_zoned(tz.clone()).date();
        if week {
            date = date
                .checked_sub(Span::new().days(date.weekday().to_monday_zero_offset()))
                .map_err(|_| Error::Invalid)?;
        }
        let until = date.checked_add(Span::new().days(if week { 7 } else { 1 }));
        let midnight = |d: jiff::civil::Date| {
            d.to_zoned(tz.clone())
                .map(|z| z.timestamp().as_second().max(0) as u64)
                .map_err(|_| Error::Invalid)
        };
        let start = midnight(date)?;
        // The final supported day or week can end beyond Timestamp::MAX.
        let end = match until.map_err(|_| Error::Invalid).and_then(midnight) {
            Ok(end) => end,
            Err(_) if date.year() == 9999 => Timestamp::MAX.as_second() as u64 + 1,
            Err(error) => return Err(error),
        };
        let mut report = Report {
            start,
            end,
            agenda: vec![],
            overdue: vec![],
            completed: vec![],
            pending_approvals: self.pending_life().count(),
            truncated: false,
        };
        for (series, entry) in &self.data.life.entries {
            // Legacy snapshots contain materialized occurrences. New series store only
            // their rule and sparse state changes.
            if let Some(rule) = &entry.rule {
                for (&index, &state) in &rule.states {
                    if let State::Completed(at) = state
                        && (start..end).contains(&at)
                        && at <= now
                        && let Some((item_start, item_end)) =
                            occurrence(rule.start, rule.end, rule.repeat, &rule.zone, index)
                    {
                        report.completed.push((
                            at,
                            AgendaItem {
                                origin: Origin::Local { series, index },
                                title: &entry.title,
                                start: item_start,
                                end: item_end,
                            },
                        ));
                    }
                }
                // Reviews include the task backlog. A weekly replica starts
                // at the first due time on or after the local Monday.
                let bound = usize::try_from(rule.repeat.parts().0.unwrap_or(u64::MAX))
                    .unwrap_or(usize::MAX);
                let search = |threshold: u64, use_end: bool| {
                    let (mut lo, mut hi) = (0usize, bound);
                    while lo < hi {
                        let mid = lo + (hi - lo) / 2;
                        match occurrence(rule.start, rule.end, rule.repeat, &rule.zone, mid) {
                            Some((item_start, item_end))
                                if (if use_end {
                                    item_end.unwrap_or(item_start) <= threshold
                                } else {
                                    item_start < threshold
                                }) =>
                            {
                                lo = mid + 1
                            }
                            _ => hi = mid,
                        }
                    }
                    lo
                };
                let upper = search(end, false);
                let lower = if rule.end.is_some() {
                    search(start, true)
                } else if agenda_only {
                    search(start, false)
                } else {
                    0
                };
                let mut index = lower;
                if upper.saturating_sub(lower) > REPORT_LIMIT {
                    report.truncated = true;
                    index = upper - REPORT_LIMIT;
                }
                let mut visited = 0;
                while let Some((item_start, item_end)) =
                    occurrence(rule.start, rule.end, rule.repeat, &rule.zone, index)
                {
                    if item_start >= end {
                        break;
                    }
                    if visited == REPORT_LIMIT {
                        report.truncated = true;
                        break;
                    }
                    visited += 1;
                    if !rule.states.contains_key(&index) {
                        report.include(
                            AgendaItem {
                                origin: Origin::Local { series, index },
                                title: &entry.title,
                                start: item_start,
                                end: item_end,
                            },
                            now,
                        );
                    }
                    match index.checked_add(1) {
                        Some(next) => index = next,
                        None => break,
                    }
                }
            } else {
                for (index, o) in entry.occurrences.iter().enumerate() {
                    let item = AgendaItem {
                        origin: Origin::Local { series, index },
                        title: &entry.title,
                        start: o.start,
                        end: o.end,
                    };
                    match o.state {
                        State::Open
                            if !agenda_only || item.end.is_some() || item.start >= start =>
                        {
                            report.include(item, now)
                        }
                        State::Completed(at) if (start..end).contains(&at) && at <= now => {
                            report.completed.push((at, item))
                        }
                        _ => {}
                    }
                }
            }
        }
        for (source, item, [start, end]) in sources.calendar(self.person) {
            report.include(
                AgendaItem {
                    origin: Origin::Calendar {
                        source,
                        item: &item.id,
                    },
                    title: &item.title,
                    start,
                    end: Some(end),
                },
                now,
            );
        }
        for r in self.due_reminders(sources, end - 1) {
            if agenda_only && r.due < start {
                continue;
            }
            report.include(
                AgendaItem {
                    origin: Origin::Reminder {
                        id: r.id,
                        source: r.source,
                        item: &r.item.id,
                    },
                    title: &r.item.title,
                    start: r.due,
                    end: None,
                },
                now,
            );
        }
        report.agenda.sort_by_key(|i| i.start);
        report.overdue.sort_by_key(|i| i.start);
        report.completed.sort_by_key(|(at, _)| *at);
        Ok(report)
    }
}
