//! The tokens of whole days, as Claude Code and OpenAI count them: what a machine sends to the hub, and what
//! the hub answers.

use super::{
    MAX_WHOLE, ReadError, read_items, read_number, read_object, read_short, read_short_object,
};
use crate::date::Date;
use serde::de::Error;
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

/// One source on one machine. Read it only with [`UsageReport::read`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageReport {
    #[serde(deserialize_with = "read_number")]
    pub version: u32,
    #[serde(deserialize_with = "read_word")]
    pub source: UsageSource,
    /// False after somebody has switched this source off.
    #[serde(deserialize_with = "read_word")]
    pub is_on: bool,
    /// Why the last reading does not count. Then nobody looks at its days.
    #[serde(default, deserialize_with = "read_word")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<UsageProblem>,
    /// What Codex gives as the sum of all its days.
    #[serde(default, deserialize_with = "read_number")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// The first day with tokens in this reading, also if it is too old to count. Before it a day without tokens
    /// says nothing. Only for Claude Code.
    #[serde(default, deserialize_with = "read_word")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first: Option<Date>,
    #[serde(deserialize_with = "read_days")]
    pub days: Vec<UsageDay>,
}

/// The tokens of one model on one day.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageDay {
    /// By the calendar of the source.
    pub day: Date,
    /// Empty if the source does not say it, and for a day with 0.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// All of them. The next four are its parts, if the source says them.
    pub tokens: u64,
    /// New input, without the next two.
    #[serde(rename = "in", skip_serializing_if = "Option::is_none")]
    pub tokens_in: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_new: Option<u64>,
    #[serde(rename = "out", skip_serializing_if = "Option::is_none")]
    pub tokens_out: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageSource {
    /// Each machine counts its own sessions.
    ClaudeCode,
    /// OpenAI counts the whole account.
    Codex,
}

/// The same text as in JSON.
impl fmt::Display for UsageSource {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.serialize(f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageProblem {
    FilesUnreadable,
    /// Nobody knows after how many days Claude Code deletes its sessions.
    KeepDaysUnknown,
}

/// The same text as in JSON.
impl fmt::Display for UsageProblem {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.serialize(f)
    }
}

/// The answer to a [`UsageReport`]. Each number counts days. A day of Codex that is not over, by the calendar of
/// the hub or in UTC, is in none of them, because the next answers have it again.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageStored {
    /// New ones, and for Codex also those that it gave again.
    pub stored: u64,
    /// Days of Claude Code that were there already. They never change.
    pub known: u64,
    /// Days with 0 before the first one with tokens.
    pub before_first: u64,
    /// Days that broke a rule. Sending them again does not help.
    pub rejected: u64,
}

impl UsageReport {
    pub const VERSION: u32 = 1;

    pub fn read(json: &[u8]) -> Result<Self, ReadError> {
        #[derive(Deserialize)]
        struct Header {
            #[serde(deserialize_with = "read_number")]
            version: u32,
        }
        match read_object::<Header>(json)?.version {
            Self::VERSION => {
                let report: Self = read_object(json)?;
                // The numbers of a day are checked in the hub, because a bad one costs only its day.
                match report.total {
                    Some(total) if total > MAX_WHOLE => Err(ReadError::Invalid),
                    _ => Ok(report),
                }
            }
            version => Err(ReadError::UnsupportedVersion(version)),
        }
    }
}

fn read_word<'de, D: Deserializer<'de>, T: Deserialize<'de>>(json: D) -> Result<T, D::Error> {
    read_short(json, 32)
}

/// One row that nobody can read stops all of them: it could belong to any day, and that day would look whole
/// without it.
fn read_days<'de, D: Deserializer<'de>>(json: D) -> Result<Vec<UsageDay>, D::Error> {
    let (mut days, mut is_good) = (Vec::new(), true);
    read_items(json, |item| match read_short_object(item) {
        Ok(day) => days.push(day),
        Err(_) => is_good = false,
    })?;
    if !is_good {
        return Err(D::Error::custom("a day that nobody can read"));
    }
    Ok(days)
}
