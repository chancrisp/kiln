//! The spreadsheet model: a workbook of sheets of cells, each with a value and
//! a number format, and the rules that turn a cell into the text it shows.

use std::fmt::Write as _;

/// A workbook.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Workbook {
    /// The sheets, in order. Hidden sheets are kept.
    pub sheets: Vec<Sheet>,
}

impl Workbook {
    /// The number of cells that the rows of all sheets hold.
    pub fn cell_count(&self) -> u64 {
        self.sheets
            .iter()
            .flat_map(|s| s.rows.iter())
            .map(|r| r.len() as u64)
            .sum()
    }
}

/// One sheet.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sheet {
    /// The sheet's name.
    pub name: String,
    /// The rows. A row holds its cells from the first column to the last
    /// that has a value, and trailing empty rows are left out.
    pub rows: Vec<Vec<Cell>>,
    /// Column widths in characters, from the first column to the last that
    /// has one. `None` is the default width.
    pub col_widths: Vec<Option<f32>>,
}

/// A cell: a value and the format that shows it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cell {
    /// What the cell holds.
    pub value: Value,
    /// How a number or a date in it is shown.
    pub format: NumFmt,
}

/// What a cell holds.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Value {
    /// Nothing.
    #[default]
    Empty,
    /// A number.
    Number(f64),
    /// Text.
    Text(String),
    /// TRUE or FALSE.
    Bool(bool),
    /// A date, a time or both, as a serial number of the 1900 date system:
    /// the whole part counts days and the fraction is the time of day.
    DateTime(f64),
    /// An error value such as `#DIV/0!`.
    Error(String),
}

/// How a day is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DatePattern {
    /// 2026-11-14.
    Iso,
    /// 14/11/2026.
    Dmy,
    /// 11/14/2026.
    Mdy,
    /// 14-Nov-26.
    DMonY,
    /// 14 November 2026.
    Long,
    /// Nov-26.
    MonthYear,
}

/// How a time of day is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimePattern {
    /// 18:05.
    Hm,
    /// 18:05:09.
    Hms,
    /// 6:05 PM.
    HmAmPm,
    /// 6:05:09 PM.
    HmsAmPm,
}

/// How a number is shown.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum NumFmt {
    /// As many digits as the number needs, at most 15.
    #[default]
    General,
    /// A fixed count of decimals, with or without thousands separators.
    Fixed {
        /// Digits after the point.
        decimals: u8,
        /// Whether thousands are separated by commas.
        thousands: bool,
    },
    /// A percentage: the value times 100, then `%`.
    Percent {
        /// Digits after the point.
        decimals: u8,
    },
    /// A currency symbol, then the number with thousands separators.
    Currency {
        /// The symbol.
        symbol: String,
        /// Digits after the point.
        decimals: u8,
    },
    /// A date.
    Date(DatePattern),
    /// A time of day.
    Time(TimePattern),
    /// A date and a time.
    DateTime(DatePattern, TimePattern),
    /// Text: a number in the cell is shown as General.
    Text,
}

// ---- dates -----------------------------------------------------------------

/// Days since 1970-01-01 of a civil date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of a day count since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// The civil date of a serial day number of the 1900 date system, which
/// counts the non-existent 1900-02-29 as day 60 as Excel does.
pub(crate) fn serial_to_ymd(day: i64) -> (i64, i64, i64) {
    match day {
        60 => (1900, 2, 29),
        d if d < 60 => civil_from_days(days_from_civil(1899, 12, 31) + d),
        d => civil_from_days(days_from_civil(1899, 12, 30) + d),
    }
}

/// The serial day number of a civil date, or `None` for a day that does not
/// exist.
pub(crate) fn ymd_to_serial(y: i64, m: i64, d: i64) -> Option<f64> {
    if !(1..=12).contains(&m) || d < 1 {
        return None;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let last = match m {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if d > last || !(1900..=9999).contains(&y) {
        return None;
    }
    let diff = days_from_civil(y, m, d) - days_from_civil(1899, 12, 30);
    Some(if diff < 61 { diff - 1 } else { diff } as f64)
}

/// A serial number split into a day number and seconds into that day, rounded
/// to the second.
pub(crate) fn split_serial(serial: f64) -> (i64, i64) {
    let total = (serial * 86_400.0).round() as i64;
    (total.div_euclid(86_400), total.rem_euclid(86_400))
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

// ---- the parts of a date or time format ---------------------------------------

/// One piece of a date or time format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// A year: `true` for four digits.
    Year(bool),
    /// A month: 1 is `1`, 2 is `01`, 3 is `Jan` and 4 is `January`.
    Month(u8),
    /// A day: `true` for two digits.
    Day(bool),
    /// An hour: `true` for two digits.
    Hour(bool),
    /// Minutes, two digits.
    Minute,
    /// Seconds, two digits.
    Second,
    /// AM or PM.
    AmPm,
    /// Text between the other parts.
    Text(&'static str),
}

impl DatePattern {
    pub(crate) fn parts(self) -> &'static [Part] {
        use Part::*;
        match self {
            DatePattern::Iso => &[Year(true), Text("-"), Month(2), Text("-"), Day(true)],
            DatePattern::Dmy => &[Day(true), Text("/"), Month(2), Text("/"), Year(true)],
            DatePattern::Mdy => &[Month(2), Text("/"), Day(true), Text("/"), Year(true)],
            DatePattern::DMonY => &[Day(false), Text("-"), Month(3), Text("-"), Year(false)],
            DatePattern::Long => &[Day(false), Text(" "), Month(4), Text(" "), Year(true)],
            DatePattern::MonthYear => &[Month(3), Text("-"), Year(false)],
        }
    }
}

impl TimePattern {
    pub(crate) fn parts(self) -> &'static [Part] {
        use Part::*;
        match self {
            TimePattern::Hm => &[Hour(true), Text(":"), Minute],
            TimePattern::Hms => &[Hour(true), Text(":"), Minute, Text(":"), Second],
            TimePattern::HmAmPm => &[Hour(false), Text(":"), Minute, Text(" "), AmPm],
            TimePattern::HmsAmPm => &[
                Hour(false),
                Text(":"),
                Minute,
                Text(":"),
                Second,
                Text(" "),
                AmPm,
            ],
        }
    }

    fn twelve_hour(self) -> bool {
        matches!(self, TimePattern::HmAmPm | TimePattern::HmsAmPm)
    }
}

impl NumFmt {
    /// The parts of a date and time format, or `None` for any other format.
    pub(crate) fn date_time_parts(&self) -> Option<Vec<Part>> {
        let space = [Part::Text(" ")];
        Some(match self {
            NumFmt::Date(d) => d.parts().to_vec(),
            NumFmt::Time(t) => t.parts().to_vec(),
            NumFmt::DateTime(d, t) => [d.parts(), &space, t.parts()].concat(),
            _ => return None,
        })
    }

    fn twelve_hour(&self) -> bool {
        matches!(self, NumFmt::Time(t) | NumFmt::DateTime(_, t) if t.twelve_hour())
    }

    /// The format as an Excel number format code.
    pub(crate) fn to_code(&self) -> String {
        fn digits(decimals: u8, thousands: bool) -> String {
            let mut s = String::from(if thousands { "#,##0" } else { "0" });
            if decimals > 0 {
                s.push('.');
                s.extend(std::iter::repeat_n('0', decimals as usize));
            }
            s
        }
        match self {
            NumFmt::General => "General".into(),
            NumFmt::Text => "@".into(),
            NumFmt::Fixed {
                decimals,
                thousands,
            } => digits(*decimals, *thousands),
            NumFmt::Percent { decimals } => format!("{}%", digits(*decimals, false)),
            NumFmt::Currency { symbol, decimals } => {
                let symbol = symbol.replace([']', '-'], "");
                format!("[${symbol}-409]{}", digits(*decimals, true))
            }
            _ => {
                let mut out = String::new();
                for part in self.date_time_parts().unwrap_or_default() {
                    out.push_str(match part {
                        Part::Year(true) => "yyyy",
                        Part::Year(false) => "yy",
                        Part::Month(1) => "m",
                        Part::Month(2) => "mm",
                        Part::Month(3) => "mmm",
                        Part::Month(_) => "mmmm",
                        Part::Day(true) => "dd",
                        Part::Day(false) => "d",
                        Part::Hour(true) => "hh",
                        Part::Hour(false) => "h",
                        Part::Minute => "mm",
                        Part::Second => "ss",
                        Part::AmPm => "AM/PM",
                        Part::Text(t) => t,
                    });
                }
                out
            }
        }
    }
}

// ---- reading a format code -------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Letter {
    Y(u8),
    M(u8),
    D(u8),
    H(u8),
    S(u8),
    AmPm,
}

/// A format code with its quoted text, escapes and brackets taken out, the
/// letters of a date or time kept, and the currency symbol found on the way.
struct Scanned {
    plain: String,
    symbol: Option<String>,
}

fn scan(code: &str) -> Scanned {
    let mut plain = String::new();
    let mut symbol = None;
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                for q in chars.by_ref() {
                    if q == '"' {
                        break;
                    }
                }
                plain.push(' ');
            }
            '\\' | '_' | '*' => {
                chars.next();
                plain.push(' ');
            }
            '[' => {
                let mut inner = String::new();
                for q in chars.by_ref() {
                    if q == ']' {
                        break;
                    }
                    inner.push(q);
                }
                if let Some(rest) = inner.strip_prefix('$') {
                    let sym = rest.split('-').next().unwrap_or("");
                    if !sym.is_empty() {
                        symbol = Some(sym.to_string());
                    }
                    plain.push('0');
                } else if matches!(
                    inner.to_ascii_lowercase().as_str(),
                    "h" | "hh" | "m" | "mm" | "s" | "ss"
                ) {
                    plain.push_str(&inner);
                } else {
                    plain.push(' ');
                }
            }
            '$' | '€' | '£' | '¥' => {
                symbol.get_or_insert_with(|| c.to_string());
                plain.push(' ');
            }
            c => plain.push(c),
        }
    }
    Scanned { plain, symbol }
}

/// The date and time letters of a scanned code, in order, with `m` told
/// apart into month and minute.
fn letters(plain: &str) -> Vec<(Letter, bool)> {
    let lower = plain.to_ascii_lowercase();
    let chars: Vec<char> = lower.chars().collect();
    let mut out: Vec<(Letter, bool)> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let rest: String = chars[i..].iter().take(5).collect();
        if rest.starts_with("am/pm") || rest.starts_with("a/p") {
            out.push((Letter::AmPm, false));
            i += if rest.starts_with("am/pm") { 5 } else { 3 };
            continue;
        }
        if matches!(c, 'y' | 'm' | 'd' | 'h' | 's') {
            let mut n = 1;
            while chars.get(i + n) == Some(&c) {
                n += 1;
            }
            let n = n.min(255) as u8;
            out.push((
                match c {
                    'y' => Letter::Y(n),
                    'm' => Letter::M(n),
                    'd' => Letter::D(n),
                    'h' => Letter::H(n),
                    _ => Letter::S(n),
                },
                false,
            ));
            i += n as usize;
            continue;
        }
        i += 1;
    }
    // An `m` right after an hour or right before seconds is a minute.
    for k in 0..out.len() {
        if let Letter::M(_) = out[k].0 {
            let after_hour = k > 0 && matches!(out[k - 1].0, Letter::H(_));
            let before_second = matches!(out.get(k + 1).map(|p| p.0), Some(Letter::S(_)));
            out[k].1 = after_hour || before_second;
        }
    }
    out
}

fn date_time_format(found: &[(Letter, bool)]) -> Option<NumFmt> {
    let mut date_order: Vec<Letter> = Vec::new();
    let (mut has_time, mut am_pm, mut seconds) = (false, false, false);
    for (l, minute) in found {
        match l {
            Letter::Y(_) | Letter::D(_) => date_order.push(*l),
            Letter::M(_) if !minute => date_order.push(*l),
            Letter::AmPm => am_pm = true,
            Letter::S(_) => {
                has_time = true;
                seconds = true;
            }
            _ => has_time = true,
        }
    }
    let time = match (seconds, am_pm) {
        (false, false) => TimePattern::Hm,
        (true, false) => TimePattern::Hms,
        (false, true) => TimePattern::HmAmPm,
        (true, true) => TimePattern::HmsAmPm,
    };
    if date_order.is_empty() {
        return has_time.then_some(NumFmt::Time(time));
    }
    let month_len = date_order.iter().find_map(|l| match l {
        Letter::M(n) => Some(*n),
        _ => None,
    });
    let has_day = date_order.iter().any(|l| matches!(l, Letter::D(_)));
    let has_year = date_order.iter().any(|l| matches!(l, Letter::Y(_)));
    let date = match (month_len, date_order[0]) {
        (Some(n), _) if n >= 4 && has_day => DatePattern::Long,
        (Some(n), _) if n >= 4 => DatePattern::MonthYear,
        (Some(3), _) if !has_day => DatePattern::MonthYear,
        (Some(3), _) => DatePattern::DMonY,
        (_, Letter::Y(_)) => DatePattern::Iso,
        (_, Letter::D(_)) => DatePattern::Dmy,
        (_, _) if has_day => DatePattern::Mdy,
        (_, _) if has_year => DatePattern::MonthYear,
        _ => DatePattern::Mdy,
    };
    Some(if has_time {
        NumFmt::DateTime(date, time)
    } else {
        NumFmt::Date(date)
    })
}

impl NumFmt {
    /// The format for an Excel number format code. A date or time code is
    /// read from the letters outside quoted text, `[...]` and `\x` escapes.
    /// A code that Kiln does not know becomes the nearest simple format:
    /// a count of decimals, or General.
    pub fn from_code(code: &str) -> NumFmt {
        let mut first = String::new();
        let mut quoted = false;
        for c in code.chars() {
            match c {
                '"' => quoted = !quoted,
                ';' if !quoted => break,
                _ => {}
            }
            first.push(c);
        }
        let scanned = scan(&first);
        if scanned.plain.trim().eq_ignore_ascii_case("general") {
            return NumFmt::General;
        }
        if scanned.plain.contains('@') {
            return NumFmt::Text;
        }
        if let Some(fmt) = date_time_format(&letters(&scanned.plain)) {
            return fmt;
        }
        let plain = &scanned.plain;
        let has_placeholder = plain.contains(['0', '#']);
        let scientific = plain.contains("E+") || plain.contains("E-") || plain.contains("e+");
        let fraction = plain.contains('/') && plain.contains('?');
        if !has_placeholder || scientific || fraction {
            return NumFmt::General;
        }
        let decimals = plain.split_once('.').map_or(0, |(_, after)| {
            after
                .chars()
                .take_while(|c| matches!(c, '0' | '#' | '?'))
                .count()
                .min(15) as u8
        });
        let integer = plain.split('.').next().unwrap_or("");
        let thousands = integer.contains(',')
            && integer
                .split(',')
                .next_back()
                .is_some_and(|tail| tail.starts_with(['0', '#']));
        if plain.contains('%') {
            NumFmt::Percent { decimals }
        } else if let Some(symbol) = scanned.symbol {
            NumFmt::Currency { symbol, decimals }
        } else {
            NumFmt::Fixed {
                decimals,
                thousands,
            }
        }
    }

    /// The format of a built-in Excel number format id, or `None` for an id
    /// that has no built-in meaning here (custom formats start at 164).
    pub fn from_id(id: u32) -> Option<NumFmt> {
        use DatePattern as D;
        use TimePattern as T;
        let fixed = |decimals, thousands| NumFmt::Fixed {
            decimals,
            thousands,
        };
        let money = |decimals| NumFmt::Currency {
            symbol: "$".into(),
            decimals,
        };
        Some(match id {
            0 => NumFmt::General,
            1 => fixed(0, false),
            2 => fixed(2, false),
            3 | 37 | 38 => fixed(0, true),
            4 | 39 | 40 => fixed(2, true),
            5 | 6 => money(0),
            7 | 8 => money(2),
            9 => NumFmt::Percent { decimals: 0 },
            10 => NumFmt::Percent { decimals: 2 },
            11..=13 | 48 => NumFmt::General,
            14 => NumFmt::Date(D::Mdy),
            15 | 16 => NumFmt::Date(D::DMonY),
            17 => NumFmt::Date(D::MonthYear),
            18 => NumFmt::Time(T::HmAmPm),
            19 => NumFmt::Time(T::HmsAmPm),
            20 => NumFmt::Time(T::Hm),
            21 => NumFmt::Time(T::Hms),
            22 => NumFmt::DateTime(D::Mdy, T::Hm),
            41..=44 => fixed(2, true),
            45..=47 => NumFmt::Time(T::Hms),
            49 => NumFmt::Text,
            _ => return None,
        })
    }

    /// Whether the format shows a date or a time.
    pub fn is_date_time(&self) -> bool {
        matches!(
            self,
            NumFmt::Date(_) | NumFmt::Time(_) | NumFmt::DateTime(..)
        )
    }
}

// ---- showing a cell ------------------------------------------------------------------

/// A number as General shows it: up to 15 significant digits.
fn general(n: f64) -> String {
    if n.is_nan() {
        return "#NUM!".into();
    }
    if n.is_infinite() {
        return "#DIV/0!".into();
    }
    if n == 0.0 {
        return "0".into();
    }
    let rounded: f64 = format!("{n:.14e}").parse().unwrap_or(n);
    let big = rounded.abs() >= 1e15 || rounded.abs() < 1e-5;
    if !big {
        return format!("{rounded}");
    }
    let s = format!("{rounded:e}");
    let (mantissa, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    format!(
        "{mantissa}E{}{:02}",
        if exp < 0 { '-' } else { '+' },
        exp.abs()
    )
}

/// A number with `decimals` digits and, when asked, commas between thousands.
fn fixed(n: f64, decimals: u8, thousands: bool) -> String {
    if !n.is_finite() {
        return general(n);
    }
    let s = format!("{:.*}", decimals as usize, n.abs());
    let (int, frac) = match s.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (s.as_str(), None),
    };
    let mut out = String::new();
    if n < 0.0 && s.bytes().any(|b| (b'1'..=b'9').contains(&b)) {
        out.push('-');
    }
    if thousands {
        for (i, c) in int.chars().enumerate() {
            if i > 0 && (int.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
    } else {
        out.push_str(int);
    }
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    out
}

/// A serial date written with the parts of `fmt`.
pub(crate) fn render_date_time(serial: f64, parts: &[Part], twelve_hour: bool) -> String {
    if !serial.is_finite() || serial.abs() > 3_000_000.0 {
        return general(serial);
    }
    let (day, secs) = split_serial(serial);
    let (y, m, d) = serial_to_ymd(day);
    let hour = secs / 3600;
    let mut out = String::new();
    for part in parts {
        match *part {
            Part::Year(true) => {
                let _ = write!(out, "{y:04}");
            }
            Part::Year(false) => {
                let _ = write!(out, "{:02}", y.rem_euclid(100));
            }
            Part::Month(1) => {
                let _ = write!(out, "{m}");
            }
            Part::Month(2) => {
                let _ = write!(out, "{m:02}");
            }
            Part::Month(n) => {
                let name = MONTHS[(m.clamp(1, 12) - 1) as usize];
                out.push_str(if n == 3 { &name[..3] } else { name });
            }
            Part::Day(true) => {
                let _ = write!(out, "{d:02}");
            }
            Part::Day(false) => {
                let _ = write!(out, "{d}");
            }
            Part::Hour(two) => {
                let h = if twelve_hour {
                    match hour % 12 {
                        0 => 12,
                        h => h,
                    }
                } else {
                    hour
                };
                if two {
                    let _ = write!(out, "{h:02}");
                } else {
                    let _ = write!(out, "{h}");
                }
            }
            Part::Minute => {
                let _ = write!(out, "{:02}", secs / 60 % 60);
            }
            Part::Second => {
                let _ = write!(out, "{:02}", secs % 60);
            }
            Part::AmPm => out.push_str(if hour >= 12 { "PM" } else { "AM" }),
            Part::Text(t) => out.push_str(t),
        }
    }
    out
}

impl Cell {
    /// The cell's text as shown: the number format applied, a date written in
    /// its pattern, TRUE or FALSE for a Boolean, and nothing for an empty
    /// cell.
    pub fn shown(&self) -> String {
        match &self.value {
            Value::Empty => String::new(),
            Value::Text(s) | Value::Error(s) => s.clone(),
            Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
            Value::Number(n) => match &self.format {
                NumFmt::Fixed {
                    decimals,
                    thousands,
                } => fixed(*n, *decimals, *thousands),
                NumFmt::Percent { decimals } => format!("{}%", fixed(n * 100.0, *decimals, false)),
                NumFmt::Currency { symbol, decimals } => {
                    let body = fixed(n.abs(), *decimals, true);
                    let negative = *n < 0.0 && body.bytes().any(|b| (b'1'..=b'9').contains(&b));
                    format!("{}{symbol}{body}", if negative { "-" } else { "" })
                }
                f if f.is_date_time() => self.date_text(*n),
                _ => general(*n),
            },
            Value::DateTime(n) => self.date_text(*n),
        }
    }

    fn date_text(&self, serial: f64) -> String {
        match self.format.date_time_parts() {
            Some(parts) => render_date_time(serial, &parts, self.format.twelve_hour()),
            None => {
                let fmt = if serial.fract() == 0.0 {
                    NumFmt::Date(DatePattern::Iso)
                } else {
                    NumFmt::DateTime(DatePattern::Iso, TimePattern::Hms)
                };
                let parts = fmt.date_time_parts().unwrap_or_default();
                render_date_time(serial, &parts, false)
            }
        }
    }
}
