# Mod localization (`[localization]` and `locs/`)

A mod ships translation dictionaries as `locs/<locale>.toon` beside its `mod.toml`. The loader picks the
dictionary for the player's game language and falls back in a fixed order; a key that no dictionary
defines renders a visible `MISSING_TRANSLATION:` marker instead of an empty string or a raw key.

The contract behind this page is Beta rule
[H-009](architecture/beta-script-extensions.md), implemented by
`simoder-core::locale_fallback_chain` and `simoder-scripting::localization`.

## Declaring the fallback

```toml
schemaVersion = 2
format = "simoder.authoring"

[metadata]
id = "author.example"
name = "Example"
version = "1.0.0"

[localization]
defaultFallback = "en-US"
```

`defaultFallback` is optional. When the block is omitted, the loader's
`config.toon defaultLocale` (`en-US` by default) is used, which is the right choice for the common case of
an English mod.

Declaring the block without `defaultFallback` is a manifest error: a block that declares nothing is
ambiguous, not "use the default".

## Lookup order

For a player whose game locale is `pl-PL` and a mod declaring `defaultFallback = "en-US"`:

1. `locs/pl-PL.toon`
2. `locs/pl.toon` — the primary language of the game locale
3. `locs/en-US.toon`
4. `locs/en.toon` — the primary language of the fallback
5. `MISSING_TRANSLATION: <key>`

Two properties matter:

- **Primary-language reduction is supported, regional guessing is not.** A mod that ships only
  `locs/pl.toon` still serves a `pl-PL` player, and `locs/en.toon` serves an `en-US` player. But `en-US`
  never reaches `en-GB`: a region is only consulted if the player's own language or the declared fallback
  names it.
- **A key missing from the current dictionary is retried in the fallback.** A partially translated mod
  therefore shows Polish where it has Polish text and English elsewhere, without any per-key
  configuration.

File names must be BCP-47 tags (`pl`, `pl-PL`, `en-GB`, `zh-Hans`). A file named `polish.toon` is not
reachable.

## Validation: declare what you ship

`defaultFallback` must be servable by a file in `locs/`, either the exact tag or its primary language.
A module that declares `en-US` but ships no `locs/en-US.toon` and no `locs/en.toon` fails at load with an
error naming the file it expected.

The reasoning is that a fallback with no dictionary is a broken manifest, not a preference: at runtime
every key of that mod would render the marker, and the author would only find out in game. Validating it
at load turns that into an error next to the manifest.

An absent `[localization]` block puts no constraint on the files — a mod without `locs/` simply has no
translations to resolve.

## Reading a string in a mod

A mod translates through its own facade; the facade is already scoped to that mod, so no identifier is
passed:

```lua
local title = api.i18n.t("greeting")
local cost = api.i18n.t("cost.per_hour", { value = 12 })
```

`api.i18n.locale()` returns the locale that served the current language, and
`api.i18n.onLocaleChanged(callback)` subscribes to a language switch.

The host table is a different surface: `host.i18n.resolve(mod_id, key)` exists for `Simoder-Base`'s own
scripts and is **not** what a mod receives. Using it from a mod script fails with `attempt to call a nil
value`.

## The missing-key marker

When no dictionary in the chain defines a key, `hostI18n.resolve` returns the literal string
`MISSING_TRANSLATION: <key>`. The UI shows it as-is, following the `PAYDAY 2` convention: a translation
gap is visible to the player and greppable in a report, instead of silently rendering an empty label or
an internal key.

The marker is produced in Rust (`simoder-scripting::localization::missing_translation_marker`), so the
Luau host, the JS UI and developer tools cannot disagree about its shape.

## Writing the dictionary

`locs/<locale>.toon` is a TOON object of key-value pairs; nested objects flatten to dotted keys:

```toon
title: "Better Sanitizer"
description: "Raises the operating cost of water treatment."
menu:
  open: "Open"
  close: "Close"
```

Nested objects are flattened to dotted keys (`menu.open`). Limits enforced by the loader:

| Limit | Value |
| --- | --- |
| File size | 512 KiB |
| Entries per file | 8 192 |
| Files per mod | 32 |
| Locale tag length | 2–35 bytes |

The loader also rejects two files claiming the same locale and a dictionary path that leaves `locs/`.

## Related

- [Mod input validation](mod-input-validation.md) — the rest of the manifest contract.
- [Beta script extensions](architecture/beta-script-extensions.md) — H-009 and the surrounding Beta rules.
