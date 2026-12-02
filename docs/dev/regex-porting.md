# Regex porting

Composer's `preg_*()` calls use PCRE, and Shirabe ports them to the
[`regex`](https://docs.rs/regex) crate, which lacks some PCRE features.

## Do not introduce a PCRE crate

Do not bring in a PCRE-based crate such as `pcre2` to cover a missing feature. Rewrite the pattern
into a form `regex` accepts, or replace it with hand-written code.

## Panic on pattern compile failure

A pattern that fails to compile is a porting bug, since Composer's patterns always compile, so
`panic!` instead of returning an error.

## Do not port performance-only possessive quantifiers

A possessive quantifier (`++`, `*+`, `?+`, ...) that only prevents backtracking for performance
becomes the plain quantifier, because `regex` never backtracks.

## `A` (anchored) modifier

The `A` modifier anchors a match at the search offset, whereas `regex` anchors only at the start of
the haystack. Port it as a `^` at the start of the pattern, matched against the slice that begins at
the offset.

## Port other unsupported features ad hoc

Port any other unsupported feature, such as backreferences or conditional subpatterns, case by case,
and describe the transformation in a comment of this form:

```
// Regex pattern compatibility:
// <description>
```
