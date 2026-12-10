use std::collections::BTreeMap;
use std::str::FromStr;

use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer};
use time::{Date, Month};

/// Deserializes a money or quantity field into its raw decimal string.
///
/// Accepts either a JSON string or a JSON number so clients can send
/// `"2500.00"` or `2500.00`; the value stays a string until the validators
/// parse it with `rust_decimal`, which avoids binary floating-point error.
pub fn deserialize_decimal_string<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    decimal_value_to_string(value).map_err(serde::de::Error::custom)
}

/// Like `deserialize_decimal_string`, but treats an absent or `null` value as
/// `None` instead of an error, for optional money fields.
pub fn deserialize_optional_decimal_string<'de, D>(
    deserializer: D,
) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    match value {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => decimal_value_to_string(value)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

/// Converts an already-decoded JSON value into its decimal string form,
/// rejecting objects, arrays, booleans, and null.
fn decimal_value_to_string(value: serde_json::Value) -> Result<String, String> {
    match value {
        serde_json::Value::String(value) => Ok(value),
        serde_json::Value::Number(value) => Ok(value.to_string()),
        _ => Err("Must be a number".to_owned()),
    }
}

/// Appends one validation message under a field key, preserving any earlier
/// messages for the same field.
pub fn add_error(errors: &mut BTreeMap<String, Vec<String>>, field: &str, message: &str) {
    errors
        .entry(field.to_owned())
        .or_default()
        .push(message.to_owned());
}

/// Turns the collected error map into the validator's result: `Ok` when no
/// messages were recorded, otherwise the map for the `422` response.
pub fn complete_validation(
    errors: BTreeMap<String, Vec<String>>,
) -> Result<(), BTreeMap<String, Vec<String>>> {
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Requires a non-empty, length-bounded text value and returns the trimmed
/// form on success. Mirrors Laravel's `required|string|max:N` rules.
pub fn validate_required_text(
    field: &str,
    value: &str,
    max_length: usize,
    errors: &mut BTreeMap<String, Vec<String>>,
) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        add_error(errors, field, "Must be provided");
        return None;
    }
    if trimmed.chars().count() > max_length {
        add_error(
            errors,
            field,
            &format!("Must not exceed {max_length} characters"),
        );
        return None;
    }
    Some(trimmed.to_owned())
}

/// Validates a text field that may be absent; blank values normalize to
/// `None` (the field stays optional) and only present values are length
/// checked.
pub fn validate_optional_text(
    field: &str,
    value: Option<&str>,
    max_length: usize,
    errors: &mut BTreeMap<String, Vec<String>>,
) -> Option<String> {
    let value = value?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().count() > max_length {
        add_error(
            errors,
            field,
            &format!("Must not exceed {max_length} characters"),
        );
        return None;
    }
    Some(trimmed.to_owned())
}

/// Validates a decimal money or quantity value.
///
/// Enforces a minimum (usually > 0), an optional maximum, and a maximum
/// scale (decimal places), mirroring Laravel's `numeric|min|max|decimal`
/// rules with exact `rust_decimal` arithmetic.
pub fn validate_decimal(
    field: &str,
    value: &str,
    minimum: Decimal,
    maximum: Option<Decimal>,
    maximum_scale: u32,
    errors: &mut BTreeMap<String, Vec<String>>,
) -> Option<Decimal> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        add_error(errors, field, "Must be provided");
        return None;
    }
    let parsed = match Decimal::from_str(trimmed) {
        Ok(value) => value,
        Err(_) => {
            add_error(errors, field, "Must be a valid number");
            return None;
        }
    };
    if parsed.scale() > maximum_scale {
        add_error(
            errors,
            field,
            &format!("Must have at most {maximum_scale} decimal places"),
        );
        return None;
    }
    if parsed < minimum {
        add_error(errors, field, &format!("Must be at least {minimum}"));
        return None;
    }
    if let Some(maximum) = maximum
        && parsed > maximum
    {
        add_error(errors, field, &format!("Must not exceed {maximum}"));
        return None;
    }
    Some(parsed)
}

/// Requires a valid `YYYY-MM-DD` (or `YYYY-MM`) date string and returns the
/// parsed calendar date.
pub fn validate_date(
    field: &str,
    value: &str,
    errors: &mut BTreeMap<String, Vec<String>>,
) -> Option<Date> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        add_error(errors, field, "Must be provided");
        return None;
    }
    match parse_date(trimmed) {
        Some(date) => Some(date),
        None => {
            add_error(errors, field, "Must be a valid date");
            None
        }
    }
}

/// Requires a seven-character hex color such as `#10B981`, the format the UI
/// uses for category colors.
pub fn validate_color(
    field: &str,
    value: &str,
    errors: &mut BTreeMap<String, Vec<String>>,
) -> Option<String> {
    let trimmed = value.trim();
    let bytes = trimmed.as_bytes();
    let valid = bytes.len() == 7
        && bytes[0] == b'#'
        && bytes[1..].iter().all(|byte| byte.is_ascii_hexdigit());
    if !valid {
        add_error(errors, field, "Must be a hex color like #10B981");
        return None;
    }
    Some(trimmed.to_owned())
}

/// The currencies the budget form offers; keeping the list closed means
/// formatted amounts always use a known code.
pub const CURRENCIES: &[&str] = &[
    "PHP", "USD", "EUR", "GBP", "JPY", "CNY", "KRW", "SGD", "HKD", "TWD", "AUD", "NZD", "CAD",
    "CHF", "SEK", "NOK", "DKK", "INR", "IDR", "THB", "MYR", "VND", "BND", "AED", "SAR", "QAR",
    "MXN", "BRL", "ZAR", "TRY",
];

/// The icon catalog categories may use: a curated, duplicate-free slice of
/// Lucide covering typical expense groups (food, transport, housing, health,
/// shopping, finance, pets, travel). Served by `GET /api/v1/category-icons`
/// so the frontend picker and the backend validate against one list.
pub const CATEGORY_ICONS: &[&str] = &[
    "ambulance",
    "apple",
    "armchair",
    "baby",
    "badge-dollar-sign",
    "banana",
    "banknote",
    "bandage",
    "bed",
    "beef",
    "beer",
    "bike",
    "bird",
    "bone",
    "book",
    "book-open",
    "boxes",
    "brain",
    "briefcase",
    "brush",
    "building",
    "building-2",
    "bus",
    "cake",
    "calculator",
    "camera",
    "candy",
    "car",
    "car-front",
    "carrot",
    "cat",
    "chart-pie",
    "chef-hat",
    "cherry",
    "citrus",
    "clapperboard",
    "clock",
    "coins",
    "coffee",
    "cookie",
    "cooking-pot",
    "credit-card",
    "croissant",
    "cup-soda",
    "dog",
    "donut",
    "drama",
    "droplet",
    "drumstick",
    "dumbbell",
    "egg",
    "egg-fried",
    "eye",
    "film",
    "fish",
    "flag",
    "flower-2",
    "footprints",
    "fuel",
    "gamepad-2",
    "gift",
    "glass-water",
    "globe",
    "graduation-cap",
    "hand-coins",
    "heart",
    "heart-pulse",
    "hospital",
    "hotel",
    "house",
    "ice-cream-bowl",
    "landmark",
    "lamp",
    "laptop",
    "leaf",
    "library",
    "life-buoy",
    "map",
    "map-pin",
    "martini",
    "microwave",
    "milk",
    "monitor",
    "mountain",
    "music",
    "package",
    "paintbrush",
    "palette",
    "palmtree",
    "party-popper",
    "paw-print",
    "percent",
    "phone",
    "piggy-bank",
    "pill",
    "pill-bottle",
    "pizza",
    "plane",
    "plane-takeoff",
    "plug",
    "popcorn",
    "printer",
    "rabbit",
    "receipt",
    "receipt-text",
    "refrigerator",
    "salad",
    "sailboat",
    "sandwich",
    "scale",
    "school",
    "scissors",
    "shield-check",
    "ship",
    "shopping-bag",
    "shopping-basket",
    "shopping-cart",
    "smartphone",
    "sofa",
    "soup",
    "sprout",
    "star",
    "stethoscope",
    "store",
    "syringe",
    "tablet",
    "tag",
    "thermometer",
    "ticket",
    "train",
    "tree-pine",
    "trending-down",
    "trending-up",
    "trophy",
    "truck",
    "turtle",
    "tv",
    "umbrella",
    "users",
    "utensils",
    "utensils-crossed",
    "vegan",
    "video",
    "wallet",
    "wallet-cards",
    "warehouse",
    "weight",
    "wheat",
    "wifi",
    "wine",
    "zap",
];

/// Requires an icon name from the curated category catalog.
pub fn validate_icon(
    field: &str,
    value: &str,
    errors: &mut BTreeMap<String, Vec<String>>,
) -> Option<String> {
    let trimmed = value.trim();
    if !CATEGORY_ICONS.contains(&trimmed) {
        add_error(
            errors,
            field,
            "Must be an icon from the category icon catalog",
        );
        return None;
    }
    Some(trimmed.to_owned())
}

/// Requires a currency code from the supported list.
pub fn validate_currency(
    field: &str,
    value: &str,
    errors: &mut BTreeMap<String, Vec<String>>,
) -> Option<String> {
    let trimmed = value.trim();
    if !CURRENCIES.contains(&trimmed) {
        add_error(errors, field, "Must be a supported currency code");
        return None;
    }
    Some(trimmed.to_owned())
}

/// Parses `YYYY-MM-DD` (and tolerates `YYYY-MM` as day 1) into a calendar
/// date, rejecting impossible dates like February 30.
pub fn parse_date(value: &str) -> Option<Date> {
    let parts: Vec<&str> = value.split('-').collect();
    let (year, month, day) = match parts.as_slice() {
        [year, month, day] => (
            year.parse::<i32>().ok()?,
            month.parse::<u8>().ok()?,
            day.parse::<u8>().ok()?,
        ),
        [year, month] => (year.parse::<i32>().ok()?, month.parse::<u8>().ok()?, 1),
        _ => return None,
    };
    let month = Month::try_from(month).ok()?;
    Date::from_calendar_date(year, month, day).ok()
}

/// Parses a `YYYY-MM` dashboard month key into the first day of that month.
pub fn parse_month(value: &str) -> Option<Date> {
    let parts: Vec<&str> = value.split('-').collect();
    let [year, month] = parts.as_slice() else {
        return None;
    };
    if month.len() != 2 {
        return None;
    }
    let year = year.parse::<i32>().ok()?;
    let month = Month::try_from(month.parse::<u8>().ok()?).ok()?;
    Date::from_calendar_date(year, month, 1).ok()
}

/// Normalizes any date to the first day of its month, the canonical form used
/// for the one-budget-per-month key.
pub fn first_of_month(date: Date) -> Date {
    Date::from_calendar_date(date.year(), date.month(), 1)
        .expect("the first day of every month is valid")
}

/// Renders a date as the zero-padded `YYYY-MM-DD` string the API returns.
pub fn format_date(date: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        date.month() as u8,
        date.day()
    )
}

/// Renders a date as the `YYYY-MM` month key used by the dashboard.
pub fn format_month(date: Date) -> String {
    format!("{:04}-{:02}", date.year(), date.month() as u8)
}

/// Renders a monetary amount with exactly two decimal places (e.g. `2500.00`).
pub fn format_money(value: Decimal) -> String {
    format!("{value:.2}")
}

/// Renders an item quantity as a whole number (e.g. `12`); quantities are
/// whole units only, so trailing zeros are stripped.
pub fn format_quantity(value: Decimal) -> String {
    format!("{}", value.normalize())
}
