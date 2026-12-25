//! ref: composer/vendor/composer/semver/src/VersionParser.php sha1:aaf81cf7d2b86d50ed15e57865a3335bec9828ca

use crate::constraint::{AnyConstraint, MatchAllConstraint, MultiConstraint, SimpleConstraint};
use bstr::{BStr, BString, ByteVec as _};
use shirabe_php_shim::{
    InvalidArgumentException, PhpMixed, PregMatches, UnexpectedValueException, bformat, bwrite,
    error_message, intval, ltrim_chars, php_regex, php_str, preg_is_match, preg_match, preg_quote,
    preg_replace, preg_split, str_replace, str_replace_arr, strtolower, substr, trim,
};

// Regex to match pre-release data (sort of).
//
// Due to backwards compatibility:
//   - Instead of enforcing hyphen, an underscore, dot or nothing at all are also accepted.
//   - Only stabilities as recognized by Composer are allowed to precede a numerical identifier.
//   - Numerical-only pre-release identifiers are not supported, see tests.
//
//                        |--------------|
// [major].[minor].[patch] -[pre-release] +[build-metadata]
const MODIFIER_REGEX: &BStr =
    php_str(b"[._-]?(?:(stable|beta|b|RC|alpha|a|patch|pl|p)((?:[.-]?\\d+)*+)?)?([.-]?dev)?");

const STABILITIES_REGEX: &BStr = php_str(b"stable|RC|beta|alpha|dev");

#[derive(Debug, Clone)]
pub struct VersionParser;

impl VersionParser {
    pub fn parse_stability(version: impl AsRef<[u8]>) -> BString {
        let version = preg_replace(php_regex!("{#.+$}"), "", version);

        if version.starts_with(b"dev-") || version.ends_with(b"-dev") {
            return "dev".into();
        }

        let pattern = bformat!("{{{MODIFIER_REGEX}(?:\\+.*)?$}}i");
        let lower = strtolower(&version);
        let match_ = preg_match(&pattern, &lower);

        // match_[3] = the ([.-]?dev)? capture
        if match_
            .as_ref()
            .and_then(|m| m.get(3))
            .is_some_and(|s| !s.is_empty())
        {
            return "dev".into();
        }

        // match_[1] = the (stable|beta|b|RC|alpha|a|patch|pl|p) capture
        let m1 = match_.as_ref().and_then(|m| m.get(1)).unwrap_or_default();
        if !m1.is_empty() {
            if m1 == "beta" || m1 == "b" {
                return "beta".into();
            }
            if m1 == "alpha" || m1 == "a" {
                return "alpha".into();
            }
            if m1 == "rc" {
                return "RC".into();
            }
        }

        "stable".into()
    }

    pub fn normalize_stability(stability: impl AsRef<[u8]>) -> anyhow::Result<BString> {
        let stability = strtolower(stability);

        if !matches!(
            stability.as_slice(),
            b"stable" | b"rc" | b"beta" | b"alpha" | b"dev"
        ) {
            return Err(InvalidArgumentException::new(bformat!("Invalid stability string \"{stability}\", expected one of stable, RC, beta, alpha or dev"))
            .into());
        }

        Ok(if stability == "rc" {
            "RC".into()
        } else {
            stability
        })
    }

    pub fn is_valid(&self, version: impl AsRef<[u8]>) -> bool {
        self.normalize(version, None).is_ok()
    }

    pub fn normalize(
        &self,
        version: impl AsRef<[u8]>,
        full_version: Option<&[u8]>,
    ) -> anyhow::Result<BString> {
        let version = trim(version);
        let orig_version = version.clone();
        let full_version = BString::from(full_version.unwrap_or(&version));
        let mut version = version;

        // strip off aliasing
        if let Some(match_) = preg_match(php_regex!("{^([^,\\s]++) ++as ++([^,\\s]++)$}"), &version)
        {
            version = match_.get(1).unwrap_or_default().to_owned();
        }

        // strip off stability flag
        let stab_pattern = bformat!("{{@(?:{STABILITIES_REGEX})$}}i");
        if let Some(match_) = preg_match(&stab_pattern, &version) {
            let match0_len = match_.get(0).unwrap_or_default().len();
            version = BString::from(&version[..version.len() - match0_len]);
        }

        // normalize master/trunk/default branches to dev-name for BC with 1.x as these used to
        // be valid constraints
        if matches!(version.as_slice(), b"master" | b"trunk" | b"default") {
            version = bformat!("dev-{version}");
        }

        // if requirement is branch-like, use full name
        if strtolower(&version).starts_with(b"dev-") {
            return Ok(bformat!("dev-{}", substr(&version, 4, None)));
        }

        // strip off build metadata
        if let Some(match_) = preg_match(php_regex!("{^([^,\\s+]++)\\+[^\\s]++$}"), &version) {
            version = match_.get(1).unwrap_or_default().to_owned();
        }

        let mut index: Option<usize> = None;
        let subject = version.clone();
        let mut matches: Option<PregMatches> = None;

        // match classical versioning
        // Regex pattern compatibility:
        // PCRE's possessive `\d{1,5}+` is parsed by the `regex` crate as a stacked
        // repetition `(?:\d{1,5})+` (i.e. `\d+`), which wrongly let 6+ digit numbers
        // (e.g. date versions like 20121020) match here. The plain `\d{1,5}` is
        // equivalent to the possessive form for this pattern.
        let classical_pattern =
            bformat!("{{^v?(\\d{{1,5}})(\\.\\d++)?(\\.\\d++)?(\\.\\d++)?{MODIFIER_REGEX}$}}i");
        if let Some(m) = preg_match(&classical_pattern, &subject) {
            let m2 = m.get(2).unwrap_or_default();
            let m3 = m.get(3).unwrap_or_default();
            let m4 = m.get(4).unwrap_or_default();
            let zero = BStr::new(".0");
            version = bformat!(
                "{}{}{}{}",
                m.get(1).unwrap_or_default(),
                if m2.is_empty() { zero } else { m2 },
                if m3.is_empty() { zero } else { m3 },
                if m4.is_empty() { zero } else { m4 }
            );
            index = Some(5);
            matches = Some(m);
        } else {
            // match date(time) based versioning
            let datetime_pattern = bformat!(
                "{{^v?(\\d{{4}}(?:[.:-]?\\d{{2}}){{1,6}}(?:[.:-]?\\d{{1,3}}){{0,2}}){MODIFIER_REGEX}$}}i"
            );
            if let Some(m) = preg_match(&datetime_pattern, &subject) {
                version = preg_replace(php_regex!("{\\D}"), ".", m.get(1).unwrap_or_default());
                index = Some(2);
                matches = Some(m);
            }
        }

        // add version modifiers if a version was matched
        if let Some(idx) = index {
            let matches = matches.as_ref().expect("index is set with the captures");
            let mi = matches.get(idx).unwrap_or_default();
            if !mi.is_empty() {
                if mi == "stable" {
                    return Ok(version);
                }
                let mi1 = matches.get(idx + 1).unwrap_or_default();
                version = bformat!(
                    "{version}-{}{}",
                    self.expand_stability(mi),
                    if !mi1.is_empty() {
                        ltrim_chars(mi1, ".-")
                    } else {
                        BString::default()
                    }
                );
            }

            if !matches.get(idx + 2).unwrap_or_default().is_empty() {
                version.push_str("-dev");
            }

            return Ok(version);
        }

        // match dev branches
        if let Some(match_) = preg_match(php_regex!("{(.*?)[.-]?dev$}i"), &version) {
            let branch_name = match_.get(1).unwrap_or_default();
            // a branch ending with -dev is only valid if it is numeric
            // if it gets prefixed with dev- it means the branch name should
            // have had a dev- prefix already when passed to normalize
            if let Ok(normalized) = self.normalize_branch(branch_name)
                && !normalized.starts_with(b"dev-")
            {
                return Ok(normalized);
            }
        }

        let extra_message = if preg_is_match(
            bformat!(
                "{{ +as +{}(?:@(?:{STABILITIES_REGEX}))?$}}",
                preg_quote(&version, None)
            ),
            &full_version,
        ) {
            bformat!(" in \"{full_version}\", the alias must be an exact version")
        } else if preg_is_match(
            bformat!(
                "{{^{}(?:@(?:{STABILITIES_REGEX}))?  +as +}}",
                preg_quote(&version, None)
            ),
            &full_version,
        ) {
            bformat!(
                " in \"{full_version}\", the alias source must be an exact version, if it is a branch name you should prefix it with dev-"
            )
        } else {
            BString::default()
        };

        Err(UnexpectedValueException::new(bformat!(
            "Invalid version string \"{orig_version}\"{extra_message}"
        ))
        .into())
    }

    pub fn parse_numeric_alias_prefix(&self, branch: impl AsRef<[u8]>) -> Option<BString> {
        // matches['version'] == matches[1] ((?P<version>...) is group 1)
        if let Some(matches) = preg_match(
            php_regex!("{^(?P<version>(\\d++\\.)*\\d++)(?:\\.x)?-dev$}i"),
            branch.as_ref(),
        ) {
            let version = matches.get(1).unwrap_or_default();
            return Some(bformat!("{version}."));
        }

        None
    }

    pub fn normalize_branch(&self, name: impl AsRef<[u8]>) -> anyhow::Result<BString> {
        let name = trim(name);

        // Groups: 1=major, 2=".minor"(outer), 3=minor(inner), 4=".patch"(outer),
        // 5=patch(inner), 6=".fourth"(outer), 7=fourth(inner).
        // We use the outer groups [1,2,4,6] to replicate PHP's groups [1,2,3,4].
        if let Some(matches) = preg_match(
            php_regex!("{^v?(\\d++)(\\.(\\d++|[xX*]))?(\\.(\\d++|[xX*]))?(\\.(\\d++|[xX*]))?$}i"),
            &name,
        ) {
            let mut version = BString::default();
            for i in [1usize, 2, 4, 6] {
                if let Some(m) = matches.get(i) {
                    version.extend_from_slice(&str_replace_arr(&["*", "X"], "x", m));
                } else {
                    version.push_str(".x");
                }
            }

            return Ok(bformat!("{}-dev", str_replace("x", "9999999", &version)));
        }

        Ok(bformat!("dev-{name}"))
    }

    #[deprecated(
        note = "No need to use this anymore in theory, Composer 2 does not normalize any \
            branch names to 9999999-dev anymore"
    )]
    pub fn normalize_default_branch(&self, name: impl AsRef<[u8]>) -> BString {
        let name = name.as_ref();
        if name == b"dev-master" || name == b"dev-default" || name == b"dev-trunk" {
            return "9999999-dev".into();
        }

        BString::from(name)
    }

    pub fn parse_constraints(
        &self,
        constraints: impl AsRef<[u8]>,
    ) -> anyhow::Result<AnyConstraint> {
        let constraints = constraints.as_ref();
        let pretty_constraint = BString::from(constraints);

        let or_constraints = preg_split(php_regex!("{\\s*\\|\\|?\\s*}"), trim(constraints));

        let mut or_groups: Vec<AnyConstraint> = Vec::new();

        for or_constraint in &or_constraints {
            let and_constraints = split_and_constraints(or_constraint);

            let constraint_objects: Vec<AnyConstraint> = if and_constraints.len() > 1 {
                let mut objs: Vec<AnyConstraint> = Vec::new();
                for and_constraint in &and_constraints {
                    for parsed in self.parse_constraint(and_constraint)? {
                        objs.push(parsed);
                    }
                }
                objs
            } else {
                self.parse_constraint(&and_constraints[0])?
            };

            let constraint: AnyConstraint = if constraint_objects.len() == 1 {
                constraint_objects.into_iter().next().unwrap()
            } else {
                MultiConstraint::new(constraint_objects, true, None).into()
            };

            or_groups.push(constraint);
        }

        // PHP sets the pretty string on the create() result via setPrettyString();
        // the port threads it through create() instead (no setter).
        MultiConstraint::create(or_groups, false, Some(pretty_constraint))
    }

    fn parse_constraint(&self, constraint: &[u8]) -> anyhow::Result<Vec<AnyConstraint>> {
        let mut constraint = BString::from(constraint);

        // strip off aliasing
        if let Some(match_) = preg_match(
            php_regex!("{^([^,\\s]++) ++as ++([^,\\s]++)$}"),
            &constraint,
        ) {
            constraint = match_.get(1).unwrap_or_default().to_owned();
        }

        // strip @stability flags, and keep it for later use
        let mut stability_modifier: Option<BString> = None;
        let stab_pattern = bformat!("{{^([^,\\s]*?)@({STABILITIES_REGEX})$}}i");
        if let Some(match_) = preg_match(&stab_pattern, &constraint) {
            let m1 = match_.get(1).unwrap_or_default().to_owned();
            let m2 = match_.get(2).unwrap_or_default().to_owned();
            constraint = if !m1.is_empty() { m1 } else { "*".into() };
            if m2 != "stable" {
                stability_modifier = Some(m2);
            }
        }

        // get rid of #refs as those are used by composer only
        if let Some(match_) = preg_match(
            php_regex!("{^(dev-[^,\\s@]+?|[^,\\s@]+?\\.x-dev)#.+$}i"),
            &constraint,
        ) {
            constraint = match_.get(1).unwrap_or_default().to_owned();
        }

        if let Some(match_) = preg_match(php_regex!("{^(v)?[xX*](\\.[xX*])*$}i"), &constraint) {
            let m1_nonempty = !match_.get(1).unwrap_or_default().is_empty();
            let m2_nonempty = !match_.get(2).unwrap_or_default().is_empty();
            if m1_nonempty || m2_nonempty {
                return Ok(vec![AnyConstraint::Simple(SimpleConstraint::new(
                    ">=",
                    "0.0.0.0-dev",
                    None,
                ))]);
            }

            return Ok(vec![AnyConstraint::MatchAll(MatchAllConstraint::new(None))]);
        }

        let version_regex = bformat!(
            "v?(\\d++)(?:\\.(\\d++))?(?:\\.(\\d++))?(?:\\.(\\d++))?(?:{MODIFIER_REGEX}|\\.([xX*][.-]?dev))(?:\\+[^\\s]+)?"
        );

        // Tilde Range
        //
        // Like wildcard constraints, unsuffixed tilde constraints say that they must be greater
        // than the previous version, to ensure that unstable instances of the current version are
        // allowed. However, if a stability suffix is added to the constraint, then a >= match on
        // the current version is used instead.
        let tilde_pattern = bformat!("{{^~>?{version_regex}$}}i");
        if let Some(matches) = preg_match(&tilde_pattern, &constraint) {
            if constraint.starts_with(b"~>") {
                return Err(UnexpectedValueException::new(bformat!("Could not parse version constraint {constraint}: Invalid operator \"~>\", you probably meant to use the \"~\" operator"))
                .into());
            }

            // Work out which position in the version we are operating at
            let mut position = if !matches.get(4).unwrap_or_default().is_empty() {
                4
            } else if !matches.get(3).unwrap_or_default().is_empty() {
                3
            } else if !matches.get(2).unwrap_or_default().is_empty() {
                2
            } else {
                1
            };

            // when matching 2.x-dev or 3.0.x-dev we have to shift the second or third number,
            // despite no second/third number matching above
            if !matches.get(8).unwrap_or_default().is_empty() {
                position += 1;
            }

            // Calculate the stability suffix
            let stability_suffix = if matches.get(5).unwrap_or_default().is_empty()
                && matches.get(7).unwrap_or_default().is_empty()
                && matches.get(8).unwrap_or_default().is_empty()
            {
                "-dev"
            } else {
                ""
            };

            let low_version = self.normalize(
                bformat!("{}{stability_suffix}", substr(&constraint, 1, None)),
                None,
            )?;
            let lower_bound = SimpleConstraint::new(">=", low_version, None);

            // For upper bound, we increment the position of one more significance,
            // but highPosition = 0 would be illegal
            let high_position = (position - 1).max(1);
            let high_version = bformat!(
                "{}-dev",
                self.manipulate_version_string(
                    |i| matches.get(i),
                    high_position,
                    1,
                    BStr::new("0")
                )
                .unwrap_or_default()
            );
            let upper_bound = SimpleConstraint::new("<", high_version, None);

            return Ok(vec![
                AnyConstraint::Simple(lower_bound),
                AnyConstraint::Simple(upper_bound),
            ]);
        }

        // Caret Range
        //
        // Allows changes that do not modify the left-most non-zero digit in the [major, minor,
        // patch] tuple. In other words, this allows patch and minor updates for versions 1.0.0
        // and above, patch updates for versions 0.X >=0.1.0, and no updates for versions 0.0.X
        let caret_pattern = bformat!("{{^\\^{version_regex}($)}}i");
        if let Some(matches) = preg_match(&caret_pattern, &constraint) {
            // Work out which position in the version we are operating at
            let m1 = matches.get(1).unwrap_or_default();
            let m2 = matches.get(2).unwrap_or_default();
            let m3 = matches.get(3).unwrap_or_default();
            let position = if m1 != "0" || m2.is_empty() {
                1
            } else if m2 != "0" || m3.is_empty() {
                2
            } else {
                3
            };

            // Calculate the stability suffix
            let stability_suffix = if matches.get(5).unwrap_or_default().is_empty()
                && matches.get(7).unwrap_or_default().is_empty()
                && matches.get(8).unwrap_or_default().is_empty()
            {
                "-dev"
            } else {
                ""
            };

            let low_version = self.normalize(
                bformat!("{}{stability_suffix}", substr(&constraint, 1, None)),
                None,
            )?;
            let lower_bound = SimpleConstraint::new(">=", low_version, None);

            // For upper bound, we increment the position of one more significance,
            // but highPosition = 0 would be illegal
            let high_version = bformat!(
                "{}-dev",
                self.manipulate_version_string(|i| matches.get(i), position, 1, BStr::new("0"))
                    .unwrap_or_default()
            );
            let upper_bound = SimpleConstraint::new("<", high_version, None);

            return Ok(vec![
                AnyConstraint::Simple(lower_bound),
                AnyConstraint::Simple(upper_bound),
            ]);
        }

        // X Range
        //
        // Any of X, x, or * may be used to "stand in" for one of the numeric values in the
        // [major, minor, patch] tuple. A partial version range is treated as an X-Range, so the
        // special character is in fact optional.
        if let Some(matches) = preg_match(
            php_regex!("{^v?(\\d++)(?:\\.(\\d++))?(?:\\.(\\d++))?(?:\\.[xX*])++$}"),
            &constraint,
        ) {
            let position = if !matches.get(3).unwrap_or_default().is_empty() {
                3
            } else if !matches.get(2).unwrap_or_default().is_empty() {
                2
            } else {
                1
            };

            let low_version = bformat!(
                "{}-dev",
                self.manipulate_version_string(|i| matches.get(i), position, 0, BStr::new("0"))
                    .unwrap_or_default()
            );
            let high_version = bformat!(
                "{}-dev",
                self.manipulate_version_string(|i| matches.get(i), position, 1, BStr::new("0"))
                    .unwrap_or_default()
            );

            if low_version == "0.0.0.0-dev" {
                return Ok(vec![AnyConstraint::Simple(SimpleConstraint::new(
                    "<",
                    high_version,
                    None,
                ))]);
            }

            return Ok(vec![
                AnyConstraint::Simple(SimpleConstraint::new(">=", low_version, None)),
                AnyConstraint::Simple(SimpleConstraint::new("<", high_version, None)),
            ]);
        }

        // Hyphen Range
        //
        // Specifies an inclusive set. If a partial version is provided as the first version in
        // the inclusive range, then the missing pieces are replaced with zeroes. If a partial
        // version is provided as the second version in the inclusive range, then all versions
        // that start with the supplied parts of the tuple are accepted, but nothing that would
        // be greater than the provided tuple parts.
        let hyphen_pattern =
            bformat!("{{^(?P<from>{version_regex}) +- +(?P<to>{version_regex})($)}}i");
        if let Some(matches) = preg_match(&hyphen_pattern, &constraint) {
            // matches[1]='from' string, matches[2..9]=from captures, matches[10]='to' string,
            // matches[11..18]=to captures, matches[19]='($)'
            // matches[6]=from stability, matches[8]=from dev, matches[9]=from wildcard-dev
            let low_stability_suffix = if matches.get(6).unwrap_or_default().is_empty()
                && matches.get(8).unwrap_or_default().is_empty()
                && matches.get(9).unwrap_or_default().is_empty()
            {
                "-dev"
            } else {
                ""
            };

            let from_str = matches.get(1).unwrap_or_default(); // matches['from']
            let low_version = self.normalize(from_str, None)?;
            let lower_bound =
                SimpleConstraint::new(">=", bformat!("{low_version}{low_stability_suffix}"), None);

            // PHP's empty() on "0" returns true, but here we only check for truly empty/missing
            let empty = |x: Option<&BStr>| -> bool { x.is_none_or(|s| s.is_empty()) };

            // matches[12]=to minor, matches[13]=to patch, matches[15]=to stability,
            // matches[17]=to dev, matches[18]=to wildcard-dev
            let upper_bound: SimpleConstraint = if (!empty(matches.get(12))
                && !empty(matches.get(13)))
                || !matches.get(15).unwrap_or_default().is_empty()
                || !matches.get(17).unwrap_or_default().is_empty()
                || !matches.get(18).unwrap_or_default().is_empty()
            {
                let to_str = matches.get(10).unwrap_or_default(); // matches['to']
                let hv = self.normalize(to_str, None)?;
                SimpleConstraint::new("<=", hv, None)
            } else {
                // matches[11]=to major, matches[12]=to minor, matches[13]=to patch,
                // matches[14]=to fourth
                let high_match = [
                    Some(BStr::new("")),
                    matches.get(11),
                    matches.get(12),
                    matches.get(13),
                    matches.get(14),
                ];

                // validate to version
                let to_str = matches.get(10).unwrap_or_default(); // matches['to']
                self.normalize(to_str, None)?;

                let position = if empty(matches.get(12)) { 1 } else { 2 };
                let hv = bformat!(
                    "{}-dev",
                    self.manipulate_version_string(|i| high_match[i], position, 1, BStr::new("0"))
                        .unwrap_or_default()
                );
                SimpleConstraint::new("<", hv, None)
            };

            return Ok(vec![
                AnyConstraint::Simple(lower_bound),
                AnyConstraint::Simple(upper_bound),
            ]);
        }

        // Basic Comparators
        if let Some(match_) = preg_match(php_regex!("{^(<>|!=|>=?|<=?|==?)?\\s*(.*)}"), &constraint)
        {
            let version_str = match_.get(2).unwrap_or_default();
            let op_str = match_.get(1).unwrap_or_default();

            let version_result: anyhow::Result<BString> = match self.normalize(version_str, None) {
                Ok(v) => Ok(v),
                Err(e) => {
                    // recover from an invalid constraint like foobar-dev which should be
                    // dev-foobar except if the constraint uses a known operator, in which
                    // case it must be a parse error
                    if version_str.ends_with(b"-dev")
                        && preg_is_match(php_regex!("{^[0-9a-zA-Z-./]+$}"), version_str)
                    {
                        self.normalize(bformat!("dev-{}", substr(version_str, 0, Some(-4))), None)
                    } else {
                        Err(e)
                    }
                }
            };

            let version_error = version_result.as_ref().err().map(error_message);
            if let Ok(mut version) = version_result {
                let op: &[u8] = if op_str.is_empty() { b"=" } else { op_str };

                if op != b"=="
                    && op != b"="
                    && let Some(ref stab_mod) = stability_modifier
                    && Self::parse_stability(&version) == "stable"
                {
                    version = bformat!("{version}-{stab_mod}");
                } else if op == b"<" || op == b">=" {
                    let modifier_pattern = bformat!("{{-{MODIFIER_REGEX}$}}i");
                    if !preg_is_match(&modifier_pattern, version_str)
                        && !version_str.starts_with(b"dev-")
                    {
                        version.push_str("-dev");
                    }
                }

                let final_op = op;
                return Ok(vec![AnyConstraint::Simple(SimpleConstraint::new(
                    final_op, version, None,
                ))]);
            }

            let mut message = bformat!("Could not parse version constraint {constraint}");
            if let Some(error) = version_error {
                bwrite!(message, ": {error}");
            }
            return Err(UnexpectedValueException::new(message).into());
        }

        Err(UnexpectedValueException::new(bformat!(
            "Could not parse version constraint {constraint}"
        ))
        .into())
    }

    fn manipulate_version_string<'a>(
        &self,
        matches: impl Fn(usize) -> Option<&'a BStr>,
        position: usize,
        increment: i64,
        pad: &BStr,
    ) -> Option<BString> {
        let part =
            |i: usize| -> i64 { intval(&PhpMixed::string(matches(i).unwrap_or(BStr::new("0")))) };
        let mut parts: [i64; 5] = [0, part(1), part(2), part(3), part(4)];
        let pad_val: i64 = intval(&PhpMixed::string(pad));
        let mut position = position;

        for i in (1..=4).rev() {
            if i > position {
                parts[i] = pad_val;
            } else if i == position && increment != 0 {
                parts[i] += increment;
                // If $matches[$i] was 0, carry the decrement
                if parts[i] < 0 {
                    parts[i] = pad_val;
                    // Return null on a carry overflow
                    if i == 1 {
                        return None;
                    }
                    position -= 1;
                }
            }
        }

        Some(bformat!(
            "{}.{}.{}.{}",
            parts[1],
            parts[2],
            parts[3],
            parts[4]
        ))
    }

    fn expand_stability(&self, stability: &[u8]) -> BString {
        let stability = strtolower(stability);

        match stability.as_slice() {
            b"a" => "alpha".into(),
            b"b" => "beta".into(),
            b"p" | b"pl" => "patch".into(),
            b"rc" => "RC".into(),
            _ => stability,
        }
    }
}

/// Splits a single OR-group of a constraint string into its AND-separated parts.
///
/// Regex pattern compatibility:
/// Composer splits on the PCRE delimiter `(?<!^|as|[=>< ,]) *(?<!-)[, ](?!-) *(?!,|as|$)`, which
/// relies on look-behind/look-ahead the `regex` crate cannot express. This reproduces the PCRE
/// semantics (greedy ` *` with backtracking around a single `,`/space core, guarded by the
/// look-arounds) directly over the byte string, and `$` is treated as end-of-string.
pub fn split_and_constraints(subject: &[u8]) -> Vec<BString> {
    let b = subject;
    let n = b.len();

    let mut pieces: Vec<BString> = Vec::new();
    let mut last = 0usize;
    let mut i = 0usize;
    while i <= n {
        if let Some(end) = match_and_delimiter(b, i) {
            pieces.push(BString::from(&subject[last..i]));
            last = end;
            i = end;
        } else {
            i += 1;
        }
    }
    pieces.push(BString::from(&subject[last..]));
    pieces
}

/// Tries to match the AND-delimiter regex anchored at `i`, returning the match end on success.
fn match_and_delimiter(b: &[u8], i: usize) -> Option<usize> {
    let n = b.len();

    // (?<!^|as|[=>< ,]): no match at the start, right after "as", or after one of `=><`, space, comma.
    if i == 0 {
        return None;
    }
    let prev = b[i - 1];
    if matches!(prev, b'=' | b'>' | b'<' | b' ' | b',') {
        return None;
    }
    if i >= 2 && b[i - 2] == b'a' && b[i - 1] == b's' {
        return None;
    }

    // ` *` is greedy; find the end of the leading space run, then backtrack `j` toward `i`.
    let mut space_end = i;
    while space_end < n && b[space_end] == b' ' {
        space_end += 1;
    }

    let mut j = space_end;
    loop {
        if j < n && matches!(b[j], b',' | b' ') {
            // (?<!-) before the `[, ]` core and (?!-) after it.
            let ok_before = b[j - 1] != b'-';
            let ok_after = j + 1 >= n || b[j + 1] != b'-';
            if ok_before && ok_after {
                // Trailing ` *` is greedy; find its end, then backtrack `k`.
                let mut trailing_end = j + 1;
                while trailing_end < n && b[trailing_end] == b' ' {
                    trailing_end += 1;
                }
                let mut k = trailing_end;
                loop {
                    // (?!,|as|$): the delimiter cannot abut a comma, an "as", or the string end.
                    let at_end = k >= n;
                    let is_comma = k < n && b[k] == b',';
                    let is_as = k + 1 < n && b[k] == b'a' && b[k + 1] == b's';
                    if !(at_end || is_comma || is_as) {
                        return Some(k);
                    }
                    if k == j + 1 {
                        break;
                    }
                    k -= 1;
                }
            }
        }
        if j == i {
            break;
        }
        j -= 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use shirabe_php_shim::Catch as _;

    #[test]
    fn invalid_version_keeps_non_utf8_bytes_in_the_exception() {
        let error = VersionParser.normalize(b"foo\xff", None).unwrap_err();
        assert!(error.catch::<UnexpectedValueException>().is_some());
        assert_eq!(
            error_message(&error),
            BStr::new(b"Invalid version string \"foo\xff\"")
        );
    }

    #[test]
    fn a_stability_flag_replaces_the_dev_suffix_of_a_range_operator() {
        for (constraint, expected) in [
            (">=1.0@dev", ">= 1.0.0.0-dev"),
            ("<1.0@beta", "< 1.0.0.0-beta"),
            (">=1.0", ">= 1.0.0.0-dev"),
            (">=1.0@stable", ">= 1.0.0.0-dev"),
            (">=1.0-RC1@beta", ">= 1.0.0.0-RC1"),
            (">1.0@dev", "> 1.0.0.0-dev"),
        ] {
            let parsed = VersionParser
                .parse_constraint(constraint.as_bytes())
                .unwrap();
            let [AnyConstraint::Simple(parsed)] = parsed.as_slice() else {
                panic!("{constraint}: {parsed:?}");
            };
            assert_eq!(parsed.get_pretty_string(), expected, "{constraint}");
        }
    }

    fn split(s: impl AsRef<[u8]>) -> Vec<bstr::BString> {
        split_and_constraints(s.as_ref())
    }

    #[test]
    fn splits_space_separated() {
        assert_eq!(split(">=1.0 <2.0"), vec![">=1.0", "<2.0"]);
    }

    #[test]
    fn splits_comma_separated() {
        assert_eq!(split(">=1.0,<2.0"), vec![">=1.0", "<2.0"]);
    }

    #[test]
    fn splits_comma_space_separated() {
        assert_eq!(split(">=1.0, <2.0"), vec![">=1.0", "<2.0"]);
    }

    #[test]
    fn collapses_multiple_spaces() {
        assert_eq!(split(">=1.0   <2.0"), vec![">=1.0", "<2.0"]);
    }

    #[test]
    fn does_not_split_after_operator() {
        assert_eq!(split(">= 1.0"), vec![">= 1.0"]);
    }

    #[test]
    fn does_not_split_hyphen_range() {
        assert_eq!(split("1.0 - 2.0"), vec!["1.0 - 2.0"]);
    }

    #[test]
    fn does_not_split_around_as() {
        assert_eq!(split("1.0 as 1.1"), vec!["1.0 as 1.1"]);
    }

    #[test]
    fn single_constraint_is_unchanged() {
        assert_eq!(split("^1.0"), vec!["^1.0"]);
    }

    #[test]
    fn three_and_constraints() {
        assert_eq!(split(">=1.0 <2.0 !=1.5"), vec![">=1.0", "<2.0", "!=1.5"]);
    }
}
