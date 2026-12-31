//! Source-level free calls. Scalar constructors and associated methods are
//! resolved by their declared type. Typed overload checks live in the resolver.
use Binding::*;
use Callback::*;

/// Only functions and scalar constructors occupy the free-call namespace.
pub(crate) fn callback_conflict(name: &str, function: bool, scalar: bool) -> Option<String> {
    (function || scalar)
        .then(|| format!("{name} resolves to a declaration and cannot take an inline callback"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Callback {
    Ordinary,
    Single,
    Pair,
    Fold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Binding {
    Reserved,
    Fallback,
    // Historically reserved by the module linker, shadowable in a single file.
    ModuleReserved,
    Formatting,
    Anchor,
    NativeFallback,
}

pub(crate) struct Call {
    pub name: &'static str,
    pub signature: &'static str,
    pub arity: usize,
    pub callback: Callback,
    binding: Binding,
}

impl Call {
    pub fn available(&self, native: bool) -> bool {
        if self.binding == Anchor {
            return native
                && crate::providers::host::HostAdapter::ALL.iter().any(|host| {
                    host.anchor_targets()
                        .iter()
                        .any(|target| target.builtin() == self.name)
                });
        }
        native || !matches!(self.binding, Formatting | NativeFallback)
    }

    pub fn min_arity(&self) -> usize {
        if self.name == "form_refresh" {
            2
        } else {
            self.arity
        }
    }

    pub fn detail(&self) -> String {
        if self.available(false) {
            self.signature.into()
        } else {
            format!("{} [web-uix-1]", self.signature)
        }
    }

    pub fn reserved_function(&self, native: bool) -> bool {
        matches!(self.binding, Reserved | Anchor) || native && self.binding == Formatting
    }

    pub fn reserved_module(&self) -> bool {
        matches!(self.binding, Reserved | ModuleReserved)
    }
}

macro_rules! calls {
    ($($binding:ident $name:ident $arity:literal $callback:ident $args:literal;)*) => {
        pub(crate) const ALL: &[Call] = &[$(Call {
            name: stringify!($name), signature: concat!(stringify!($name), $args),
            arity: $arity, callback: $callback, binding: $binding,
        }),*];
    }
}

calls! {
    Reserved map 2 Single "(items, item => value) -> list<U>";
    Reserved filter 2 Single "(items, item => bool) -> list<T>";
    Reserved take_while 2 Single "(items, item => bool) -> list<T>";
    Reserved drop_while 2 Single "(items, item => bool) -> list<T>";
    Reserved any 2 Single "(items, item => bool) -> bool";
    Reserved all 2 Single "(items, item => bool) -> bool";
    Reserved find 2 Single "(items, item => bool) -> option<T>";
    Reserved sort_by 2 Single "(items, item => key) -> list<T>";
    Reserved sort_desc_by 2 Single "(items, item => key) -> list<T>";
    Reserved distinct_by 2 Single "(items, item => key) -> list<T>";
    Reserved fold 3 Fold "(items, initial, (accumulator, item) => value) -> A";
    Fallback map_indexed 2 Pair "(items, (item, index) => value) -> list<U>";
    Fallback map_option 2 Single "(option, value => result) -> option<U>";
    Fallback and_then 2 Single "(option, value => option<U>) -> option<U>";
    Fallback filter_map 2 Single "(items, item => option<U>) -> list<U>";
    Fallback flat_map 2 Single "(items, item => list<U>) -> list<U>";
    Fallback group_by 2 Single "::<Group>(items, item => key) -> list<Group> in first-key order";
    Fallback zip_with 3 Pair "(left, right, (a, b) => value) -> list<U> (equal lengths)";
    Reserved length 1 Ordinary "(text_or_list) -> number";
    Reserved append 2 Ordinary "(items, item) -> list<T>";
    Reserved reverse 1 Ordinary "(items) -> list<T>";
    ModuleReserved flatten 1 Ordinary "(lists) -> list<T>";
    Reserved take 2 Ordinary "(items, count) -> list<T>";
    Fallback drop 2 Ordinary "(items, count) -> list<T>";
    Fallback item_at 2 Ordinary "(items, index) -> option<T>";
    Reserved chunk 2 Ordinary "(items, width) -> list<list<T>>";
    Reserved has_value 1 Ordinary "(option) -> bool";
    Reserved value_or 2 Ordinary "(option, fallback) -> T";
    Reserved changes 2 Ordinary "(before, edited) -> patch<T>";
    Reserved patch_empty 1 Ordinary "(patch) -> bool";
    Reserved checked_add 2 Ordinary "(left, right) -> option<T>";
    Fallback checked_sub 2 Ordinary "(left, right) -> option<T> for like integers or decimals";
    Fallback checked_scale 2 Ordinary "(amount, integral_quantity) -> option<T>";
    Fallback add_days 2 Ordinary "(date, days) -> option<Date>";
    Fallback add_months 2 Ordinary "(date, months) -> option<Date> clamped at month end";
    Fallback diff_days 2 Ordinary "(date, earlier) -> number";
    Fallback days_in_month 2 Ordinary "(year, month) -> option<number>";
    Fallback start_of_month 1 Ordinary "(date) -> Date";
    Fallback end_of_month 1 Ordinary "(date) -> Date";
    Fallback add_seconds 2 Ordinary "(instant, whole_seconds) -> option<Instant>";
    Fallback diff_seconds 2 Ordinary "(instant, earlier) -> number including fractional seconds";
    Fallback starts_with 2 Ordinary "(text, prefix) -> bool";
    Fallback ends_with 2 Ordinary "(text, suffix) -> bool";
    Fallback trim_start 1 Ordinary "(text) -> T";
    Fallback trim_end 1 Ordinary "(text) -> T";
    Fallback replace 3 Ordinary "(text, nonempty_literal, replacement) -> T";
    Reserved compare 2 Ordinary "(left, right) -> number";
    Reserved trim 1 Ordinary "(text) -> T";
    Reserved lower_ascii 1 Ordinary "(text) -> T";
    Reserved upper_ascii 1 Ordinary "(text) -> T";
    Reserved contains 2 Ordinary "(text, part) -> bool";
    Reserved substring 3 Ordinary "(text, start, count) -> text";
    Reserved split 2 Ordinary "(text, separator) -> list<T>";
    Reserved join 2 Ordinary "(list<T>, separator) -> T or join::<T>(items, separator) -> T";
    Reserved text 1 Ordinary "(value) -> text";
    ModuleReserved number 1 Ordinary "(value) -> number or option<number> for text";
    ModuleReserved bool 1 Ordinary "(text) -> option<bool>";
    Fallback exact_number 1 Ordinary "(value) -> option<number>";
    Fallback approx_number 1 Ordinary "(value) -> number";
    Fallback try_text 1 Ordinary "(value) -> option<text>";
    Fallback to_fixed 2 Ordinary "(number, digits) -> option<text>";
    Fallback epoch_ms 1 Ordinary "(instant) -> number";
    Fallback date_parts 1 Ordinary "(date) -> DateParts";
    Fallback format_radix 2 Ordinary "(value, radix) -> option<text>";
    Fallback code_point_at 2 Ordinary "(text, index) -> option<number>";
    Fallback from_code_point 1 Ordinary "(number) -> option<text>";
    Fallback decode_json 1 Ordinary "::<T>(json) -> option<T>";
    Fallback trunc 1 Ordinary "(number) -> number";
    Reserved round 1 Ordinary "(number) -> number";
    Reserved abs 1 Ordinary "(number) -> number";
    Reserved floor 1 Ordinary "(number) -> number";
    Reserved ceil 1 Ordinary "(number) -> number";
    Reserved sqrt 1 Ordinary "(number) -> number";
    Reserved log 1 Ordinary "(number) -> number";
    Reserved log10 1 Ordinary "(number) -> number";
    Reserved exp 1 Ordinary "(number) -> number";
    Reserved sin 1 Ordinary "(number) -> number";
    Reserved cos 1 Ordinary "(number) -> number";
    Reserved tan 1 Ordinary "(number) -> number";
    Reserved min 2 Ordinary "(a, b) -> number";
    Reserved max 2 Ordinary "(a, b) -> number";
    Reserved pow 2 Ordinary "(base, exponent) -> number";
    Reserved atan2 2 Ordinary "(y, x) -> number";
    Reserved clamp 3 Ordinary "(value, min, max) -> number";
    Reserved pi 0 Ordinary "() -> number";
    Anchor range_anchor 2 Ordinary "(reader, range) -> anchor";
    Anchor key_anchor 2 Ordinary "(reader, key) -> anchor";
    Anchor selection_anchor 1 Ordinary "(editor) -> anchor";
    Formatting format_integer 2 Ordinary "(integer, Grouping) -> text";
    Formatting format_decimal 2 Ordinary "(decimal, DecimalFormat) -> text";
    NativeFallback format_number 2 Ordinary "(number, DecimalFormat) -> text";
    Formatting format_currency 3 Ordinary "(decimal, CurrencyCode, CurrencyFormat) -> text";
    Formatting format_percent 2 Ordinary "(decimal, DecimalFormat) -> text";
    Formatting format_bytes 2 Ordinary "(integer, ByteUnits) -> text";
    Formatting format_date 2 Ordinary "(date, DateStyle) -> text";
    Formatting format_time 3 Ordinary "(instant, Zone, TimeStyle) -> text";
    Formatting format_instant 4 Ordinary "(instant, Zone, DateStyle, TimeStyle) -> text";
    Formatting format_elapsed 3 Ordinary "(start, end, ElapsedStyle) -> text";
    Formatting format_relative_day 3 Ordinary "(instant, now, Zone) -> text";
    Formatting plural 3 Ordinary "(integer, singular, plural) -> text";
    Reserved form_capture 1 Ordinary "(form) -> submission<T>";
    Reserved form_submit 1 Ordinary "(form) -> form<T>";
    Reserved form_reset 2 Ordinary "(form, value) -> form<T>";
    Reserved form_refresh 3 Ordinary "(form, value[, locked]) -> form<T>";
    Reserved form_touch 2 Ordinary "(form, field) -> form<T>";
    Reserved form_accept 3 Ordinary "(form, ticket, value) -> form<T>";
    Reserved form_errors 3 Ordinary "(form, ticket, issues) -> form<T>";
    Reserved form_issues 2 Ordinary "(form, issues) -> list<issue<T>>";
    Reserved field_issue 4 Ordinary "(record_or_form, field, code, message) -> issue<T>";
    Reserved server_issue 4 Ordinary "(record_or_form, field, code, message) -> issue<T>";
    Reserved form_issue 3 Ordinary "(record_or_form, code, message) -> issue<T>";
}

pub(crate) fn lookup(name: &str) -> Option<&'static Call> {
    ALL.iter().find(|c| c.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_catalog_matches_specialized_families() {
        let mut names = std::collections::BTreeSet::new();
        for call in ALL {
            assert!(names.insert(call.name), "duplicate {}", call.name);
            assert_eq!(
                call.binding == Formatting,
                crate::language::formatting::FUNCTIONS.contains(&call.name)
            );
            assert_eq!(
                call.name.starts_with("form_") || call.name.ends_with("_issue"),
                crate::forms::language::BUILTINS.contains(&call.name)
            );
        }
        for name in crate::language::formatting::FUNCTIONS
            .iter()
            .chain(crate::forms::language::BUILTINS)
        {
            assert!(lookup(name).is_some(), "{name}");
        }
    }
}
