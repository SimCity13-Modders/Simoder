//! BCP-47 locale-tag predicate and the `H-009` fallback-chain rule, shared by manifest validation and
//! the script VM so both agree on which dictionary tags a lookup may consult.

use oxilangtag::LanguageTag;

/// Report whether `tag` is a plausible BCP-47 locale tag between 2 and 35 bytes.
///
/// The bounds follow RFC 5646 (`35` is its maximum tag length) and the shortest realistic primary
/// language (`2`), so a manifest typo such as `"po"`, `"polish"` or `"pl_PL"` fails at load instead of
/// producing a lookup that can never match a dictionary file.
pub fn is_valid_locale_tag(tag: &str) -> bool {
    (2..=35).contains(&tag.len()) && LanguageTag::parse(tag).is_ok()
}

/// Primary language subtag of `tag` (`pl-PL` -> `pl`), or `None` when `tag` is already primary.
pub fn primary_language(tag: &str) -> Option<String> {
    let parsed = LanguageTag::parse(tag).ok()?;
    let primary = parsed.primary_language();
    (!primary.eq_ignore_ascii_case(tag)).then(|| primary.to_string())
}

/// Ordered lookup tags for the `H-009` chain: exact locale, its primary language, the mod's
/// `defaultFallback`, then that fallback's primary language.
///
/// The primary step is a language reduction, not regional variant guessing: `en-US` still never implies
/// `en-GB`. Duplicates drop case-insensitively, so `defaultFallback = "pl"` collapses into the `pl-PL`
/// stage instead of repeating it.
pub fn locale_fallback_chain(game_locale: &str, default_fallback: &str) -> Vec<String> {
    let mut chain: Vec<String> = Vec::new();
    for tag in [
        Some(game_locale.to_string()),
        primary_language(game_locale),
        Some(default_fallback.to_string()),
        primary_language(default_fallback),
    ]
    .into_iter()
    .flatten()
    {
        if !tag.is_empty() && !chain.iter().any(|seen| seen.eq_ignore_ascii_case(&tag)) {
            chain.push(tag);
        }
    }
    chain
}
