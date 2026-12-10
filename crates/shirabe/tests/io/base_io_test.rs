//! ref: composer/tests/Composer/Test/IO/BaseIOTest.php sha1:a0321fafbae110c94481b897f84a86b8beb7e9d6

use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::io::{BufferIO, IOInterface};
use shirabe_php_shim::PhpMixed;
use shirabe_symfony_console::output::VERBOSITY_NORMAL;

fn github_oauth_config(token: &BStr) -> IndexMap<BString, PhpMixed> {
    let mut github_oauth = IndexMap::new();
    github_oauth.insert(
        BString::from("github.com"),
        PhpMixed::string(token.to_owned()),
    );
    let mut config = IndexMap::new();
    config.insert(BString::from("github-oauth"), PhpMixed::Array(github_oauth));
    let mut outer = IndexMap::new();
    outer.insert(BString::from("config"), PhpMixed::Array(config));
    outer
}

#[test]
fn test_load_configuration_accepts_valid_github_token() {
    for (name, token) in provide_valid_github_tokens() {
        let io = BufferIO::new(BString::default(), VERBOSITY_NORMAL, None).unwrap();
        let config = Config::new(false, None);
        config.merge(&github_oauth_config(token), Config::SOURCE_UNKNOWN);

        io.load_configuration(&config)
            .unwrap_or_else(|e| panic!("data set {name:?}: {e}"));

        let auth = io.get_authentication(BStr::new("github.com"));
        assert_eq!(
            Some(&Some(token.to_owned())),
            auth.get(BStr::new("username")),
            "data set {name:?}"
        );
        assert_eq!(
            Some(&Some(BString::from("x-oauth-basic"))),
            auth.get(BStr::new("password")),
            "data set {name:?}"
        );
    }
}

fn provide_valid_github_tokens() -> Vec<(&'static BStr, &'static BStr)> {
    vec![
        (
            BStr::new("legacy 40-hex PAT"),
            BStr::new("8a7f2c1bdc4e9f06a3b7c2e9d4f1a8b6c5d7e0f2"),
        ),
        (
            BStr::new("ghp_ flat token"),
            BStr::new("ghp_n3K9wQ2eL5bV8mY1pX4cZ7aR0fT6sH3uJ8oI"),
        ),
        (
            BStr::new("gho_ flat token"),
            BStr::new("gho_M2pQ7vR4xL9eK6bN1cT8aZ0sJ3wY5fH7uG2d"),
        ),
        (
            BStr::new("ghu_ flat token"),
            BStr::new("ghu_R5tY8wA1xC4eK7bN0pV3mL6sH9uJ2gD5fQ8z"),
        ),
        (
            BStr::new("ghs_ flat token"),
            BStr::new("ghs_K7bN3pV5mL8eR2tY9wA1xC4sH6uJ0gD3fQ8z"),
        ),
        (
            BStr::new("ghr_ flat token"),
            BStr::new("ghr_X9aZ2sJ5wY8fH1uG4dR7bN0pV3mL6eK2tQ5c"),
        ),
        // shivammathur/setup-php style: ghs_<id>_<base64url>.<base64url>.<base64url>
        // base64url alphabet includes '-' which the old regex rejected
        (
            BStr::new("ghs_ structured installation token (jwt body)"),
            BStr::new(BStr::new(
                "ghs_1234567890_eyJhbGciOiJSUzI1NiJ9.eyJpc3MiOiJjb21wb3NlciJ9.aB-cDef_GHIjkl-mnoPQR0123456",
            )),
        ),
        (
            BStr::new("github_pat_ fine-grained PAT"),
            BStr::new(BStr::new(
                "github_pat_11ABCDEFG0aB1cD2eF3gH4_n3K9wQ2eL5bV8mY1pX4cZ7aR0fT6sH3uJ8oI2pQ7vR4xL9eK6bN",
            )),
        ),
    ]
}
