//! ref: composer/tests/Composer/Test/Json/ComposerSchemaTest.php sha1:f3e8a959a2e578f9af65797d314c826d2bf18fe9
//!
//! WORDING NOTE: the upstream PHP tests assert justinrainbow's structured
//! `{property, message, constraint}` error arrays (e.g. "Does not match the regex pattern …",
//! "Array value found, but a string is required", "Does not have a value in the enumeration …").
//! Shirabe validates with the `jsonschema` crate, whose message wording differs. These ports
//! therefore assert the equivalent `property : message` strings using jsonschema's wording.
//! Only the wording changed — the validation behavior (which inputs are valid/invalid and on
//! which property) is identical to upstream.

use bstr::{BStr, BString, ByteSlice as _};
use shirabe::json::{JsonFile, JsonValidationException};
use shirabe_php_shim::{Catch as _, bformat, json_decode_obj, php_str};

const NAME_PATTERN: &BStr =
    php_str(r#"^[a-z0-9]([_.-]?[a-z0-9]+)*/[a-z0-9](([_.]|-{1,2})?[a-z0-9]+)*$"#.as_bytes());
const VERSION_PATTERN: &BStr = php_str(r#"^[vV]?\d+(?:[.-]\d+){0,3}[._-]?(?:(?:[sS][tT][aA][bB][lL][eE]|[bB][eE][tT][aA]|[bB]|[rR][cC]|[aA][lL][pP][hH][aA]|[aA]|[pP][aA][tT][cC][hH]|[pP][lL]|[pP])(?:(?:[.-]?\d+)*)?)?(?:[.-]?[dD][eE][vV]|\.x-dev)?(?:\+.*)?$|^dev-.*$"#.as_bytes());

/// Ports `ComposerSchemaTest::check`: validate against the bundled `composer-schema.json`
/// (the `{"$ref": "file://…"}` wrapper used by `LAX_SCHEMA`), returning the validation error
/// strings, or an empty vec when the document is valid.
fn check(json: &BStr) -> Vec<BString> {
    let data = json_decode_obj(json).unwrap();
    match JsonFile::validate_json_schema(bstr::BStr::new("test"), &data, JsonFile::LAX_SCHEMA, None)
    {
        Ok(_) => Vec::new(),
        Err(e) => e
            .catch::<JsonValidationException>()
            .unwrap()
            .get_errors()
            .iter()
            .map(|e| e.to_owned())
            .collect(),
    }
}

#[test]
fn test_name_pattern() {
    let expected_error = vec![bformat!(
        "name : \"vendor/-pack__age\" does not match \"{NAME_PATTERN}\""
    )];
    let json = BStr::new(r#"{"name": "vendor/-pack__age", "description": "description"}"#);
    assert_eq!(expected_error, check(json));

    let expected_error = vec![bformat!(
        "name : \"Vendor/Package\" does not match \"{NAME_PATTERN}\""
    )];
    let json = BStr::new(r#"{"name": "Vendor/Package", "description": "description"}"#);
    assert_eq!(expected_error, check(json));
}

#[test]
fn test_version_pattern() {
    let versions: &[(&BStr, bool)] = &[
        (BStr::new("1.0.0"), true),
        (BStr::new("1.0.2"), true),
        (BStr::new("1.1.0"), true),
        (BStr::new("1.0.0-dev"), true),
        (BStr::new("1.0.0-Alpha"), true),
        (BStr::new("1.0.0-ALPHA"), true),
        (BStr::new("1.0.0-alphA"), true),
        (BStr::new("1.0.0-alpha3"), true),
        (BStr::new("1.0.0-Alpha3"), true),
        (BStr::new("1.0.0-ALPHA3"), true),
        (BStr::new("1.0.0-Beta"), true),
        (BStr::new("1.0.0-BETA"), true),
        (BStr::new("1.0.0-betA"), true),
        (BStr::new("1.0.0-beta232"), true),
        (BStr::new("1.0.0-Beta232"), true),
        (BStr::new("1.0.0-BETA232"), true),
        (BStr::new("10.4.13beta.2"), true),
        (BStr::new("1.0.0.RC.15-dev"), true),
        (BStr::new("1.0.0-RC"), true),
        (BStr::new("v2.0.4-p"), true),
        (BStr::new("dev-master"), true),
        (BStr::new("0.2.5.4"), true),
        (BStr::new("12345678-123456"), true),
        (BStr::new("20100102-203040-p1"), true),
        (BStr::new("2010-01-02.5"), true),
        (BStr::new("0.2.5.4-rc.2"), true),
        (BStr::new("dev-feature+issue-1"), true),
        (BStr::new("1.0.0-alpha.3.1+foo/-bar"), true),
        (BStr::new("00.01.03.04"), true),
        (BStr::new("041.x-dev"), true),
        (BStr::new("dev-foo bar"), true),
        (BStr::new("invalid"), false),
        (BStr::new("1.0be"), false),
        (BStr::new("1.0.0-meh"), false),
        (BStr::new("feature-foo"), false),
        (BStr::new("1.0 .2"), false),
    ];

    for &(version, is_valid) in versions {
        let json = bformat!(
            "{{\"name\": \"vendor/package\", \"description\": \"description\", \"version\": \"{version}\"}}"
        );
        if is_valid {
            assert!(
                check(json.as_bstr()).is_empty(),
                "expected {version} to be valid",
                version = version.display_lossy()
            );
        } else {
            let expected_error = vec![bformat!(
                "version : \"{version}\" does not match \"{VERSION_PATTERN}\""
            )];
            assert_eq!(
                expected_error,
                check(json.as_bstr()),
                "expected {version} to be invalid",
                version = version.display_lossy()
            );
        }
    }
}

#[test]
fn test_optional_abandoned_property() {
    let json =
        BStr::new(r#"{"name": "vendor/package", "description": "description", "abandoned": true}"#);
    assert!(check(json).is_empty());
}

#[test]
fn test_require_types() {
    let json = BStr::new(
        r#"{"name": "vendor/package", "description": "description", "require": {"a": ["b"]} }"#,
    );
    let expected_error = vec![BString::from(
        r#"require.a : ["b"] is not of type "string""#,
    )];
    assert_eq!(expected_error, check(json));
}

#[test]
fn test_minimum_stability_values() {
    let enum_error = |value: &BStr| {
        vec![bformat!(
            "minimum-stability : \"{value}\" is not one of \"dev\", \"alpha\" or 4 other candidates"
        )]
    };

    let json = BStr::new(
        r#"{ "name": "vendor/package", "description": "generic description", "minimum-stability": "" }"#,
    );
    assert_eq!(enum_error(BStr::new("")), check(json), "empty string");

    let json = BStr::new(
        r#"{ "name": "vendor/package", "description": "generic description", "minimum-stability": "dummy" }"#,
    );
    assert_eq!(enum_error(BStr::new("dummy")), check(json), "dummy");

    let json = BStr::new(
        r#"{ "name": "vendor/package", "description": "generic description", "minimum-stability": "devz" }"#,
    );
    assert_eq!(enum_error(BStr::new("devz")), check(json), "devz");

    for stability in ["dev", "alpha", "beta", "rc", "RC", "stable"] {
        let json = bformat!(
            "{{ \"name\": \"vendor/package\", \"description\": \"generic description\", \"minimum-stability\": \"{stability}\" }}"
        );
        assert!(
            check(json.as_bstr()).is_empty(),
            "expected {stability} to be valid"
        );
    }
}

#[test]
fn test_ambiguous_repository_not_possible() {
    let json = BStr::new(
        r#"{
    "repositories": {
        "foo": {
            "name": "bar",
            "type": "path",
            "url": "vendor/package"
        }
    }
}"#,
    );
    assert!(
        !check(json).is_empty(),
        "a named repository under the object form is ambiguous"
    );

    let json = BStr::new(
        r#"{
    "repositories": {
        "foo": {
            "type": "path",
            "url": "vendor/package"
        }
    }
}"#,
    );
    assert_eq!(Vec::<BString>::new(), check(json));

    let json = BStr::new(
        r#"{
    "repositories": [
        {
            "name": "foo",
            "type": "path",
            "url": "vendor/package"
        }
    ]
}"#,
    );
    assert_eq!(Vec::<BString>::new(), check(json));

    let json = BStr::new(
        r#"{
    "repositories": [
        {
            "type": "path",
            "url": "vendor/package"
        }
    ]
}"#,
    );
    assert_eq!(Vec::<BString>::new(), check(json));
}

fn reserved_policy_list_name_provider() -> Vec<(&'static BStr, &'static BStr)> {
    vec![
        (BStr::new("ignore- prefix"), BStr::new("ignore-foo")),
        (
            BStr::new("ignore prefix without dash"),
            BStr::new("ignoremalware"),
        ),
        (BStr::new("package"), BStr::new("package")),
        (BStr::new("license"), BStr::new("license")),
        (BStr::new("security"), BStr::new("security")),
        (
            BStr::new("minimum-release-age"),
            BStr::new("minimum-release-age"),
        ),
    ]
}

#[test]
fn test_reserved_policy_custom_list_names_are_rejected() {
    for (data_set, list_name) in reserved_policy_list_name_provider() {
        let json = bformat!(
            "{{\"name\": \"vendor/package\", \"description\": \"description\", \"config\": {{\"policy\": {{\"{list_name}\": {{\"block\": true}}}}}}}}"
        );
        let result = check(json.as_bstr());
        assert!(
            !result.is_empty(),
            "{}: Expected schema validation to reject reserved policy list name \"{}\"",
            data_set.display_lossy(),
            list_name.display_lossy()
        );
        assert!(
            result.iter().any(|error| error.contains_str(list_name)),
            "{}: {:?}",
            data_set.display_lossy(),
            result
        );
    }
}

#[test]
fn test_regular_policy_custom_list_name_is_accepted() {
    let json = BStr::new(
        r#"{"name": "vendor/package", "description": "description", "config": {"policy": {"company-policy": {"block": true}}}}"#,
    );
    assert!(check(json).is_empty());
}

#[test]
fn test_ignore_unreachable_policy_key_is_accepted() {
    let json = BStr::new(
        r#"{"name": "vendor/package", "description": "description", "config": {"policy": {"ignore-unreachable": true}}}"#,
    );
    assert!(check(json).is_empty());
}

fn cooldown_period_provider() -> Vec<(&'static BStr, &'static BStr, bool)> {
    vec![
        (BStr::new("unit duration"), BStr::new("7 days"), true),
        (BStr::new("plain seconds"), BStr::new("3600"), true),
        (BStr::new("empty string"), BStr::new(""), true),
        (BStr::new("whitespace only"), BStr::new("   "), false),
        (
            BStr::new("surrounding whitespace"),
            BStr::new(" 7 days "),
            false,
        ),
        (BStr::new("uppercase unit"), BStr::new("7 Days"), false),
    ]
}

#[test]
fn test_cooldown_period_pattern() {
    for (data_set, period, is_valid) in cooldown_period_provider() {
        let json = bformat!(
            "{{\"name\": \"vendor/package\", \"description\": \"description\", \"config\": {{\"policy\": {{\"cooldown\": {{\"period\": \"{period}\"}}}}}}}}"
        );
        assert_eq!(
            is_valid,
            check(json.as_bstr()).is_empty(),
            "{}",
            data_set.display_lossy()
        );
    }
}
