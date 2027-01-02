//! A day of a calendar.

use serde::de::Error;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;

/// The number of days since 1970-01-01, as text `2026-12-31`. Count with days and never with 24 hours, because
/// twice a year a day is longer or shorter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date(pub i64);

#[derive(Debug, PartialEq)]
pub struct NoDate;

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        // The year begins in March here, so that the day of a leap year is its last one. Every 400 years have the
        // same number of days.
        let days = self.0 + MARCH_OF_YEAR_0;
        let (ages, day) = (days.div_euclid(AGE), days.rem_euclid(AGE));
        let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
        let day = day - first_day(year);
        let month = (5 * day + 2) / 153;
        let day = day - days_before(month) + 1;
        let (month, next) = if month < 10 {
            (month + 3, 0)
        } else {
            (month - 9, 1)
        };
        write!(f, "{:04}-{month:02}-{day:02}", ages * 400 + year + next)
    }
}

impl FromStr for Date {
    type Err = NoDate;

    fn from_str(text: &str) -> Result<Self, NoDate> {
        let mut numbers = text
            .splitn(3, '-')
            .flat_map(str::parse::<u16>)
            .map(i64::from);
        let (Some(year), Some(month), Some(day)) = (numbers.next(), numbers.next(), numbers.next())
        else {
            return Err(NoDate);
        };
        let (year, month) = if month > 2 {
            (year, month - 3)
        } else {
            (year - 1, month + 9)
        };
        let date = Self(first_day(year) + days_before(month) + day - 1 - MARCH_OF_YEAR_0);
        // Only a real day comes back as the same text. A longer year would not be in order as a text.
        if text.len() == 10 && date.to_string() == text {
            Ok(date)
        } else {
            Err(NoDate)
        }
    }
}

/// The number of days from 1 March of the year 0 to 1970-01-01.
const MARCH_OF_YEAR_0: i64 = 719_468;
/// The days of 400 years.
const AGE: i64 = 146_097;

/// The days before a year that begins in March.
fn first_day(year: i64) -> i64 {
    365 * year + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400)
}

/// The days of such a year before this month. March is 0.
fn days_before(month: i64) -> i64 {
    (153 * month + 2) / 5
}

impl Serialize for Date {
    fn serialize<S: Serializer>(&self, json: S) -> Result<S::Ok, S::Error> {
        json.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Date {
    fn deserialize<D: Deserializer<'de>>(json: D) -> Result<Self, D::Error> {
        let text = <&str>::deserialize(json)?;
        text.parse().map_err(|NoDate| D::Error::custom("no date"))
    }
}
